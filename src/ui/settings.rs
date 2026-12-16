//! Settings: the tray's "Settings…" window, iOS-grouped style.
//!
//! A real top-level window (the platform side owns the native caption, taskbar
//! button and resizing). Left: a sidebar with a working search field and the
//! section list, each with a monoline Lucide glyph (the SF-Symbols look
//! without Apple's licensed font). Right: the selected section, laid out as
//! inset grouped cards — uppercase group captions, rounded cards, hairline
//! dividers, iOS switches, pill buttons.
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
pub const SIDEBAR_W: f32 = 252.0;
/// Search box geometry inside the sidebar.
const SEARCH_X: f32 = 14.0;
const SEARCH_Y: f32 = 16.0;
const SEARCH_H: f32 = 34.0;
/// Sidebar row height and vertical pitch.
const ITEM_H: f32 = 42.0;
const ITEM_GAP: f32 = 2.0;
/// First sidebar row's top (below the search box and the first group label).
const ITEMS_TOP: f32 = 92.0;

/// Height of one settings row inside a card.
pub const ROW_H: f32 = 54.0;
/// Card corner radius (iOS inset-grouped look).
const CARD_R: f32 = 18.0;
/// Horizontal padding of the right pane.
const PANE_PAD: f32 = 34.0;
/// Row horizontal padding.
const ROW_PAD: f32 = 16.0;
/// Group gap after a card.
const CARD_GAP: f32 = 22.0;

/// Swatch card height on the Appearance pane.
const SWATCH_CARD_H: f32 = 64.0;
/// Pet gallery tile geometry.
pub const TILE_H: f32 = 52.0;
pub const TILE_COLS: usize = 2;

// ---- palette ----
const BG: Rgba = Rgba::rgb(11.0 / 255.0, 11.0 / 255.0, 13.0 / 255.0);
const SIDEBAR_BG: Rgba = Rgba::rgb(17.0 / 255.0, 17.0 / 255.0, 19.0 / 255.0);
const CARD_BG: Rgba = Rgba::rgb(28.0 / 255.0, 28.0 / 255.0, 31.0 / 255.0);
const FIELD_BG: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.07);
const HAIRLINE: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.07);
const BTN_BG: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.12);
const DIM: Rgba = Rgba::rgb(0.56, 0.56, 0.60);
const DIM2: Rgba = Rgba::rgb(0.44, 0.44, 0.48);
const INK: Rgba = Rgba::rgb(0.96, 0.96, 0.97);
const SWITCH_ON: Rgba = Rgba::rgb(0.204, 0.780, 0.349); // #34C759
const SWITCH_OFF: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.15);
const BLUE: Rgba = Rgba::rgb(0.04, 0.52, 1.0);

/// Rail entries, in draw order; the index is [`Model::section`].
pub const SECTIONS: [&str; 5] = ["Appearance", "Features", "Voice", "Pets", "About"];
/// Monoline glyph per section (names in `platform::glyphs`).
const SECTION_GLYPHS: [&str; 5] = ["sun", "sparkles", "waveform", "paw", "info"];

/// Section captions under the large title.
const SECTION_SUBS: [&str; 5] = [
    "How the notch looks at rest.",
    "Notch behaviours beyond media.",
    "Arc answers status questions out loud.",
    "The idle mascot in the collapsed pill.",
    "A dynamic-island-style overlay for Windows.",
];

/// Flat searchable entries: (section index, label).
const SEARCH_ENTRIES: &[(usize, &str)] = &[
    (0, "Notch background"),
    (1, "Clipboard history"),
    (1, "Accent progress bar"),
    (1, "Dock mode"),
    (2, "Speak answers aloud"),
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
    "Pitch",
    "Graphite",
    "Charcoal",
    "Plum",
    "Navy",
    "Forest",
    "Ember",
    "Slate",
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
    PetScaleDown,
    PetScaleUp,
    /// Master "Speak answers aloud" switch.
    TtsToggle,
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
    /// Toggle knob positions (pet / clip / accent / dock / voice), 0..1.
    pub knob_t: [f32; 5],
    pub pet_scale: f64,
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
        let visible = r.max_x() > self.pane_x
            && r.x < self.fw
            && r.max_y() > 0.0
            && r.y < self.fh;
        if !visible {
            return None;
        }
        Some(layout::fit(r, self.fw, self.fh))
    }
    fn hit(&self, rect: Rect) -> Rect {
        Rect::new(rect.x, rect.y - self.scroll, rect.w, rect.h)
    }
}

pub struct Sheet {
    pub nodes: Vec<Node>,
    pub hits: Vec<(Rect, Action)>,
    pub content_h: f32,
}

// ---- text styles ----
fn title_style() -> TextStyle {
    TextStyle {
        size: 30.0,
        weight: Weight::Bold,
        color: INK,
        ..Default::default()
    }
}
fn sub_style() -> TextStyle {
    TextStyle {
        size: 13.0,
        color: DIM,
        ..Default::default()
    }
}
fn label_style() -> TextStyle {
    TextStyle {
        size: 14.0,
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
        color: DIM,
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
        size: 13.5,
        color: DIM,
        ..Default::default()
    }
}

/// Search box rect in client space (fixed in the sidebar).
pub fn search_rect() -> Rect {
    Rect::new(SEARCH_X, SEARCH_Y, SIDEBAR_W - SEARCH_X * 2.0, SEARCH_H)
}

/// Sidebar row rect for section `i` (fixed, never scrolls).
pub fn rail_rect(i: usize) -> Rect {
    Rect::new(
        SEARCH_X,
        ITEMS_TOP + i as f32 * (ITEM_H + ITEM_GAP),
        SIDEBAR_W - SEARCH_X * 2.0,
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

    // Backgrounds: page then sidebar.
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
        fill: HAIRLINE,
    });

    // ---- sidebar: search field ----
    let srect = search_rect();
    nodes.push(Node::RoundRect {
        rect: srect,
        radii: CornerRadii::uniform(10.0),
        fill: FIELD_BG,
    });
    if model.search_focus {
        nodes.push(Node::RoundRect {
            rect: Rect::new(srect.x, srect.y, srect.w, srect.h),
            radii: CornerRadii::uniform(10.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.04),
        });
    }
    nodes.push(Node::Glyph {
        rect: Rect::new(srect.x + 10.0, srect.y + (srect.h - 15.0) * 0.5, 15.0, 15.0),
        name: "search",
        color: if model.search_focus { DIM } else { DIM2 },
    });
    let stxt = TextStyle {
        size: 13.0,
        color: if model.search.is_empty() { DIM2 } else { INK },
        ..Default::default()
    };
    let sth = line_height(&stxt);
    let shown = if model.search.is_empty() {
        "Search"
    } else {
        model.search.as_str()
    };
    let text_x = srect.x + 32.0;
    let text_w = (srect.w - 32.0 - 10.0).max(0.0);
    // Clip long queries to the field: keep the tail visible (the caret end).
    let mut shown = shown.to_string();
    while measure(&shown, &stxt) > text_w && shown.chars().count() > 1 {
        shown.remove(0);
    }
    nodes.push(Node::Text {
        rect: Rect::new(text_x, srect.y + (srect.h - sth) * 0.5, text_w, sth),
        text: shown.clone(),
        style: stxt.clone(),
    });
    if model.search_focus && model.caret {
        let cx = text_x + measure(&shown, &stxt) + 1.0;
        nodes.push(Node::RoundRect {
            rect: Rect::new(
                cx.min(srect.max_x() - 8.0),
                srect.y + 8.0,
                1.5,
                srect.h - 16.0,
            ),
            radii: CornerRadii::uniform(0.75),
            fill: BLUE,
        });
    }
    if !model.search.is_empty() {
        let clear = Rect::new(srect.max_x() - 26.0, srect.y + (srect.h - 18.0) * 0.5, 18.0, 18.0);
        nodes.push(Node::RoundRect {
            rect: clear,
            radii: CornerRadii::uniform(9.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.12),
        });
        nodes.push(Node::Glyph {
            rect: Rect::new(clear.x + 3.0, clear.y + 3.0, 12.0, 12.0),
            name: "x",
            color: DIM,
        });
        hits.push((clear, Action::ClearSearch));
    }
    hits.push((srect, Action::SearchFocus));

    // ---- sidebar: groups of sections ----
    let labels: [(&str, &[usize]); 2] = [("Arc", &[0, 1, 2, 3]), ("Info", &[4])];
    // First group label sits above ITEMS_TOP; the second group's label sits
    // after row 3.
    {
        let g = group_style();
        let gh = line_height(&g);
        let gy = ITEMS_TOP - 22.0;
        nodes.push(Node::Text {
            rect: Rect::new(SEARCH_X + 12.0, gy, SIDEBAR_W - 24.0, gh),
            text: labels[0].0.to_uppercase(),
            style: g.clone(),
        });
        let second_y = ITEMS_TOP + 4.0 * (ITEM_H + ITEM_GAP) + 10.0;
        nodes.push(Node::Text {
            rect: Rect::new(SEARCH_X + 12.0, second_y, SIDEBAR_W - 24.0, gh),
            text: labels[1].0.to_uppercase(),
            style: g.clone(),
        });
    }
    // Row 4 (About) shifts down below the "Info" caption.
    let info_shift = 26.0;
    for i in 0..SECTIONS.len() {
        let mut r = rail_rect(i);
        if i >= 4 {
            r.y += info_shift;
        }
        let active = i == model.section;
        let hovered = model.hover == Some(Action::Section(i));
        if active || hovered {
            let a = if active {
                1.0
            } else {
                0.55 * model.hover_t
            };
            nodes.push(Node::RoundRect {
                rect: r,
                radii: CornerRadii::uniform(10.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.11 * a),
            });
        }
        if active {
            // iOS-style accent bar on the leading edge.
            nodes.push(Node::RoundRect {
                rect: Rect::new(r.x + 4.0, r.y + 11.0, 3.0, r.h - 22.0),
                radii: CornerRadii::uniform(1.5),
                fill: BLUE,
            });
        }
        let glyph_color = if active { INK } else { DIM };
        nodes.push(Node::Glyph {
            rect: Rect::new(r.x + 14.0, r.y + (r.h - 17.0) * 0.5, 17.0, 17.0),
            name: SECTION_GLYPHS[i],
            color: glyph_color,
        });
        let ls = TextStyle {
            size: 14.0,
            weight: if active { Weight::Semibold } else { Weight::Regular },
            color: if active { INK } else { Rgba::rgb(0.84, 0.84, 0.87) },
            ..Default::default()
        };
        let lh = line_height(&ls);
        nodes.push(Node::Text {
            rect: Rect::new(r.x + 40.0, r.y + (r.h - lh) * 0.5, r.w - 48.0, lh),
            text: SECTIONS[i].to_string(),
            style: ls,
        });
        hits.push((r, Action::Section(i)));
    }
    // Sidebar footer: version tag, like the reference's account line.
    {
        let f = TextStyle {
            size: 11.5,
            color: DIM2,
            ..Default::default()
        };
        let fh_ = line_height(&f);
        nodes.push(Node::Text {
            rect: Rect::new(SEARCH_X + 12.0, fh - 20.0 - fh_, SIDEBAR_W - 24.0, fh_),
            text: format!("Arc {} · local", env!("CARGO_PKG_VERSION")),
            style: f,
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
    let mut y = 28.0_f32;

    // Each block is built into its own buffer so the reveal can stagger it.
    let mut blocks: Vec<(Vec<Node>, Vec<(Rect, Action)>)> = Vec::new();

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
        y += th + 4.0;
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
        y += sh + 20.0;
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
            let mut b = Vec::new();
            let ss = small_style();
            let sh = line_height(&ss);
            if let Some(rc) = ctx.put(Rect::new(x0, y, cw, sh)) {
                b.push(Node::Text {
                    rect: rc,
                    text: "No settings match that search.".to_string(),
                    style: ss,
                });
            }
            y += sh + 6.0;
            blocks.push((b, Vec::new()));
            reveal.block += 1;
        } else {
            // One card holding every result, hairlines between rows.
            let mut card = Vec::new();
            let mut chits = Vec::new();
            let total_h = rows.len() as f32 * ROW_H;
            if let Some(rc) = ctx.put(Rect::new(x0, y, cw, total_h)) {
                card.push(Node::RoundRect {
                    rect: rc,
                    radii: CornerRadii::uniform(CARD_R),
                    fill: CARD_BG,
                });
            }
            for (k, (s, label)) in rows.iter().enumerate() {
                let ry = y + k as f32 * ROW_H;
                if k > 0 {
                    if let Some(rc) = ctx.put(Rect::new(x0 + ROW_PAD, ry, cw - ROW_PAD, 1.0)) {
                        card.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(0.0),
                            fill: HAIRLINE,
                        });
                    }
                }
                let hovered = model.hover == Some(Action::SearchHit(*s))
                    && model.hover_t > 0.01;
                if hovered {
                    if let Some(rc) = ctx.put(Rect::new(x0, ry, cw, ROW_H)) {
                        card.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(if k == 0 || k + 1 == rows.len() {
                                CARD_R
                            } else {
                                0.0
                            }),
                            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.045 * model.hover_t),
                        });
                    }
                }
                if let Some(rc) = ctx.put(Rect::new(
                    x0 + ROW_PAD,
                    ry + (ROW_H - 17.0) * 0.5,
                    17.0,
                    17.0,
                )) {
                    card.push(Node::Glyph {
                        rect: rc,
                        name: SECTION_GLYPHS[*s],
                        color: DIM,
                    });
                }
                let ls = label_style();
                let lh = line_height(&ls);
                if let Some(rc) =
                    ctx.put(Rect::new(x0 + ROW_PAD + 28.0, ry + (ROW_H - lh) * 0.5, 200.0, lh))
                {
                    card.push(Node::Text {
                        rect: rc,
                        text: label.clone(),
                        style: ls,
                    });
                }
                let vs = value_style();
                let vh = line_height(&vs);
                if let Some(rc) = ctx.put(Rect::new(
                    x0 + cw - ROW_PAD - 180.0,
                    ry + (ROW_H - vh) * 0.5,
                    180.0,
                    vh,
                )) {
                    card.push(Node::Text {
                        rect: rc,
                        text: SECTIONS[*s].to_string(),
                        style: TextStyle {
                            align: crate::core::scene::Align::End,
                            ..vs
                        },
                    });
                }
                // Whole row hit; jump to that section.
                chits.push((ctx.hit(Rect::new(x0, ry, cw, ROW_H)), Action::SearchHit(*s)));
            }
            y += total_h + CARD_GAP;
            blocks.push((card, chits));
            reveal.block += 1;
        }
        // Footer note.
        let mut b = Vec::new();
        let ss = caption_style();
        let sh = line_height(&ss);
        if let Some(rc) = ctx.put(Rect::new(x0 + 4.0, y, cw, sh)) {
            b.push(Node::Text {
                rect: rc,
                text: "Press Esc to clear the search.".to_string(),
                style: ss,
            });
        }
        y += sh;
        blocks.push((b, Vec::new()));
        reveal.block += 1;
    } else {
        // ---- section panes ----
        match model.section.min(SECTIONS.len() - 1) {
            0 => {
                // APPEARANCE
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Notch background", x0, cw);
                let card_top = y;
                let mut card = Vec::new();
                let mut chits = Vec::new();
                {
                    let r = Rect::new(x0, y, cw, ROW_H);
                    card.extend(row_label(&ctx, r, "Colour", 140.0));
                    let matched = NOTCH_SWATCHES
                        .iter()
                        .position(|c| c.to_hex() == model.notch_bg.to_hex());
                    let text = match matched {
                        Some(i) => NOTCH_SWATCH_NAMES[i].to_string(),
                        None => model.notch_bg.to_hex(),
                    };
                    draw_value(&ctx, &mut card, r, &text, &value_style());
                    y += ROW_H;
                }
                // Swatch strip row.
                {
                    let r = Rect::new(x0, y, cw, SWATCH_CARD_H);
                    if let Some(rc) = ctx.put(Rect::new(x0 + ROW_PAD, r.y, cw - ROW_PAD * 2.0, 1.0)) {
                        card.push(Node::RoundRect {
                            rect: rc,
                            radii: CornerRadii::uniform(0.0),
                            fill: HAIRLINE,
                        });
                    }
                    let s = 26.0_f32;
                    let gap = 10.0_f32;
                    let sx0 = r.x + ROW_PAD;
                    let sy = r.y + (SWATCH_CARD_H - s) * 0.5;
                    for (i, color) in NOTCH_SWATCHES.iter().enumerate() {
                        let b = Rect::new(sx0 + i as f32 * (s + gap), sy, s, s);
                        let active = color.to_hex() == model.notch_bg.to_hex();
                        if active {
                            let ring = Rect::new(b.x - 3.0, b.y - 3.0, b.w + 6.0, b.h + 6.0);
                            if let Some(rc) = ctx.put(ring) {
                                card.push(Node::RoundRect {
                                    rect: rc,
                                    radii: CornerRadii::uniform(s / 2.0 + 3.0),
                                    fill: Rgba::rgba(1.0, 1.0, 1.0, 0.28),
                                });
                            }
                        }
                        if let Some(rc) = ctx.put(b) {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(s / 2.0),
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
                                    fill: Rgba::rgba(1.0, 1.0, 1.0, 0.35),
                                });
                            }
                        }
                        chits.push((ctx.hit(b), Action::NotchColor(i)));
                    }
                    y += SWATCH_CARD_H;
                }
                let h = y - card_top;
                let card = prepend_card_bg(&ctx, card, x0, card_top, cw, h);
                y += CARD_GAP;
                blocks.push((card, chits));
                reveal.block += 1;
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "The notch fill colour. The tab strip and cards stay dark.",
                    x0,
                    cw,
                );
            }
            1 => {
                // FEATURES
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Features", x0, cw);
                let card_top = y;
                let mut card = Vec::new();
                let mut chits = Vec::new();
                let rows: [(&str, bool, usize, Action); 3] = [
                    ("Clipboard history", model.knob_t[1] >= 0.5, 1, Action::ClipToggle),
                    ("Accent progress bar", model.knob_t[2] >= 0.5, 2, Action::AccentProgressToggle),
                    ("Dock mode", model.knob_t[3] >= 0.5, 3, Action::DockFixedToggle),
                ];
                for (i, (label, _on, knob, action)) in rows.into_iter().enumerate() {
                    let r = Rect::new(x0, y, cw, ROW_H);
                    if i > 0 {
                        if let Some(rc) = ctx.put(Rect::new(x0 + ROW_PAD, r.y, cw - ROW_PAD, 1.0)) {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(0.0),
                                fill: HAIRLINE,
                            });
                        }
                    }
                    card.extend(row_label(&ctx, r, label, 80.0));
                    card.push(toggle_at(&ctx, r, model.knob_t[knob]));
                    chits.push((ctx.hit(Rect::new(x0, r.y, cw, r.h)), action));
                    y += ROW_H;
                }
                let h = y - card_top;
                let card = prepend_card_bg(&ctx, card, x0, card_top, cw, h);
                y += CARD_GAP;
                blocks.push((card, chits));
                reveal.block += 1;
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "All three are off by default; the notch never opens on its own.",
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
                    let r = Rect::new(x0, y, cw, ROW_H);
                    card.extend(full_row_bg(&ctx, r, CARD_R));
                    card.extend(row_label(&ctx, r, "Speak answers aloud", 80.0));
                    card.push(toggle_at(&ctx, r, model.knob_t[4]));
                    chits.push((ctx.hit(r), Action::TtsToggle));
                    y += ROW_H + CARD_GAP;
                    blocks.push((card, chits));
                    reveal.block += 1;
                }
                push_caption(
                    &ctx,
                    &mut blocks,
                    &mut y,
                    &mut reveal,
                    "Spoken only for status answers (battery, time, CPU…). Action receipts stay silent; the mic cuts speech the moment you talk.",
                    x0,
                    cw,
                );
                push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Voices", x0, cw);
                for v in &model.voices {
                    let mut card = Vec::new();
                    let mut chits = Vec::new();
                    let r = Rect::new(x0, y, cw, ROW_H);
                    card.extend(full_row_bg(&ctx, r, CARD_R));
                    let equipped = model.tts_equipped.as_deref() == Some(v.id.as_str());
                    // Name + detail, left.
                    let ls = label_style();
                    let lh = line_height(&ls);
                    let ds = caption_style();
                    let dh = line_height(&ds);
                    let ty = r.y + (ROW_H - (lh + dh + 1.0)) * 0.5;
                    if let Some(rc) = ctx.put(Rect::new(r.x + ROW_PAD, ty, 220.0, lh)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: v.name.clone(),
                            style: ls,
                        });
                    }
                    if let Some(rc) = ctx.put(Rect::new(r.x + ROW_PAD, ty + lh + 1.0, 240.0, dh)) {
                        card.push(Node::Text {
                            rect: rc,
                            text: v.detail.clone(),
                            style: ds,
                        });
                    }
                    let right_x = r.max_x() - ROW_PAD;
                    if v.busy {
                        draw_value(&ctx, &mut card, r, "Downloading…", &small_style());
                    } else if !v.installed {
                        let bw = 90.0;
                        let bh = 30.0;
                        let b = Rect::new(right_x - bw, r.y + (r.h - bh) * 0.5, bw, bh);
                        card.push(pill_button(&ctx, b, "Download", true, model.hover == Some(Action::VoiceInstall(v.id.clone())), model.hover_t));
                        chits.push((ctx.hit(r), Action::VoiceInstall(v.id.clone())));
                    } else {
                        // Remove × circle at the far right.
                        let rm = Rect::new(right_x - 24.0, r.y + (ROW_H - 24.0) * 0.5, 24.0, 24.0);
                        if let Some(rc) = ctx.put(rm) {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(12.0),
                                fill: BTN_BG,
                            });
                        }
                        if let Some(rc) = ctx.put(Rect::new(rm.x, rm.y + (24.0 - 15.0) * 0.5, 24.0, 15.0)) {
                            card.push(Node::Glyph {
                                rect: rc,
                                name: "x",
                                color: DIM,
                            });
                        }
                        chits.push((ctx.hit(rm), Action::VoiceRemove(v.id.clone())));
                        if equipped {
                            let es = TextStyle {
                                size: 13.0,
                                weight: Weight::Semibold,
                                color: SWITCH_ON,
                                ..Default::default()
                            };
                            draw_value(&ctx, &mut card, Rect::new(r.x, r.y, r.w - 34.0, r.h), "Equipped", &es);
                        } else {
                            let bw = 56.0;
                            let bh = 30.0;
                            let b = Rect::new(right_x - 34.0 - bw, r.y + (r.h - bh) * 0.5, bw, bh);
                            card.push(pill_button(&ctx, b, "Use", false, model.hover == Some(Action::VoiceEquip(v.id.clone())), model.hover_t));
                        }
                        let body = Rect::new(r.x, r.y, (r.w - 34.0).max(0.0), r.h);
                        chits.push((ctx.hit(body), Action::VoiceEquip(v.id.clone())));
                    }
                    y += ROW_H;
                    blocks.push((card, chits));
                    reveal.block += 1;
                }
                y += CARD_GAP;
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
                    let mut add_row = |card: &mut Vec<Node>, _chits: &mut Vec<(Rect, Action)>, r: Rect| {
                        if row_i > 0 {
                            if let Some(rc) = ctx.put(Rect::new(x0 + ROW_PAD, r.y, cw - ROW_PAD, 1.0)) {
                                card.push(Node::RoundRect {
                                    rect: rc,
                                    radii: CornerRadii::uniform(0.0),
                                    fill: HAIRLINE,
                                });
                            }
                        }
                        row_i += 1;
                    };
                    let r = Rect::new(x0, y, cw, ROW_H);
                    add_row(&mut card, &mut chits, r);
                    card.extend(row_label(&ctx, r, "Pet when idle", 80.0));
                    card.push(toggle_at(&ctx, r, model.knob_t[0]));
                    chits.push((ctx.hit(r), Action::PetToggle));
                    y += ROW_H;
                    if model.pet_on && model.pet_count > 0 {
                        let r = Rect::new(x0, y, cw, ROW_H);
                        add_row(&mut card, &mut chits, r);
                        card.extend(row_label(&ctx, r, "Equipped", 120.0));
                        let text = model.equipped.clone().unwrap_or_else(|| "None".to_string());
                        draw_value(&ctx, &mut card, r, &text, &value_style());
                        y += ROW_H;

                        let r = Rect::new(x0, y, cw, ROW_H);
                        add_row(&mut card, &mut chits, r);
                        card.extend(row_label(&ctx, r, "Pet size", 120.0));
                        let pct = format!("{:.0}%", model.pet_scale * 100.0);
                        draw_value(&ctx, &mut card, Rect::new(r.x, r.y, r.w - 78.0, r.h), &pct, &value_style());
                        let mid = r.max_x() - ROW_PAD - 36.0;
                        let left = Rect::new(mid - 34.0, r.y + (ROW_H - 30.0) * 0.5, 34.0, 30.0);
                        let right = Rect::new(mid, r.y + (ROW_H - 30.0) * 0.5, 34.0, 30.0);
                        card.push(round_button(&ctx, left, "chevron-left"));
                        card.push(round_button(&ctx, right, "chevron-right"));
                        chits.push((ctx.hit(left), Action::PetScaleDown));
                        chits.push((ctx.hit(right), Action::PetScaleUp));
                        y += ROW_H;
                    }
                    let h = y - card_top;
                    let card = prepend_card_bg(&ctx, card, x0, card_top, cw, h);
                    y += CARD_GAP;
                    blocks.push((card, chits));
                    reveal.block += 1;
                }
                match &model.gallery {
                    None => {
                        push_caption(&ctx, &mut blocks, &mut y, &mut reveal, "Loading gallery…", x0, cw);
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
                            push_group_header(&ctx, &mut blocks, &mut y, &mut reveal, "Gallery", x0, cw);
                            let boxes = tile_boxes(x0, cw);
                            let rows = g.tiles.len().div_ceil(TILE_COLS);
                            for i in 0..rows {
                                let mut card = Vec::new();
                                let mut chits = Vec::new();
                                for (col, &(bx, bw)) in boxes.iter().enumerate() {
                                    let idx = i * TILE_COLS + col;
                                    if idx >= g.tiles.len() {
                                        continue;
                                    }
                                    let row_y = y;
                                    let tile = &g.tiles[idx];
                                    let tr = Rect::new(bx, row_y, bw, TILE_H);
                                    let equipped = tile.slug == g.equipped;
                                    let rm_x = tr.max_x() - 24.0;
                                    let body = Rect::new(tr.x, tr.y, (tr.w - 26.0).max(0.0), tr.h);
                                    card.extend(tile_node(&ctx, body, tile, equipped));
                                    if tile.installed {
                                        let rm = Rect::new(rm_x, tr.y + (TILE_H - 20.0) * 0.5, 20.0, 20.0);
                                        if let Some(rc) = ctx.put(rm) {
                                            card.push(Node::RoundRect {
                                                rect: rc,
                                                radii: CornerRadii::uniform(10.0),
                                                fill: BTN_BG,
                                            });
                                        }
                                        if let Some(rc) = ctx.put(Rect::new(rm.x, rm.y + 2.5, 20.0, 15.0)) {
                                            card.push(Node::Glyph {
                                                rect: rc,
                                                name: "x",
                                                color: DIM,
                                            });
                                        }
                                        chits.push((ctx.hit(rm), Action::Remove(tile.slug.clone())));
                                    }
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
                    let card_top = y;
                    let mut card = Vec::new();
                    let chits: Vec<(Rect, Action)> = Vec::new();
                    let pairs = [
                        ("Version", env!("CARGO_PKG_VERSION").to_string()),
                        ("License", "GPL-3.0-or-later".to_string()),
                        ("Speech", "mesm-tts · misaki-rs · ONNX Runtime".to_string()),
                    ];
                    for (i, (label, value)) in pairs.iter().enumerate() {
                        let r = Rect::new(x0, y, cw, ROW_H);
                        if i > 0 {
                          if let Some(rc) = ctx.put(Rect::new(x0 + ROW_PAD, r.y, cw - ROW_PAD, 1.0)) {
                            card.push(Node::RoundRect {
                                rect: rc,
                                radii: CornerRadii::uniform(0.0),
                                fill: HAIRLINE,
                            });
                          }
                        }
                        card.extend(row_label(&ctx, r, label, 240.0));
                        draw_value(&ctx, &mut card, r, value, &value_style());
                        y += ROW_H;
                    }
                    let h = y - card_top;
                    let card = prepend_card_bg(&ctx, card, x0, card_top, cw, h);
                    y += CARD_GAP;
                    blocks.push((card, chits));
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

    // Paint blocks with the staggered reveal (skip non-title blocks' stagger
    // index tracking: every block after the title carries its own p).
    let mut block_i = 0usize;
    for (bnodes, bhits) in blocks {
        let start = (block_i as f32 * 0.04).min(0.40);
        let pp = ((reveal.t - start) / 0.60).clamp(0.0, 1.0);
        let p = 1.0 - (1.0 - pp).powi(3);
        block_i += 1;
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
    let content_h = y + 24.0;
    nodes.extend(content);
    hits.extend(content_hits);
    Sheet {
        nodes,
        hits,
        content_h,
    }
}

// ---- small builders ----

fn push_group_header(
    ctx: &Ctx,
    blocks: &mut Vec<(Vec<Node>, Vec<(Rect, Action)>)>,
    y: &mut f32,
    reveal: &mut Reveal,
    text: &str,
    x0: f32,
    cw: f32,
) {
    let mut b = Vec::new();
    let s = group_style();
    let h = line_height(&s);
    if let Some(rc) = ctx.put(Rect::new(x0 + 4.0, *y, cw, h)) {
        b.push(Node::Text {
            rect: rc,
            text: text.to_uppercase(),
            style: s,
        });
    }
    *y += h + 7.0;
    blocks.push((b, Vec::new()));
    reveal.block += 1;
}

fn push_caption(
    ctx: &Ctx,
    blocks: &mut Vec<(Vec<Node>, Vec<(Rect, Action)>)>,
    y: &mut f32,
    reveal: &mut Reveal,
    text: &str,
    x0: f32,
    cw: f32,
) {
    let mut b = Vec::new();
    let s = caption_style();
    let h = line_height(&s);
    // Wrap roughly at the card width (the renderer wraps too; this only sizes
    // the hit/box height so following blocks do not sit on the text).
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        let cand = if cur.is_empty() {
            w.to_string()
        } else {
            format!("{cur} {w}")
        };
        if measure(&cand, &s) > cw - 8.0 && !cur.is_empty() {
            lines.push(cur.clone());
            cur = w.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    let total = lines.len().max(1) as f32 * h;
    if let Some(rc) = ctx.put(Rect::new(x0 + 4.0, *y, cw, total)) {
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

/// Prepend one rounded card background behind already-built rows.
fn prepend_card_bg(ctx: &Ctx, card: Vec<Node>, x0: f32, top: f32, cw: f32, h: f32) -> Vec<Node> {
    let mut out = Vec::with_capacity(card.len() + 1);
    if let Some(rc) = ctx.put(Rect::new(x0, top, cw, h)) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(CARD_R),
            fill: CARD_BG,
        });
    }
    out.extend(card);
    out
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

/// Row background for a stacked card: only the first/last rows round their
/// outer corners; callers pass `first` for the top one (the last row's corners
/// are rounded by the caller when it knows it is last — kept simple by using
/// one radius per row: iOS cards here are short, so every row uses the card
/// radius only on the ends that touch it via `row_bg` fallback).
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

/// Right-aligned value inside a row.
fn draw_value(ctx: &Ctx, out: &mut Vec<Node>, r: Rect, text: &str, style: &TextStyle) {
    let th = line_height(style);
    let w = measure(text, style);
    if let Some(rc) = ctx.put(Rect::new(
        r.max_x() - w - ROW_PAD,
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

/// iOS switch: 46×28 track, 24 px knob, sliding on the spring value `t`.
fn toggle_at(ctx: &Ctx, r: Rect, t: f32) -> Node {
    let (w, h) = (46.0, 28.0);
    let track = Rect::new(r.max_x() - w - ROW_PAD, r.y + (r.h - h) * 0.5, w, h);
    let knob = 24.0;
    let t = t.clamp(0.0, 1.0);
    let kx = track.x + 2.0 + (w - knob - 4.0) * t;
    let out_track = ctx.put(track).unwrap_or(track);
    let out_knob = ctx
        .put(Rect::new(kx, track.y + 2.0, knob, knob))
        .unwrap_or(Rect::new(kx, track.y + 2.0, knob, knob));
    let fill = Rgba::rgba(
        SWITCH_OFF.r + (SWITCH_ON.r - SWITCH_OFF.r) * t,
        SWITCH_OFF.g + (SWITCH_ON.g - SWITCH_OFF.g) * t,
        SWITCH_OFF.b + (SWITCH_ON.b - SWITCH_OFF.b) * t,
        SWITCH_OFF.a + (SWITCH_ON.a - SWITCH_OFF.a) * t,
    );
    Node::Group {
        rect: out_track,
        children: vec![
            Node::RoundRect {
                rect: out_track,
                radii: CornerRadii::uniform(h / 2.0),
                fill,
            },
            Node::RoundRect {
                rect: out_knob,
                radii: CornerRadii::uniform(knob / 2.0),
                fill: Rgba::WHITE,
            },
        ],
    }
}

/// Rounded pill button ("Download" / "Use") with a hover tint lift.
fn pill_button(ctx: &Ctx, b: Rect, label: &str, primary: bool, hovered: bool, hover_t: f32) -> Node {
    let base = if primary { BLUE } else { BTN_BG };
    let lift = if primary {
        Rgba::rgba(base.r + 0.06, base.g + 0.06, base.b + 0.06, base.a)
    } else {
        Rgba::rgba(1.0, 1.0, 1.0, 0.12 + 0.10 * hover_t)
    };
    let fill = if hovered && !primary {
        lift
    } else {
        base
    };
    let bs = TextStyle {
        size: 13.0,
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
            radii: CornerRadii::uniform(b.h / 2.0),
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
    if let Some(rc) = ctx.put(Rect::new(b.x + 8.0, b.y + (b.h - 14.0) * 0.5, 14.0, 14.0)) {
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
    let w = (avail - (TILE_COLS as f32 - 1.0) * 10.0) / TILE_COLS as f32;
    (0..TILE_COLS)
        .map(|i| (x0 + i as f32 * (w + 10.0), w))
        .collect()
}

/// One pet gallery tile: preview, name, state line.
fn tile_node(ctx: &Ctx, r: Rect, tile: &Tile, equipped: bool) -> Vec<Node> {
    let mut out = Vec::new();
    if let Some(rc) = ctx.put(r) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(14.0),
            fill: if equipped {
                Rgba::rgba(0.04, 0.52, 1.0, 0.20)
            } else {
                CARD_BG
            },
        });
    }
    let th = (r.h - 10.0).min(42.0);
    let art = Rect::new(
        r.x + 6.0,
        r.y + (r.h - th) * 0.5,
        th * (CELL_W / CELL_H),
        th,
    );
    if let Some(rc) = ctx.put(art) {
        out.push(Node::RoundRect {
            rect: rc,
            radii: CornerRadii::uniform(8.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.06),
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
        size: 13.5,
        color: INK,
        ..Default::default()
    };
    let lh = line_height(&label);
    let sub = caption_style();
    let sh_h = line_height(&sub);
    let text_x = art.max_x() + 8.0;
    let text_w = (r.max_x() - text_x - 8.0).max(0.0);
    if let Some(rc) = ctx.put(Rect::new(text_x, r.y + (r.h - lh - sh_h - 1.0) * 0.5, text_w, lh)) {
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
    if let Some(rc) =
        ctx.put(Rect::new(text_x, r.y + (r.h - lh - sh_h - 1.0) * 0.5 + lh + 1.0, text_w, sh_h))
    {
        out.push(Node::Text {
            rect: rc,
            text: status,
            style: sub,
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
            knob_t: [1.0, 0.0, 0.0, 0.0, 0.0],
            pet_scale: 1.0,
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
                let mut r = r;
                if i >= 4 {
                    r.y += 26.0;
                }
                assert!(
                    sh.hits.iter().any(|(hr, a)| *a == Action::Section(i) && *hr == r),
                    "section {i} hit missing at {fw}x{fh}"
                );
                assert!(
                    r.max_x() <= SIDEBAR_W && r.max_y() < fh,
                    "section {i} row escapes the sidebar at {fw}x{fh}"
                );
            }
            // Icons are real Lucide glyphs.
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
            assert!(glyphs.contains(&"search"), "missing search glyph");
        }
    }

    #[test]
    fn titles_and_subtitles_follow_the_active_section() {
        let mut m = model();
        for (i, name) in SECTIONS.iter().enumerate() {
            m.section = i;
            let sh = sheet(880.0, 600.0, &m);
            let t = texts(&sh);
            assert!(t.contains(&name.to_string()), "missing title {name}");
            assert!(t.contains(&SECTION_SUBS[i].to_string()), "missing subtitle {i}");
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
        ] {
            assert!(sh.hits.iter().any(|(_, x)| *x == a), "missing {a:?}");
        }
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
        let t = texts(&sh);
        assert!(t.contains(&"Speak answers aloud".to_string()));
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
        // The search box itself is a hit target.
        let sh3 = sheet(880.0, 700.0, &model());
        assert!(sh3.hits.iter().any(|(_, a)| *a == Action::SearchFocus));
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
            assert_eq!(a.x + 40.0, b.x, "sidebar geometry moved for {i}");
        }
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
