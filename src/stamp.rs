//! Mask stamps: one small picture per slot, frequency up, time across,
//! repeated every 1/4 … 4 bars in step with the host. Saved with the session.

use serde::{Deserialize, Serialize};

/// Steps across (one stamp length).
pub const SW: usize = 64;
/// Rows from 20 Hz (row 0) to 20 kHz (row SH − 1).
pub const SH: usize = 48;
pub const CELLS: usize = SW * SH;
/// Octaves the stamp covers, from F_LOW.
pub const OCTAVES: f32 = 9.965_784; // log2(20 kHz / 20 Hz)

/// Stamp lengths in bars, chosen with knob A.
pub const LENGTHS: [f64; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];

pub fn length_bars(a: f32) -> f64 {
    LENGTHS[((a * LENGTHS.len() as f32) as usize).min(LENGTHS.len() - 1)]
}

pub fn length_text(a: f32) -> &'static str {
    match ((a * LENGTHS.len() as f32) as usize).min(LENGTHS.len() - 1) {
        0 => "1/4 bar",
        1 => "1/2 bar",
        2 => "1 bar",
        3 => "2 bars",
        _ => "4 bars",
    }
}

/// The four stamps, `cells[slot][row * SW + x]`, 0 = closed, 255 = open.
#[derive(Serialize, Deserialize, Clone)]
pub struct Stamps {
    pub cells: Vec<Vec<u8>>,
}

impl Default for Stamps {
    fn default() -> Self {
        let mut cells = vec![vec![0u8; CELLS]; 4];
        for (i, c) in cells.iter_mut().enumerate() {
            // Each slot starts with a different pattern, so picking Mask is heard at once.
            pattern(Pattern::ALL[i % 4], c, 0x1234_5678 + i as u32);
        }
        Self { cells }
    }
}

impl Stamps {
    /// A stamp from a saved state that may be the wrong size: fix it up.
    pub fn slot(&self, i: usize) -> Option<&[u8]> {
        self.cells.get(i).filter(|c| c.len() == CELLS).map(|c| c.as_slice())
    }
    pub fn slot_mut(&mut self, i: usize) -> &mut Vec<u8> {
        while self.cells.len() <= i {
            self.cells.push(vec![255; CELLS]);
        }
        let c = &mut self.cells[i];
        c.resize(CELLS, 255);
        c
    }
}

/// A place in a stamp's column: the rows below and above, and how far between.
#[derive(Clone, Copy, Default)]
pub struct Row(u8, u8, f32);

/// The place of an octave above F_LOW.
pub fn row(oct: f32) -> Row {
    let y = (oct / OCTAVES * SH as f32 - 0.5).clamp(0.0, (SH - 1) as f32);
    let y0 = y as usize;
    Row(y0 as u8, (y0 + 1).min(SH - 1) as u8, y - y0 as f32)
}

/// The column of a stamp at a place in its loop (0..1).
/// Steps are hard-edged in time (rhythm), smooth in frequency.
pub struct Column([f32; SH]);

pub fn column(cells: &[u8], phase: f32) -> Column {
    let x = ((phase * SW as f32) as usize).min(SW - 1);
    Column(std::array::from_fn(|y| cells[y * SW + x] as f32))
}

impl Column {
    #[inline]
    pub fn at(&self, r: Row) -> f32 {
        let (a, b) = (self.0[r.0 as usize], self.0[r.1 as usize]);
        (a + (b - a) * r.2) / 255.0
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pattern {
    Sweep,
    Rise,
    Gate,
    Stripes,
    Blocks,
}

impl Pattern {
    pub const ALL: [Pattern; 5] = [Pattern::Sweep, Pattern::Rise, Pattern::Gate, Pattern::Stripes, Pattern::Blocks];
    pub fn name(self) -> &'static str {
        match self {
            Pattern::Sweep => "sweep",
            Pattern::Rise => "rise",
            Pattern::Gate => "gate",
            Pattern::Stripes => "stripes",
            Pattern::Blocks => "blocks",
        }
    }
}

pub fn pattern(p: Pattern, cells: &mut [u8], seed: u32) {
    let mut rng = seed | 1;
    let mut rand = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng as f32 / u32::MAX as f32
    };
    for y in 0..SH {
        for x in 0..SW {
            let fx = x as f32 / SW as f32;
            let fy = y as f32 / SH as f32;
            let v = match p {
                // A band rising across the loop, with a soft edge.
                Pattern::Sweep => {
                    let d = (fy - (0.1 + 0.8 * fx)).abs();
                    (1.0 - d / 0.12).clamp(0.0, 1.0)
                }
                // A low-pass opening up across the loop: open below a rising edge.
                Pattern::Rise => {
                    let cut = 0.3 + 0.7 * fx;
                    ((cut - fy) / 0.08 + 0.5).clamp(0.0, 1.0)
                }
                // Sixteenth gates, every fourth one wide open, the rest only the lows.
                Pattern::Gate => {
                    let step = x / 4;
                    let open = (x % 4) < 2;
                    if !open {
                        0.0
                    } else if step % 4 == 0 {
                        1.0
                    } else if fy < 0.45 {
                        0.9
                    } else {
                        0.0
                    }
                }
                // Horizontal bands that drift down.
                Pattern::Stripes => {
                    let ph = (fy * 6.0 + fx * 1.0).fract();
                    if ph < 0.5 { 1.0 } else { 0.1 }
                }
                Pattern::Blocks => 0.0,
            };
            cells[y * SW + x] = (v * 255.0) as u8;
        }
    }
    if p == Pattern::Blocks {
        // 8 × 6 random blocks.
        for by in 0..6 {
            for bx in 0..8 {
                let v = if rand() < 0.45 { (155.0 + rand() * 100.0) as u8 } else { 0 };
                for y in by * 8..(by + 1) * 8 {
                    for x in bx * 8..(bx + 1) * 8 {
                        cells[y * SW + x] = v;
                    }
                }
            }
        }
    }
}

/// Fit a greyscale picture (row 0 at the top, as image files are) into a stamp.
pub fn from_luma(width: usize, height: usize, luma: &[u8], cells: &mut [u8]) {
    if width == 0 || height == 0 {
        return;
    }
    for y in 0..SH {
        // Stamp row 0 is the bottom.
        let y0 = (SH - 1 - y) * height / SH;
        let y1 = ((SH - y) * height / SH).max(y0 + 1);
        for x in 0..SW {
            let x0 = x * width / SW;
            let x1 = ((x + 1) * width / SW).max(x0 + 1);
            let mut sum = 0u32;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    sum += luma[yy * width + xx] as u32;
                }
            }
            cells[y * SW + x] = (sum / ((y1 - y0) * (x1 - x0)) as u32) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_round_trip_through_json() {
        let s = Stamps::default();
        let json = serde_json::to_string(&s).unwrap();
        let back: Stamps = serde_json::from_str(&json).unwrap();
        assert_eq!(back.cells, s.cells);
    }

    #[test]
    fn picture_lands_right_way_up() {
        // A 2 × 2 picture: white top row, black bottom row.
        let mut cells = vec![0; CELLS];
        from_luma(2, 2, &[255, 255, 0, 0], &mut cells);
        assert_eq!(cells[(SH - 1) * SW], 255, "top of the picture = high frequencies");
        assert_eq!(cells[0], 0);
    }

    #[test]
    fn sample_reads_steps_and_rows() {
        let mut cells = vec![0; CELLS];
        cells[5 * SW + 10] = 255;
        let oct = (5.0 + 0.5) / SH as f32 * OCTAVES;
        assert!((column(&cells, 10.5 / SW as f32).at(row(oct)) - 1.0).abs() < 1e-3);
        assert_eq!(column(&cells, 11.5 / SW as f32).at(row(oct)), 0.0);
    }
}
