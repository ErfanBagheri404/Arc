//! Detached clipboard detail window.
//!
//! Opened from the Clipboard tab's Eye button for any entry. It drops a
//! 640×496 card directly below the expanded panel: a neutral header row with
//! folder and type/count pills on the left, circular settings/edit/open
//! actions, a Copy split-button with text transformations, and a close
//! button on the right, then a body tailored to the entry's kind:
//!
//! * Colour — a large swatch, five value rows (Saved/HEX/RGB/CMYK/HSL), the
//!   HEX row editable in place.
//! * Text / Rich Text / Link — a wrapped reading card, editable in place.
//! * Photo — a live preview thumbnail captured from the clipboard image, with a
//!   labelled pill underneath; entries without a saved preview fall back to the
//!   placeholder card. Video stays a placeholder (no frame pixels are stored).
//!
//! Pure builder + geometry helpers. Rendering and hit-testing share the same
//! rects so buttons can never drift from what is drawn.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::services::clipboard::Entry;
use crate::ui::layout::{fade, PANEL_RADIUS_REF};
use crate::ui::{line_height, measure, ViewState};

pub const W: f32 = 640.0;
pub const H: f32 = 496.0;
/// Vertical gap between the expanded panel and this window; also part of the
/// click/hover bridge so the seam cannot fall through to the desktop.
pub const GAP: f32 = 16.0;
/// Maximum characters accepted while editing text in the preview.
pub const MAX_EDIT_CHARS: usize = 16_384;

/// Inset between the rounded window edge and the inner card carrying the
/// preview header and body. The card uses the same synced window background.
const INSET: f32 = 8.0;
const PAD: f32 = 32.0;
const HEADER_PAD: f32 = 18.0;
const HEADER_Y: f32 = 20.0;
const HEADER_ICON: f32 = 16.0;
const PILL_PAD: f32 = 9.0;
const MIN_PILL_PAD: f32 = 4.0;
const PILL_GAP: f32 = 6.0;
const MIN_PILL_GAP: f32 = 2.0;
const INNER_GAP: f32 = 6.0;
const A_GAP: f32 = 7.0;
const LEFT_GAP: f32 = 8.0;
const BODY_Y: f32 = 82.0;
const SWATCH_H: f32 = 190.0;
const ROWS_Y: f32 = 286.0;
const ROW_H: f32 = 32.0;
const ROW_GAP: f32 = 6.0;
const ROW_LABEL_W: f32 = 84.0;
const BTN: f32 = 30.0;
const COPY_W: f32 = 68.0;
const CHEV_W: f32 = 24.0;
const COPY_GROUP_W: f32 = COPY_W + CHEV_W;
const COPY_GAP: f32 = 8.0;
const CIRCLE_GAP: f32 = 6.0;
const MENU_W: f32 = 208.0;
const MENU_ITEM_H: f32 = 30.0;
const MENU_PAD: f32 = 6.0;
const MENU_GAP: f32 = 8.0;

const ROW_BG: Rgba = Rgba::rgb(0.13, 0.135, 0.16);
const FIELD: Rgba = Rgba::rgb(0.09, 0.095, 0.118);
const MENU_BG: Rgba = Rgba::rgb(0.10, 0.10, 0.105);
const MENU_HOVER: Rgba = Rgba::rgb(0.17, 0.17, 0.18);
const INK: Rgba = Rgba::rgb(0.91, 0.92, 0.95);
const INK_DIM: Rgba = Rgba::rgb(0.55, 0.57, 0.64);
const ACCENT: Rgba = Rgba::rgb(0.2078, 0.5176, 0.8941);
const ERROR: Rgba = Rgba::rgb(0.92, 0.42, 0.42);
const BORDER: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.11);

/// Neutral toolbar palette sampled from the reference header: near-black
/// pills on the notch surface, grey ink, and no accent tint.
const TOOL_BG: Rgba = Rgba::rgb(0.0745, 0.0745, 0.0745);
const TOOL_ACTIVE: Rgba = Rgba::rgb(0.16, 0.16, 0.16);
const TOOL_INK: Rgba = Rgba::rgb(0.78, 0.78, 0.78);
const TOOL_ICON: Rgba = Rgba::rgb(0.70, 0.70, 0.70);
const TOOL_DIVIDER: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.10);

/// What the preview bodies the entry as. Colour is parsed first so a copied
/// hex string keeps the rich swatch + formats view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Color,
    Link,
    RichText,
    Text,
    Photo,
    Video,
}

pub fn kind_of(entry: &Entry) -> Kind {
    if entry.is_image() {
        let lower = entry.text.trim().to_ascii_lowercase();
        return if lower.starts_with("video") {
            Kind::Video
        } else {
            Kind::Photo
        };
    }
    if crate::ui::clipboard::parse_color(&entry.text).is_some() {
        return Kind::Color;
    }
    let lower = entry.text.trim().to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("www.")
        || lower.starts_with("mailto:")
    {
        return Kind::Link;
    }
    if entry.text.contains('\n') || entry.text.contains('\r') {
        return Kind::RichText;
    }
    Kind::Text
}

fn type_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Color => "Color",
        Kind::Link => "Link",
        Kind::RichText => "Rich text",
        Kind::Text => "Text",
        Kind::Photo => "Photo",
        Kind::Video => "Video",
    }
}

fn type_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Color => "palette",
        Kind::Link | Kind::RichText | Kind::Text => "align-left",
        Kind::Photo => "image",
        Kind::Video => "video",
    }
}

pub fn editable(kind: Kind) -> bool {
    matches!(kind, Kind::Color | Kind::Link | Kind::RichText | Kind::Text)
}

fn shows_copy_menu(kind: Kind) -> bool {
    editable(kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Folder,
    Settings,
    Edit,
    Open,
    Copy,
    CopyMenu,
    Close,
    HexRow,
    Format(usize),
}

/// The four text transformations in the copy dropdown, in order.
pub const MENU_ITEMS: [&str; 4] = ["Uppercase", "lowercase", "Sentence case", "Title Case"];

/// Window rect in the expanded body's coordinate space (body-local, not
/// frame-local), detached below the panel with [`GAP`] of air between them.
pub fn window_rect(island_w: f32, island_h: f32) -> Rect {
    Rect::new(((island_w - W) * 0.5).max(0.0), island_h + GAP, W, H)
}

/// Visual window rect only — excludes the gap bridge. Clicks inside the
/// window region but outside this rect (the gap) close the pop-out, like any
/// outside click.
pub fn is_inside(pr: Rect, x: f32, y: f32) -> bool {
    pr.contains(x, y)
}

fn tool_text_style(color: Rgba) -> TextStyle {
    TextStyle {
        size: 12.0,
        weight: Weight::Regular,
        color,
        ..Default::default()
    }
}

fn tool_a_style(color: Rgba) -> TextStyle {
    TextStyle {
        size: 12.5,
        weight: Weight::Semibold,
        color,
        ..Default::default()
    }
}

/// Characters and words for the header pills. Line breaks are structural, so
/// they do not inflate the visible character count; spaces and punctuation do.
fn text_stats(text: &str) -> (usize, usize) {
    let chars = text.chars().filter(|c| !matches!(c, '\n' | '\r')).count();
    let words = text.split_whitespace().count();
    (chars, words)
}

fn count_label(n: usize, one: &str, many: &str) -> String {
    let noun = if n == 1 { one } else { many };
    if n >= 1_000_000 {
        format!("{:.1}m {noun}", n as f64 / 1_000_000.0)
    } else if n >= 100_000 {
        format!("{:.1}k {noun}", n as f64 / 1000.0)
    } else {
        format!("{n} {noun}")
    }
}

#[derive(Clone, Copy)]
struct HeaderLayout {
    folder: Rect,
    mode: Rect,
    chars: Rect,
    words: Rect,
    settings: Rect,
    edit: Option<Rect>,
    open: Rect,
    copy: Rect,
    chevron: Option<Rect>,
    close: Rect,
    pad: f32,
    a_w: f32,
}

/// Place every header control purely from the current entry and edit buffer.
/// Right-hand controls are anchored to the close button; the three left pills
/// compress their padding and gaps when a large count would otherwise collide
/// with the circles.
fn header_layout(pr: Rect, entry: &Entry, edit: Option<&str>) -> HeaderLayout {
    let kind = kind_of(entry);
    let y = pr.y + HEADER_Y;
    let close = Rect::new(pr.x + W - HEADER_PAD - BTN, y, BTN, BTN);

    let menu = shows_copy_menu(kind);
    let copy_group_w = if menu { COPY_GROUP_W } else { COPY_W };
    let copy_x = close.x - COPY_GAP - copy_group_w;
    let copy = Rect::new(copy_x, y, COPY_W, BTN);
    let chevron = menu.then(|| Rect::new(copy.max_x(), y, CHEV_W, BTN));

    let editable_kind = editable(kind);
    let circles = if editable_kind { 3.0 } else { 2.0 };
    let circles_w = circles * BTN + (circles - 1.0) * CIRCLE_GAP;
    let circles_x = copy_x - COPY_GAP - circles_w;
    let settings = Rect::new(circles_x, y, BTN, BTN);
    let edit_btn = editable_kind.then(|| Rect::new(settings.max_x() + CIRCLE_GAP, y, BTN, BTN));
    let open_x = edit_btn.map_or(settings.max_x() + CIRCLE_GAP, |e| e.max_x() + CIRCLE_GAP);
    let open = Rect::new(open_x, y, BTN, BTN);

    let label_style = tool_text_style(TOOL_INK);
    let a_w = measure("A", &tool_a_style(TOOL_INK));
    let text = current_text(entry, edit);
    let (char_count, word_count) = text_stats(&text);
    let chars_label = count_label(char_count, "character", "characters");
    let words_label = count_label(word_count, "word", "words");
    let mode_w = measure(type_label(kind), &label_style);
    let chars_w = measure(&chars_label, &label_style);
    let words_w = measure(&words_label, &label_style);

    let content_w =
        BTN + 2.0 * HEADER_ICON + a_w + 2.0 * INNER_GAP + A_GAP + mode_w + chars_w + words_w;
    let base = content_w + 3.0 * PILL_GAP + 6.0 * PILL_PAD;
    let left = pr.x + HEADER_PAD;
    let avail = circles_x - LEFT_GAP - left;
    let excess = (base - avail).max(0.0);
    let gap_cut = excess.min(3.0 * (PILL_GAP - MIN_PILL_GAP));
    let gap = PILL_GAP - gap_cut / 3.0;
    let pad = (PILL_PAD - (excess - gap_cut).max(0.0) / 6.0).max(MIN_PILL_PAD);

    let folder = Rect::new(left, y, BTN, BTN);
    let mode = Rect::new(
        folder.max_x() + gap,
        y,
        2.0 * pad + HEADER_ICON + INNER_GAP + mode_w,
        BTN,
    );
    let chars = Rect::new(
        mode.max_x() + gap,
        y,
        2.0 * pad + a_w + A_GAP + chars_w,
        BTN,
    );
    let words = Rect::new(
        chars.max_x() + gap,
        y,
        2.0 * pad + HEADER_ICON + INNER_GAP + words_w,
        BTN,
    );
    debug_assert!(
        words.max_x() <= circles_x - LEFT_GAP + 0.51,
        "left header pills overflow: {} > {}",
        words.max_x(),
        circles_x - LEFT_GAP
    );

    HeaderLayout {
        folder,
        mode,
        chars,
        words,
        settings,
        edit: edit_btn,
        open,
        copy,
        chevron,
        close,
        pad,
        a_w,
    }
}

pub fn folder_rect(pr: Rect) -> Rect {
    Rect::new(pr.x + HEADER_PAD, pr.y + HEADER_Y, BTN, BTN)
}

pub fn close_rect(pr: Rect) -> Rect {
    Rect::new(pr.x + W - HEADER_PAD - BTN, pr.y + HEADER_Y, BTN, BTN)
}

pub fn settings_rect(pr: Rect, entry: &Entry) -> Rect {
    header_layout(pr, entry, None).settings
}

pub fn open_rect(pr: Rect, entry: &Entry) -> Rect {
    header_layout(pr, entry, None).open
}

pub fn edit_rect(pr: Rect, entry: &Entry) -> Option<Rect> {
    header_layout(pr, entry, None).edit
}

pub fn copy_menu_rect(pr: Rect, entry: &Entry) -> Option<Rect> {
    let l = header_layout(pr, entry, None);
    let _chev = l.chevron?;
    Some(Rect::new(l.copy.x, l.copy.y, COPY_GROUP_W, BTN))
}

pub fn copy_rect(pr: Rect, entry: &Entry) -> Rect {
    header_layout(pr, entry, None).copy
}

fn chevron_rect(pr: Rect, entry: &Entry) -> Option<Rect> {
    header_layout(pr, entry, None).chevron
}

fn inner_rect(pr: Rect) -> Rect {
    Rect::new(
        pr.x + INSET,
        pr.y + INSET,
        pr.w - 2.0 * INSET,
        pr.h - 2.0 * INSET,
    )
}

fn body_card_rect(pr: Rect) -> Rect {
    Rect::new(pr.x + PAD, pr.y + BODY_Y, W - 2.0 * PAD, H - PAD - BODY_Y)
}

pub fn swatch_rect(pr: Rect) -> Rect {
    Rect::new(pr.x + PAD, pr.y + BODY_Y, W - 2.0 * PAD, SWATCH_H)
}

pub fn row_rects(pr: Rect) -> [Rect; 5] {
    std::array::from_fn(|i| {
        Rect::new(
            pr.x + PAD,
            pr.y + ROWS_Y + i as f32 * (ROW_H + ROW_GAP),
            W - 2.0 * PAD,
            ROW_H,
        )
    })
}

/// Dropdown panel under the right end of the header controls. Only present
/// for entries whose kind has text transformations.
pub fn menu_rect(pr: Rect, entry: &Entry) -> Option<Rect> {
    if !shows_copy_menu(kind_of(entry)) {
        return None;
    }
    let m = copy_menu_rect(pr, entry)?;
    let h = MENU_PAD * 2.0 + MENU_ITEMS.len() as f32 * MENU_ITEM_H;
    Some(Rect::new(
        m.max_x() - MENU_W,
        m.y + BTN + MENU_GAP,
        MENU_W,
        h,
    ))
}

fn menu_item_rect(mr: Rect, i: usize) -> Rect {
    Rect::new(
        mr.x + MENU_PAD,
        mr.y + MENU_PAD + i as f32 * MENU_ITEM_H,
        mr.w - 2.0 * MENU_PAD,
        MENU_ITEM_H,
    )
}

/// Hit-test a dropdown row. The caller checks this before [`hit`] while the
/// menu is open so the floating panel owns every click that lands on it.
pub fn menu_hit(pr: Rect, entry: &Entry, x: f32, y: f32) -> Option<usize> {
    let mr = menu_rect(pr, entry)?;
    if !mr.contains(x, y) {
        return None;
    }
    (0..MENU_ITEMS.len()).find(|&i| menu_item_rect(mr, i).contains(x, y))
}

/// Hit-test the pop-out's own controls. `None` means the point is inside the
/// window but not on a control (the caller consumes it so clicks cannot fall
/// through to the panel behind).
pub fn hit(pr: Rect, entry: &Entry, edit: Option<&str>, x: f32, y: f32) -> Option<Hit> {
    if !is_inside(pr, x, y) {
        return None;
    }
    if folder_rect(pr).contains(x, y) {
        return Some(Hit::Folder);
    }
    if settings_rect(pr, entry).contains(x, y) {
        return Some(Hit::Settings);
    }
    if close_rect(pr).contains(x, y) {
        return Some(Hit::Close);
    }
    if let Some(e) = edit_rect(pr, entry) {
        if e.contains(x, y) {
            return Some(Hit::Edit);
        }
    }
    if open_rect(pr, entry).contains(x, y) {
        return Some(Hit::Open);
    }
    if copy_rect(pr, entry).contains(x, y) {
        return Some(Hit::Copy);
    }
    if let Some(c) = chevron_rect(pr, entry) {
        if c.contains(x, y) {
            return Some(Hit::CopyMenu);
        }
    }
    if kind_of(entry) == Kind::Color {
        if edit.is_none() && row_rects(pr)[1].contains(x, y) {
            return Some(Hit::HexRow);
        }
        for (i, r) in row_rects(pr).into_iter().enumerate().skip(2) {
            if r.contains(x, y) {
                return Some(Hit::Format(i - 2));
            }
        }
    }
    None
}

// ------------------------------------------------------------- colour maths

/// Quantise an RGBA colour to the 8-bit channels a HEX string represents.
pub fn bytes(c: Rgba) -> [u8; 3] {
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

pub fn hex_of(c: Rgba) -> String {
    let [r, g, b] = bytes(c);
    format!("#{r:02X}{g:02X}{b:02X}")
}

pub fn rgb_of(c: Rgba) -> String {
    let [r, g, b] = bytes(c);
    format!("rgb({r}, {g}, {b})")
}

pub fn cmyk_of(c: Rgba) -> String {
    let [r8, g8, b8] = bytes(c);
    let (r, g, b) = (r8 as f32 / 255.0, g8 as f32 / 255.0, b8 as f32 / 255.0);
    let k = 1.0 - r.max(g).max(b);
    let (cc, mm, yy) = if k >= 1.0 - 1e-6 {
        (0.0, 0.0, 0.0)
    } else {
        (
            (1.0 - r - k) / (1.0 - k),
            (1.0 - g - k) / (1.0 - k),
            (1.0 - b - k) / (1.0 - k),
        )
    };
    let p = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round() as u32;
    format!("cmyk({}%, {}%, {}%, {}%)", p(cc), p(mm), p(yy), p(k))
}

pub fn hsl_of(c: Rgba) -> String {
    let [r8, g8, b8] = bytes(c);
    let (r, g, b) = (r8 as f32 / 255.0, g8 as f32 / 255.0, b8 as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    let s = if d.abs() < 1e-6 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    let h = if d.abs() < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        ((g - b) / d).rem_euclid(6.0) * 60.0
    } else if (max - g).abs() < 1e-6 {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    let hd = (h.round() as i64).rem_euclid(360);
    format!(
        "hsl({}°, {}%, {}%)",
        hd,
        (s.clamp(0.0, 1.0) * 100.0).round() as u32,
        (l.clamp(0.0, 1.0) * 100.0).round() as u32
    )
}

pub fn saved_values(c: Rgba) -> [String; 4] {
    [hex_of(c), rgb_of(c), cmyk_of(c), hsl_of(c)]
}

/// Parse user-entered hex (with or without the leading `#`, 3 or 6 digits).
pub fn normalized_hex(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let with_hash = if trimmed.starts_with('#') {
        trimmed.to_string()
    } else {
        format!("#{trimmed}")
    };
    crate::ui::clipboard::parse_color(&with_hash).map(hex_of)
}

/// Colour currently shown: while editing, valid live input recolours the
/// swatch and format rows; invalid partial input keeps the entry's colour.
pub fn current_color(entry: &Entry, edit: Option<&str>) -> Rgba {
    if let Some(buf) = edit {
        if let Some(hex) = normalized_hex(buf) {
            if let Some(c) = crate::ui::clipboard::parse_color(&hex) {
                return c;
            }
        }
    }
    crate::ui::clipboard::parse_color(&entry.text).unwrap_or(Rgba::WHITE)
}

/// The five saved/derived colour rows in display order.
pub fn format_rows(c: Rgba) -> [String; 5] {
    let [hex, rgb, cmyk, hsl] = saved_values(c);
    [hex.clone(), hex, rgb, cmyk, hsl]
}

pub fn format_values(entry: &Entry, edit: Option<&str>) -> [String; 4] {
    saved_values(current_color(entry, edit))
}

// ------------------------------------------------------- copy / transforms

/// Text currently represented by the entry: the live edit buffer when
/// editing (normalised for a valid colour), otherwise the stored text.
pub fn current_text(entry: &Entry, edit: Option<&str>) -> String {
    let kind = kind_of(entry);
    if let Some(buf) = edit {
        if kind == Kind::Color {
            if let Some(hex) = normalized_hex(buf) {
                return hex;
            }
        } else {
            return buf.to_string();
        }
    }
    entry.text.clone()
}

/// What the Copy button puts on the clipboard right now.
pub fn copy_value(entry: &Entry, edit: Option<&str>) -> String {
    if kind_of(entry) == Kind::Color {
        hex_of(current_color(entry, edit))
    } else {
        current_text(entry, edit)
    }
}

/// Value to store when an inline edit is saved: a normalised hex for colour
/// entries, otherwise the buffer as typed. Empty text and invalid hex are
/// rejected so Save/Enter can leave the editor open.
pub fn commit_value(entry: &Entry, buf: &str) -> Option<String> {
    if kind_of(entry) == Kind::Color {
        normalized_hex(buf)
    } else if buf.trim().is_empty() {
        None
    } else {
        Some(buf.to_string())
    }
}

pub fn upper_case(s: &str) -> String {
    s.to_uppercase()
}

pub fn lower_case(s: &str) -> String {
    s.to_lowercase()
}

/// Lowercase everything, then capitalise the first alphabetic character of
/// each line.
pub fn sentence_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (li, line) in s.split('\n').enumerate() {
        if li > 0 {
            out.push('\n');
        }
        let mut capitalised = false;
        for c in line.chars() {
            if !capitalised && c.is_alphabetic() {
                out.extend(c.to_uppercase());
                capitalised = true;
            } else {
                out.extend(c.to_lowercase());
            }
        }
    }
    out
}

/// Capitalise the first alphabetic character of every whitespace-separated
/// word and lowercase the rest.
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut word_start = true;
    for c in s.chars() {
        if c.is_whitespace() {
            word_start = true;
            out.push(c);
        } else if word_start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            word_start = false;
        } else {
            out.extend(c.to_lowercase());
            word_start = false;
        }
    }
    out
}

/// Text for dropdown row `idx`, or `None` for an out-of-range index.
pub fn menu_value(entry: &Entry, edit: Option<&str>, idx: usize) -> Option<String> {
    let text = current_text(entry, edit);
    match idx {
        0 => Some(upper_case(&text)),
        1 => Some(lower_case(&text)),
        2 => Some(sentence_case(&text)),
        3 => Some(title_case(&text)),
        _ => None,
    }
}

// ---------------------------------------------------------------- rendering

fn fit(s: &str, style: &TextStyle, max_w: f32) -> String {
    if measure(s, style) <= max_w {
        return s.to_string();
    }
    let mut out = s.to_string();
    while !out.is_empty() && measure(&format!("{out}…"), style) > max_w {
        out.pop();
    }
    format!("{out}…")
}

fn ellipsize(s: &str, style: &TextStyle, max_w: f32) -> String {
    let mut out = format!("{s}…");
    while measure(&out, style) > max_w && out.chars().count() > 1 {
        let mut chars: Vec<char> = out.chars().collect();
        let ell = chars.pop().unwrap();
        if !chars.is_empty() {
            chars.pop();
        }
        chars.push(ell);
        out = chars.into_iter().collect();
    }
    out
}

fn text(rect: Rect, s: impl Into<String>, style: TextStyle) -> Node {
    Node::Text {
        rect,
        text: s.into(),
        style,
    }
}

fn fill(rect: Rect, radii: f32, color: Rgba) -> Node {
    Node::RoundRect {
        rect,
        radii: CornerRadii::uniform(radii),
        fill: color,
    }
}

fn stroke(rect: Rect, radii: f32, color: Rgba, thickness: f32) -> Node {
    Node::RoundRectStroke {
        rect,
        radii: CornerRadii::uniform(radii),
        color,
        thickness,
    }
}

fn center_text(
    btn: Rect,
    label: &str,
    style: TextStyle,
    icon: &'static str,
    icon_color: Rgba,
) -> Vec<Node> {
    let tw = measure(label, &style);
    let glyph = 14.0;
    let gap = 5.0;
    let total = glyph + gap + tw;
    let x = btn.x + (btn.w - total) * 0.5;
    let gy = btn.y + (btn.h - glyph) * 0.5;
    let lh = line_height(&style);
    vec![
        Node::Glyph {
            rect: Rect::new(x, gy, glyph, glyph),
            name: icon,
            color: icon_color,
        },
        text(
            Rect::new(x + glyph + gap, btn.y + (btn.h - lh) * 0.5, tw + 2.0, lh),
            label,
            style,
        ),
    ]
}

/// Word-wrap `text` to `max_w`, stopping once an overflow line proves there
/// is more content than `max_lines`. The last kept line gets an ellipsis when
/// truncated.
fn wrap_words(text: &str, style: &TextStyle, max_w: f32, max_lines: usize) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = Vec::new();
    let mut overflow = false;
    'outer: for raw in text.split('\n') {
        let raw = raw.trim_end_matches('\r').replace('\t', "    ");
        if raw.is_empty() {
            lines.push(String::new());
            if lines.len() > max_lines {
                overflow = true;
                break;
            }
            continue;
        }
        let mut cur = String::new();
        for word in raw.split_whitespace() {
            let candidate = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if measure(&candidate, style) <= max_w {
                cur = candidate;
                continue;
            }
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                if lines.len() > max_lines {
                    overflow = true;
                    break 'outer;
                }
            }
            if measure(word, style) > max_w {
                let mut piece = String::new();
                for ch in word.chars() {
                    piece.push(ch);
                    if piece.chars().count() > 1 && measure(&piece, style) > max_w {
                        let last = piece.pop().unwrap();
                        lines.push(std::mem::take(&mut piece));
                        piece.push(last);
                        if lines.len() > max_lines {
                            overflow = true;
                            break 'outer;
                        }
                    }
                }
                cur = piece;
            } else {
                cur = word.to_string();
            }
        }
        let has_words = raw.split_whitespace().next().is_some();
        if has_words || !cur.is_empty() {
            lines.push(cur);
            if lines.len() > max_lines {
                overflow = true;
                break;
            }
        } else if lines.len() <= max_lines {
            lines.push(String::new());
            if lines.len() > max_lines {
                overflow = true;
                break;
            }
        }
    }
    let truncated = overflow || lines.len() > max_lines;
    lines.truncate(max_lines);
    if truncated {
        if let Some(last) = lines.last_mut() {
            *last = ellipsize(last, style, max_w);
        }
    }
    (lines, truncated)
}

/// Character-wrap editable text, keeping only the last `max_lines` visual
/// lines so the caret (always at the end of the buffer) stays on screen even
/// for very long content.
fn wrap_chars_tail(text: &str, style: &TextStyle, max_w: f32, max_lines: usize) -> Vec<String> {
    let mut lines: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut cur = String::new();
    let push = |lines: &mut std::collections::VecDeque<String>, line: String| {
        lines.push_back(line);
        while lines.len() > max_lines {
            lines.pop_front();
        }
    };
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            push(&mut lines, std::mem::take(&mut cur));
            continue;
        }
        cur.push(ch);
        if cur.chars().count() > 1 && measure(&cur, style) > max_w {
            let last = cur.pop().unwrap();
            push(&mut lines, std::mem::take(&mut cur));
            cur.push(last);
        }
    }
    push(&mut lines, cur);
    lines.into_iter().collect()
}

/// One 30 px circular header button shared by settings/edit/open/close.
fn circle_button(rect: Rect, icon: &'static str, bg: Rgba, color: Rgba) -> Vec<Node> {
    let glyph = 16.0;
    vec![
        fill(rect, BTN * 0.5, bg),
        Node::Glyph {
            rect: Rect::new(
                rect.x + (BTN - glyph) * 0.5,
                rect.y + (BTN - glyph) * 0.5,
                glyph,
                glyph,
            ),
            name: icon,
            color,
        },
    ]
}

/// Build the pop-out's nodes. Coordinates are body-local and intentionally
/// NOT clamped with `layout::fit`: this window lives below `island_h`, which
/// is the whole point of the detached detail surface.
pub fn nodes(state: &ViewState, entry: &Entry, pr: Rect, anim: f32) -> Vec<Node> {
    let alpha = anim.clamp(0.0, 1.0);
    if alpha <= 0.01 {
        return Vec::new();
    }
    let fill_a = alpha.sqrt();
    let kind = kind_of(entry);
    let edit = state.clip_edit.as_deref();
    let mut out = Vec::new();
    // Same solid surface and corner radius as the notch body, so the detached
    // preview reads as part of the island rather than a separate tinted card.
    // The outer shell and the inset card share that one synced background.
    let body = Rgba {
        a: state.notch_bg.a * fill_a,
        ..state.notch_bg
    };
    out.push(fill(pr, PANEL_RADIUS_REF, body));
    let inner = inner_rect(pr);
    out.push(fill(inner, PANEL_RADIUS_REF, body));
    out.push(stroke(
        inner,
        PANEL_RADIUS_REF,
        Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
        1.0,
    ));

    // Header. Every fill uses the same neutral pill tone; controls are drawn
    // from the shared HeaderLayout so their rects are the ones hit() tests.
    let hl = header_layout(pr, entry, edit);
    let tool_bg = fade(TOOL_BG, fill_a);
    let tool_active = fade(TOOL_ACTIVE, fill_a);
    let icon_color = fade(TOOL_ICON, alpha);
    let ink = fade(TOOL_INK, alpha);
    let label_style = tool_text_style(ink);
    let a_style = tool_a_style(ink);
    let lh = line_height(&label_style);
    let icon_y = hl.mode.y + (BTN - HEADER_ICON) * 0.5;

    // Folder (reveals the settings directory).
    out.push(fill(hl.folder, BTN * 0.5, tool_bg));
    out.push(Node::Glyph {
        rect: Rect::new(
            hl.folder.x + (BTN - HEADER_ICON) * 0.5,
            icon_y,
            HEADER_ICON,
            HEADER_ICON,
        ),
        name: "folder",
        color: icon_color,
    });

    // Type pill.
    out.push(fill(hl.mode, BTN * 0.5, tool_bg));
    out.push(Node::Glyph {
        rect: Rect::new(hl.mode.x + hl.pad, icon_y, HEADER_ICON, HEADER_ICON),
        name: type_icon(kind),
        color: icon_color,
    });
    let label = type_label(kind);
    out.push(text(
        Rect::new(
            hl.mode.x + hl.pad + HEADER_ICON + INNER_GAP,
            hl.mode.y + (BTN - lh) * 0.5,
            measure(label, &label_style) + 2.0,
            lh,
        ),
        label,
        label_style.clone(),
    ));

    // Character and word counts track the live buffer while editing.
    let live = current_text(entry, edit);
    let (char_count, word_count) = text_stats(&live);
    let chars_label = count_label(char_count, "character", "characters");
    let words_label = count_label(word_count, "word", "words");

    out.push(fill(hl.chars, BTN * 0.5, tool_bg));
    let a_lh = line_height(&a_style);
    out.push(text(
        Rect::new(
            hl.chars.x + hl.pad,
            hl.chars.y + (BTN - a_lh) * 0.5,
            hl.a_w + 2.0,
            a_lh,
        ),
        "A",
        a_style,
    ));
    out.push(text(
        Rect::new(
            hl.chars.x + hl.pad + hl.a_w + A_GAP,
            hl.chars.y + (BTN - lh) * 0.5,
            measure(&chars_label, &label_style) + 2.0,
            lh,
        ),
        chars_label,
        label_style.clone(),
    ));

    out.push(fill(hl.words, BTN * 0.5, tool_bg));
    out.push(Node::Glyph {
        rect: Rect::new(hl.words.x + hl.pad, icon_y, HEADER_ICON, HEADER_ICON),
        name: "paragraph",
        color: icon_color,
    });
    out.push(text(
        Rect::new(
            hl.words.x + hl.pad + HEADER_ICON + INNER_GAP,
            hl.words.y + (BTN - lh) * 0.5,
            measure(&words_label, &label_style) + 2.0,
            lh,
        ),
        words_label,
        label_style,
    ));

    // Circular controls: settings, edit (only for editable kinds), open.
    out.extend(circle_button(hl.settings, "settings", tool_bg, icon_color));
    let editing = edit.is_some();
    if let Some(e) = hl.edit {
        out.extend(circle_button(
            e,
            if editing { "check" } else { "list-box" },
            if editing { tool_active } else { tool_bg },
            if editing { ink } else { icon_color },
        ));
    }
    out.extend(circle_button(
        hl.open,
        "arrow-up-right",
        tool_bg,
        icon_color,
    ));

    // Copy split button.
    let copy_style = tool_text_style(ink);
    let split = hl.chevron.is_some();
    let radii = if split {
        CornerRadii {
            top_left: BTN * 0.5,
            bottom_left: BTN * 0.5,
            top_right: 0.0,
            bottom_right: 0.0,
        }
    } else {
        CornerRadii::uniform(BTN * 0.5)
    };
    out.push(Node::RoundRect {
        rect: hl.copy,
        radii,
        fill: tool_bg,
    });
    out.extend(center_text(hl.copy, "Copy", copy_style, "copy", ink));
    if let Some(chev) = hl.chevron {
        let open = state.clip_menu_open;
        out.push(Node::RoundRect {
            rect: chev,
            radii: CornerRadii {
                top_left: 0.0,
                bottom_left: 0.0,
                top_right: BTN * 0.5,
                bottom_right: BTN * 0.5,
            },
            fill: if open { tool_active } else { tool_bg },
        });
        out.push(fill(
            Rect::new(chev.x, chev.y + 7.0, 1.0, BTN - 14.0),
            0.0,
            fade(TOOL_DIVIDER, fill_a),
        ));
        let g = 14.0;
        out.push(Node::Glyph {
            rect: Rect::new(chev.x + (CHEV_W - g) * 0.5, chev.y + (BTN - g) * 0.5, g, g),
            name: "chevron-down",
            color: if open { ink } else { icon_color },
        });
    }

    // Close.
    out.push(fill(hl.close, BTN * 0.5, tool_bg));
    let g = 13.0;
    out.push(Node::Glyph {
        rect: Rect::new(
            hl.close.x + (BTN - g) * 0.5,
            hl.close.y + (BTN - g) * 0.5,
            g,
            g,
        ),
        name: "x",
        color: ink,
    });

    // Body by kind.
    match kind {
        Kind::Color => {
            let color = current_color(entry, edit);
            let swatch = swatch_rect(pr);
            let swatch_rgba = Rgba::rgba(color.r, color.g, color.b, fill_a);
            out.push(fill(swatch, 14.0, swatch_rgba));
            out.push(stroke(
                swatch,
                14.0,
                Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
                1.0,
            ));
            let rows = row_rects(pr);
            let labels = ["Saved", "HEX", "RGB", "CMYK", "HSL"];
            let values = format_rows(color);
            let label_style = TextStyle {
                size: 11.0,
                weight: Weight::Regular,
                color: fade(INK_DIM, alpha),
                ..Default::default()
            };
            let value_style = TextStyle {
                size: 13.0,
                weight: Weight::Regular,
                tabular: true,
                color: fade(INK, alpha),
                ..Default::default()
            };
            for (i, row) in rows.into_iter().enumerate() {
                out.push(fill(
                    row,
                    10.0,
                    Rgba::rgba(ROW_BG.r, ROW_BG.g, ROW_BG.b, fill_a),
                ));
                let hex_editing = i == 1 && editing;
                if hex_editing {
                    let valid = normalized_hex(edit.unwrap_or("")).is_some();
                    out.push(stroke(
                        row,
                        10.0,
                        if valid {
                            Rgba::rgba(ACCENT.r, ACCENT.g, ACCENT.b, 0.75 * fill_a)
                        } else {
                            Rgba::rgba(ERROR.r, ERROR.g, ERROR.b, 0.85 * fill_a)
                        },
                        1.0,
                    ));
                }
                let llh = line_height(&label_style);
                out.push(text(
                    Rect::new(
                        row.x + 12.0,
                        row.y + (row.h - llh) * 0.5,
                        ROW_LABEL_W - 12.0,
                        llh,
                    ),
                    labels[i],
                    label_style.clone(),
                ));
                let vx = row.x + ROW_LABEL_W;
                let vw = row.max_x() - vx - 12.0;
                if hex_editing {
                    let buf = edit.unwrap_or("");
                    let valid = normalized_hex(buf).is_some();
                    let edit_style = TextStyle {
                        size: 15.0,
                        weight: Weight::Semibold,
                        tabular: true,
                        color: fade(INK, alpha),
                        ..Default::default()
                    };
                    let elh = line_height(&edit_style);
                    let ey = row.y + (row.h - elh) * 0.5;
                    let shown = fit(buf, &edit_style, vw - 140.0);
                    let caret_x = vx + measure(&shown, &edit_style);
                    out.push(text(Rect::new(vx, ey, vw, elh), shown, edit_style));
                    out.push(fill(
                        Rect::new(caret_x, row.y + 7.0, 1.5, row.h - 14.0),
                        0.75,
                        Rgba::rgba(INK.r, INK.g, INK.b, fill_a),
                    ));
                    let hint = if valid {
                        "Enter to save · Esc to cancel"
                    } else {
                        "Enter a hex colour, e.g. #FF8800"
                    };
                    let hint_style = TextStyle {
                        size: 9.5,
                        color: if valid {
                            fade(INK_DIM, alpha)
                        } else {
                            fade(ERROR, alpha)
                        },
                        align: Align::End,
                        ..Default::default()
                    };
                    let hlh = line_height(&hint_style);
                    let hw = measure(hint, &hint_style);
                    out.push(text(
                        Rect::new(
                            row.max_x() - 12.0 - hw,
                            row.y + (row.h - hlh) * 0.5,
                            hw + 1.0,
                            hlh,
                        ),
                        hint,
                        hint_style,
                    ));
                } else {
                    let vlh = line_height(&value_style);
                    let shown = fit(&values[i], &value_style, vw);
                    out.push(text(
                        Rect::new(vx, row.y + (row.h - vlh) * 0.5, vw + 1.0, vlh),
                        shown,
                        value_style.clone(),
                    ));
                }
            }
        }
        Kind::Text | Kind::RichText | Kind::Link => {
            let card = body_card_rect(pr);
            let editing_text = editing;
            // The inset card is the reading surface; no second slab on top.
            let text_color = if kind == Kind::Link { ACCENT } else { INK };
            let style = TextStyle {
                size: 13.0,
                weight: Weight::Regular,
                color: fade(text_color, alpha),
                ..Default::default()
            };
            let lh = line_height(&style);
            let step = lh + 3.0;
            // Text sits flush with the body card's left edge (aligned with the
            // swatch and format rows); an extra inner inset here read as the
            // text starting too far from the window's left side.
            let inner = card;
            let max_lines = ((inner.h / step).floor() as usize).max(1);
            if editing_text {
                let buf = edit.unwrap_or("");
                let lines = wrap_chars_tail(buf, &style, inner.w, max_lines);
                let start_y = inner.y + inner.h - lines.len() as f32 * step;
                for (i, line) in lines.iter().enumerate() {
                    if line.is_empty() {
                        continue;
                    }
                    out.push(text(
                        Rect::new(inner.x, start_y + i as f32 * step, inner.w, lh),
                        line.clone(),
                        style.clone(),
                    ));
                }
                let last = lines.last().cloned().unwrap_or_default();
                let caret_x = (inner.x + measure(&last, &style)).min(inner.max_x() - 2.0);
                let caret_y = start_y + (lines.len().saturating_sub(1)) as f32 * step;
                out.push(fill(
                    Rect::new(caret_x, caret_y + 1.0, 1.5, lh),
                    0.75,
                    Rgba::rgba(text_color.r, text_color.g, text_color.b, fill_a),
                ));
            } else if entry.text.trim().is_empty() {
                out.push(text(
                    Rect::new(inner.x, inner.y, inner.w, lh),
                    "Empty text",
                    TextStyle {
                        size: 13.0,
                        weight: Weight::Regular,
                        color: fade(INK_DIM, alpha),
                        ..Default::default()
                    },
                ));
            } else {
                let (lines, _) = wrap_words(&entry.text, &style, inner.w, max_lines);
                for (i, line) in lines.iter().enumerate() {
                    if line.is_empty() {
                        continue;
                    }
                    out.push(text(
                        Rect::new(inner.x, inner.y + i as f32 * step, inner.w, lh),
                        line.clone(),
                        style.clone(),
                    ));
                }
            }
        }
        Kind::Photo | Kind::Video => {
            let card = body_card_rect(pr);
            let preview = if kind == Kind::Photo {
                crate::services::clipboard::preview_handle(entry.at)
            } else {
                None
            };
            if let Some(handle) = preview {
                // Local thumbnail saved when the image was captured; drawn
                // cover-fit into the rounded card by the renderer.
                out.push(Node::Image {
                    rect: card,
                    handle: crate::core::scene::ImageHandle(handle),
                    radii: CornerRadii::uniform(14.0),
                    opacity: alpha,
                    blur: 0.0,
                    cover: true,
                    src: None,
                });
                out.push(stroke(
                    card,
                    14.0,
                    Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
                    1.0,
                ));
                let cap_style = TextStyle {
                    size: 10.5,
                    weight: Weight::Semibold,
                    color: fade(INK, alpha),
                    align: Align::Center,
                    ..Default::default()
                };
                let cap = fit(&entry.text, &cap_style, card.w - 40.0);
                let cw = measure(&cap, &cap_style);
                let clh = line_height(&cap_style);
                let pill = Rect::new(
                    card.x + (card.w - cw) * 0.5 - 10.0,
                    card.max_y() - 30.0,
                    cw + 20.0,
                    20.0,
                );
                out.push(fill(
                    pill,
                    10.0,
                    Rgba::rgba(FIELD.r, FIELD.g, FIELD.b, 0.90 * fill_a),
                ));
                out.push(stroke(
                    pill,
                    10.0,
                    Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
                    1.0,
                ));
                out.push(text(
                    Rect::new(pill.x + 10.0, pill.y + (pill.h - clh) * 0.5, cw, clh),
                    cap,
                    cap_style,
                ));
            } else {
                out.push(fill(card, 14.0, body));
                out.push(stroke(
                    card,
                    14.0,
                    Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
                    1.0,
                ));
                let glyph = 44.0;
                let gx = card.x + (card.w - glyph) * 0.5;
                let gy = card.y + card.h * 0.34 - glyph * 0.5;
                out.push(Node::Glyph {
                    rect: Rect::new(gx, gy, glyph, glyph),
                    name: type_icon(kind),
                    color: fade(INK_DIM, alpha),
                });
                let cap_style = TextStyle {
                    size: 14.0,
                    weight: Weight::Semibold,
                    color: fade(INK, alpha),
                    align: Align::Center,
                    ..Default::default()
                };
                let clh = line_height(&cap_style);
                let cap = fit(&entry.text, &cap_style, card.w - 48.0);
                out.push(text(
                    Rect::new(card.x + 24.0, gy + glyph + 20.0, card.w - 48.0, clh),
                    cap,
                    cap_style,
                ));
                let sub_style = TextStyle {
                    size: 10.0,
                    weight: Weight::Regular,
                    color: fade(INK_DIM, alpha),
                    align: Align::Center,
                    ..Default::default()
                };
                let slh = line_height(&sub_style);
                let sub = if kind == Kind::Video {
                    "Clipboard video"
                } else {
                    "Clipboard image"
                };
                out.push(text(
                    Rect::new(
                        card.x + 24.0,
                        gy + glyph + 20.0 + clh + 6.0,
                        card.w - 48.0,
                        slh,
                    ),
                    sub,
                    sub_style,
                ));
            }
        }
    }

    // Copy dropdown floats above the body.
    if state.clip_menu_open {
        if let Some(mr) = menu_rect(pr, entry) {
            out.push(fill(
                mr,
                12.0,
                Rgba::rgba(MENU_BG.r, MENU_BG.g, MENU_BG.b, 0.98 * fill_a),
            ));
            out.push(stroke(
                mr,
                12.0,
                Rgba::rgba(BORDER.r, BORDER.g, BORDER.b, BORDER.a * fill_a),
                1.0,
            ));
            let item_style = tool_text_style(fade(TOOL_INK, alpha));
            let ilh = line_height(&item_style);
            for (i, label) in MENU_ITEMS.iter().enumerate() {
                let item = menu_item_rect(mr, i);
                if state.clip_menu_hover == Some(i) {
                    out.push(fill(
                        item,
                        8.0,
                        Rgba::rgba(MENU_HOVER.r, MENU_HOVER.g, MENU_HOVER.b, fill_a),
                    ));
                }
                out.push(text(
                    Rect::new(
                        item.x + 12.0,
                        item.y + (item.h - ilh) * 0.5,
                        item.w - 24.0,
                        ilh,
                    ),
                    *label,
                    item_style.clone(),
                ));
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::clipboard::{Entry, IMAGE_KIND};

    fn entry(text: &str, kind: char) -> Entry {
        Entry {
            text: text.to_string(),
            at: 1,
            kind,
            source: String::new(),
        }
    }

    fn pr() -> Rect {
        window_rect(800.0, 500.0)
    }

    #[test]
    fn colour_math_and_normalization_still_round_trip() {
        let c = crate::ui::clipboard::parse_color("#e38800").unwrap();
        assert_eq!(hex_of(c), "#E38800");
        assert_eq!(normalized_hex(" e38800 ").as_deref(), Some("#E38800"));
        assert_eq!(normalized_hex("#fff").as_deref(), Some("#FFFFFF"));
        let [_hex, rgb, _cmyk, _hsl] = saved_values(c);
        assert_eq!(rgb, "rgb(227, 136, 0)");
        let rows = format_rows(c);
        assert_eq!(rows[0], "#E38800");
        assert_eq!(rows[1], "#E38800");
    }

    #[test]
    fn kinds_cover_all_clipboard_entry_shapes() {
        assert_eq!(kind_of(&entry("#E38800", 'A')), Kind::Color);
        assert_eq!(kind_of(&entry("https://example.com", 'A')), Kind::Link);
        assert_eq!(kind_of(&entry("one\ntwo", 'A')), Kind::RichText);
        assert_eq!(kind_of(&entry("hello", 'A')), Kind::Text);
        assert_eq!(kind_of(&entry("Image 800 × 600", IMAGE_KIND)), Kind::Photo);
        assert_eq!(kind_of(&entry("Video copied", IMAGE_KIND)), Kind::Video);
        assert_eq!(type_label(Kind::RichText), "Rich text");
        assert_eq!(type_label(Kind::Photo), "Photo");
        assert_eq!(type_label(Kind::Video), "Video");
    }

    #[test]
    fn text_transformations_match_their_labels() {
        assert_eq!(upper_case("Hello world"), "HELLO WORLD");
        assert_eq!(lower_case("Hello WORLD"), "hello world");
        assert_eq!(sentence_case("hELLO WORLD"), "Hello world");
        assert_eq!(
            sentence_case("first line.\nSECOND LINE"),
            "First line.\nSecond line"
        );
        assert_eq!(title_case("hello WORLD"), "Hello World");
        assert_eq!(title_case("one two\nthree four"), "One Two\nThree Four");
        let e = entry("hello WORLD", 'A');
        assert_eq!(menu_value(&e, None, 0).as_deref(), Some("HELLO WORLD"));
        assert_eq!(menu_value(&e, None, 3).as_deref(), Some("Hello World"));
        assert_eq!(menu_value(&e, None, 4), None);
    }

    #[test]
    fn every_header_control_has_a_hit_rect() {
        let e = entry("hello", 'A');
        let p = pr();
        let f = folder_rect(p);
        assert_eq!(hit(p, &e, None, f.x + 1.0, f.y + 1.0), Some(Hit::Folder));
        let c = close_rect(p);
        assert_eq!(hit(p, &e, None, c.x + 1.0, c.y + 1.0), Some(Hit::Close));
        let edit = edit_rect(p, &e).unwrap();
        assert_eq!(
            hit(p, &e, None, edit.x + 1.0, edit.y + 1.0),
            Some(Hit::Edit)
        );
        let copy = copy_rect(p, &e);
        assert_eq!(
            hit(p, &e, None, copy.x + 1.0, copy.y + 1.0),
            Some(Hit::Copy)
        );
        let chev = chevron_rect(p, &e).unwrap();
        assert_eq!(
            hit(p, &e, None, chev.x + 1.0, chev.y + 1.0),
            Some(Hit::CopyMenu)
        );
    }

    #[test]
    fn photo_has_copy_and_close_but_no_edit_or_dropdown() {
        let e = entry("Image 800 × 600", IMAGE_KIND);
        let p = pr();
        assert!(edit_rect(p, &e).is_none());
        assert!(chevron_rect(p, &e).is_none());
        assert!(menu_rect(p, &e).is_none());
        let copy = copy_rect(p, &e);
        assert_eq!(
            hit(p, &e, None, copy.x + 1.0, copy.y + 1.0),
            Some(Hit::Copy)
        );
        let c = close_rect(p);
        assert_eq!(hit(p, &e, None, c.x + 1.0, c.y + 1.0), Some(Hit::Close));
    }

    #[test]
    fn colour_rows_hit_hex_and_formats() {
        let e = entry("#E38800", 'A');
        let p = pr();
        let rows = row_rects(p);
        assert_eq!(
            hit(p, &e, None, rows[1].x + 1.0, rows[1].y + 1.0),
            Some(Hit::HexRow)
        );
        assert_eq!(
            hit(p, &e, None, rows[2].x + 1.0, rows[2].y + 1.0),
            Some(Hit::Format(0))
        );
        assert_eq!(
            hit(p, &e, None, rows[3].x + 1.0, rows[3].y + 1.0),
            Some(Hit::Format(1))
        );
        assert_eq!(
            hit(p, &e, None, rows[4].x + 1.0, rows[4].y + 1.0),
            Some(Hit::Format(2))
        );
        // While editing, the saved rows behind the live field are inert.
        assert_eq!(
            hit(p, &e, Some("#12"), rows[1].x + 1.0, rows[1].y + 1.0),
            None
        );
    }

    #[test]
    fn copy_dropdown_rows_and_values_agree() {
        let e = entry("hello WORLD", 'A');
        let p = pr();
        let mr = menu_rect(p, &e).unwrap();
        assert_eq!(menu_hit(p, &e, mr.x + 2.0, mr.y + 2.0), None);
        for (i, _) in MENU_ITEMS.iter().enumerate() {
            let item = menu_item_rect(mr, i);
            assert_eq!(menu_hit(p, &e, item.x + 2.0, item.y + 2.0), Some(i));
            assert!(menu_value(&e, None, i).is_some());
        }
        assert_eq!(menu_hit(p, &e, mr.max_x(), mr.max_y()), None);
    }

    #[test]
    fn editing_colour_previews_live_and_copies_shown_colour() {
        let e = entry("#E38800", 'A');
        let c = current_color(&e, Some("#00ff00"));
        assert_eq!(hex_of(c), "#00FF00");
        assert_eq!(copy_value(&e, Some("#00ff00")), "#00FF00");
        // Invalid partial input keeps the original colour.
        assert_eq!(hex_of(current_color(&e, Some("#zz"))), "#E38800");
        assert_eq!(copy_value(&e, Some("#zz")), "#E38800");
    }

    #[test]
    fn text_copy_uses_live_edit_buffer() {
        let e = entry("hello", 'A');
        assert_eq!(copy_value(&e, None), "hello");
        assert_eq!(copy_value(&e, Some("hello there")), "hello there");
        let c = entry("#E38800", 'A');
        assert_eq!(current_text(&c, Some("ff0000")), "#FF0000");
        let img = entry("Image 800 × 600", IMAGE_KIND);
        assert_eq!(copy_value(&img, None), "Image 800 × 600");
    }

    #[test]
    fn wrapping_truncates_with_an_ellipsis_and_preserves_blank_lines() {
        let style = TextStyle {
            size: 13.0,
            ..Default::default()
        };
        let (lines, trunc) = wrap_words("a\n\nb", &style, 500.0, 10);
        assert!(!trunc);
        assert_eq!(lines, vec!["a".to_string(), String::new(), "b".to_string()]);
        let long = "word ".repeat(80);
        let (lines, trunc) = wrap_words(&long, &style, 200.0, 2);
        assert!(trunc);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
        assert!(measure(&lines[1], &style) <= 200.0);
    }

    #[test]
    fn tail_wrap_keeps_the_end_visible_for_long_editing_buffers() {
        let style = TextStyle {
            size: 13.0,
            ..Default::default()
        };
        let text = format!("{}final", "line\n".repeat(40));
        let lines = wrap_chars_tail(&text, &style, 500.0, 5);
        assert!(lines.len() <= 5);
        assert_eq!(lines.last().map(String::as_str), Some("final"));
    }

    #[test]
    fn popout_surface_matches_the_notch_body_colour() {
        let mut state = ViewState::default();
        state.notch_bg = Rgba::rgb(0.22, 0.31, 0.44);
        let rendered = nodes(&state, &entry("hello", 'A'), pr(), 1.0);
        match rendered.first() {
            Some(Node::RoundRect { fill, radii, .. }) => {
                assert_eq!(*fill, state.notch_bg);
                assert_eq!(radii.top_left, PANEL_RADIUS_REF);
                assert_eq!(radii.bottom_left, PANEL_RADIUS_REF);
                assert_eq!(radii.top_right, PANEL_RADIUS_REF);
                assert_eq!(radii.bottom_right, PANEL_RADIUS_REF);
            }
            _ => panic!("first node should be the window body fill"),
        }
        // Then the inset card, on the same synced background as the window.
        let inner = inner_rect(pr());
        match rendered.get(1) {
            Some(Node::RoundRect { rect, fill, radii }) => {
                assert_eq!(*rect, inner);
                assert_eq!(*fill, state.notch_bg);
                assert_eq!(radii.top_left, PANEL_RADIUS_REF);
                assert_eq!(radii.bottom_right, PANEL_RADIUS_REF);
            }
            _ => panic!("second node should be the inset card fill"),
        }
        match rendered.get(2) {
            Some(Node::RoundRectStroke { rect, .. }) => assert_eq!(*rect, inner),
            _ => panic!("third node should be the inset card outline"),
        }
        // The next node after the card is the folder pill.
        assert!(matches!(rendered.get(3), Some(Node::RoundRect { .. })));
    }

    #[test]
    fn header_stats_ignore_line_breaks_and_pluralize() {
        assert_eq!(text_stats("one two\nthree"), (12, 3));
        assert_eq!(text_stats(""), (0, 0));
        assert_eq!(count_label(1, "character", "characters"), "1 character");
        assert_eq!(
            count_label(788, "character", "characters"),
            "788 characters"
        );
        assert_eq!(count_label(124, "word", "words"), "124 words");
        assert_eq!(count_label(100_000, "word", "words"), "100.0k words");
    }

    #[test]
    fn header_left_pills_never_collide_with_actions() {
        let p = pr();
        let cases: Vec<(String, char)> = vec![
            ("hello".into(), 'A'),
            ("one\ntwo three".into(), 'A'),
            ("#E38800".into(), 'A'),
            ("Image 800 × 600".into(), IMAGE_KIND),
            ("a ".repeat(8192), 'A'),
            ("x".repeat(MAX_EDIT_CHARS), 'A'),
        ];
        for (text, kind) in cases {
            let e = entry(&text, kind);
            let l = header_layout(p, &e, None);
            assert!(l.folder.max_x() < l.mode.x, "{text:?}");
            assert!(l.mode.max_x() < l.chars.x, "{text:?}");
            assert!(l.chars.max_x() < l.words.x, "{text:?}");
            assert!(
                l.words.max_x() <= l.settings.x - LEFT_GAP + 0.01,
                "{text:?}: words end at {} but actions start at {}",
                l.words.max_x(),
                l.settings.x
            );
            assert!(l.settings.max_x() < l.open.x, "{text:?}");
            if let Some(edit) = l.edit {
                assert!(l.settings.max_x() < edit.x);
                assert!(edit.max_x() < l.open.x);
            }
            assert!(l.open.max_x() < l.copy.x, "{text:?}");
            if let Some(chev) = l.chevron {
                assert_eq!(chev.x, l.copy.max_x());
                assert_eq!(chev.x + chev.w, l.copy.x + COPY_GROUP_W);
            }
            let group_right = l.chevron.map_or(l.copy.max_x(), |c| c.max_x());
            assert!(group_right < l.close.x);
        }
    }

    #[test]
    fn settings_and_open_are_hittable_and_edit_hides_for_media() {
        let p = pr();
        let e = entry("hello", 'A');
        let s = settings_rect(p, &e);
        assert_eq!(
            hit(p, &e, None, s.x + s.w * 0.5, s.y + s.h * 0.5),
            Some(Hit::Settings)
        );
        let o = open_rect(p, &e);
        assert_eq!(
            hit(p, &e, None, o.x + o.w * 0.5, o.y + o.h * 0.5),
            Some(Hit::Open)
        );
        let img = entry("Image 800 × 600", IMAGE_KIND);
        assert!(edit_rect(p, &img).is_none());
        let is = settings_rect(p, &img);
        let io = open_rect(p, &img);
        assert_eq!(io.x, is.max_x() + CIRCLE_GAP);
        assert_eq!(
            hit(p, &img, None, is.x + 1.0, is.y + 1.0),
            Some(Hit::Settings)
        );
        assert_eq!(hit(p, &img, None, io.x + 1.0, io.y + 1.0), Some(Hit::Open));
    }

    #[test]
    fn nodes_render_every_entry_kind_without_panicking() {
        let mut state = ViewState::default();
        let p = pr();
        for e in [
            entry("#E38800", 'A'),
            entry("hello", 'A'),
            entry("one\ntwo", 'A'),
            entry("https://example.com", 'A'),
            entry("Image 800 × 600", IMAGE_KIND),
            entry("Video copied", IMAGE_KIND),
        ] {
            let rendered = nodes(&state, &e, p, 1.0);
            assert!(rendered.len() > 10);
            state.clip_edit = Some("#12".into());
            let _ = nodes(&state, &e, p, 1.0);
            state.clip_edit = None;
            state.clip_menu_open = true;
            state.clip_menu_hover = Some(1);
            let _ = nodes(&state, &e, p, 1.0);
            state.clip_menu_open = false;
        }
    }
}
