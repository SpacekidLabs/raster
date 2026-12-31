//! Output safety: BIRD's stereo-linked look-ahead peak limiter (bird-synth src/dsp.rs,
//! same author), so RASTER never clips, whatever the slots do. Peaks under the knee
//! (−1.5 dBFS) pass untouched; louder ones are eased under the ceiling (−0.3 dBFS).
//! It hears 1.5 ms ahead, which is added to the reported latency.

use std::collections::VecDeque;

const KNEE: f32 = 0.841;
const CEILING: f32 = 0.966;
const AHEAD: f32 = 0.0015;
/// Seconds it stays down after a peak, so its gain doesn't move inside a low wave.
const HOLD: f32 = 0.02;
const RELEASE: f32 = 0.2;

fn limited(peak: f32) -> f32 {
    let over = (peak - KNEE).max(0.) / (CEILING - KNEE);
    peak.min(KNEE) + (CEILING - KNEE) * over.tanh()
}

/// The mean of the last values.
struct Mean {
    values: Vec<f64>,
    at: usize,
    sum: f64,
}

impl Mean {
    fn new(length: usize) -> Self {
        Self { values: vec![1.; length], at: 0, sum: length as f64 }
    }
    fn tick(&mut self, x: f64) -> f64 {
        self.sum += x - std::mem::replace(&mut self.values[self.at], x);
        self.at = (self.at + 1) % self.values.len();
        self.sum / self.values.len() as f64
    }
}

pub struct Limiter {
    ahead: Vec<(f32, f32)>,
    at: usize,
    /// When and how low the gain must go, lowest first: a sliding minimum.
    low: VecDeque<(u64, f32)>,
    window: u64,
    now: u64,
    gain: f32,
    release: f32,
    smooth: [Mean; 2],
    /// Lowest gain since the editor last looked (for a meter).
    pub reduction: f32,
}

impl Limiter {
    pub fn latency(sr: f32) -> usize {
        ((AHEAD * sr).round() as usize).max(1)
    }

    pub fn new(sr: f32) -> Self {
        let latency = Self::latency(sr);
        let window = latency + 1 + (HOLD * sr) as usize;
        Self {
            ahead: vec![(0., 0.); latency],
            at: 0,
            low: VecDeque::with_capacity(window + 1),
            window: window as u64,
            now: 0,
            gain: 1.,
            release: 1. - (-1. / (RELEASE * sr)).exp(),
            smooth: [Mean::new(latency / 2 + 1), Mean::new(latency - latency / 2 + 1)],
            reduction: 1.,
        }
    }

    pub fn reset(&mut self) {
        self.ahead.fill((0., 0.));
        self.low.clear();
        self.gain = 1.;
        for mean in &mut self.smooth {
            mean.values.fill(1.);
            mean.sum = mean.values.len() as f64;
        }
    }

    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let finite = |x: f32| if x.is_finite() { x } else { 0. };
        let (l, r) = (finite(l), finite(r));
        let peak = l.abs().max(r.abs());
        let need = if peak > KNEE { limited(peak) / peak } else { 1. };
        self.now += 1;
        while self.low.back().is_some_and(|&(_, gain)| gain >= need) {
            self.low.pop_back();
        }
        self.low.push_back((self.now, need));
        while self.low[0].0 + self.window <= self.now {
            self.low.pop_front();
        }
        self.gain += (1. - self.gain) * self.release;
        self.gain = self.gain.min(self.low[0].1);
        let [first, second] = &mut self.smooth;
        let gain = second.tick(first.tick(self.gain as f64)) as f32;
        self.reduction = self.reduction.min(gain);
        let (l, r) = std::mem::replace(&mut self.ahead[self.at], (l, r));
        self.at = (self.at + 1) % self.ahead.len();
        ((l * gain).clamp(-CEILING, CEILING), (r * gain).clamp(-CEILING, CEILING))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_over_the_ceiling_and_quiet_signals_pass() {
        let mut lim = Limiter::new(48_000.);
        let lat = Limiter::latency(48_000.);
        let x: Vec<f32> = (0..144_000).map(|i| 4.0 * (i as f32 * 0.07).sin() * if i > 24_000 { 0.05 } else { 1.0 }).collect();
        let y: Vec<f32> = x.iter().map(|&v| lim.tick(v, v).0).collect();
        assert!(y.iter().all(|v| v.abs() <= CEILING));
        // Long after the loud part, a −14 dB signal comes through unchanged.
        for i in 120_000..144_000 {
            assert!((y[i] - x[i - lat]).abs() < 1e-3);
        }
    }
}
