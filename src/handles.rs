//! What each effect does, drawn over its picture as something to grab: Mirror's line, Shear's
//! slant, the length of a loop. Only geometry, in picture cells (`W` × `H`, 0,0 at the top left);
//! the editor draws it and turns drags into knob A and B.

use crate::fx::{feedback_gain, step, synced_beats, Fx, Mapped, FEEDBACK_TIMES, F_LOW, MOSH_TIMES};
use crate::display::ROWS;
use crate::stamp;
use nih_plug_egui::egui::{pos2, vec2, Pos2, Vec2};

/// Cells of one picture. Rows are the display's top `H` of `ROWS`.
pub const W: usize = 108;
pub const H: usize = 200;
/// Columns of sound in one cell.
pub const COLS_PER_CELL: usize = 3;

const OCT: f32 = 9.965_784; // log2(20 kHz / 20 Hz)
const ROWS_PER_OCT: f32 = ROWS as f32 / OCT;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    A,
    B,
}

/// How long things are on the picture.
#[derive(Clone, Copy)]
pub struct Time {
    pub cells_per_beat: f32,
    pub bar_beats: f64,
}

fn row_of_oct(oct: f32) -> f32 {
    ROWS as f32 * (1. - oct / OCT)
}

fn keep_in(p: Pos2) -> Pos2 {
    pos2(p.x.clamp(6., W as f32 - 6.), p.y.clamp(6., H as f32 - 6.))
}

/// Where the end of a loop of step `i` of `n` goes: its true length while that fits, and
/// never on top of the longer ones, which are parked at the right.
fn loop_cells(beats: f64, i: usize, n: usize, t: Time) -> f32 {
    (beats as f32 * t.cells_per_beat).clamp(6., 84. - 9. * (n - 1 - i) as f32)
}

fn mask_len(a: f32, t: Time) -> f32 {
    let n = stamp::LENGTHS.len();
    loop_cells(stamp::length_bars(a) * t.bar_beats, step(a, n), n, t)
}

fn mosh_len(a: f32, t: Time) -> f32 {
    let i = step(a, MOSH_TIMES.len());
    loop_cells(synced_beats(MOSH_TIMES[i], t.bar_beats), i, MOSH_TIMES.len(), t)
}

fn echo_len(a: f32, t: Time) -> f32 {
    let i = step(a, FEEDBACK_TIMES.len());
    loop_cells(synced_beats(FEEDBACK_TIMES[i], t.bar_beats), i, FEEDBACK_TIMES.len(), t)
}

/// A straight hit after Shear, at `pos` (0 bottom … 1 top): as slanted as in the picture
/// (240 columns at full slant), moved so it stays on the panel.
fn shear_x(slant: f32, curve: f32, pos: f32) -> f32 {
    const FULL: f32 = 240. / COLS_PER_CELL as f32;
    let foot = 54. - 29. * (slant / 0.4).clamp(-1., 1.);
    if slant >= 0. {
        foot + FULL * slant * pos.powf(curve)
    } else {
        foot + FULL * slant * (1. - (1. - pos).powf(curve))
    }
}

/// A straight hit after Rotate, at a row.
fn rotate_x(angle: f32, zoom: f32, y: f32) -> f32 {
    54. + (100. - y) * (16. / ROWS_PER_OCT / COLS_PER_CELL as f32) * angle.sin() / zoom
}

/// How far Swirl drags a hit, `d` sixteenths of an octave from its centre.
fn swirl_x(twist: f32, d: f32) -> f32 {
    let r = d.abs();
    if r >= 24. {
        return 0.;
    }
    let fall = 1. - r / 24.;
    (d * (twist * fall * fall).sin()).abs() * 3. / COLS_PER_CELL as f32
}

/// Where Shift's arrow starts.
const SHIFT_FOOT: Pos2 = pos2(30., 123.);

/// How far up from Swirl's centre its Twist handle sits (sixteenths of an octave).
const SWIRL_GRIP: f32 = 10.;

/// Sharpen's peak: height and half width.
fn peak(a: f32, b: f32) -> (f32, f32) {
    (20. + 70. * a, 6. + 28. * b)
}

fn grow_radii(a: f32, b: f32) -> Vec2 {
    let r = 10. + 34. * (1. - a);
    vec2(r * (0.45 + 1.1 * b).min(1.), r * (1.55 - 1.1 * b).min(1.))
}

/// The top of Posterize's scale, its bottom and its left edge.
pub const SCALE: (f32, f32, f32) = (125., 185., 91.);
pub const SCALE_W: f32 = 12.;

/// Where the handle for a knob is, or None if this effect has none for it (its bar does the job).
pub fn grip(fx: Fx, which: Which, a: f32, b: f32, t: Time) -> Option<Pos2> {
    use Which::*;
    let m = Mapped::new(fx, a, b);
    let p = match (fx, which) {
        (Fx::Blur, A) => pos2(32. + 66. * a, 110.),
        (Fx::Blur, B) => pos2(20., 98. - ROWS_PER_OCT * 2. * b),
        (Fx::Sharpen, A) => pos2(54., 125. - peak(a, b).0),
        (Fx::Sharpen, B) => {
            let (h, w) = peak(a, b);
            pos2(54. + w + 6., 125. - h * 0.2)
        }
        (Fx::Edge, A) => {
            let (s, c) = (b * std::f32::consts::FRAC_PI_2).sin_cos();
            pos2(54., 100.) + vec2(s, -c) * (18. + 28. * a)
        }
        (Fx::Edge, B) => {
            let (s, c) = (b * std::f32::consts::FRAC_PI_2).sin_cos();
            pos2(54., 100.) - vec2(s, -c) * 40.
        }
        (Fx::Shift, A) => SHIFT_FOOT,
        (Fx::Shear, A) => pos2(shear_x(m.slant, m.curve, 0.94), H as f32 * 0.06),
        (Fx::Shear, B) => pos2(shear_x(m.slant, m.curve, 0.5), H as f32 * 0.5),
        (Fx::Rotate, A) => pos2(rotate_x(m.angle, m.zoom, 15.), 15.),
        (Fx::Rotate, B) => {
            let y = 115. + 70. * b;
            pos2(rotate_x(m.angle, m.zoom, y), y)
        }
        (Fx::Mirror, A) => pos2(54., row_of_oct(m.pivot_oct)),
        (Fx::PixelSort, B) => pos2(54., 133. - ROWS_PER_OCT * m.sort_st / 12.),
        (Fx::Shuffle, A) => pos2(24. + 72. * a, 100.),
        (Fx::Posterize, B) => pos2(SCALE.2, SCALE.1 - (SCALE.1 - SCALE.0) * m.gate),
        (Fx::Mask, A) => pos2(10. + mask_len(a, t), 9.),
        (Fx::Datamosh, A) => pos2(10. + mosh_len(a, t), 9.),
        (Fx::Swirl, A) => pos2(
            30. + swirl_x(m.twist, SWIRL_GRIP),
            row_of_oct(m.swirl_oct) - ROWS_PER_OCT * SWIRL_GRIP / 16.,
        ),
        (Fx::Swirl, B) => pos2(30., row_of_oct(m.swirl_oct)),
        (Fx::Grow, A) => {
            let r = grow_radii(a, b);
            pos2(54., 100.) + vec2(r.x, -r.y) * std::f32::consts::FRAC_1_SQRT_2
        }
        (Fx::Feedback, A) => pos2(12. + echo_len(a, t), 160.),
        (Fx::Feedback, B) => pos2(12. + echo_len(a, t), 160. - echo_height(b)),
        _ => return None,
    };
    Some(keep_in(p))
}

/// The first echo's height, out of 90.
fn echo_height(b: f32) -> f32 {
    14. + 76. * feedback_gain(b) / 0.95
}

/// The lines under the handles.
pub fn lines(fx: Fx, a: f32, b: f32, t: Time) -> Vec<Vec<Pos2>> {
    let m = Mapped::new(fx, a, b);
    let at = |w| grip(fx, w, a, b, t).unwrap_or(pos2(54., 100.));
    let (h, w) = (H as f32, W as f32);
    let down = |f: &dyn Fn(f32) -> f32| (0..=100).map(|i| pos2(f(h * i as f32 / 100.), h * i as f32 / 100.)).collect::<Vec<_>>();
    let bracket = |right: f32| vec![pos2(10., 15.), pos2(10., 9.), pos2(right, 9.), pos2(right, 15.)];
    match fx {
        Fx::Blur => vec![vec![at(Which::B), pos2(20., 110.), at(Which::A)]],
        Fx::Sharpen => {
            let (ph, pw) = peak(a, b);
            let y = |x: f32| {
                let d = (x - 54.).abs() / pw;
                125. - ph * ((-d * d).exp() - 0.22 * (-((d - 2.) / 0.7).powi(2)).exp())
            };
            vec![(0..=96).map(|i| pos2(6. + i as f32, y(6. + i as f32))).collect()]
        }
        Fx::Edge => vec![vec![at(Which::A), at(Which::B)]],
        Fx::Shift => {
            // As long as a tone moves up or down.
            let (x, foot) = (SHIFT_FOOT.x, SHIFT_FOOT.y);
            let tip = foot - ROWS_PER_OCT * m.shift_st / 12.;
            let mut v = vec![vec![pos2(x, foot), pos2(x, tip)]];
            if (tip - foot).abs() > 7. {
                let s = (tip - foot).signum() * 5.;
                v.push(vec![pos2(x - 3.5, tip - s), pos2(x, tip), pos2(x + 3.5, tip - s)]);
            }
            v
        }
        Fx::Shear => vec![down(&|y| shear_x(m.slant, m.curve, 1. - y / h))],
        Fx::Rotate => vec![vec![pos2(rotate_x(m.angle, m.zoom, 0.), 0.), at(Which::B)]],
        Fx::Mirror => {
            let y = at(Which::A).y;
            vec![vec![pos2(0., y), pos2(w, y)]]
        }
        Fx::PixelSort => {
            let y = at(Which::B).y;
            vec![vec![pos2(54., y), pos2(54., 133.), pos2(61., 133.)]]
        }
        Fx::Shuffle => {
            let x = at(Which::A).x;
            vec![vec![pos2(12., 93.), pos2(x, 93.), pos2(x, 107.), pos2(12., 107.), pos2(12., 93.)]]
        }
        Fx::Mask | Fx::Datamosh => vec![bracket(at(Which::A).x)],
        Fx::Swirl => vec![down(&|y| 30. + swirl_x(m.twist, (OCT * (1. - y / ROWS as f32) - m.swirl_oct) * 16.))],
        Fx::Grow => {
            let r = grow_radii(a, b);
            vec![(0..=60)
                .map(|i| {
                    let (s, c) = (std::f32::consts::TAU * i as f32 / 60.).sin_cos();
                    pos2(54. + r.x * c, 100. + r.y * s)
                })
                .collect()]
        }
        Fx::Feedback => {
            let (len, ratio) = (echo_len(a, t), echo_height(b) / 90.);
            let mut v = vec![vec![pos2(12., 160.), pos2(w - 6., 160.)], vec![pos2(12., 160.), pos2(12., 70.)]];
            let (mut x, mut height) = (12. + len, 90. * ratio);
            while x < w - 5. && height > 3. {
                v.push(vec![pos2(x, 160.), pos2(x, 160. - height)]);
                x += len;
                height *= ratio;
            }
            v
        }
        _ => Vec::new(),
    }
}

/// The knob value for a handle pulled to `to`, coming from `now`. `moved` is this step's pull.
pub fn pull(fx: Fx, which: Which, a: f32, b: f32, t: Time, to: Pos2, moved: Vec2) -> f32 {
    let now = if which == Which::A { a } else { b };
    // Handles whose place says too little about the value: so many cells from one end to the other.
    let along = match (fx, which) {
        (Fx::Shear, Which::A) => Some(moved.x / 160.),
        (Fx::Shear, Which::B) => Some(moved.x / -60.),
        (Fx::Swirl, Which::A) => Some(moved.x / if a < 0.5 { -70. } else { 70. }),
        // The arrow's tip goes as far as the mouse: 48 semitones from one end to the other.
        (Fx::Shift, Which::A) => Some(-moved.y / (4. * ROWS_PER_OCT)),
        _ => None,
    };
    if let Some(step) = along {
        return (now + step).clamp(0., 1.);
    }
    // The rest: the value that puts the handle nearest the mouse.
    let miss = |v: f32| {
        let (a, b) = if which == Which::A { (v, b) } else { (a, v) };
        grip(fx, which, a, b, t).map_or(f32::MAX, |p| (p - to).length()) + 0.02 * (v - now).abs()
    };
    let nearest = |from: f32, to: f32| {
        (0..=200)
            .map(|i| (from + (to - from) * i as f32 / 200.).clamp(0., 1.))
            .min_by(|x, y| miss(*x).total_cmp(&miss(*y)))
            .unwrap_or(now)
    };
    let v = nearest(0., 1.);
    nearest(v - 0.005, v + 0.005)
}

/// A pitch as a row of the picture, for tests and the editor's labels.
#[allow(dead_code)]
pub fn row_of_hz(hz: f32) -> f32 {
    row_of_oct((hz / F_LOW).log2())
}

#[cfg(test)]
mod tests {
    use super::*;
    const T: Time = Time { cells_per_beat: 31.25, bar_beats: 4. };

    #[test]
    fn every_handle_stays_on_the_picture() {
        for fx in Fx::ALL {
            for i in 0..=20 {
                for j in 0..=20 {
                    for w in [Which::A, Which::B] {
                        if let Some(p) = grip(fx, w, i as f32 / 20., j as f32 / 20., T) {
                            assert!(p.x >= 6. && p.x <= 102. && p.y >= 6. && p.y <= 194., "{fx:?} {w:?} {p:?}");
                        }
                    }
                }
            }
        }
    }

    /// Every effect has something to grab.
    #[test]
    fn every_effect_has_a_handle() {
        for fx in Fx::ALL.into_iter().filter(|f| *f != Fx::Off) {
            assert!(grip(fx, Which::A, 0.5, 0.5, T).or(grip(fx, Which::B, 0.5, 0.5, T)).is_some(), "{fx:?}");
        }
    }

    /// Held still, a handle doesn't move its knob; pulled to where another value puts it, it gets there.
    #[test]
    fn pulling_a_handle_finds_the_value() {
        for fx in Fx::ALL {
            for w in [Which::A, Which::B] {
                if matches!((fx, w), (Fx::Shear, _) | (Fx::Swirl | Fx::Shift, Which::A)) {
                    continue;
                }
                let put = |v: f32| if w == Which::A { (v, 0.5) } else { (0.5, v) };
                for from in [0.3, 0.62] {
                    for goal in [0.25f32, 0.4, 0.75] {
                        let (a, b) = put(goal);
                        let Some(to) = grip(fx, w, a, b, T) else { continue };
                        let (a, b) = put(from);
                        let v = pull(fx, w, a, b, T, to, Vec2::ZERO);
                        let (a, b) = put(v);
                        let got = grip(fx, w, a, b, T).unwrap();
                        assert!((got - to).length() < 0.3, "{fx:?} {w:?} {from} to {goal}: {v}");
                    }
                }
            }
        }
        assert!((pull(Fx::Shear, Which::A, 0.5, 0.5, T, pos2(0., 0.), vec2(32., 0.)) - 0.7).abs() < 1e-4);
    }

    #[test]
    fn mirror_line_is_at_its_pitch() {
        let y = grip(Fx::Mirror, Which::A, 0.5, 0.5, T).unwrap().y;
        assert!((y - row_of_hz(707.1)).abs() < 0.2);
    }
}
