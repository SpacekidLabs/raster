//! The picture and the image effects.
//!
//! The picture is a rolling spectrogram: one column per hop, one row per FFT bin, each
//! pixel a brightness 0..1 (−100 dB .. +12 dB). Effects work on brightness, as an image
//! editor would, and read the picture in "musical" coordinates where it matters
//! (octaves up the side, columns along the bottom).
//!
//! Each of the four slots reads the previous stage's picture and writes column `c`,
//! `LOOK` columns behind the newest one it has, so it can see a little of the future
//! (edges, rotations) and as much of the past as `HISTORY` keeps.

use nih_plug::prelude::Enum;

pub const MAX_M: usize = 2048;
pub const MAX_BINS: usize = MAX_M / 2 + 1;
/// Columns kept per stage.
pub const HISTORY: usize = 256;
/// Columns each slot looks ahead.
pub const LOOK: usize = 2;
pub const SLOTS: usize = 4;
/// How far back an effect may read, in columns from the column it writes.
pub const MAX_PAST: f32 = (HISTORY - SLOTS * LOOK - 8) as f32;

pub const DB_FLOOR: f32 = -100.0;
pub const DB_RANGE: f32 = 112.0;
/// Bottom of the musical frequency axis.
pub const F_LOW: f32 = 20.0;
/// Columns per octave when the picture is turned (Rotate).
const COLS_PER_OCT: f32 = 16.0;
const BANDS: usize = 16;
/// Brightness a shut stamp cell takes away in filter mode: 60 dB.
const MASK_DEPTH: f32 = 60.0 / DB_RANGE;
/// Brightness a fully open stamp cell adds in Mask's add mode.
const MASK_ADD: f32 = 0.82;
/// Depth of the texture in added sound (brightness; 0.1 ≈ 11 dB).
const MASK_GRAIN: f32 = 0.25;
/// Swirl's reach: 1.5 octaves up and down, and three columns of time per sixteenth of an octave.
const SWIRL_R: f32 = 1.5 * COLS_PER_OCT;
const SWIRL_TIME: f32 = 3.0;
/// Grow's largest radius in bins, and along time in columns (columns overlap 8×, so it
/// takes about four of them to reach a new frame).
const GROW_MAX: f32 = 6.0;
const GROW_TIME: f32 = 4.0;
const GROW_COLS: usize = 32;
/// Datamosh: the log-pitch grid motion is measured on (steps per octave, size), the search
/// range in steps, how many columns of motion a key can hold, and how fast a push fades.
const MOSH_PER_OCT: f32 = 48.0;
const MOSH_GRID: usize = 512;
const MOSH_SEARCH: i32 = 8;
pub const MOSH_COLS: usize = 2048;
const MOSH_LEAK: f32 = 0.97;

#[inline]
fn hash(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

#[inline]
pub fn db_to_v(db: f32) -> f32 {
    ((db - DB_FLOOR) / DB_RANGE).clamp(0.0, 1.0)
}
#[inline]
pub fn v_to_db(v: f32) -> f32 {
    DB_FLOOR + v * DB_RANGE
}
/// Brightness to power, relative to 0 dB (silence below the floor is 0).
#[inline]
pub fn v_to_power(v: f32) -> f32 {
    if v <= 0.0 {
        0.0
    } else {
        10f32.powf(v_to_db(v) / 10.0)
    }
}
#[inline]
pub fn power_to_v(p: f32) -> f32 {
    // Under −100 dB (with some room for rounding) is black.
    if p < 0.99e-10 {
        return 0.0;
    }
    db_to_v(10.0 * p.log10())
}

#[derive(Enum, PartialEq, Eq, Clone, Copy, Debug)]
pub enum Fx {
    #[id = "off"]
    #[name = "Off"]
    Off,
    #[id = "blur"]
    #[name = "Blur"]
    Blur,
    #[id = "sharpen"]
    #[name = "Sharpen"]
    Sharpen,
    #[id = "edge"]
    #[name = "Edge"]
    Edge,
    #[id = "shift"]
    #[name = "Shift"]
    Shift,
    #[id = "shear"]
    #[name = "Shear"]
    Shear,
    #[id = "rotate"]
    #[name = "Rotate"]
    Rotate,
    #[id = "mirror"]
    #[name = "Mirror"]
    Mirror,
    #[id = "pixelsort"]
    #[name = "Pixel Sort"]
    PixelSort,
    #[id = "shuffle"]
    #[name = "Shuffle"]
    Shuffle,
    #[id = "posterize"]
    #[name = "Posterize"]
    Posterize,
    #[id = "mask"]
    #[name = "Mask"]
    Mask,
    #[id = "swirl"]
    #[name = "Swirl"]
    Swirl,
    #[id = "grow"]
    #[name = "Grow"]
    Grow,
    #[id = "feedback"]
    #[name = "Feedback"]
    Feedback,
    #[id = "datamosh"]
    #[name = "Datamosh"]
    Datamosh,
}

impl Fx {
    pub const ALL: [Fx; 16] = [
        Fx::Off,
        Fx::Blur,
        Fx::Sharpen,
        Fx::Edge,
        Fx::Shift,
        Fx::Shear,
        Fx::Rotate,
        Fx::Mirror,
        Fx::PixelSort,
        Fx::Shuffle,
        Fx::Posterize,
        Fx::Mask,
        Fx::Swirl,
        Fx::Grow,
        Fx::Feedback,
        Fx::Datamosh,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Fx::Off => "Off",
            Fx::Blur => "Blur",
            Fx::Sharpen => "Sharpen",
            Fx::Edge => "Edge",
            Fx::Shift => "Shift",
            Fx::Shear => "Shear",
            Fx::Rotate => "Rotate",
            Fx::Mirror => "Mirror",
            Fx::PixelSort => "Pixel Sort",
            Fx::Shuffle => "Shuffle",
            Fx::Posterize => "Posterize",
            Fx::Mask => "Mask",
            Fx::Swirl => "Swirl",
            Fx::Grow => "Grow",
            Fx::Feedback => "Feedback",
            Fx::Datamosh => "Datamosh",
        }
    }

    /// One line on what it does, for the editor.
    pub fn help(self) -> &'static str {
        match self {
            Fx::Off => "empty slot.",
            Fx::Blur => "smear the picture: in time (a tail) and in pitch (a wash).",
            Fx::Sharpen => "unsharp mask: hits and partials stand out from their surroundings.",
            Fx::Edge => "keep only where the picture changes: onsets, or the outlines of partials.",
            Fx::Shift => "move the picture up or down: in semitones, or in Hz (inharmonic).",
            Fx::Shear => "slant the picture: highs or lows arrive later.",
            Fx::Rotate => "turn and zoom the picture around a corner.",
            Fx::Mirror => "reflect the picture around a frequency.",
            Fx::PixelSort => "sort bright runs in each column: energy climbs to the top of each run.",
            Fx::Shuffle => "bands of the picture jump to other moments in the last second.",
            Fx::Posterize => "fewer brightness steps; a gate removes the dim part.",
            Fx::Mask => "a painted stamp that repeats in time with the song: it filters, or adds sound.",
            Fx::Swirl => "twist the picture around a pitch: sounds near it spiral into the past.",
            Fx::Grow => "dilate (fat, smeared partials) or erode (noise goes, steady lines stay).",
            Fx::Feedback => "an echo sent back to slot 1: the slots before this one edit every repeat again.",
            Fx::Datamosh => "the motion at each key (in time with the song) keeps pushing the sound after it.",
        }
    }

    /// Names of knobs A and B.
    pub fn knob_names(self) -> (&'static str, &'static str) {
        match self {
            Fx::Off => ("A", "B"),
            Fx::Blur => ("Time", "Pitch"),
            Fx::Sharpen => ("Amount", "Radius"),
            Fx::Edge => ("Gain", "Direction"),
            Fx::Shift => ("Pitch", "Hz"),
            Fx::Shear => ("Slant", "Curve"),
            Fx::Rotate => ("Angle", "Zoom"),
            Fx::Mirror => ("Pivot", "Below"),
            Fx::PixelSort => ("Threshold", "Length"),
            Fx::Shuffle => ("Block", "Chance"),
            Fx::Posterize => ("Steps", "Gate"),
            Fx::Mask => ("Length", "Mode"),
            Fx::Swirl => ("Twist", "Centre"),
            Fx::Grow => ("Grow", "Shape"),
            Fx::Feedback => ("Time", "Repeats"),
            Fx::Datamosh => ("Key", "Strength"),
        }
    }

    /// Knob A and B values as text.
    pub fn format(self, which: usize, v: f32) -> String {
        let m = Mapped::new(self, if which == 0 { v } else { 0.5 }, if which == 1 { v } else { 0.5 });
        match (self, which) {
            (Fx::Blur, 0) => format!("{:.0} ms", m.blur_tau * 1000.0),
            (Fx::Blur, _) => format!("{:.1} st", m.blur_st),
            (Fx::Sharpen, 0) => format!("{:.0}%", v * 100.0),
            (Fx::Sharpen, _) => format!("{:.1} st", m.sharp_st),
            (Fx::Edge, 0) => format!("×{:.1}", m.edge_gain),
            (Fx::Edge, _) => {
                if v < 0.34 {
                    format!("time {:.0}%", (1.0 - v) * 100.0)
                } else if v > 0.66 {
                    format!("pitch {:.0}%", v * 100.0)
                } else {
                    "both".into()
                }
            }
            (Fx::Shift, 0) => format!("{:+.1} st", m.shift_st),
            (Fx::Shift, _) => format!("{:+.0} Hz", m.shift_hz),
            (Fx::Shear, 0) => {
                if m.slant >= 0.0 {
                    format!("highs {:.0}%", m.slant * 100.0)
                } else {
                    format!("lows {:.0}%", -m.slant * 100.0)
                }
            }
            (Fx::Shear, _) => format!("^{:.2}", m.curve),
            (Fx::Rotate, 0) => format!("{:+.0}°", m.angle.to_degrees()),
            (Fx::Rotate, _) => format!("×{:.2}", m.zoom),
            (Fx::Mirror, 0) => hz_text(F_LOW * m.pivot_oct.exp2()),
            (Fx::Mirror, _) => format!("{:.0}%", v * 100.0),
            (Fx::PixelSort, 0) => format!("{:.0} dB", v_to_db(v)),
            (Fx::PixelSort, _) => format!("{:.0} st", m.sort_st),
            (Fx::Shuffle, 0) => format!("{} cols", m.block),
            (Fx::Shuffle, _) => format!("{:.0}%", v * 100.0),
            (Fx::Posterize, 0) => format!("{} steps", m.levels),
            (Fx::Posterize, _) => format!("{:.0} dB", v_to_db(m.gate)),
            (Fx::Mask, 0) => crate::stamp::length_text(v).to_string(),
            (Fx::Mask, _) => {
                if v < 0.02 {
                    "filter".into()
                } else if v > 0.98 {
                    "add".into()
                } else {
                    format!("add {:.0}%", v * 100.0)
                }
            }
            (Fx::Swirl, 0) => format!("{:+.0}°", m.twist.to_degrees()),
            (Fx::Swirl, _) => hz_text(F_LOW * m.swirl_oct.exp2()),
            (Fx::Grow, 0) => {
                if m.grow.abs() < 0.02 {
                    "off".into()
                } else if m.grow < 0.0 {
                    format!("dilate {:.0}%", -m.grow * 100.0)
                } else {
                    format!("erode {:.0}%", m.grow * 100.0)
                }
            }
            (Fx::Grow, _) => {
                if v < 0.4 {
                    "tall".into()
                } else if v > 0.6 {
                    "wide".into()
                } else {
                    "round".into()
                }
            }
            (Fx::Feedback, 0) => FEEDBACK_TIMES[step(v, FEEDBACK_TIMES.len())].0.into(),
            (Fx::Feedback, _) => format!("{:.0}%", feedback_gain(v) * 100.0),
            (Fx::Datamosh, 0) => MOSH_TIMES[step(v, MOSH_TIMES.len())].0.into(),
            (Fx::Datamosh, _) => format!("{:.0}%", v * 100.0),
            _ => format!("{:.0}%", v * 100.0),
        }
    }
}

fn hz_text(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{:.1} kHz", hz / 1000.0)
    } else {
        format!("{:.0} Hz", hz)
    }
}

/// Which of `n` steps a knob at `v` (0..1) picks.
#[inline]
pub fn step(v: f32, n: usize) -> usize {
    ((v.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1)
}

/// Feedback's delay times: (text, beats, or bars if the bool is set).
pub const FEEDBACK_TIMES: [(&str, f64, bool); 7] = [
    ("1/16", 0.25, false),
    ("1/8", 0.5, false),
    ("1/8 dot", 0.75, false),
    ("1/4", 1.0, false),
    ("1/4 dot", 1.5, false),
    ("1/2", 2.0, false),
    ("1 bar", 1.0, true),
];

/// Datamosh's key lengths.
pub const MOSH_TIMES: [(&str, f64, bool); 6] = [
    ("1/16", 0.25, false),
    ("1/8", 0.5, false),
    ("1/4", 1.0, false),
    ("1/2", 2.0, false),
    ("1 bar", 1.0, true),
    ("2 bars", 2.0, true),
];

/// A synced time in beats.
pub fn synced_beats(t: (&str, f64, bool), bar_beats: f64) -> f64 {
    if t.2 {
        t.1 * bar_beats
    } else {
        t.1
    }
}

/// Feedback's loop gain for knob B (never 1).
#[inline]
pub fn feedback_gain(b: f32) -> f32 {
    b.clamp(0.0, 1.0) * 0.95
}

/// Knob A and B turned into each effect's own units.
pub struct Mapped {
    pub blur_tau: f32,
    pub blur_st: f32,
    pub sharp_st: f32,
    pub edge_gain: f32,
    pub shift_st: f32,
    pub shift_hz: f32,
    pub slant: f32,
    pub curve: f32,
    pub angle: f32,
    pub zoom: f32,
    pub pivot_oct: f32,
    pub sort_st: f32,
    pub block: usize,
    pub levels: u32,
    pub gate: f32,
    pub twist: f32,
    pub swirl_oct: f32,
    /// −1 (dilate) … +1 (erode).
    pub grow: f32,
}

impl Mapped {
    pub fn new(fx: Fx, a: f32, b: f32) -> Self {
        let _ = fx;
        let bip = |x: f32| (x - 0.5) * 2.0;
        let hz = bip(b);
        Self {
            blur_tau: a * a * 3.0,
            blur_st: b * 24.0,
            sharp_st: 0.5 + b * 11.5,
            edge_gain: 1.0 + a * a * 23.0,
            shift_st: bip(a) * 24.0,
            shift_hz: hz.signum() * hz * hz * 2000.0,
            slant: bip(a),
            curve: (bip(b) * 2.0).exp2(),
            angle: bip(a) * std::f32::consts::FRAC_PI_4,
            zoom: bip(b).exp2(),
            pivot_oct: (50.0f32 / F_LOW).log2() + a * (10_000.0f32 / 50.0).log2(),
            sort_st: 1.0 + b * 47.0,
            block: 2 + (a * a * 62.0).round() as usize,
            levels: 2 + ((1.0 - a) * (1.0 - a) * 30.0).round() as u32,
            gate: b * 0.8,
            twist: bip(a) * std::f32::consts::TAU,
            swirl_oct: b * (20_000.0f32 / F_LOW).log2(),
            grow: bip(a),
        }
    }
}

/// Frequency layout of the current FFT size.
pub struct Geo {
    pub bins: usize,
    pub bin_hz: f32,
    pub hop_s: f32,
    /// log2(f / F_LOW) of each bin (bin 0 counted as half a bin).
    pub oct: Vec<f32>,
    pub oct_max: f32,
    /// Goes up with every change, so that what was worked out for another layout is made again.
    version: u32,
    /// Each bin's band (Shuffle, Datamosh).
    band: Vec<u8>,
    /// Each bin's place in a stamp's column.
    stamp: Vec<crate::stamp::Row>,
    /// Datamosh's grid: the two bins each point lies between, and how far along.
    grid: Vec<(u16, u16, f32)>,
}

impl Geo {
    pub fn new() -> Self {
        Self {
            bins: 0,
            bin_hz: 1.0,
            hop_s: 0.0,
            oct: vec![0.0; MAX_BINS],
            oct_max: 1.0,
            version: 0,
            band: vec![0; MAX_BINS],
            stamp: vec![Default::default(); MAX_BINS],
            grid: vec![(0, 0, 0.0); MOSH_GRID],
        }
    }
    pub fn configure(&mut self, m: usize, hop: usize, sr: f32) {
        self.bins = m / 2 + 1;
        self.bin_hz = sr / m as f32;
        self.hop_s = hop as f32 / sr;
        for k in 0..self.bins {
            let f = (k as f32).max(0.5) * self.bin_hz;
            self.oct[k] = (f / F_LOW).log2();
        }
        self.oct_max = self.oct[self.bins - 1];
        self.version = self.version.wrapping_add(1);
        let span = self.oct_max / BANDS as f32;
        for k in 0..self.bins {
            self.band[k] = ((self.oct[k].max(0.0) / span) as usize).min(BANDS - 1) as u8;
            self.stamp[k] = crate::stamp::row(self.oct[k]);
        }
        for i in 0..grid_len(self) {
            let k = self.bin_of_oct(i as f32 / MOSH_PER_OCT).min((self.bins - 1) as f32);
            let k0 = k.floor() as usize;
            self.grid[i] = (k0 as u16, (k0 + 1).min(self.bins - 1) as u16, k - k0 as f32);
        }
    }
    /// Fractional bin of an octave position.
    #[inline]
    pub fn bin_of_oct(&self, o: f32) -> f32 {
        F_LOW * o.exp2() / self.bin_hz
    }
}

/// One stage's picture: `HISTORY` columns of `MAX_BINS`, addressed by absolute column number.
pub struct Ring {
    data: Vec<f32>,
}

impl Ring {
    pub fn new() -> Self {
        Self { data: vec![0.0; HISTORY * MAX_BINS] }
    }
    #[inline]
    pub fn col(&self, t: u64) -> &[f32] {
        let i = (t % HISTORY as u64) as usize * MAX_BINS;
        &self.data[i..i + MAX_BINS]
    }
    #[inline]
    pub fn col_mut(&mut self, t: u64) -> &mut [f32] {
        let i = (t % HISTORY as u64) as usize * MAX_BINS;
        &mut self.data[i..i + MAX_BINS]
    }
    pub fn clear(&mut self) {
        self.data.iter_mut().for_each(|x| *x = 0.0);
    }
    /// Bilinear read at column `c + dt` (dt ≤ look-ahead) and fractional bin `k`.
    #[inline]
    pub fn sample(&self, c: u64, dt: f32, k: f32, bins: usize) -> f32 {
        self.at(c, Place::new(dt, k, bins))
    }
    #[inline]
    fn at(&self, c: u64, p: Place) -> f32 {
        if p.k0 == Place::OUTSIDE {
            return 0.0;
        }
        let (k0, k1) = (p.k0 as usize, p.k1 as usize);
        let ta = (c as i64 + p.t0 as i64) as u64;
        let a = self.col(ta);
        let va = a[k0] + (a[k1] - a[k0]) * p.fk;
        if p.ft <= 0.0 {
            return va;
        }
        let b = self.col(ta + 1);
        let vb = b[k0] + (b[k1] - b[k0]) * p.fk;
        va + (vb - va) * p.ft
    }
}

/// A place in the picture between four pixels, seen from the column being written.
#[derive(Clone, Copy, Default)]
struct Place {
    /// The bins below and above, and how far between.
    k0: u16,
    k1: u16,
    fk: f32,
    /// The column before, and how far to the next.
    t0: i16,
    ft: f32,
}

impl Place {
    /// `k0` of a place above or below the picture.
    const OUTSIDE: u16 = u16::MAX;

    #[inline]
    fn new(dt: f32, k: f32, bins: usize) -> Self {
        if k < 0.0 || k > (bins - 1) as f32 {
            return Self { k0: Self::OUTSIDE, ..Self::default() };
        }
        let dt = dt.clamp(-MAX_PAST, LOOK as f32);
        let t0 = dt.floor();
        let k0 = k.floor() as usize;
        Self { k0: k0 as u16, k1: (k0 + 1).min(bins - 1) as u16, fk: k - k0 as f32, t0: t0 as i16, ft: dt - t0 }
    }
}

/// Where a slot's column sits in the song, and what else the slot may need.
pub struct SlotCtx<'a> {
    /// This slot's stamp (Mask).
    pub stamp: &'a [u8],
    /// Song position of the column, in beats, and beats per bar.
    pub at_beat: f64,
    pub bar_beats: f64,
    /// Columns per beat at the current tempo.
    pub cols_per_beat: f64,
    /// Goes up by one each time Mosh is pressed.
    pub mosh: u32,
    /// 1 while a sound comes in, 0 a moment after it: nothing may be added over silence.
    pub playing: f32,
}

/// What one slot does this hop.
#[derive(Clone, Copy)]
pub struct SlotSettings {
    pub fx: Fx,
    pub on: bool,
    pub amount: f32,
    pub a: f32,
    pub b: f32,
}

/// One slot's working state.
pub struct Slot {
    last_fx: Fx,
    iir: Vec<f32>,
    prefix: Vec<f32>,
    tmp: Vec<f32>,
    /// A column as power (Blur works on power, so a smear keeps its energy).
    power: Vec<f32>,
    /// Where each pixel comes from (Shift, Shear, Rotate, Mirror, Swirl), and the settings and
    /// layout that is for: it changes only when a knob moves.
    places: Vec<Place>,
    places_for: Option<(Fx, [u32; 2], u32)>,
    /// `freq_blur`'s reach at each bin, and the width and layout that is for.
    reach: Vec<(u16, u16)>,
    reach_for: Option<(u32, u32)>,
    band_start: [u64; BANDS],
    band_back: [f32; BANDS],
    rng: u32,
    /// Grow: each column after its pass along pitch, and the newest column done.
    grow: Vec<f32>,
    grow_last: u64,
    /// Datamosh: the column on the log-pitch grid, now and one before, the motion recorded
    /// since the key, the key's count and column, and each band's push.
    mosh_cur: Vec<f32>,
    mosh_prev: Vec<f32>,
    mosh_rec: Vec<[f32; BANDS]>,
    mosh_key: i64,
    mosh_count: u32,
    mosh_start: u64,
    mosh_len: usize,
    mosh_push: [f32; BANDS],
}

impl Slot {
    pub fn new(seed: u32) -> Self {
        Self {
            last_fx: Fx::Off,
            iir: vec![0.0; MAX_BINS],
            prefix: vec![0.0; MAX_BINS + 1],
            tmp: vec![0.0; MAX_BINS],
            power: vec![0.0; MAX_BINS],
            places: vec![Place::default(); MAX_BINS],
            places_for: None,
            reach: vec![(0, 0); MAX_BINS],
            reach_for: None,
            band_start: [0; BANDS],
            band_back: [0.0; BANDS],
            rng: seed | 1,
            grow: vec![0.0; GROW_COLS * MAX_BINS],
            grow_last: 0,
            mosh_cur: vec![0.0; MOSH_GRID],
            mosh_prev: vec![0.0; MOSH_GRID],
            mosh_rec: vec![[0.0; BANDS]; MOSH_COLS],
            mosh_key: i64::MIN,
            mosh_count: 0,
            mosh_start: 0,
            mosh_len: 1,
            mosh_push: [0.0; BANDS],
        }
    }

    pub fn reset(&mut self) {
        self.iir.iter_mut().for_each(|x| *x = 0.0);
        self.band_start = [0; BANDS];
        self.band_back = [0.0; BANDS];
        self.grow_last = 0;
        self.mosh_key = i64::MIN;
        self.mosh_push = [0.0; BANDS];
        self.mosh_len = 1;
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x as f32 / u32::MAX as f32
    }

    /// Box-blur column `src` over ±`st`/2 semitones into `self.tmp`.
    fn freq_blur(&mut self, src: &[f32], st: f32, geo: &Geo) {
        let bins = geo.bins;
        if st < 0.05 {
            self.tmp[..bins].copy_from_slice(&src[..bins]);
            return;
        }
        if self.reach_for != Some((st.to_bits(), geo.version)) {
            self.reach_for = Some((st.to_bits(), geo.version));
            let r = (st / 24.0).exp2();
            for k in 0..bins {
                let kf = k as f32;
                let lo = ((kf / r).floor() as usize).min(k);
                let hi = ((kf * r).ceil() as usize).clamp(k, bins - 1);
                self.reach[k] = (lo as u16, hi as u16 + 1);
            }
        }
        let mut sum = 0.0;
        self.prefix[0] = 0.0;
        for (p, v) in self.prefix[1..=bins].iter_mut().zip(&src[..bins]) {
            sum += v;
            *p = sum;
        }
        for (y, &(lo, hi)) in self.tmp[..bins].iter_mut().zip(&self.reach[..bins]) {
            *y = (self.prefix[hi as usize] - self.prefix[lo as usize]) / (hi - lo) as f32;
        }
    }

    /// Makes `places` for these settings, unless they are still the ones of the last column.
    fn aim(&mut self, s: &SlotSettings, geo: &Geo, from: impl Fn(usize) -> (f32, f32)) {
        let now = Some((s.fx, [s.a.to_bits(), s.b.to_bits()], geo.version));
        if self.places_for != now {
            self.places_for = now;
            for (k, p) in self.places[..geo.bins].iter_mut().enumerate() {
                let (dt, sk) = from(k);
                *p = Place::new(dt, sk, geo.bins);
            }
        }
    }

    /// Each pixel of the column from its place.
    fn fetch(&self, inp: &Ring, c: u64, out: &mut [f32]) {
        for (y, p) in out.iter_mut().zip(&self.places) {
            *y = inp.at(c, *p);
        }
    }

    /// Grow's pass along pitch for column `j`: the max (dilate) or min (erode) over ±`rf` bins.
    fn grow_column(&mut self, inp: &Ring, j: u64, rf: usize, erode: bool, bins: usize) {
        let src = inp.col(j);
        let i = (j % GROW_COLS as u64) as usize * MAX_BINS;
        let dst = &mut self.grow[i..i + bins];
        let src = &src[..bins];
        for (d, v) in dst.iter_mut().zip(src) {
            *d = if erode { v.min(1.0) } else { v.max(0.0) };
        }
        for r in 1..=rf {
            merge(&mut dst[r..], src, erode);
            merge(dst, &src[r..], erode);
        }
    }

    /// Column `src` on Datamosh's log-pitch grid.
    fn to_grid(src: &[f32], geo: &Geo, dst: &mut [f32]) {
        for (d, &(k0, k1, f)) in dst.iter_mut().zip(&geo.grid[..grid_len(geo)]) {
            let (a, b) = (src[k0 as usize], src[k1 as usize]);
            *d = a + (b - a) * f;
        }
    }

    /// The pitch motion of each band from the last column to this one, in grid steps
    /// (block matching, refined between steps; 0 where the band is too quiet to tell).
    fn measure_motion(&self, geo: &Geo) -> [f32; BANDS] {
        let n = grid_len(geo);
        let mut motion = [0.0; BANDS];
        for (b, m) in motion.iter_mut().enumerate() {
            let lo = b * n / BANDS;
            let hi = ((b + 1) * n / BANDS).max(lo + 1);
            let cur = &self.mosh_cur[lo..hi];
            if cur.iter().fold(0.0f32, |a, &v| a.max(v)) < 0.35 {
                continue;
            }
            let mut err = [0.0f32; (2 * MOSH_SEARCH + 1) as usize];
            for (di, e) in err.iter_mut().enumerate() {
                let d = di as i32 - MOSH_SEARCH;
                let mut sum = 0.0;
                for i in lo..hi {
                    let j = (i as i32 - d).clamp(0, n as i32 - 1) as usize;
                    sum += (self.mosh_cur[i] - self.mosh_prev[j]).abs();
                }
                *e = sum;
            }
            let best = (0..err.len()).min_by(|&x, &y| err[x].total_cmp(&err[y])).unwrap_or(MOSH_SEARCH as usize);
            // A flat error (no clear match) means no motion.
            if err[best] >= err[MOSH_SEARCH as usize] * 0.98 {
                continue;
            }
            let mut d = best as f32 - MOSH_SEARCH as f32;
            if best > 0 && best + 1 < err.len() {
                let (l, c, r) = (err[best - 1], err[best], err[best + 1]);
                let den = l - 2.0 * c + r;
                if den > 1e-6 {
                    d += (0.5 * (l - r) / den).clamp(-0.5, 0.5);
                }
            }
            *m = d;
        }
        motion
    }

    /// Write column `c` of `out` from `inp`. `inp` holds columns up to `c + LOOK`.
    pub fn process(&mut self, s: SlotSettings, inp: &Ring, out: &mut [f32], c: u64, geo: &Geo, ctx: &SlotCtx) {
        let bins = geo.bins;
        let src = inp.col(c);
        if s.fx != self.last_fx {
            self.reset();
            // Start a smear from the present, not from silence.
            if s.fx == Fx::Blur {
                for k in 0..bins {
                    self.iir[k] = v_to_power(src[k]);
                }
            } else {
                self.iir[..bins].copy_from_slice(&src[..bins]);
            }
            self.last_fx = s.fx;
        }
        if !s.on || s.fx == Fx::Off || s.amount <= 0.0 {
            out[..bins].copy_from_slice(&src[..bins]);
            return;
        }
        let m = Mapped::new(s.fx, s.a, s.b);
        match s.fx {
            Fx::Off => {}
            Fx::Blur => {
                // On power, not brightness: averaging brightness (dB) would lose about 10 dB
                // on a long smear; a tail should keep the energy, like a reverb.
                for k in 0..bins {
                    self.power[k] = v_to_power(src[k]);
                }
                let power = std::mem::take(&mut self.power);
                self.freq_blur(&power, m.blur_st, geo);
                self.power = power;
                let coef = if m.blur_tau > 0.001 { (-geo.hop_s / m.blur_tau).exp() } else { 0.0 };
                for k in 0..bins {
                    self.iir[k] = self.iir[k] * coef + self.tmp[k] * (1.0 - coef);
                    out[k] = power_to_v(self.iir[k]);
                }
            }
            Fx::Sharpen => {
                self.freq_blur(src, m.sharp_st, geo);
                let tau = 0.02 + s.b * 0.3;
                let coef = (-geo.hop_s / tau).exp();
                let gain = s.a * 4.0;
                let (mut p_in, mut p_out) = (0.0f32, 0.0f32);
                for k in 0..bins {
                    self.iir[k] = self.iir[k] * coef + self.tmp[k] * (1.0 - coef);
                    out[k] = (src[k] + gain * (src[k] - self.iir[k])).clamp(0.0, 1.0);
                    let p = v_to_power(src[k]);
                    p_in += p;
                    p_out += if out[k] == src[k] { p } else { v_to_power(out[k]) };
                }
                // More contrast, same level: shift the column back to the energy that came in.
                if p_out > 0.0 && p_in > 0.0 {
                    let shift = 10.0 * (p_in / p_out).log10() / DB_RANGE;
                    for k in 0..bins {
                        if out[k] > 0.0 {
                            out[k] = (out[k] + shift).clamp(0.0, 1.0);
                        }
                    }
                }
            }
            Fx::Edge => {
                let p = inp.col(c - 1);
                let n = inp.col(c + 1);
                let wt = 1.0 - s.b;
                let wf = s.b;
                for k in 0..bins {
                    let lo = k.saturating_sub(1);
                    let hi = (k + 1).min(bins - 1);
                    // Sobel.
                    let gt = (n[lo] + 2.0 * n[k] + n[hi]) - (p[lo] + 2.0 * p[k] + p[hi]);
                    let gf = (p[hi] + 2.0 * src[hi] + n[hi]) - (p[lo] + 2.0 * src[lo] + n[lo]);
                    let e = ((wt * gt).powi(2) + (wf * gf).powi(2)).sqrt() * 0.25;
                    out[k] = (e * m.edge_gain).min(1.0);
                }
            }
            Fx::Shift => {
                let ratio = (m.shift_st / 12.0).exp2();
                self.aim(&s, geo, |k| {
                    let f = k as f32 * geo.bin_hz;
                    (0.0, (f / ratio - m.shift_hz) / geo.bin_hz)
                });
                self.fetch(inp, c, &mut out[..bins]);
            }
            Fx::Shear => {
                self.aim(&s, geo, |k| {
                    let pos = (geo.oct[k] / geo.oct_max).clamp(0.0, 1.0);
                    let d = if m.slant >= 0.0 {
                        m.slant * MAX_PAST * pos.powf(m.curve)
                    } else {
                        -m.slant * MAX_PAST * (1.0 - pos).powf(m.curve)
                    };
                    (-d, k as f32)
                });
                self.fetch(inp, c, &mut out[..bins]);
            }
            Fx::Rotate => {
                let (sin, cos) = m.angle.abs().sin_cos();
                let y0 = if m.angle >= 0.0 { 0.0 } else { geo.oct_max * COLS_PER_OCT };
                self.aim(&s, geo, |k| {
                    let dy = geo.oct[k] * COLS_PER_OCT - y0;
                    let sy = y0 + dy * cos / m.zoom;
                    (-dy.abs() * sin / m.zoom, geo.bin_of_oct(sy / COLS_PER_OCT))
                });
                self.fetch(inp, c, &mut out[..bins]);
            }
            Fx::Mirror => {
                self.aim(&s, geo, |k| (0.0, geo.bin_of_oct(2.0 * m.pivot_oct - geo.oct[k])));
                for k in 0..bins {
                    let mirrored = inp.at(c, self.places[k]);
                    out[k] = if geo.oct[k] >= m.pivot_oct {
                        mirrored
                    } else {
                        src[k] + (mirrored - src[k]) * s.b
                    };
                }
            }
            Fx::PixelSort => {
                out[..bins].copy_from_slice(&src[..bins]);
                let thr = s.a;
                let r = (m.sort_st / 12.0).exp2();
                let mut k = 1;
                while k < bins {
                    if out[k] <= thr {
                        k += 1;
                        continue;
                    }
                    let start = k;
                    let limit = ((start as f32 * r).ceil() as usize).max(start + 1).min(bins);
                    while k < limit && out[k] > thr {
                        k += 1;
                    }
                    out[start..k].sort_unstable_by(|x, y| x.total_cmp(y));
                }
            }
            Fx::Shuffle => {
                for band in 0..BANDS {
                    if c >= self.band_start[band] + m.block as u64 || c < self.band_start[band] {
                        // Stagger the bands so they don't all jump together.
                        let jitter = (self.rand() * m.block as f32 * 0.5) as u64;
                        self.band_start[band] = c + jitter;
                        let max_back = (MAX_PAST - m.block as f32).max(1.0);
                        self.band_back[band] = if self.rand() < s.b {
                            m.block as f32 + self.rand() * (max_back - m.block as f32).max(0.0)
                        } else {
                            0.0
                        };
                    }
                }
                // Whole columns and whole bins: nothing in between.
                let back = self.band_back.map(|b| (-b.round()).clamp(-MAX_PAST, LOOK as f32) as i16);
                for k in 0..bins {
                    out[k] = inp.at(c, Place { k0: k as u16, k1: k as u16, t0: back[geo.band[k] as usize], fk: 0.0, ft: 0.0 });
                }
            }
            Fx::Mask => {
                let span = ctx.bar_beats * crate::stamp::length_bars(s.a);
                let phase = (ctx.at_beat / span).rem_euclid(1.0) as f32;
                let cells = crate::stamp::column(ctx.stamp, phase);
                for k in 0..bins {
                    let v = src[k];
                    let m = cells.at(geo.stamp[k]);
                    // Filter: brightness scaled by the stamp. Add: the stamp shows through as
                    // sound (up to about −8 dB) where the input is quieter, while a sound comes in.
                    // Filtering is even in dB: a shut cell takes MASK_DEPTH off, a half-open one half.
                    let filtered = (v - (1.0 - m) * MASK_DEPTH).max(0.0);
                    if s.b == 0.0 {
                        out[k] = filtered;
                        continue;
                    }
                    // A rough texture, so painted areas come out as noise rather than a
                    // buzz (a flat block makes RTPGHI line all phases up, once per hop).
                    let h = hash(k as u64 ^ (c << 12)) * MASK_GRAIN;
                    let added = v.max(m * (MASK_ADD - h) * ctx.playing);
                    out[k] = filtered + (added - filtered) * s.b;
                }
            }
            Fx::Swirl => {
                if m.twist.abs() < 1e-3 {
                    out[..bins].copy_from_slice(&src[..bins]);
                } else {
                    let yc = m.swirl_oct * COLS_PER_OCT;
                    self.aim(&s, geo, |k| {
                        let dy = geo.oct[k] * COLS_PER_OCT - yc;
                        let r = dy.abs();
                        if r >= SWIRL_R {
                            return (0.0, k as f32);
                        }
                        let fall = 1.0 - r / SWIRL_R;
                        let (sin, cos) = (m.twist * fall * fall).sin_cos();
                        // Turn (0, dy) back by the angle; what would come from the future
                        // comes from the past instead, as in Rotate.
                        let dt = -(dy * sin).abs() * SWIRL_TIME;
                        (dt, geo.bin_of_oct((yc + dy * cos) / COLS_PER_OCT))
                    });
                    self.fetch(inp, c, &mut out[..bins]);
                }
            }
            Fx::Grow => {
                let r = m.grow.abs() * GROW_MAX;
                let erode = m.grow > 0.0;
                if r < 0.5 {
                    out[..bins].copy_from_slice(&src[..bins]);
                } else {
                    // A partial is only about two bins wide, so eroding further along pitch would
                    // erase it: erode reaches one bin up and down, and does its work along time
                    // (noise flickers, partials hold).
                    let rf_max = if erode { 1.0 } else { r };
                    let rf = (rf_max * (2.0 * (1.0 - s.b)).min(1.0)).round() as usize;
                    let rt = (r * GROW_TIME * (2.0 * s.b).min(1.0)).round() as u64;
                    // Each column gets its pitch pass once; refresh the ones not done yet.
                    let newest = c + LOOK as u64;
                    let from = (self.grow_last + 1).max(newest + 1 - (GROW_COLS - 2) as u64);
                    for j in from..=newest {
                        self.grow_column(inp, j, rf, erode, bins);
                    }
                    self.grow_last = newest;
                    // Then along time: the past `rt` columns and up to LOOK ahead.
                    let ahead = rt.min(LOOK as u64);
                    let (mut p_in, mut p_out) = (0.0f32, 0.0f32);
                    out[..bins].fill(if erode { 1.0 } else { 0.0 });
                    for j in c - rt..=c + ahead {
                        let i = (j % GROW_COLS as u64) as usize * MAX_BINS;
                        merge(&mut out[..bins], &self.grow[i..i + bins], erode);
                    }
                    for (v, was) in out[..bins].iter().zip(&src[..bins]) {
                        let p = v_to_power(*was);
                        p_in += p;
                        p_out += if v == was { p } else { v_to_power(*v) };
                    }
                    // Honest level: dilate may add up to +3 dB, erode is brought back up
                    // (by at most 12 dB, so near-silence isn't lifted into noise).
                    if p_in > 0.0 && p_out > 0.0 {
                        let target = if erode { p_in.min(p_out * 16.0) } else { p_out.min(p_in * 2.0) };
                        let shift = 10.0 * (target / p_out).log10() / DB_RANGE;
                        if shift.abs() > 1e-5 {
                            for v in out[..bins].iter_mut() {
                                if *v > 0.0 {
                                    *v = (*v + shift).clamp(0.0, 1.0);
                                }
                            }
                        }
                    }
                }
            }
            Fx::Feedback => {
                // The echo itself is sent back to slot 1 by the engine; here the picture passes.
                out[..bins].copy_from_slice(&src[..bins]);
            }
            Fx::Datamosh => {
                std::mem::swap(&mut self.mosh_cur, &mut self.mosh_prev);
                Self::to_grid(src, geo, &mut self.mosh_cur);
                let motion = self.measure_motion(geo);
                // A new key on every step of the song grid, or when Mosh is pressed.
                let t = MOSH_TIMES[step(s.a, MOSH_TIMES.len())];
                let span = synced_beats(t, ctx.bar_beats);
                let key = (ctx.at_beat / span).floor() as i64;
                if key != self.mosh_key || ctx.mosh != self.mosh_count {
                    self.mosh_key = key;
                    self.mosh_count = ctx.mosh;
                    self.mosh_start = c;
                    self.mosh_push = [0.0; BANDS];
                    // The first quarter of the key's time is recorded, then replayed over the rest.
                    self.mosh_len = ((span * ctx.cols_per_beat / 4.0).round() as usize).clamp(1, MOSH_COLS);
                }
                let j = (c - self.mosh_start) as usize;
                if j < self.mosh_len {
                    self.mosh_rec[j] = motion;
                    out[..bins].copy_from_slice(&src[..bins]);
                } else {
                    let rec = self.mosh_rec[(j - self.mosh_len) % self.mosh_len];
                    for (p, r) in self.mosh_push.iter_mut().zip(rec) {
                        *p = *p * MOSH_LEAK + r;
                    }
                    for k in 0..bins {
                        let push = self.mosh_push[geo.band[k] as usize];
                        let moshed = if push.abs() < 1e-3 {
                            src[k]
                        } else {
                            inp.sample(c, 0.0, geo.bin_of_oct(geo.oct[k] - push / MOSH_PER_OCT), bins)
                        };
                        out[k] = src[k] + (moshed - src[k]) * s.b;
                    }
                }
            }
            Fx::Posterize => {
                let steps = (m.levels - 1) as f32;
                for k in 0..bins {
                    let v = src[k];
                    out[k] = if v < m.gate { 0.0 } else { (v * steps).round() / steps };
                }
            }
        }
        if s.amount < 1.0 {
            for k in 0..bins {
                out[k] = src[k] + (out[k] - src[k]) * s.amount;
            }
        }
    }
}

/// The louder (or, eroding, the quieter) of each pair, as far as both go.
fn merge(to: &mut [f32], from: &[f32], erode: bool) {
    if erode {
        to.iter_mut().zip(from).for_each(|(a, b)| *a = a.min(*b));
    } else {
        to.iter_mut().zip(from).for_each(|(a, b)| *a = a.max(*b));
    }
}

/// Points on Datamosh's grid for this FFT size.
fn grid_len(geo: &Geo) -> usize {
    ((geo.oct_max * MOSH_PER_OCT) as usize + 1).min(MOSH_GRID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_round_trip() {
        for db in [-100.0, -60.0, 0.0, 12.0] {
            assert!((v_to_db(db_to_v(db)) - db).abs() < 1e-3);
        }
    }

    #[test]
    fn knob_text_is_sane() {
        assert_eq!(Fx::Shift.format(0, 0.5), "+0.0 st");
        assert_eq!(Fx::Rotate.format(0, 0.5), "+0°");
        assert_eq!(Fx::Posterize.format(0, 1.0), "2 steps");
    }
}
