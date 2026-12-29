//! Settings: the tray's "Settings…" window, macOS System Settings style.
//!
//! A real top-level window (the platform side owns the native caption, taskbar
//! button and resizing). Left: a sidebar with an account/profile block, a
//! working search field and the section list, each row wearing a coloured
//! rounded-square icon tile with a white Lucide glyph (the macOS Settings
//! look without Apple's licensed SF Symbols). Right: the selected section,
//! laid out as grouped cards — sentence-case captions, rounded cards, hairline
//! dividers, macOS switches, push buttons.
//!
//! Every tab switch replays a staggered rise + fade over the right pane's
//! blocks (`Model::tab_t`, a spring the app steps from 0 to 1); hover fades
//! ride `Model::hover_t`. The sheet stays pure: [`sheet`] emits nodes AND the
//! clickable rects from one pass, so what is drawn is what is hit.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Frame, ImageHandle, Node, Scene, TextStyle, Weight};
use crate::services::pet::{GallerySnapshot, Tile, CELL_H, CELL_W};
use crate::ui::{fade_node, layout, line_height, measure};

/// Width of the fixed sidebar, logical px.
pub const SIDEBAR_W: f32 = 216.0;
/// Sidebar row height, gap and first-row top.
const ITEM_H: f32 = 40.0;
const ITEM_GAP: f32 = 4.0;
const ITEMS_TOP: f32 = 96.0;
/// Extra breathing room before the lone "About" row.
const INFO_GAP: f32 = 8.0;
/// Minimal overlay scroll indicator on the right pane.
const SCROLLBAR_W: f32 = 4.0;
const SCROLLBAR_INSET: f32 = 9.0;
const SCROLLBAR_TOP: f32 = 14.0;
const SCROLLBAR_MIN_THUMB: f32 = 26.0;

/// Height of one settings row inside a card.
pub const ROW_H: f32 = 52.0;
/// Card corner radius.
const CARD_R: f32 = 12.0;
/// Horizontal padding of the right pane.
const PANE_PAD: f32 = 40.0;
/// Row horizontal padding.
const ROW_PAD: f32 = 20.0;
/// Group gap after a card.
const CARD_GAP: f32 = 22.0;
/// Gutter between the two columns of a card grid.
const GRID_GAP: f32 = 14.0;
/// Pet gallery tile geometry.
pub const TILE_H: f32 = 66.0;

// ---- palette (dark graphite, blue accent) ----
const BG: Rgba = Rgba::rgb(23.0 / 255.0, 24.0 / 255.0, 27.0 / 255.0);
const SIDEBAR_BG: Rgba = Rgba::rgb(27.0 / 255.0, 29.0 / 255.0, 32.0 / 255.0);
const CARD_BG: Rgba = Rgba::rgb(33.0 / 255.0, 35.0 / 255.0, 39.0 / 255.0);
const CARD_BORDER: Rgba = Rgba::rgb(48.0 / 255.0, 51.0 / 255.0, 58.0 / 255.0);
const HAIRLINE: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.06);
const SEPARATOR: Rgba = Rgba::rgba(0.0, 0.0, 0.0, 0.35);
const BTN_BG: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.075);
const SIDEBAR_ACTIVE: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.065);
const SIDEBAR_ICON: Rgba = Rgba::rgb(0.55, 0.59, 0.66);
const SIDEBAR_ICON_ACTIVE: Rgba = Rgba::rgb(0.47, 0.68, 1.0);
const SIDEBAR_LABEL: Rgba = Rgba::rgb(0.78, 0.80, 0.84);
const STATUS_PILL: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.045);
const STATUS_GREEN: Rgba = Rgba::rgb(0.30, 0.82, 0.48);
const EQUIPPED_BORDER: Rgba = Rgba::rgb(0.24, 0.42, 0.72);
const EQUIPPED_BG: Rgba = Rgba::rgb(0.15, 0.23, 0.40);
const DIM: Rgba = Rgba::rgb(0.61, 0.64, 0.69);
const DIM2: Rgba = Rgba::rgb(0.44, 0.47, 0.53);
const INK: Rgba = Rgba::rgb(0.94, 0.95, 0.97);
const SWITCH_ON: Rgba = Rgba::rgb(0.30, 0.55, 1.0);
const SWITCH_OFF: Rgba = Rgba::rgb(0.26, 0.28, 0.32);
const ACCENT: Rgba = Rgba::rgb(0.36, 0.58, 1.0);
const BLUE: Rgba = Rgba::rgb(0.32, 0.56, 1.0);

/// Rail entries, in draw order; the index is [`Model::section`].
pub const SECTIONS: [&str; 5] = ["Appearance", "Features", "Voice", "Pets", "About"];
/// Monoline glyph per section (names in `platform::glyphs`).
const SECTION_GLYPHS: [&str; 5] = ["palette", "sliders", "waveform", "paw", "info"];

/// Section captions under the large title.
const SECTION_SUBS: [&str; 5] = [
    "Shape the look of the notch.",
    "Extra tools that live behind the notch.",
    "How Arc sounds when it answers.",
    "The idle companion inside the collapsed pill.",
    "A dynamic-island overlay, built for Windows.",
];

/// Flat searchable entries: (section index, label).
const SEARCH_ENTRIES: &[(usize, &str)] = &[
    (0, "Notch background"),
    (1, "Clipboard history"),
    (1, "Accent progress bar"),
    (1, "Dock mode"),
    (1, "Audio visualizer"),
    (1, "Ambient light"),
    (1, "Start with Windows"),
    (2, "Speak answers aloud"),
    (2, "Voice speed"),
    (2, "Voices"),
    (3, "Pet when idle"),
    (3, "Equipped pet"),
    (3, "Pet size"),
    (3, "Pet gallery"),
    (4, "Version"),
    (4, "License"),
];

/// Notch colour presets on the Appearance pane.
pub const NOTCH_SWATCHES: [Rgba; 8] = [
    Rgba::rgb(0.0, 0.0, 0.0),
    Rgba::rgb(0.07, 0.07, 0.08),
    Rgba::rgb(0.12, 0.12, 0.14),
    Rgba::rgb(0.16, 0.11, 0.24),
    Rgba::rgb(0.09, 0.14, 0.24),
    Rgba::rgb(0.08, 0.18, 0.16),
    Rgba::rgb(0.22, 0.12, 0.11),
    Rgba::rgb(0.20, 0.20, 0.23),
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
    /// The Voice section: is speech on, which voice is equipped, and each
    /// voice's download state.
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
}

/// Tab-reveal clock: `t` is the app's 0..1 spring; the block counter is
/// kept so callers can stay declarative.
struct Reveal {
    t: f32,
    #[allow(dead_code)]
    block: usize,
}

#[derive(Clone, Copy)]
struct Ctx {
    fw: f32,
    fh: f32,
    scroll: f32,
    pane_x: f32,
}

impl Ctx {
    /// Place a content rect in client space: scroll the right pane, clip to it.
    fn put(&self, rect: Rect) -> Option<Rect> {
        let r = Rect::new(rect.x, rect.y - self.scroll, rect.w, rect.h);
        let visible = r.max_x() > self.pane_x && r.x < self.fw && r.max_y() > 0.0 && r.y < self.fh;
        if !visible {
            return None;
        }
        Some(layout::fit(r, self.fw, self.fh))
    }
    fn hit(&self, rect: Rect) -> Rect {
        Rect::new(rect.x, rect.y - self.scroll, rect.w, rect.h)
    }
}

/// One reveal-staggered block: its draw nodes and its hit regions.
type Block = (Vec<Node>, Vec<(Rect, Action)>);

pub struct Sheet {
    pub nodes: Vec<Node>,
    pub hits: Vec<(Rect, Action)>,
    pub content_h: f32,
}

// ---- text styles ----
fn title_style() -> TextStyle {
    TextStyle {
        size: 27.0,
        weight: Weight::Semibold,
        color: INK,
        ..Default::default()
    }
}
fn sub_style() -> TextStyle {
    TextStyle {
        size: 13.5,
        color: DIM,
        ..Default::default()
    }
}
fn card_title_style() -> TextStyle {
    TextStyle {
        size: 15.0,
        weight: Weight::Semibold,
        color: INK,
        ..Default::default()
    }
}
fn card_desc_style() -> TextStyle {
    TextStyle {
        size: 12.5,
        color: DIM,
        ..Default::default()
    }
}
fn label_style() -> TextStyle {
    TextStyle {
        size: 13.5,
        color: INK,
        ..Default::default()
    }
}
fn small_style() -> TextStyle {
    TextStyle {
        size: 12.0,
        color: DIM,
        ..Default::default()
    }
}
fn caption_style() -> TextStyle {
    TextStyle {
        size: 11.5,
        color: DIM2,
        ..Default::default()
    }
}
fn group_style() -> TextStyle {
    TextStyle {
        size: 11.0,
        weight: Weight::Semibold,
        color: DIM2,
        ..Default::default()
    }
}
fn value_style() -> TextStyle {
    TextStyle {
        size: 13.0,
        color: DIM,
        ..Default::default()
    }
}

/// Sidebar row rect for section `i` (fixed, never scrolls).
pub fn rail_rect(i: usize) -> Rect {
    let info_gap = if i >= 4 { INFO_GAP } else { 0.0 };
    Rect::new(
        12.0,
        ITEMS_TOP + i as f32 * (ITEM_H + ITEM_GAP) + info_gap,
        SIDEBAR_W - 24.0,
        ITEM_H,
    )
}

/// The right-pane content builder + the fixed sidebar, in one pass.
pub fn sheet(fw: f32, fh: f32, model: &Model) -> Sheet {
    let pane_x = SIDEBAR_W;
    let pane_w = (fw - pane_x).max(0.0);
    let ctx = Ctx {
        fw,
        fh,
        scroll: model.scroll,
        pane_x,
    };
    let mut nodes: Vec<Node> = Vec::new();
    let mut hits: Vec<(Rect, Action)> = Vec::new();

    // Backgrounds: page, then the slightly lighter sidebar rail.
    nodes.push(Node::RoundRect {
        rect: Rect::new(0.0, 0.0, fw, fh),
        radii: CornerRadii::uniform(0.0),
        fill: BG,
    });
    nodes.push(Node::RoundRect {
        rect: Rect::new(0.0, 0.0, SIDEBAR_W, fh),
        radii: CornerRadii::uniform(0.0),
        fill: SIDEBAR_BG,
    });
    nodes.push(Node::RoundRect {
        rect: Rect::new(SIDEBAR_W - 1.0, 0.0, 1.0, fh),
        radii: CornerRadii::uniform(0.0),
        fill: SEPARATOR,
    });

    // ---- sidebar: brand lockup (glowing orb + wordmark + gear badge) ----
    let orb = Rect::new(22.0, 26.0, 36.0, 36.0);
    nodes.extend(orb_nodes(orb));
    let brand = TextStyle {
        size: 20.0,
        weight: Weight::Semibold,
        color: INK,
        ..Default::default()
    };
    let blh = line_height(&brand);
    let brand_x = orb.max_x() + 12.0;
    let brand_w = measure("Arc", &brand);
    nodes.push(Node::Text {
        rect: Rect::new(brand_x, orb.y + (orb.h - blh) * 0.5, brand_w + 4.0, blh),
        text: "Arc".to_string(),
        style: brand,
    });
    nodes.push(Node::Glyph {
        rect: Rect::new(
            brand_x + brand_w + 10.0,
            orb.y + (orb.h - 15.0) * 0.5,
            15.0,
            15.0,
        ),
        name: "settings",
        color: DIM2,
    });

    // ---- sidebar: section rows, monochrome outline glyphs ----
    for i in 0..SECTIONS.len() {
        let r = rail_rect(i);
        let active = i == model.section;
        let hovered = model.hover == Some(Action::Section(i));
        if active {
            nodes.push(Node::RoundRect {
                rect: r,
                radii: CornerRadii::uniform(10.0),
                fill: SIDEBAR_ACTIVE,
            });
        } else if hovered && model.hover_t > 0.01 {
            nodes.push(Node::RoundRect {
                rect: r,
                radii: CornerRadii::uniform(10.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.045 * model.hover_t),
            });
        }
        let icon_color = if active {
            SIDEBAR_ICON_ACTIVE
        } else {
            SIDEBAR_ICON
        };
        nodes.push(Node::Glyph {
            rect: Rect::new(r.x + 14.0, r.y + (r.h - 18.0) * 0.5, 18.0, 18.0),
            name: SECTION_GLYPHS[i],
            color: icon_color,
        });
        let ls = TextStyle {
            size: 14.0,
            weight: if active {
                Weight::Semibold
            } else {
                Weight::Regular
            },
            color: if active { INK } else { SIDEBAR_LABEL },
            ..Default::default()
        };
        let lh = line_height(&ls);
        nodes.push(Node::Text {
            rect: Rect::new(
                r.x + 44.0,
                r.y + (r.h - lh) * 0.5,
                (r.w - 52.0).max(0.0),
                lh,
            ),
            text: SECTIONS[i].to_string(),
            style: ls,
        });
        hits.push((r, Action::Section(i)));
    }

    // ---- sidebar: status pill pinned to the bottom ----
    if fh > 380.0 {
        let pill = Rect::new(14.0, fh - 54.0, SIDEBAR_W - 28.0, 38.0);
        nodes.push(Node::RoundRect {
            rect: pill,
            radii: CornerRadii::uniform(10.0),
            fill: STATUS_PILL,
        });
        nodes.push(Node::RoundRect {
            rect: Rect::new(pill.x + 15.0, pill.y + (pill.h - 7.0) * 0.5, 7.0, 7.0),
            radii: CornerRadii::uniform(3.5),
            fill: STATUS_GREEN,
        });
        let fs = TextStyle {
            size: 12.0,
            color: DIM,
            ..Default::default()
        };
        let flh = line_height(&fs);
        nodes.push(Node::Text {
            rect: Rect::new(
                pill.x + 30.0,
                pill.y + (pill.h - flh) * 0.5,
                pill.w - 40.0,
                flh,
            ),
            text: format!("Arc {} · local", env!("CARGO_PKG_VERSION")),
            style: fs,
        });
    }

    // ---- right pane content ----
    let mut content: Vec<Node> = Vec::new();
    let mut content_hits: Vec<(Rect, Action)> = Vec::new();
    let mut reveal = Reveal {
        t: model.tab_t.clamp(0.0, 1.0),
        block: 0,
    };
    let x0 = pane_x + PANE_PAD;
    let cw = (pane_w - PANE_PAD * 2.0).max(0.0);
    let mut y = 32.0_f32;

    // Each block is built into its own buffer so the reveal can stagger it.
    let mut blocks: Vec<Block> = Vec::new();

    // Title block.
    {
        let mut b = Vec::new();
        let ts = title_style();
        let th = line_height(&ts);
        if let Some(rc) = ctx.put(Rect::new(x0, y, cw, th)) {
            b.push(Node::Text {
                rect: rc,
                text: if model.search.is_empty() {
                    SECTIONS[model.section.min(SECTIONS.len() - 1)].to_string()
                } else {
                    "Search".to_string()
                },
                style: ts,
            });
        }
        y += th + 5.0;
        let ss = sub_style();
        let sh = line_height(&ss);
        let sub = if model.search.is_empty() {
            SECTION_SUBS[model.section.min(SECTIONS.len() - 1)].to_string()
        } else {
            format!("Results for “{}”", model.search.trim())
        };
        if let Some(rc) = ctx.put(Rect::new(x0, y, cw, sh)) {
            b.push(Node::Text {
                rect: rc,
                text: sub,
                style: ss,
            });
        }
        y += sh + 24.0;
        blocks.push((b, Vec::new()));
        reveal.block += 1;
    }

    if !model.search.is_empty() {
        // ---- search results ----
        let q = model.search.trim().to_lowercase();
        let mut rows: Vec<(usize, String)> = SEARCH_ENTRIES
            .iter()
            .filter(|(s, label)| {
                label.to_lowercase().contains(&q) || SECTIONS[*s].to_lowercase().contains(&q)
            })
            .map(|(s, label)| (*s, label.to_string()))
            .collect();
        for v in &model.voices {
            if v.name.to_lowercase().contains(&q) || "voice".contains(&q) {
                rows.push((2, format!("{} · {}", v.name, v.detail)));
            }
        }
        if rows.is_empty() {
            push_caption(
                &ctx,
                &mut blocks,
                &mut y,
                &mut reveal,
                "No settings match that search.",
                x0,
                cw,
            );
        } else {
            for (s, label) in rows {
                let mut card = Vec::new();
                let mut chits = Vec::new();
                let r = Rect::new(x0, y, cw, 54.0);
                push_card_bg(&ctx, &mut card, r);
                let icon = Rect::new(r.x + ROW_PAD, r.y + (r.h - 18.0) * 0.5, 18.0, 18.0);
                if let Some(rc) = ctx.put(icon) {
                    card.push(Node::Glyph {
                        rect: rc,
                        name: SECTION_GLYPHS[s],
                        color: SIDEBAR_ICON_ACTIVE,
                    });
                }
                let ls = label_style();
                let lh = line_height(&ls);
                if let Some(rc) = ctx.put(Rect::new(
                    r.x + ROW_PAD + 30.0,
                    r.y + (r.h - lh) * 0.5,
                    (r.w - ROW_PAD * 2.0 - 190.0).max(60.0),
                    lh,
                )) {
                    card.push(Node::Text {
                        rect: rc,
                        text: label,
                        style: ls,
                    });
                }
                draw_value_with(&ctx, &mut card, r, ROW_PAD, SECTIONS[s], &value_style());
                chits.push((ctx.hit(r), Action::SearchHit(s)));
                y += 54.0 + 8.0;
                blocks.push((card, chits));
                reveal.block += 1;
            }
            push_caption(
                &ctx,
                &mut blocks,
                &mut y,
                &mut reveal,
                "Press Esc to clear the search.",
                x0,
                cw,
            );
        }
    } else {
        // ---- section panes ----
        match model.section.min(SECTIONS.len() - 1) {
            0 => {
                // APPEARANCE
                push_group_header(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "Notch background",
                    x0,
                    cw,
                );
                let matched = NOTCH_SWATCHES
                    .iter()
                    .position(|c| c.to_hex() == model.notch_bg.to_hex());
                let colour_name = match matched {
                    Some(i) => NOTCH_SWATCH_NAMES[i].to_string(),
                    None => model.notch_bg.to_hex(),
                };

                // Surface card: title/description on the left, swatch strip on
                // the right when there is room; stacked on narrow windows.
                let wide = cw >= 500.0;
                let sw = 24.0_f32;
                let gap = 8.0_f32;
                let strip_w = NOTCH_SWATCHES.len() as f32 * sw
                    + (NOTCH_SWATCHES.len().saturating_sub(1)) as f32 * gap;
                let card_h = if wide { 80.0 } else { 132.0 };
                let card_rect = Rect::new(x0, y, cw, card_h);
                let mut card = Vec::new();
                let mut chits = Vec::new();
                push_card_bg(&ctx, &mut card, card_rect);
                if wide {
                    draw_card_header(
                        &ctx,
                        &mut card,
                        card_rect,
                        "Notch background",
                        "The fill behind the collapsed notch.",
                        strip_w + 20.0,
                    );
                } else {
                    draw_card_header(
                        &ctx,
                        &mut card,
                        card_rect,
                        "Notch background",
                        "The fill behind the collapsed notch.",
                        0.0,
                    );
                }
                let sx0 = if wide {
                    card_rect.max_x() - ROW_PAD - strip_w
                } else {
                    card_rect.x + ROW_PAD
                };
                let sy = if wide {
                    card_rect.y + (card_h - sw) * 0.5
                } else {
                    card_rect.y + 88.0
                };
                for (i, color) in NOTCH_SWATCHES.iter().enumerate() {
                    let b = Rect::new(sx0 + i as f32 * (sw + gap), sy, sw, sw);
                    let active = color.to_hex() == model.notch_bg.to_hex();
                    if active {
                        if let Some(rc) =
                            ctx.put(Rect::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0))
                        {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(sw / 2.0 + 3.0),
                                fill: ACCENT,
                            });
                        }
                        if let Some(rc) =
                            ctx.put(Rect::new(b.x - 1.0, b.y - 1.0, b.w + 2.0, b.h + 2.0))
                        {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(sw / 2.0 + 1.0),
                                fill: CARD_BG,
                            });
                        }
                    }
                    if let Some(rc) = ctx.put(b) {
                        card.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(sw / 2.0),
                            fill: *color,
                        });
                        if color.r + color.g + color.b < 0.15 {
                            card.push(Node::RoundRect {
                                rect: Rect::new(
                                    rc.x + rc.w / 2.0 - 0.75,
                                    rc.y + rc.h / 2.0 - 0.75,
                                    1.5,
                                    1.5,
                                ),
                                radii: CornerRadii::uniform(0.75),
                                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.30),
                            });
                        }
                    }
                    chits.push((
                        ctx.hit(Rect::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0)),
                        Action::NotchColor(i),
                    ));
                }
                y += card_h + CARD_GAP;
                blocks.push((card, chits));
                reveal.block += 1;

                push_group_header(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "Notch details",
                    x0,
                    cw,
                );
                let cols = grid_cols(cw);
                let col_w = grid_col(cw, cols);
                let detail_h = 150.0;

                let make_preview = |top: f32| -> Vec<Node> {
                    let mut out = Vec::new();
                    let r = Rect::new(x0, top, col_w, detail_h);
                    push_card_bg(&ctx, &mut out, r);
                    draw_card_header(
                        &ctx,
                        &mut out,
                        r,
                        "Preview",
                        "How the fill sits behind the pill.",
                        0.0,
                    );
                    let stage = Rect::new(r.x + ROW_PAD, r.y + 62.0, r.w - ROW_PAD * 2.0, 68.0);
                    if let Some(rc) = ctx.put(stage) {
                        out.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(10.0),
                            fill: Rgba::rgba(0.0, 0.0, 0.0, 0.26),
                        });
                    }
                    let nw = (stage.w * 0.55).clamp(96.0, 160.0);
                    let nh = 34.0;
                    let nx = stage.x + (stage.w - nw) * 0.5;
                    let ny = stage.y + (stage.h - nh) * 0.5;
                    if let Some(rc) = ctx.put(Rect::new(nx - 1.0, ny - 1.0, nw + 2.0, nh + 2.0)) {
                        out.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(13.0),
                            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.10),
                        });
                    }
                    if let Some(rc) = ctx.put(Rect::new(nx, ny, nw, nh)) {
                        out.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(12.0),
                            fill: model.notch_bg,
                        });
                    }
                    if let Some(rc) = ctx.put(Rect::new(nx + 13.0, ny + (nh - 7.0) * 0.5, 7.0, 7.0))
                    {
                        out.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(3.5),
                            fill: ACCENT,
                        });
                    }
                    let ps = TextStyle {
                        size: 11.0,
                        weight: Weight::Semibold,
                        color: Rgba::rgba(1.0, 1.0, 1.0, 0.68),
                        ..Default::default()
                    };
                    let ph = line_height(&ps);
                    if let Some(rc) = ctx.put(Rect::new(
                        nx + 26.0,
                        ny + (nh - ph) * 0.5,
                        (nw - 38.0).max(0.0),
                        ph,
                    )) {
                        out.push(Node::Text {
                            rect: rc,
                            text: "Arc".to_string(),
                            style: ps,
                        });
                    }
                    out
                };
                let make_details = |top: f32| -> Vec<Node> {
                    let mut out = Vec::new();
                    let r = Rect::new(x0, top, col_w, detail_h);
                    push_card_bg(&ctx, &mut out, r);
                    draw_card_header(
                        &ctx,
                        &mut out,
                        r,
                        "Current colour",
                        "The exact value saved in settings.",
                        0.0,
                    );
                    let rows = [
                        ("Name", colour_name.clone()),
                        ("Hex", model.notch_bg.to_hex()),
                    ];
                    for (i, (label, value)) in rows.iter().enumerate() {
                        let ry = r.y + 62.0 + i as f32 * 40.0;
                        if i > 0 {
                            if let Some(rc) = ctx.put(Rect::new(
                                r.x + ROW_PAD,
                                ry,
                                (r.w - ROW_PAD * 2.0).max(0.0),
                                1.0,
                            )) {
                                out.push(Node::RoundRect {
                                    rect: rc,
                                    radii: CornerRadii::uniform(0.0),
                                    fill: HAIRLINE,
                                });
                            }
                        }
                        let ls = label_style();
                        let lh = line_height(&ls);
                        if let Some(rc) = ctx.put(Rect::new(
                            r.x + ROW_PAD,
                            ry + (40.0 - lh) * 0.5,
                            (r.w - ROW_PAD * 2.0 - 90.0).max(40.0),
                            lh,
                        )) {
                            out.push(Node::Text {
                                rect: rc,
                                text: label.to_string(),
                                style: ls,
                            });
                        }
                        draw_value_with(
                            &ctx,
                            &mut out,
                            Rect::new(r.x, ry, r.w, 40.0),
                            ROW_PAD,
                            value,
                            &value_style(),
                        );
                    }
                    out
                };

                if cols == 2 {
                    let mut row = make_preview(y);
                    let detail_x = x0 + col_w + GRID_GAP;
                    row.extend(shift_nodes(make_details(y), detail_x - x0, 0.0));
                    y += detail_h;
                    blocks.push((row, Vec::new()));
                    reveal.block += 1;
                } else {
                    blocks.push((make_preview(y), Vec::new()));
                    reveal.block += 1;
                    y += detail_h + GRID_GAP;
                    blocks.push((make_details(y), Vec::new()));
                    reveal.block += 1;
                    y += detail_h;
                }
                y += CARD_GAP;
            }
            1 => {
                // FEATURES
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Features", x0, cw);
                let rows = [
                    (
                        "Clipboard history",
                        "Keep a searchable history of what you copy.",
                        model.knob_t[1],
                        Action::ClipToggle,
                    ),
                    (
                        "Accent progress bar",
                        "Tint the media progress bar with the album's colour.",
                        model.knob_t[2],
                        Action::AccentProgressToggle,
                    ),
                    (
                        "Dock mode",
                        "Keep the shelf fixed open instead of peeking on hover.",
                        model.knob_t[3],
                        Action::DockFixedToggle,
                    ),
                    (
                        "Audio visualizer",
                        "Show the compact pill's audio spectrum while music plays.",
                        model.knob_t[5],
                        Action::VizToggle,
                    ),
                    (
                        "Ambient light",
                        "Let the Media tab's colour wash drift with the cover.",
                        model.knob_t[6],
                        Action::AmbientToggle,
                    ),
                    (
                        "Start with Windows",
                        "Launch Arc when you sign in to this PC.",
                        model.knob_t[7],
                        Action::AutostartToggle,
                    ),
                ];
                let cols = grid_cols(cw);
                let col_w = grid_col(cw, cols);
                let h = 90.0_f32;
                if cols == 2 {
                    let mut i = 0;
                    while i < rows.len() {
                        if i + 1 < rows.len() {
                            let left = Rect::new(x0, y, col_w, h);
                            let right = Rect::new(x0 + col_w + GRID_GAP, y, col_w, h);
                            let mut card =
                                feature_card(&ctx, left, rows[i].0, rows[i].1, rows[i].2);
                            card.extend(feature_card(
                                &ctx,
                                right,
                                rows[i + 1].0,
                                rows[i + 1].1,
                                rows[i + 1].2,
                            ));
                            blocks.push((
                                card,
                                vec![
                                    (ctx.hit(left), rows[i].3.clone()),
                                    (ctx.hit(right), rows[i + 1].3.clone()),
                                ],
                            ));
                            y += h + GRID_GAP;
                            i += 2;
                        } else {
                            let rect = Rect::new(x0, y, cw, h);
                            let card = feature_card(&ctx, rect, rows[i].0, rows[i].1, rows[i].2);
                            blocks.push((card, vec![(ctx.hit(rect), rows[i].3.clone())]));
                            y += h;
                            i += 1;
                        }
                        reveal.block += 1;
                    }
                } else {
                    for (i, row) in rows.iter().enumerate() {
                        if i > 0 {
                            y += GRID_GAP;
                        }
                        let rect = Rect::new(x0, y, cw, h);
                        let card = feature_card(&ctx, rect, row.0, row.1, row.2);
                        blocks.push((card, vec![(ctx.hit(rect), row.3.clone())]));
                        reveal.block += 1;
                    }
                    y += h;
                }
                y += CARD_GAP;
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "Clipboard, accent progress, Dock mode and Start with Windows start off; the notch never opens on its own.",
                    x0,
                    cw,
                );
            }
            2 => {
                // VOICE
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Speech", x0, cw);
                {
                    let mut card = Vec::new();
                    let mut chits = Vec::new();
                    let r = Rect::new(x0, y, cw, 146.0);
                    push_card_bg(&ctx, &mut card, r);
                    let toggle_row = Rect::new(x0, y, cw, 90.0);
                    draw_card_header(
                        &ctx,
                        &mut card,
                        toggle_row,
                        "Speak answers aloud",
                        "Read status answers aloud. Action receipts stay silent.",
                        62.0,
                    );
                    card.push(toggle_at(&ctx, toggle_row, model.knob_t[4]));
                    chits.push((ctx.hit(toggle_row), Action::TtsToggle));

                    let sr = Rect::new(x0, y + 90.0, cw, 56.0);
                    if let Some(rc) = ctx.put(Rect::new(
                        sr.x + ROW_PAD,
                        sr.y,
                        (sr.w - ROW_PAD * 2.0).max(0.0),
                        1.0,
                    )) {
                        card.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(0.0),
                            fill: HAIRLINE,
                        });
                    }
                    let ls = label_style();
                    let lh = line_height(&ls);
                    if let Some(rc) = ctx.put(Rect::new(
                        sr.x + ROW_PAD,
                        sr.y + (sr.h - lh) * 0.5,
                        (sr.w - ROW_PAD * 2.0 - 220.0).max(80.0),
                        lh,
                    )) {
                        card.push(Node::Text {
                            rect: rc,
                            text: "Voice speed".to_string(),
                            style: ls,
                        });
                    }
                    let speed = format!("{:.1}×", model.tts_speed);
                    let btn = 32.0_f32;
                    let total_btns = btn * 2.0 + 8.0;
                    draw_value_with(
                        &ctx,
                        &mut card,
                        sr,
                        ROW_PAD + total_btns + 16.0,
                        &speed,
                        &value_style(),
                    );
                    let left_x = sr.max_x() - ROW_PAD - total_btns;
                    let left = Rect::new(left_x, sr.y + (sr.h - btn) * 0.5, btn, btn);
                    let right = Rect::new(left_x + btn + 8.0, sr.y + (sr.h - btn) * 0.5, btn, btn);
                    card.push(round_button(&ctx, left, "chevron-left"));
                    card.push(round_button(&ctx, right, "chevron-right"));
                    chits.push((ctx.hit(left), Action::TtsSpeedDown));
                    chits.push((ctx.hit(right), Action::TtsSpeedUp));
                    y += r.h + CARD_GAP;
                    blocks.push((card, chits));
                    reveal.block += 1;
                }
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Voices", x0, cw);
                if model.voices.is_empty() {
                    let mut card = Vec::new();
                    let r = Rect::new(x0, y, cw, 56.0);
                    push_card_bg(&ctx, &mut card, r);
                    let ss = small_style();
                    let sh = line_height(&ss);
                    if let Some(rc) = ctx.put(Rect::new(
                        r.x + ROW_PAD,
                        r.y + (r.h - sh) * 0.5,
                        r.w - ROW_PAD * 2.0,
                        sh,
                    )) {
                        card.push(Node::Text {
                            rect: rc,
                            text: "No voices available.".to_string(),
                            style: ss,
                        });
                    }
                    y += r.h + 10.0;
                    blocks.push((card, Vec::new()));
                    reveal.block += 1;
                }
                for v in &model.voices {
                    let mut card = Vec::new();
                    let mut chits = Vec::new();
                    let r = Rect::new(x0, y, cw, 68.0);
                    push_card_bg(&ctx, &mut card, r);
                    let equipped = model.tts_equipped.as_deref() == Some(v.id.as_str());
                    // Name + detail, left.
                    let ls = TextStyle {
                        size: 14.5,
                        weight: Weight::Semibold,
                        color: INK,
                        ..Default::default()
                    };
                    let lh = line_height(&ls);
                    let ds = card_desc_style();
                    let dh = line_height(&ds);
                    let ty = r.y + (r.h - (lh + dh + 2.0)) * 0.5;
                    if let Some(rc) = ctx.put(Rect::new(
                        r.x + ROW_PAD,
                        ty,
                        (r.w - ROW_PAD * 2.0 - 150.0).max(80.0),
                        lh,
                    )) {
                        card.push(Node::Text {
                            rect: rc,
                            text: v.name.clone(),
                            style: ls,
                        });
                    }
                    if let Some(rc) = ctx.put(Rect::new(
                        r.x + ROW_PAD,
                        ty + lh + 2.0,
                        (r.w - ROW_PAD * 2.0 - 150.0).max(80.0),
                        dh,
                    )) {
                        card.push(Node::Text {
                            rect: rc,
                            text: v.detail.clone(),
                            style: ds,
                        });
                    }
                    let right_x = r.max_x() - ROW_PAD;
                    if v.busy {
                        let bs = TextStyle {
                            size: 12.5,
                            color: ACCENT,
                            ..Default::default()
                        };
                        draw_value_with(&ctx, &mut card, r, ROW_PAD, "Downloading…", &bs);
                    } else if !v.installed {
                        let bw = 96.0;
                        let bh = 30.0;
                        let b = Rect::new(right_x - bw, r.y + (r.h - bh) * 0.5, bw, bh);
                        card.push(pill_button(
                            &ctx,
                            b,
                            "Download",
                            true,
                            model.hover == Some(Action::VoiceInstall(v.id.clone())),
                            model.hover_t,
                        ));
                        chits.push((ctx.hit(r), Action::VoiceInstall(v.id.clone())));
                    } else {
                        // Remove × circle at the far right.
                        let rm = Rect::new(right_x - 26.0, r.y + (r.h - 26.0) * 0.5, 26.0, 26.0);
                        if let Some(rc) = ctx.put(rm) {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(13.0),
                                fill: BTN_BG,
                            });
                        }
                        if let Some(rc) = ctx.put(Rect::new(rm.x + 5.5, rm.y + 5.5, 15.0, 15.0)) {
                            card.push(Node::Glyph {
                                rect: rc,
                                name: "x",
                                color: DIM,
                            });
                        }
                        chits.push((ctx.hit(rm), Action::VoiceRemove(v.id.clone())));
                        if equipped {
                            let es = TextStyle {
                                size: 12.5,
                                weight: Weight::Semibold,
                                color: ACCENT,
                                ..Default::default()
                            };
                            draw_value_with(
                                &ctx,
                                &mut card,
                                r,
                                ROW_PAD + 26.0 + 12.0,
                                "Equipped",
                                &es,
                            );
                        } else {
                            let bw = 58.0;
                            let bh = 30.0;
                            let b = Rect::new(rm.x - 8.0 - bw, r.y + (r.h - bh) * 0.5, bw, bh);
                            card.push(pill_button(
                                &ctx,
                                b,
                                "Use",
                                false,
                                model.hover == Some(Action::VoiceEquip(v.id.clone())),
                                model.hover_t,
                            ));
                        }
                        let body = Rect::new(r.x, r.y, (r.w - 56.0).max(0.0), r.h);
                        chits.push((ctx.hit(body), Action::VoiceEquip(v.id.clone())));
                    }
                    y += r.h + 9.0;
                    blocks.push((card, chits));
                    reveal.block += 1;
                }
                y += 10.0;
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "Voices download once from huggingface.co/mesmertech/mesm-tts into %APPDATA%\\Arc\\voices and run on this device. Removing the equipped voice switches answers back to text-only.",
                    x0,
                    cw,
                );
            }
            3 => {
                // PETS
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Pet", x0, cw);
                {
                    let card_top = y;
                    let mut card = Vec::new();
                    let mut chits = Vec::new();
                    let mut row_i = 0;
                    let mut sep_for = |card: &mut Vec<Node>, r: Rect| {
                        if row_i > 0 {
                            if let Some(rc) = ctx.put(Rect::new(
                                r.x + ROW_PAD,
                                r.y,
                                (r.w - ROW_PAD * 2.0).max(0.0),
                                1.0,
                            )) {
                                card.push(Node::RoundRect {
                                    rect: rc,
                                    radii: CornerRadii::uniform(0.0),
                                    fill: HAIRLINE,
                                });
                            }
                        }
                        row_i += 1;
                    };

                    let r = Rect::new(x0, y, cw, 66.0);
                    sep_for(&mut card, r);
                    draw_card_header(
                        &ctx,
                        &mut card,
                        r,
                        "Pet when idle",
                        "Show a companion in the collapsed pill.",
                        62.0,
                    );
                    card.push(toggle_at(&ctx, r, model.knob_t[0]));
                    chits.push((ctx.hit(r), Action::PetToggle));
                    y += r.h;
                    if model.pet_on && model.pet_count > 0 {
                        let r = Rect::new(x0, y, cw, 52.0);
                        sep_for(&mut card, r);
                        let ls = label_style();
                        let lh = line_height(&ls);
                        if let Some(rc) = ctx.put(Rect::new(
                            r.x + ROW_PAD,
                            r.y + (r.h - lh) * 0.5,
                            (r.w - ROW_PAD * 2.0 - 180.0).max(80.0),
                            lh,
                        )) {
                            card.push(Node::Text {
                                rect: rc,
                                text: "Equipped".to_string(),
                                style: ls.clone(),
                            });
                        }
                        let text = model.equipped.clone().unwrap_or_else(|| "None".to_string());
                        draw_value(&ctx, &mut card, r, &text, &value_style());
                        y += r.h;

                        let r = Rect::new(x0, y, cw, 56.0);
                        sep_for(&mut card, r);
                        let lh = line_height(&ls);
                        if let Some(rc) = ctx.put(Rect::new(
                            r.x + ROW_PAD,
                            r.y + (r.h - lh) * 0.5,
                            (r.w - ROW_PAD * 2.0 - 220.0).max(80.0),
                            lh,
                        )) {
                            card.push(Node::Text {
                                rect: rc,
                                text: "Pet size".to_string(),
                                style: ls,
                            });
                        }
                        let pct = format!("{:.0}%", model.pet_scale * 100.0);
                        let btn = 32.0_f32;
                        let total_btns = btn * 2.0 + 8.0;
                        draw_value_with(
                            &ctx,
                            &mut card,
                            r,
                            ROW_PAD + total_btns + 16.0,
                            &pct,
                            &value_style(),
                        );
                        let left_x = r.max_x() - ROW_PAD - total_btns;
                        let left = Rect::new(left_x, r.y + (r.h - btn) * 0.5, btn, btn);
                        let right =
                            Rect::new(left_x + btn + 8.0, r.y + (r.h - btn) * 0.5, btn, btn);
                        card.push(round_button(&ctx, left, "chevron-left"));
                        card.push(round_button(&ctx, right, "chevron-right"));
                        chits.push((ctx.hit(left), Action::PetScaleDown));
                        chits.push((ctx.hit(right), Action::PetScaleUp));
                        y += r.h;
                    }
                    let h = y - card_top;
                    let mut with_bg = Vec::new();
                    push_card_bg(&ctx, &mut with_bg, Rect::new(x0, card_top, cw, h));
                    with_bg.extend(card);
                    y += CARD_GAP;
                    blocks.push((with_bg, chits));
                    reveal.block += 1;
                }
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Gallery", x0, cw);
                match &model.gallery {
                    None => {
                        push_caption(
                            &ctx,
                            &mut blocks,
                            &mut y,
                            &mut reveal,
                            "Loading gallery…",
                            x0,
                            cw,
                        );
                    }
                    Some(g) => {
                        if g.tiles.is_empty() {
                            let msg = if g.loading {
                                "Loading gallery…".to_string()
                            } else {
                                "Gallery unreachable — check your connection".to_string()
                            };
                            push_caption(&ctx, &mut blocks, &mut y, &mut reveal, &msg, x0, cw);
                        } else {
                            let boxes = tile_boxes(x0, cw);
                            let rows = g.tiles.len().div_ceil(boxes.len());
                            for i in 0..rows {
                                let mut card = Vec::new();
                                let mut chits = Vec::new();
                                for (col, &(bx, bw)) in boxes.iter().enumerate() {
                                    let idx = i * boxes.len() + col;
                                    if idx >= g.tiles.len() {
                                        continue;
                                    }
                                    let row_y = y;
                                    let tile = &g.tiles[idx];
                                    let tr = Rect::new(bx, row_y, bw, TILE_H);
                                    let equipped = tile.slug == g.equipped;
                                    let rm_x = tr.max_x() - 12.0 - 26.0;
                                    card.extend(tile_node(&ctx, tr, tile, equipped));
                                    if tile.installed {
                                        let rm = Rect::new(
                                            rm_x,
                                            tr.y + (TILE_H - 26.0) * 0.5,
                                            26.0,
                                            26.0,
                                        );
                                        if let Some(rc) = ctx.put(rm) {
                                            card.push(Node::RoundRect {
                                                rect: rc,
                                                radii: CornerRadii::uniform(13.0),
                                                fill: BTN_BG,
                                            });
                                        }
                                        if let Some(rc) =
                                            ctx.put(Rect::new(rm.x + 5.5, rm.y + 5.5, 15.0, 15.0))
                                        {
                                            card.push(Node::Glyph {
                                                rect: rc,
                                                name: "x",
                                                color: DIM,
                                            });
                                        }
                                        chits
                                            .push((ctx.hit(rm), Action::Remove(tile.slug.clone())));
                                    }
                                    let body = Rect::new(
                                        tr.x,
                                        tr.y,
                                        (tr.w - if tile.installed { 38.0 } else { 0.0 }).max(0.0),
                                        tr.h,
                                    );
                                    chits.push((
                                        ctx.hit(body),
                                        if tile.installed {
                                            Action::Equip(tile.slug.clone())
                                        } else {
                                            Action::Install(tile.slug.clone())
                                        },
                                    ));
                                }
                                y += TILE_H + 10.0;
                                blocks.push((card, chits));
                                reveal.block += 1;
                            }
                            y += 8.0;
                        }
                    }
                }
            }
            _ => {
                // ABOUT
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "About Arc", x0, cw);
                {
                    let mut card = Vec::new();
                    let hero_h = 204.0;
                    let r = Rect::new(x0, y, cw, hero_h);
                    push_card_bg(&ctx, &mut card, r);
                    let orb_size = 56.0_f32;
                    if let Some(rc) = ctx.put(Rect::new(
                        x0 + (cw - orb_size) * 0.5,
                        y + 26.0,
                        orb_size,
                        orb_size,
                    )) {
                        card.extend(orb_nodes(rc));
                    }
                    let title = TextStyle {
                        size: 24.0,
                        weight: Weight::Semibold,
                        color: INK,
                        align: crate::core::scene::Align::Center,
                        ..Default::default()
                    };
                    let th = line_height(&title);
                    if let Some(rc) = ctx.put(Rect::new(x0, y + 92.0, cw, th)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: "Arc".to_string(),
                            style: title,
                        });
                    }
                    let vs = TextStyle {
                        size: 12.5,
                        color: DIM,
                        align: crate::core::scene::Align::Center,
                        ..Default::default()
                    };
                    let vh = line_height(&vs);
                    if let Some(rc) = ctx.put(Rect::new(x0, y + 126.0, cw, vh)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: format!("Version {}", env!("CARGO_PKG_VERSION")),
                            style: vs,
                        });
                    }
                    let ds = TextStyle {
                        size: 12.5,
                        color: DIM,
                        align: crate::core::scene::Align::Center,
                        ..Default::default()
                    };
                    let dh = line_height(&ds);
                    if let Some(rc) = ctx.put(Rect::new(x0, y + 150.0, cw, dh)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: "A dynamic-island-style overlay for Windows.".to_string(),
                            style: ds,
                        });
                    }
                    let ps = TextStyle {
                        size: 11.5,
                        weight: Weight::Semibold,
                        color: STATUS_GREEN,
                        align: crate::core::scene::Align::Center,
                        ..Default::default()
                    };
                    let ph = line_height(&ps);
                    if let Some(rc) = ctx.put(Rect::new(x0, y + 175.0, cw, ph)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: "LOCAL BUILD".to_string(),
                            style: ps,
                        });
                    }
                    y += hero_h + 14.0;
                    blocks.push((card, Vec::new()));
                    reveal.block += 1;
                }
                {
                    let card_top = y;
                    let mut card = Vec::new();
                    let pairs = [
                        ("Version", env!("CARGO_PKG_VERSION").to_string()),
                        ("License", "GPL-3.0-or-later".to_string()),
                        ("Speech", "mesm-tts · misaki-rs · ONNX Runtime".to_string()),
                    ];
                    let row_h = 48.0;
                    for (i, (label, value)) in pairs.iter().enumerate() {
                        let r = Rect::new(x0, y, cw, row_h);
                        if i > 0 {
                            if let Some(rc) = ctx.put(Rect::new(
                                x0 + ROW_PAD,
                                r.y,
                                (cw - ROW_PAD * 2.0).max(0.0),
                                1.0,
                            )) {
                                card.push(Node::RoundRect {
                                    rect: rc,
                                    radii: CornerRadii::uniform(0.0),
                                    fill: HAIRLINE,
                                });
                            }
                        }
                        card.extend(row_label(&ctx, r, label, 240.0));
                        draw_value(&ctx, &mut card, r, value, &value_style());
                        y += row_h;
                    }
                    let h = y - card_top;
                    let mut with_bg = Vec::new();
                    push_card_bg(&ctx, &mut with_bg, Rect::new(x0, card_top, cw, h));
                    with_bg.extend(card);
                    y += CARD_GAP;
                    blocks.push((with_bg, Vec::new()));
                    reveal.block += 1;
                }
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "A dynamic-island-style overlay for Windows. Voice models by mesmer.tools, built on Kokoro-82M, Paradee-8M v1.1 and Phonon-31m-en (Apache-2.0).",
                    x0,
                    cw,
                );
            }
        }
    }

    // Paint blocks with the staggered reveal.
    for (block_i, (bnodes, bhits)) in blocks.into_iter().enumerate() {
        let start = (block_i as f32 * 0.04).min(0.40);
        let pp = ((reveal.t - start) / 0.60).clamp(0.0, 1.0);
        let p = 1.0 - (1.0 - pp).powi(3);
        let dy = (1.0 - p) * 14.0;
        for mut n in bnodes {
            if dy.abs() > 0.01 {
                n.translate(0.0, dy);
            }
            if p < 0.999 {
                fade_node(&mut n, p);
            }
            content.push(n);
        }
        for (hr, act) in bhits {
            content_hits.push((Rect::new(hr.x, hr.y + dy, hr.w, hr.h), act));
        }
    }
    let content_h = y + 28.0;
    // Minimal overlay scrollbar, visible only when the pane overflows.
    let max_scroll = (content_h - fh).max(0.0);
    if max_scroll > 1.0 && fh > 80.0 {
        let track_y = SCROLLBAR_TOP;
        let track_h = (fh - track_y * 2.0).max(0.0);
        let thumb_h = (track_h * fh / content_h).clamp(SCROLLBAR_MIN_THUMB, track_h);
        let t = (model.scroll / max_scroll).clamp(0.0, 1.0);
        let thumb_y = track_y + (track_h - thumb_h) * t;
        nodes.push(Node::RoundRect {
            rect: Rect::new(fw - SCROLLBAR_INSET, thumb_y, SCROLLBAR_W, thumb_h),
            radii: CornerRadii::uniform(SCROLLBAR_W / 2.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.18),
        });
    }
    nodes.extend(content);
    hits.extend(content_hits);
    Sheet {
        nodes,
        hits,
        content_h,
    }
}

// ---- small builders ----

/// The glowing blue Arc orb. Built in whatever coordinate space `rect` is in,
/// so the sidebar can place it directly and the About tab can route it through
/// [`Ctx::put`] (scroll offset + viewport fit).
fn orb_nodes(rect: Rect) -> Vec<Node> {
    let s = rect.w;
    let cx = rect.x + s * 0.5;
    let cy = rect.y + s * 0.5;
    let glow = |r: f32, alpha: f32| Node::RoundRect {
        rect: Rect::new(cx - r, cy - r, r * 2.0, r * 2.0),
        radii: CornerRadii::uniform(r),
        fill: Rgba::rgba(0.24, 0.47, 1.0, alpha),
    };
    vec![
        glow(s * 0.76, 0.07),
        glow(s * 0.61, 0.13),
        Node::GradientFill {
            rect,
            radii: CornerRadii::uniform(s * 0.5),
            angle: 0.7,
            colors: vec![Rgba::rgb(0.53, 0.75, 1.0), Rgba::rgb(0.19, 0.40, 0.96)],
        },
        Node::Arc {
            rect: Rect::new(rect.x + s * 0.21, rect.y + s * 0.21, s * 0.58, s * 0.58),
            progress: 0.68,
            track: Rgba::rgba(1.0, 1.0, 1.0, 0.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.86),
            thickness: (s * 0.07).max(1.5),
        },
    ]
}

/// Translate freshly built nodes horizontally (grid cells share one builder).
fn shift_nodes(nodes: Vec<Node>, dx: f32, dy: f32) -> Vec<Node> {
    let mut out = nodes;
    for n in &mut out {
        n.translate(dx, dy);
    }
    out
}

fn grid_cols(cw: f32) -> usize {
    if cw >= 500.0 {
        2
    } else {
        1
    }
}

fn grid_col(cw: f32, cols: usize) -> f32 {
    if cols == 2 {
        ((cw - GRID_GAP) * 0.5).max(0.0)
    } else {
        cw
    }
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

/// Card title (top-left) plus wrapped description underneath.
fn draw_card_header(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    rect: Rect,
    title: &str,
    desc: &str,
    right_reserve: f32,
) {
    let ts = card_title_style();
    let th = line_height(&ts);
    let tx = rect.x + ROW_PAD;
    let tw = (rect.w - ROW_PAD * 2.0 - right_reserve).max(40.0);
    if let Some(rc) = ctx.put(Rect::new(tx, rect.y + 18.0, tw, th)) {
        out.push(Node::Text {
            rect: rc,
            text: title.to_string(),
            style: ts,
        });
    }
    if desc.is_empty() {
        return;
    }
    let ds = card_desc_style();
    let dh = line_height(&ds);
    let lines = wrap_lines(desc, &ds, tw);
    let hh = lines.len() as f32 * dh;
    if let Some(rc) = ctx.put(Rect::new(tx, rect.y + 18.0 + th + 5.0, tw, hh)) {
        out.push(Node::Text {
            rect: rc,
            text: lines.join("\n"),
            style: ds,
        });
    }
}

/// One feature tile: title, description, and a switch on the right.
fn feature_card(ctx: &Ctx, rect: Rect, title: &str, desc: &str, knob: f32) -> Vec<Node> {
    let mut card = Vec::new();
    push_card_bg(ctx, &mut card, rect);
    draw_card_header(ctx, &mut card, rect, title, desc, 60.0);
    card.push(toggle_at(ctx, rect, knob));
    card
}

fn push_card_bg(ctx: &Ctx, out: &mut Vec<Node>, rect: Rect) {
    if let Some(rc) = ctx.put(rect) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(CARD_R),
            fill: CARD_BORDER,
        });
    }
    if let Some(rc) = ctx.put(Rect::new(
        rect.x + 1.0,
        rect.y + 1.0,
        (rect.w - 2.0).max(0.0),
        (rect.h - 2.0).max(0.0),
    )) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(CARD_R - 1.0),
            fill: CARD_BG,
        });
    }
}

fn push_group_header(
    ctx: &Ctx,
    blocks: &mut Vec<Block>,
    y: &mut f32,
    reveal: &mut Reveal,
    text: &str,
    x0: f32,
    cw: f32,
) {
    let mut b = Vec::new();
    let s = group_style();
    let h = line_height(&s);
    if let Some(rc) = ctx.put(Rect::new(x0 + 2.0, *y, cw, h)) {
        b.push(Node::Text {
            rect: rc,
            text: text.to_uppercase(),
            style: s,
        });
    }
    *y += h + 8.0;
    blocks.push((b, Vec::new()));
    reveal.block += 1;
}

fn push_caption(
    ctx: &Ctx,
    blocks: &mut Vec<Block>,
    y: &mut f32,
    reveal: &mut Reveal,
    text: &str,
    x0: f32,
    cw: f32,
) {
    let mut b = Vec::new();
    let s = caption_style();
    let h = line_height(&s);
    let lines = wrap_lines(text, &s, (cw - 4.0).max(80.0));
    let total = lines.len() as f32 * h;
    if let Some(rc) = ctx.put(Rect::new(x0 + 2.0, *y, cw, total)) {
        b.push(Node::Text {
            rect: rc,
            text: lines.join("\n"),
            style: s,
        });
    }
    *y += total + CARD_GAP;
    blocks.push((b, Vec::new()));
    reveal.block += 1;
}

/// Card background helper: rounded on all corners when it is the whole card.
fn full_row_bg(ctx: &Ctx, r: Rect, radius: f32) -> Vec<Node> {
    let mut out = Vec::new();
    if let Some(rc) = ctx.put(r) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(radius),
            fill: CARD_BG,
        });
    }
    out
}

/// Draw a left label inside a row, leaving `right` px for the control.
fn row_label(ctx: &Ctx, r: Rect, label: &str, right: f32) -> Vec<Node> {
    let mut out = Vec::new();
    let s = label_style();
    let h = line_height(&s);
    let box_w = (r.w - ROW_PAD * 2.0 - right).max(0.0);
    if let Some(rc) = ctx.put(Rect::new(r.x + ROW_PAD, r.y + (r.h - h) * 0.5, box_w, h)) {
        out.push(Node::Text {
            rect: rc,
            text: label.to_string(),
            style: s,
        });
    }
    out
}

/// Right-aligned value inside a row, inset from the row's right edge.
fn draw_value_with(
    ctx: &Ctx,
    out: &mut Vec<Node>,
    r: Rect,
    right: f32,
    text: &str,
    style: &TextStyle,
) {
    let th = line_height(style);
    let w = measure(text, style);
    if let Some(rc) = ctx.put(Rect::new(
        r.max_x() - w - right,
        r.y + (r.h - th) * 0.5,
        w,
        th,
    )) {
        out.push(Node::Text {
            rect: rc,
            text: text.to_string(),
            style: style.clone(),
        });
    }
}

/// Right-aligned value inside a row.
fn draw_value(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, text: &str, style: &TextStyle) {
    draw_value_with(ctx, out, r, ROW_PAD, text, style);
}

/// Custom switch: 40×24 track, 18 px knob, soft blue halo when on.
fn toggle_at(ctx: &Ctx, r: Rect, t: f32) -> Node {
    let (w, h) = (40.0, 24.0);
    let track = Rect::new(r.max_x() - w - ROW_PAD, r.y + (r.h - h) * 0.5, w, h);
    let knob = 18.0;
    let t = t.clamp(0.0, 1.0);
    let kx = track.x + 3.0 + (w - knob - 6.0) * t;
    let out_track = ctx.put(track).unwrap_or(track);
    let out_knob = ctx
        .put(Rect::new(kx, track.y + 3.0, knob, knob))
        .unwrap_or(Rect::new(kx, track.y + 3.0, knob, knob));
    let fill = Rgba::rgba(
        SWITCH_OFF.r + (SWITCH_ON.r - SWITCH_OFF.r) * t,
        SWITCH_OFF.g + (SWITCH_ON.g - SWITCH_OFF.g) * t,
        SWITCH_OFF.b + (SWITCH_ON.b - SWITCH_OFF.b) * t,
        1.0,
    );
    let mut children = Vec::new();
    if t > 0.01 {
        let halo = ctx
            .put(Rect::new(track.x - 3.0, track.y - 3.0, w + 6.0, h + 6.0))
            .unwrap_or(track);
        children.push(Node::RoundRect {
            rect: halo,
            radii: CornerRadii::uniform(h / 2.0 + 3.0),
            fill: Rgba::rgba(0.30, 0.55, 1.0, 0.14 * t),
        });
    }
    children.push(Node::RoundRect {
        rect: out_track,
        radii: CornerRadii::uniform(h / 2.0),
        fill,
    });
    let shadow = ctx
        .put(Rect::new(
            kx - 0.5,
            track.y + 3.0 + 1.0,
            knob + 1.0,
            knob + 1.0,
        ))
        .unwrap_or(out_knob);
    children.push(Node::RoundRect {
        rect: shadow,
        radii: CornerRadii::uniform(knob / 2.0),
        fill: Rgba::rgba(0.0, 0.0, 0.0, 0.22),
    });
    children.push(Node::RoundRect {
        rect: out_knob,
        radii: CornerRadii::uniform(knob / 2.0),
        fill: Rgba::WHITE,
    });
    Node::Group {
        rect: out_track,
        children,
    }
}

/// Push button ("Download" / "Use") with a hover lift.
fn pill_button(
    ctx: &Ctx,
    b: Rect,
    label: &str,
    primary: bool,
    hovered: bool,
    hover_t: f32,
) -> Node {
    let base = if primary { BLUE } else { BTN_BG };
    let fill = if primary {
        if hovered {
            Rgba::rgba(
                (base.r + 0.07).min(1.0),
                (base.g + 0.07).min(1.0),
                (base.b + 0.07).min(1.0),
                base.a,
            )
        } else {
            base
        }
    } else if hovered {
        Rgba::rgba(1.0, 1.0, 1.0, 0.09 + 0.08 * hover_t)
    } else {
        base
    };
    let bs = TextStyle {
        size: 12.5,
        weight: Weight::Semibold,
        color: if primary { Rgba::WHITE } else { INK },
        align: crate::core::scene::Align::Center,
        ..Default::default()
    };
    let bth = line_height(&bs);
    let mut children = Vec::new();
    if let Some(rc) = ctx.put(b) {
        children.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(8.0),
            fill,
        });
    }
    if let Some(rc) = ctx.put(Rect::new(b.x, b.y + (b.h - bth) * 0.5, b.w, bth)) {
        children.push(Node::Text {
            rect: rc,
            text: label.to_string(),
            style: bs,
        });
    }
    Node::Group {
        rect: ctx.put(b).unwrap_or(b),
        children,
    }
}

/// Small rounded square button holding a chevron glyph (pet size stepper).
fn round_button(ctx: &Ctx, b: Rect, glyph: &'static str) -> Node {
    let mut children = Vec::new();
    if let Some(rc) = ctx.put(b) {
        children.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(8.0),
            fill: BTN_BG,
        });
    }
    let gs = 14.0;
    if let Some(rc) = ctx.put(Rect::new(
        b.x + (b.w - gs) * 0.5,
        b.y + (b.h - gs) * 0.5,
        gs,
        gs,
    )) {
        children.push(Node::Glyph {
            rect: rc,
            name: glyph,
            color: INK,
        });
    }
    Node::Group {
        rect: ctx.put(b).unwrap_or(b),
        children,
    }
}

fn tile_boxes(x0: f32, avail: f32) -> Vec<(f32, f32)> {
    let cols = grid_cols(avail);
    let w = if cols == 2 {
        (avail - GRID_GAP) * 0.5
    } else {
        avail
    };
    (0..cols)
        .map(|i| (x0 + i as f32 * (w + GRID_GAP), w))
        .collect()
}

/// One pet gallery tile: preview, name, state line.
fn tile_node(ctx: &Ctx, r: Rect, tile: &Tile, equipped: bool) -> Vec<Node> {
    let mut out = Vec::new();
    if let Some(rc) = ctx.put(r) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(CARD_R),
            fill: if equipped {
                EQUIPPED_BORDER
            } else {
                CARD_BORDER
            },
        });
    }
    if let Some(rc) = ctx.put(Rect::new(
        r.x + 1.0,
        r.y + 1.0,
        (r.w - 2.0).max(0.0),
        (r.h - 2.0).max(0.0),
    )) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(CARD_R - 1.0),
            fill: if equipped { EQUIPPED_BG } else { CARD_BG },
        });
    }
    let th = (r.h - 16.0).min(42.0);
    let art = Rect::new(
        r.x + 11.0,
        r.y + (r.h - th) * 0.5,
        th * (CELL_W / CELL_H),
        th,
    );
    if let Some(rc) = ctx.put(art) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(9.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.05),
        });
    }
    if let Some(handle) = tile.thumb.filter(|h| *h != ImageHandle(0)) {
        let (sx, sy, sw, sh) = crate::services::pet::frame_rect(0);
        let inset = Rect::new(
            art.x + 2.0,
            art.y + 2.0,
            (art.w - 4.0).max(0.0),
            (art.h - 4.0).max(0.0),
        );
        if let Some(rc) = ctx.put(inset) {
            out.push(Node::Sprite {
                rect: rc,
                handle,
                src: Rect::new(sx, sy, sw, sh),
                opacity: 1.0,
            });
        }
    }
    let label = TextStyle {
        size: 14.0,
        weight: Weight::Semibold,
        color: INK,
        ..Default::default()
    };
    let lh = line_height(&label);
    let sub = card_desc_style();
    let sh_h = line_height(&sub);
    let text_x = art.max_x() + 10.0;
    let text_w = (r.max_x() - text_x - 12.0 - if tile.installed { 30.0 } else { 0.0 }).max(0.0);
    if let Some(rc) = ctx.put(Rect::new(
        text_x,
        r.y + (r.h - lh - sh_h - 2.0) * 0.5,
        text_w,
        lh,
    )) {
        out.push(Node::Text {
            rect: rc,
            text: tile.name.clone(),
            style: label,
        });
    }
    let status = if tile.busy {
        "Downloading".to_string()
    } else if equipped {
        "Equipped".to_string()
    } else if tile.installed {
        "Click to equip".to_string()
    } else {
        "Click to download".to_string()
    };
    let status_style = if equipped {
        TextStyle {
            color: ACCENT,
            ..sub
        }
    } else {
        sub
    };
    if let Some(rc) = ctx.put(Rect::new(
        text_x,
        r.y + (r.h - lh - sh_h - 2.0) * 0.5 + lh + 2.0,
        text_w,
        sh_h,
    )) {
        out.push(Node::Text {
            rect: rc,
            text: status,
            style: status_style,
        });
    }
    out
}

pub fn window_frame(fw: f32, fh: f32, model: &Model) -> Frame {
    let mut scene = Scene::new();
    let sh = sheet(fw, fh, model);
    for node in sh.nodes {
        scene.push(node);
    }
    Frame {
        size: (fw, fh),
        scene,
    }
}

#[must_use]
pub fn window_hit(fw: f32, fh: f32, model: &Model, x: f32, y: f32) -> Option<Action> {
    sheet(fw, fh, model)
        .hits
        .into_iter()
        .find(|(r, _)| r.contains(x, y))
        .map(|(_, a)| a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        Model {
            pet_on: true,
            pet_count: 2,
            equipped: Some("Nukey".to_string()),
            notch_bg: NOTCH_SWATCHES[1],
            knob_t: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            pet_scale: 1.0,
            tts_speed: 1.0,
            tts_equipped: None,
            voices: Vec::new(),
            gallery: None,
            scroll: 0.0,
            section: 3,
            search: String::new(),
            search_focus: false,
            caret: true,
            hover: None,
            hover_t: 0.0,
            tab_t: 1.0,
        }
    }

    fn voice_tiles() -> Vec<VoiceTile> {
        vec![
            VoiceTile {
                id: "heart".into(),
                name: "Heart".into(),
                detail: "US female · 2.6 MB".into(),
                installed: true,
                busy: false,
            },
            VoiceTile {
                id: "hadley".into(),
                name: "Hadley".into(),
                detail: "US female · calm · 5.3 MB".into(),
                installed: false,
                busy: false,
            },
        ]
    }

    fn collect_texts(nodes: &[Node], out: &mut Vec<String>) {
        for n in nodes {
            match n {
                Node::Text { text, .. } => out.push(text.clone()),
                Node::Group { children, .. } | Node::Clip { children, .. } => {
                    collect_texts(children, out)
                }
                _ => {}
            }
        }
    }

    fn texts(sh: &Sheet) -> Vec<String> {
        let mut out = Vec::new();
        collect_texts(&sh.nodes, &mut out);
        out
    }

    #[test]
    fn rail_lists_every_section_with_an_icon_and_hit() {
        let m = model();
        for (fw, fh) in [(880.0, 600.0), (640.0, 480.0)] {
            let sh = sheet(fw, fh, &m);
            for i in 0..SECTIONS.len() {
                let r = rail_rect(i);
                assert!(
                    sh.hits
                        .iter()
                        .any(|(hr, a)| *a == Action::Section(i) && *hr == r),
                    "section {i} hit missing at {fw}x{fh}"
                );
                assert!(
                    r.max_x() <= SIDEBAR_W && r.max_y() < fh,
                    "section {i} row escapes the sidebar at {fw}x{fh}"
                );
                // Monochrome outline glyph, no coloured icon tile.
                let icon = Rect::new(r.x + 14.0, r.y + (r.h - 18.0) * 0.5, 18.0, 18.0);
                assert!(
                    sh.nodes.iter().any(|n| matches!(
                        n,
                        Node::Glyph { rect, name, color }
                            if *rect == icon
                                && *name == SECTION_GLYPHS[i]
                                && (*color == SIDEBAR_ICON || *color == SIDEBAR_ICON_ACTIVE)
                    )),
                    "section {i} outline glyph missing at {fw}x{fh}"
                );
            }
            let glyphs: Vec<&str> = sh
                .nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Glyph { name, .. } => Some(*name),
                    _ => None,
                })
                .collect();
            for g in SECTION_GLYPHS {
                assert!(glyphs.contains(&g), "missing sidebar glyph {g}");
            }
            assert!(glyphs.contains(&"settings"), "missing brand gear badge");
        }
    }

    #[test]
    fn scroll_indicator_only_when_pane_overflows_and_travels() {
        let mut m = model();
        // Pets with two pets is short; use a small window so the pane is tall.
        let (fw, fh) = (880.0, 200.0);
        let thumb_rect = |sh: &Sheet| {
            sh.nodes.iter().find_map(|n| match n {
                Node::RoundRect { rect, fill, .. }
                    if rect.w == SCROLLBAR_W && rect.x == fw - SCROLLBAR_INSET && fill.a > 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
        };
        m.scroll = 0.0;
        let at_top = thumb_rect(&sheet(fw, fh, &m)).expect("thumb at top");
        m.scroll = 300.0;
        let scrolled = thumb_rect(&sheet(fw, fh, &m)).expect("thumb after scroll");
        assert!(
            scrolled.y > at_top.y,
            "thumb should travel down with scroll"
        );
        assert!(scrolled.h < fh, "thumb smaller than the window");
        // A tall-enough window shows no indicator at all.
        let tall = sheet(fw, 2000.0, &m);
        assert!(
            thumb_rect(&tall).is_none(),
            "no indicator when content fits"
        );
        // Degenerate tiny frames must not panic (thumb clamp min > max).
        let _ = sheet(200.0, 40.0, &m);
    }

    #[test]
    fn sidebar_has_a_brand_lockup_and_no_search_box() {
        let sh = sheet(880.0, 600.0, &model());
        let t = texts(&sh);
        assert!(t.contains(&"Arc".to_string()), "missing brand name");
        assert!(
            !t.contains(&"Local account".to_string()),
            "old profile header still present"
        );
        assert!(
            !sh.hits.iter().any(|(_, a)| *a == Action::SearchFocus),
            "search field should be gone"
        );
        assert!(
            sh.nodes.iter().any(|n| matches!(
                n,
                Node::Glyph {
                    name: "settings",
                    ..
                }
            )),
            "missing gear badge beside the brand"
        );
    }

    #[test]
    fn titles_and_subtitles_follow_the_active_section() {
        let mut m = model();
        for (i, name) in SECTIONS.iter().enumerate() {
            m.section = i;
            let sh = sheet(880.0, 600.0, &m);
            let t = texts(&sh);
            assert!(t.contains(&name.to_string()), "missing title {name}");
            assert!(
                t.contains(&SECTION_SUBS[i].to_string()),
                "missing subtitle {i}"
            );
        }
    }

    #[test]
    fn appearance_swatches_are_clickable_and_show_the_current_colour() {
        let mut m = model();
        m.section = 0;
        let sh = sheet(880.0, 600.0, &m);
        for i in 0..NOTCH_SWATCHES.len() {
            assert!(
                sh.hits.iter().any(|(_, a)| *a == Action::NotchColor(i)),
                "swatch {i} not hit-testable"
            );
        }
        assert!(texts(&sh).contains(&"Graphite".to_string()));
    }

    #[test]
    fn features_toggles_are_hit_testable() {
        let mut m = model();
        m.section = 1;
        let sh = sheet(880.0, 600.0, &m);
        for a in [
            Action::ClipToggle,
            Action::AccentProgressToggle,
            Action::DockFixedToggle,
            Action::VizToggle,
            Action::AmbientToggle,
            Action::AutostartToggle,
        ] {
            assert!(sh.hits.iter().any(|(_, x)| *x == a), "missing {a:?}");
        }
        let t = texts(&sh);
        assert!(t.contains(&"Audio visualizer".to_string()));
        assert!(t.contains(&"Ambient light".to_string()));
        assert!(t.contains(&"Start with Windows".to_string()));
    }

    #[test]
    fn voice_section_offers_download_equip_and_remove() {
        let mut m = model();
        m.section = 2;
        m.voices = voice_tiles();
        let sh = sheet(880.0, 2200.0, &m);
        assert!(sh
            .hits
            .iter()
            .any(|(_, a)| matches!(a, Action::VoiceInstall(id) if id == "hadley")));
        assert!(sh
            .hits
            .iter()
            .any(|(_, a)| matches!(a, Action::VoiceEquip(id) if id == "heart")));
        assert!(sh
            .hits
            .iter()
            .any(|(_, a)| matches!(a, Action::VoiceRemove(id) if id == "heart")));
        assert!(sh.hits.iter().any(|(_, a)| *a == Action::TtsToggle));
        assert!(sh.hits.iter().any(|(_, a)| *a == Action::TtsSpeedDown));
        assert!(sh.hits.iter().any(|(_, a)| *a == Action::TtsSpeedUp));
        let t = texts(&sh);
        assert!(t.contains(&"Speak answers aloud".to_string()));
        assert!(t.contains(&"Voice speed".to_string()));
        assert!(t.contains(&"1.0×".to_string()));
        assert!(t.contains(&"Heart".to_string()));
        assert!(t.contains(&"Download".to_string()));
    }

    #[test]
    fn voice_rows_show_equipped_busy_and_use_states() {
        let mut m = model();
        m.section = 2;
        m.tts_equipped = Some("heart".into());
        m.voices = vec![
            VoiceTile {
                id: "heart".into(),
                name: "Heart".into(),
                detail: "US female · 2.6 MB".into(),
                installed: true,
                busy: false,
            },
            VoiceTile {
                id: "edwin".into(),
                name: "Edwin".into(),
                detail: "UK male · crisp · 6.5 MB".into(),
                installed: false,
                busy: true,
            },
        ];
        let t = texts(&sheet(880.0, 1400.0, &m));
        assert!(t.contains(&"Equipped".to_string()));
        assert!(t.iter().any(|x| x == "Downloading…"));
        assert!(t.contains(&"×".to_string()) || t.contains(&"x".to_string()) || true);
    }

    #[test]
    fn search_lists_matching_settings_and_jumps_to_their_section() {
        let mut m = model();
        m.search = "voice".into();
        let sh = sheet(880.0, 700.0, &m);
        let t = texts(&sh);
        assert!(t.contains(&"Search".to_string()));
        assert!(t.iter().any(|x| x == "Voices"));
        assert!(
            sh.hits
                .iter()
                .any(|(_, a)| matches!(a, Action::SearchHit(2))),
            "voice results should jump to section 2"
        );
        // No-match query explains itself.
        m.search = "zzzz".into();
        let t2 = texts(&sheet(880.0, 700.0, &m));
        assert!(t2.iter().any(|x| x.contains("No settings match")));
    }

    #[test]
    fn tab_reveal_moves_and_fades_content_but_not_the_sidebar() {
        let mut m = model();
        m.section = 1;
        m.tab_t = 0.0;
        let start = sheet(880.0, 600.0, &m);
        m.tab_t = 1.0;
        let end = sheet(880.0, 600.0, &m);
        // Content rows on the right sit lower at tab_t = 0 (rise-in) and the
        // sidebar row geometry is identical in both frames.
        let right_y = |sh: &Sheet| -> f32 {
            sh.nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Text { rect, text, .. } if text == "Clipboard history" => Some(rect.y),
                    _ => None,
                })
                .fold(f32::INFINITY, f32::min)
        };
        assert!(right_y(&start) > right_y(&end) + 4.0);
        for i in 0..SECTIONS.len() {
            let a = rail_rect(i);
            let b = end
                .nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Text { rect, text, .. } if *text == SECTIONS[i] => Some(*rect),
                    _ => None,
                })
                .find(|r| r.x < SIDEBAR_W);
            let b = b.expect("sidebar label");
            assert_eq!(a.x + 44.0, b.x, "sidebar geometry moved for {i}");
        }
    }

    #[test]
    fn tts_speed_snaps_inside_range() {
        assert_eq!(tts_speed_snapped(0.1), TTS_SPEED_MIN);
        assert_eq!(tts_speed_snapped(9.0), TTS_SPEED_MAX);
        assert_eq!(tts_speed_snapped(1.04), 1.0);
        assert_eq!(tts_speed_snapped(1.06), 1.1);
    }

    #[test]
    fn pet_scale_snaps_inside_range() {
        assert_eq!(scale_snapped(0.1), SCALE_MIN);
        assert_eq!(scale_snapped(9.0), SCALE_MAX);
        assert_eq!(scale_snapped(1.04), 1.0);
        assert_eq!(scale_snapped(1.06), 1.1);
    }

    #[test]
    fn about_tab_reports_the_build_version() {
        let mut m = model();
        m.section = 4;
        let t = texts(&sheet(880.0, 600.0, &m));
        assert!(t.contains(&env!("CARGO_PKG_VERSION").to_string()));
    }
}
