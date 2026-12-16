//! Clipboard tab: toolbar with a rounded search field + action circles, a
//! horizontally scrolling filter-chip row, and day-grouped cards in a
//! vertically scrolling history band. Pure builder: geometry helpers are
//! shared with `hit()` so drawing and clicks always agree.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::services::clipboard::Entry;
use crate::ui::{layout, line_height, measure, ViewState, PANEL_PAD};

fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

pub const SEARCH_H: f32 = 32.0;
pub const CHIP_H: f32 = 24.0;
const CIRCLE: f32 = 24.0;
const GAP: f32 = 8.0;
const ITEM_GAP: f32 = 6.0;
const TOP_PAD: f32 = 8.0;
const CARD_H: f32 = 68.0;
const CARD_GAP: f32 = 6.0;
const DAY_H: f32 = 14.0;
const COLS: usize = 3;
pub const PREVIEW_CHARS: usize = 44;

const CARD_BG: Rgba = Rgba::rgba(39.0 / 255.0, 38.0 / 255.0, 39.0 / 255.0, 1.0);
const FIELD: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.08);
const CHIP_BG: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.07);
const INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.92);
const INK_DIM: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.45);
const ACCENT: Rgba = Rgba::rgb(0.2078, 0.5176, 0.8941);
const STAR_ON: Rgba = Rgba::rgb(1.0, 0.82, 0.32);

/// Built-in filter chips, in order. All and History show everything; the
/// rest are derived from entry contents (see [`class_of`]).
pub const FILTER_NAMES: [&str; 6] = ["All", "History", "Prompts", "Colors", "Assets", "Inspirations"];
const FIRST_CUSTOM: usize = 6;

/// Icon buttons at the right of the search row (reference toolbar).
pub const TOOL_ICONS: [&str; 4] = ["edit", "scan", "dropper", "expand"];
/// Three circular filter buttons at the start of the chip row.
pub const CIRCLE_ICONS: [&str; 3] = ["star", "grid", "corner"];

fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

/// Which built-in bucket an entry belongs to: 2 Prompts (plain text),
/// 3 Colors (hex/rgb), 4 Assets (images), 5 Inspirations (links).
pub fn class_of(e: &Entry) -> usize {
    if e.is_image() {
        return 4;
    }
    let t = e.text.trim().to_ascii_lowercase();
    if parse_color(&e.text).is_some() {
        return 3;
    }
    if t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("www.")
        || t.starts_with("mailto:")
    {
        return 5;
    }
    2
}

/// Parse a copied hex (`#rgb`, `#rrggbb`) or `rgb(...)`/`rgba(...)` color.
pub fn parse_color(text: &str) -> Option<Rgba> {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix('#') {
        let h: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<Vec<_>>>()?;
        return match h.len() {
            3 | 4 => Some(Rgba::rgba(
                h[0] as f32 / 15.0,
                h[1] as f32 / 15.0,
                h[2] as f32 / 15.0,
                1.0,
            )),
            6 | 8 => Some(Rgba::rgba(
                (h[0] * 16 + h[1]) as f32 / 255.0,
                (h[2] * 16 + h[3]) as f32 / 255.0,
                (h[4] * 16 + h[5]) as f32 / 255.0,
                1.0,
            )),
            _ => None,
        };
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("rgb(") || low.starts_with("rgba(") {
        let inner = t.split_once('(')?.1.trim_end_matches(')');
        let nums: Vec<f32> = inner
            .split(',')
            .take(3)
            .map(|p| p.trim().parse::<f32>().ok())
            .collect::<Option<Vec<_>>>()?;
        if nums.len() == 3 {
            return Some(Rgba::rgba(
                (nums[0] / 255.0).clamp(0.0, 1.0),
                (nums[1] / 255.0).clamp(0.0, 1.0),
                (nums[2] / 255.0).clamp(0.0, 1.0),
                1.0,
            ));
        }
    }
    None
}

/// Total entries in a built-in category.
pub fn count_for(entries: &[Entry], filter: usize) -> usize {
    match filter {
        0 | 1 => entries.len(),
        f @ 2..=5 => entries.iter().filter(|e| class_of(e) == f).count(),
        _ => 0,
    }
}

fn custom_matches(label: &str, e: &Entry) -> bool {
    let needle = label.to_ascii_lowercase();
    if needle.starts_with("custom ") {
        return true;
    }
    e.text.to_ascii_lowercase().contains(&needle)
}

/// Whether `e` passes the active filter, star filter and search query.
pub fn matches(
    e: &Entry,
    filter: usize,
    custom: &[String],
    query: &str,
    star_only: bool,
    fav: &[u64],
) -> bool {
    if star_only && !fav.contains(&e.at) {
        return false;
    }
    let in_filter = match filter {
        0 | 1 => true,
        2..=5 => class_of(e) == filter,
        i => custom
            .get(i - FIRST_CUSTOM)
            .map_or(true, |label| custom_matches(label, e)),
    };
    if !in_filter {
        return false;
    }
    let q = query.trim().to_ascii_lowercase();
    q.is_empty() || e.text.to_ascii_lowercase().contains(&q)
}

/// Indices into `entries` of the cards the tab shows, newest first.
pub fn visible(
    entries: &[Entry],
    filter: usize,
    custom: &[String],
    query: &str,
    star_only: bool,
    fav: &[u64],
) -> Vec<usize> {
    (0..entries.len())
        .filter(|&i| matches(&entries[i], filter, custom, query, star_only, fav))
        .collect()
}

/// Second pass for callers that don't filter by favourites (UI drawing).
pub fn visible_default(entries: &[Entry], state: &ViewState) -> Vec<usize> {
    visible(
        entries,
        state.clip_filter,
        &state.clip_custom,
        &state.clip_query,
        state.clip_star_only,
        &state.clip_fav,
    )
}

fn fit(s: &str, style: &TextStyle, max_w: f32) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let mut next = out.clone();
        next.push(c);
        if measure(&next, style) > max_w {
            break;
        }
        out = next;
    }
    out
}

fn ago(at: u64, now: u64) -> String {
    let d = now.saturating_sub(at);
    if d < 60 {
        "just now".to_string()
    } else if d < 3600 {
        format!("{} min ago", d / 60)
    } else if d < 86400 {
        format!("{} hr ago", d / 3600)
    } else if d < 172800 {
        "Yesterday".to_string()
    } else {
        format!("{} days ago", d / 86400)
    }
}

fn day_label(day: u64, today: u64) -> String {
    if day == today {
        "Today".to_string()
    } else if day + 1 == today {
        "Yesterday".to_string()
    } else if today >= day {
        format!("{} days ago", today - day)
    } else {
        "Today".to_string()
    }
}

/// Stable per-chip accent: FNV hash of the label into a fixed palette, so a
/// chip keeps its colour across open/close and restarts.
fn chip_color(label: &str) -> Rgba {
    const PALETTE: [Rgba; 8] = [
        Rgba::rgb(0.45, 0.62, 0.95),
        Rgba::rgb(0.72, 0.54, 0.96),
        Rgba::rgb(0.96, 0.55, 0.70),
        Rgba::rgb(0.96, 0.68, 0.40),
        Rgba::rgb(0.42, 0.82, 0.58),
        Rgba::rgb(0.36, 0.80, 0.82),
        Rgba::rgb(0.92, 0.84, 0.42),
        Rgba::rgb(0.93, 0.48, 0.44),
    ];
    let mut h: u32 = 2166136261;
    for b in label.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}

/// Toolbar geometry: the search pill plus its four circular action buttons.
pub fn toolbar(fw: f32, top: f32) -> (Rect, Vec<(Rect, &'static str)>) {
    let n = TOOL_ICONS.len() as f32;
    let buttons_w = n * CIRCLE + (n - 1.0) * ITEM_GAP;
    let y = top + TOP_PAD;
    let search = Rect::new(
        PANEL_PAD,
        y,
        (fw - PANEL_PAD * 2.0 - buttons_w - GAP).max(40.0),
        SEARCH_H,
    );
    let bx0 = search.max_x() + GAP;
    let buttons = TOOL_ICONS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            (
                Rect::new(
                    bx0 + i as f32 * (CIRCLE + ITEM_GAP),
                    y + (SEARCH_H - CIRCLE) * 0.5,
                    CIRCLE,
                    CIRCLE,
                ),
                *name,
            )
        })
        .collect();
    (search, buttons)
}

/// Chip-row band rect (clipped horizontally when scrolling).
pub fn chips_band(fw: f32, top: f32) -> Rect {
    let (s, _) = toolbar(fw, top);
    Rect::new(
        PANEL_PAD,
        s.max_y() + GAP,
        fw - PANEL_PAD * 2.0,
        CHIP_H,
    )
}

/// Entries the chip row holds: 3 circles, built-in pills, custom pills, plus.
/// Returned rects are pre-scroll (x from 0 in row space) plus total width.
fn chip_items(
    entries: &[Entry],
    custom: &[String],
) -> (Vec<(Rect, String, usize)>, f32) {
    let style = TextStyle::numeric(10.0);
    let mut out: Vec<(Rect, String, usize)> = Vec::new();
    let mut x = 0.0;
    // Circles first: star (index 100), grid (101), corner (102).
    for (i, _) in CIRCLE_ICONS.iter().enumerate() {
        out.push((
            Rect::new(x, (CHIP_H - CIRCLE) * 0.5, CIRCLE, CIRCLE),
            String::new(),
            100 + i,
        ));
        x += CIRCLE + ITEM_GAP;
    }
    let mut labels: Vec<(String, usize)> = FILTER_NAMES
        .iter()
        .enumerate()
        .map(|(i, n)| (format!("{n} {}", count_for(entries, i)), i))
        .collect();
    for (i, label) in custom.iter().enumerate() {
        let count = entries
            .iter()
            .filter(|e| custom_matches(label, e))
            .count();
        labels.push((format!("{label} {count}"), FIRST_CUSTOM + i));
    }
    for (label, filter) in labels {
        let w = (measure(&label, &style) + 18.0).max(28.0);
        out.push((Rect::new(x, 0.0, w, CHIP_H), label, filter));
        x += w + ITEM_GAP;
    }
    // Trailing plus circle.
    out.push((Rect::new(x, 0.0, CIRCLE, CHIP_H), String::new(), 999));
    x += CIRCLE;
    (out, x)
}

/// Total chip row width and the scroll clamp.
pub fn chip_scroll_max(entries: &[Entry], custom: &[String], avail_w: f32) -> f32 {
    let (_, total) = chip_items(entries, custom);
    (total - avail_w).max(0.0)
}

/// Chip rects in panel space after scroll + clipping.
pub fn chip_rects(
    fw: f32,
    top: f32,
    entries: &[Entry],
    custom: &[String],
    scroll: f32,
) -> Vec<(Rect, String, usize)> {
    let band = chips_band(fw, top);
    let max_s = chip_scroll_max(entries, custom, band.w);
    let s = scroll.clamp(0.0, max_s);
    chip_items(entries, custom)
        .0
        .into_iter()
        .filter_map(|(mut r, label, id)| {
            r.x += band.x - s;
            if r.max_x() <= band.x || r.x >= band.max_x() {
                None
            } else {
                Some((r, label, id))
            }
        })
        .collect()
}

/// One card in the history band (panel space, already scrolled).
#[derive(Debug, Clone, Copy)]
pub struct Card {
    pub entry: usize,
    pub rect: Rect,
}

/// History band rect (the clipped scroll viewport).
pub fn history_band(fw: f32, fh: f32, top: f32) -> Rect {
    let band = chips_band(fw, top);
    let y = band.max_y() + GAP;
    let bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(y);
    Rect::new(PANEL_PAD, y, fw - PANEL_PAD * 2.0, bottom - y)
}

fn day_groups(list: &[usize], entries: &[Entry], now: u64) -> Vec<(String, Vec<usize>)> {
    let today = now / 86400;
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for &idx in list {
        let day = entries[idx].at / 86400;
        let label = day_label(day, today);
        match groups.last_mut() {
            Some((l, v)) if *l == label => v.push(idx),
            _ => groups.push((label, vec![idx])),
        }
    }
    groups
}

/// Total height of all day sections for the current filter state.
pub fn content_height(
    _fw: f32,
    _top: f32,
    entries: &[Entry],
    state: &ViewState,
    now: u64,
) -> f32 {
    let list = visible_default(entries, state);
    let groups = day_groups(&list, entries, now);
    let mut h = 0.0;
    for (_, v) in &groups {
        let rows = v.len().div_ceil(COLS);
        h += DAY_H + 2.0 + rows as f32 * (CARD_H + CARD_GAP);
    }
    h
}

/// Lay out the day headers and cards inside the history band, scrolled.
pub fn cards(
    fw: f32,
    fh: f32,
    top: f32,
    entries: &[Entry],
    state: &ViewState,
    now: u64,
) -> (Vec<(String, Rect)>, Vec<Card>, f32) {
    let band = history_band(fw, fh, top);
    let list = visible_default(entries, state);
    let card_w = ((band.w - 2.0 * CARD_GAP) / COLS as f32).max(40.0);
    let total = content_height(fw, top, entries, state, now);
    let max_scroll = (total - band.h).max(0.0);
    let scroll = state.clip_hist_scroll.clamp(0.0, max_scroll);
    let mut headers = Vec::new();
    let mut out = Vec::new();
    let mut y = band.y - scroll;
    for (label, idxs) in day_groups(&list, entries, now) {
        let rows = idxs.len().div_ceil(COLS);
        headers.push((label, Rect::new(band.x, y, band.w, DAY_H)));
        y += DAY_H + 2.0;
        for (i, idx) in idxs.into_iter().enumerate() {
            let col = i % COLS;
            let row = i / COLS;
            let x = band.x + col as f32 * (card_w + CARD_GAP);
            let cy = y + row as f32 * (CARD_H + CARD_GAP);
            out.push(Card {
                entry: idx,
                rect: Rect::new(x, cy, card_w, CARD_H),
            });
        }
        y += rows as f32 * (CARD_H + CARD_GAP);
    }
    (headers, out, scroll)
}

/// Star button rect inside a card.
pub fn star_rect(card: &Card) -> Rect {
    Rect::new(card.rect.max_x() - 6.0 - 16.0, card.rect.y + 6.0, 16.0, 16.0)
}

/// Trash button rect inside a card (left of the star).
pub fn trash_rect(card: &Card) -> Rect {
    let s = star_rect(card);
    Rect::new(s.x - 4.0 - 16.0, s.y, 16.0, 16.0)
}

/// What a click on the Clipboard tab landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Search,
    /// Toolbar action circle: 0 edit, 1 scan, 2 dropper, 3 expand.
    Tool(usize),
    /// Chip circle: 0 star, 1 grid, 2 corner.
    Circle(usize),
    /// Filter chip id (0 All, 1 History, 2..5 buckets, 6+ custom, 999 plus).
    Chip(usize),
    /// Card body (entry index).
    Card(usize),
    /// Star toggle for an entry.
    Star(usize),
    /// Trash/remove for an entry.
    Trash(usize),
}

/// First card under panel-space `(x, y)`, if any (for hover).
#[allow(clippy::too_many_arguments)]
pub fn card_at(
    fw: f32,
    fh: f32,
    top: f32,
    entries: &[Entry],
    state: &ViewState,
    now: u64,
    x: f32,
    y: f32,
) -> Option<usize> {
    let band = history_band(fw, fh, top);
    if !band.contains(x, y) {
        return None;
    }
    let (_, cs, _) = cards(fw, fh, top, entries, state, now);
    cs.iter()
        .find(|c| c.rect.contains(x, y))
        .map(|c| c.entry)
}

#[allow(clippy::too_many_arguments)]
pub fn hit(
    fw: f32,
    fh: f32,
    top: f32,
    entries: &[Entry],
    state: &ViewState,
    now: u64,
    x: f32,
    y: f32,
) -> Option<Hit> {
    let (search, tools) = toolbar(fw, top);
    if search.contains(x, y) {
        return Some(Hit::Search);
    }
    for (i, (r, _)) in tools.iter().enumerate() {
        if r.contains(x, y) {
            return Some(Hit::Tool(i));
        }
    }
    let band = chips_band(fw, top);
    if band.contains(x, y) {
        for (r, _, id) in chip_rects(fw, top, entries, &state.clip_custom, state.clip_chip_scroll) {
            if r.contains(x, y) {
                return match id {
                    100..=102 => Some(Hit::Circle(id - 100)),
                    999 => Some(Hit::Chip(999)),
                    f => Some(Hit::Chip(f)),
                };
            }
        }
    }
    let hband = history_band(fw, fh, top);
    if hband.contains(x, y) {
        let (_, cs, _) = cards(fw, fh, top, entries, state, now);
        for c in cs {
            if c.rect.contains(x, y) {
                if star_rect(&c).contains(x, y) {
                    return Some(Hit::Star(c.entry));
                }
                if trash_rect(&c).contains(x, y) {
                    return Some(Hit::Trash(c.entry));
                }
                return Some(Hit::Card(c.entry));
            }
        }
    }
    None
}

fn border(r: Rect, color: Rgba, width: f32) -> Vec<Node> {
    let bar = |rect: Rect| Node::RoundRect {
        rect,
        radii: CornerRadii::uniform(0.5),
        fill: color,
    };
    vec![
        bar(Rect::new(r.x, r.y, r.w, width)),
        bar(Rect::new(r.x, r.y + r.h - width, r.w, width)),
        bar(Rect::new(r.x, r.y, width, r.h)),
        bar(Rect::new(r.x + r.w - width, r.y, width, r.h)),
    ]
}

fn glyph_box(fw: f32, fh: f32, r: Rect, name: &'static str, color: Rgba) -> Node {
    Node::Glyph {
        rect: put(fw, fh, r),
        name,
        color,
    }
}

/// The Clipboard tab's content, laid out under `top`.
pub fn content(fw: f32, fh: f32, top: f32, state: &ViewState, now: u64) -> Vec<Node> {
    let entries = &state.clip_entries;
    let mut out = Vec::new();
    let focus_t = state.clip_focus_t.clamp(0.0, 1.0);

    // 1. Toolbar: rounded search pill (left) + four circular action buttons.
    let (s, tools) = toolbar(fw, top);
    out.push(Node::RoundRect {
        rect: put(fw, fh, s),
        radii: CornerRadii::uniform(SEARCH_H * 0.5),
        fill: blend(FIELD, Rgba::rgba(1.0, 1.0, 1.0, 0.12), focus_t),
    });
    let border_col = blend(
        Rgba::rgba(1.0, 1.0, 1.0, 0.10),
        Rgba::rgba(1.0, 1.0, 1.0, 0.16),
        focus_t,
    );
    out.extend(border(s, border_col, 1.0));
    if focus_t > 0.01 {
        // Soft accent halo ring growing out of the pill: the iOS-style focus
        // transition, driven by the eased `clip_focus_t`.
        let grow = 1.0 + 2.5 * focus_t;
        out.push(Node::RoundRect {
            rect: put(
                fw,
                fh,
                Rect::new(
                    s.x - grow,
                    s.y - grow,
                    s.w + grow * 2.0,
                    s.h + grow * 2.0,
                ),
            ),
            radii: CornerRadii::uniform(SEARCH_H * 0.5 + grow),
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.0),
        });
        // Thin accent ring inside the rim.
        out.extend(border(
            Rect::new(s.x + 1.0, s.y + 1.0, s.w - 2.0, s.h - 2.0),
            blend(ACCENT, ACCENT, 1.0),
            1.0,
        ));
    }
    let mag = 14.0;
    out.push(glyph_box(
        fw,
        fh,
        Rect::new(s.x + 11.0, s.y + (s.h - mag) * 0.5, mag, mag),
        "search",
        blend(INK_DIM, INK, focus_t),
    ));
    let style = TextStyle::numeric(11.5);
    let tx = s.x + 11.0 + mag + 8.0;
    let max_w = (s.max_x() - 12.0 - tx).max(0.0);
    let th = line_height(&style);
    let ty = s.y + (s.h - th) * 0.5;
    let placeholder = "Search".to_string();
    let shown = if state.clip_query.is_empty() {
        placeholder.clone()
    } else {
        fit(&state.clip_query, &style, max_w)
    };
    let text_col = if state.clip_query.is_empty() {
        Rgba::rgba(1.0, 1.0, 1.0, 0.34 + 0.10 * focus_t)
    } else {
        INK
    };
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(tx, ty, max_w, th)),
        text: shown.clone(),
        style: TextStyle {
            color: text_col,
            size: 11.5,
            ..Default::default()
        },
    });
    if focus_t > 0.02 {
        let after = if state.clip_query.is_empty() {
            0.0
        } else {
            measure(&shown, &style).min(max_w)
        };
        let a = (0.35 + 0.65 * (0.5 + 0.5 * (state.clip_caret * std::f32::consts::TAU).sin()))
            * focus_t;
        out.push(Node::RoundRect {
            rect: put(
                fw,
                fh,
                Rect::new(tx + after + 1.0, ty + 2.0, 1.6, (th - 4.0).max(4.0)),
            ),
            radii: CornerRadii::uniform(0.8),
            fill: Rgba::rgba(1.0, 1.0, 1.0, a),
        });
    }
    for (r, name) in &tools {
        out.push(Node::RoundRect {
            rect: put(fw, fh, *r),
            radii: CornerRadii::uniform(CIRCLE * 0.5),
            fill: CHIP_BG,
        });
        let g = 13.0;
        out.push(glyph_box(
            fw,
            fh,
            Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
            name,
            INK_DIM,
        ));
    }

    // 2. Chips row: horizontally scrollable, clipped to the content width.
    let band = chips_band(fw, top);
    let mut chip_nodes = Vec::new();
    let chip_style = TextStyle::numeric(10.0);
    let chip_lh = line_height(&chip_style);
    let total_custom = state.clip_custom.len();
    let last_custom_id = FIRST_CUSTOM.checked_add(total_custom).and_then(|n| n.checked_sub(1));
    for (r, label, id) in
        chip_rects(fw, top, entries, &state.clip_custom, state.clip_chip_scroll)
    {
        if (100..=102).contains(&id) {
            let on = id == 100 && state.clip_star_only;
            chip_nodes.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(CIRCLE * 0.5),
                fill: if on {
                    chip_color("star")
                } else {
                    CHIP_BG
                },
            });
            let g = 13.0;
            chip_nodes.push(glyph_box(
                fw,
                fh,
                Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
                CIRCLE_ICONS[id - 100],
                if on { Rgba::rgb(0.08, 0.08, 0.1) } else { INK_DIM },
            ));
            continue;
        }
        if id == 999 {
            // Plus circle: dark disc with inner air around the glyph.
            chip_nodes.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(CIRCLE * 0.5),
                fill: CHIP_BG,
            });
            chip_nodes.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(r.x, r.y + (r.h - chip_lh) * 0.5, r.w, chip_lh),
                ),
                text: "+".to_string(),
                style: TextStyle {
                    color: INK_DIM,
                    align: Align::Center,
                    size: 13.0,
                    ..Default::default()
                },
            });
            continue;
        }
        let on = id == state.clip_filter;
        let animate = last_custom_id == Some(id) && state.clip_chip_anim < 0.999;
        let t = state.clip_chip_anim.clamp(0.0, 1.0);
        let (dr, alpha) = if animate {
            let w = r.w * (0.45 + 0.55 * t);
            let h = r.h * (0.55 + 0.45 * t);
            (
                Rect::new(
                    r.x + (r.w - w) * 0.5,
                    r.y + (r.h - h) * 0.5 + (1.0 - t) * 5.0,
                    w,
                    h,
                ),
                t,
            )
        } else {
            (r, 1.0)
        };
        let fill = if on {
            chip_color(label.as_str())
        } else {
            CHIP_BG
        };
        chip_nodes.push(Node::RoundRect {
            rect: put(fw, fh, dr),
            radii: CornerRadii::uniform(dr.h * 0.5),
            fill: Rgba::rgba(fill.r, fill.g, fill.b, fill.a * alpha),
        });
        let (name, num) = label.rsplit_once(' ').unwrap_or((label.as_str(), ""));
        let nw = measure(name, &chip_style);
        let cw = measure(num, &chip_style);
        let gap = 5.0;
        let total = nw + gap + cw;
        let cxp = r.x + (r.w - total) * 0.5;
        let ink = if on { 0.08 } else { 0.45 };
        chip_nodes.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(cxp, dr.y + (dr.h - chip_lh) * 0.5, nw.max(1.0), chip_lh),
            ),
            text: name.to_string(),
            style: TextStyle {
                color: Rgba::rgba(ink, ink, ink, alpha),
                size: 10.0,
                ..Default::default()
            },
        });
        chip_nodes.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(
                    cxp + nw + gap,
                    dr.y + (dr.h - chip_lh) * 0.5,
                    cw.max(1.0),
                    chip_lh,
                ),
            ),
            text: num.to_string(),
            style: TextStyle {
                color: Rgba::rgba(ink, ink, ink, if on { 0.72 } else { 0.32 } * alpha),
                size: 10.0,
                ..Default::default()
            },
        });
    }
    out.push(Node::Clip {
        rect: put(fw, fh, band),
        children: chip_nodes,
    });

    // 3. History band: day headers and cards, vertically scrollable.
    let hband = history_band(fw, fh, top);
    let mut hist_nodes = Vec::new();
    if !state.clip_enabled {
        {
            let r = Rect::new(hband.x, hband.y + 6.0, hband.w, 32.0);
            hist_nodes.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(9.0),
                fill: Rgba::rgba(0.85, 0.65, 0.20, 0.16),
            });
            let h = line_height(&TextStyle::numeric(11.0));
            hist_nodes.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(r.x + 10.0, r.y + (r.h - h) * 0.5, (r.w - 20.0).max(0.0), h),
                ),
                text: "Clipboard history is off — enable it in Settings to capture copies."
                    .to_string(),
                style: TextStyle {
                    color: Rgba::rgba(1.0, 1.0, 1.0, 0.72),
                    size: 11.0,
                    ..Default::default()
                },
            });
        }
    } else {
        let (headers, cs, _) = cards(fw, fh, top, entries, state, now);
        if cs.is_empty() {
            let h = line_height(&TextStyle::numeric(11.0));
            let y = hband.y + 18.0;
            hist_nodes.push(Node::Text {
                rect: put(fw, fh, Rect::new(hband.x, y, hband.w, h)),
                text: if entries.is_empty() {
                    "Nothing copied yet".to_string()
                } else {
                    "No matches".to_string()
                },
                style: TextStyle {
                    color: INK_DIM,
                    align: Align::Center,
                    size: 11.0,
                    ..Default::default()
                },
            });
        }
        let day_style = TextStyle::numeric(10.0);
        let dlh = line_height(&day_style);
        for (label, r) in headers {
            hist_nodes.push(Node::Text {
                rect: put(fw, fh, Rect::new(r.x, r.y, r.w, dlh)),
                text: label,
                style: TextStyle {
                    color: Rgba::rgba(1.0, 1.0, 1.0, 0.62),
                    size: 10.0,
                    ..Default::default()
                },
            });
        }
        for c in &cs {
            let entry = &entries[c.entry];
            let r = c.rect;
            if r.max_y() < hband.y || r.y > hband.max_y() {
                continue;
            }
            let is_color = parse_color(&entry.text);
            let bg = is_color.unwrap_or(CARD_BG);
            let hovered = state.clip_hover == Some(c.entry);
            let selected = state.clip_sel == Some(c.entry);
            hist_nodes.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(10.0),
                fill: bg,
            });
            if selected {
                hist_nodes.extend(border(r, ACCENT, 2.0));
            } else if hovered {
                hist_nodes.extend(border(r, Rgba::rgba(1.0, 1.0, 1.0, 0.85), 1.0));
            }
            let dark_ink = is_color.is_some() && bg.luminance() > 0.55;
            let fg = if dark_ink {
                Rgba::rgba(0.06, 0.06, 0.08, 0.95)
            } else {
                Rgba::rgba(1.0, 1.0, 1.0, 0.92)
            };
            let dim = Rgba::rgba(fg.r, fg.g, fg.b, 0.55);
            let meta_h = 11.0;
            let meta_y = r.max_y() - meta_h - 5.0;
            let content_h = (meta_y - r.y - 5.0).max(14.0);

            if entry.is_image() {
                // Image preview panel inset in the card.
                let prev = Rect::new(r.x + 6.0, r.y + 6.0, r.w - 12.0, content_h);
                hist_nodes.push(Node::GradientFill {
                    rect: put(fw, fh, prev),
                    radii: CornerRadii::uniform(7.0),
                    angle: 315.0,
                    colors: vec![
                        Rgba::rgba(0.22, 0.28, 0.40, 1.0),
                        Rgba::rgba(0.10, 0.12, 0.18, 1.0),
                    ],
                });
                let g = 18.0;
                hist_nodes.push(glyph_box(
                    fw,
                    fh,
                    Rect::new(prev.x + (prev.w - g) * 0.5, prev.y + (prev.h - g) * 0.5, g, g),
                    "image",
                    Rgba::rgba(1.0, 1.0, 1.0, 0.55),
                ));
            } else if is_color.is_none() {
                // Text preview, two lines.
                let pstyle = TextStyle::numeric(11.0);
                let plh = line_height(&pstyle);
                let pv = entry.preview(PREVIEW_CHARS * 2);
                let mut rest = pv.as_str();
                for line in 0..2 {
                    let line_str = fit(rest, &pstyle, r.w - 16.0);
                    if line_str.is_empty() {
                        break;
                    }
                    hist_nodes.push(Node::Text {
                        rect: put(
                            fw,
                            fh,
                            Rect::new(r.x + 8.0, r.y + 6.0 + line as f32 * plh, r.w - 16.0, plh),
                        ),
                        text: line_str.clone(),
                        style: TextStyle {
                            color: fg,
                            size: 11.0,
                            ..Default::default()
                        },
                    });
                    rest = &rest[line_str.len()..];
                }
            } else {
                // Color card: show the code itself large.
                let cstyle = TextStyle::numeric(11.5);
                let clh = line_height(&cstyle);
                let code = entry.preview(18);
                hist_nodes.push(Node::Text {
                    rect: put(
                        fw,
                        fh,
                        Rect::new(r.x + 8.0, r.y + 9.0, r.w - 16.0, clh),
                    ),
                    text: code,
                    style: TextStyle {
                        color: fg,
                        size: 11.5,
                        ..Default::default()
                    },
                });
            }

            // Bottom meta row: leading icon then relative time.
            let kname = if entry.is_image() {
                "image"
            } else if is_color.is_some() {
                "dropper"
            } else {
                "clipboard"
            };
            let g = 10.0;
            hist_nodes.push(glyph_box(
                fw,
                fh,
                Rect::new(r.x + 8.0, meta_y + (meta_h - g) * 0.5, g, g),
                kname,
                dim,
            ));
            let mstyle = TextStyle::numeric(9.0);
            let mlh = line_height(&mstyle);
            hist_nodes.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(r.x + 8.0 + g + 5.0, meta_y + (meta_h - mlh) * 0.5, r.w - 60.0, mlh),
                ),
                text: ago(entry.at, now),
                style: TextStyle {
                    color: dim,
                    size: 9.0,
                    ..Default::default()
                },
            });

            // Top-right action buttons: trash then star, inside the card.
            for (br, icon, on) in [
                (trash_rect(c), "trash", false),
                (star_rect(c), "star", state.clip_fav.contains(&entry.at)),
            ] {
                hist_nodes.push(Node::RoundRect {
                    rect: put(fw, fh, br),
                    radii: CornerRadii::uniform(8.0),
                    fill: Rgba::rgba(0.0, 0.0, 0.0, 0.34),
                });
                let gg = 10.0;
                hist_nodes.push(glyph_box(
                    fw,
                    fh,
                    Rect::new(br.x + (br.w - gg) * 0.5, br.y + (br.h - gg) * 0.5, gg, gg),
                    icon,
                    if on { STAR_ON } else { Rgba::rgba(1.0, 1.0, 1.0, 0.75) },
                ));
            }
        }
    }
    out.push(Node::Clip {
        rect: put(fw, fh, hband),
        children: hist_nodes,
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, at: u64) -> Entry {
        Entry {
            text: text.to_string(),
            at,
            kind: 'e',
        }
    }

    fn entries() -> Vec<Entry> {
        vec![
            entry("hello world", 100),
            entry("#ff8800", 100),
            entry("https://example.com/page", 100),
            Entry {
                text: "Image 1920 × 1080".into(),
                at: 50,
                kind: crate::services::clipboard::IMAGE_KIND,
            },
        ]
    }

    #[test]
    fn chips_count_their_buckets_and_include_plus() {
        let e = entries();
        assert_eq!(count_for(&e, 0), 4);
        assert_eq!(count_for(&e, 1), 4);
        assert_eq!(count_for(&e, 2), 1);
        assert_eq!(count_for(&e, 3), 1);
        assert_eq!(count_for(&e, 4), 1);
        assert_eq!(count_for(&e, 5), 1);
        let chips = chip_rects(800.0, 60.0, &e, &[], 0.0);
        assert!(chips.iter().any(|(_, _, id)| *id == 999), "plus chip");
        assert!(chips.iter().any(|(_, _, id)| *id == 100), "star circle");
    }

    #[test]
    fn filters_and_query_narrow_the_list() {
        let e = entries();
        assert_eq!(visible(&e, 0, &[], "", false, &[]).len(), 4);
        assert_eq!(visible(&e, 3, &[], "", false, &[]), vec![1]);
        assert_eq!(visible(&e, 4, &[], "", false, &[]), vec![3]);
        assert_eq!(visible(&e, 0, &[], "example", false, &[]).len(), 1);
        assert!(visible(&e, 2, &[], "example", false, &[]).is_empty());
        let custom = vec!["hello".to_string()];
        assert_eq!(visible(&e, 6, &custom, "", false, &[]), vec![0]);
        assert_eq!(visible(&e, 0, &[], "", true, &[100]), vec![0, 1, 2]);
    }

    #[test]
    fn color_entries_parse_hex_and_rgb() {
        let c = parse_color("#ff8800").unwrap();
        assert!((c.r - 1.0).abs() < 0.01 && (c.g - 0.533).abs() < 0.02);
        let c = parse_color("rgb(0, 255, 0)").unwrap();
        assert!(c.g > 0.99 && c.r < 0.01);
        assert!(parse_color("hello").is_none());
    }

    #[test]
    fn chip_colors_are_stable_per_label() {
        assert_eq!(chip_color("All"), chip_color("All"));
        assert_ne!(chip_color("All"), chip_color("Colors"));
    }

    #[test]
    fn toolbar_and_rows_do_not_overlap() {
        let top = 60.0;
        let (s, tools) = toolbar(800.0, top);
        for (r, _) in &tools {
            assert!(r.x >= s.max_x(), "toolbar buttons sit right of search");
            assert!(r.max_x() <= 800.0 - PANEL_PAD + 0.01);
        }
        let band = chips_band(800.0, top);
        assert!(band.y >= s.max_y());
        let hband = history_band(800.0, 400.0, top);
        assert!(hband.y >= band.max_y());
    }
}
