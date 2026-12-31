//! The effect list's little pictures: what is playing now, through every effect. The real
//! effect code runs on a rough copy of the picture on screen, one effect per frame, once each
//! time the list opens.

use crate::display::{RowMap, COLS, ROWS};
use crate::fx::{power_to_v, v_to_power, Fx, Geo, Ring, Slot, SlotCtx, SlotSettings, LOOK};
use crate::stamp::{self, Pattern, CELLS};

pub const W: usize = 26;
pub const H: usize = 12;
/// Columns run through the effect.
const RUN: usize = 240;
/// Columns and rows in one thumbnail pixel.
const PX: (usize, usize) = (9, 14);
/// 120 BPM at Sharp.
const COLS_PER_BEAT: f64 = 93.75;

/// Settings that show what the effect does.
fn settings(fx: Fx) -> SlotSettings {
    let (a, b) = match fx {
        Fx::Blur => (0.3, 0.12),
        Fx::Sharpen => (0.6, 0.35),
        Fx::Edge => (0.45, 0.2),
        Fx::Shift => (0.75, 0.5),
        Fx::Shear => (0.78, 0.5),
        Fx::Rotate => (0.8, 0.6),
        Fx::Mirror => (0.5, 0.8),
        Fx::PixelSort => (0.36, 0.65),
        Fx::Shuffle => (0.35, 0.7),
        Fx::Posterize => (0.88, 0.4),
        Fx::Mask => (0.3, 0.),
        Fx::Swirl => (0.85, 0.5),
        Fx::Grow => (0.25, 0.4),
        Fx::Feedback => (0.4, 0.75),
        Fx::Datamosh => (0.5, 1.),
        Fx::Off => (0.5, 0.5),
    };
    SlotSettings { fx, on: true, amount: 1., a, b }
}

/// Runs effects over one picture (`RUN` columns of `ROWS`, row 0 at the top, 0..1).
pub struct Thumbs {
    geo: Geo,
    rows: RowMap,
    input: Vec<Vec<f32>>,
    level: (f32, f32),
}

impl Thumbs {
    /// `pic`: `ROWS` × `COLS` bytes as in the display, `head` the next column to be written.
    pub fn new(pic: &[u8], head: usize) -> Self {
        let mut geo = Geo::new();
        geo.configure(2048, 256, 48_000.);
        let mut rows = RowMap::new();
        rows.configure(&geo);
        let playing = pic.iter().copied().max().unwrap_or(0) > 90;
        let value = |x: usize, row: usize| {
            if playing {
                pic[row * COLS + (head + COLS - RUN + x) % COLS] as f32 / 255.
            } else {
                stock(x, row)
            }
        };
        let top = geo.oct_max;
        let input: Vec<Vec<f32>> = (0..RUN)
            .map(|x| {
                (0..geo.bins)
                    .map(|k| {
                        let up = (geo.oct[k] / top).clamp(0., 1.) * (ROWS - 1) as f32;
                        value(x, ROWS - 1 - up as usize)
                    })
                    .collect()
            })
            .collect();
        let peak = input.iter().flatten().fold(0f32, |a, &v| a.max(v));
        Self { geo, rows, input, level: ((peak - 0.48).max(0.18), peak) }
    }

    /// One effect's thumbnail: true = ink, row by row from the top.
    pub fn draw(&self, fx: Fx) -> Vec<bool> {
        let set = settings(fx);
        let (geo, bins) = (&self.geo, self.geo.bins);
        let mut ring = Ring::new();
        let mut slot = Slot::new(77);
        let mut cells = vec![0u8; CELLS];
        stamp::pattern(Pattern::Stripes, &mut cells, 1);
        let mut out = vec![0f32; bins];
        let mut echo: Vec<Vec<f32>> = Vec::new();
        let mut pic = vec![0u8; ROWS * COLS];
        const BASE: u64 = 1 << 20;
        for (x, col) in self.input.iter().enumerate() {
            let t = BASE + x as u64;
            let dst = ring.col_mut(t);
            dst[..bins].copy_from_slice(col);
            if fx == Fx::Feedback {
                // The engine sends the echo back; here, four times a beat.
                if let Some(old) = x.checked_sub(46).and_then(|i| echo.get(i)) {
                    for k in 0..bins {
                        dst[k] = power_to_v(v_to_power(dst[k]) + 0.7 * v_to_power(old[k]));
                    }
                }
                echo.push(dst[..bins].to_vec());
            }
            if x < LOOK + 1 {
                continue;
            }
            let c = t - LOOK as u64;
            let ctx = SlotCtx {
                stamp: &cells,
                at_beat: (x - LOOK) as f64 / COLS_PER_BEAT,
                bar_beats: 4.,
                cols_per_beat: COLS_PER_BEAT,
                mosh: 0,
                playing: 1.,
            };
            slot.process(set, &ring, &mut out, c, geo, &ctx);
            self.rows.column(&out, &mut pic, x - LOOK);
        }
        let from = RUN - LOOK - W * PX.0;
        (0..W * H)
            .map(|i| {
                let (x, y) = (i % W, i / W);
                let mut sum = 0.;
                for r in 0..PX.1 {
                    for c in 0..PX.0 {
                        let v = pic[(20 + y * PX.1 + r) * COLS + from + x * PX.0 + c] as f32 / 255.;
                        sum += ((v - self.level.0) / (self.level.1 - self.level.0).max(0.1)).clamp(0., 1.);
                    }
                }
                1.5 * sum / (PX.0 * PX.1) as f32 > crate::editor::threshold(x, y)
            })
            .collect()
    }
}

/// When nothing plays: a few steady tones, a few hits.
fn stock(x: usize, row: usize) -> f32 {
    let up = (ROWS - 1 - row) as f32;
    let wave = 5. * (x as f32 / 38.).sin();
    let tone = (0..7).any(|h| (up - wave - 74. - 22. * (1. + h as f32).log2()).abs() < 1.6);
    let since = (x % 47) as f32;
    let hit = if up < 60. { since < 26. - up * 0.35 } else { since < 5. };
    if hit {
        0.8 - since * 0.008 - up * 0.0015
    } else if tone {
        0.74
    } else {
        // A little air between the tones, so there is something to sort.
        (0.4 - up * 0.0007).max(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each effect gives a picture of its own, also when nothing plays.
    #[test]
    fn thumbnails_differ() {
        let t = Thumbs::new(&vec![0; ROWS * COLS], 0);
        let all: Vec<Vec<bool>> = Fx::ALL.iter().map(|f| t.draw(*f)).collect();
        for (i, a) in all.iter().enumerate() {
            let ink = a.iter().filter(|v| **v).count();
            assert!(ink > 8 && ink < W * H - 8, "{:?}: {ink}", Fx::ALL[i]);
            for (j, b) in all.iter().enumerate().skip(i + 1) {
                assert!(a != b, "{:?} looks like {:?}", Fx::ALL[i], Fx::ALL[j]);
            }
        }
    }
}
