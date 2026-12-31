//! RASTER: image processing on a live spectrogram (VST3, CLAP and AU).
//!
//! Per channel: input → STFT picture (brightness = level) → four effect slots → phase
//! rebuilt from the picture alone (RTPGHI) → output, mixed with the dry signal delayed by
//! the same latency.

use nih_plug::prelude::*;
use nih_plug_egui::EguiState;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, RwLock};

pub mod display;
mod editor;
mod handles;
pub mod engine;
pub mod fx;
mod limiter;
pub mod pghi;
pub mod presets;
mod settings;
pub mod stamp;
mod thumbs;
mod update_check;

use display::{Display, RowMap};
use engine::{latency_for, Engine, HopInput, Plans, Quality};
use stamp::{Stamps, CELLS};
use fx::{Fx, SlotSettings, SLOTS};
use limiter::Limiter;

pub struct Raster {
    params: Arc<RasterParams>,
    engines: Vec<Engine>,
    dry: Vec<Vec<f32>>,
    dry_pos: usize,
    latency: usize,
    quality: Quality,
    sample_rate: f32,
    display: Arc<Display>,
    rows: RowMap,
    limiter: Limiter,
    /// The audio thread's copy of each slot's stamp.
    stamp_cache: [[u8; CELLS]; SLOTS],
    /// Song position while the host isn't playing (the stamps keep looping).
    free_beat: f64,
    /// Mosh presses so far, and whether it was down last block.
    mosh_count: u32,
    mosh_down: bool,
    #[cfg(feature = "demo")]
    demo_t: u64,
}

#[derive(Params)]
pub struct SlotParams {
    #[id = "fx"]
    pub fx: EnumParam<Fx>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "amount"]
    pub amount: FloatParam,
    #[id = "a"]
    pub a: FloatParam,
    #[id = "b"]
    pub b: FloatParam,
}

impl SlotParams {
    fn new(i: usize) -> Self {
        let n = i + 1;
        let unit = || FloatRange::Linear { min: 0.0, max: 1.0 };
        Self {
            fx: EnumParam::new(format!("Slot {n} Effect"), Fx::Off),
            on: BoolParam::new(format!("Slot {n} On"), true),
            amount: FloatParam::new(format!("Slot {n} Amount"), 1.0, unit())
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage()),
            a: FloatParam::new(format!("Slot {n} A"), 0.5, unit())
                .with_value_to_string(formatters::v2s_f32_rounded(3)),
            b: FloatParam::new(format!("Slot {n} B"), 0.5, unit())
                .with_value_to_string(formatters::v2s_f32_rounded(3)),
        }
    }

    pub fn settings(&self) -> SlotSettings {
        SlotSettings {
            fx: self.fx.value(),
            on: self.on.value(),
            amount: self.amount.value(),
            a: self.a.value(),
            b: self.b.value(),
        }
    }
}

#[derive(Params)]
pub struct RasterParams {
    #[nested(array, group = "Slot")]
    pub slots: [SlotParams; SLOTS],
    #[id = "quality"]
    pub quality: EnumParam<Quality>,
    #[id = "mix"]
    pub mix: FloatParam,
    #[id = "output"]
    pub output: FloatParam,
    /// Datamosh: a fresh key on demand. Automate it on the beat.
    #[id = "mosh"]
    pub mosh: BoolParam,
    /// Not a control: the window bumps it when something that isn't a knob changes (a painted stamp, the preset's
    /// name), so that the host marks the project as changed and saves it.
    #[id = "edits"]
    pub edits: IntParam,
    /// The Mask slots' stamps, saved with the session.
    #[persist = "stamps"]
    pub stamps: Arc<RwLock<Stamps>>,
    /// The name of the preset last loaded or saved.
    #[persist = "preset-name"]
    pub preset_name: Arc<RwLock<String>>,
    /// Not "editor-state": test builds before 0.1.0 saved windows of another shape under that name.
    #[persist = "editor-state-passes"]
    pub editor_state: Arc<EguiState>,
}

impl Default for RasterParams {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(SlotParams::new),
            quality: EnumParam::new("Quality", Quality::High),
            mix: FloatParam::new("Mix", 1.0, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_smoother(SmoothingStyle::Linear(30.0))
                .with_unit("%")
                .with_value_to_string(formatters::v2s_f32_percentage(0))
                .with_string_to_value(formatters::s2v_f32_percentage()),
            output: FloatParam::new("Output", 0.0, FloatRange::Linear { min: -24.0, max: 24.0 })
                .with_smoother(SmoothingStyle::Linear(30.0))
                .with_unit(" dB")
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            mosh: BoolParam::new("Mosh", false),
            edits: IntParam::new("Edits", 0, IntRange::Linear { min: 0, max: EDITS_MAX }).non_automatable().hide_in_generic_ui(),
            stamps: Arc::new(RwLock::new(Stamps::default())),
            preset_name: Arc::new(RwLock::new("init".into())),
            editor_state: {
                let (w, h) = settings::window_size();
                EguiState::from_size(w, h)
            },
        }
    }
}

const EDITS_MAX: i32 = 1_000_000;
static EDITS: AtomicI32 = AtomicI32::new(0);

/// Tells the host the project changed after an edit that isn't a knob (see `RasterParams::edits`).
pub(crate) fn mark_edit(setter: &ParamSetter, p: &RasterParams) {
    // Counted here too: the host may not have sent the last value back yet.
    let next = (EDITS.load(Ordering::Relaxed).max(p.edits.value()) + 1) % EDITS_MAX;
    EDITS.store(next, Ordering::Relaxed);
    setter.begin_set_parameter(&p.edits);
    setter.set_parameter(&p.edits, next);
    setter.end_set_parameter(&p.edits);
}

impl RasterParams {
    /// The current settings as a preset; Mask slots keep their stamps.
    pub fn capture(&self, name: &str) -> presets::Preset {
        let stamps = self.stamps.read().ok();
        presets::Preset {
            name: name.into(),
            quality: presets::quality_id(self.quality.value()).into(),
            mix: self.mix.value(),
            output: self.output.value(),
            slots: self
                .slots
                .iter()
                .enumerate()
                .map(|(i, sp)| {
                    let fx = sp.fx.value();
                    presets::SlotPreset {
                        fx: presets::fx_id(fx).into(),
                        on: sp.on.value(),
                        amount: sp.amount.value(),
                        a: sp.a.value(),
                        b: sp.b.value(),
                        pattern: None,
                        stamp: if fx == Fx::Mask {
                            stamps.as_ref().and_then(|s| s.slot(i)).map(|c| c.to_vec())
                        } else {
                            None
                        },
                    }
                })
                .collect(),
        }
    }
}

impl Default for Raster {
    fn default() -> Self {
        Self {
            params: Arc::new(RasterParams::default()),
            engines: Vec::new(),
            dry: Vec::new(),
            dry_pos: 0,
            latency: 0,
            quality: Quality::High,
            sample_rate: 48_000.0,
            display: Arc::new(Display::default()),
            rows: RowMap::new(),
            limiter: Limiter::new(48_000.0),
            stamp_cache: [[255; CELLS]; SLOTS],
            free_beat: 0.0,
            mosh_count: 0,
            mosh_down: false,
            #[cfg(feature = "demo")]
            demo_t: 0,
        }
    }
}

impl Raster {
    /// Point every channel at `quality`'s FFT size. Allocation-free.
    fn apply_quality(&mut self, quality: Quality) {
        self.quality = quality;
        let m = quality.fft_size();
        for e in &mut self.engines {
            e.configure(m, self.sample_rate);
        }
        if let Some(e) = self.engines.first() {
            self.rows.configure(&e.geo);
        }
        self.latency = latency_for(m);
        self.limiter.reset();
        for d in &mut self.dry {
            d.iter_mut().for_each(|x| *x = 0.0);
        }
        self.dry_pos = 0;
    }
}

impl Raster {
    /// Picture latency plus the limiter's look-ahead.
    fn total_latency(&self) -> u32 {
        (self.latency + Limiter::latency(self.sample_rate)) as u32
    }
}

impl Plugin for Raster {
    const NAME: &'static str = "RASTER";
    const VENDOR: &'static str = "SpaceKidLabs";
    const URL: &'static str = "https://spacekidlabs.com";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(self.params.clone(), self.display.clone())
    }

    fn initialize(
        &mut self,
        layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl InitContext<Self>,
    ) -> bool {
        self.sample_rate = buffer_config.sample_rate;
        let n = layout.main_output_channels.map(|c| c.get() as usize).unwrap_or(2);
        let plans = Plans::new();
        self.engines = (0..n).map(|i| Engine::new(plans.clone(), 0x2545_F491 ^ (i as u32 * 7919))).collect();
        self.dry = (0..n).map(|_| vec![0.0; latency_for(fx::MAX_M)]).collect();
        self.apply_quality(self.params.quality.value());
        self.limiter = Limiter::new(self.sample_rate);
        self.display.set_sample_rate(self.sample_rate);
        context.set_latency_samples(self.total_latency());
        true
    }

    fn reset(&mut self) {
        let q = self.quality;
        self.apply_quality(q);
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let q = self.params.quality.value();
        if q != self.quality {
            self.apply_quality(q);
            context.set_latency_samples(self.total_latency());
        }
        let settings: [SlotSettings; SLOTS] = std::array::from_fn(|i| self.params.slots[i].settings());
        let lat = self.latency;

        // The stamps of the Mask slots; when the editor holds the lock, keep last block's.
        if settings.iter().any(|s| s.fx == Fx::Mask) {
            if let Ok(stamps) = self.params.stamps.try_read() {
                for (i, cache) in self.stamp_cache.iter_mut().enumerate() {
                    if let Some(cells) = stamps.slot(i) {
                        cache.copy_from_slice(cells);
                    }
                }
            }
        }

        // Song position: the host's while it plays, our own clock (at its tempo) otherwise.
        let transport = context.transport();
        let tempo = transport.tempo.unwrap_or(120.0);
        let bps = tempo / 60.0 / self.sample_rate as f64;
        self.display.set_tempo(tempo as f32);
        let bar_beats = match (transport.time_sig_numerator, transport.time_sig_denominator) {
            (Some(n), Some(d)) if n > 0 && d > 0 => n as f64 * 4.0 / d as f64,
            _ => 4.0,
        };
        let mut beat = match transport.pos_beats() {
            Some(b) if transport.playing => b,
            _ => self.free_beat,
        };
        let mosh = self.params.mosh.value();
        if mosh && !self.mosh_down {
            self.mosh_count = self.mosh_count.wrapping_add(1);
        }
        self.mosh_down = mosh;
        let stamps = self.stamp_cache;
        let mut hop = HopInput { slots: settings, stamps: &stamps, beats_per_sample: bps, bar_beats, mosh: self.mosh_count };

        for mut frame in buffer.iter_samples() {
            let mix = self.params.mix.smoothed.next();
            let gain = util::db_to_gain(self.params.output.smoothed.next());
            let mut made_column = false;
            #[cfg(feature = "demo")]
            let demo = {
                self.demo_t += 1;
                demo_signal(self.demo_t, self.sample_rate) * demo_gain()
            };
            let mut outs = [0.0f32; 2];
            let channels = frame.len();
            for (ch, sample) in frame.iter_mut().enumerate() {
                #[cfg(feature = "demo")]
                {
                    *sample = demo;
                }
                let Some(engine) = self.engines.get_mut(ch) else { continue };
                let x = *sample;
                let (wet, new_col) = engine.process(x, &hop, beat);
                made_column |= new_col && ch == 0;
                let d = &mut self.dry[ch];
                let dry = d[self.dry_pos];
                d[self.dry_pos] = x;
                if ch < 2 {
                    outs[ch] = (dry + (wet - dry) * mix) * gain;
                }
            }
            // Never clip: the look-ahead limiter, linked across the channels.
            let (l, r) = self.limiter.tick(outs[0], if channels > 1 { outs[1] } else { outs[0] });
            if let Some(s) = frame.get_mut(0) {
                *s = l;
            }
            if let Some(s) = frame.get_mut(1) {
                *s = r;
            }
            self.dry_pos = (self.dry_pos + 1) % lat;
            if made_column {
                let e = &self.engines[0];
                self.display.push(&self.rows, |stage| e.last_column(stage));
                self.display.set_position(beat - e.column_age() as f64 * bps, bar_beats);
                // Knob moves take effect from the next column.
                hop.slots = std::array::from_fn(|i| self.params.slots[i].settings());
            }
            beat += bps;
        }
        self.free_beat = beat;
        self.display.note_limiting(self.limiter.reduction);
        self.limiter.reduction = 1.0;
        ProcessStatus::Normal
    }
}

#[cfg(feature = "demo")]
/// Dev only: RASTER_DEMO_DB=-24 plays the test signal quieter, to check the picture
/// with ordinary levels.
fn demo_gain() -> f32 {
    static G: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *G.get_or_init(|| {
        let db = std::env::var("RASTER_DEMO_DB").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.);
        10f32.powf(db / 20.)
    })
}

/// `demo` feature: a pad, a kick and hats, so the standalone has something to show.
#[cfg(feature = "demo")]
fn demo_signal(t: u64, sr: f32) -> f32 {
    use std::f32::consts::TAU;
    let s = t as f32 / sr;
    let beat = (s * 2.0).fract();
    let bar = ((s / 2.0) as u32) % 4;
    let roots = [110.0, 87.31, 130.81, 98.0];
    let root = roots[bar as usize];
    let mut pad = 0.0;
    for (i, r) in [1.0, 1.5, 2.0, 2.52, 3.0].iter().enumerate() {
        pad += (TAU * root * r * s + i as f32).sin() * 0.06;
    }
    let kick_f = 50.0 + 120.0 * (-beat * 30.0).exp();
    let kick = (TAU * kick_f * beat / 2.0 * 2.0).sin() * (-beat * 9.0).exp() * 0.5;
    let half = (s * 4.0).fract();
    let mut n = (t.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
    n *= (-half * 40.0).exp() * 0.25;
    pad + kick + n
}

impl ClapPlugin for Raster {
    const CLAP_ID: &'static str = "com.spacekidlabs.raster";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Image processing on a live spectrogram: blur, shift, rotate, sort and shuffle the picture of the sound");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Mono, ClapFeature::Glitch];
}

impl Vst3Plugin for Raster {
    const VST3_CLASS_ID: [u8; 16] = *b"SpKLRasterSpcImg";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx];
}

nih_export_clap!(Raster);
nih_export_vst3!(Raster);
// The AU: scripts/bundle-au.py puts this same library in RASTER.component.
#[cfg(target_os = "macos")]
clap_wrapper::export_auv2!();
