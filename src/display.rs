//! The pictures the editor shows: a scrolling, log-frequency copy of the left channel's
//! picture before the first slot and after each of the four, all of the same moment, written
//! by the audio thread (only when the lock is free) and read by the editor.

use crate::fx::{Geo, F_LOW, SLOTS};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

pub const ROWS: usize = 220;
pub const COLS: usize = 480;
/// What goes in, then what each slot makes of it.
pub const STAGES: usize = SLOTS + 1;
/// Top of the shown frequency axis.
pub const F_HIGH: f32 = 20_000.0;

pub struct Pic {
    /// Per stage: row-major, row 0 at the top; brightness 0..255.
    pub stages: [Vec<u8>; STAGES],
    /// Next column to write.
    pub head: usize,
    /// Columns written since the start (the editor redraws when it changes).
    pub count: u64,
}

pub struct Display {
    pub pic: Mutex<Pic>,
    /// Song position (beats, f64 bits) of the column being heard, and beats per bar.
    beat: AtomicU64,
    bar: AtomicU64,
    /// Lowest limiter gain since the editor last looked (f32 bits).
    limit: AtomicU32,
    /// Sample rate and tempo (f32 bits).
    rate: AtomicU32,
    tempo: AtomicU32,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            pic: Mutex::new(Pic {
                stages: std::array::from_fn(|_| vec![0; ROWS * COLS]),
                head: 0,
                count: 0,
            }),
            beat: AtomicU64::new(0),
            bar: AtomicU64::new(4f64.to_bits()),
            limit: AtomicU32::new(1f32.to_bits()),
            rate: AtomicU32::new(48_000f32.to_bits()),
            tempo: AtomicU32::new(120f32.to_bits()),
        }
    }
}

/// Which bins each display row covers (row 0 = bottom).
pub struct RowMap {
    ranges: [(u16, u16); ROWS],
}

impl RowMap {
    pub fn new() -> Self {
        Self { ranges: [(0, 0); ROWS] }
    }

    pub fn configure(&mut self, geo: &Geo) {
        let top = (F_HIGH / F_LOW).log2();
        for r in 0..ROWS {
            let lo = geo.bin_of_oct(top * r as f32 / ROWS as f32);
            let hi = geo.bin_of_oct(top * (r + 1) as f32 / ROWS as f32);
            let a = (lo.round() as usize).min(geo.bins - 1);
            let b = (hi.round() as usize).clamp(a, geo.bins - 1);
            self.ranges[r] = (a as u16, b as u16);
        }
    }

    pub fn column(&self, col: &[f32], out: &mut [u8], x: usize) {
        for r in 0..ROWS {
            let (a, b) = self.ranges[r];
            let mut v = 0.0f32;
            for k in a..=b {
                v = v.max(col[k as usize]);
            }
            out[(ROWS - 1 - r) * COLS + x] = (v.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
}

impl Display {
    pub fn set_position(&self, beat: f64, bar_beats: f64) {
        self.beat.store(beat.to_bits(), Relaxed);
        self.bar.store(bar_beats.to_bits(), Relaxed);
    }

    pub fn note_limiting(&self, gain: f32) {
        let old = f32::from_bits(self.limit.load(Relaxed));
        if gain < old {
            self.limit.store(gain.to_bits(), Relaxed);
        }
    }

    /// Lowest limiter gain since the last call.
    pub fn take_limiting(&self) -> f32 {
        f32::from_bits(self.limit.swap(1f32.to_bits(), Relaxed))
    }

    /// (beat, beats per bar) of what is heard now.
    pub fn position(&self) -> (f64, f64) {
        (f64::from_bits(self.beat.load(Relaxed)), f64::from_bits(self.bar.load(Relaxed)))
    }

    /// Audio thread: add one moment (`stage(s)` = its column after `s` slots), unless the
    /// editor holds the lock right now.
    pub fn push<'a>(&self, map: &RowMap, stage: impl Fn(usize) -> &'a [f32]) {
        if let Ok(mut pic) = self.pic.try_lock() {
            let x = pic.head;
            for (s, out) in pic.stages.iter_mut().enumerate() {
                map.column(stage(s), out, x);
            }
            pic.head = (x + 1) % COLS;
            pic.count += 1;
        }
    }

    /// Audio thread: the sample rate, for the editor's times.
    pub fn set_sample_rate(&self, sr: f32) {
        self.rate.store(sr.to_bits(), Relaxed);
    }

    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.rate.load(Relaxed))
    }

    /// Audio thread: beats per minute.
    pub fn set_tempo(&self, bpm: f32) {
        self.tempo.store(bpm.to_bits(), Relaxed);
    }

    pub fn tempo(&self) -> f32 {
        f32::from_bits(self.tempo.load(Relaxed))
    }
}
