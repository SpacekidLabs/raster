//! RASTER's window: **Passes**.
//!
//! The same moment of the sound five times, left to right: what goes in, then what each of the
//! four slots makes of it. Ink was already there, pink is what the slot added, grey is what it
//! took away. On each picture is a handle that shows what the effect does (handles.rs); under it
//! the slot's name (the menu of 15 effects), on square, and bars for A, B and Mix, drawn in the
//! picture's own dither. Right of the pictures: Mix all and Output.
//!
//! Laid out at 1200 × 664 points and zoomed to the window. One picture cell is 2 × 2 points.

use crate::display::{Display, Pic, COLS, ROWS, STAGES};
use crate::engine::{hop_for, latency_for, Quality};
use crate::fx::{Fx, F_LOW, SLOTS};
use crate::handles::{self, Time, Which, COLS_PER_CELL};
use crate::limiter::Limiter;
use crate::presets::{self, Preset};
use crate::stamp::{self, Pattern, SH, SW};
use crate::thumbs::{self, Thumbs};
use crate::update_check::{BannerStyle, UpdateCheck};
use crate::{mark_edit, settings, RasterParams};
use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, egui::*, EguiState};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const WIDTH: f32 = 1200.;
/// The layout's own size; the window zooms it.
const LAYOUT_W: f32 = 1200.;
const LAYOUT_H: f32 = 664.;
const MIN_WIDTH: f32 = 760.;
const MAX_WIDTH: f32 = 1800.;
/// Pictures can be dropped on the window. Not on Linux: baseview has no file drop there yet.
const DROPS: bool = !cfg!(target_os = "linux");

const PAPER: Color32 = Color32::from_rgb(0xf2, 0xef, 0xe6);
const INK: Color32 = Color32::from_rgb(0x17, 0x16, 0x1b);
/// What a slot added.
const PINK: Color32 = Color32::from_rgb(0xff, 0x3b, 0x6b);
/// What a slot took away.
const GONE: Color32 = Color32::from_rgb(0xcd, 0xc9, 0xc0);
/// The picture of a slot that is empty or off, and switched-off controls.
const PALE: Color32 = Color32::from_rgb(0x96, 0x93, 0x8e);
const HOVER: Color32 = Color32::from_rgb(0xdf, 0xdb, 0xd0);

/// 8 × 8 Bayer matrix: which level turns a cell to ink.
const BAYER: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60, 28, 52, 20, 62, 30, 54,
    22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15, 47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29,
    53, 21,
];
pub fn threshold(x: usize, y: usize) -> f32 {
    (BAYER[(y & 7) * 8 + (x & 7)] as f32 + 0.5) / 64.
}

// ---------------------------------------------------------------- layout (points)
const TOP: f32 = 52.;
/// One picture: `handles::W` × `handles::H` cells of 2 points.
const CELL: f32 = 2.;
const PW: f32 = handles::W as f32 * CELL;
const PH: f32 = handles::H as f32 * CELL;
const BASE: f32 = TOP + PH;
const OUT_X: f32 = STAGES as f32 * PW;

/// The effects in the menu, in order (Off is "click the lit one again").
const KEYS: [Fx; 15] = [
    Fx::Blur,
    Fx::Sharpen,
    Fx::Edge,
    Fx::Shift,
    Fx::Shear,
    Fx::Rotate,
    Fx::Mirror,
    Fx::PixelSort,
    Fx::Shuffle,
    Fx::Posterize,
    Fx::Mask,
    Fx::Swirl,
    Fx::Grow,
    Fx::Feedback,
    Fx::Datamosh,
];

#[derive(Default, PartialEq)]
enum Popup {
    #[default]
    None,
    Presets,
    Save(String),
    /// The effect menu for a slot.
    Effects(usize),
}

/// The effect list's thumbnails while it is open.
struct FxList {
    thumbs: Thumbs,
    tex: Vec<TextureHandle>,
}

struct View {
    /// The slot used last (dropped pictures go to it if it is a Mask).
    selected: usize,
    /// Factory presets, then the user's.
    presets: Vec<Preset>,
    factory_count: usize,
    /// The preset as loaded, to tell when the knobs have moved since (shown with a *).
    loaded: Option<Preset>,
    popup: Popup,
    popup_opened: u64,
    fx_list: Option<FxList>,
    note: Option<(String, Instant)>,
    /// The Mask slot whose stamp is open for painting over the pictures.
    canvas: Option<usize>,
    frame: u64,
    /// The window's width when last looked at, to notice when it is made larger or smaller.
    width: Option<u32>,
    /// The stamp is being painted: the host hears of it once, when the mouse lets go.
    painting: bool,
    picture: Option<TextureHandle>,
    /// The display's pictures, copied so that the audio thread waits as little as possible, and how
    /// many columns of them so far. Only what is new is copied.
    copy: Vec<u8>,
    copied: u64,
    head: usize,
    /// The brightest pixel of each of those columns.
    tops: Vec<u8>,
    /// The same pictures in whole cells: the brightest of `COLS_PER_CELL` columns, for the rows shown.
    /// A row of `CELLS_KEPT` cells for each stage, one after the other.
    bright: Vec<u8>,
    cells: Vec<Color32>,
    /// What the pictures were drawn from: columns so far, and which slots work.
    seen: (u64, [bool; SLOTS]),
    /// The pictures changed the last time they were drawn.
    moving: bool,
    /// Bars and other dithered things, drawn once for each value.
    dither: HashMap<&'static str, [Option<(u64, TextureHandle)>; SLOTS]>,
    stamp_tex: [Option<TextureHandle>; SLOTS],
    /// Song position heard now and beats per bar.
    pos: (f64, f64),
    time: Time,
    rate: f32,
    load_error: Option<String>,
    /// Deepest limiter gain lately, and when it was.
    limit: (f32, Instant),
    rng: u32,
    /// The pictures' recent peak brightness, so they level themselves, and when the window last looked for new ones.
    peak: f32,
    levelled: Instant,
}

impl Default for View {
    fn default() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        Self {
            selected: 0,
            presets: Vec::new(),
            factory_count: 0,
            loaded: None,
            popup: Popup::None,
            popup_opened: 0,
            fx_list: None,
            note: None,
            canvas: None,
            frame: 0,
            width: None,
            painting: false,
            picture: None,
            copy: vec![0; STAGES * ROWS * COLS],
            copied: 0,
            head: 0,
            tops: vec![0; COLS],
            bright: vec![0; handles::H * STAGES * CELLS_KEPT],
            cells: vec![PAPER; STAGES * handles::W * handles::H],
            seen: (u64::MAX, [false; SLOTS]),
            moving: true,
            dither: HashMap::new(),
            stamp_tex: Default::default(),
            pos: (0.0, 4.0),
            time: Time { cells_per_beat: 31.25, bar_beats: 4. },
            rate: 48_000.,
            load_error: None,
            limit: (1.0, Instant::now()),
            rng: seed | 1,
            peak: 0.,
            levelled: Instant::now(),
        }
    }
}

impl View {
    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x as f32 / u32::MAX as f32
    }

    fn open(&mut self, popup: Popup) {
        self.popup = if self.popup == popup { Popup::None } else { popup };
        self.popup_opened = self.frame;
        self.fx_list = None;
    }
}

pub fn create(p: Arc<RasterParams>, display: Arc<Display>) -> Option<Box<dyn Editor>> {
    let window = p.editor_state.clone();
    create_egui_editor(
        p.editor_state.clone(),
        (View::default(), UpdateCheck::new("raster", "RASTER", env!("CARGO_PKG_VERSION"))),
        |ctx, (view, _)| opened(ctx, view),
        move |ctx, setter, (view, update)| {
            let width = window.size().0;
            if view.width.replace(width).is_some_and(|w| w != width) {
                settings::keep_width(width);
            }
            let zoom = zoom_for(width);
            if (ctx.zoom_factor() - zoom).abs() > f32::EPSILON {
                ctx.set_zoom_factor(zoom);
            }
            view.frame += 1;
            if view.frame == 1 {
                reload_presets(view);
                let name = p.preset_name.read().map(|n| n.clone()).unwrap_or_default();
                view.loaded = view.presets.iter().find(|q| q.name == name).cloned();
            }
            refresh_picture(ctx, &p, view, &display);
            // At every tick of the window's timer (66 a second) while something moves. The window itself
            // goes down to ten a second when nothing has moved for a while: see egui-baseview's pace.rs.
            ctx.request_repaint_after(Duration::ZERO);
            view.pos = display.position();
            view.rate = display.sample_rate();
            let hop_s = hop_for(p.quality.value().fft_size()) as f32 / view.rate;
            view.time = Time {
                cells_per_beat: 60. / display.tempo().max(1.) / (hop_s * COLS_PER_CELL as f32),
                bar_beats: view.pos.1,
            };
            let gain = display.take_limiting();
            if gain < 0.999 && (gain <= view.limit.0 || view.limit.1.elapsed() > Duration::from_millis(800)) {
                view.limit = (gain, Instant::now());
            }
            take_loaded_file(setter, &p, view);
            refresh_stamps(ctx, &p, view);
            CentralPanel::default()
                .frame(Frame::NONE.fill(PAPER))
                .show(ctx, |ui| show(ui, setter, &p, view));
            resize_corner(ctx, &window);
            update.show(ctx, BannerStyle { fill: PAPER, ink: INK, accent: INK, line: INK });
        },
    )
}

// ---------------------------------------------------------------- drawing helpers

/// Each time the window opens. The host closes it and opens another, with an egui context of its own, but what
/// this plugin keeps for its window stays: pictures made for the old window aren't in the new one, so they are made again.
fn opened(ctx: &Context, view: &mut View) {
    view.width = None;
    view.painting = false;
    view.picture = None;
    view.stamp_tex = Default::default();
    view.dither.clear();
    view.popup = Popup::None;
    view.fx_list = None;
    style(ctx);
}

fn style(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "grotesk".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/space-grotesk-latin-700-normal.ttf"))),
    );
    fonts.font_data.insert(
        "mono".into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/space-mono-latin-400-normal.ttf"))),
    );
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "grotesk".into());
    fonts.families.insert(FontFamily::Name("mono".into()), vec!["mono".into()]);
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    style.visuals = Visuals::light();
    style.visuals.override_text_color = Some(INK);
    style.visuals.panel_fill = PAPER;
    style.visuals.window_fill = PAPER;
    style.visuals.window_stroke = Stroke::new(2., INK);
    style.visuals.window_corner_radius = CornerRadius::ZERO;
    style.visuals.menu_corner_radius = CornerRadius::ZERO;
    style.visuals.window_shadow = Shadow::NONE;
    style.visuals.popup_shadow = Shadow::NONE;
    style.visuals.extreme_bg_color = Color32::WHITE;
    style.visuals.selection.bg_fill = GONE;
    style.visuals.selection.stroke = Stroke::new(1., INK);
    for w in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.noninteractive,
    ] {
        w.corner_radius = CornerRadius::ZERO;
    }
    style.visuals.widgets.inactive.weak_bg_fill = HOVER;
    style.visuals.widgets.hovered.weak_bg_fill = GONE;
    ctx.set_style(style);
}

fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

const FULL_UV: Rect = Rect { min: pos2(0., 0.), max: pos2(1., 1.) };

/// Text with its left, centre or right edge at `at`, its middle on that height.
fn text(ui: &Ui, at: Pos2, align: Align2, s: &str, size: f32, color: Color32) -> Rect {
    ui.painter().text(at, align, s, font(size), color)
}

/// The window's own way to write values: a space before %, a real minus.
fn tidy(s: &str) -> String {
    s.trim_start_matches('^').trim_end_matches(" steps").replace('%', " %").replace("  %", " %").replace('-', "−")
}

fn title(s: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for w in s.split(' ') {
        let mut c = w.chars();
        words.push(c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str()));
    }
    words.join(" ")
}

fn hand(ui: &Ui) {
    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
}

fn set_now<P: Param>(setter: &ParamSetter, param: &P, v: P::Plain) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, v);
    setter.end_set_parameter(param);
}

/// Scroll on a control: stepped parameters move one step, the rest a little.
fn nudge<P: Param>(setter: &ParamSetter, p: &P, scroll: f32, fine: bool) {
    let now = p.unmodulated_normalized_value();
    let v = match p.step_count() {
        Some(n) => (now + scroll.signum() / n as f32).clamp(0., 1.),
        None => (now + scroll * if fine { 0.0002 } else { 0.002 }).clamp(0., 1.),
    };
    setter.begin_set_parameter(p);
    setter.set_parameter_normalized(p, v);
    setter.end_set_parameter(p);
}

/// Scroll and double-click, the same on every control that holds a value.
fn scroll_and_reset<P: Param>(ui: &Ui, r: &Response, p: &P, setter: &ParamSetter) {
    if r.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0. {
            nudge(setter, p, scroll, ui.input(|i| i.modifiers.shift));
        }
    }
    if r.double_clicked() {
        setter.begin_set_parameter(p);
        setter.set_parameter_normalized(p, p.default_normalized_value());
        setter.end_set_parameter(p);
    }
}

/// A picture of `size` cells in one colour, drawn again only when `value` changes.
fn dithered(
    ctx: &Context,
    view: &mut View,
    name: &'static str,
    slot: usize,
    size: [usize; 2],
    value: u64,
    ink: impl Fn(usize, usize) -> bool,
) -> TextureId {
    let kept = &mut view.dither.entry(name).or_default()[slot];
    if let Some((v, t)) = kept {
        if *v == value {
            return t.id();
        }
    }
    let pixels = (0..size[0] * size[1])
        .map(|i| if ink(i % size[0], i / size[0]) { Color32::WHITE } else { Color32::TRANSPARENT })
        .collect();
    let image = ColorImage { size, pixels };
    match kept {
        Some((v, t)) => {
            *v = value;
            t.set(image, TextureOptions::NEAREST);
            t.id()
        }
        None => {
            let t = ctx.load_texture(name, image, TextureOptions::NEAREST);
            let id = t.id();
            *kept = Some((value, t));
            id
        }
    }
}

/// The SpaceKidLabs logo: the Lissajous mark and the wordmark, as in the sister plugins.
fn spacekidlabs(ui: &Ui, at: Pos2, s: f32, ink: Color32) -> f32 {
    let p = |x: f32, y: f32| pos2(at.x + (x - 16.) * s, at.y + (y - 40.) * s);
    let mark: Vec<Pos2> = (0..=240)
        .map(|i| {
            let t = std::f32::consts::TAU * i as f32 / 240.;
            p(40. + 24. * (3. * t).cos(), 40. + 24. * (2. * t).sin())
        })
        .collect();
    ui.painter().add(Shape::line(mark, Stroke::new(1.25, ink)));
    let mut right = at.x;
    for (word, size, track, base) in [("SPACEKID", 32., 0.1, 41.92), ("LABS", 16., 1.15, 61.12)] {
        let pitch = size * (0.612 + track);
        for (i, c) in word.chars().enumerate() {
            let g = ui.painter().layout_no_wrap(c.to_string(), FontId::new(size * s, FontFamily::Name("mono".into())), ink);
            let baseline = g.rows.first().and_then(|r| r.glyphs.first()).map_or(0., |gl| gl.pos.y);
            let pos = p(91.2 + pitch * i as f32, base) - vec2(0., baseline);
            right = right.max(pos.x + g.size().x);
            ui.painter().galley(pos, g, ink);
        }
    }
    right
}


/// A flat key: ink outline, lit = ink with paper text.
fn key(ui: &mut Ui, r: Rect, label: &str, on: bool, size: f32, id: impl std::hash::Hash) -> Response {
    let resp = ui.interact(r, Id::new(("key", id)), Sense::click());
    ui.painter().rect_filled(r, 0, if on { INK } else if resp.hovered() { HOVER } else { PAPER });
    ui.painter().rect_stroke(r, 0, Stroke::new(2., INK), StrokeKind::Inside);
    if resp.hovered() {
        hand(ui);
    }
    text(ui, r.center(), Align2::CENTER_CENTER, label, size, if on { PAPER } else { INK });
    resp
}

// ---------------------------------------------------------------- the pictures

/// How far the level the pictures are drawn at comes down after a loud part, at each tick of the
/// window's timer that brought something new.
const FALL: f32 = 0.004;
/// The window's timer, in seconds.
const TICK: f32 = 0.015;

fn working(p: &RasterParams) -> [bool; SLOTS] {
    std::array::from_fn(|i| p.slots[i].fx.value() != Fx::Off && p.slots[i].on.value())
}

/// Cells the display's columns make.
const CELLS_KEPT: usize = COLS / COLS_PER_CELL;

/// Copies the columns that came in since the last time.
fn take_new(view: &mut View, pic: &Pic) {
    for c in pic.count - (pic.count - view.copied).min(COLS as u64)..pic.count {
        let x = (c % COLS as u64) as usize;
        let mut top = 0;
        for (from, to) in pic.stages.iter().zip(view.copy.chunks_exact_mut(ROWS * COLS)) {
            for (from, to) in from.chunks_exact(COLS).zip(to.chunks_exact_mut(COLS)) {
                to[x] = from[x];
                top = top.max(from[x]);
            }
        }
        view.tops[x] = top;
    }
}

/// Makes the whole cells that are new, out of `count` columns.
fn fresh_cells(view: &mut View, count: u64) {
    // Whole cells only.
    let whole = |columns: u64| columns / COLS_PER_CELL as u64;
    for c in whole(count) - (whole(count) - whole(view.copied)).min(CELLS_KEPT as u64)..whole(count) {
        let at = (c % CELLS_KEPT as u64) as usize;
        for (y, row) in view.bright.chunks_exact_mut(STAGES * CELLS_KEPT).enumerate() {
            for s in 0..STAGES {
                let i = (s * ROWS + y) * COLS + at * COLS_PER_CELL;
                row[s * CELLS_KEPT + at] = view.copy[i..i + COLS_PER_CELL].iter().copied().max().unwrap_or(0);
            }
        }
    }
    view.copied = count;
}

fn refresh_picture(ctx: &Context, p: &RasterParams, view: &mut View, display: &Display) {
    const W: usize = handles::W;
    const H: usize = handles::H;
    // One tick, or the ones a window at rest has sat out.
    let ticks = (view.levelled.elapsed().as_secs_f32() / TICK).round().clamp(1., 7.);
    view.levelled = Instant::now();
    let count = {
        let Ok(pic) = display.pic.lock() else { return };
        let seen = (pic.count, working(p));
        if seen == view.seen && view.picture.is_some() {
            view.moving = false;
            return;
        }
        view.seen = seen;
        view.head = pic.head;
        take_new(view, &pic);
        pic.count
    };
    fresh_cells(view, count);

    // Auto level, the same for all five: about 50 dB below the loudest part shown (falling back
    // slowly) is blank, and never below about −80 dB, so silence stays empty.
    let top = view.tops.iter().copied().max().unwrap_or(0) as f32 / 255.;
    view.peak = top.max(view.peak - FALL * ticks);
    if top <= 0.18 && !view.moving && view.picture.is_some() {
        return; // Still silent: the pictures stay blank.
    }
    let lo = (view.peak - 0.48).max(0.18);
    let span = (view.peak - 0.02 - lo).max(0.15);
    view.moving = paint(view, lo, span);
    if view.moving || view.picture.is_none() {
        let image = ColorImage { size: [STAGES * W, H], pixels: view.cells.clone() };
        match &mut view.picture {
            Some(t) => t.set(image, TextureOptions::NEAREST),
            None => view.picture = Some(ctx.load_texture("raster-pictures", image, TextureOptions::NEAREST)),
        }
    }
}

/// Colours every cell; `lo` is blank and `lo + span` full ink. True when any of them changed.
fn paint(view: &mut View, lo: f32, span: f32) -> bool {
    const W: usize = handles::W;
    // The first brightness that is ink, for each place in the dither.
    let shown: [f32; 256] = std::array::from_fn(|v| ((v as f32 / 255. - lo) / span).clamp(0., 1.));
    let first: [u16; 64] = std::array::from_fn(|i| {
        let level = threshold(i % 8, i / 8);
        shown.iter().position(|v| *v > level).unwrap_or(256) as u16
    });
    // Each cell keeps its place in the dither while it scrolls, so nothing flickers.
    let last = (view.copied / COLS_PER_CELL as u64) as usize;
    let live = view.seen.1;
    let mut moving = false;
    let mut to = view.cells.chunks_exact_mut(W);
    for (y, row) in view.bright.chunks_exact(STAGES * CELLS_KEPT).enumerate() {
        let level = |x: usize| first[(y & 7) * 8 + ((last + x) & 7)];
        // Inked, for this stage and the one before.
        let (mut now, mut before) = ([false; W], [false; W]);
        for (s, cells) in row.chunks_exact(CELLS_KEPT).enumerate() {
            // The last W cells, oldest first; before the first column there is nothing.
            let from = (last + CELLS_KEPT - W) % CELLS_KEPT;
            let (late, early) = cells.split_at(from);
            for (x, (ink, v)) in now.iter_mut().zip(early.iter().chain(late)).enumerate() {
                *ink = *v as u16 >= level(x) && last + x >= W;
            }
            let [blank, gone, added, kept] = match s {
                0 => [PAPER, PAPER, INK, INK],
                _ if live[s - 1] => [PAPER, GONE, PINK, INK],
                _ => [PAPER, PAPER, PALE, PALE],
            };
            if let Some(to) = to.next() {
                for (c, (is, was)) in to.iter_mut().zip(now.iter().zip(&before)) {
                    let new = if *is { if *was { kept } else { added } } else if *was { gone } else { blank };
                    moving |= *c != new;
                    *c = new;
                }
            }
            before = now;
        }
    }
    moving
}

fn panel(stage: usize) -> Rect {
    rect(stage as f32 * PW, TOP, PW, PH)
}

/// Something solid on a picture, with a thin paper edge so that it also stands out where the picture is dark.
fn on_ink(ui: &Ui, r: Rect, fill: Color32) {
    ui.painter().rect_filled(r.expand(1.5), 0, PAPER);
    ui.painter().rect_filled(r, 0, fill);
}

/// A value on ink, as on the handles. Returns its rect.
fn pill(ui: &Ui, left: f32, top: f32, s: &str) -> Rect {
    let g = ui.painter().layout_no_wrap(s.to_string(), font(13.), PAPER);
    let r = rect(left, top, g.size().x + 14., 20.);
    on_ink(ui, r, INK);
    ui.painter().galley(r.center() - g.size() / 2., g, PAPER);
    r
}

/// The effect's lines and handles, on its picture.
fn handle(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View, i: usize) {
    let sp = &p.slots[i];
    let fx = sp.fx.value();
    let area = panel(i + 1);
    let to_screen = |c: Pos2| area.min + c.to_vec2() * CELL;
    let painter = ui.painter().with_clip_rect(area.shrink2(vec2(1., 0.)));
    let (a, b) = (sp.a.value(), sp.b.value());

    if fx == Fx::Posterize {
        // The steps, dark to light, blank below the gate.
        let (top, bottom, left) = handles::SCALE;
        let r = Rect::from_min_max(to_screen(pos2(left, top)), to_screen(pos2(left + handles::SCALE_W, bottom)));
        let m = crate::fx::Mapped::new(fx, a, b);
        let value = (m.levels as u64) << 32 | m.gate.to_bits() as u64;
        let (w, h) = (handles::SCALE_W as usize, (bottom - top) as usize);
        let tex = dithered(ui.ctx(), view, "scale", i, [w, h], value, |x, y| {
            let v = 1. - (y as f32 + 0.5) / h as f32;
            let steps = (m.levels - 1) as f32;
            v >= m.gate && (v * steps).round() / steps > threshold(x, y)
        });
        painter.rect_filled(r, 0, PAPER);
        painter.image(tex, r, FULL_UV, INK);
        painter.rect_stroke(r, 0, Stroke::new(2.5, INK), StrokeKind::Outside);
    }
    let lines = handles::lines(fx, a, b, view.time);
    for (width, color) in [(7., PAPER), (2.5, INK)] {
        for l in &lines {
            painter.add(Shape::line(l.iter().map(|c| to_screen(*c)).collect(), Stroke::new(width, color)));
        }
    }

    for which in [Which::A, Which::B] {
        let Some(at) = handles::grip(fx, which, a, b, view.time) else { continue };
        let param = if which == Which::A { &sp.a } else { &sp.b };
        let c = to_screen(at);
        let r = ui.interact(Rect::from_center_size(c, vec2(28., 28.)), Id::new(("grip", i, which == Which::A)), Sense::click_and_drag());
        // Where the mouse has pulled it, and the value so far: the knob itself follows only once
        // the host has taken the change, so it can't be read back in between.
        let pulled = r.id.with("pulled");
        if r.drag_started() {
            setter.begin_set_parameter(param);
            ui.data_mut(|d| d.insert_temp(pulled, (at, param.unmodulated_normalized_value())));
        }
        if r.dragged() {
            let fine = if ui.input(|i| i.modifiers.shift) { 0.15 } else { 1. };
            let moved = r.drag_delta() / CELL * fine;
            let (from, old) = ui.data(|d| d.get_temp::<(Pos2, f32)>(pulled)).unwrap_or((at, param.unmodulated_normalized_value()));
            let to = from + moved;
            let (now_a, now_b) = if which == Which::A { (old, sp.b.unmodulated_normalized_value()) } else { (sp.a.unmodulated_normalized_value(), old) };
            let v = handles::pull(fx, which, now_a, now_b, view.time, to, moved);
            ui.data_mut(|d| d.insert_temp(pulled, (to, v)));
            if v != old {
                setter.set_parameter_normalized(param, v);
            }
        }
        if r.drag_stopped() {
            setter.end_set_parameter(param);
        }
        scroll_and_reset(ui, &r, param, setter);
        let hot = r.hovered() || r.dragged();
        if hot {
            ui.ctx().set_cursor_icon(if r.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
            view.selected = i;
        }
        painter.circle_filled(c, 11.5, PAPER);
        painter.circle(c, if hot { 10. } else { 8.5 }, PAPER, Stroke::new(3., INK));

        // Its value beside it. Shear's curve and the line both handles share say enough with one.
        if (fx, which) == (Fx::Shear, Which::B) && !hot {
            continue;
        }
        let names = fx.knob_names();
        let k = if which == Which::A { 0 } else { 1 };
        let value = tidy(&fx.format(k, if k == 0 { a } else { b }));
        let w = ui.painter().layout_no_wrap(value.clone(), font(13.), PAPER).size().x + 14.;
        let (left, top) = match fx {
            Fx::Mirror => (area.left() + 10., if at.y < 20. { c.y + 12. } else { c.y - 32. }),
            Fx::Mask | Fx::Datamosh => (area.left() + 32., area.top() + 28.),
            // Halfway along the arrow and the bracket.
            Fx::Shift => {
                let tip = handles::lines(fx, a, b, view.time)[0][1];
                (c.x + 16., (c.y + to_screen(tip).y) / 2. - 10.)
            }
            Fx::PixelSort => (c.x - 16. - w, (c.y + to_screen(pos2(0., 133.)).y) / 2. - 10.),
            _ if c.x + 16. + w < area.right() - 4. => (c.x + 16., c.y - 10.),
            _ => (c.x - 16. - w, c.y - 10.),
        };
        pill(ui, left, top.clamp(area.top() + 3., area.bottom() - 23.), &value);
        r.on_hover_text(if k == 0 { names.0 } else { names.1 });
    }

    // Bottom right: what else this effect does with a click.
    let corner = rect(area.right() - 64., area.bottom() - 34., 54., 22.);
    match fx {
        Fx::Mask => {
            let r = ui.interact(corner, Id::new(("paint", i)), Sense::click()).on_hover_text(if DROPS { "paint the stamp (or drop a picture on RASTER)" } else { "paint the stamp, or load a picture" });
            on_ink(ui, corner, INK);
            text(ui, corner.center(), Align2::CENTER_CENTER, "Paint", 13., PAPER);
            if r.hovered() {
                hand(ui);
            }
            if r.clicked() {
                view.selected = i;
                view.canvas = Some(i);
                view.load_error = None;
            }
        }
        Fx::Datamosh => {
            // Held down = the Mosh parameter on; each press takes a fresh key.
            let down = p.mosh.value();
            let r = ui
                .interact(corner, Id::new(("mosh", i)), Sense::click())
                .on_hover_text("take a fresh key now (the Mosh parameter, for automation)");
            on_ink(ui, corner, if down { PINK } else { INK });
            text(ui, corner.center(), Align2::CENTER_CENTER, "Mosh", 13., PAPER);
            if r.hovered() {
                hand(ui);
            }
            let held = r.is_pointer_button_down_on();
            if held != down {
                set_now(setter, &p.mosh, held);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- bars

/// A value as a strip of dither, light to dark. Press or drag to set it, Shift for fine, double-click
/// resets, scroll nudges. `upright` = a tall fader.
#[allow(clippy::too_many_arguments)]
fn bar<P: Param>(ui: &mut Ui, view: &mut View, r: Rect, upright: bool, p: &P, setter: &ParamSetter, name: &'static str, slot: usize, live: bool, hint: &str) {
    let v = if live { p.unmodulated_normalized_value() } else { 0. };
    if live {
        let resp = ui.interact(if upright { r.expand2(vec2(5., 4.)) } else { r.expand2(vec2(3., 6.)) }, Id::new(("bar", name, slot)), Sense::click_and_drag());
        let held = resp.id.with("held");
        let was = ui.data(|d| d.get_temp::<f32>(held));
        if resp.is_pointer_button_down_on() {
            if let Some(m) = resp.interact_pointer_pos() {
                let fine = ui.input(|i| i.modifiers.shift);
                let there = if upright { (r.bottom() - m.y) / r.height() } else { (m.x - r.left()) / r.width() };
                let d = ui.input(|i| i.pointer.delta());
                let to = match was {
                    Some(old) if fine => old + 0.15 * if upright { -d.y / r.height() } else { d.x / r.width() },
                    None if fine => v,
                    _ => there,
                }
                .clamp(0., 1.);
                if was.is_none() {
                    setter.begin_set_parameter(p);
                    view.selected = slot;
                }
                ui.data_mut(|d| d.insert_temp(held, to));
                if (to - p.unmodulated_normalized_value()).abs() > 1e-6 {
                    setter.set_parameter_normalized(p, to);
                }
            }
        } else if was.is_some() {
            setter.end_set_parameter(p);
            ui.data_mut(|d| d.remove::<f32>(held));
        }
        scroll_and_reset(ui, &resp, p, setter);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(if upright { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
        }
        resp.on_hover_text(hint);
    }
    let size = [(r.width() / CELL) as usize, (r.height() / CELL) as usize];
    let tex = dithered(ui.ctx(), view, name, slot, size, v.to_bits() as u64, |x, y| {
        let (pos, from) = if upright { (1. - y as f32 / size[1] as f32, 0.12) } else { (x as f32 / size[0] as f32, 0.18) };
        if pos < v {
            from + (1. - from) * pos / v.max(0.01) > threshold(x, y)
        } else if upright {
            x % (size[0] - 1) == 0 && y % 3 == 0
        } else {
            y == size[1] - 1 && x % 3 == 0
        }
    });
    let ink = if live { INK } else { PALE };
    ui.painter().image(tex, r, FULL_UV, ink);
    let mark = if upright {
        rect(r.left() - 4., r.bottom() - r.height() * v - 3., r.width() + 8., 6.)
    } else {
        rect(r.left() + (r.width() - 4.) * v, r.top() - 3., 5., r.height() + 6.)
    };
    ui.painter().rect_filled(mark, 0, ink);
}

// ---------------------------------------------------------------- the window

fn show(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    if let Some(t) = &view.picture {
        ui.painter().image(t.id(), rect(0., TOP, OUT_X, PH), FULL_UV, Color32::WHITE);
    }
    let live = working(p);
    for (i, lit) in live.into_iter().enumerate() {
        slot(ui, setter, p, view, i, lit);
    }
    source(ui, setter, p, view);
    output(ui, setter, p, view);

    // The frame, over the pictures: lines, and arrows on the seams (it goes left to right).
    {
        let painter = ui.painter();
        let line = Stroke::new(2., INK);
        painter.line_segment([pos2(0., TOP), pos2(LAYOUT_W, TOP)], line);
        painter.line_segment([pos2(0., BASE), pos2(LAYOUT_W, BASE)], line);
        for s in 1..=STAGES {
            let x = s as f32 * PW;
            painter.line_segment([pos2(x, TOP), pos2(x, LAYOUT_H)], line);
            painter.rect_filled(rect(x - 7., BASE - 9., 14., 18.), 0, INK);
            painter.add(Shape::convex_polygon(vec![pos2(x - 3., BASE - 5.), pos2(x + 3., BASE), pos2(x - 3., BASE + 5.)], PAPER, Stroke::NONE));
        }
    }

    if view.canvas.is_some_and(|i| p.slots[i].fx.value() != Fx::Mask) {
        view.canvas = None;
    }
    if let Some(i) = view.canvas {
        canvas(ui, setter, p, i, view);
    }
    // A picture dropped on RASTER becomes a stamp: the open one, else the last used slot's
    // if it is a Mask, else the first Mask slot.
    let dropped = ui.ctx().input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
    if let Some(path) = dropped {
        let is_mask = |i: usize| p.slots[i].fx.value() == Fx::Mask;
        let target = view
            .canvas
            .or_else(|| is_mask(view.selected).then_some(view.selected))
            .or_else(|| (0..SLOTS).find(|&i| is_mask(i)));
        if let Some(i) = target {
            load_into(setter, p, i, &path, view);
        }
    }

    header(ui, setter, p, view);
    if let Popup::Effects(i) = view.popup {
        fx_menu(ui, setter, p, view, i);
    }
}

/// Left: what goes in, and how the picture of it is taken.
fn source(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    text(ui, pos2(16., BASE + 31.), Align2::LEFT_CENTER, "In", 25., INK);
    let now = p.quality.value();
    for (k, (which, label, tip)) in [
        (Quality::Low, "Fast", "1024-point picture: half the delay, coarser lows"),
        (Quality::High, "Sharp", "2048-point picture: finer pitch, more delay"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = rect(16., BASE + 62. + 66. * k as f32, 184., 56.);
        let on = now == which;
        let resp = ui.interact(r, Id::new(("quality", k)), Sense::click());
        ui.painter().rect_filled(r, 0, if on { INK } else if resp.hovered() { HOVER } else { PAPER });
        ui.painter().rect_stroke(r, 0, Stroke::new(2., INK), StrokeKind::Inside);
        let ink = if on { PAPER } else { INK };
        // A falling tone and a hit in this picture's cells: Fast is fine in time, Sharp in pitch.
        let (cw, ch) = if k == 0 { (4., 8.) } else { (8., 4.) };
        for x in 0..(48. / cw) as usize {
            for y in 0..(40. / ch) as usize {
                let (u, w) = ((x as f32 + 0.5) * cw / 48., (y as f32 + 0.5) * ch / 40.);
                if (w - (0.75 - 0.5 * u - 0.12 * (u * 7.).sin())).abs() < 0.17 || (u - 0.2).abs() < 0.09 {
                    ui.painter().rect_filled(rect(r.left() + 9. + x as f32 * cw, r.top() + 8. + y as f32 * ch, cw - 1., ch - 1.), 0, ink);
                }
            }
        }
        let late = (latency_for(which.fft_size()) + Limiter::latency(view.rate)) as f32 / view.rate * 1000.;
        text(ui, pos2(r.left() + 66., r.top() + 20.), Align2::LEFT_CENTER, label, 17., ink);
        text(ui, pos2(r.left() + 66., r.top() + 39.), Align2::LEFT_CENTER, &format!("{late:.0} ms late"), 13., ink);
        if resp.hovered() {
            hand(ui);
        }
        if resp.on_hover_text(tip).clicked() && !on {
            set_now(setter, &p.quality, which);
        }
    }
}

/// One slot: the handles on its picture, its name (the effect menu), on square, and A, B, Mix.
fn slot(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View, i: usize, lit: bool) {
    let sp = &p.slots[i];
    let fx = sp.fx.value();
    let live = fx != Fx::Off;
    let area = panel(i + 1);
    let x = area.left() + 16.;
    let ink = if lit { INK } else { PALE };

    let name = fx_label(fx);
    let name_r = Rect::from_min_size(pos2(x - 6., BASE + 14.), vec2(PW - 62., 34.));
    let mut open = false;
    let resp = ui.interact(name_r, Id::new(("fxname", i)), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(name_r, 0, HOVER);
        hand(ui);
    }
    open |= resp.on_hover_text(if live { fx.help() } else { "choose one of the 15 effects" }).clicked();
    text(ui, pos2(x, BASE + 31.), Align2::LEFT_CENTER, name, 25., ink);
    if live {
        if lit {
            handle(ui, setter, p, view, i);
        }
    } else {
        // The whole empty picture opens the list.
        let r = ui.interact(area, Id::new(("empty", i)), Sense::click());
        if r.hovered() && view.popup == Popup::None {
            hand(ui);
        }
        open |= r.clicked();
    }
    if open {
        view.selected = i;
        view.open(Popup::Effects(i));
    }

    let sq = rect(x + PW - 50., BASE + 23., 18., 18.);
    let sq_resp = ui.interact(sq.expand(6.), Id::new(("on", i)), Sense::click());
    if lit {
        ui.painter().rect_filled(sq, 0, INK);
    } else {
        ui.painter().rect_stroke(sq, 0, Stroke::new(2.5, if live { INK } else { PALE }), StrokeKind::Inside);
    }
    if live {
        if sq_resp.hovered() {
            hand(ui);
        }
        if sq_resp.on_hover_text("slot on / off").clicked() {
            set_now(setter, &sp.on, !sp.on.value());
        }
    }

    let (na, nb) = fx.knob_names();
    let rows = [
        (na, &sp.a, fx.format(0, sp.a.value()), "a", na),
        (nb, &sp.b, fx.format(1, sp.b.value()), "b", nb),
        ("Mix", &sp.amount, format!("{:.0}%", sp.amount.value() * 100.), "mix", "how much of this slot's edit"),
    ];
    for (k, (label, param, value, id, hint)) in rows.into_iter().enumerate() {
        let y = BASE + 60. + 47. * k as f32;
        text(ui, pos2(x, y + 8.), Align2::LEFT_CENTER, label, 14., ink);
        if live {
            text(ui, pos2(x + PW - 32., y + 8.), Align2::RIGHT_CENTER, &tidy(&value), 14., ink);
        }
        bar(ui, view, rect(x, y + 20., PW - 32., 14.), false, param, setter, id, i, live, hint);
    }
}

fn fx_label(fx: Fx) -> &'static str {
    match fx {
        Fx::Off => "Empty",
        _ => fx.name(),
    }
}

/// Right: Mix all and Output as tall faders, their values, and what the limiter does.
fn output(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    let x = OUT_X + 16.;
    bar(ui, view, rect(x, TOP + 22., 38., 336.), true, &p.mix, setter, "mixall", 0, true, "dry (0 %) to the edited picture (100 %)");
    bar(ui, view, rect(x + 50., TOP + 22., 38., 336.), true, &p.output, setter, "output", 0, true, "level out");
    for (k, s) in ["Mix", "Out"].into_iter().enumerate() {
        text(ui, pos2(x + 19. + 50. * k as f32, TOP + 375.), Align2::CENTER_CENTER, s, 14., INK);
    }
    text(ui, pos2(x - 2., BASE + 31.), Align2::LEFT_CENTER, "Out", 25., INK);
    let fresh = view.limit.1.elapsed() < Duration::from_millis(1200);
    let gain = if fresh { 20. * view.limit.0.log10() } else { 0. };
    let output = p.output.value();
    let db = |v: f32| if v.abs() < 0.05 { "0.0 dB".into() } else { tidy(&format!("{v:+.1} dB")) };
    for (k, (label, value)) in
        [("Mix all", tidy(&format!("{:.0}%", p.mix.value() * 100.))), ("Output", db(output)), ("Limiter", db(gain))].into_iter().enumerate()
    {
        let y = BASE + 60. + 47. * k as f32;
        text(ui, pos2(x, y + 9.), Align2::LEFT_CENTER, label, 14., INK);
        text(ui, pos2(x, y + 30.), Align2::LEFT_CENTER, &value, 17., INK);
    }
}

/// The 15 effects over the slot's picture, each with a picture of what it does to this sound.
fn fx_menu(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View, i: usize) {
    if view.fx_list.is_none() {
        // What arrives at this slot.
        let from = i * ROWS * COLS;
        view.fx_list = Some(FxList { thumbs: Thumbs::new(&view.copy[from..from + ROWS * COLS], view.head), tex: Vec::new() });
    }
    if let Some(list) = &mut view.fx_list {
        if let Some(fx) = KEYS.get(list.tex.len()) {
            let pixels = list.thumbs.draw(*fx).into_iter().map(|v| if v { Color32::WHITE } else { Color32::TRANSPARENT }).collect();
            let image = ColorImage { size: [thumbs::W, thumbs::H], pixels };
            list.tex.push(ui.ctx().load_texture(fx.name(), image, TextureOptions::NEAREST));
            ui.ctx().request_repaint();
        }
    }
    let sp = &p.slots[i];
    let current = sp.fx.value();
    let area = panel(i + 1);
    let row = PH / KEYS.len() as f32;
    let mut pick = None;
    let resp = Area::new(Id::new("fx-list"))
        .order(Order::Foreground)
        .fixed_pos(area.min)
        .show(ui.ctx(), |ui| {
            let (r, _) = ui.allocate_exact_size(area.size(), Sense::click());
            ui.painter().rect_filled(r, 0, PAPER);
            let rows: Vec<Response> = (0..KEYS.len())
                .map(|j| ui.interact(rect(r.left(), r.top() + j as f32 * row, PW, row), Id::new(("fx-row", j)), Sense::click()))
                .collect();
            let over = rows.iter().position(|r| r.hovered());
            for (j, (fx, resp)) in KEYS.iter().zip(rows).enumerate() {
                let hot = over.map_or(*fx == current, |o| o == j);
                let rr = resp.rect;
                if hot {
                    ui.painter().rect_filled(rr, 0, INK);
                }
                if let Some(t) = view.fx_list.as_ref().and_then(|l| l.tex.get(j)) {
                    let pic = Rect::from_center_size(pos2(rr.left() + 35., rr.center().y), vec2(52., 24.));
                    ui.painter().image(t.id(), pic, FULL_UV, if hot { PINK } else { INK });
                }
                text(ui, pos2(rr.left() + 67., rr.center().y), Align2::LEFT_CENTER, fx.name(), 15., if hot { PAPER } else { INK });
                if resp.hovered() {
                    hand(ui);
                }
                let tip = if *fx == current { "click again to empty the slot" } else { fx.help() };
                if resp.hovered() {
                    // Beside the list, so it never covers the next effect.
                    let at = if i < 2 { rr.right_top() + vec2(8., 0.) } else { rr.left_top() - vec2(300., 0.) };
                    show_tooltip_at(ui.ctx(), ui.layer_id(), resp.id.with("tip"), at, |ui| {
                        ui.set_max_width(270.);
                        ui.label(tip);
                    });
                }
                if resp.clicked() {
                    pick = Some(if *fx == current { Fx::Off } else { *fx });
                }
            }
            // The frame, which this list covers.
            for (a, b) in [(r.left_top(), r.left_bottom()), (r.right_top(), r.right_bottom()), (r.left_top(), r.right_top()), (r.left_bottom(), r.right_bottom())] {
                ui.painter().line_segment([a, b], Stroke::new(2., INK));
            }
        })
        .response;
    if let Some(to) = pick {
        set_now(setter, &sp.fx, to);
        view.popup = Popup::None;
    } else if view.frame > view.popup_opened + 1 && resp.clicked_elsewhere() {
        view.popup = Popup::None;
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        view.popup = Popup::None;
    }
    if view.popup == Popup::None {
        view.fx_list = None;
    }
}

// ---------------------------------------------------------------- header

/// A place to click with a picture on it; the picture gets a shade behind it when hovered.
fn icon(ui: &Ui, c: Pos2, id: &str) -> Response {
    let r = ui.interact(Rect::from_center_size(c, vec2(32., 32.)), Id::new(id), Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(r.rect, 0, HOVER);
        hand(ui);
    }
    r
}

fn floppy(ui: &Ui, c: Pos2) {
    let s = Stroke::new(1.6, INK);
    let p = |x: f32, y: f32| c + vec2(x - 9., y - 9.);
    let line = |v: Vec<Pos2>| {
        ui.painter().add(Shape::line(v, s));
    };
    ui.painter().add(Shape::closed_line(vec![p(2.5, 2.5), p(12.5, 2.5), p(15.5, 5.5), p(15.5, 15.5), p(2.5, 15.5)], s));
    line(vec![p(6., 2.5), p(6., 6.5), p(11., 6.5), p(11., 2.5)]);
    line(vec![p(5.5, 15.5), p(5.5, 10.5), p(12.5, 10.5), p(12.5, 15.5)]);
}

fn die(ui: &Ui, c: Pos2) {
    ui.painter().rect_stroke(Rect::from_center_size(c, vec2(13., 13.)), 0, Stroke::new(1.6, INK), StrokeKind::Middle);
    for (x, y) in [(-3., -3.), (3., -3.), (0., 0.), (-3., 3.), (3., 3.)] {
        ui.painter().circle_filled(c + vec2(x, y), 1.4, INK);
    }
}

fn header(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    let mid = TOP / 2.;
    let word = text(ui, pos2(20., mid), Align2::LEFT_CENTER, "RASTER", 25., INK);
    ui.interact(word, Id::new("about"), Sense::hover()).on_hover_text(format!("RASTER {}", env!("CARGO_PKG_VERSION")));
    spacekidlabs(ui, pos2(127., mid), 0.4, INK);

    // ‹ Preset ›, in the middle. A note takes the name's place for a moment.
    let name = p.preset_name.read().map(|n| n.clone()).unwrap_or_default();
    let changed = view.loaded.as_ref().is_none_or(|l| !same_settings(l, &p.capture("")));
    let note = view.note.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_secs(3)).map(|(n, _)| n.clone());
    let shown = match note {
        Some(n) => n,
        None if name.is_empty() => "No preset".into(),
        None => title(&name) + if changed { " *" } else { "" },
    };
    let mut size = 17.;
    let width = |size: f32| ui.painter().layout_no_wrap(shown.clone(), font(size), INK).size().x;
    while size > 10. && width(size) > 330. {
        size -= 0.5;
    }
    let w = width(size).max(60.);
    let c = pos2(600., mid);
    let label = ui.interact(Rect::from_center_size(c, vec2(w + 20., 32.)), Id::new("preset"), Sense::click());
    if label.hovered() {
        ui.painter().rect_filled(label.rect, 0, HOVER);
        hand(ui);
    }
    text(ui, c, Align2::CENTER_CENTER, &shown, size, INK);
    let prev = icon(ui, c - vec2(w / 2. + 30., 0.), "prev").on_hover_text("previous preset");
    let next = icon(ui, c + vec2(w / 2. + 30., 0.), "next").on_hover_text("next preset");
    for (r, s) in [(&prev, 1.), (&next, -1.)] {
        let c = r.rect.center();
        ui.painter().add(Shape::line(vec![c + vec2(2.5 * s, -4.5), c + vec2(-2.5 * s, 0.), c + vec2(2.5 * s, 4.5)], Stroke::new(2.4, INK)));
    }
    let label = label.on_hover_text(if changed { "* = changed since it was loaded. click for all presets" } else { "click for all presets" });
    let n = view.presets.len().max(1);
    let index = view.presets.iter().position(|q| q.name == name);
    if prev.clicked() {
        load_preset(setter, p, view, index.map(|i| (i + n - 1) % n).unwrap_or(0));
    }
    if next.clicked() {
        load_preset(setter, p, view, index.map(|i| (i + 1) % n).unwrap_or(0));
    }
    if label.clicked() {
        reload_presets(view);
        view.open(Popup::Presets);
    }

    let save = pos2(1135., mid);
    if icon(ui, save, "save").on_hover_text("save the current settings as your own preset").clicked() {
        let is_factory = view.presets[..view.factory_count].iter().any(|q| q.name == name);
        let start = if is_factory || name == "random" { String::new() } else { name.clone() };
        view.open(Popup::Save(start));
    }
    floppy(ui, save);
    let dice = pos2(1171., mid);
    if icon(ui, dice, "random").on_hover_text("random: new effects and settings in every slot").clicked() {
        randomise(setter, p, view);
    }
    die(ui, dice);

    match view.popup {
        Popup::Presets => preset_menu(ui, setter, p, view),
        Popup::Save(_) => save_box(ui, setter, p, view),
        _ => {}
    }
}

fn reload_presets(view: &mut View) {
    let factory = presets::factory();
    view.factory_count = factory.len();
    view.presets = factory;
    view.presets.extend(presets::load_user());
}

/// Knobs, keys and switches equal (stamps aren't compared).
fn same_settings(a: &Preset, b: &Preset) -> bool {
    let close = |x: f32, y: f32| (x - y).abs() < 2e-3;
    a.quality == b.quality
        && close(a.mix, b.mix)
        && (a.output - b.output).abs() < 0.05
        && a.slots.len() == b.slots.len()
        && a.slots.iter().zip(&b.slots).all(|(x, y)| {
            x.fx == y.fx && x.on == y.on && close(x.amount, y.amount) && close(x.a, y.a) && close(x.b, y.b)
        })
}

fn load_preset(setter: &ParamSetter, p: &RasterParams, view: &mut View, index: usize) {
    let Some(pr) = view.presets.get(index).cloned() else { return };
    for (sp, sl) in p.slots.iter().zip(&pr.slots) {
        set_now(setter, &sp.fx, sl.fx());
        set_now(setter, &sp.on, sl.on);
        for (param, v) in [(&sp.amount, sl.amount), (&sp.a, sl.a), (&sp.b, sl.b)] {
            set_now(setter, param, v);
        }
    }
    for (param, v) in [(&p.mix, pr.mix), (&p.output, pr.output)] {
        set_now(setter, param, v);
    }
    set_now(setter, &p.quality, presets::quality_from_id(&pr.quality));
    if let Ok(mut st) = p.stamps.write() {
        for (i, sl) in pr.slots.iter().enumerate() {
            if let Some(cells) = sl.stamp_cells() {
                *st.slot_mut(i) = cells;
            }
        }
    }
    if let Ok(mut n) = p.preset_name.write() {
        *n = pr.name.clone();
    }
    mark_edit(setter, p);
    view.selected = pr.slots.iter().position(|s| s.fx() != Fx::Off).unwrap_or(0);
    view.loaded = Some(pr);
}

/// The list of presets under the preset box: factory first, then the user's.
fn preset_menu(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    let current = p.preset_name.read().map(|n| n.clone()).unwrap_or_default();
    let mut pick = None;
    let resp = Area::new(Id::new("preset-menu"))
        .order(Order::Foreground)
        .fixed_pos(pos2(465., TOP - 2.))
        .show(ui.ctx(), |ui| {
            Frame::NONE.fill(PAPER).stroke(Stroke::new(2., INK)).inner_margin(12.).show(ui, |ui| {
                ui.set_width(246.);
                ScrollArea::vertical().max_height(440.).show(ui, |ui| {
                    ui.label(RichText::new("Factory").size(12.).color(PALE));
                    for (j, pr) in view.presets.iter().enumerate() {
                        if j == view.factory_count {
                            ui.separator();
                            ui.label(RichText::new("Yours").size(12.).color(PALE));
                        }
                        let on = pr.name == current;
                        let r = ui.add(
                            Label::new(RichText::new(title(&pr.name)).size(15.).color(if on { PINK } else { INK }))
                                .sense(Sense::click()),
                        );
                        if r.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if r.clicked() {
                            pick = Some(j);
                        }
                    }
                    if view.presets.len() == view.factory_count {
                        ui.separator();
                        ui.label(RichText::new("Yours").size(12.).color(PALE));
                        ui.label(RichText::new("none yet: press save").size(13.).color(PALE));
                    }
                });
            });
        })
        .response;
    if let Some(j) = pick {
        load_preset(setter, p, view, j);
        view.popup = Popup::None;
    } else if view.frame > view.popup_opened + 1 && resp.clicked_elsewhere() {
        view.popup = Popup::None;
    }
}

/// The save box: a name, then save (or Enter) / cancel.
fn save_box(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    let Popup::Save(text) = &mut view.popup else { return };
    let mut done = None;
    let factory = &view.presets[..view.factory_count];
    let clash = factory.iter().any(|q| q.name == text.trim());
    let exists = view.presets[view.factory_count..].iter().any(|q| q.name == text.trim());
    Area::new(Id::new("preset-save"))
        .order(Order::Foreground)
        .fixed_pos(pos2(856., TOP - 2.))
        .show(ui.ctx(), |ui| {
            Frame::NONE.fill(PAPER).stroke(Stroke::new(2., INK)).inner_margin(12.).show(ui, |ui| {
                ui.set_width(300.);
                ui.label(RichText::new("Save preset").size(15.));
                let edit = ui.add(TextEdit::singleline(text).hint_text("Name").desired_width(276.).text_color(INK));
                edit.request_focus();
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        done = Some(true);
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        done = Some(false);
                    }
                });
                let hint = if clash {
                    "that is a factory name: pick another."
                } else if exists {
                    "saving replaces your preset of this name."
                } else {
                    if cfg!(target_os = "macos") {
                        "saved in Application Support / SpaceKidLabs / RASTER."
                    } else {
                        "it goes under Yours in the list."
                    }
                };
                ui.label(RichText::new(hint).size(12.).color(INK));
            });
        });
    let Some(save) = done else { return };
    let name = text.trim().to_string();
    view.popup = Popup::None;
    if !save || name.is_empty() || clash {
        return;
    }
    let pr = p.capture(&name);
    match presets::save_user(&pr) {
        Ok(()) => {
            if let Ok(mut n) = p.preset_name.write() {
                *n = name.clone();
            }
            mark_edit(setter, p);
            view.loaded = Some(pr);
            reload_presets(view);
            view.note = Some((format!("saved \"{name}\""), Instant::now()));
        }
        Err(e) => view.note = Some((format!("couldn't save: {e}"), Instant::now())),
    }
}

fn randomise(setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    if let Ok(mut n) = p.preset_name.write() {
        *n = "random".into();
    }
    view.loaded = None;
    for sp in &p.slots {
        // Most slots get an effect; one in four stays empty.
        let fx = if view.rand() < 0.25 { Fx::Off } else { KEYS[(view.rand() * KEYS.len() as f32) as usize % KEYS.len()] };
        set_now(setter, &sp.fx, fx);
        let amount = 0.5 + view.rand() * 0.5;
        let (a, b) = (view.rand(), view.rand());
        for (param, v) in [(&sp.amount, amount), (&sp.a, a), (&sp.b, b)] {
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, v);
            setter.end_set_parameter(param);
        }
        set_now(setter, &sp.on, true);
    }
}

// ---------------------------------------------------------------- Mask stamps

fn stamp_phase(view: &View, a: f32) -> f32 {
    let span = view.pos.1 * stamp::length_bars(a);
    (view.pos.0 / span).rem_euclid(1.0) as f32
}

fn refresh_stamps(ctx: &Context, p: &RasterParams, view: &mut View) {
    let Ok(stamps) = p.stamps.read() else { return };
    for i in 0..SLOTS {
        if view.canvas != Some(i) {
            continue;
        }
        let Some(cells) = stamps.slot(i) else { continue };
        let mut pixels = Vec::with_capacity(SW * SH);
        for y in 0..SH {
            for x in 0..SW {
                let v = cells[(SH - 1 - y) * SW + x] as f32 / 255.;
                // 1-bit like the picture: ink where the stamp is, dithered at the soft edges.
                pixels.push(if v > threshold(x, y) { INK } else { Color32::TRANSPARENT });
            }
        }
        let image = ColorImage { size: [SW, SH], pixels };
        match &mut view.stamp_tex[i] {
            Some(t) => t.set(image, TextureOptions::NEAREST),
            None => view.stamp_tex[i] = Some(ctx.load_texture(format!("stamp-{i}"), image, TextureOptions::NEAREST)),
        }
    }
}

/// The painting canvas, over the pictures.
fn canvas(ui: &mut Ui, setter: &ParamSetter, p: &RasterParams, i: usize, view: &mut View) {
    let a = p.slots[i].a.value();
    let r = rect(0., TOP, LAYOUT_W, PH);
    Area::new(Id::new("stamp-canvas"))
        .order(Order::Middle)
        .fixed_pos(r.min)
        .show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(r.size(), Sense::click());
            ui.painter().rect_filled(rect, 0, PAPER);
            ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(2., INK));
            ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(2., INK));
            text(ui, rect.min + vec2(56., 24.), Align2::LEFT_CENTER, &format!("Mask, slot {}: {}", i + 1, stamp::length_text(a)), 17., INK);

            // From the right: done, load…, invert, clear, fill, then the patterns.
            let mut x = rect.max.x - 20.;
            let mut place = |w: f32| {
                x -= w;
                let b = Rect::from_min_size(pos2(x, rect.min.y + 11.), vec2(w, 26.));
                x -= 6.;
                b
            };
            let done_r = place(64.);
            let load_r = place(72.);
            let invert_r = place(74.);
            let clear_r = place(62.);
            let fill_r = place(50.);
            place(6.);
            let pattern_r: Vec<Rect> = Pattern::ALL.iter().map(|_| place(74.)).collect();
            if key(ui, done_r, "Done", true, 14., ("stamp-done", i)).clicked() {
                view.canvas = None;
            }
            if key(ui, load_r, "Load…", false, 14., ("stamp-load", i))
                .on_hover_text(if DROPS { "a picture (png, jpeg, gif, bmp): bright = open. or drop one here." } else { "a picture (png, jpeg, gif, bmp): bright = open." })
                .clicked()
            {
                open_dialog(i);
            }
            let edit = |f: &dyn Fn(&mut Vec<u8>)| {
                if let Ok(mut st) = p.stamps.write() {
                    f(st.slot_mut(i));
                }
                mark_edit(setter, p);
            };
            if key(ui, invert_r, "Invert", false, 14., ("stamp-invert", i)).clicked() {
                edit(&|c| c.iter_mut().for_each(|v| *v = 255 - *v));
            }
            if key(ui, clear_r, "Clear", false, 14., ("stamp-clear", i)).on_hover_text("all shut").clicked() {
                edit(&|c| c.iter_mut().for_each(|v| *v = 0));
            }
            if key(ui, fill_r, "Fill", false, 14., ("stamp-fill", i)).on_hover_text("all open").clicked() {
                edit(&|c| c.iter_mut().for_each(|v| *v = 255));
            }
            for (pat, br) in Pattern::ALL.iter().rev().zip(pattern_r.iter()) {
                if key(ui, *br, &title(pat.name()), false, 14., ("stamp-pattern", i, pat.name()))
                    .on_hover_text("replace the stamp with this pattern")
                    .clicked()
                {
                    let seed = (view.rand() * u32::MAX as f32) as u32;
                    edit(&|c| stamp::pattern(*pat, c, seed));
                }
            }

            let grid_r = Rect::from_min_max(rect.min + vec2(56., 48.), rect.max - vec2(20., 32.));
            let resp = ui.interact(grid_r, Id::new(("stamp-grid", i)), Sense::click_and_drag());
            if let Some(t) = &view.stamp_tex[i] {
                ui.painter().image(t.id(), grid_r, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
            }
            let painter = ui.painter();
            let bars = stamp::length_bars(a);
            let beats = (bars * view.pos.1).round().max(1.) as usize;
            for b in 0..=beats {
                let x = grid_r.min.x + grid_r.width() * b as f32 / beats as f32;
                let on_bar = (b as f64 % view.pos.1).abs() < 1e-6;
                let c = if on_bar { Color32::from_black_alpha(110) } else { Color32::from_black_alpha(45) };
                painter.line_segment([pos2(x, grid_r.min.y), pos2(x, grid_r.max.y)], Stroke::new(1., c));
            }
            for (hz, label) in [(100., "100"), (1000., "1 k"), (10_000., "10 k")] {
                let y = grid_r.max.y - grid_r.height() * (hz / F_LOW).log2() / stamp::OCTAVES;
                painter.line_segment([pos2(grid_r.min.x, y), pos2(grid_r.max.x, y)], Stroke::new(1., Color32::from_black_alpha(45)));
                painter.text(pos2(grid_r.min.x - 10., y), Align2::RIGHT_CENTER, label, font(13.), INK);
            }
            let x = grid_r.min.x + grid_r.width() * stamp_phase(view, a);
            painter.line_segment([pos2(x, grid_r.min.y), pos2(x, grid_r.max.y)], Stroke::new(2., INK));
            painter.rect_stroke(grid_r, 0, Stroke::new(2., INK), StrokeKind::Outside);
            let (hint, c) = match &view.load_error {
                Some(e) => (e.clone(), PINK),
                None if DROPS => ("Drag to paint. Shift or right-drag to erase. Drop a picture to use it.".into(), INK),
                None => ("Drag to paint. Shift or right-drag to erase.".into(), INK),
            };
            text(ui, pos2(grid_r.min.x, rect.max.y - 16.), Align2::LEFT_CENTER, &hint, 13., c);

            // A round brush: open with the main button, shut with shift or the other one.
            if resp.is_pointer_button_down_on() || resp.dragged() {
                view.painting = true;
                if let Some(pos) = resp.interact_pointer_pos() {
                    let erase = ui.input(|i| i.modifiers.shift || i.pointer.secondary_down());
                    let cx = (pos.x - grid_r.min.x) / grid_r.width() * SW as f32;
                    let cy = (grid_r.max.y - pos.y) / grid_r.height() * SH as f32;
                    if let Ok(mut st) = p.stamps.write() {
                        let cells = st.slot_mut(i);
                        let rad = 1.3f32;
                        for y in (cy - rad).floor().max(0.) as usize..((cy + rad).ceil().max(0.) as usize).min(SH) {
                            for x in (cx - rad).floor().max(0.) as usize..((cx + rad).ceil().max(0.) as usize).min(SW) {
                                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                                if d <= rad {
                                    cells[y * SW + x] = if erase { 0 } else { 255 };
                                }
                            }
                        }
                    }
                }
            } else if view.painting {
                view.painting = false;
                mark_edit(setter, p);
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            }
        });
}

// ---------------------------------------------------------------- window size

pub fn zoom_for(window_width: u32) -> f32 {
    (window_width as f32).clamp(MIN_WIDTH, MAX_WIDTH) / LAYOUT_W
}

/// The window size for a wanted width, in the editor's shape and within the limits.
pub fn window_size_for(width: f32) -> (u32, u32) {
    let width = width.clamp(MIN_WIDTH, MAX_WIDTH);
    (width.round() as u32, (width * LAYOUT_H / LAYOUT_W).round() as u32)
}

/// A grip in the bottom-right corner. Dragging shows the new size; letting go asks the host.
fn resize_corner(ctx: &Context, state: &EguiState) {
    let size = 18.;
    let screen = ctx.screen_rect();
    let corner = Rect::from_min_size(screen.max - vec2(size, size), vec2(size, size));
    let zoom = ctx.pixels_per_point() / ctx.native_pixels_per_point().unwrap_or(1.);
    Area::new(Id::new("resize_corner"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let response = ui.interact(corner, Id::new("resize_grip"), Sense::drag());
            let grab = Id::new("resize_grab");
            let mut wanted = None;
            if let Some(pointer) = response.interact_pointer_pos() {
                let pixels = pointer.x * zoom;
                if response.drag_started() {
                    let offset = state.size().0 as f32 - pixels;
                    ctx.data_mut(|d| d.insert_temp(grab, offset));
                }
                let offset = ctx.data(|d| d.get_temp::<f32>(grab)).unwrap_or_default();
                wanted = Some(window_size_for(pixels + offset));
            }
            let painter = ui.painter();
            if let Some((w, h)) = wanted.filter(|_| response.dragged()) {
                let outline = Rect::from_min_size(screen.min, vec2(w as f32, h as f32) / zoom);
                painter.rect_stroke(outline.shrink(1.), 0, Stroke::new(1.5, INK), StrokeKind::Inside);
                let label = format!("{w} × {h}  ·  {:.0}%", zoom_for(w) * 100.);
                let at = outline.max.min(screen.max) - vec2(28., 28.);
                let text = painter.layout_no_wrap(label, FontId::monospace(12.), INK);
                let back = Rect::from_min_size(at - text.size(), text.size()).expand(6.);
                painter.rect_filled(back, 0, PAPER);
                painter.rect_stroke(back, 0, Stroke::new(1., INK), StrokeKind::Inside);
                painter.galley(back.min + vec2(6., 6.), text, INK);
            }
            if response.drag_stopped() {
                if let Some(wanted) = wanted.filter(|&w| w != state.size()) {
                    state.set_requested_size(wanted);
                }
            }
            if response.hovered() || response.dragged() {
                ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
            }
            let color = if response.hovered() || response.dragged() { INK } else { PALE };
            for i in 1..=3 {
                let d = i as f32 * 4.;
                painter.line_segment([corner.max - vec2(d + 3., 3.), corner.max - vec2(3., d + 3.)], Stroke::new(1.2, color));
            }
        });
}

// ---------------------------------------------------------------- loading pictures

/// What came out of the file window, for which slot. No path: it failed.
static PICKED: Mutex<Option<(usize, Option<PathBuf>)>> = Mutex::new(None);
static DIALOG_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs the file window. When the system doesn't give it a window or a file, `rfd` panics, and nothing
/// above this on the main queue can catch that: it takes the host down. None: it failed.
fn guarded<T>(dialog: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(dialog)).ok()
}

/// The file dialog, on the next turn of the main queue: never from inside the editor's
/// frame, where a modal dialog re-enters the editor and aborts Live.
fn open_dialog(slot: usize) {
    use std::sync::atomic::Ordering::SeqCst;
    if DIALOG_OPEN.swap(true, SeqCst) {
        return;
    }
    let pick = move || {
        let path = guarded(|| {
            rfd::FileDialog::new()
                .set_title("Load a picture as the stamp")
                .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "bmp"])
                .pick_file()
        });
        // Some(None): closed without a file.
        if path != Some(None) {
            if let Ok(mut picked) = PICKED.lock() {
                *picked = Some((slot, path.flatten()));
            }
        }
        DIALOG_OPEN.store(false, SeqCst);
    };
    #[cfg(target_os = "macos")]
    dispatch2::DispatchQueue::main().exec_async(pick);
    #[cfg(not(target_os = "macos"))]
    std::thread::spawn(pick);
}

fn take_loaded_file(setter: &ParamSetter, p: &RasterParams, view: &mut View) {
    let picked = PICKED.lock().ok().and_then(|mut p| p.take());
    match picked {
        Some((slot, Some(path))) => load_into(setter, p, slot, &path, view),
        Some((slot, None)) => {
            view.load_error = Some(if DROPS { "the file window didn't open. drop the picture here instead." } else { "the file window didn't open." }.into());
            view.canvas = Some(slot);
        }
        None => {}
    }
}

fn load_into(setter: &ParamSetter, p: &RasterParams, slot: usize, path: &std::path::Path, view: &mut View) {
    match image::open(path) {
        Ok(img) => {
            let luma = img.to_luma8();
            let (w, h) = (luma.width() as usize, luma.height() as usize);
            if let Ok(mut st) = p.stamps.write() {
                stamp::from_luma(w, h, luma.as_raw(), st.slot_mut(slot));
            }
            mark_edit(setter, p);
            view.load_error = None;
            view.canvas = Some(slot);
        }
        Err(_) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            view.load_error = Some(format!("couldn't read {name} as a picture (png, jpeg, gif or bmp)."));
            view.canvas = Some(slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nih_plug::prelude::{GuiContext, ParamPtr, PluginApi, PluginState};

    #[test]
    fn window_sizes_keep_the_shape() {
        assert_eq!(window_size_for(1200.), (1200, 664));
        assert!((zoom_for(600) - MIN_WIDTH / LAYOUT_W).abs() < 1e-6);
        assert_eq!(window_size_for(WIDTH), (WIDTH as u32, LAYOUT_H as u32));
    }

    #[test]
    fn values_read_well() {
        assert_eq!(tidy("highs 40%"), "highs 40 %");
        assert_eq!(tidy("-73 dB"), "−73 dB");
        assert_eq!(tidy("^1.00"), "1.00");
        assert_eq!(tidy("4 steps"), "4");
        assert_eq!(title("8-bit picture"), "8-bit Picture");
    }

    /// The file window fails inside the system's code: the host stays up.
    #[test]
    fn a_file_window_that_panics_is_caught() {
        assert!(guarded(|| -> Option<std::path::PathBuf> { panic!("no window") }).is_none());
        assert_eq!(guarded(|| 1), Some(1));
    }

    /// Every value the window sends the host.
    #[derive(Default)]
    struct Host(Mutex<Vec<String>>);
    impl GuiContext for Host {
        fn plugin_api(&self) -> PluginApi {
            PluginApi::Clap
        }
        fn request_resize(&self) -> bool {
            true
        }
        unsafe fn raw_begin_set_parameter(&self, _: ParamPtr) {}
        unsafe fn raw_set_parameter_normalized(&self, p: ParamPtr, _: f32) {
            self.0.lock().unwrap().push(p.name().into());
        }
        unsafe fn raw_end_set_parameter(&self, _: ParamPtr) {}
        fn get_state(&self) -> PluginState {
            unimplemented!()
        }
        fn set_state(&self, _: PluginState) {}
    }

    /// A stamp isn't a knob, so the host must be told that the project changed, or it closes without saving it.
    /// Once for a whole stroke, when the mouse lets go.
    #[test]
    fn painting_a_stamp_tells_the_host_once() {
        let (ctx, host, p) = (Context::default(), Host::default(), RasterParams::default());
        let mut view = View::default();
        opened(&ctx, &mut view);
        let mut t = 0.;
        let mut frame = |events: Vec<Event>| {
            t += 0.1;
            let input = RawInput { screen_rect: Some(rect(0., 0., LAYOUT_W, LAYOUT_H)), time: Some(t), events, ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| canvas(ui, &ParamSetter::new(&host), &p, 0, &mut view));
            });
        };
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let (a, b) = (pos2(400., 300.), pos2(500., 300.));
        let before = p.stamps.read().unwrap().cells[0].clone();
        frame(vec![]);
        frame(vec![Event::PointerMoved(a)]);
        frame(vec![button(a, true)]);
        for i in 1..=5 {
            frame(vec![Event::PointerMoved(a + (b - a) * i as f32 / 5.)]);
        }
        assert!(host.0.lock().unwrap().is_empty(), "not before the mouse lets go");
        frame(vec![button(b, false)]);
        frame(vec![]);
        frame(vec![]);
        assert_ne!(p.stamps.read().unwrap().cells[0], before, "the stroke is in the stamp");
        assert_eq!(*host.0.lock().unwrap(), ["Edits"]);
    }

    /// The pictures are kept up to date column by column. Here they are made from scratch, cell by
    /// cell, the slow way: both must be the same, however many columns came in between.
    #[test]
    fn pictures_kept_up_to_date_are_the_pictures_from_scratch() {
        const W: usize = handles::W;
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut rand = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) % n
        };
        let mut pic = Pic { stages: std::array::from_fn(|_| vec![0; ROWS * COLS]), head: 0, count: 0 };
        let mut view = View::default();
        for round in 0..120 {
            for _ in 0..[1, 2, 3, 4, 7, 40, 479, 480, 481, 1300][rand(10) as usize] {
                for s in 0..STAGES {
                    for y in 0..ROWS {
                        // Often the same as the stage before, as with an empty slot.
                        pic.stages[s][y * COLS + pic.head] = if s > 0 && rand(3) > 0 { pic.stages[s - 1][y * COLS + pic.head] } else { rand(256) as u8 };
                    }
                }
                pic.head = (pic.head + 1) % COLS;
                pic.count += 1;
            }
            let live: [bool; SLOTS] = std::array::from_fn(|_| rand(4) > 0);
            view.seen = (pic.count, live);
            take_new(&mut view, &pic);
            fresh_cells(&mut view, pic.count);
            assert!((0..STAGES).all(|s| view.copy[s * ROWS * COLS..][..ROWS * COLS] == pic.stages[s]));
            assert_eq!(view.tops.iter().max(), view.copy.iter().max());
            let (lo, span) = (0.18 + 0.3 * rand(1000) as f32 / 1000., 0.15 + 0.4 * rand(1000) as f32 / 1000.);
            let was = view.cells.clone();
            let moving = paint(&mut view, lo, span);
            assert_eq!(moving, was != view.cells);

            let last = pic.count as usize / COLS_PER_CELL;
            let bright = |s: usize, y: usize, x: usize| {
                let Some(c) = (last + x).checked_sub(W) else { return 0. };
                let i = y * COLS + (c * COLS_PER_CELL) % COLS;
                let v = pic.stages[s][i..i + COLS_PER_CELL].iter().copied().max().unwrap_or(0);
                ((v as f32 / 255. - lo) / span).clamp(0., 1.)
            };
            for y in 0..handles::H {
                for s in 0..STAGES {
                    for x in 0..W {
                        let level = threshold(last + x, y);
                        let is = bright(s, y, x) > level;
                        let was = s > 0 && bright(s - 1, y, x) > level;
                        let right = match (s, is, was) {
                            (0, true, _) => INK,
                            (0, false, _) => PAPER,
                            (_, is, _) if !live[s - 1] => if is { PALE } else { PAPER },
                            (_, true, true) => INK,
                            (_, true, false) => PINK,
                            (_, false, true) => GONE,
                            _ => PAPER,
                        };
                        assert_eq!(view.cells[(y * STAGES + s) * W + x], right, "round {round}, stage {s}, row {y}, cell {x}");
                    }
                }
            }
        }
    }
}
