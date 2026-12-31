//! Settings: the tray's "Settings…" window, macOS System Settings style.
//!
//! A real top-level window (the platform side owns the frameless chrome,
//! traffic-light hit testing and resizing). Left: a translucent sidebar with
//! the traffic lights, Arc's icon lockup, a working search field and the
//! section list, each row wearing a colourful rounded-square tile with a
//! white glyph. Right: the selected section, laid out as grouped cards —
//! hairline-divided rows, macOS switches, steppers and push buttons.
//!
//! Two palettes (light / dark) follow the Windows app theme; the app passes
//! the current theme in `Model::light`. The scrolling pane is wrapped in a
//! [`Node::Clip`] so scrolled content is cut at the header instead of drawing
//! over it, and the sheet stays pure: [`sheet`] emits nodes AND the clickable
//! rects from one pass, so what is drawn is what is hit.

#![allow(clippy::too_many_arguments)]

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
use std::sync::OnceLock;

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::imagedb;
use crate::core::scene::{Align, Frame, ImageHandle, Node, Scene, TextStyle, Weight};
use crate::services::pet::{frame_rect, GallerySnapshot, Tile, CELL_H, CELL_W};
use crate::ui::{fade_node, line_height, measure};

/// Width of the fixed sidebar, logical px.
pub const SIDEBAR_W: f32 = 248.0;

// ---- right-pane layout ----
const PAD_L: f32 = 42.0;
const PAD_R: f32 = 46.0;
const TITLE_Y: f32 = 30.0;
const TITLE_SIZE: f32 = 30.0;
const SUB_SIZE: f32 = 15.0;
const SUB_GAP: f32 = 3.0;
const HEADER_GAP: f32 = 22.0;
const CLIP_PAD: f32 = 8.0;
const BOTTOM_PAD: f32 = 30.0;

const CARD_R: f32 = 14.0;
const ROW_PAD: f32 = 24.0;
const ROW_VPAD: f32 = 15.0;
const ROW_MIN_H: f32 = 60.0;
const GROUP_TOP: f32 = 24.0;
const GROUP_GAP: f32 = 8.0;
const CARD_GAP: f32 = 20.0;
const CAP_GAP: f32 = 12.0;

// ---- sidebar geometry ----
const LIGHTS_Y: f32 = 27.0;
const LIGHTS_D: f32 = 14.0;
const LIGHT_XS: [f32; 3] = [27.0, 51.0, 75.0];
const LIGHT_HIT: f32 = 26.0;
const BRAND_X: f32 = 20.0;
const BRAND_Y: f32 = 58.0;
const APPICON: f32 = 42.0;
const SEARCH_X: f32 = 14.0;
const SEARCH_Y: f32 = 114.0;
const SEARCH_H: f32 = 36.0;
const NAV_TOP: f32 = 164.0;
const ITEM_H: f32 = 46.0;
const ITEM_GAP: f32 = 4.0;
const ITEM_X: f32 = 12.0;
const TILE_D: f32 = 28.0;
const NAV_SEP_GAP: f32 = 15.0;
/// The About row sits below a hairline separator.
const ABOUT: usize = 5;

// ---- switches & stepper ----
const SW_W: f32 = 46.0;
const SW_H: f32 = 28.0;
const SW_INSET: f32 = 2.0;
const STEP_W: f32 = 132.0;
const STEP_H: f32 = 30.0;
const STEP_BTN: f32 = 34.0;

// ---- swatches, gallery & scrollbar ----
const SWATCH_D: f32 = 32.0;
const SWATCH_GAP: f32 = 12.0;
const GRID_GAP: f32 = 12.0;
const TILE_H: f32 = 68.0;
const SCROLLBAR_W: f32 = 6.0;
const SCROLLBAR_RIGHT: f32 = 14.0;
const SCROLLBAR_MIN_THUMB: f32 = 34.0;

const TITLE_LH: f32 = TITLE_SIZE * 1.3;
const SUB_LH: f32 = SUB_SIZE * 1.3;
const HDR_BOTTOM: f32 = TITLE_Y + TITLE_LH + SUB_GAP + SUB_LH;
const CONTENT_TOP: f32 = HDR_BOTTOM + HEADER_GAP;
const CLIP_TOP: f32 = HDR_BOTTOM + CLIP_PAD;

const TILE_TOPS: [Rgba; 6] = [
    Rgba::rgb(166.0 / 255.0, 166.0 / 255.0, 174.0 / 255.0),
    Rgba::rgb(124.0 / 255.0, 140.0 / 255.0, 1.0),
    Rgba::rgb(1.0, 100.0 / 255.0, 128.0 / 255.0),
    Rgba::rgb(197.0 / 255.0, 107.0 / 255.0, 1.0),
    Rgba::rgb(1.0, 179.0 / 255.0, 64.0 / 255.0),
    Rgba::rgb(166.0 / 255.0, 166.0 / 255.0, 174.0 / 255.0),
];
const TILE_BOTTOMS: [Rgba; 6] = [
    Rgba::rgb(119.0 / 255.0, 119.0 / 255.0, 127.0 / 255.0),
    Rgba::rgb(61.0 / 255.0, 79.0 / 255.0, 224.0 / 255.0),
    Rgba::rgb(245.0 / 255.0, 43.0 / 255.0, 83.0 / 255.0),
    Rgba::rgb(145.0 / 255.0, 64.0 / 255.0, 216.0 / 255.0),
    Rgba::rgb(246.0 / 255.0, 138.0 / 255.0, 8.0 / 255.0),
    Rgba::rgb(119.0 / 255.0, 119.0 / 255.0, 127.0 / 255.0),
];

pub const SECTIONS: [&str; 6] = ["General", "Appearance", "Media", "Voice", "Pets", "About"];
const SECTION_GLYPHS: [&str; 6] = ["sliders", "sun", "play", "waveform", "paw", "info"];

const SECTION_SUBS: [&str; 6] = [
    "Startup, Dock mode and clipboard history.",
    "Notch colour, theme and a live preview.",
    "Visualizer, accent progress and ambient light.",
    "Speech, voice speed and installed voices.",
    "Arc's pet, its size and the gallery.",
    "Version, license and speech engines.",
];

/// Flat searchable entries: (section index, label).
const SEARCH_ENTRIES: &[(usize, &str)] = &[
    (0, "Start with Windows"),
    (0, "Dock mode"),
    (0, "Clipboard history"),
    (1, "Notch background"),
    (1, "Theme"),
    (1, "Preview"),
    (2, "Audio visualizer"),
    (2, "Accent progress bar"),
    (2, "Ambient light"),
    (3, "Speak answers aloud"),
    (3, "Voice speed"),
    (3, "Voices"),
    (4, "Arc's pet"),
    (4, "Pet size"),
    (4, "Pet gallery"),
    (5, "Version"),
    (5, "License"),
    (5, "Speech engines"),
];

/// Notch colour presets on the Appearance pane.
pub const NOTCH_SWATCHES: [Rgba; 8] = [
    Rgba::rgb(0.0, 0.0, 0.0),
    Rgba::rgb(18.0 / 255.0, 18.0 / 255.0, 20.0 / 255.0),
    Rgba::rgb(31.0 / 255.0, 31.0 / 255.0, 36.0 / 255.0),
    Rgba::rgb(41.0 / 255.0, 28.0 / 255.0, 61.0 / 255.0),
    Rgba::rgb(23.0 / 255.0, 36.0 / 255.0, 61.0 / 255.0),
    Rgba::rgb(20.0 / 255.0, 46.0 / 255.0, 41.0 / 255.0),
    Rgba::rgb(56.0 / 255.0, 31.0 / 255.0, 28.0 / 255.0),
    Rgba::rgb(51.0 / 255.0, 51.0 / 255.0, 59.0 / 255.0),
];

const NOTCH_SWATCH_NAMES: [&str; 8] = [
    "Pitch", "Graphite", "Charcoal", "Plum", "Navy", "Forest", "Ember", "Slate",
];

pub const SCALE_MIN: f64 = 0.6;
pub const SCALE_MAX: f64 = 1.2;
pub const SCALE_STEP: f64 = 0.1;

/// Snap a raw pet scale into the allowed range and step grid.
pub fn scale_snapped(raw: f64) -> f64 {
    let clamped = raw.clamp(SCALE_MIN, SCALE_MAX);
    let steps = ((clamped - SCALE_MIN) / SCALE_STEP).round();
    (SCALE_MIN + steps * SCALE_STEP).clamp(SCALE_MIN, SCALE_MAX)
}

pub const TTS_SPEED_MIN: f64 = 0.6;
pub const TTS_SPEED_MAX: f64 = 1.6;
pub const TTS_SPEED_STEP: f64 = 0.1;

/// Snap a raw speaking rate into the allowed range and step grid.
pub fn tts_speed_snapped(raw: f64) -> f64 {
    let clamped = raw.clamp(TTS_SPEED_MIN, TTS_SPEED_MAX);
    let steps = ((clamped - TTS_SPEED_MIN) / TTS_SPEED_STEP).round();
    (TTS_SPEED_MIN + steps * TTS_SPEED_STEP).clamp(TTS_SPEED_MIN, TTS_SPEED_MAX)
}

/// Which non-client zone a point is in, used by the window procedure for
/// hit-testing, dragging and edge resizing. Coordinates are logical px in
/// window space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NcZone {
    Client,
    Caption,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

const RESIZE_B: f32 = 6.0;
const RESIZE_C: f32 = 12.0;

/// Classify a logical-space point against the frameless window's chrome:
/// a thin resize border on the edges/corners (when not maximized), and two
/// caption strips — the sidebar top (traffic lights excluded, they stay
/// clickable) and the right pane's header.
pub fn nc_hit(fw: f32, fh: f32, x: f32, y: f32, maximized: bool) -> NcZone {
    if !maximized {
        let l = x < RESIZE_B;
        let r = x >= fw - RESIZE_B;
        let t = y < RESIZE_B;
        let b = y >= fh - RESIZE_B;
        let ct = y < RESIZE_C;
        let cb = y >= fh - RESIZE_C;
        if l && ct {
            return NcZone::TopLeft;
        }
        if r && ct {
            return NcZone::TopRight;
        }
        if l && cb {
            return NcZone::BottomLeft;
        }
        if r && cb {
            return NcZone::BottomRight;
        }
        if l {
            return NcZone::Left;
        }
        if r {
            return NcZone::Right;
        }
        if t {
            return NcZone::Top;
        }
        if b {
            return NcZone::Bottom;
        }
    }
    if x < SIDEBAR_W && y < SEARCH_Y + 4.0 {
        let on_light = (0..3).any(|i| light_hit(i).contains(x, y));
        if !on_light && !search_rect().contains(x, y) {
            return NcZone::Caption;
        }
    }
    if x >= SIDEBAR_W && x <= fw + 1.0 && y < HDR_BOTTOM - 4.0 {
        return NcZone::Caption;
    }
    NcZone::Client
}

/// Map the persisted `settings_pane` name (or the legacy numeric
/// `settings_section` index from the five-tab layout) onto the new tabs.
pub fn section_from_saved(pane: &str, legacy_index: f64) -> usize {
    let mapped = match pane.trim().to_ascii_lowercase().as_str() {
        "general" | "features" => Some(0),
        "appearance" => Some(1),
        "media" => Some(2),
        "voice" => Some(3),
        "pets" => Some(4),
        "about" => Some(5),
        _ => None,
    };
    mapped.unwrap_or_else(|| {
        // Old order: Appearance, Features, Voice, Pets, About.
        const LEGACY: [usize; 5] = [1, 0, 3, 4, 5];
        let i = legacy_index.max(0.0).round() as usize;
        LEGACY.get(i).copied().unwrap_or(0)
    })
}

/// What a click on the sheet asks the app to change.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    PetToggle,
    Equip(String),
    Install(String),
    Remove(String),
    NotchColor(usize),
    /// Switch the rail's visible section (index into [`SECTIONS`]).
    Section(usize),
    ClipToggle,
    AccentProgressToggle,
    DockFixedToggle,
    VizToggle,
    AmbientToggle,
    AutostartToggle,
    PetScaleDown,
    PetScaleUp,
    /// Master "Speak answers aloud" switch.
    TtsToggle,
    /// Speaking rate, one 0.1x step slower/faster.
    TtsSpeedDown,
    TtsSpeedUp,
    /// Equip a downloaded voice.
    VoiceEquip(String),
    /// Download a voice from Hugging Face (worker thread).
    VoiceInstall(String),
    /// Delete a downloaded voice.
    VoiceRemove(String),
    /// Focus the search field.
    SearchFocus,
    /// Clear the search query (results list / Esc).
    ClearSearch,
    /// A search result clicked: jump straight to this section.
    SearchHit(usize),
    /// Close the window (red traffic light).
    WinClose,
    /// Minimize the window (yellow traffic light).
    WinMinimize,
    /// Maximize / restore the window (green traffic light).
    WinMaximize,
}

/// One row of the Voice section: a mesm-tts speaker and its state.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VoiceTile {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub installed: bool,
    pub busy: bool,
}

/// Everything the sheet renders, as the app hands it down each frame.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub pet_on: bool,
    pub pet_count: usize,
    /// Display name of the equipped pet, or `None` when no pet is loaded.
    pub equipped: Option<String>,
    pub notch_bg: Rgba,
    /// Toggle knob positions (pet / clip / accent / dock / voice / visualizer /
    /// ambient / startup), 0..1.
    pub knob_t: [f32; 8],
    pub pet_scale: f64,
    /// Speaking rate multiplier, 0.6..1.6.
    pub tts_speed: f32,
    /// The Voice section: which voice is equipped and each voice's state.
    pub tts_equipped: Option<String>,
    pub voices: Vec<VoiceTile>,
    pub gallery: Option<GallerySnapshot>,
    pub scroll: f32,
    /// Active rail section, index into [`SECTIONS`].
    pub section: usize,
    /// Search box text and focus state; `caret` blinks from the app clock.
    pub search: String,
    pub search_focus: bool,
    pub caret: bool,
    /// What the pointer is over (from the same hit list as clicks) and the
    /// 0..1 hover fade spring, so a hovered row/branch warms in instead of
    /// snapping.
    pub hover: Option<Action>,
    pub hover_t: f32,
    /// 0..1 tab-switch reveal spring; the right pane's blocks rise + fade
    /// staggered off this value.
    pub tab_t: f32,
    /// Follow the Windows app theme: `true` = light palette, `false` = dark.
    pub light: bool,
    /// Window has keyboard focus; inactive windows grey out the traffic lights.
    pub focused: bool,
}

/// One paint of the sheet: draw list, hit list, and the total content height
/// of the scrolling pane (the app clamps its scroll offset against it).
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub nodes: Vec<Node>,
    pub hits: Vec<(Rect, Action)>,
    pub content_h: f32,
}

// ---- palette ----

#[derive(Clone, Copy)]
struct Palette {
    outer: Rgba,
    pane: Rgba,
    sidebar: Rgba,
    side_line: Rgba,
    ink: Rgba,
    sub: Rgba,
    group: Rgba,
    card: Rgba,
    card_line: Rgba,
    hair: Rgba,
    accent: Rgba,
    btn: Rgba,
    btn_line: Rgba,
    search: Rgba,
    sw_off: Rgba,
    chip: Rgba,
    val: Rgba,
    hover: Rgba,
    swatch_ring: Rgba,
    win_off: Rgba,
    scroll: Rgba,
    knob_shadow: Rgba,
    wall_a: Rgba,
    wall_b: Rgba,
    glow_a: Rgba,
    glow_b: Rgba,
}

fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba::rgb(r / 255.0, g / 255.0, b / 255.0)
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn fade_rgba(c: Rgba, alpha: f32) -> Rgba {
    Rgba::rgba(c.r, c.g, c.b, c.a * alpha.clamp(0.0, 1.0))
}

impl Palette {
    fn of(light: bool) -> Self {
        if light {
            Self {
                outer: rgb(207.0, 208.0, 216.0),
                pane: Rgba::WHITE,
                sidebar: rgb(231.0, 231.0, 238.0),
                side_line: Rgba::rgba(0.0, 0.0, 0.0, 0.09),
                ink: rgb(29.0, 29.0, 31.0),
                sub: rgb(110.0, 110.0, 115.0),
                group: rgb(134.0, 134.0, 139.0),
                card: rgb(243.0, 243.0, 245.0),
                card_line: Rgba::rgba(0.0, 0.0, 0.0, 0.05),
                hair: Rgba::rgba(0.0, 0.0, 0.0, 0.085),
                accent: rgb(0.0, 122.0, 255.0),
                btn: Rgba::WHITE,
                btn_line: Rgba::rgba(0.0, 0.0, 0.0, 0.13),
                search: rgb(220.0, 220.0, 228.0),
                sw_off: rgb(209.0, 209.0, 216.0),
                chip: Rgba::rgba(0.0, 0.0, 0.0, 0.05),
                val: rgb(85.0, 85.0, 92.0),
                hover: Rgba::rgba(0.0, 0.0, 0.0, 0.055),
                swatch_ring: Rgba::rgba(0.0, 0.0, 0.0, 0.14),
                win_off: rgb(209.0, 209.0, 214.0),
                scroll: Rgba::rgba(0.0, 0.0, 0.0, 0.22),
                knob_shadow: Rgba::rgba(0.0, 0.0, 0.0, 0.18),
                wall_a: rgb(232.0, 238.0, 252.0),
                wall_b: rgb(208.0, 220.0, 246.0),
                glow_a: Rgba::rgba(0.45, 0.60, 1.0, 0.42),
                glow_b: Rgba::rgba(1.0, 0.62, 0.74, 0.32),
            }
        } else {
            Self {
                outer: rgb(12.0, 12.0, 16.0),
                pane: rgb(31.0, 32.0, 35.0),
                sidebar: rgb(42.0, 43.0, 48.0),
                side_line: Rgba::rgba(1.0, 1.0, 1.0, 0.07),
                ink: rgb(245.0, 245.0, 247.0),
                sub: rgb(163.0, 163.0, 171.0),
                group: rgb(139.0, 139.0, 147.0),
                card: rgb(44.0, 45.0, 50.0),
                card_line: Rgba::rgba(1.0, 1.0, 1.0, 0.045),
                hair: Rgba::rgba(1.0, 1.0, 1.0, 0.085),
                accent: rgb(10.0, 132.0, 255.0),
                btn: rgb(58.0, 59.0, 66.0),
                btn_line: Rgba::rgba(1.0, 1.0, 1.0, 0.09),
                search: rgb(30.0, 31.0, 35.0),
                sw_off: rgb(74.0, 75.0, 82.0),
                chip: Rgba::rgba(1.0, 1.0, 1.0, 0.06),
                val: rgb(184.0, 184.0, 192.0),
                hover: Rgba::rgba(1.0, 1.0, 1.0, 0.06),
                swatch_ring: Rgba::rgba(1.0, 1.0, 1.0, 0.16),
                win_off: rgb(84.0, 85.0, 92.0),
                scroll: Rgba::rgba(1.0, 1.0, 1.0, 0.26),
                knob_shadow: Rgba::rgba(0.0, 0.0, 0.0, 0.35),
                wall_a: rgb(28.0, 36.0, 72.0),
                wall_b: rgb(13.0, 17.0, 34.0),
                glow_a: Rgba::rgba(0.36, 0.48, 1.0, 0.40),
                glow_b: Rgba::rgba(1.0, 0.45, 0.55, 0.28),
            }
        }
    }
}

fn arc_icon() -> ImageHandle {
    static ICON: OnceLock<ImageHandle> = OnceLock::new();
    *ICON.get_or_init(|| imagedb::intern(include_bytes!("../../assets/arc-icon.png")))
}

// ---- geometry helpers ----

fn st(size: f32, weight: Weight, color: Rgba) -> TextStyle {
    TextStyle {
        size,
        weight,
        color,
        ..Default::default()
    }
}

fn center(mut s: TextStyle) -> TextStyle {
    s.align = Align::Center;
    s
}

/// Hit rect of the i-th traffic light (0 close, 1 minimize, 2 zoom).
fn light_hit(i: usize) -> Rect {
    Rect::new(
        LIGHT_XS[i] - LIGHT_HIT * 0.5,
        LIGHTS_Y - LIGHT_HIT * 0.5,
        LIGHT_HIT,
        LIGHT_HIT,
    )
}

fn search_rect() -> Rect {
    Rect::new(SEARCH_X, SEARCH_Y, SIDEBAR_W - SEARCH_X * 2.0, SEARCH_H)
}

fn item_y(i: usize) -> f32 {
    let mut y = NAV_TOP;
    for k in 0..i {
        y += ITEM_H + ITEM_GAP;
        if k + 1 == ABOUT {
            y += NAV_SEP_GAP;
        }
    }
    y
}

/// Rect of the i-th rail row (hit target + selection pill).
pub fn rail_rect(i: usize) -> Rect {
    Rect::new(ITEM_X, item_y(i), SIDEBAR_W - ITEM_X * 2.0, ITEM_H)
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.max_x() > b.x && a.x < b.max_x() && a.max_y() > b.y && a.y < b.max_y()
}

/// Where a content rect lands on screen: the scrolling pane shifts y by
/// `scroll`, culls anything outside the viewport, and every content hit is
/// intersected with the viewport so nothing above the clip line is clickable.
#[derive(Clone, Copy)]
struct Ctx {
    clip: Rect,
    scroll: f32,
}

impl Ctx {
    fn chrome(fw: f32, fh: f32) -> Self {
        Self {
            clip: Rect::new(0.0, 0.0, fw, fh),
            scroll: 0.0,
        }
    }

    fn put(&self, r: Rect) -> Option<Rect> {
        if r.w <= 0.0 || r.h <= 0.0 {
            return None;
        }
        let s = Rect::new(r.x, r.y - self.scroll, r.w, r.h);
        if intersects(s, self.clip) {
            Some(s)
        } else {
            None
        }
    }

    fn hit(&self, r: Rect) -> Option<Rect> {
        let s = Rect::new(r.x, r.y - self.scroll, r.w, r.h);
        let x0 = s.x.max(self.clip.x);
        let y0 = s.y.max(self.clip.y);
        let x1 = s.max_x().min(self.clip.max_x());
        let y1 = s.max_y().min(self.clip.max_y());
        if x1 - x0 > 0.5 && y1 - y0 > 0.5 {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }
}

// ---- node emitters ----

fn push_rr(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, radius: f32, fill: Rgba) {
    if let Some(rc) = ctx.put(r) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(radius),
            fill,
        });
    }
}

fn push_stroke(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, radius: f32, color: Rgba, thickness: f32) {
    if let Some(rc) = ctx.put(r) {
        out.push(Node::RoundRectStroke {
            rect: rc,
            radii: CornerRadii::uniform(radius),
            color,
            thickness,
        });
    }
}

fn push_grad(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, radius: f32, angle: f32, colors: Vec<Rgba>) {
    if let Some(rc) = ctx.put(r) {
        out.push(Node::GradientFill {
            rect: rc,
            radii: CornerRadii::uniform(radius),
            angle,
            colors,
        });
    }
}

fn push_text(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, text: &str, style: TextStyle) {
    if text.is_empty() || r.w <= 0.0 || r.h <= 0.0 {
        return;
    }
    if let Some(rc) = ctx.put(r) {
        out.push(Node::Text {
            rect: rc,
            text: text.to_string(),
            style,
        });
    }
}

fn push_glyph(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, name: &'static str, color: Rgba) {
    if let Some(rc) = ctx.put(r) {
        out.push(Node::Glyph {
            rect: rc,
            name,
            color,
        });
    }
}

fn push_image(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    r: Rect,
    handle: ImageHandle,
    radius: f32,
    opacity: f32,
) {
    if let Some(rc) = ctx.put(r) {
        out.push(Node::Image {
            rect: rc,
            handle,
            radii: CornerRadii::uniform(radius),
            opacity,
            blur: 0.0,
            cover: false,
        });
    }
}

fn push_clip(ctx: &Ctx, out: &mut Vec<Node>, doc_rect: Rect, children: Vec<Node>) {
    if children.is_empty() {
        return;
    }
    if let Some(rc) = ctx.put(doc_rect) {
        out.push(Node::Clip { rect: rc, children });
    }
}

fn push_hit(ctx: &Ctx, hits: &mut Vec<(Rect, Action)>, r: Rect, action: Action) {
    if let Some(rc) = ctx.hit(r) {
        hits.push((rc, action));
    }
}

/// Text vertically centred on `cy` at `x`.
fn push_text_cy(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    x: f32,
    cy: f32,
    w: f32,
    text: &str,
    style: TextStyle,
) {
    let lh = line_height(&style);
    let rect = Rect::new(x, cy - lh * 0.5, w, lh);
    push_text(ctx, out, rect, text, style);
}

/// Right-aligned single-line text ending at `right_x`, vertically centred.
fn push_text_right(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    right_x: f32,
    cy: f32,
    text: &str,
    style: TextStyle,
) {
    let w = measure(text, &style);
    let lh = line_height(&style);
    push_text(
        ctx,
        out,
        Rect::new(right_x - w, cy - lh * 0.5, w + 1.5, lh),
        text,
        style,
    );
}

fn wrap_lines(text: &str, style: &TextStyle, max_w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        let cand = if cur.is_empty() {
            w.to_string()
        } else {
            format!("{cur} {w}")
        };
        if measure(&cand, style) > max_w && !cur.is_empty() {
            lines.push(cur);
            cur = w.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Wrapped text block starting at `(x, y)`: returns the height used.
fn push_par(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    x: f32,
    y: f32,
    w: f32,
    text: &str,
    style: &TextStyle,
) -> f32 {
    let lh = line_height(style);
    let lines = wrap_lines(text, style, w);
    for (i, line) in lines.iter().enumerate() {
        push_text(
            ctx,
            out,
            Rect::new(x, y + i as f32 * lh, w, lh),
            line,
            style.clone(),
        );
    }
    lines.len() as f32 * lh
}

// ---- blocks & cards ----

#[derive(Default)]
struct Block {
    nodes: Vec<Node>,
    hits: Vec<(Rect, Action)>,
}

impl Block {
    fn new() -> Self {
        Self::default()
    }
}

fn group_title(p: &Palette, ctx: &Ctx, out: &mut Vec<Node>, x0: f32, y: f32, title: &str) -> f32 {
    let s = st(13.0, Weight::Semibold, p.group);
    let lh = line_height(&s);
    push_text(ctx, out, Rect::new(x0 + 2.0, y, 360.0, lh), title, s);
    y + lh + GROUP_GAP
}

fn push_caption(
    p: &Palette,
    ctx: &Ctx,
    blocks: &mut Vec<Block>,
    y: &mut f32,
    x0: f32,
    cw: f32,
    text: &str,
) {
    let s = st(12.5, Weight::Regular, p.sub);
    let mut b = Block::new();
    let used = push_par(ctx, &mut b.nodes, x0 + 2.0, *y, cw - 8.0, text, &s);
    *y += used + CAP_GAP;
    blocks.push(b);
}

/// A grouped card under construction: rows append into `rows`, hairlines are
/// laid between them, and [`Card::finish`] wraps everything in one rounded
/// background node.
struct Card {
    x0: f32,
    cw: f32,
    top: f32,
    y: f32,
    rows: Block,
}

impl Card {
    fn new(x0: f32, cw: f32, top: f32) -> Self {
        Self {
            x0,
            cw,
            top,
            y: top,
            rows: Block::new(),
        }
    }

    fn sep(&mut self, p: &Palette, ctx: &Ctx) {
        if self.y > self.top + 0.01 {
            push_rr(
                ctx,
                &mut self.rows.nodes,
                Rect::new(
                    self.x0 + ROW_PAD,
                    self.y,
                    (self.cw - ROW_PAD * 2.0).max(0.0),
                    1.0,
                ),
                0.0,
                p.hair,
            );
        }
    }

    fn toggle(&mut self, p: &Palette, ctx: &Ctx, title: &str, desc: &str, t: f32, action: Action) {
        self.sep(p, ctx);
        self.y += row_toggle(
            p,
            ctx,
            &mut self.rows,
            self.x0,
            self.cw,
            self.y,
            title,
            desc,
            t,
            action,
        );
    }

    fn stepper(
        &mut self,
        p: &Palette,
        ctx: &Ctx,
        title: &str,
        desc: &str,
        value: &str,
        can_dec: bool,
        can_inc: bool,
        down: Action,
        up: Action,
    ) {
        self.sep(p, ctx);
        self.y += row_stepper(
            p,
            ctx,
            &mut self.rows,
            self.x0,
            self.cw,
            self.y,
            title,
            desc,
            value,
            can_dec,
            can_inc,
            down,
            up,
        );
    }

    fn value_row(&mut self, p: &Palette, ctx: &Ctx, label: &str, desc: &str, value: &str) {
        self.sep(p, ctx);
        self.y += row_value(
            p,
            ctx,
            &mut self.rows,
            self.x0,
            self.cw,
            self.y,
            label,
            desc,
            value,
        );
    }

    fn custom(
        &mut self,
        p: &Palette,
        ctx: &Ctx,
        f: impl FnOnce(&Palette, &Ctx, &mut Block, f32, f32, f32) -> f32,
    ) {
        self.sep(p, ctx);
        self.y += f(p, ctx, &mut self.rows, self.x0, self.cw, self.y);
    }

    fn finish(self, p: &Palette, ctx: &Ctx) -> Block {
        let mut blk = Block::new();
        let h = (self.y - self.top).max(1.0);
        push_rr(
            ctx,
            &mut blk.nodes,
            Rect::new(self.x0, self.top, self.cw, h),
            CARD_R,
            p.card,
        );
        push_stroke(
            ctx,
            &mut blk.nodes,
            Rect::new(self.x0 + 0.5, self.top + 0.5, self.cw - 1.0, h - 1.0),
            CARD_R - 0.5,
            p.card_line,
            1.0,
        );
        blk.nodes.extend(self.rows.nodes);
        blk.hits = self.rows.hits;
        blk
    }
}

fn block_with_card(mut blk: Block, card: Card, p: &Palette, ctx: &Ctx) -> Block {
    let done = card.finish(p, ctx);
    blk.nodes.extend(done.nodes);
    blk.hits.extend(done.hits);
    blk
}

fn push_switch(p: &Palette, ctx: &Ctx, out: &mut Vec<Node>, sw: Rect, t: f32) {
    let t = t.clamp(0.0, 1.0);
    push_rr(ctx, out, sw, SW_H * 0.5, mix(p.sw_off, p.accent, t));
    let d = SW_H - SW_INSET * 2.0;
    let kx = sw.x + SW_INSET + t * (sw.w - SW_INSET * 2.0 - d);
    let ky = sw.y + SW_INSET;
    push_rr(
        ctx,
        out,
        Rect::new(kx, ky + 1.0, d, d),
        d * 0.5,
        fade_rgba(p.knob_shadow, 1.0),
    );
    push_rr(ctx, out, Rect::new(kx, ky, d, d), d * 0.5, Rgba::WHITE);
}

fn row_toggle(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    title: &str,
    desc: &str,
    t: f32,
    action: Action,
) -> f32 {
    let ts = st(15.5, Weight::Semibold, p.ink);
    let ds = st(13.0, Weight::Regular, p.sub);
    let tlh = line_height(&ts);
    let body_w = (cw - ROW_PAD * 2.0 - SW_W - 24.0).max(80.0);
    let lines = if desc.is_empty() {
        Vec::new()
    } else {
        wrap_lines(desc, &ds, body_w)
    };
    let dlh = line_height(&ds);
    let text_h = tlh
        + if lines.is_empty() {
            0.0
        } else {
            2.0 + dlh * lines.len() as f32
        };
    let h = (text_h + ROW_VPAD * 2.0).max(ROW_MIN_H);
    let ty = y + (h - text_h) * 0.5;
    let tx = x0 + ROW_PAD;
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(tx, ty, body_w, tlh),
        title,
        ts,
    );
    for (i, line) in lines.iter().enumerate() {
        push_text(
            ctx,
            &mut buf.nodes,
            Rect::new(tx, ty + tlh + 2.0 + i as f32 * dlh, body_w, dlh),
            line,
            ds.clone(),
        );
    }
    let sw = Rect::new(x0 + cw - ROW_PAD - SW_W, y + (h - SW_H) * 0.5, SW_W, SW_H);
    push_switch(p, ctx, &mut buf.nodes, sw, t);
    push_hit(ctx, &mut buf.hits, Rect::new(x0, y, cw, h), action);
    h
}

fn row_stepper(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    title: &str,
    desc: &str,
    value: &str,
    can_dec: bool,
    can_inc: bool,
    down: Action,
    up: Action,
) -> f32 {
    let ts = st(15.5, Weight::Semibold, p.ink);
    let ds = st(13.0, Weight::Regular, p.sub);
    let tlh = line_height(&ts);
    let dlh = line_height(&ds);
    let body_w = (cw - ROW_PAD * 2.0 - STEP_W - 24.0).max(80.0);
    let lines = if desc.is_empty() {
        Vec::new()
    } else {
        wrap_lines(desc, &ds, body_w)
    };
    let text_h = tlh
        + if lines.is_empty() {
            0.0
        } else {
            2.0 + dlh * lines.len() as f32
        };
    let h = (text_h + ROW_VPAD * 2.0).max(ROW_MIN_H);
    let ty = y + (h - text_h) * 0.5;
    let tx = x0 + ROW_PAD;
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(tx, ty, body_w, tlh),
        title,
        ts,
    );
    for (i, line) in lines.iter().enumerate() {
        push_text(
            ctx,
            &mut buf.nodes,
            Rect::new(tx, ty + tlh + 2.0 + i as f32 * dlh, body_w, dlh),
            line,
            ds.clone(),
        );
    }
    let sx = x0 + cw - ROW_PAD - STEP_W;
    let sy = y + (h - STEP_H) * 0.5;
    let s = Rect::new(sx, sy, STEP_W, STEP_H);
    push_rr(ctx, &mut buf.nodes, s, 8.0, p.btn);
    push_stroke(
        ctx,
        &mut buf.nodes,
        Rect::new(s.x + 0.5, s.y + 0.5, s.w - 1.0, s.h - 1.0),
        7.5,
        p.btn_line,
        1.0,
    );
    push_rr(
        ctx,
        &mut buf.nodes,
        Rect::new(s.x + STEP_BTN, s.y + 6.0, 1.0, s.h - 12.0),
        0.0,
        p.hair,
    );
    push_rr(
        ctx,
        &mut buf.nodes,
        Rect::new(s.x + s.w - STEP_BTN - 1.0, s.y + 6.0, 1.0, s.h - 12.0),
        0.0,
        p.hair,
    );
    let minus_c = if can_dec {
        p.ink
    } else {
        fade_rgba(p.sub, 0.45)
    };
    let plus_c = if can_inc {
        p.ink
    } else {
        fade_rgba(p.sub, 0.45)
    };
    let ms = center(st(17.0, Weight::Regular, minus_c));
    let ps = center(st(17.0, Weight::Regular, plus_c));
    let mut vs = st(14.0, Weight::Semibold, p.ink);
    vs.align = Align::Center;
    vs.tabular = true;
    let mlh = line_height(&ms);
    let vlh = line_height(&vs);
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(s.x, sy + (STEP_H - mlh) * 0.5, STEP_BTN, mlh),
        "−",
        ms,
    );
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(
            s.x + STEP_BTN,
            sy + (STEP_H - vlh) * 0.5,
            STEP_W - STEP_BTN * 2.0,
            vlh,
        ),
        value,
        vs,
    );
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(
            s.x + s.w - STEP_BTN,
            sy + (STEP_H - mlh) * 0.5,
            STEP_BTN,
            mlh,
        ),
        "+",
        ps,
    );
    push_hit(
        ctx,
        &mut buf.hits,
        Rect::new(s.x, sy, STEP_BTN, STEP_H),
        down,
    );
    push_hit(
        ctx,
        &mut buf.hits,
        Rect::new(s.x + s.w - STEP_BTN, sy, STEP_BTN, STEP_H),
        up,
    );
    h
}

fn row_value(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    label: &str,
    desc: &str,
    value: &str,
) -> f32 {
    let ts = st(15.5, Weight::Semibold, p.ink);
    let ds = st(13.0, Weight::Regular, p.sub);
    let vs = st(15.0, Weight::Regular, p.val);
    let tlh = line_height(&ts);
    let dlh = line_height(&ds);
    let vlh = line_height(&vs);
    let body_w = (cw - ROW_PAD * 2.0 - 200.0).max(80.0);
    let lines = if desc.is_empty() {
        Vec::new()
    } else {
        wrap_lines(desc, &ds, body_w)
    };
    let text_h = tlh
        + if lines.is_empty() {
            0.0
        } else {
            2.0 + dlh * lines.len() as f32
        };
    let h = (text_h + ROW_VPAD * 2.0).max(ROW_MIN_H);
    let ty = y + (h - text_h) * 0.5;
    let tx = x0 + ROW_PAD;
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(tx, ty, body_w, tlh),
        label,
        ts,
    );
    for (i, line) in lines.iter().enumerate() {
        push_text(
            ctx,
            &mut buf.nodes,
            Rect::new(tx, ty + tlh + 2.0 + i as f32 * dlh, body_w, dlh),
            line,
            ds.clone(),
        );
    }
    let vw = measure(value, &vs);
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(x0 + cw - ROW_PAD - vw, y + (h - vlh) * 0.5, vw + 1.5, vlh),
        value,
        vs,
    );
    h
}

fn pill_button(
    p: &Palette,
    ctx: &Ctx,
    out: &mut Vec<Node>,
    b: Rect,
    label: &str,
    primary: bool,
    hovered: bool,
    hover_t: f32,
) {
    let ht = if hovered {
        hover_t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fill = if primary {
        mix(p.accent, Rgba::WHITE, 0.12 * ht)
    } else {
        mix(p.btn, p.ink, 0.08 * ht)
    };
    push_rr(ctx, out, b, 8.0, fill);
    if !primary {
        push_stroke(
            ctx,
            out,
            Rect::new(b.x + 0.5, b.y + 0.5, b.w - 1.0, b.h - 1.0),
            7.5,
            p.btn_line,
            1.0,
        );
    }
    let ts = center(st(
        13.0,
        Weight::Semibold,
        if primary { Rgba::WHITE } else { p.ink },
    ));
    let lh = line_height(&ts);
    push_text(
        ctx,
        out,
        Rect::new(b.x, b.y + (b.h - lh) * 0.5, b.w, lh),
        label,
        ts,
    );
}

/// One row of the Voices list. Body click equips (or downloads when missing);
/// the pill and the × button sit above the body hit.
fn row_voice(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    v: &VoiceTile,
    equipped: bool,
    hover: Option<&Action>,
    hover_t: f32,
) -> f32 {
    let h = 58.0;
    let ts = st(15.0, Weight::Semibold, p.ink);
    let dss = st(12.5, Weight::Regular, p.sub);
    let tlh = line_height(&ts);
    let dlh = line_height(&dss);
    let block_h = tlh + dlh + 1.0;
    let ty = y + (h - block_h) * 0.5;
    let tx = x0 + ROW_PAD;
    let rx = x0 + cw - ROW_PAD;
    let reserve = if v.busy {
        118.0
    } else if !v.installed {
        104.0
    } else {
        126.0
    };
    let tw = (cw - ROW_PAD * 2.0 - reserve).max(80.0);
    push_text(ctx, &mut buf.nodes, Rect::new(tx, ty, tw, tlh), &v.name, ts);
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(tx, ty + tlh + 1.0, tw, dlh),
        &v.detail,
        dss,
    );
    // Body hit first: controls pushed later win the hit test.
    if !v.busy {
        if v.installed {
            push_hit(
                ctx,
                &mut buf.hits,
                Rect::new(x0, y, cw, h),
                Action::VoiceEquip(v.id.clone()),
            );
        } else {
            push_hit(
                ctx,
                &mut buf.hits,
                Rect::new(x0, y, cw, h),
                Action::VoiceInstall(v.id.clone()),
            );
        }
    }
    if v.busy {
        let bs = st(13.0, Weight::Semibold, p.accent);
        push_text_right(ctx, &mut buf.nodes, rx, y + h * 0.5, "Downloading…", bs);
    } else if !v.installed {
        let b = Rect::new(rx - 88.0, y + (h - 30.0) * 0.5, 88.0, 30.0);
        let hv = hover == Some(&Action::VoiceInstall(v.id.clone()));
        pill_button(p, ctx, &mut buf.nodes, b, "Download", true, hv, hover_t);
        push_hit(ctx, &mut buf.hits, b, Action::VoiceInstall(v.id.clone()));
    } else {
        let rm = Rect::new(rx - 26.0, y + (h - 26.0) * 0.5, 26.0, 26.0);
        let rh = hover == Some(&Action::VoiceRemove(v.id.clone()));
        push_rr(
            ctx,
            &mut buf.nodes,
            rm,
            13.0,
            if rh {
                mix(p.btn, p.ink, 0.08 * hover_t.clamp(0.0, 1.0))
            } else {
                p.btn
            },
        );
        push_stroke(
            ctx,
            &mut buf.nodes,
            Rect::new(rm.x + 0.5, rm.y + 0.5, rm.w - 1.0, rm.h - 1.0),
            12.5,
            p.btn_line,
            1.0,
        );
        push_glyph(
            ctx,
            &mut buf.nodes,
            Rect::new(rm.x + 6.5, rm.y + 6.5, 13.0, 13.0),
            "x",
            p.sub,
        );
        push_hit(ctx, &mut buf.hits, rm, Action::VoiceRemove(v.id.clone()));
        if equipped {
            let ps = center(st(13.0, Weight::Semibold, p.accent));
            let pw = measure("Equipped", &ps) + 24.0;
            let pr = Rect::new(rm.x - 8.0 - pw, y + (h - 28.0) * 0.5, pw, 28.0);
            push_rr(
                ctx,
                &mut buf.nodes,
                pr,
                14.0,
                Rgba::rgba(p.accent.r, p.accent.g, p.accent.b, 0.16),
            );
            let lh = line_height(&ps);
            push_text(
                ctx,
                &mut buf.nodes,
                Rect::new(pr.x, pr.y + (pr.h - lh) * 0.5, pr.w, lh),
                "Equipped",
                ps,
            );
        } else {
            let b = Rect::new(rm.x - 8.0 - 58.0, y + (h - 30.0) * 0.5, 58.0, 30.0);
            let hv = hover == Some(&Action::VoiceEquip(v.id.clone()));
            pill_button(p, ctx, &mut buf.nodes, b, "Use", false, hv, hover_t);
            push_hit(ctx, &mut buf.hits, b, Action::VoiceEquip(v.id.clone()));
        }
    }
    h
}

fn grid_cols(cw: f32) -> usize {
    if cw >= 520.0 {
        2
    } else {
        1
    }
}

/// One pet gallery tile (without the remove × the caller layers on top).
fn tile_node(
    p: &Palette,
    ctx: &Ctx,
    out: &mut Vec<Node>,
    r: Rect,
    tile: &Tile,
    equipped: bool,
) -> Vec<Node> {
    let mut nodes: Vec<Node> = Vec::new();
    let bg = if equipped {
        mix(p.card, p.accent, 0.10)
    } else {
        p.card
    };
    push_rr(ctx, &mut nodes, r, 12.0, bg);
    push_stroke(
        ctx,
        &mut nodes,
        Rect::new(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0),
        11.5,
        if equipped {
            fade_rgba(p.accent, 0.75)
        } else {
            p.card_line
        },
        if equipped { 1.5 } else { 1.0 },
    );
    let th = (r.h - 16.0).min(42.0);
    let art = Rect::new(
        r.x + 10.0,
        r.y + (r.h - th) * 0.5,
        th * (CELL_W / CELL_H),
        th,
    );
    push_rr(ctx, &mut nodes, art, 8.0, p.chip);
    if let Some(handle) = tile.thumb.filter(|h| *h != ImageHandle(0)) {
        let (sx, sy, sw, sh) = frame_rect(0);
        let inset = Rect::new(
            art.x + 2.0,
            art.y + 2.0,
            (art.w - 4.0).max(0.0),
            (art.h - 4.0).max(0.0),
        );
        if let Some(rc) = ctx.put(inset) {
            nodes.push(Node::Sprite {
                rect: rc,
                handle,
                src: Rect::new(sx, sy, sw, sh),
                opacity: 1.0,
            });
        }
    } else {
        push_glyph(
            ctx,
            &mut nodes,
            Rect::new(
                art.x + (art.w - 20.0) * 0.5,
                art.y + (art.h - 20.0) * 0.5,
                20.0,
                20.0,
            ),
            "paw",
            fade_rgba(p.sub, 0.75),
        );
    }
    let label = st(14.0, Weight::Semibold, p.ink);
    let sub = st(12.0, Weight::Regular, p.sub);
    let lh = line_height(&label);
    let sh_h = line_height(&sub);
    let text_x = art.max_x() + 10.0;
    let text_w = (r.max_x() - text_x - 12.0 - if tile.installed { 30.0 } else { 0.0 }).max(0.0);
    let ty = r.y + (r.h - lh - sh_h - 2.0) * 0.5;
    push_text(
        ctx,
        &mut nodes,
        Rect::new(text_x, ty, text_w, lh),
        &tile.name,
        label,
    );
    let (status, sstyle) = if tile.busy {
        ("Downloading…", st(12.0, Weight::Regular, p.sub))
    } else if equipped {
        ("Equipped", st(12.0, Weight::Semibold, p.accent))
    } else if tile.failed {
        ("Failed — click to retry", st(12.0, Weight::Regular, p.sub))
    } else if tile.installed {
        ("Click to equip", st(12.0, Weight::Regular, p.sub))
    } else {
        ("Click to download", st(12.0, Weight::Regular, p.sub))
    };
    push_text(
        ctx,
        &mut nodes,
        Rect::new(text_x, ty + lh + 2.0, text_w, sh_h),
        status,
        sstyle,
    );
    out.extend(nodes);
    Vec::new()
}

// ---- sidebar & header ----

fn tile_nodes(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, i: usize, glyph: &'static str, hot: bool) {
    let (top, bottom) = (TILE_TOPS[i % 6], TILE_BOTTOMS[i % 6]);
    push_grad(ctx, out, r, 8.0, FRAC_PI_2, vec![top, bottom]);
    push_stroke(
        ctx,
        out,
        Rect::new(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0),
        7.5,
        Rgba::rgba(1.0, 1.0, 1.0, if hot { 0.42 } else { 0.24 }),
        1.0,
    );
    let g = 16.0;
    push_glyph(
        ctx,
        out,
        Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
        glyph,
        Rgba::WHITE,
    );
}

fn sidebar_nodes(p: &Palette, chrome: &Ctx, _fw: f32, fh: f32, model: &Model) -> Block {
    let mut blk = Block::new();
    let mut out = Vec::new();

    // Traffic lights.
    let active = model.focused;
    let hot = matches!(
        model.hover,
        Some(Action::WinClose) | Some(Action::WinMinimize) | Some(Action::WinMaximize)
    );
    let colors = [
        rgb(255.0, 95.0, 87.0),
        rgb(254.0, 188.0, 46.0),
        rgb(40.0, 200.0, 64.0),
    ];
    let ink = Rgba::rgba(0.0, 0.0, 0.0, 0.56);
    for i in 0..3 {
        let cx = LIGHT_XS[i];
        let circle = Rect::new(
            cx - LIGHTS_D * 0.5,
            LIGHTS_Y - LIGHTS_D * 0.5,
            LIGHTS_D,
            LIGHTS_D,
        );
        push_rr(
            chrome,
            &mut out,
            circle,
            LIGHTS_D * 0.5,
            if active { colors[i] } else { p.win_off },
        );
        if active && hot {
            match i {
                0 => push_glyph(
                    chrome,
                    &mut out,
                    Rect::new(cx - 4.5, LIGHTS_Y - 4.5, 9.0, 9.0),
                    "x",
                    ink,
                ),
                1 => push_rr(
                    chrome,
                    &mut out,
                    Rect::new(cx - 4.0, LIGHTS_Y - 0.8, 8.0, 1.6),
                    0.8,
                    ink,
                ),
                _ => push_stroke(
                    chrome,
                    &mut out,
                    Rect::new(cx - 4.0, LIGHTS_Y - 4.0, 8.0, 8.0),
                    2.0,
                    ink,
                    1.5,
                ),
            }
        }
    }
    push_hit(chrome, &mut blk.hits, light_hit(0), Action::WinClose);
    push_hit(chrome, &mut blk.hits, light_hit(1), Action::WinMinimize);
    push_hit(chrome, &mut blk.hits, light_hit(2), Action::WinMaximize);

    // Brand lockup: Arc's own icon on a dark tile, wordmark, "Settings".
    let tile = Rect::new(BRAND_X, BRAND_Y, APPICON, APPICON);
    push_rr(chrome, &mut out, tile, 11.0, rgb(11.0, 11.0, 14.0));
    push_stroke(
        chrome,
        &mut out,
        Rect::new(tile.x + 0.5, tile.y + 0.5, tile.w - 1.0, tile.h - 1.0),
        10.5,
        Rgba::rgba(1.0, 1.0, 1.0, 0.10),
        1.0,
    );
    push_image(
        chrome,
        &mut out,
        Rect::new(tile.x + 4.0, tile.y + 4.0, 34.0, 34.0),
        arc_icon(),
        0.0,
        1.0,
    );
    let bx = tile.max_x() + 12.0;
    let name_s = st(19.0, Weight::Bold, p.ink);
    push_text(
        chrome,
        &mut out,
        Rect::new(bx, tile.y + 1.0, SIDEBAR_W - bx, line_height(&name_s)),
        "Arc",
        name_s,
    );
    let sub_s = st(12.5, Weight::Regular, p.sub);
    push_text(
        chrome,
        &mut out,
        Rect::new(bx, tile.y + 1.0 + 23.5, SIDEBAR_W - bx, line_height(&sub_s)),
        "Settings",
        sub_s,
    );

    // Search field.
    let sr = search_rect();
    push_rr(chrome, &mut out, sr, 9.0, p.search);
    if model.search_focus {
        push_stroke(
            chrome,
            &mut out,
            Rect::new(sr.x + 0.75, sr.y + 0.75, sr.w - 1.5, sr.h - 1.5),
            8.25,
            fade_rgba(p.accent, 0.85),
            1.5,
        );
    }
    push_glyph(
        chrome,
        &mut out,
        Rect::new(sr.x + 10.0, sr.y + (sr.h - 16.0) * 0.5, 16.0, 16.0),
        "search",
        p.sub,
    );
    let text_x = sr.x + 33.0;
    let text_w = sr.w - 33.0 - 30.0;
    let qs = st(
        15.0,
        Weight::Regular,
        if model.search.is_empty() {
            p.sub
        } else {
            p.ink
        },
    );
    let qlh = line_height(&qs);
    let qy = sr.y + (sr.h - qlh) * 0.5;
    if model.search.is_empty() {
        push_text(
            chrome,
            &mut out,
            Rect::new(text_x, qy, text_w, qlh),
            "Search",
            qs,
        );
    } else {
        push_text(
            chrome,
            &mut out,
            Rect::new(text_x, qy, text_w, qlh),
            &model.search,
            qs.clone(),
        );
        if model.search_focus && model.caret {
            let cx = text_x + measure(&model.search, &qs) + 1.5;
            push_rr(
                chrome,
                &mut out,
                Rect::new(cx, sr.y + (sr.h - 19.0) * 0.5, 1.6, 19.0),
                0.8,
                p.accent,
            );
        }
    }
    if model.search.is_empty() && model.search_focus && model.caret {
        push_rr(
            chrome,
            &mut out,
            Rect::new(text_x, sr.y + (sr.h - 19.0) * 0.5, 1.6, 19.0),
            0.8,
            p.accent,
        );
    }
    push_hit(chrome, &mut blk.hits, sr, Action::SearchFocus);
    if !model.search.is_empty() {
        let clr = Rect::new(sr.max_x() - 30.0, sr.y + (sr.h - 24.0) * 0.5, 24.0, 24.0);
        push_glyph(
            chrome,
            &mut out,
            Rect::new(clr.x + 6.0, clr.y + 6.0, 12.0, 12.0),
            "x",
            p.sub,
        );
        push_hit(chrome, &mut blk.hits, clr, Action::ClearSearch);
    }

    // Section rows with colourful tiles.
    let searching = !model.search.trim().is_empty();
    let label_s = st(16.5, Weight::Regular, p.ink);
    let active_s = st(16.5, Weight::Semibold, Rgba::WHITE);
    for i in 0..SECTIONS.len() {
        let r = rail_rect(i);
        let active = i == model.section && !searching;
        let hovered = model.hover == Some(Action::Section(i));
        if active {
            push_rr(
                chrome,
                &mut out,
                Rect::new(r.x, r.y + 1.0, r.w, r.h),
                11.0,
                Rgba::rgba(0.0, 0.0, 0.0, 0.10),
            );
            push_rr(chrome, &mut out, r, 11.0, p.accent);
        } else if hovered {
            push_rr(
                chrome,
                &mut out,
                r,
                11.0,
                fade_rgba(p.hover, model.hover_t.clamp(0.0, 1.0)),
            );
        }
        let tile = Rect::new(r.x + 11.0, r.y + (r.h - TILE_D) * 0.5, TILE_D, TILE_D);
        tile_nodes(chrome, &mut out, tile, i, SECTION_GLYPHS[i], active);
        let tx = tile.max_x() + 12.0;
        let ls = if active {
            active_s.clone()
        } else {
            label_s.clone()
        };
        let lh = line_height(&ls);
        push_text(
            chrome,
            &mut out,
            Rect::new(tx, r.y + (r.h - lh) * 0.5, r.max_x() - tx, lh),
            SECTIONS[i],
            ls,
        );
        push_hit(chrome, &mut blk.hits, r, Action::Section(i));
        if i + 1 == ABOUT {
            let sep_y = item_y(ABOUT) - NAV_SEP_GAP * 0.5;
            push_rr(
                chrome,
                &mut out,
                Rect::new(20.0, sep_y, SIDEBAR_W - 40.0, 1.0),
                0.0,
                p.side_line,
            );
        }
    }

    // Footer: build dot + version line.
    let fy = fh - 30.0;
    push_rr(
        chrome,
        &mut out,
        Rect::new(20.0, fy - 4.0, 8.0, 8.0),
        4.0,
        rgb(48.0, 209.0, 88.0),
    );
    let fs = st(12.5, Weight::Regular, p.sub);
    let flh = line_height(&fs);
    let foot = format!("Arc {} · local", env!("CARGO_PKG_VERSION"));
    push_text(
        chrome,
        &mut out,
        Rect::new(36.0, fy - flh * 0.5, SIDEBAR_W - 44.0, flh),
        &foot,
        fs,
    );

    blk.nodes = out;
    blk
}

// ---- pages ----

fn search_results(query: &str) -> Vec<(usize, &'static str)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for &(sec, label) in SEARCH_ENTRIES {
        let l = label.to_lowercase();
        let s = SECTIONS[sec].to_lowercase();
        if l.contains(&q) || s.contains(&q) {
            out.push((sec, label));
        }
    }
    out
}

fn page_general(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    // Startup
    {
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Startup");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Start with Windows",
            "Launch Arc when you sign in.",
            model.knob_t[7],
            Action::AutostartToggle,
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Shell
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Shell");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Dock mode",
            "Keep the notch docked to the edge of the display.",
            model.knob_t[3],
            Action::DockFixedToggle,
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Clipboard
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Clipboard");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Clipboard history",
            "Keep recent copies in the notch.",
            model.knob_t[1],
            Action::ClipToggle,
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "Clipboard, accent progress, Dock mode and Start with Windows start off; the notch never opens on its own.",
    );
}

fn swatch_matches(a: Rgba, b: Rgba) -> bool {
    (a.r - b.r).abs() < 0.004 && (a.g - b.g).abs() < 0.004 && (a.b - b.b).abs() < 0.004
}

fn hex_upper(c: Rgba) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8
    )
}

fn row_colours(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    current: Rgba,
) -> f32 {
    let ts = st(15.5, Weight::Semibold, p.ink);
    let ds = st(13.0, Weight::Regular, p.sub);
    let tlh = line_height(&ts);
    let dlh = line_height(&ds);
    let desc = "Colour behind the notch and its panels.";
    let total_w = 8.0 * SWATCH_D + 7.0 * SWATCH_GAP;
    let lbl_w = 228.0;
    let inner = cw - ROW_PAD * 2.0;
    let same_row = inner >= lbl_w + 24.0 + total_w;
    let text_w = if same_row { lbl_w } else { inner.max(120.0) };
    let lines = wrap_lines(desc, &ds, text_w);
    let text_h = tlh + 2.0 + dlh * lines.len() as f32;
    let (cols, rows) = if same_row {
        (8usize, 1usize)
    } else {
        let c = (((inner + SWATCH_GAP) / (SWATCH_D + SWATCH_GAP)).floor() as usize).clamp(1, 8);
        (c, 8usize.div_ceil(c))
    };
    let grid_h = rows as f32 * SWATCH_D + (rows.saturating_sub(1)) as f32 * SWATCH_GAP;
    let h = if same_row {
        (text_h.max(SWATCH_D) + ROW_VPAD * 2.0).max(72.0)
    } else {
        ROW_VPAD + text_h + 16.0 + grid_h + ROW_VPAD
    };
    let tx = x0 + ROW_PAD;
    let ty = if same_row {
        y + (h - text_h) * 0.5
    } else {
        y + ROW_VPAD
    };
    push_text(
        ctx,
        &mut buf.nodes,
        Rect::new(tx, ty, text_w, tlh),
        "Notch background",
        ts,
    );
    for (i, line) in lines.iter().enumerate() {
        push_text(
            ctx,
            &mut buf.nodes,
            Rect::new(tx, ty + tlh + 2.0 + i as f32 * dlh, text_w, dlh),
            line,
            ds.clone(),
        );
    }
    let sx0 = if same_row {
        x0 + cw - ROW_PAD - total_w
    } else {
        tx
    };
    let sy0 = if same_row {
        y + (h - SWATCH_D) * 0.5
    } else {
        ty + text_h + 16.0
    };
    for i in 0..8usize {
        let cx = sx0 + (i % cols) as f32 * (SWATCH_D + SWATCH_GAP);
        let cy = sy0 + (i / cols) as f32 * (SWATCH_D + SWATCH_GAP);
        let sw = Rect::new(cx, cy, SWATCH_D, SWATCH_D);
        if swatch_matches(NOTCH_SWATCHES[i], current) {
            push_rr(
                ctx,
                &mut buf.nodes,
                Rect::new(cx - 4.5, cy - 4.5, SWATCH_D + 9.0, SWATCH_D + 9.0),
                SWATCH_D * 0.5 + 4.5,
                p.accent,
            );
            push_rr(
                ctx,
                &mut buf.nodes,
                Rect::new(cx - 2.0, cy - 2.0, SWATCH_D + 4.0, SWATCH_D + 4.0),
                SWATCH_D * 0.5 + 2.0,
                p.card,
            );
        }
        push_rr(ctx, &mut buf.nodes, sw, SWATCH_D * 0.5, NOTCH_SWATCHES[i]);
        push_stroke(
            ctx,
            &mut buf.nodes,
            Rect::new(sw.x + 0.5, sw.y + 0.5, sw.w - 1.0, sw.h - 1.0),
            SWATCH_D * 0.5 - 0.5,
            p.swatch_ring,
            1.0,
        );
        push_hit(
            ctx,
            &mut buf.hits,
            Rect::new(cx - 3.0, cy - 3.0, SWATCH_D + 6.0, SWATCH_D + 6.0),
            Action::NotchColor(i),
        );
    }
    h
}

fn row_current_colour(
    p: &Palette,
    ctx: &Ctx,
    buf: &mut Block,
    x0: f32,
    cw: f32,
    y: f32,
    current: Rgba,
) -> f32 {
    let h = 54.0;
    let ls = st(15.5, Weight::Semibold, p.ink);
    let lh = line_height(&ls);
    push_text_cy(
        ctx,
        &mut buf.nodes,
        x0 + ROW_PAD,
        y + h * 0.5,
        200.0,
        "Current colour",
        ls.clone(),
    );
    let hex = hex_upper(current);
    let name = NOTCH_SWATCHES
        .iter()
        .position(|c| swatch_matches(*c, current))
        .map(|i| NOTCH_SWATCH_NAMES[i])
        .unwrap_or("Custom");
    let hs = st(13.0, Weight::Regular, p.sub);
    let ns = st(15.0, Weight::Regular, p.val);
    let rx = x0 + cw - ROW_PAD;
    let hw = measure(&hex, &hs);
    push_text_right(ctx, &mut buf.nodes, rx, y + h * 0.5, &hex, hs);
    let nw = measure(name, &ns);
    let nx = rx - hw - 12.0 - nw;
    push_text_right(ctx, &mut buf.nodes, rx - hw - 12.0, y + h * 0.5, name, ns);
    let dot = Rect::new(nx - 12.0 - 20.0, y + (h - 20.0) * 0.5, 20.0, 20.0);
    push_rr(ctx, &mut buf.nodes, dot, 10.0, current);
    push_stroke(
        ctx,
        &mut buf.nodes,
        Rect::new(dot.x + 0.5, dot.y + 0.5, dot.w - 1.0, dot.h - 1.0),
        9.5,
        p.swatch_ring,
        1.0,
    );
    let _ = lh;
    h
}

fn page_appearance(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    // Notch background swatches + current colour.
    {
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Notch background");
        let mut card = Card::new(x0, cw, *y);
        let current = model.notch_bg;
        card.custom(p, ctx, move |p, ctx, buf, x0, cw, y| {
            row_colours(p, ctx, buf, x0, cw, y, current)
        });
        card.custom(p, ctx, move |p, ctx, buf, x0, cw, y| {
            row_current_colour(p, ctx, buf, x0, cw, y, current)
        });
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Theme row.
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Theme");
        let mut card = Card::new(x0, cw, *y);
        card.value_row(
            p,
            ctx,
            "Theme",
            "Arc matches the Windows light or dark setting automatically.",
            "Follows Windows",
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Live preview.
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Preview");
        let top = *y;
        let pad = 14.0;
        let stage_h = 152.0;
        let card_h = stage_h + pad * 2.0;
        push_rr(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, top, cw, card_h),
            CARD_R,
            p.card,
        );
        push_stroke(
            ctx,
            &mut blk.nodes,
            Rect::new(x0 + 0.5, top + 0.5, cw - 1.0, card_h - 1.0),
            CARD_R - 0.5,
            p.card_line,
            1.0,
        );
        let stage = Rect::new(x0 + pad, top + pad, cw - pad * 2.0, stage_h);
        let mut kids: Vec<Node> = Vec::new();
        push_grad(
            ctx,
            &mut kids,
            stage,
            14.0,
            FRAC_PI_4,
            vec![p.wall_a, p.wall_b],
        );
        push_grad(
            ctx,
            &mut kids,
            Rect::new(stage.x - 30.0, stage.y - 70.0, 250.0, 210.0),
            100.0,
            FRAC_PI_2,
            vec![p.glow_a, fade_rgba(p.glow_a, 0.0)],
        );
        push_grad(
            ctx,
            &mut kids,
            Rect::new(stage.max_x() - 190.0, stage.y - 60.0, 230.0, 190.0),
            100.0,
            FRAC_PI_2,
            vec![p.glow_b, fade_rgba(p.glow_b, 0.0)],
        );
        let bg = model.notch_bg;
        let cx = stage.x + stage.w * 0.5;
        // Collapsed pill.
        let pill = Rect::new(cx - 78.0, stage.y + 14.0, 156.0, 34.0);
        push_rr(ctx, &mut kids, pill, 17.0, bg);
        push_stroke(
            ctx,
            &mut kids,
            Rect::new(pill.x + 0.5, pill.y + 0.5, pill.w - 1.0, pill.h - 1.0),
            16.5,
            Rgba::rgba(1.0, 1.0, 1.0, 0.10),
            1.0,
        );
        push_rr(
            ctx,
            &mut kids,
            Rect::new(pill.x + 15.0, pill.y + (pill.h - 9.0) * 0.5, 9.0, 9.0),
            4.5,
            p.accent,
        );
        let ds = st(13.0, Weight::Semibold, Rgba::rgba(1.0, 1.0, 1.0, 0.88));
        push_text(
            ctx,
            &mut kids,
            Rect::new(
                pill.x + 30.0,
                pill.y + (pill.h - line_height(&ds)) * 0.5,
                80.0,
                line_height(&ds),
            ),
            "Arc",
            ds,
        );
        // Expanded island.
        let iw = (stage.w - 48.0).min(392.0).max(220.0);
        let ih = 84.0;
        let isl = Rect::new(cx - iw * 0.5, stage.y + 60.0, iw, ih);
        push_rr(
            ctx,
            &mut kids,
            Rect::new(isl.x, isl.y + 3.0, isl.w, isl.h),
            22.0,
            Rgba::rgba(0.0, 0.0, 0.0, 0.25),
        );
        push_rr(ctx, &mut kids, isl, 22.0, bg);
        push_stroke(
            ctx,
            &mut kids,
            Rect::new(isl.x + 0.5, isl.y + 0.5, isl.w - 1.0, isl.h - 1.0),
            21.5,
            Rgba::rgba(1.0, 1.0, 1.0, 0.10),
            1.0,
        );
        let cover = Rect::new(isl.x + 15.0, isl.y + 15.0, 54.0, 54.0);
        push_grad(
            ctx,
            &mut kids,
            cover,
            12.0,
            FRAC_PI_4,
            vec![rgb(124.0, 110.0, 255.0), rgb(255.0, 120.0, 96.0)],
        );
        let t1 = st(14.5, Weight::Semibold, Rgba::rgba(1.0, 1.0, 1.0, 0.96));
        let t2 = st(12.0, Weight::Regular, Rgba::rgba(1.0, 1.0, 1.0, 0.56));
        let tx = cover.max_x() + 12.0;
        let tw = (isl.max_x() - tx - 16.0).max(40.0);
        let l1 = line_height(&t1);
        let l2 = line_height(&t2);
        push_text(
            ctx,
            &mut kids,
            Rect::new(tx, isl.y + 17.0, tw, l1),
            "Late Night Drive",
            t1,
        );
        push_text(
            ctx,
            &mut kids,
            Rect::new(tx, isl.y + 17.0 + l1 + 1.0, tw, l2),
            "Example Artist",
            t2,
        );
        let viz_on = model.knob_t[5] >= 0.5;
        let bar_w = (isl.max_x() - 16.0 - tx - 56.0).max(40.0);
        let bar = Rect::new(tx, isl.y + 60.0, bar_w, 4.0);
        push_rr(ctx, &mut kids, bar, 2.0, Rgba::rgba(1.0, 1.0, 1.0, 0.16));
        let pw = (bar_w * 0.42).max(8.0);
        push_rr(
            ctx,
            &mut kids,
            Rect::new(bar.x, bar.y, pw, 4.0),
            2.0,
            p.accent,
        );
        push_rr(
            ctx,
            &mut kids,
            Rect::new(bar.x + pw - 4.0, bar.y - 2.0, 8.0, 8.0),
            4.0,
            Rgba::WHITE,
        );
        let bars = [7.0_f32, 13.0, 19.0, 11.0, 6.0];
        let bc = if viz_on {
            p.accent
        } else {
            Rgba::rgba(1.0, 1.0, 1.0, 0.22)
        };
        let vx0 = isl.max_x() - 15.0 - 32.0;
        let base = bar.y + 2.0;
        for (k, bh) in bars.iter().enumerate() {
            let bx = vx0 + k as f32 * 7.0;
            push_rr(ctx, &mut kids, Rect::new(bx, base - *bh, 4.0, *bh), 2.0, bc);
        }
        push_clip(ctx, &mut blk.nodes, stage, kids);
        *y = top + card_h + CARD_GAP;
        blocks.push(blk);
    }
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "The collapsed pill and the expanded island, drawn in your current notch background.",
    );
}

fn page_media(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    {
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Media");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Audio visualizer",
            "Draw live spectrum bars in the notch while music plays.",
            model.knob_t[5],
            Action::VizToggle,
        );
        card.toggle(
            p,
            ctx,
            "Accent progress bar",
            "Tint the playback progress bar with the track's accent colour.",
            model.knob_t[2],
            Action::AccentProgressToggle,
        );
        card.toggle(
            p,
            ctx,
            "Ambient light",
            "Let the Media tab wash drift with the cover art.",
            model.knob_t[6],
            Action::AmbientToggle,
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Compact pill preview.
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Preview");
        let top = *y;
        let pad = 14.0;
        let stage_h = 88.0;
        let card_h = stage_h + pad * 2.0;
        push_rr(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, top, cw, card_h),
            CARD_R,
            p.card,
        );
        push_stroke(
            ctx,
            &mut blk.nodes,
            Rect::new(x0 + 0.5, top + 0.5, cw - 1.0, card_h - 1.0),
            CARD_R - 0.5,
            p.card_line,
            1.0,
        );
        let stage = Rect::new(x0 + pad, top + pad, cw - pad * 2.0, stage_h);
        let mut kids: Vec<Node> = Vec::new();
        push_grad(
            ctx,
            &mut kids,
            stage,
            14.0,
            FRAC_PI_4,
            vec![p.wall_a, p.wall_b],
        );
        push_grad(
            ctx,
            &mut kids,
            Rect::new(stage.x - 20.0, stage.y - 50.0, 230.0, 150.0),
            90.0,
            FRAC_PI_2,
            vec![p.glow_a, fade_rgba(p.glow_a, 0.0)],
        );
        let cx = stage.x + stage.w * 0.5;
        let cy = stage.y + stage.h * 0.5;
        let pill = Rect::new(cx - 86.0, cy - 19.0, 172.0, 38.0);
        push_rr(ctx, &mut kids, pill, 19.0, model.notch_bg);
        push_stroke(
            ctx,
            &mut kids,
            Rect::new(pill.x + 0.5, pill.y + 0.5, pill.w - 1.0, pill.h - 1.0),
            18.5,
            Rgba::rgba(1.0, 1.0, 1.0, 0.10),
            1.0,
        );
        let viz_on = model.knob_t[5] >= 0.5;
        let bars = [8.0_f32, 14.0, 20.0, 13.0, 17.0, 9.0, 6.0];
        let bc = if viz_on {
            rgb(108.0, 158.0, 255.0)
        } else {
            Rgba::rgba(1.0, 1.0, 1.0, 0.22)
        };
        let vx0 = cx - 29.0;
        let base = cy + 10.0;
        for (k, bh) in bars.iter().enumerate() {
            let bx = vx0 + k as f32 * 9.0;
            push_rr(ctx, &mut kids, Rect::new(bx, base - *bh, 4.0, *bh), 2.0, bc);
        }
        push_clip(ctx, &mut blk.nodes, stage, kids);
        *y = top + card_h + CARD_GAP;
        blocks.push(blk);
    }
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "The compact pill shows the spectrum while music plays; the Media tab wash drifts with the cover.",
    );
}

fn page_voice(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    // Speech
    {
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Speech");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Speak answers aloud",
            "Read replies out loud with a local voice.",
            model.knob_t[4],
            Action::TtsToggle,
        );
        let speed = tts_speed_snapped(model.tts_speed as f64);
        let value = format!("{speed:.1}×");
        card.stepper(
            p,
            ctx,
            "Voice speed",
            "How fast the voice reads.",
            &value,
            speed > TTS_SPEED_MIN + 1e-3,
            speed < TTS_SPEED_MAX - 1e-3,
            Action::TtsSpeedDown,
            Action::TtsSpeedUp,
        );
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Voices
    {
        *y += GROUP_TOP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Voices");
        let mut card = Card::new(x0, cw, *y);
        for v in &model.voices {
            let equipped = model.tts_equipped.as_deref() == Some(v.id.as_str());
            let hover = model.hover.as_ref();
            let hover_t = model.hover_t;
            card.custom(p, ctx, |p, ctx, buf, x0, cw, y| {
                row_voice(p, ctx, buf, x0, cw, y, v, equipped, hover, hover_t)
            });
        }
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "Voices download once from huggingface.co/mesmertech/mesm-tts into %APPDATA%\\Arc\\voices and run on this device. Removing the equipped voice switches answers back to text-only.",
    );
}

fn page_pets(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    // Pet
    {
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Pet");
        let mut card = Card::new(x0, cw, *y);
        card.toggle(
            p,
            ctx,
            "Arc's pet",
            "Show a companion in the collapsed pill when Arc is idle.",
            model.knob_t[0],
            Action::PetToggle,
        );
        if model.pet_on && model.pet_count > 0 {
            let name = model.equipped.clone().unwrap_or_else(|| "None".to_string());
            card.value_row(p, ctx, "Equipped", "", &name);
            let pct = format!("{:.0}%", model.pet_scale * 100.0);
            card.stepper(
                p,
                ctx,
                "Size",
                "How large the pet draws inside the notch.",
                &pct,
                model.pet_scale > SCALE_MIN + 1e-3,
                model.pet_scale < SCALE_MAX - 1e-3,
                Action::PetScaleDown,
                Action::PetScaleUp,
            );
        }
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    // Gallery
    {
        *y += GROUP_TOP;
        let mut head = Block::new();
        *y = group_title(p, ctx, &mut head.nodes, x0, *y, "Gallery");
        blocks.push(head);
        match &model.gallery {
            None => push_caption(p, ctx, blocks, y, x0, cw, "Loading gallery…"),
            Some(g) => {
                if g.tiles.is_empty() {
                    let msg = if g.loading {
                        "Loading gallery…"
                    } else {
                        "Gallery unreachable — check your connection"
                    };
                    push_caption(p, ctx, blocks, y, x0, cw, msg);
                } else {
                    let cols = grid_cols(cw);
                    let tw = if cols == 2 { (cw - GRID_GAP) * 0.5 } else { cw };
                    let rows = g.tiles.len().div_ceil(cols);
                    for row in 0..rows {
                        let mut blk = Block::new();
                        for col in 0..cols {
                            let idx = row * cols + col;
                            let Some(tile) = g.tiles.get(idx) else {
                                continue;
                            };
                            let tr = Rect::new(x0 + col as f32 * (tw + GRID_GAP), *y, tw, TILE_H);
                            let equipped = tile.slug == g.equipped;
                            let _ = tile_node(p, ctx, &mut blk.nodes, tr, tile, equipped);
                            // Body hit first; the remove × pushed after wins.
                            if !tile.busy {
                                let act = if tile.installed {
                                    Action::Equip(tile.slug.clone())
                                } else {
                                    Action::Install(tile.slug.clone())
                                };
                                push_hit(ctx, &mut blk.hits, tr, act);
                            }
                            if tile.installed && !tile.busy {
                                let rm = Rect::new(
                                    tr.max_x() - 10.0 - 26.0,
                                    tr.y + (TILE_H - 26.0) * 0.5,
                                    26.0,
                                    26.0,
                                );
                                push_rr(ctx, &mut blk.nodes, rm, 13.0, p.btn);
                                push_stroke(
                                    ctx,
                                    &mut blk.nodes,
                                    Rect::new(rm.x + 0.5, rm.y + 0.5, rm.w - 1.0, rm.h - 1.0),
                                    12.5,
                                    p.btn_line,
                                    1.0,
                                );
                                push_glyph(
                                    ctx,
                                    &mut blk.nodes,
                                    Rect::new(rm.x + 6.5, rm.y + 6.5, 13.0, 13.0),
                                    "x",
                                    p.sub,
                                );
                                push_hit(ctx, &mut blk.hits, rm, Action::Remove(tile.slug.clone()));
                            }
                        }
                        *y += TILE_H + GRID_GAP;
                        blocks.push(blk);
                    }
                    *y += CARD_GAP - GRID_GAP;
                }
            }
        }
    }
}

fn page_about(p: &Palette, ctx: &Ctx, x0: f32, cw: f32, y: &mut f32, blocks: &mut Vec<Block>) {
    // Hero card.
    {
        let top = *y;
        let h = 246.0;
        let mut blk = Block::new();
        push_rr(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, top, cw, h),
            CARD_R,
            p.card,
        );
        push_stroke(
            ctx,
            &mut blk.nodes,
            Rect::new(x0 + 0.5, top + 0.5, cw - 1.0, h - 1.0),
            CARD_R - 0.5,
            p.card_line,
            1.0,
        );
        let cx = x0 + cw * 0.5;
        let tile = Rect::new(cx - 42.0, top + 24.0, 84.0, 84.0);
        push_rr(ctx, &mut blk.nodes, tile, 22.0, rgb(11.0, 11.0, 14.0));
        push_stroke(
            ctx,
            &mut blk.nodes,
            Rect::new(tile.x + 0.5, tile.y + 0.5, tile.w - 1.0, tile.h - 1.0),
            21.5,
            Rgba::rgba(1.0, 1.0, 1.0, 0.10),
            1.0,
        );
        push_image(
            ctx,
            &mut blk.nodes,
            Rect::new(tile.x + 8.0, tile.y + 8.0, 68.0, 68.0),
            arc_icon(),
            0.0,
            1.0,
        );
        let mut ty = tile.max_y() + 12.0;
        let name_s = center(st(24.0, Weight::Bold, p.ink));
        let nlh = line_height(&name_s);
        push_text(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, ty, cw, nlh),
            "Arc",
            name_s,
        );
        ty += nlh + 2.0;
        let v_s = center(st(13.0, Weight::Regular, p.sub));
        let vlh = line_height(&v_s);
        push_text(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, ty, cw, vlh),
            &format!("Version {}", env!("CARGO_PKG_VERSION")),
            v_s,
        );
        ty += vlh + 2.0;
        let tag_s = center(st(12.5, Weight::Regular, p.sub));
        let tlh = line_height(&tag_s);
        push_text(
            ctx,
            &mut blk.nodes,
            Rect::new(x0, ty, cw, tlh),
            "A dynamic-island-style overlay for Windows.",
            tag_s,
        );
        ty += tlh + 12.0;
        let chip_s = st(10.0, Weight::Semibold, p.accent);
        let chip_txt = "LOCAL BUILD";
        let cw_txt = measure(chip_txt, &chip_s);
        let chip = Rect::new(cx - (cw_txt + 20.0) * 0.5, ty, cw_txt + 20.0, 20.0);
        push_rr(ctx, &mut blk.nodes, chip, 6.0, p.chip);
        let clh = line_height(&chip_s);
        push_text(
            ctx,
            &mut blk.nodes,
            Rect::new(chip.x, chip.y + (chip.h - clh) * 0.5, chip.w, clh),
            chip_txt,
            center(chip_s),
        );
        *y = top + h + CARD_GAP;
        blocks.push(blk);
    }
    // Details.
    {
        *y += GROUP_TOP - CARD_GAP;
        let mut blk = Block::new();
        *y = group_title(p, ctx, &mut blk.nodes, x0, *y, "Details");
        let mut card = Card::new(x0, cw, *y);
        card.value_row(p, ctx, "Version", "", env!("CARGO_PKG_VERSION"));
        card.value_row(p, ctx, "License", "", "GPL-3.0-or-later");
        card.value_row(p, ctx, "Speech", "", "mesm-tts · misaki-rs · ONNX Runtime");
        *y = card.y + CARD_GAP;
        blocks.push(block_with_card(blk, card, p, ctx));
    }
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "A dynamic-island-style overlay for Windows. Voice models by mesmer.tools, built on Kokoro-82M, Paradee-8M v1.1 and Phonon-31m-en (Apache-2.0).",
    );
}

fn page_search(
    p: &Palette,
    ctx: &Ctx,
    x0: f32,
    cw: f32,
    y: &mut f32,
    model: &Model,
    blocks: &mut Vec<Block>,
) {
    let results = search_results(&model.search);
    if results.is_empty() {
        let mut blk = Block::new();
        let s = st(15.0, Weight::Regular, p.sub);
        let lh = line_height(&s);
        push_text(
            ctx,
            &mut blk.nodes,
            Rect::new(x0 + 2.0, *y, cw - 4.0, lh),
            "No settings match.",
            s,
        );
        *y += lh + CAP_GAP;
        blocks.push(blk);
        return;
    }
    let blk = Block::new();
    let mut card = Card::new(x0, cw, *y);
    for (sec, label) in results {
        card.custom(p, ctx, move |p, ctx, buf, x0, cw, y| {
            let h = 46.0;
            let ls = st(15.0, Weight::Regular, p.ink);
            let rs = st(13.0, Weight::Regular, p.sub);
            push_text_cy(
                ctx,
                &mut buf.nodes,
                x0 + ROW_PAD,
                y + h * 0.5,
                cw - ROW_PAD * 2.0 - 150.0,
                label,
                ls,
            );
            push_text_right(
                ctx,
                &mut buf.nodes,
                x0 + cw - ROW_PAD,
                y + h * 0.5,
                SECTIONS[sec],
                rs,
            );
            push_hit(
                ctx,
                &mut buf.hits,
                Rect::new(x0, y, cw, h),
                Action::SearchHit(sec),
            );
            h
        });
    }
    *y = card.y + CARD_GAP;
    blocks.push(block_with_card(blk, card, p, ctx));
    push_caption(
        p,
        ctx,
        blocks,
        y,
        x0,
        cw,
        "Pick a result to jump to that page.",
    );
}

// ---- sheet ----

/// Lay out the whole window for one paint: backgrounds, sidebar, header,
/// the clipped scrolling pane and the scrollbar.
pub fn sheet(fw: f32, fh: f32, model: &Model) -> Sheet {
    let p = Palette::of(model.light);
    let chrome = Ctx::chrome(fw, fh);
    let mut nodes: Vec<Node> = Vec::new();
    let mut hits: Vec<(Rect, Action)> = Vec::new();

    // Base fills: outer, sidebar, pane, hairline divider.
    nodes.push(Node::RoundRect {
        rect: Rect::new(0.0, 0.0, fw, fh),
        radii: CornerRadii::uniform(0.0),
        fill: p.outer,
    });
    nodes.push(Node::RoundRect {
        rect: Rect::new(0.0, 0.0, SIDEBAR_W, fh),
        radii: CornerRadii::uniform(0.0),
        fill: p.sidebar,
    });
    nodes.push(Node::RoundRect {
        rect: Rect::new(SIDEBAR_W, 0.0, (fw - SIDEBAR_W).max(0.0), fh),
        radii: CornerRadii::uniform(0.0),
        fill: p.pane,
    });
    nodes.push(Node::RoundRect {
        rect: Rect::new(SIDEBAR_W - 1.0, 0.0, 1.0, fh),
        radii: CornerRadii::uniform(0.0),
        fill: p.side_line,
    });

    // Sidebar.
    let side = sidebar_nodes(&p, &chrome, fw, fh, model);
    nodes.extend(side.nodes);
    hits.extend(side.hits);

    // Header.
    let searching = !model.search.trim().is_empty();
    let x0 = SIDEBAR_W + PAD_L;
    let cw = (fw - SIDEBAR_W - PAD_L - PAD_R).max(120.0);
    let (title, subtitle) = if searching {
        let n = search_results(&model.search).len();
        let sub = if n == 1 {
            "1 setting found.".to_string()
        } else {
            format!("{n} settings found.")
        };
        ("Search".to_string(), sub)
    } else {
        let i = model.section.min(SECTIONS.len() - 1);
        (SECTIONS[i].to_string(), SECTION_SUBS[i].to_string())
    };
    push_text(
        &chrome,
        &mut nodes,
        Rect::new(x0, TITLE_Y, cw, TITLE_LH),
        &title,
        st(TITLE_SIZE, Weight::Bold, p.ink),
    );
    push_text(
        &chrome,
        &mut nodes,
        Rect::new(x0, TITLE_Y + TITLE_LH + SUB_GAP, cw, SUB_LH),
        &subtitle,
        st(SUB_SIZE, Weight::Regular, p.sub),
    );

    // Content pane: everything in the document flows from CONTENT_TOP and is
    // clipped at CLIP_TOP so scrolled rows slide under the header, never over.
    let clip_rect = Rect::new(
        SIDEBAR_W,
        CLIP_TOP,
        (fw - SIDEBAR_W).max(0.0),
        (fh - CLIP_TOP).max(0.0),
    );
    let ctx = Ctx {
        clip: clip_rect,
        scroll: model.scroll,
    };
    let mut y = CONTENT_TOP;
    let mut blocks: Vec<Block> = Vec::new();
    if searching {
        page_search(&p, &ctx, x0, cw, &mut y, model, &mut blocks);
    } else {
        match model.section.min(SECTIONS.len() - 1) {
            0 => page_general(&p, &ctx, x0, cw, &mut y, model, &mut blocks),
            1 => page_appearance(&p, &ctx, x0, cw, &mut y, model, &mut blocks),
            2 => page_media(&p, &ctx, x0, cw, &mut y, model, &mut blocks),
            3 => page_voice(&p, &ctx, x0, cw, &mut y, model, &mut blocks),
            4 => page_pets(&p, &ctx, x0, cw, &mut y, model, &mut blocks),
            _ => page_about(&p, &ctx, x0, cw, &mut y, &mut blocks),
        }
    }
    let content_h = y + BOTTOM_PAD;

    // Staggered rise + fade of the blocks on a tab switch.
    let t = model.tab_t.clamp(0.0, 1.0);
    let mut content: Vec<Node> = Vec::new();
    for (block_i, mut blk) in blocks.into_iter().enumerate() {
        let start = (block_i as f32 * 0.04).min(0.40);
        let pp = ((t - start) / 0.60).clamp(0.0, 1.0);
        if pp <= 0.0 {
            continue;
        }
        let k = 1.0 - (1.0 - pp).powi(3);
        let dy = (1.0 - k) * 12.0;
        for n in &mut blk.nodes {
            if dy.abs() > 0.01 {
                n.translate(0.0, dy);
            }
            if k < 0.999 {
                fade_node(n, k);
            }
        }
        for (hr, act) in blk.hits {
            hits.push((Rect::new(hr.x, hr.y + dy, hr.w, hr.h), act));
        }
        content.extend(blk.nodes);
    }
    if !content.is_empty() {
        nodes.push(Node::Clip {
            rect: clip_rect,
            children: content,
        });
    }

    // Overlay scrollbar, only when the pane overflows.
    let max_scroll = (content_h - fh).max(0.0);
    if max_scroll > 0.5 && fh > CLIP_TOP + 24.0 {
        let track_y = CLIP_TOP + 6.0;
        let track_h = (fh - track_y - 10.0).max(8.0);
        let thumb_h = (track_h * (fh / content_h)).clamp(SCROLLBAR_MIN_THUMB, track_h);
        let frac = (model.scroll / max_scroll).clamp(0.0, 1.0);
        let thumb_y = track_y + (track_h - thumb_h) * frac;
        nodes.push(Node::RoundRect {
            rect: Rect::new(fw - SCROLLBAR_RIGHT, thumb_y, SCROLLBAR_W, thumb_h),
            radii: CornerRadii::uniform(SCROLLBAR_W * 0.5),
            fill: p.scroll,
        });
    }

    // Crisp 1px window outline on top of everything.
    nodes.push(Node::RoundRectStroke {
        rect: Rect::new(0.5, 0.5, (fw - 1.0).max(0.0), (fh - 1.0).max(0.0)),
        radii: CornerRadii::uniform(0.0),
        color: p.side_line,
        thickness: 1.0,
    });

    Sheet {
        nodes,
        hits,
        content_h,
    }
}

/// The window's scene for one paint.
pub fn window_frame(fw: f32, fh: f32, model: &Model) -> Frame {
    let sh = sheet(fw, fh, model);
    let mut scene = Scene::new();
    for node in sh.nodes {
        scene.push(node);
    }
    Frame {
        size: (fw, fh),
        scene,
    }
}

/// Topmost hit at a logical-space point. Later hits sit on top (controls are
/// pushed after the row bodies they cover).
#[must_use]
pub fn window_hit(fw: f32, fh: f32, model: &Model, x: f32, y: f32) -> Option<Action> {
    sheet(fw, fh, model)
        .hits
        .iter()
        .rev()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, a)| a.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::glyphs;

    const GEN: usize = 0;
    const APP: usize = 1;
    const MEDIA: usize = 2;
    const VOICE: usize = 3;
    const PETS: usize = 4;
    const ABOUT_SEC: usize = 5;

    fn voice_tiles() -> Vec<VoiceTile> {
        vec![
            VoiceTile {
                id: "heart".into(),
                name: "Heart".into(),
                detail: "Warm · female".into(),
                installed: true,
                busy: false,
            },
            VoiceTile {
                id: "wren".into(),
                name: "Wren".into(),
                detail: "Bright · female".into(),
                installed: false,
                busy: false,
            },
            VoiceTile {
                id: "everly".into(),
                name: "Everly".into(),
                detail: "Soft · female".into(),
                installed: true,
                busy: false,
            },
            VoiceTile {
                id: "hadley".into(),
                name: "Hadley".into(),
                detail: "Calm · female".into(),
                installed: false,
                busy: true,
            },
        ]
    }

    fn ten_voices() -> Vec<VoiceTile> {
        let mut v = voice_tiles();
        for (k, (id, name)) in [
            ("bryony", "Bryony"),
            ("maeve", "Maeve"),
            ("miles", "Miles"),
            ("trevor", "Trevor"),
            ("edwin", "Edwin"),
            ("hugh", "Hugh"),
        ]
        .iter()
        .enumerate()
        {
            v.push(VoiceTile {
                id: (*id).into(),
                name: (*name).into(),
                detail: format!("Voice {}", k + 4),
                installed: false,
                busy: false,
            });
        }
        v
    }

    fn tile(slug: &str, name: &str, installed: bool) -> Tile {
        Tile {
            slug: slug.into(),
            name: name.into(),
            installed,
            thumb: None,
            busy: false,
            failed: false,
        }
    }

    fn gallery() -> GallerySnapshot {
        GallerySnapshot {
            loading: false,
            tiles: vec![
                tile("bongo", "Bongo", true),
                tile("mochi", "Mochi", false),
                tile("pip", "Pip", false),
                tile("nori", "Nori", false),
                tile("taro", "Taro", true),
                tile("yuzu", "Yuzu", false),
                tile("kumo", "Kumo", false),
                tile("sora", "Sora", false),
            ],
            equipped: "bongo".into(),
            version: 1,
        }
    }

    fn model() -> Model {
        Model {
            pet_on: true,
            pet_count: 1,
            equipped: Some("Bongo".into()),
            notch_bg: Rgba::rgb(0.0, 0.0, 0.0),
            knob_t: [1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0],
            pet_scale: 1.0,
            tts_speed: 1.0,
            tts_equipped: Some("heart".into()),
            voices: voice_tiles(),
            gallery: None,
            scroll: 0.0,
            section: GEN,
            search: String::new(),
            search_focus: false,
            caret: false,
            hover: None,
            hover_t: 0.0,
            tab_t: 1.0,
            light: false,
            focused: true,
        }
    }

    fn collect(nodes: &[Node], out: &mut Vec<(String, Rect, Rgba)>) {
        for n in nodes {
            match n {
                Node::Text { rect, text, style } => out.push((text.clone(), *rect, style.color)),
                Node::Group { children, .. } | Node::Clip { children, .. } => {
                    collect(children, out)
                }
                _ => {}
            }
        }
    }

    fn texts(nodes: &[Node]) -> Vec<(String, Rect, Rgba)> {
        let mut out = Vec::new();
        collect(nodes, &mut out);
        out
    }

    fn sheet_texts(sh: &Sheet) -> Vec<String> {
        texts(&sh.nodes).into_iter().map(|(t, _, _)| t).collect()
    }

    fn direct_texts(nodes: &[Node]) -> Vec<(String, Rect)> {
        nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { rect, text, .. } => Some((text.clone(), *rect)),
                _ => None,
            })
            .collect()
    }

    fn text_rect(sh: &Sheet, text: &str) -> Option<Rect> {
        texts(&sh.nodes)
            .into_iter()
            .find(|(t, _, _)| t == text)
            .map(|(_, r, _)| r)
    }

    fn hit_of(sh: &Sheet, act: &Action) -> Option<Rect> {
        sh.hits.iter().find(|(_, a)| a == act).map(|(r, _)| *r)
    }

    fn click(sh: &Sheet, text: &str) -> Option<Action> {
        let r = text_rect(sh, text)?;
        sh.hits
            .iter()
            .rev()
            .find(|(hr, _)| hr.contains(r.x + 4.0, r.y + r.h * 0.5))
            .map(|(_, a)| a.clone())
    }

    #[test]
    fn rail_lists_every_section_with_tile_and_hit() {
        let m = model();
        let sh = sheet(1000.0, 700.0, &m);
        assert_eq!(SECTIONS.len(), 6);
        let mut last_y = 0.0;
        for i in 0..SECTIONS.len() {
            let r = rail_rect(i);
            assert!(
                r.x >= 0.0 && r.max_x() < SIDEBAR_W,
                "rail row {i} inside sidebar"
            );
            assert!(r.y > last_y, "rail rows are stacked");
            last_y = r.max_y();
            let a = window_hit(1000.0, 700.0, &m, r.x + r.w * 0.5, r.y + r.h * 0.5);
            assert_eq!(a, Some(Action::Section(i)), "row {i} must be clickable");
            assert!(
                glyphs::find(SECTION_GLYPHS[i]).is_some(),
                "glyph for section {i} exists"
            );
            assert!(
                sh.nodes.iter().any(|n| matches!(
                    n,
                    Node::Glyph { name, color, .. } if *name == SECTION_GLYPHS[i] && color.a > 0.9
                )),
                "white glyph for section {i} is drawn"
            );
        }
        assert!(glyphs::find("search").is_some());
        // The About row sits below the separator.
        assert!(rail_rect(ABOUT).y - rail_rect(ABOUT - 1).max_y() > 10.0);
    }

    #[test]
    fn sidebar_has_brand_search_and_traffic_lights() {
        let m = model();
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Arc".to_string()));
        assert!(t.contains(&"Settings".to_string()));
        assert!(t.contains(&format!("Arc {} · local", env!("CARGO_PKG_VERSION"))));
        assert!(t.contains(&"Search".to_string()));
        let sr = search_rect();
        assert_eq!(
            window_hit(1000.0, 700.0, &m, sr.x + sr.w * 0.5, sr.y + sr.h * 0.5),
            Some(Action::SearchFocus)
        );
        assert_eq!(
            window_hit(1000.0, 700.0, &m, LIGHT_XS[0], LIGHTS_Y),
            Some(Action::WinClose)
        );
        assert_eq!(
            window_hit(1000.0, 700.0, &m, LIGHT_XS[1], LIGHTS_Y),
            Some(Action::WinMinimize)
        );
        assert_eq!(
            window_hit(1000.0, 700.0, &m, LIGHT_XS[2], LIGHTS_Y),
            Some(Action::WinMaximize)
        );
        // The app icon PNG is interned and drawn on its dark tile.
        assert!(sh.nodes.iter().any(|n| matches!(n, Node::Image { .. })));
    }

    #[test]
    fn search_box_shows_query_caret_and_clear_button() {
        let mut m = model();
        m.search = "clip".into();
        m.search_focus = true;
        m.caret = true;
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"clip".to_string()));
        let clear = hit_of(&sh, &Action::ClearSearch).expect("clear button while query non-empty");
        assert_eq!(
            window_hit(
                1000.0,
                700.0,
                &m,
                clear.x + clear.w * 0.5,
                clear.y + clear.h * 0.5
            ),
            Some(Action::ClearSearch)
        );
        // Clicking elsewhere in the field focuses it.
        let sr = search_rect();
        assert_eq!(
            window_hit(1000.0, 700.0, &m, sr.x + 60.0, sr.y + sr.h * 0.5),
            Some(Action::SearchFocus)
        );
    }

    #[test]
    fn titles_and_subtitles_follow_the_active_section() {
        for (i, name) in SECTIONS.iter().enumerate() {
            let mut m = model();
            m.section = i;
            let sh = sheet(1000.0, 700.0, &m);
            let header = direct_texts(&sh.nodes);
            let tt = header
                .iter()
                .find(|(t, r)| t == name && r.x >= SIDEBAR_W)
                .map(|(_, r)| *r)
                .expect("title present in the pane header");
            assert!(
                (tt.y - TITLE_Y).abs() < 0.01,
                "title of {name} is the header title"
            );
            assert!(sh
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == SECTION_SUBS[i])));
        }
    }

    #[test]
    fn light_and_dark_palettes_follow_model() {
        let dark = model();
        let light = Model {
            light: true,
            ..model()
        };
        let sd = sheet(1000.0, 700.0, &dark);
        let sl = sheet(1000.0, 700.0, &light);
        let bg = |sh: &Sheet| match &sh.nodes[0] {
            Node::RoundRect { fill, .. } => *fill,
            _ => panic!("first node is the outer fill"),
        };
        assert!(
            bg(&sl).r > 0.7 && bg(&sd).r < 0.1,
            "outer fill differs light vs dark"
        );
        let ink = |sh: &Sheet| {
            texts(&sh.nodes)
                .into_iter()
                .find(|(t, _, _)| t == "Start with Windows")
                .map(|(_, _, c)| c)
                .unwrap()
        };
        assert!(ink(&sl).r < 0.2, "light theme ink is dark");
        assert!(ink(&sd).r > 0.8, "dark theme ink is light");
        // Same content in both themes.
        for label in ["Start with Windows", "Dock mode", "Clipboard history"] {
            assert!(text_rect(&sl, label).is_some());
            assert!(text_rect(&sd, label).is_some());
        }
    }

    #[test]
    fn general_rows_are_clickable_toggles() {
        let m = model();
        let sh = sheet(1000.0, 700.0, &m);
        for (label, want) in [
            ("Start with Windows", Action::AutostartToggle),
            ("Dock mode", Action::DockFixedToggle),
            ("Clipboard history", Action::ClipToggle),
        ] {
            assert_eq!(click(&sh, label), Some(want), "row {label}");
        }
        assert!(sheet_texts(&sh)
            .iter()
            .any(|t| t.starts_with("Clipboard, accent progress")));
    }

    #[test]
    fn appearance_swatches_and_current_colour() {
        let mut m = model();
        m.section = APP;
        let sh = sheet(1000.0, 700.0, &m);
        for i in 0..NOTCH_SWATCHES.len() {
            let r = hit_of(&sh, &Action::NotchColor(i)).unwrap_or_else(|| panic!("swatch {i} hit"));
            assert_eq!(
                window_hit(1000.0, 700.0, &m, r.x + r.w * 0.5, r.y + r.h * 0.5),
                Some(Action::NotchColor(i))
            );
        }
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Notch background".to_string()));
        assert!(t.contains(&"Current colour".to_string()));
        assert!(t.contains(&"#000000".to_string()));
        assert!(t.contains(&"Pitch".to_string()));
        m.notch_bg = NOTCH_SWATCHES[4];
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Navy".to_string()));
        assert!(t.contains(&"#17243D".to_string()));
        m.notch_bg = Rgba::rgb(0.5, 0.25, 0.125);
        let sh = sheet(1000.0, 700.0, &m);
        assert!(sheet_texts(&sh).contains(&"Custom".to_string()));
    }

    #[test]
    fn appearance_has_theme_row_and_preview() {
        let mut m = model();
        m.section = APP;
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Theme".to_string()));
        assert!(t.contains(&"Follows Windows".to_string()));
        assert!(t.contains(&"Preview".to_string()));
        assert!(t.contains(&"Late Night Drive".to_string()));
        assert!(t.contains(&"Example Artist".to_string()));
        // The preview is clipped inside its stage (nested inside the pane clip).
        fn clip_holds(nodes: &[Node], want: &str) -> bool {
            nodes.iter().any(|n| match n {
                Node::Clip { children, .. } => {
                    children
                        .iter()
                        .any(|c| matches!(c, Node::Text { text, .. } if text == want))
                        || clip_holds(children, want)
                }
                Node::Group { children, .. } => clip_holds(children, want),
                _ => false,
            })
        }
        assert!(
            clip_holds(&sh.nodes, "Late Night Drive"),
            "preview stage clips its content"
        );
    }

    #[test]
    fn media_toggles_are_clickable() {
        let mut m = model();
        m.section = MEDIA;
        let sh = sheet(1000.0, 700.0, &m);
        for (label, want) in [
            ("Audio visualizer", Action::VizToggle),
            ("Accent progress bar", Action::AccentProgressToggle),
            ("Ambient light", Action::AmbientToggle),
        ] {
            assert_eq!(click(&sh, label), Some(want), "row {label}");
        }
        assert!(sheet_texts(&sh)
            .iter()
            .any(|t| t.starts_with("The compact pill shows")));
    }

    #[test]
    fn voice_section_offers_speech_controls_and_voice_rows() {
        let mut m = model();
        m.section = VOICE;
        let sh = sheet(1000.0, 700.0, &m);
        assert_eq!(click(&sh, "Speak answers aloud"), Some(Action::TtsToggle));
        assert!(hit_of(&sh, &Action::TtsSpeedDown).is_some());
        assert!(hit_of(&sh, &Action::TtsSpeedUp).is_some());
        assert!(sheet_texts(&sh).contains(&"1.0×".to_string()));
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Equipped".to_string()));
        assert!(t.contains(&"Download".to_string()));
        assert!(t.contains(&"Downloading…".to_string()));
        assert!(t.contains(&"Use".to_string()));
        // Download pill, down/up stepper, remove × and equip pills are hits.
        let dl = hit_of(&sh, &Action::VoiceInstall("wren".into())).expect("download pill");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, dl.x + dl.w * 0.5, dl.y + dl.h * 0.5),
            Some(Action::VoiceInstall("wren".into()))
        );
        let rm = hit_of(&sh, &Action::VoiceRemove("heart".into())).expect("remove button");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, rm.x + rm.w * 0.5, rm.y + rm.h * 0.5),
            Some(Action::VoiceRemove("heart".into()))
        );
        assert!(hit_of(&sh, &Action::VoiceEquip("everly".into())).is_some());
        // Busy voice has no controls.
        assert!(hit_of(&sh, &Action::VoiceInstall("hadley".into())).is_none());
        assert!(hit_of(&sh, &Action::VoiceEquip("hadley".into())).is_none());
        // Speech control is a real stepper hit.
        let down = hit_of(&sh, &Action::TtsSpeedDown).unwrap();
        assert_eq!(
            window_hit(
                1000.0,
                700.0,
                &m,
                down.x + down.w * 0.5,
                down.y + down.h * 0.5
            ),
            Some(Action::TtsSpeedDown)
        );
    }

    #[test]
    fn pets_page_has_toggle_size_and_gallery() {
        let mut m = model();
        m.section = PETS;
        m.gallery = Some(gallery());
        let sh = sheet(1000.0, 700.0, &m);
        assert_eq!(click(&sh, "Arc's pet"), Some(Action::PetToggle));
        assert_eq!(click(&sh, "Size"), None);
        let down = hit_of(&sh, &Action::PetScaleDown).expect("size down");
        let up = hit_of(&sh, &Action::PetScaleUp).expect("size up");
        assert!(down.x < up.x);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"100%".to_string()));
        assert!(t.contains(&"Bongo".to_string()));
        assert!(t.contains(&"Mochi".to_string()));
        assert!(t.contains(&"Equipped".to_string()));
        let body = hit_of(&sh, &Action::Equip("bongo".into())).expect("equip hit");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, body.x + 20.0, body.y + body.h * 0.5),
            Some(Action::Equip("bongo".into()))
        );
        let inst = hit_of(&sh, &Action::Install("mochi".into())).expect("install hit");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, inst.x + 20.0, inst.y + inst.h * 0.5),
            Some(Action::Install("mochi".into()))
        );
        let rm = hit_of(&sh, &Action::Remove("bongo".into())).expect("remove hit");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, rm.x + rm.w * 0.5, rm.y + rm.h * 0.5),
            Some(Action::Remove("bongo".into()))
        );
        // A pet with the toggle off hides the size row.
        m.pet_on = false;
        m.knob_t[0] = 0.0;
        let sh = sheet(1000.0, 700.0, &m);
        assert!(hit_of(&sh, &Action::PetScaleUp).is_none());
    }

    #[test]
    fn pets_gallery_loading_and_empty_states() {
        let mut m = model();
        m.section = PETS;
        let sh = sheet(1000.0, 700.0, &m);
        assert!(sheet_texts(&sh).contains(&"Loading gallery…".to_string()));
        m.gallery = Some(GallerySnapshot {
            loading: false,
            tiles: Vec::new(),
            equipped: String::new(),
            version: 2,
        });
        let sh = sheet(1000.0, 700.0, &m);
        assert!(sheet_texts(&sh)
            .iter()
            .any(|t| t.starts_with("Gallery unreachable")));
    }

    #[test]
    fn scrolling_content_is_clipped_and_culled_in_voice_and_pets() {
        let (fw, fh) = (1000.0, 600.0);
        for sec in [VOICE, PETS] {
            let mut m = model();
            m.section = sec;
            m.voices = ten_voices();
            m.gallery = Some(gallery());
            let s0 = sheet(fw, fh, &m);
            assert!(s0.content_h > fh, "section {sec} overflows the window");
            let clip = match s0.nodes.iter().find(|n| matches!(n, Node::Clip { .. })) {
                Some(Node::Clip { rect, children }) => (*rect, children.len()),
                _ => panic!("content pane is wrapped in a Clip"),
            };
            assert!(
                (clip.0.y - CLIP_TOP).abs() < 0.01,
                "clip starts below the header"
            );
            assert!(
                clip.0.y >= HDR_BOTTOM,
                "clip never covers title or subtitle"
            );
            assert!(clip.1 > 0);

            // Scrolling moves the content up by exactly the offset.
            let anchor = if sec == VOICE { "Voice speed" } else { "Size" };
            let y0 = text_rect(&s0, anchor).expect("anchor at top").y;
            m.scroll = 80.0;
            let s1 = sheet(fw, fh, &m);
            let y1 = text_rect(&s1, anchor)
                .expect("anchor still inside viewport")
                .y;
            assert!((y0 - y1 - 80.0).abs() < 0.01, "content scrolls by 80px");

            // At a deep scroll, rows sit above the clip line — inside the
            // clipped group, while the header title stays untouched.
            m.scroll = 150.0;
            let s2 = sheet(fw, fh, &m);
            let title = if sec == VOICE { "Voice" } else { "Pets" };
            let header = direct_texts(&s2.nodes);
            let tt = header
                .iter()
                .find(|(t, r)| t == title && r.x >= SIDEBAR_W)
                .map(|(_, r)| *r)
                .expect("header title is a direct node");
            assert!((tt.y - TITLE_Y).abs() < 0.01, "header does not scroll");
            // Only the header title and subtitle live at the top of the pane.
            let top_pane: Vec<&(String, Rect)> = header
                .iter()
                .filter(|(_, r)| r.x >= SIDEBAR_W && r.y < HDR_BOTTOM + 10.0)
                .collect();
            assert_eq!(
                top_pane.len(),
                2,
                "pane header has exactly title + subtitle above the clip"
            );
            let clipped_children = match s2.nodes.iter().find(|n| matches!(n, Node::Clip { .. })) {
                Some(Node::Clip { children, .. }) => children,
                _ => panic!("clip present"),
            };
            // Rows that scrolled fully above the viewport are culled instead of
            // lingering sticky; the ones left in the Clip still reach into it.
            let inside = texts(clipped_children);
            assert!(
                !inside.is_empty(),
                "viewport still shows rows at scroll 150"
            );
            assert!(
                inside
                    .iter()
                    .all(|(_, r, _)| r.max_y() > CLIP_TOP && r.y < fh),
                "every kept row intersects the clipped viewport"
            );
            // No content hit can be clicked outside the viewport.
            for (r, _) in &s2.hits {
                if r.x >= SIDEBAR_W - 0.01 {
                    assert!(r.y >= CLIP_TOP - 0.01, "content hit starts below clip line");
                    assert!(r.max_y() <= fh + 0.01, "content hit ends inside the window");
                }
            }
            // Anchor has scrolled out of the viewport and is culled.
            // The anchor either scrolled out of view (culled) or moved up by
            // the remaining 70px — never stayed parked in place.
            if let Some(r) = text_rect(&s2, anchor) {
                assert!((y1 - r.y - 70.0).abs() < 0.01, "anchor keeps scrolling");
                assert!(r.y >= CLIP_TOP - 0.01 || r.max_y() > CLIP_TOP);
            }
        }
    }

    #[test]
    fn scrollbar_appears_only_when_pane_overflows_and_travels() {
        let (fw, fh) = (1000.0, 600.0);
        let mut m = model();
        m.section = VOICE;
        m.voices = ten_voices();
        let sh = sheet(fw, fh, &m);
        assert!(sh.content_h > fh);
        let bar = |sh: &Sheet| {
            sh.nodes.iter().find_map(|n| match n {
                Node::RoundRect { rect, fill, .. }
                    if (rect.w - SCROLLBAR_W).abs() < 0.01
                        && (rect.x - (fw - SCROLLBAR_RIGHT)).abs() < 0.01 =>
                {
                    Some((*rect, *fill))
                }
                _ => None,
            })
        };
        let (r0, _) = bar(&sh).expect("scrollbar shown when overflowing");
        assert!(r0.h >= SCROLLBAR_MIN_THUMB - 0.01 && r0.h < fh);
        m.scroll = (sh.content_h - fh) * 0.85;
        let sh2 = sheet(fw, fh, &m);
        let (r1, _) = bar(&sh2).expect("scrollbar still shown");
        assert!(r1.y > r0.y + 5.0, "thumb travels with scroll");
        // A short page has no scrollbar.
        m.section = GEN;
        m.voices = voice_tiles();
        let sh3 = sheet(fw, 900.0, &m);
        assert!(bar(&sh3).is_none(), "no scrollbar when the pane fits");
    }

    #[test]
    fn searching_lists_matches_and_jumps_to_section() {
        let mut m = model();
        m.search = "clip".into();
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Search".to_string()));
        assert!(t.contains(&"1 setting found.".to_string()));
        assert!(t.contains(&"Clipboard history".to_string()));
        let hit = hit_of(&sh, &Action::SearchHit(GEN)).expect("result row");
        assert_eq!(
            window_hit(1000.0, 700.0, &m, hit.x + 30.0, hit.y + hit.h * 0.5),
            Some(Action::SearchHit(GEN))
        );
        // No match.
        m.search = "zzzz".into();
        let sh = sheet(1000.0, 700.0, &m);
        assert!(sheet_texts(&sh).contains(&"No settings match.".to_string()));
        assert!(hit_of(&sh, &Action::SearchHit(GEN)).is_none());
        // Searches hit entries on several pages; section names match too.
        m.search = "voice".into();
        let sh = sheet(1000.0, 700.0, &m);
        assert!(hit_of(&sh, &Action::SearchHit(VOICE)).is_some());
        assert!(sheet_texts(&sh).contains(&"Speak answers aloud".to_string()));
        assert!(sheet_texts(&sh).contains(&"Voice speed".to_string()));
    }

    #[test]
    fn tab_reveal_rises_and_fades_content_but_not_the_sidebar() {
        let mut m = model();
        let full = sheet(1000.0, 700.0, &m);
        let rest_y = text_rect(&full, "Clipboard history").unwrap().y;
        let side_y = text_rect(&full, "Appearance").unwrap().y;

        m.tab_t = 0.0;
        let zero = sheet(1000.0, 700.0, &m);
        assert!(
            text_rect(&zero, "Clipboard history").is_none(),
            "content hidden at t=0"
        );
        assert!(
            text_rect(&zero, "Appearance").is_some(),
            "sidebar stays visible"
        );
        assert!((text_rect(&zero, "Appearance").unwrap().y - side_y).abs() < 0.01);

        m.tab_t = 0.3;
        let mid = sheet(1000.0, 700.0, &m);
        let mid_t = texts(&mid.nodes)
            .into_iter()
            .find(|(t, _, _)| t == "Clipboard history")
            .expect("content revealed mid-spring");
        assert!(
            mid_t.1.y > rest_y,
            "block starts lower and rises into place"
        );
        assert!(mid_t.2.a < 0.999, "block fades in");
        assert!((text_rect(&mid, "Appearance").unwrap().y - side_y).abs() < 0.01);
    }

    #[test]
    fn about_page_reports_version_license_and_speech() {
        let mut m = model();
        m.section = ABOUT_SEC;
        let sh = sheet(1000.0, 700.0, &m);
        let t = sheet_texts(&sh);
        assert!(t.contains(&"Arc".to_string()));
        assert!(t.contains(&format!("Version {}", env!("CARGO_PKG_VERSION"))));
        assert!(t.contains(&"GPL-3.0-or-later".to_string()));
        assert!(t.contains(&"mesm-tts · misaki-rs · ONNX Runtime".to_string()));
        assert!(t.contains(&"LOCAL BUILD".to_string()));
        assert!(t
            .iter()
            .any(|x| x.starts_with("A dynamic-island-style overlay")));
        assert!(sh.nodes.iter().any(|n| matches!(n, Node::Image { .. })));
    }

    #[test]
    fn window_chrome_zones_hit_test_correctly() {
        let (fw, fh) = (1000.0, 700.0);
        // Resize borders and corners when not maximized.
        assert_eq!(nc_hit(fw, fh, 2.0, 300.0, false), NcZone::Left);
        assert_eq!(nc_hit(fw, fh, 998.0, 300.0, false), NcZone::Right);
        assert_eq!(nc_hit(fw, fh, 500.0, 2.0, false), NcZone::Top);
        assert_eq!(nc_hit(fw, fh, 500.0, 698.0, false), NcZone::Bottom);
        assert_eq!(nc_hit(fw, fh, 2.0, 2.0, false), NcZone::TopLeft);
        assert_eq!(nc_hit(fw, fh, 998.0, 2.0, false), NcZone::TopRight);
        assert_eq!(nc_hit(fw, fh, 2.0, 698.0, false), NcZone::BottomLeft);
        assert_eq!(nc_hit(fw, fh, 998.0, 698.0, false), NcZone::BottomRight);
        // Caption strips: sidebar top (lights excluded) and the pane header.
        assert_eq!(nc_hit(fw, fh, 130.0, 30.0, false), NcZone::Caption);
        assert_eq!(
            nc_hit(fw, fh, 130.0, 130.0, false),
            NcZone::Client,
            "search field is clickable"
        );
        assert_eq!(nc_hit(fw, fh, LIGHT_XS[0], LIGHTS_Y, false), NcZone::Client);
        assert_eq!(nc_hit(fw, fh, 500.0, 40.0, false), NcZone::Caption);
        assert_eq!(nc_hit(fw, fh, 500.0, 300.0, false), NcZone::Client);
        assert_eq!(
            nc_hit(fw, fh, 120.0, 250.0, false),
            NcZone::Client,
            "rail rows are clickable"
        );
        assert_eq!(
            nc_hit(fw, fh, 100.0, 680.0, false),
            NcZone::Client,
            "footer not a border"
        );
        // Maximized: no resize borders, caption strips still drag.
        assert_eq!(nc_hit(fw, fh, 2.0, 300.0, true), NcZone::Client);
        assert_eq!(nc_hit(fw, fh, 500.0, 2.0, true), NcZone::Caption);
        assert_eq!(nc_hit(fw, fh, 998.0, 300.0, true), NcZone::Client);
        assert_eq!(nc_hit(fw, fh, 500.0, 300.0, true), NcZone::Client);
    }

    #[test]
    fn saved_section_names_and_legacy_index_migrate() {
        assert_eq!(section_from_saved("General", 0.0), GEN);
        assert_eq!(section_from_saved("Appearance", 3.0), APP);
        assert_eq!(section_from_saved("Media", 0.0), MEDIA);
        assert_eq!(section_from_saved("Voice", 0.0), VOICE);
        assert_eq!(section_from_saved("Pets", 0.0), PETS);
        assert_eq!(section_from_saved("About", 0.0), ABOUT_SEC);
        assert_eq!(section_from_saved("Features", 0.0), GEN);
        // Old numeric order: Appearance, Features, Voice, Pets, About.
        assert_eq!(section_from_saved("", 0.0), APP);
        assert_eq!(section_from_saved("", 1.0), GEN);
        assert_eq!(section_from_saved("", 2.0), VOICE);
        assert_eq!(section_from_saved("", 3.0), PETS);
        assert_eq!(section_from_saved("", 4.0), ABOUT_SEC);
        assert_eq!(section_from_saved("", 99.0), GEN);
        assert_eq!(section_from_saved("nonsense", -1.0), APP);
    }

    #[test]
    fn tts_speed_snaps_inside_range() {
        assert_eq!(tts_speed_snapped(0.0), TTS_SPEED_MIN);
        assert_eq!(tts_speed_snapped(9.0), TTS_SPEED_MAX);
        assert!((tts_speed_snapped(1.04) - 1.0).abs() < 1e-9);
        assert!((tts_speed_snapped(1.06) - 1.1).abs() < 1e-9);
        assert!((tts_speed_snapped(1.66) - TTS_SPEED_MAX).abs() < 1e-9);
    }

    #[test]
    fn pet_scale_snaps_inside_range() {
        assert_eq!(scale_snapped(0.0), SCALE_MIN);
        assert_eq!(scale_snapped(5.0), SCALE_MAX);
        assert!((scale_snapped(0.94) - 0.9).abs() < 1e-9);
        assert!((scale_snapped(0.96) - 1.0).abs() < 1e-9);
        assert!((scale_snapped(1.3) - SCALE_MAX).abs() < 1e-9);
    }

    #[test]
    fn narrow_window_keeps_swatches_inside_the_card() {
        let mut m = model();
        m.section = APP;
        let sh = sheet(820.0, 600.0, &m);
        for i in 0..NOTCH_SWATCHES.len() {
            let r = hit_of(&sh, &Action::NotchColor(i)).unwrap_or_else(|| panic!("swatch {i} hit"));
            assert!(
                r.x >= SIDEBAR_W && r.max_x() <= 820.0 - 30.0,
                "swatch {i} inside pane"
            );
            assert!(r.y > CLIP_TOP, "swatch below header");
        }
    }

    #[test]
    fn window_frame_matches_sheet_size() {
        let m = model();
        let f = window_frame(1000.0, 700.0, &m);
        assert_eq!(f.size, (1000.0, 700.0));
        assert!(!f.scene.nodes.is_empty());
        assert!(sheet(1000.0, 700.0, &m).content_h > 0.0);
    }
}
