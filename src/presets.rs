//! Presets: the factory set, built in, and the user's own, saved as JSON in
//! ~/Library/Application Support/SpaceKidLabs/RASTER/Presets (or the platform's equivalent).
//!
//! A preset holds every slot (effect, on, mix, A, B, and a Mask's stamp), Mix, Output and
//! the picture quality.

use crate::engine::Quality;
use crate::fx::{Fx, SLOTS};
use crate::stamp::{self, Pattern, CELLS};
use nih_plug::prelude::Enum;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SlotPreset {
    pub fx: String,
    pub on: bool,
    pub amount: f32,
    pub a: f32,
    pub b: f32,
    /// A Mask's stamp: a pattern by name (factory) …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// … or every cell (user presets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub quality: String,
    pub mix: f32,
    pub output: f32,
    pub slots: Vec<SlotPreset>,
}

pub fn fx_id(fx: Fx) -> &'static str {
    Fx::ids().map(|ids| ids[fx.to_index()]).unwrap_or("off")
}

pub fn fx_from_id(id: &str) -> Fx {
    Fx::ids()
        .and_then(|ids| ids.iter().position(|i| *i == id))
        .map(Fx::from_index)
        .unwrap_or(Fx::Off)
}

pub fn quality_id(q: Quality) -> &'static str {
    match q {
        Quality::Low => "low",
        Quality::High => "high",
    }
}

pub fn quality_from_id(id: &str) -> Quality {
    if id == "low" {
        Quality::Low
    } else {
        Quality::High
    }
}

impl SlotPreset {
    pub fn fx(&self) -> Fx {
        fx_from_id(&self.fx)
    }

    /// The stamp this slot asks for, if it says one.
    pub fn stamp_cells(&self) -> Option<Vec<u8>> {
        if let Some(cells) = self.stamp.as_ref().filter(|c| c.len() == CELLS) {
            return Some(cells.clone());
        }
        let name = self.pattern.as_deref()?;
        let p = Pattern::ALL.iter().find(|p| p.name() == name)?;
        let mut cells = vec![0; CELLS];
        stamp::pattern(*p, &mut cells, 0x5EED_0000 ^ name.len() as u32);
        Some(cells)
    }
}

fn s(fx: Fx, amount: f32, a: f32, b: f32) -> SlotPreset {
    SlotPreset { fx: fx_id(fx).into(), on: true, amount, a, b, pattern: None, stamp: None }
}

fn mask(pattern: Pattern, length: f32, mode: f32) -> SlotPreset {
    SlotPreset { pattern: Some(pattern.name().into()), ..s(Fx::Mask, 1.0, length, mode) }
}

fn empty() -> SlotPreset {
    s(Fx::Off, 1.0, 0.5, 0.5)
}

fn preset(name: &str, mix: f32, output: f32, slots: [SlotPreset; SLOTS]) -> Preset {
    Preset { name: name.into(), quality: "high".into(), mix, output, slots: slots.into() }
}

/// Knob A for a Mask length in bars.
const QUARTER: f32 = 0.1;
const HALF: f32 = 0.3;
const BAR: f32 = 0.5;
const TWO: f32 = 0.7;

/// The factory set. Outputs are levelled so each sits near the dry signal
/// (see the `factory_levels` test).
pub fn factory() -> Vec<Preset> {
    use Fx::*;
    vec![
        preset("init", 1.0, 0.0, [empty(), empty(), empty(), empty()]),
        // Washes and spaces.
        preset("spectral reverb", 0.45, 3.9, [s(Blur, 1.0, 0.78, 0.18), s(Sharpen, 0.35, 0.3, 0.4), empty(), empty()]),
        preset("frozen wash", 1.0, 2.6, [s(Blur, 1.0, 0.85, 0.3), s(Sharpen, 0.6, 0.35, 0.5), empty(), empty()]),
        preset("octave ghost", 0.6, 3.3, [s(Shift, 1.0, 0.75, 0.5), s(Blur, 1.0, 0.45, 0.08), empty(), empty()]),
        preset("underwater", 1.0, 6.2, [s(Mirror, 0.7, 0.32, 0.35), s(Blur, 1.0, 0.3, 0.3), empty(), empty()]),
        // Moving the picture.
        preset("falling glides", 1.0, 1.9, [s(Shear, 1.0, 0.25, 0.55), s(Blur, 0.6, 0.25, 0.1), empty(), empty()]),
        preset("rising smear", 1.0, 2.9, [s(Shear, 1.0, 0.82, 0.4), s(Blur, 1.0, 0.35, 0.12), empty(), empty()]),
        preset("tilted room", 0.8, 4.5, [s(Rotate, 1.0, 0.66, 0.5), s(Blur, 1.0, 0.4, 0.15), empty(), empty()]),
        preset("inharmonic bells", 1.0, 3.7, [s(Shift, 1.0, 0.5, 0.71), s(Sharpen, 0.7, 0.5, 0.3), empty(), empty()]),
        // Outlines.
        preset("onset skeleton", 1.0, -3.9, [s(Edge, 1.0, 0.55, 0.15), s(Blur, 0.5, 0.2, 0.05), empty(), empty()]),
        preset("partial outlines", 1.0, -9.8, [s(Edge, 1.0, 0.6, 0.85), s(Blur, 0.5, 0.35, 0.0), empty(), empty()]),
        // Glitch.
        preset("pixel sorter", 1.0, 2.2, [s(PixelSort, 1.0, 0.4, 0.55), empty(), empty(), empty()]),
        preset("shuffled tape", 1.0, 0.0, [s(Shuffle, 1.0, 0.32, 0.6), s(Posterize, 0.5, 0.4, 0.2), empty(), empty()]),
        preset("8-bit picture", 1.0, -8.7, [s(Posterize, 1.0, 0.88, 0.35), s(PixelSort, 0.6, 0.55, 0.2), empty(), empty()]),
        // In time with the song.
        preset("sixteenth gate", 1.0, 4.1, [mask(Pattern::Gate, BAR, 0.0), empty(), empty(), empty()]),
        preset("opening filter", 1.0, 1.9, [mask(Pattern::Rise, TWO, 0.0), s(Blur, 0.5, 0.2, 0.1), empty(), empty()]),
        preset("stripes in time", 1.0, 8.2, [mask(Pattern::Stripes, HALF, 0.0), s(Shear, 0.6, 0.6, 0.5), empty(), empty()]),
        preset("noise painter", 0.6, -5.1, [mask(Pattern::Blocks, QUARTER, 1.0), s(Blur, 1.0, 0.3, 0.2), empty(), empty()]),
        // Twisted and grown.
        preset("whirlpool", 1.0, 2.1, [s(Swirl, 1.0, 0.85, 0.42), s(Blur, 0.5, 0.25, 0.1), empty(), empty()]),
        preset("skeleton", 1.0, 3.4, [s(Grow, 1.0, 1.0, 0.5), empty(), empty(), empty()]),
        preset("thick", 1.0, 0.9, [s(Grow, 1.0, 0.0, 0.35), s(Blur, 0.4, 0.2, 0.05), empty(), empty()]),
        // Echoes that keep being edited.
        preset("rising echo", 0.7, -5.9, [s(Shift, 1.0, 0.5 + 7.0 / 48.0, 0.5), s(Feedback, 1.0, 0.5, 0.75), empty(), empty()]),
        preset("blurring echo", 0.7, 2.3, [s(Blur, 1.0, 0.45, 0.25), s(Feedback, 1.0, 0.65, 0.85), empty(), empty()]),
        preset("sorted echo", 0.8, -0.6, [s(PixelSort, 1.0, 0.45, 0.4), s(Feedback, 1.0, 0.3, 0.7), empty(), empty()]),
        // Moshed.
        preset("moshed bar", 1.0, 1.8, [s(Datamosh, 1.0, 0.75, 1.0), empty(), empty(), empty()]),
        preset("vibrato smear", 1.0, 3.1, [s(Datamosh, 1.0, 0.4, 0.8), s(Blur, 0.6, 0.3, 0.15), empty(), empty()]),
        // Everything at once.
        preset(
            "cathedral glitch",
            1.0,
            1.5,
            [s(Shuffle, 0.7, 0.45, 0.4), s(Mirror, 0.5, 0.6, 0.2), s(Blur, 1.0, 0.7, 0.25), mask(Pattern::Stripes, BAR, 0.4)],
        ),
    ]
}

/// Where the user's presets live.
pub fn user_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.map(|b| b.join("SpaceKidLabs").join("RASTER").join("Presets"))
}

/// The user's presets, by name.
pub fn load_user() -> Vec<Preset> {
    let Some(dir) = user_dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut list: Vec<Preset> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Preset>(&t).ok())
        .collect();
    list.sort_by_key(|p| p.name.to_lowercase());
    list
}

/// A file name from a preset name: letters, digits, space, dash, underscore.
pub fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' })
        .collect();
    format!("{}.json", clean.trim())
}

pub fn save_user(p: &Preset) -> Result<(), String> {
    let dir = user_dir().ok_or("no folder for presets")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(file_name(&p.name)), text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factory_presets_are_sound() {
        let list = factory();
        assert!(list.len() >= 16);
        let mut names: Vec<_> = list.iter().map(|p| p.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), list.len(), "names are unique");
        for p in &list {
            assert_eq!(p.slots.len(), SLOTS, "{}", p.name);
            for sl in &p.slots {
                assert_eq!(fx_id(sl.fx()), sl.fx, "{}: unknown effect {}", p.name, sl.fx);
                if sl.fx() == Fx::Mask {
                    assert!(sl.stamp_cells().is_some(), "{}: mask without a stamp", p.name);
                }
            }
        }
    }

    #[test]
    fn presets_round_trip_through_json() {
        for p in factory() {
            let back: Preset = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
            assert_eq!(back, p);
        }
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("my/preset: 1"), "my_preset_ 1.json");
    }
}

#[cfg(test)]
mod levels {
    use super::*;
    use crate::engine::{latency_for, tests::run_with};
    use crate::fx::SlotSettings;
    use std::f32::consts::TAU;

    /// A pad, a kick and hats, like the demo.
    fn music(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.;
                let beat = (t * 2.).fract();
                let roots = [110.0, 87.31, 130.81, 98.0];
                let root = roots[((t / 2.) as usize) % 4];
                let mut pad = 0.0;
                for (k, r) in [1.0, 1.5, 2.0, 2.52, 3.0].iter().enumerate() {
                    pad += (TAU * root * r * t + k as f32).sin() * 0.05;
                }
                let kick = (TAU * (50. + 120. * (-beat * 30.).exp()) * beat).sin() * (-beat * 9.).exp() * 0.4;
                let noise = ((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                let hat = noise * (-(t * 4.).fract() * 40.).exp() * 0.2;
                pad + kick + hat
            })
            .collect()
    }

    fn rms_db(x: &[f32]) -> f32 {
        10. * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-12).log10()
    }

    /// Output level of a preset against the dry signal, in dB.
    pub fn level(p: &Preset, x: &[f32]) -> f32 {
        let m = quality_from_id(&p.quality).fft_size();
        let slots: [SlotSettings; SLOTS] = std::array::from_fn(|i| {
            let sl = &p.slots[i];
            SlotSettings { fx: sl.fx(), on: sl.on, amount: sl.amount, a: sl.a, b: sl.b }
        });
        let stamps: [[u8; CELLS]; SLOTS] = std::array::from_fn(|i| {
            p.slots[i].stamp_cells().map(|c| c.try_into().unwrap()).unwrap_or([255; CELLS])
        });
        let wet = run_with(m, x, &slots, &stamps);
        let lat = latency_for(m);
        let gain = 10f32.powf(p.output / 20.);
        let out: Vec<f32> = (lat..x.len()).map(|i| (x[i - lat] + (wet[i] - x[i - lat]) * p.mix) * gain).collect();
        let skip = 48_000;
        rms_db(&out[skip..]) - rms_db(&x[skip - lat..x.len() - lat])
    }

    /// `cargo test --release factory_levels -- --nocapture` prints each preset's level.
    #[test]
    fn factory_levels() {
        let x = music(48_000 * 8);
        let mut off = Vec::new();
        for p in factory() {
            let db = level(&p, &x);
            println!("{:>20}: {:+5.1} dB  (output {:+.1})", p.name, db, p.output);
            if db.abs() >= 3.0 {
                off.push(format!("{} {db:+.1} dB", p.name));
            }
        }
        assert!(off.is_empty(), "not levelled: {off:?}");
    }
}

#[cfg(test)]
mod user_files {
    use super::*;

    #[test]
    fn save_then_list() {
        let home = std::env::temp_dir().join(format!("raster-presets-{}", std::process::id()));
        std::env::set_var("HOME", &home);
        std::env::set_var("APPDATA", &home);
        std::env::set_var("XDG_DATA_HOME", &home);
        let mut p = factory()[16].clone();
        p.name = "my wash".into();
        p.slots[0].stamp = Some(vec![7; CELLS]);
        save_user(&p).unwrap();
        let list = load_user();
        assert_eq!(list, vec![p]);
        let _ = std::fs::remove_dir_all(home);
    }
}
