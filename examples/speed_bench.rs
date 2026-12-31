//! `cargo run --release --example speed_bench [-- filter]`: what the sound costs per channel, for every
//! effect in all four slots, every factory preset, silence and both sizes. "worst" = the slowest hop.
//! The last number is a hash of the output (fingerprint.rs compares two versions properly).
use raster::engine::{hop_for, Engine, HopInput, Plans, Quality};
use raster::fx::{Fx, SlotSettings, SLOTS};
use raster::presets;
use raster::stamp::{Stamps, CELLS};
use std::time::Instant;

const SR: f64 = 48_000.0;

fn music(n: usize) -> Vec<f32> {
    use std::f32::consts::TAU;
    (0..n)
        .map(|i| {
            let s = i as f32 / SR as f32;
            let beat = (s * 2.0).fract();
            let root = [110.0, 87.31, 130.81, 98.0][((s / 2.0) as usize) % 4];
            let mut y = 0.0;
            for (j, r) in [1.0, 1.5, 2.0, 2.52, 3.0].iter().enumerate() {
                y += (TAU * root * r * s + j as f32).sin() * 0.06;
            }
            y += (TAU * (50.0 + 120.0 * (-beat * 30.0).exp()) * beat).sin() * (-beat * 9.0).exp() * 0.5;
            let noise = ((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
            y + noise * (-(s * 4.0).fract() * 40.0).exp() * 0.25
        })
        .collect()
}

fn stamps() -> [[u8; CELLS]; SLOTS] {
    let s = Stamps::default();
    std::array::from_fn(|i| s.cells[i].clone().try_into().unwrap())
}

/// (percent of a core per channel, slowest hop in µs, fingerprint)
fn cost(m: usize, x: &[f32], slots: [SlotSettings; SLOTS], runs: usize) -> (f64, f64, u64) {
    let st = stamps();
    let hop = HopInput { slots, stamps: &st, beats_per_sample: 2.0 / SR, bar_beats: 4.0, mosh: 0 };
    let (mut best, mut worst, mut print) = (f64::MAX, f64::MAX, 0u64);
    let h = hop_for(m);
    for _ in 0..runs {
        let mut e = Engine::new(Plans::new(), 7);
        e.configure(m, SR as f32);
        let (mut slow, mut hash) = (0f64, 0xcbf2_9ce4_8422_2325u64);
        let t0 = Instant::now();
        for (b, block) in x.chunks(h).enumerate() {
            let t = Instant::now();
            for (i, v) in block.iter().enumerate() {
                let y = e.process(*v, &hop, (b * h + i) as f64 * hop.beats_per_sample).0;
                hash = (hash ^ y.to_bits() as u64).wrapping_mul(0x100_0000_01b3);
            }
            if b > 40 {
                slow = slow.max(t.elapsed().as_secs_f64() * 1e6);
            }
        }
        best = best.min(t0.elapsed().as_secs_f64() / (x.len() as f64 / SR) * 100.0);
        worst = worst.min(slow);
        print = hash;
    }
    (best, worst, print)
}

fn main() {
    let filter = std::env::args().nth(1).unwrap_or_default();
    let secs = 8;
    let (loud, quiet) = (music(48_000 * secs), vec![0f32; 48_000 * secs]);
    let off = [SlotSettings { fx: Fx::Off, on: true, amount: 1.0, a: 0.5, b: 0.5 }; SLOTS];
    let mut all: Vec<(String, usize, bool, [SlotSettings; SLOTS])> = vec![
        ("silence, slots empty".into(), 2048, false, off),
        ("empty slots".into(), 2048, true, off),
        ("empty slots, Fast".into(), 1024, true, off),
    ];
    for fx in Fx::ALL.into_iter().skip(1) {
        all.push((format!("{} x4", fx.name()), 2048, true, [SlotSettings { fx, on: true, amount: 0.9, a: 0.7, b: 0.6 }; SLOTS]));
    }
    for p in presets::factory() {
        let mut s = off;
        for (i, q) in p.slots.iter().enumerate().take(SLOTS) {
            s[i] = SlotSettings { fx: q.fx(), on: q.on, amount: q.amount, a: q.a, b: q.b };
        }
        let m = if p.quality == presets::quality_id(Quality::Low) { 1024 } else { 2048 };
        all.push((format!("preset {}", p.name), m, true, s));
    }
    let mut sum = 0.0;
    let mut n = 0;
    for (name, m, play, s) in all {
        if !name.contains(&filter) {
            continue;
        }
        let (c, w, h) = cost(m, if play { &loud } else { &quiet }, s, 5);
        println!("{name:<28} {c:6.2} %   worst hop {w:6.0} us   {h:016x}");
        if name.starts_with("preset") {
            sum += c;
            n += 1;
        }
    }
    if n > 0 {
        println!("mean of presets: {:.2} % of a core per channel", sum / n as f64);
    }
}
