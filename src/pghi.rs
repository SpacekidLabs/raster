//! Real-time Phase Gradient Heap Integration (RTPGHI, Průša & Holighaus 2017):
//! builds a phase for each new spectrogram column from magnitudes alone.
//!
//! RASTER never keeps the input's phase (decided in the grilling: "always guessed"),
//! so every column, processed or not, goes through here.
//!
//! The window is treated as a Gaussian with λ = 0.25645·M² (the Hann equivalent).
//! Phases use the "centred frame" convention: φ(x, ξ) for a frame centred on x.
//! With s = ln|X|:
//!   ∂φ/∂x = 2πξ + (1/λ)·∂s/∂ξ          (instantaneous frequency, rad/sample)
//!   ∂φ/∂ξ = −λ·∂s/∂x                    (local group delay)
//! Bins are integrated from the loudest outwards: from the previous column in time,
//! then to their neighbours in frequency.
//!
//! Who gets its phase from whom is worked out first (`order`), the phases after that. Three ways
//! give the same order: `by_heap` is the plain one and always right; `by_edges` leaves out what
//! can't change the outcome and is faster, but gives up when two equally loud bins want the same
//! neighbour, because then the plain heap's own habits decide; in silence every bin is equally loud, and the order is known.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::f32::consts::{PI, TAU};

/// Below this (relative to the column's loudest bin) a bin gets a time-integrated phase
/// without taking part in the heap.
const REL_TOL: f32 = 1e-5;
const FLOOR: f32 = 1e-9;

/// A bin waiting to pass its phase on, compared by loudness alone.
#[derive(Clone, Copy)]
struct Entry {
    /// `loudness` of its log magnitude.
    s: i32,
    /// Bin index; bit 31 set = previous column.
    idx: u32,
}
impl PartialEq for Entry {
    fn eq(&self, o: &Self) -> bool {
        self.s == o.s
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Entry {
    fn cmp(&self, o: &Self) -> Ordering {
        self.s.cmp(&o.s)
    }
}
const PREV: u32 = 1 << 31;

/// Whole numbers in the order of `f32::total_cmp`.
#[inline]
fn loudness(s: f32) -> i32 {
    let b = s.to_bits() as i32;
    b ^ (((b >> 31) as u32) >> 1) as i32
}

/// Loudness and a bin in one number that sorts by loudness.
#[inline]
fn pack(s: f32, idx: u32) -> u64 {
    ((loudness(s) as u32 ^ (1 << 31)) as u64) << 32 | idx as u64
}

/// Where a bin's phase comes from, in the top two bits of `order`: its own past, the bin below,
/// the bin above, or nowhere (a new sound: a random phase).
const PAST: u32 = 0;
const BELOW: u32 = 1 << 30;
const ABOVE: u32 = 2 << 30;
const NOWHERE: u32 = 3 << 30;
const FROM: u32 = 3 << 30;

pub struct Pghi {
    m: usize,
    hop: usize,
    bins: usize,
    lambda: f32,
    /// Log magnitudes: previous, current, next column.
    s_prev: Vec<f32>,
    s_cur: Vec<f32>,
    s_next: Vec<f32>,
    /// ∂φ/∂x of the previous column (kept for trapezoid integration).
    dx_prev: Vec<f32>,
    dx_cur: Vec<f32>,
    df_cur: Vec<f32>,
    phase_prev: Vec<f32>,
    pub phase: Vec<f32>,
    /// Each bin's phase if it comes from its own past.
    past: Vec<f32>,
    done: Vec<bool>,
    heap: BinaryHeap<Entry>,
    /// `by_edges`' heap: loudness in the high half, the bin in the low one.
    edges: BinaryHeap<u64>,
    /// Who took each bin (see `by_edges`).
    party: Vec<u32>,
    /// Bins in the order they get their phase, and from where.
    order: Vec<u32>,
    /// The order in silence.
    still: Vec<u32>,
    /// Bins left when nothing passes a phase on any more, loudest last.
    rest: Vec<u64>,
    /// The last column had to go through `by_heap`. Such columns come in runs, so the next one goes there at once,
    /// and the one after that tries the short way again.
    tied: bool,
    ln_floor: f32,
    prev_max: f32,
    rng: u32,
}

impl Pghi {
    pub fn new(max_bins: usize, seed: u32) -> Self {
        Self {
            m: 0,
            hop: 0,
            bins: 0,
            lambda: 1.0,
            s_prev: vec![0.0; max_bins],
            s_cur: vec![0.0; max_bins],
            s_next: vec![0.0; max_bins],
            dx_prev: vec![0.0; max_bins],
            dx_cur: vec![0.0; max_bins],
            df_cur: vec![0.0; max_bins],
            phase_prev: vec![0.0; max_bins],
            phase: vec![0.0; max_bins],
            past: vec![0.0; max_bins],
            done: vec![false; max_bins],
            heap: BinaryHeap::with_capacity(2 * max_bins + 8),
            edges: BinaryHeap::with_capacity(2 * max_bins + 8),
            party: vec![0; max_bins],
            order: Vec::with_capacity(max_bins),
            still: Vec::with_capacity(max_bins),
            rest: Vec::with_capacity(max_bins),
            tied: false,
            ln_floor: std::hint::black_box(FLOOR).ln(),
            prev_max: 0.0,
            rng: seed | 1,
        }
    }

    /// Set the frame size and hop; clears the history.
    pub fn configure(&mut self, m: usize, hop: usize) {
        self.m = m;
        self.hop = hop;
        self.bins = m / 2 + 1;
        self.lambda = 0.25645 * (m * m) as f32;
        self.reset();
        self.done[..self.bins].fill(false);
        self.by_heap(self.ln_floor, self.bins);
        self.still.clear();
        self.still.extend_from_slice(&self.order);
    }

    pub fn reset(&mut self) {
        let ln_floor = self.ln_floor;
        for v in [&mut self.s_prev, &mut self.s_cur, &mut self.s_next] {
            v.iter_mut().for_each(|x| *x = ln_floor);
        }
        for v in [&mut self.dx_prev, &mut self.dx_cur, &mut self.df_cur, &mut self.phase_prev, &mut self.phase] {
            v.iter_mut().for_each(|x| *x = 0.0);
        }
        self.prev_max = 0.0;
        self.tied = false;
    }

    fn rand_phase(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f32 / u32::MAX as f32) * TAU - PI
    }

    /// Feed the magnitudes of the newest column (`next`). Returns after computing the
    /// phase of the column before it (`self.phase`), whose magnitudes `cur_mag` gives back.
    /// So the output lags the input by one column (the one-column look-ahead).
    pub fn push(&mut self, next_mag: &[f32]) {
        let b = self.bins;
        // Shift columns: prev ← cur ← next.
        std::mem::swap(&mut self.s_prev, &mut self.s_cur);
        std::mem::swap(&mut self.s_cur, &mut self.s_next);
        std::mem::swap(&mut self.dx_prev, &mut self.dx_cur);
        std::mem::swap(&mut self.phase_prev, &mut self.phase);
        for (s, mag) in self.s_next[..b].iter_mut().zip(&next_mag[..b]) {
            *s = if *mag > FLOOR { mag.ln() } else { self.ln_floor };
        }

        let m = self.m as f32;
        let a = self.hop as f32;
        // Gradients of the current column.
        {
            let (prev, cur, next) = (&self.s_prev[..b], &self.s_cur[..b], &self.s_next[..b]);
            let (dx, df) = (&mut self.dx_cur[..b], &mut self.df_cur[..b]);
            // ∂s/∂ξ with ξ in cycles/sample: one bin = 1/M. None at the edges.
            for k in 0..b {
                dx[k] = TAU * k as f32 / m;
            }
            for (k, w) in cur.windows(3).enumerate() {
                dx[k + 1] += (w[2] - w[0]) * m * 0.5 / self.lambda;
            }
            for k in 0..b {
                df[k] = -self.lambda * ((next[k] - prev[k]) / (2.0 * a));
            }
            let (past, was, dx_was) = (&mut self.past[..b], &self.phase_prev[..b], &self.dx_prev[..b]);
            for k in 0..b {
                past[k] = was[k] + a * 0.5 * (dx_was[k] + dx[k]);
            }
        }

        let cur_max = self.s_cur[..b].iter().fold(f32::MIN, |a, &v| a.max(v));
        let tol = cur_max + REL_TOL.ln();
        let prev_tol = cur_max.max(self.prev_max) + REL_TOL.ln();
        let silent = cur_max == self.ln_floor && self.prev_max == self.ln_floor;
        self.prev_max = cur_max;

        // Quiet bins: integrate in time, out of the heap.
        let left = self.mark_quiet(tol);
        for k in 0..b {
            if self.done[k] {
                self.phase[k] = self.past[k];
            }
        }
        if left == 0 {
            return;
        }

        if silent {
            self.order.clear();
            self.order.extend_from_slice(&self.still);
        } else if self.tied || !self.by_edges(prev_tol, left) {
            self.tied = !self.tied;
            self.mark_quiet(tol);
            self.by_heap(prev_tol, left);
        }

        // Now the phases, in that order.
        let step = 1.0 / m * 0.5;
        for i in 0..self.order.len() {
            let o = self.order[i];
            let k = (o & !FROM) as usize;
            self.phase[k] = match o & FROM {
                PAST => self.past[k],
                BELOW => self.phase[k - 1] + step * (self.df_cur[k - 1] + self.df_cur[k]),
                ABOVE => self.phase[k + 1] - step * (self.df_cur[k + 1] + self.df_cur[k]),
                _ => self.rand_phase(),
            };
        }
        // Keep phases small so f32 keeps its precision.
        for p in &mut self.phase[..b] {
            *p -= TAU * (*p / TAU).round();
        }
    }

    /// Bins too quiet for the heap are done from the start. Returns how many are left.
    fn mark_quiet(&mut self, tol: f32) -> usize {
        let b = self.bins;
        let mut left = 0;
        for (done, s) in self.done[..b].iter_mut().zip(&self.s_cur[..b]) {
            *done = *s < tol;
            left += !*done as usize;
        }
        left
    }

    /// The loudest bin left (the lowest of equals), when there is nothing to grow from. `rest` is
    /// made the first time (`fresh`), and gone through after that.
    fn loudest_left(&mut self, fresh: &mut bool) -> usize {
        if *fresh {
            *fresh = false;
            self.rest.clear();
            for k in 0..self.bins {
                if !self.done[k] {
                    // Sorted upwards and taken from the end: loudest last, and the lowest of equals after the others.
                    self.rest.push(pack(self.s_cur[k], !(k as u32)));
                }
            }
            self.rest.sort_unstable();
        }
        loop {
            let k = !(self.rest.pop().unwrap_or(0) as u32) as usize;
            if !self.done[k] {
                return k;
            }
        }
    }

    /// The order as RTPGHI has it: every bin of both columns goes through the heap.
    fn by_heap(&mut self, prev_tol: f32, mut left: usize) {
        let b = self.bins;
        self.order.clear();
        self.heap.clear();
        for k in 0..b {
            if self.s_prev[k] >= prev_tol {
                self.heap.push(Entry { s: loudness(self.s_prev[k]), idx: k as u32 | PREV });
            }
        }
        let mut fresh = true;
        while left > 0 {
            let Some(e) = self.heap.pop() else {
                // Everything the previous column reaches is done, so what is left is new.
                let k = self.loudest_left(&mut fresh);
                self.order.push(k as u32 | NOWHERE);
                self.done[k] = true;
                left -= 1;
                self.heap.push(Entry { s: loudness(self.s_cur[k]), idx: k as u32 });
                continue;
            };
            let k = (e.idx & !PREV) as usize;
            if e.idx & PREV != 0 {
                if !self.done[k] {
                    self.order.push(k as u32 | PAST);
                    self.done[k] = true;
                    left -= 1;
                    self.heap.push(Entry { s: loudness(self.s_cur[k]), idx: k as u32 });
                }
            } else {
                if k + 1 < b && !self.done[k + 1] {
                    self.order.push((k + 1) as u32 | BELOW);
                    self.done[k + 1] = true;
                    left -= 1;
                    self.heap.push(Entry { s: loudness(self.s_cur[k + 1]), idx: (k + 1) as u32 });
                }
                if k > 0 && !self.done[k - 1] {
                    self.order.push((k - 1) as u32 | ABOVE);
                    self.done[k - 1] = true;
                    left -= 1;
                    self.heap.push(Entry { s: loudness(self.s_cur[k - 1]), idx: (k - 1) as u32 });
                }
            }
        }
    }

    /// The same order with far fewer entries: a bin's past is left out when a neighbour, louder in both
    /// columns, is sure to reach the bin first, and a bin just reached passes on at once when nothing
    /// that waits is louder.
    ///
    /// Equally loud entries may go in any order as long as they keep out of each other's way: each,
    /// with all it reaches before anything quieter gets its turn, is a party. Where one party meets a
    /// bin another party of the same loudness has taken, the order matters, and this returns false.
    fn by_edges(&mut self, prev_tol: f32, mut left: usize) -> bool {
        let b = self.bins;
        self.order.clear();
        self.edges.clear();
        self.party[..b].fill(0);
        for k in 0..b {
            let p = self.s_prev[k];
            if self.done[k] || p < prev_tol {
                continue;
            }
            let first = |n: usize| !self.done[n] && self.s_prev[n] > p && self.s_cur[n] > p;
            if (k > 0 && first(k - 1)) || (k + 1 < b && first(k + 1)) {
                continue;
            }
            self.edges.push(pack(p, k as u32 | PREV));
        }
        let mut fresh = true;
        // The entry just made, not in the heap yet.
        let mut hand: Option<u64> = None;
        // Parties so far, the first one of the present loudness, and that loudness.
        let (mut parties, mut first, mut level) = (0u32, 0u32, u32::MAX);
        loop {
            // The loudest of what waits and what is in hand.
            let e = match (hand.take(), self.edges.peek().copied()) {
                (Some(h), Some(top)) if top > h => {
                    if let Some(mut place) = self.edges.peek_mut() {
                        *place = h;
                    }
                    top
                }
                (Some(h), _) => h,
                (None, Some(top)) => {
                    self.edges.pop();
                    top
                }
                (None, None) if left == 0 => return true,
                (None, None) => {
                    let k = self.loudest_left(&mut fresh);
                    self.order.push(k as u32 | NOWHERE);
                    self.done[k] = true;
                    left -= 1;
                    hand = Some(pack(self.s_cur[k], k as u32));
                    level = u32::MAX;
                    continue;
                }
            };
            let k = (e as u32 & !PREV) as usize;
            let loud = (e >> 32) as u32;
            if loud < level {
                // All have their phase, and nobody as loud as the last of them still waits for one.
                if left == 0 {
                    return true;
                }
                level = loud;
                first = parties + 1;
            }
            if e as u32 & PREV != 0 {
                if self.done[k] {
                    if self.party[k] >= first {
                        return false;
                    }
                    continue;
                }
                parties += 1;
                self.order.push(k as u32 | PAST);
                self.done[k] = true;
                self.party[k] = parties;
                left -= 1;
                hand = Some(pack(self.s_cur[k], k as u32));
                continue;
            }
            // A bin taken at this loudness goes on for its party, any other starts one.
            let mut me = self.party[k];
            if me < first {
                parties += 1;
                me = parties;
            }
            if k + 1 < b {
                if !self.done[k + 1] {
                    self.order.push((k + 1) as u32 | BELOW);
                    self.done[k + 1] = true;
                    self.party[k + 1] = me;
                    left -= 1;
                    hand = Some(pack(self.s_cur[k + 1], (k + 1) as u32));
                } else if self.party[k + 1] >= first && self.party[k + 1] != me {
                    return false;
                }
            }
            if k > 0 {
                if !self.done[k - 1] {
                    self.order.push((k - 1) as u32 | ABOVE);
                    self.done[k - 1] = true;
                    self.party[k - 1] = me;
                    left -= 1;
                    if let Some(other) = hand.replace(pack(self.s_cur[k - 1], (k - 1) as u32)) {
                        self.edges.push(other);
                    }
                } else if self.party[k - 1] >= first && self.party[k - 1] != me {
                    return false;
                }
            }
        }
    }

    /// Linear magnitude of the column `phase` belongs to.
    #[inline]
    pub fn cur_mag(&self, k: usize) -> f32 {
        let s = self.s_cur[k];
        if s <= FLOOR.ln() + 1e-3 {
            0.0
        } else {
            s.exp()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiny pictures full of equally loud bins, quiet ones and new ones: whenever `by_edges` gives an
    /// answer, every bin gets its phase from the same place as with the plain heap, and the bins that
    /// draw a random phase do so in the same order.
    #[test]
    fn the_short_way_gives_the_same_order() {
        let mut p = Pghi::new(1025, 1);
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut rand = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) % n
        };
        let from = |order: &[u32], b: usize| {
            let mut f = vec![9; b];
            order.iter().for_each(|o| f[(o & !FROM) as usize] = o >> 30);
            (f, order.iter().filter(|o| **o & FROM == NOWHERE).copied().collect::<Vec<_>>())
        };
        let (mut same, mut gave_up) = (0, 0);
        for round in 0..1_500_000 {
            let b = if round % 1000 == 0 { 1025 } else { 2 + rand(14) as usize };
            let kinds = [2, 3, 5, 9, 30, 1_000_000][rand(6) as usize];
            p.bins = b;
            for k in 0..b {
                p.s_prev[k] = rand(kinds) as f32 - 1.0;
                p.s_cur[k] = rand(kinds) as f32 - 1.0;
            }
            // −1 is too quiet in either column, now and then.
            let (tol, prev_tol) = (-0.5 - rand(2) as f32, -0.5 - rand(2) as f32);
            let left = p.mark_quiet(tol);
            if left == 0 {
                continue;
            }
            p.by_heap(prev_tol, left);
            let right = from(&p.order, b);
            p.mark_quiet(tol);
            if p.by_edges(prev_tol, left) {
                assert_eq!(p.order.len(), left);
                assert_eq!(from(&p.order, b), right, "{:?} {:?}", &p.s_prev[..b], &p.s_cur[..b]);
                same += 1;
            } else {
                gave_up += 1;
            }
        }
        assert!(same > 500_000 && gave_up > 50_000, "{same} {gave_up}");
    }
}
