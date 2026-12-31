//! `cargo run --release --example fingerprint > now.txt`: one line per case with a hash of every output
//! sample and of all five pictures. Two versions that print the same lines sound and look the same, bit for bit.
//! 400 cases (or `fingerprint 0 5000`): random effects, knobs that jump and glide while it plays, effects switched mid-sound, silence in
//! between, both sizes, five sample rates, moving tempo. `fingerprint 0.0001` nudges one knob a little:
//! every line where that knob does something must then change, or this test can't see anything.
//! `fingerprint 0 400 rough` also resets it, switches size and sample rate, and sends it broken numbers.
use raster::engine::{Engine, HopInput, Plans};
use raster::fx::{Fx, SlotSettings, SLOTS};
use raster::stamp::{pattern, Pattern, CELLS};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f32) as usize).min(n - 1)
    }
    /// Knobs sit at their ends and in the middle more often than anywhere else.
    fn knob(&mut self) -> f32 {
        match self.below(8) {
            0 => 0.0,
            1 => 1.0,
            2 => 0.5,
            _ => self.next(),
        }
    }
    fn slot(&mut self, i: usize) -> SlotSettings {
        let fx = if i == 0 { Fx::ALL[self.below(16)] } else { [Fx::Off, Fx::ALL[self.below(16)]][self.below(2)] };
        let amount = if self.below(3) == 0 { self.knob() } else { 1.0 };
        SlotSettings { fx, on: self.below(10) > 0, amount, a: self.knob(), b: self.knob() }
    }
}

fn case(n: usize, nudge: f32, rough: bool) -> String {
    use std::f32::consts::TAU;
    let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ (n as u64 + 1).wrapping_mul(0xD134_2543_DE82_EF95));
    let sr = [44_100.0f32, 48_000.0, 88_200.0, 96_000.0, 192_000.0][if n.is_multiple_of(4) { r.below(5) } else { 1 }];
    let m = if r.below(3) == 0 { 1024 } else { 2048 };
    let mut slots: [SlotSettings; SLOTS] = std::array::from_fn(|i| r.slot(i));
    // Every effect alone in the first cases.
    if n < 32 {
        slots = std::array::from_fn(|i| SlotSettings { fx: if i == n / 16 { Fx::ALL[n % 16] } else { Fx::Off }, on: true, amount: 1.0, a: r.next(), b: r.next() });
    }
    let first = slots;
    let mut stamps = [[0u8; CELLS]; SLOTS];
    for s in &mut stamps {
        pattern(Pattern::ALL[r.below(5)], s, r.0 as u32);
    }
    let mut e = Engine::new(Plans::new(), r.0 as u32);
    e.configure(m, sr);
    let (sound, moving, tempo) = (r.below(6), n >= 32 && r.below(3) > 0, 60.0 + 120.0 * r.next() as f64);
    let (f1, f2, level) = (40.0 + 4000.0 * r.next().powi(3), 100.0 + 9000.0 * r.next().powi(2), [0.01, 0.3, 1.0, 2.0][r.below(4)]);
    let bar_beats = [3.0, 4.0, 3.5][r.below(3)];
    let mut bps = tempo / 60.0 / sr as f64;
    let (mut beat, mut mosh, mut glide) = (r.next() as f64 * 16.0, 0u32, (0usize, 0f32));
    let (mut hash, mut pics) = (0xcbf2_9ce4_8422_2325u64, 0xcbf2_9ce4_8422_2325u64);
    let mix = |h: &mut u64, v: f32| *h = (*h ^ if v.is_nan() { 1 } else { v.to_bits() as u64 }).wrapping_mul(0x100_0000_01b3);
    let mut rr = Rng(r.0 ^ 0x5DEE_CE66);
    let mut loud = 0f32;
    for i in 0..110_000usize {
        if i % 512 == 0 && moving {
            match r.below(60) {
                0 => slots[r.below(SLOTS)] = r.slot(0),
                1 => slots[r.below(SLOTS)].a = r.knob(),
                2 => slots[r.below(SLOTS)].b = r.knob(),
                3 => glide = (r.below(SLOTS * 3), (r.next() - 0.5) * 0.02),
                4 => mosh += 1,
                5 => bps = (60.0 + 120.0 * r.next() as f64) / 60.0 / sr as f64,
                6 => beat = r.next() as f64 * 32.0,
                _ => {}
            }
            let s = &mut slots[glide.0 / 3];
            let k = [&mut s.a, &mut s.b, &mut s.amount].into_iter().nth(glide.0 % 3).unwrap();
            *k = (*k + glide.1).clamp(0.0, 1.0);
        }
        let t = i as f32 / sr;
        let noise = r.next() - 0.5;
        let beat_s = (t * 3.0).fract();
        let x = match sound {
            0 => (TAU * f1 * t).sin() * 0.6 + (TAU * f2 * t).sin() * 0.3,
            1 => noise,
            2 => ((TAU * (50.0 + 120.0 * (-beat_s * 30.0).exp()) * beat_s).sin() * (-beat_s * 9.0).exp() + noise * (-beat_s * 40.0).exp()) * 0.7,
            3 => if i % 20_000 < 300 { noise } else { 0.0 },
            4 => (0..9).map(|h| (TAU * f1 * (h + 1) as f32 * (1.0 + 0.01 * (TAU * 5.0 * t).sin()) * t).sin() / (h + 1) as f32).sum::<f32>() * 0.4,
            _ => if (t * 2.0).fract() < 0.5 { (TAU * f2 * t).sin().signum() * 0.5 } else { 0.0 },
        } * level;
        // Dead silence from 60 % to 80 %.
        let x = if (66_000..88_000).contains(&i) { 0.0 } else { x };
        let x = if rough && i % 256 == 0 {
            match rr.below(120) {
                0 => e.reset(),
                1 => e.configure([1024, 2048][rr.below(2)], [44_100.0, 48_000.0, 96_000.0][rr.below(3)]),
                _ => {}
            }
            // Only some cases get broken numbers, so the others still show what a reset alone does.
            match rr.below(if n.is_multiple_of(3) { 200 } else { usize::MAX }) {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => 1e30,
                3 => 1e-42,
                _ => x,
            }
        } else {
            x
        };
        let mut now = slots;
        now[0].a = (now[0].a + nudge).min(1.0);
        let hop = HopInput { slots: now, stamps: &stamps, beats_per_sample: bps, bar_beats, mosh };
        let (y, column) = e.process(x, &hop, beat);
        mix(&mut hash, y);
        loud = loud.max(y.abs());
        if column {
            for s in 0..=SLOTS {
                e.last_column(s).iter().for_each(|v| mix(&mut pics, *v));
            }
        }
        beat += bps;
    }
    format!("{n:3} sound {hash:016x} pictures {pics:016x} peak {loud:.3} m {m} sr {sr} {:?}", first.map(|s| s.fx))
}

fn main() {
    let nudge = std::env::args().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let cases = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(400);
    let rough = std::env::args().nth(3).is_some();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().saturating_sub(2).max(1));
    let mut lines: Vec<(usize, String)> = std::thread::scope(|s| {
        let work: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let n = next.fetch_add(1, Ordering::Relaxed);
                        if n >= cases {
                            return mine;
                        }
                        mine.push((n, case(n, nudge, rough)));
                    }
                })
            })
            .collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    lines.sort();
    lines.iter().for_each(|(_, l)| println!("{l}"));
}
