//! One channel: audio → picture → four slots → phase (RTPGHI) → audio.
//!
//! Hann analysis and synthesis windows, hop = M/8. A column leaves the last slot
//! `SLOTS·LOOK` columns after it came in, and RTPGHI needs one more for its look-ahead,
//! so the latency is M + (SLOTS·LOOK + 1)·hop samples.

use crate::fx::{
    db_to_v, feedback_gain, power_to_v, step, synced_beats, v_to_db, v_to_power, Geo, Ring, Slot, SlotCtx, SlotSettings,
    FEEDBACK_TIMES, LOOK, MAX_BINS, MAX_M, SLOTS,
};
use crate::pghi::Pghi;
use crate::stamp::CELLS;
use crate::fx::Fx;
use nih_plug::prelude::Enum;
use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};
use std::f32::consts::TAU;
use std::sync::Arc;

#[derive(Enum, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Quality {
    /// 1024-point FFT: about half the latency, coarser low end.
    #[id = "low"]
    #[name = "Fast"]
    Low,
    /// 2048-point FFT.
    #[id = "high"]
    #[name = "Sharp"]
    High,
}

impl Quality {
    pub fn fft_size(self) -> usize {
        match self {
            Quality::Low => 1024,
            Quality::High => 2048,
        }
    }
}

/// How much louder (in energy) the output picture may get than the recent input: +6 dB.
const GUARD: f32 = 4.0;
/// Columns of Feedback's echo kept (about 5 s at Sharp, 2.7 s at Fast, 48 kHz).
const FB_COLS: usize = 1024;
/// Soft ceiling per bin on what Feedback sends back, as power (−6 dB).
const FB_CEIL: f32 = 0.25;

/// What the slots need from the plugin for one hop.
pub struct HopInput<'a> {
    pub slots: [SlotSettings; SLOTS],
    /// Each slot's mask stamp.
    pub stamps: &'a [[u8; CELLS]; SLOTS],
    /// Beats per sample (tempo) and beats per bar (time signature).
    pub beats_per_sample: f64,
    pub bar_beats: f64,
    /// Goes up by one each time Mosh is pressed.
    pub mosh: u32,
}

pub fn hop_for(m: usize) -> usize {
    m / 8
}

pub fn latency_for(m: usize) -> usize {
    m + (SLOTS * LOOK + 1) * hop_for(m)
}

/// FFT plans for both sizes, shared by the channels.
#[derive(Clone)]
pub struct Plans {
    fwd: [Arc<dyn RealToComplex<f32>>; 2],
    inv: [Arc<dyn ComplexToReal<f32>>; 2],
}

impl Plans {
    pub fn new() -> Self {
        let mut p = RealFftPlanner::<f32>::new();
        Self {
            fwd: [p.plan_fft_forward(1024), p.plan_fft_forward(2048)],
            inv: [p.plan_fft_inverse(1024), p.plan_fft_inverse(2048)],
        }
    }
    fn index(m: usize) -> usize {
        if m == 1024 {
            0
        } else {
            1
        }
    }
}

/// Columns between a sound coming in and `last_column` showing it, and one to spare.
const CLEAN_COLS: usize = SLOTS * LOOK + 2;

/// A Mask adds its stamp only while a sound comes in: anything over this (dB), and after it
/// for HOLD seconds, then fading out over FADE seconds.
const PLAYING_DB: f32 = -90.0;
const PLAYING_HOLD: f32 = 0.25;
const PLAYING_FADE: f32 = 0.25;

pub struct Engine {
    m: usize,
    hop: usize,
    pub geo: Geo,
    plans: Plans,
    window: Vec<f32>,
    ola_gain: f32,
    input: Vec<f32>,
    in_pos: usize,
    output: Vec<f32>,
    out_pos: usize,
    since_hop: usize,
    /// Silent samples in a row, up to a whole frame of them.
    silent: usize,
    frame: Vec<f32>,
    spec: Vec<Complex32>,
    scratch: Vec<Complex32>,
    mag: Vec<f32>,
    rings: Vec<Ring>,
    slots: Vec<Slot>,
    pghi: Pghi,
    /// The sound's own last columns, before any echo joins them: for the window only.
    clean: Vec<f32>,
    /// For the same columns: is a sound coming in (1), or how far its hold has faded (to 0)?
    playing: [f32; CLEAN_COLS],
    /// Columns since the last one with a sound in it.
    since_sound: u32,
    /// Number of the newest input column.
    newest: u64,
    /// Recent input energy (peak hold), for the level guard.
    ref_energy: f32,
    /// Feedback: what its slot put out, by column, and which slot that is.
    fb: Vec<f32>,
    fb_slot: Option<usize>,
}

impl Engine {
    pub fn new(plans: Plans, seed: u32) -> Self {
        let scratch_len = plans
            .fwd
            .iter()
            .map(|p| p.get_scratch_len())
            .chain(plans.inv.iter().map(|p| p.get_scratch_len()))
            .max()
            .unwrap_or(0);
        let mut e = Self {
            m: 0,
            hop: 0,
            geo: Geo::new(),
            plans,
            window: vec![0.0; MAX_M],
            ola_gain: 1.0,
            input: vec![0.0; MAX_M],
            in_pos: 0,
            output: vec![0.0; MAX_M],
            out_pos: 0,
            since_hop: 0,
            silent: MAX_M,
            frame: vec![0.0; MAX_M],
            spec: vec![Complex32::default(); MAX_BINS],
            scratch: vec![Complex32::default(); scratch_len],
            mag: vec![0.0; MAX_BINS],
            rings: (0..=SLOTS).map(|_| Ring::new()).collect(),
            slots: (0..SLOTS).map(|i| Slot::new(seed ^ (i as u32 + 1).wrapping_mul(0x9E37_79B9))).collect(),
            pghi: Pghi::new(MAX_BINS, seed ^ 0x5bd1_e995),
            clean: vec![0.0; CLEAN_COLS * MAX_BINS],
            playing: [0.0; CLEAN_COLS],
            since_sound: u32::MAX,
            newest: 0,
            ref_energy: 0.0,
            fb: vec![0.0; FB_COLS * MAX_BINS],
            fb_slot: None,
        };
        e.configure(2048, 48_000.0);
        e
    }

    /// Change the FFT size (1024 or 2048). Doesn't allocate.
    pub fn configure(&mut self, m: usize, sr: f32) {
        self.m = m;
        self.hop = hop_for(m);
        self.geo.configure(m, self.hop, sr);
        for j in 0..m {
            self.window[j] = 0.5 - 0.5 * (TAU * j as f32 / m as f32).cos();
        }
        // Σ w² over the overlapping frames, so analysis × synthesis sums to one.
        let mut sum = 0.0;
        let mut j = 0;
        while j < m {
            sum += self.window[j] * self.window[j];
            j += self.hop;
        }
        self.ola_gain = 1.0 / (sum * m as f32);
        self.pghi.configure(m, self.hop);
        self.reset();
    }

    pub fn reset(&mut self) {
        self.input.iter_mut().for_each(|x| *x = 0.0);
        self.output.iter_mut().for_each(|x| *x = 0.0);
        self.in_pos = 0;
        self.out_pos = 0;
        self.since_hop = 0;
        self.silent = MAX_M;
        for r in &mut self.rings {
            r.clear();
        }
        for s in &mut self.slots {
            s.reset();
        }
        self.pghi.reset();
        self.clean.iter_mut().for_each(|x| *x = 0.0);
        self.playing = [0.0; CLEAN_COLS];
        self.since_sound = u32::MAX;
        // Far from zero, so `c - n` never wraps.
        self.newest = 1 << 20;
        self.ref_energy = 0.0;
        self.fb.iter_mut().for_each(|x| *x = 0.0);
        self.fb_slot = None;
    }

    pub fn fft_size(&self) -> usize {
        self.m
    }

    /// One sample in, one out. Returns true when a new column was made this sample.
    #[inline]
    /// `beat`: the song position (in beats) of this sample.
    pub fn process(&mut self, x: f32, input: &HopInput, beat: f64) -> (f32, bool) {
        let m = self.m;
        let y = self.output[self.out_pos];
        self.output[self.out_pos] = 0.0;
        self.out_pos = if self.out_pos + 1 == m { 0 } else { self.out_pos + 1 };
        self.input[self.in_pos] = x;
        self.in_pos = if self.in_pos + 1 == m { 0 } else { self.in_pos + 1 };
        self.silent = if x == 0.0 { (self.silent + 1).min(MAX_M) } else { 0 };
        self.since_hop += 1;
        if self.since_hop >= self.hop {
            self.since_hop = 0;
            self.hop_once(input, beat);
            return (y, true);
        }
        (y, false)
    }

    fn hop_once(&mut self, input: &HopInput, beat: f64) {
        let m = self.m;
        let settings = &input.slots;
        let bins = self.geo.bins;
        let pi = Plans::index(m);

        self.newest += 1;
        let t = self.newest;
        {
            let col = self.rings[0].col_mut(t);
            if self.silent >= m {
                // Nothing in the whole frame.
                col[..bins].fill(0.0);
            } else {
                // Analysis: the last M samples, oldest first.
                let (new, old) = self.input[..m].split_at(self.in_pos);
                let (w_old, w_new) = self.window[..m].split_at(old.len());
                let (f_old, f_new) = self.frame[..m].split_at_mut(old.len());
                for (f, (x, w)) in f_old.iter_mut().zip(old.iter().zip(w_old)).chain(f_new.iter_mut().zip(new.iter().zip(w_new))) {
                    *f = x * w;
                }
                let _ = self.plans.fwd[pi].process_with_scratch(&mut self.frame[..m], &mut self.spec[..bins], &mut self.scratch);
                // A full-scale sine reads 0 dB.
                let norm = 4.0 / m as f32;
                // Under −100 dB (with some room for rounding) is black: no need to know how far under.
                let black = (0.99e-5 / norm).powi(2);
                for (v, bin) in col[..bins].iter_mut().zip(&self.spec[..bins]) {
                    if bin.norm_sqr() < black {
                        *v = 0.0;
                        continue;
                    }
                    let mag = bin.norm() * norm;
                    *v = db_to_v(20.0 * mag.max(1e-12).log10());
                }
            }
            let i = (t % CLEAN_COLS as u64) as usize;
            self.clean[i * MAX_BINS..i * MAX_BINS + bins].copy_from_slice(&col[..bins]);
            let sound = col[..bins].iter().any(|v| *v > db_to_v(PLAYING_DB));
            self.since_sound = if sound { 0 } else { self.since_sound.saturating_add(1) };
            let seconds = self.since_sound as f32 * self.hop as f32 / (self.geo.bin_hz * m as f32);
            self.playing[i] = (1.0 - (seconds - PLAYING_HOLD) / PLAYING_FADE).clamp(0.0, 1.0);
        }

        // Feedback: the first Feedback slot that is on sends its output, `delay` columns
        // old, back into slot 1's picture, so the slots before it edit every repeat.
        let cols_per_beat = 1.0 / (input.beats_per_sample * self.hop as f64);
        let fb_slot = settings.iter().position(|s| s.fx == Fx::Feedback && s.on);
        if fb_slot != self.fb_slot {
            self.fb.iter_mut().for_each(|x| *x = 0.0);
            self.fb_slot = fb_slot;
        }
        if let Some(s) = fb_slot {
            let st = settings[s];
            let gain = feedback_gain(st.b) * st.amount;
            let beats = synced_beats(FEEDBACK_TIMES[step(st.a, FEEDBACK_TIMES.len())], input.bar_beats);
            // Its output for column t − delay was written last hop or earlier: delay > the slot's lag.
            let delay = ((beats * cols_per_beat).round() as usize).clamp((s + 1) * LOOK + 1, FB_COLS - 1) as u64;
            let i = ((t - delay) % FB_COLS as u64) as usize * MAX_BINS;
            let echo = &self.fb[i..i + bins];
            let col = self.rings[0].col_mut(t);
            if gain > 0.0 {
                for k in 0..bins {
                    let p = v_to_power(echo[k]) * gain;
                    col[k] = power_to_v(v_to_power(col[k]) + p / (1.0 + p / FB_CEIL));
                }
            }
        }

        // The slots, each LOOK columns behind the one before.
        for s in 0..SLOTS {
            let c = t - ((s + 1) * LOOK) as u64;
            // The song position of this column's moment.
            let age = (m / 2 + (t - c) as usize * self.hop) as f64;
            let ctx = SlotCtx {
                stamp: &input.stamps[s][..],
                at_beat: beat - age * input.beats_per_sample,
                bar_beats: input.bar_beats,
                cols_per_beat,
                mosh: input.mosh,
                playing: self.playing[(c % CLEAN_COLS as u64) as usize],
            };
            let (a, b) = self.rings.split_at_mut(s + 1);
            self.slots[s].process(settings[s], &a[s], b[0].col_mut(c), c, &self.geo, &ctx);
            if fb_slot == Some(s) {
                let i = (c % FB_COLS as u64) as usize * MAX_BINS;
                self.fb[i..i + bins].copy_from_slice(&b[0].col(c)[..bins]);
            }
        }

        // Back to magnitudes, then a phase for the column before it.
        let c_out = t - (SLOTS * LOOK) as u64;
        // Level guard: an edited picture may not be much louder than the input has recently
        // been (bright pixels everywhere would otherwise add up to a blast).
        {
            let col = &self.rings[SLOTS].col(c_out)[..bins];
            let inp = &self.rings[0].col(c_out)[..bins];
            let scale = m as f32 / 4.0;
            let amp = |v: f32| if v <= 0.0 { 0.0 } else { 10f32.powf(v_to_db(v) / 20.0) * scale };
            let mut e_in = 0.0f32;
            for ((mag, &v), &v_in) in self.mag[..bins].iter_mut().zip(col).zip(inp) {
                *mag = amp(v);
                let a = if v_in == v { *mag } else { amp(v_in) };
                e_in += a * a;
            }
            // Peak hold, falling about 10 dB per second.
            let fall = (-(self.hop as f32) / (0.45 * self.geo.bin_hz * m as f32)).exp();
            self.ref_energy = (self.ref_energy * fall).max(e_in);
            // Never below a −30 dB tone, so a Mask can paint over a very quiet sound.
            let floor = (0.0316 * scale).powi(2);
            let e_out: f32 = self.mag[..bins].iter().map(|a| a * a).sum();
            let limit = self.ref_energy.max(floor) * GUARD;
            if e_out > limit && e_out > 0.0 {
                let g = (limit / e_out).sqrt();
                self.mag[..bins].iter_mut().for_each(|a| *a *= g);
            }
        }
        self.pghi.push(&self.mag[..bins]);
        let mut any = false;
        for k in 0..bins {
            let r = self.pghi.cur_mag(k);
            if r == 0.0 {
                self.spec[k] = Complex32::default();
                continue;
            }
            any = true;
            let (s, c) = self.pghi.phase[k].sin_cos();
            // Phases are for frames centred on their time; the FFT's origin is the frame start.
            let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
            self.spec[k] = Complex32::new(r * c * sign, r * s * sign);
        }
        if !any {
            return; // An empty column adds nothing.
        }
        self.spec[0].im = 0.0;
        self.spec[bins - 1].im = 0.0;
        let _ = self.plans.inv[pi].process_with_scratch(&mut self.spec[..bins], &mut self.frame[..m], &mut self.scratch);
        let g = self.ola_gain;
        let (late, soon) = self.output[..m].split_at_mut(self.out_pos);
        let (f_soon, f_late) = self.frame[..m].split_at(soon.len());
        let (w_soon, w_late) = self.window[..m].split_at(soon.len());
        for (y, (f, w)) in soon.iter_mut().zip(f_soon.iter().zip(w_soon)) {
            *y += f * w * g;
        }
        for (y, (f, w)) in late.iter_mut().zip(f_late.iter().zip(w_late)) {
            *y += f * w * g;
        }
    }

    /// How long ago (in samples) the moment of `last_column` came in.
    pub fn column_age(&self) -> usize {
        self.m / 2 + (SLOTS * LOOK + 1) * self.hop
    }

    /// The column just turned into sound, as it was after `stage` slots. 0 = what came in,
    /// without Feedback's echoes: those join at slot 1, so its picture is the first with them.
    pub fn last_column(&self, stage: usize) -> &[f32] {
        let c = self.newest - (SLOTS * LOOK) as u64 - 1;
        if stage == 0 {
            let i = (c % CLEAN_COLS as u64) as usize * MAX_BINS;
            return &self.clean[i..i + self.geo.bins];
        }
        &self.rings[stage].col(c)[..self.geo.bins]
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fx::Fx;

    fn off() -> [SlotSettings; SLOTS] {
        [SlotSettings { fx: Fx::Off, on: true, amount: 1.0, a: 0.5, b: 0.5 }; SLOTS]
    }

    pub fn run(m: usize, input: &[f32], s: &[SlotSettings; SLOTS]) -> Vec<f32> {
        let stamps = crate::stamp::Stamps::default();
        let cache: [[u8; CELLS]; SLOTS] = std::array::from_fn(|i| stamps.cells[i].clone().try_into().unwrap());
        run_with(m, input, s, &cache)
    }

    /// 120 BPM, 4/4.
    pub(crate) fn run_with(m: usize, input: &[f32], s: &[SlotSettings; SLOTS], cache: &[[u8; CELLS]; SLOTS]) -> Vec<f32> {
        let hop = HopInput { slots: *s, stamps: cache, beats_per_sample: 2.0 / 48_000.0, bar_beats: 4.0, mosh: 0 };
        let mut e = Engine::new(Plans::new(), 7);
        e.configure(m, 48_000.0);
        input.iter().enumerate().map(|(i, &x)| e.process(x, &hop, i as f64 * hop.beats_per_sample).0).collect()
    }

    /// The window's five pictures of one moment.
    fn stages(e: &Engine) -> Vec<Vec<f32>> {
        (0..=SLOTS).map(|s| e.last_column(s).to_vec()).collect()
    }

    fn patterns() -> [[u8; CELLS]; SLOTS] {
        let stamps = crate::stamp::Stamps::default();
        std::array::from_fn(|i| stamps.cells[i].clone().try_into().unwrap())
    }

    fn loudest(y: &[f32]) -> f32 {
        y.iter().fold(0.0, |a, v| a.max(v.abs()))
    }

    /// Nothing comes in: nothing comes out, whatever the effect and its knobs.
    #[test]
    fn silence_stays_silent() {
        let quiet = vec![0.0; 48_000 * 2];
        for fx in Fx::ALL {
            for (a, b) in [(0.0, 0.0), (0.0, 1.0), (0.5, 0.5), (1.0, 0.0), (1.0, 1.0)] {
                let mut s = off();
                s[0] = SlotSettings { fx, on: true, amount: 1.0, a, b };
                let y = run_with(2048, &quiet, &s, &patterns());
                assert!(y.iter().all(|v| *v == 0.0), "{fx:?} at {a} {b}: {}", loudest(&y));
            }
        }
        for p in crate::presets::factory() {
            let s = std::array::from_fn(|i| {
                let q = &p.slots[i];
                SlotSettings { fx: q.fx(), on: q.on, amount: q.amount, a: q.a, b: q.b }
            });
            let cache = std::array::from_fn(|i| p.slots[i].stamp_cells().map_or([255; CELLS], |c| c.try_into().unwrap()));
            let y = run_with(2048, &quiet, &s, &cache);
            assert!(y.iter().all(|v| *v == 0.0), "{}: {}", p.name, loudest(&y));
        }
    }

    /// A Mask in Add mode paints while a sound plays, and stops soon after it.
    #[test]
    fn mask_add_stops_with_the_sound() {
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Mask, on: true, amount: 1.0, a: 0.5, b: 1.0 };
        let stop = 48_000 * 2;
        let full = [[255; CELLS]; SLOTS];
        for m in [1024, 2048] {
            let x: Vec<f32> = (0..48_000 * 5).map(|i| if i < stop { 0.01 * (TAU * 440.0 * i as f32 / 48_000.0).sin() } else { 0.0 }).collect();
            let y = run_with(m, &x, &s, &full);
            assert!(loudest(&y[48_000..stop]) > 0.05, "m {m}: nothing painted while it plays");
            let end = stop + latency_for(m) + 48_000 * 6 / 10;
            assert!(y[end..].iter().all(|v| *v == 0.0), "m {m}: still {} after the sound", loudest(&y[end..]));
        }
    }

    /// Clicks through empty slots: every picture shows the same column at the same time.
    #[test]
    fn the_five_pictures_show_the_same_moment() {
        let stamps = crate::stamp::Stamps::default();
        let cache: [[u8; CELLS]; SLOTS] = std::array::from_fn(|i| stamps.cells[i].clone().try_into().unwrap());
        let hop = HopInput { slots: off(), stamps: &cache, beats_per_sample: 2.0 / 48_000.0, bar_beats: 4.0, mosh: 0 };
        for m in [1024, 2048] {
            let mut e = Engine::new(Plans::new(), 7);
            e.configure(m, 48_000.0);
            let mut loud = 0;
            for i in 0..48_000 {
                let x = if i % 9_000 < 200 { 0.5 } else { 0.0 };
                if e.process(x, &hop, i as f64 * hop.beats_per_sample).1 {
                    let pics = stages(&e);
                    loud += pics[0].iter().any(|v| *v > 0.5) as usize;
                    assert!(pics.iter().all(|p| *p == pics[0]), "m {m} at {i}");
                }
            }
            assert!(loud > 10, "m {m}: {loud}");
        }
    }

    /// Feedback's echoes are in slot 1's picture, not in what came in.
    #[test]
    fn what_came_in_has_no_echoes() {
        let stamps = crate::stamp::Stamps::default();
        let cache: [[u8; CELLS]; SLOTS] = std::array::from_fn(|i| stamps.cells[i].clone().try_into().unwrap());
        let mut slots = off();
        slots[1] = SlotSettings { fx: Fx::Feedback, on: true, amount: 1.0, a: 0.4, b: 0.8 };
        let hop = HopInput { slots, stamps: &cache, beats_per_sample: 2.0 / 48_000.0, bar_beats: 4.0, mosh: 0 };
        let mut e = Engine::new(Plans::new(), 7);
        e.configure(2048, 48_000.0);
        let (mut came_in, mut echoed) = (0f32, 0f32);
        for i in 0..96_000 {
            let x = if i < 2_000 { 0.5 } else { 0.0 };
            if e.process(x, &hop, i as f64 * hop.beats_per_sample).1 && i > 12_000 {
                came_in = e.last_column(0).iter().fold(came_in, |a, v| a.max(*v));
                echoed = e.last_column(1).iter().fold(echoed, |a, v| a.max(*v));
            }
        }
        assert!(came_in < 0.01 && echoed > 0.5, "{came_in} {echoed}");
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn sine_comes_back_at_the_same_level_and_pitch() {
        for m in [1024, 2048] {
            let f = 440.0;
            let n = 48_000;
            let x: Vec<f32> = (0..n).map(|i| 0.5 * (TAU * f * i as f32 / 48_000.0).sin()).collect();
            let y = run(m, &x, &off());
            let tail = &y[n / 2..];
            let level = rms(tail) / rms(&x[n / 2..]);
            assert!((level - 1.0).abs() < 0.1, "m {m}: level {level}");
            // Pitch from zero crossings.
            let crossings = tail.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            let hz = crossings as f32 / (tail.len() as f32 / 48_000.0);
            assert!((hz - f).abs() < 3.0, "m {m}: {hz} Hz");
        }
    }

    #[test]
    fn latency_matches_the_report() {
        for m in [1024, 2048] {
            let n = 20_000;
            let mut x = vec![0.0; n];
            // A short click: the output's energy centre should land at the reported latency.
            for i in 0..32 {
                x[1000 + i] = (TAU * i as f32 / 32.0).sin() * 0.8;
            }
            let y = run(m, &x, &off());
            let e: f32 = y.iter().map(|v| v * v).sum();
            let centre: f32 = y.iter().enumerate().map(|(i, v)| i as f32 * v * v).sum::<f32>() / e;
            let got = centre - 1016.0;
            let want = latency_for(m) as f32;
            assert!((got - want).abs() < hop_for(m) as f32, "m {m}: {got} vs {want}");
        }
    }

    #[test]
    fn mask_follows_the_bar() {
        // 120 BPM, 4/4: one bar = 2 s. The stamp is open for the first half of the bar only.
        let mut cells = [0u8; CELLS];
        for y in 0..crate::stamp::SH {
            for x in 0..crate::stamp::SW / 2 {
                cells[y * crate::stamp::SW + x] = 255;
            }
        }
        let cache = [cells; SLOTS];
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Mask, on: true, amount: 1.0, a: 0.5, b: 0.0 };
        let n = 48_000 * 6;
        let x: Vec<f32> = (0..n).map(|i| 0.4 * (TAU * 330.0 * i as f32 / 48_000.0).sin()).collect();
        let y = run_with(2048, &x, &s, &cache);
        let lat = latency_for(2048);
        let bar = 96_000;
        let energy = |from: usize, to: usize| -> f32 { y[from + lat..to + lat].iter().map(|v| v * v).sum::<f32>() };
        for b in 1..2 {
            let open = energy(b * bar + bar / 10, b * bar + bar * 4 / 10);
            let shut = energy(b * bar + bar * 6 / 10, b * bar + bar * 9 / 10);
            assert!(open > shut * 1000.0, "bar {b}: open {open} shut {shut}");
        }
        // The edges land on the beat: just after the bar's middle it's already quiet.
        let edge = energy(bar + bar / 2 + 2400, bar + bar / 2 + 4800);
        let before = energy(bar + bar / 2 - 4800, bar + bar / 2 - 2400);
        assert!(before > edge * 30.0, "edge {edge} before {before}");
    }

    fn band_energy(y: &[f32], f: f32) -> f32 {
        // Goertzel-style single-bin power.
        let w = TAU * f / 48_000.0;
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, v) in y.iter().enumerate() {
            re += v * (w * i as f32).cos();
            im += v * (w * i as f32).sin();
        }
        (re * re + im * im) / (y.len() as f32).powi(2)
    }

    #[test]
    fn swirl_at_zero_twist_is_off() {
        let n = 24_000;
        let x: Vec<f32> = (0..n).map(|i| 0.3 * (TAU * 330.0 * i as f32 / 48_000.0).sin()).collect();
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Swirl, on: true, amount: 1.0, a: 0.5, b: 0.3 };
        let y = run(2048, &x, &s);
        let z = run(2048, &x, &off());
        let diff: f32 = y.iter().zip(&z).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(diff < 1e-4, "{diff}");
        // Twisted around 330 Hz, the tone moves; a tone 3 octaves up stays put.
        let centre = (330.0f32 / 20.0).log2() / (20_000.0f32 / 20.0).log2();
        let x2: Vec<f32> = x.iter().enumerate().map(|(i, v)| v + 0.3 * (TAU * 2640.0 * i as f32 / 48_000.0).sin()).collect();
        s[0] = SlotSettings { fx: Fx::Swirl, on: true, amount: 1.0, a: 0.8, b: centre };
        let y = run(2048, &x2, &s);
        let z = run(2048, &x2, &off());
        let (yt, zt) = (&y[n / 2..], &z[n / 2..]);
        let low = band_energy(yt, 330.0) / band_energy(zt, 330.0);
        let high = band_energy(yt, 2640.0) / band_energy(zt, 2640.0);
        assert!(low < 0.5 && (high - 1.0).abs() < 0.3, "330 Hz kept {low:.2}, 2640 Hz kept {high:.2}");
    }

    #[test]
    fn grow_keeps_the_level_honest() {
        let n = 48_000 * 2;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                0.2 * (TAU * 220.0 * t).sin() + 0.1 * (TAU * 660.0 * t).sin() + 0.08 * (((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5)
            })
            .collect();
        let dry = rms(&run(2048, &x, &off())[n / 2..]);
        for (a, name) in [(0.0, "dilate"), (1.0, "erode")] {
            let mut s = off();
            s[0] = SlotSettings { fx: Fx::Grow, on: true, amount: 1.0, a, b: 0.5 };
            let y = run(2048, &x, &s);
            let db = 20.0 * (rms(&y[n / 2..]) / dry).log10();
            assert!(db < 3.5 && db > -6.0, "{name}: {db:+.1} dB");
        }
    }

    #[test]
    fn erode_drops_the_noise_between_partials() {
        let n = 48_000 * 2;
        let x: Vec<f32> = (0..n)
            .map(|i| 0.3 * (TAU * 440.0 * i as f32 / 48_000.0).sin() + 0.4 * (((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5))
            .collect();
        // The tone against the mean of the noise between 2 and 6 kHz.
        let ratio = |y: &[f32]| {
            let noise: f32 = (0..80).map(|i| band_energy(y, 2000.0 + i as f32 * 50.0)).sum::<f32>() / 80.0;
            band_energy(y, 440.0) / noise.max(1e-20)
        };
        let dry = run(2048, &x, &off());
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Grow, on: true, amount: 1.0, a: 1.0, b: 0.5 };
        let y = run(2048, &x, &s);
        let (d, e) = (ratio(&dry[n / 2..]), ratio(&y[n / 2..]));
        assert!(e > d * 4.0, "tone/noise dry {d:.1} eroded {e:.1}");
    }

    #[test]
    fn feedback_repeats_on_the_beat() {
        // 120 BPM; a short burst, then silence. 1/4 = 0.5 s: echoes at +0.5 s, +1.0 s …
        let n = 48_000 * 3;
        let mut x = vec![0.0; n];
        for (i, v) in x.iter_mut().enumerate().take(4800) {
            *v = 0.4 * (TAU * 500.0 * i as f32 / 48_000.0).sin();
        }
        let mut s = off();
        let quarter = (3.5 / 7.0) as f32;
        s[0] = SlotSettings { fx: Fx::Feedback, on: true, amount: 1.0, a: quarter, b: 0.8 };
        let y = run(2048, &x, &s);
        let lat = latency_for(2048);
        let e = |from: usize, to: usize| y[from + lat..(to + lat).min(n)].iter().map(|v| v * v).sum::<f32>();
        let first = e(24_000 + 1200, 24_000 + 3600);
        let gap = e(12_000, 20_000);
        let second = e(48_000 + 1200, 48_000 + 3600);
        assert!(first > gap * 30.0, "first echo {first} vs gap {gap}");
        assert!(second > gap * 10.0 && second < first, "second echo {second}, first {first}");
    }

    #[test]
    fn feedback_climbs_with_shift_before_it() {
        // Shift +7 st, then Feedback: each echo is a fifth higher than the one before.
        let n = 48_000 * 3;
        let mut x = vec![0.0; n];
        for (i, v) in x.iter_mut().enumerate().take(4800) {
            *v = 0.4 * (TAU * 300.0 * i as f32 / 48_000.0).sin();
        }
        let mut s = off();
        let a_fifth = 0.5 + 7.0 / 48.0;
        s[0] = SlotSettings { fx: Fx::Shift, on: true, amount: 1.0, a: a_fifth, b: 0.5 };
        s[1] = SlotSettings { fx: Fx::Feedback, on: true, amount: 1.0, a: 0.5, b: 0.8 };
        let y = run(2048, &x, &s);
        let lat = latency_for(2048);
        let seg = |at: usize| &y[at + lat + 600..at + lat + 4200];
        let fifth = 300.0 * 1.4983;
        let second = seg(48_000);
        // The second echo has gone through Shift three times: 300 → 449 → 673 → 1009 Hz.
        let up3 = band_energy(second, fifth * 1.4983 * 1.4983);
        let up1 = band_energy(second, fifth);
        assert!(up3 > up1 * 10.0, "second echo: up three fifths {up3}, one fifth {up1}");
    }

    #[test]
    fn feedback_at_max_does_not_run_away() {
        let n = 48_000 * 60;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let beat = (i % 24_000) as f32 / 48_000.0;
                let kick = (TAU * (50.0 + 100.0 * (-beat * 30.0).exp()) * beat).sin() * (-beat * 9.0).exp() * 0.5;
                let hat = (((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * (-((i % 12_000) as f32 / 48_000.0) * 40.0).exp() * 0.3;
                kick + hat
            })
            .collect();
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Feedback, on: true, amount: 1.0, a: 0.2, b: 1.0 };
        let y = run(2048, &x, &s);
        let first = rms(&y[48_000 * 5..48_000 * 10]);
        let last = rms(&y[48_000 * 55..]);
        let peak = y.iter().fold(0f32, |p, v| p.max(v.abs()));
        assert!(last < first * 2.0 && peak < 4.0, "first {first} last {last} peak {peak}");
    }

    #[test]
    fn datamosh_moves_the_pad_with_the_vibrato() {
        // 2 s of a vibrato tone, then a steady tone. Key = 2 bars (4 s at 120 BPM),
        // so the vibrato is recorded at the key and replayed onto the steady tone.
        let n = 48_000 * 4;
        let mut ph = 0.0f32;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                let f = if t < 2.0 { 440.0 * (1.0 + 0.06 * (TAU * 5.0 * t).sin()) } else { 330.0 };
                ph += TAU * f / 48_000.0;
                0.3 * ph.sin()
            })
            .collect();
        let mut s = off();
        s[0] = SlotSettings { fx: Fx::Datamosh, on: true, amount: 1.0, a: 1.0, b: 1.0 };
        let y = run(2048, &x, &s);
        let dry = run(2048, &x, &off());
        let lat = latency_for(2048);
        let tail = |v: &[f32]| v[48_000 * 2 + lat + 4800..n].to_vec();
        let (yt, dt) = (tail(&y), tail(&dry));
        // The steady tone is no longer steady: less of it stays at 330 Hz.
        let kept = band_energy(&yt, 330.0) / band_energy(&dt, 330.0);
        assert!(kept < 0.7, "330 Hz kept {kept:.2}");
    }

    #[test]
    fn every_effect_stays_finite() {
        let n = 24_000;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.0;
                0.3 * (TAU * 220.0 * t).sin() + 0.2 * (TAU * 1250.0 * t).sin() * ((i / 3000) % 2) as f32
            })
            .collect();
        for fx in Fx::ALL {
            for (a, b) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.9, 0.1)] {
                let s = [SlotSettings { fx, on: true, amount: 1.0, a, b }; SLOTS];
                let y = run(1024, &x, &s);
                assert!(y.iter().all(|v| v.is_finite()), "{fx:?} {a} {b}");
                let peak = y.iter().fold(0.0f32, |p, v| p.max(v.abs()));
                assert!(peak < 8.0, "{fx:?} {a} {b}: peak {peak}");
            }
        }
    }
}

#[cfg(test)]
mod speed {
    use super::*;

    /// `cargo test --release speed -- --ignored --nocapture`: CPU use per channel.
    #[test]
    #[ignore]
    fn realtime_factor() {
        for (fx, name) in [(Fx::Off, "off"), (Fx::Blur, "blur"), (Fx::Rotate, "rotate"), (Fx::PixelSort, "sort"), (Fx::Edge, "edge"), (Fx::Mask, "mask"), (Fx::Swirl, "swirl"), (Fx::Grow, "grow"), (Fx::Feedback, "echo"), (Fx::Datamosh, "mosh")] {
            let s = [SlotSettings { fx, on: true, amount: 1.0, a: 0.7, b: 0.6 }; SLOTS];
            let n = 48_000 * 10;
            let x: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.05).sin() * 0.3 + ((i * 7919 % 1000) as f32 / 1000.0 - 0.5) * 0.1).collect();
            let t0 = std::time::Instant::now();
            let acc: f32 = super::tests::run(2048, &x, &s).iter().sum();
            let secs = t0.elapsed().as_secs_f32();
            println!("{name:>7} ×4 slots: {:.1}% of one core per channel ({acc:.1})", secs / 10.0 * 100.0);
        }
    }
}

#[cfg(test)]
mod crest_probe {
    use super::*;
    #[test]
    #[ignore]
    fn mask_add_crest() {
        let n = 48_000 * 2;
        let x: Vec<f32> = (0..n).map(|i| 0.3 * (TAU * 220.0 * i as f32 / 48_000.0).sin()).collect();
        let mut s = [SlotSettings { fx: Fx::Off, on: true, amount: 1.0, a: 0.5, b: 1.0 }; SLOTS];
        s[0].fx = Fx::Mask;
        let y = super::tests::run(2048, &x, &s);
        let t = &y[n / 2..];
        let rms = (t.iter().map(|v| v * v).sum::<f32>() / t.len() as f32).sqrt();
        let peak = t.iter().fold(0f32, |p, v| p.max(v.abs()));
        println!("rms {rms:.3} peak {peak:.3} crest {:.1}", peak / rms);
    }

    /// Renders a file through the engine, for videos: RASTER_RENDER_IN / _OUT are raw mono f32
    /// files at 48 kHz, RASTER_RENDER_SLOTS is "fx:a:b:mix,..." (fx by its id). The output is
    /// delayed by `latency_for(m)`. Run with `cargo test --release render_file -- --ignored`.
    #[test]
    #[ignore]
    fn render_file() {
        use crate::fx::Fx;
        use nih_plug::prelude::Enum;
        let (Ok(inp), Ok(out)) = (std::env::var("RASTER_RENDER_IN"), std::env::var("RASTER_RENDER_OUT")) else { return };
        let m = std::env::var("RASTER_RENDER_M").ok().and_then(|v| v.parse().ok()).unwrap_or(2048);
        let bytes = std::fs::read(&inp).unwrap();
        let input: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let mut s = [SlotSettings { fx: Fx::Off, on: true, amount: 1.0, a: 0.5, b: 0.5 }; SLOTS];
        let ids = Fx::ids().unwrap();
        for (i, slot) in std::env::var("RASTER_RENDER_SLOTS").unwrap_or_default().split(',').filter(|x| !x.is_empty()).enumerate() {
            let f: Vec<&str> = slot.split(':').collect();
            let fx = Fx::from_index(ids.iter().position(|id| *id == f[0]).expect(f[0]));
            let num = |k: usize, d: f32| f.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
            s[i] = SlotSettings { fx, on: true, a: num(1, 0.5), b: num(2, 0.5), amount: num(3, 1.0) };
        }
        let y = super::tests::run(m, &input, &s);
        std::fs::write(&out, y.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        println!("latency {}", latency_for(m));
    }
}
