//! Clipboard tab: toolbar with a rounded search field + action circles, a
//! horizontally scrolling filter-chip row, and a horizontally scrolling
//! filmstrip of cards. Pure builder: geometry helpers are shared with `hit()`
//! so drawing and clicks always agree.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::services::clipboard::Entry;
use crate::ui::{layout, line_height, measure, tools, ViewState, PANEL_PAD};

fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Rect inside a horizontally scrolling strip. Unlike [`put`], this keeps the
/// x position when it travels past a frame edge: the strip's own `Node::Clip`
/// crops it. Clamping x here pinned leaving/entering cards and chips to the
/// viewport edge until the scroll caught up with them.
fn strip(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.w.max(0.0), rect.h.max(0.0))
}

pub const SEARCH_H: f32 = 32.0;
pub const CHIP_H: f32 = 24.0;
const CIRCLE: f32 = 24.0;
const GAP: f32 = 8.0;
const ITEM_GAP: f32 = 6.0;
const TOP_PAD: f32 = 8.0;
pub const CARD_W: f32 = 140.0;
pub const CARD_GAP: f32 = 10.0;
const CARD_RAD: f32 = 14.0;
const FOOT_H: f32 = 22.0;
const ACTION: f32 = 18.0;
/// Height of the hover header strip at the top of a card (the copy button
/// lives here, with preview/trash/star revealed on hover or selection).
const ACTION_GAP: f32 = 5.0;
/// Preview text begins below the hover-header strip so the revealed buttons
/// never sit on top of copied words.
const HEADER_H: f32 = 24.0;

const ROW_BG: Rgba = Rgba::rgb(0.152, 0.152, 0.16);
const FIELD: Rgba = Rgba::rgb(0.105, 0.105, 0.122);
const FIELD_FOCUS: Rgba = Rgba::rgb(0.135, 0.135, 0.155);
const CHIP_BG: Rgba = Rgba::rgb(0.135, 0.135, 0.155);
const INK: Rgba = Rgba::rgb(0.88, 0.88, 0.91);
const INK_DIM: Rgba = Rgba::rgb(0.56, 0.56, 0.62);
const ACCENT: Rgba = Rgba::rgb(0.2078, 0.5176, 0.8941);
const STAR_ON: Rgba = Rgba::rgb(0.88, 0.72, 0.36);
const SEARCH_BORDER: Rgba = Rgba::rgb(0.22, 0.22, 0.25);
const SEARCH_BORDER_FOCUS: Rgba = Rgba::rgb(0.33, 0.55, 0.84);
const SEARCH_BORDER_W: f32 = 1.1;

/// iOS-style horizontal scroll: a quick launch with a long, soft landing.
/// Damping stays just under 1 so a fast flick settles with at most a hair of
/// overshoot, while the release velocity is what carries the glide.
const SCROLL_RESPONSE: f32 = 0.30;
const SCROLL_DAMPING: f32 = 0.86;
/// Rubber-band spring: the strip gives past either edge, then snaps back.
const BOUNCE_RESPONSE: f32 = 0.36;
const BOUNCE_DAMPING: f32 = 0.80;
/// Furthest either strip can be pulled past its edge, in logical px.
pub const MAX_OVERSCROLL: f32 = 22.0;

/// Advance one clip strip by a frame: the displayed scroll chases its target
/// on a spring and any rubber-band displacement springs back to zero. Scroll
/// leaving the [0, max] range spills into the bounce instead of snapping.
fn step_strip(
    scroll: &mut f32,
    target: &mut f32,
    vel: &mut f32,
    bounce: &mut f32,
    bounce_vel: &mut f32,
    max: f32,
    dt: f32,
) -> bool {
    let max = max.max(0.0);
    *target = target.clamp(0.0, max);
    let moving = (*scroll - *target).abs() > 0.01
        || vel.abs() > 0.05
        || bounce.abs() > 0.01
        || bounce_vel.abs() > 0.05;
    if !moving {
        *scroll = *target;
        *vel = 0.0;
        *bounce = 0.0;
        *bounce_vel = 0.0;
        return false;
    }
    let before_scroll = *scroll;
    let before_bounce = *bounce;
    let dt = dt.clamp(0.0, 0.05);
    let steps = ((dt * 120.0).ceil() as usize).max(1);
    let h = dt / steps as f32;
    let w = std::f32::consts::TAU / SCROLL_RESPONSE;
    let k = w * w;
    let c = 2.0 * SCROLL_DAMPING * w;
    let bw = std::f32::consts::TAU / BOUNCE_RESPONSE;
    let bk = bw * bw;
    let bc = 2.0 * BOUNCE_DAMPING * bw;
    for _ in 0..steps {
        let accel = (*target - *scroll) * k - *vel * c;
        *vel += accel * h;
        *scroll += *vel * h;

        let baccel = -*bounce * bk - *bounce_vel * bc;
        *bounce_vel += baccel * h;
        *bounce += *bounce_vel * h;

        if *scroll < 0.0 {
            let over = -*scroll;
            *scroll = 0.0;
            *bounce = (*bounce - over).max(-MAX_OVERSCROLL);
            *bounce_vel = 0.0;
            *target = 0.0;
            *vel = 0.0;
        } else if *scroll > max {
            let over = *scroll - max;
            *scroll = max;
            *bounce = (*bounce + over).min(MAX_OVERSCROLL);
            *bounce_vel = 0.0;
            *target = max;
            *vel = 0.0;
        }
    }
    if (*scroll - *target).abs() < 0.02 && vel.abs() < 0.5 {
        *scroll = *target;
        *vel = 0.0;
    }
    if bounce.abs() < 0.02 && bounce_vel.abs() < 0.5 {
        *bounce = 0.0;
        *bounce_vel = 0.0;
    }
    (*scroll - before_scroll).abs() > 1e-4
        || (*bounce - before_bounce).abs() > 1e-4
        || (*scroll - *target).abs() > 0.01
        || bounce.abs() > 0.01
}

/// Step both clipboard strips for one frame. `hold_hist` keeps the history
/// strip frozen while the pointer is dragging it; the drag handler writes the
/// scroll directly and injects release velocity when the pointer lifts.
pub fn step_scroll(
    state: &mut ViewState,
    dt: f32,
    chip_max: f32,
    hist_max: f32,
    hold_hist: bool,
) -> bool {
    let chip_busy = step_strip(
        &mut state.clip_chip_scroll,
        &mut state.clip_chip_target,
        &mut state.clip_chip_vel,
        &mut state.clip_chip_bounce,
        &mut state.clip_chip_bounce_vel,
        chip_max,
        dt,
    );
    let hist_busy = if hold_hist {
        false
    } else {
        step_strip(
            &mut state.clip_hist_scroll,
            &mut state.clip_hist_target,
            &mut state.clip_hist_vel,
            &mut state.clip_hist_bounce,
            &mut state.clip_hist_bounce_vel,
            hist_max,
            dt,
        )
    };
    chip_busy | hist_busy
}

/// Feed one wheel notch into a strip: the wheel moves the scroll target by
/// `delta_px` (positive moves the content left), and the displayed scroll
/// glides after it. Pushing past an edge loads the rubber band instead of
/// silently dropping the input.
pub fn wheel_strip(
    scroll: f32,
    target: &mut f32,
    bounce: &mut f32,
    bounce_vel: &mut f32,
    delta_px: f32,
    max: f32,
) {
    let max = max.max(0.0);
    let desired = *target - delta_px;
    if desired < 0.0 {
        *target = 0.0;
        // Only flex once the strip is actually showing its edge; a rapid
        // burst of notches mid-list must not pop the rubber band early.
        if scroll <= 0.5 {
            *bounce = (*bounce - (-desired) * 0.28).max(-MAX_OVERSCROLL);
            *bounce_vel = 0.0;
        }
    } else if desired > max {
        *target = max;
        if scroll >= max - 0.5 {
            *bounce = (*bounce + (desired - max) * 0.28).min(MAX_OVERSCROLL);
            *bounce_vel = 0.0;
        }
    } else {
        *target = desired;
    }
}

impl ViewState {
    /// Scroll offset the chip strip actually draws at: the clamped wheel/drag
    /// position plus its transient rubber-band displacement.
    pub fn chip_scroll_drawn(&self, max: f32) -> f32 {
        self.clip_chip_scroll.clamp(0.0, max.max(0.0))
            + self.clip_chip_bounce.clamp(-MAX_OVERSCROLL, MAX_OVERSCROLL)
    }

    /// Scroll offset the history filmstrip actually draws at.
    pub fn hist_scroll_drawn(&self, max: f32) -> f32 {
        self.clip_hist_scroll.clamp(0.0, max.max(0.0))
            + self.clip_hist_bounce.clamp(-MAX_OVERSCROLL, MAX_OVERSCROLL)
    }
}

/// Built-in filter chips, in order. All and History show everything; the
/// rest are derived from entry contents (see [`class_of`]).
pub const FILTER_NAMES: [&str; 6] = [
    "All",
    "History",
    "Prompts",
    "Colors",
    "Assets",
    "Inspirations",
];
const FIRST_CUSTOM: usize = 6;

/// Favourites filter at the start of the chip row.
pub const CIRCLE_ICONS: [&str; 1] = ["star"];

fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::new(
        a.x + (b.x - a.x) * t,
        a.y + (b.y - a.y) * t,
        a.w + (b.w - a.w) * t,
        a.h + (b.h - a.h) * t,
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

/// Wrap flattened text into at most two lines, ellipsising the overflow.
fn wrap_two(text: &str, style: &TextStyle, max_w: f32) -> (String, String) {
    let mut lines = [String::new(), String::new()];
    let mut li = 0usize;
    let mut truncated = false;
    for word in text.split_whitespace() {
        if li > 1 {
            truncated = true;
            break;
        }
        let cand = if lines[li].is_empty() {
            word.to_string()
        } else {
            format!("{} {}", lines[li], word)
        };
        if measure(&cand, style) <= max_w {
            lines[li] = cand;
        } else if lines[li].is_empty() {
            lines[li] = fit(word, style, max_w);
            li += 1;
        } else {
            li += 1;
            if li > 1 {
                truncated = true;
                break;
            }
            lines[li] = fit(word, style, max_w);
        }
    }
    if truncated {
        if lines[1].is_empty() {
            lines[0] = fit(&format!("{}…", lines[0]), style, max_w);
        } else {
            lines[1] = fit(&format!("{}…", lines[1]), style, max_w);
        }
    }
    (lines[0].clone(), lines[1].clone())
}

fn human_size(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f32 / 1024.0)
    } else {
        format!("{:.1} MB", n as f32 / (1024.0 * 1024.0))
    }
}

/// Short right-hand footer label: dimensions, hex, or payload size.
fn meta_for(entry: &Entry, col: Option<Rgba>) -> String {
    if let Some(c) = col {
        format!(
            "#{:02X}{:02X}{:02X}",
            (c.r * 255.0).round() as u8,
            (c.g * 255.0).round() as u8,
            (c.b * 255.0).round() as u8
        )
    } else if entry.is_image() {
        entry
            .text
            .trim()
            .strip_prefix("Image")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("image")
            .to_string()
    } else {
        human_size(entry.text.len())
    }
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

/// Selected chip surface: the label's hue washed into the neutral chip body,
/// so the active filter reads as a quiet tinted pill instead of a neon accent.
fn chip_fill(label: &str) -> Rgba {
    blend(CHIP_BG, chip_color(label), 0.36)
}

/// Toolbar geometry: the search pill plus its four circular action buttons.
pub fn toolbar(fw: f32, top: f32) -> (Rect, Vec<(Rect, &'static str)>) {
    let n = tools::CLIPBOARD_TOOLS.len() as f32;
    let buttons_w = n * CIRCLE + (n - 1.0) * ITEM_GAP;
    let y = top + TOP_PAD;
    let search = Rect::new(
        PANEL_PAD,
        y,
        (fw - PANEL_PAD * 2.0 - buttons_w - GAP).max(40.0),
        SEARCH_H,
    );
    let bx0 = search.max_x() + GAP;
    let buttons = tools::CLIPBOARD_TOOLS
        .iter()
        .enumerate()
        .map(|(i, tool)| {
            (
                Rect::new(
                    bx0 + i as f32 * (CIRCLE + ITEM_GAP),
                    y + (SEARCH_H - CIRCLE) * 0.5,
                    CIRCLE,
                    CIRCLE,
                ),
                tool.glyph(),
            )
        })
        .collect();
    (search, buttons)
}

/// Chip-row band rect (clipped horizontally when scrolling).
pub fn chips_band(fw: f32, top: f32) -> Rect {
    let (s, _) = toolbar(fw, top);
    Rect::new(PANEL_PAD, s.max_y() + GAP, fw - PANEL_PAD * 2.0, CHIP_H)
}

/// Entries the chip row holds: 3 circles, built-in pills, custom pills, plus.
/// Returned rects are pre-scroll (x from 0 in row space) plus total width.
fn chip_items(entries: &[Entry], custom: &[String]) -> (Vec<(Rect, String, usize)>, f32) {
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
        let count = entries.iter().filter(|e| custom_matches(label, e)).count();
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
    let s = scroll.clamp(-MAX_OVERSCROLL, max_s + MAX_OVERSCROLL);
    chip_items(entries, custom)
        .0
        .into_iter()
        .filter_map(|(mut r, label, id)| {
            r.x += band.x - s;
            r.y += band.y;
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

/// Width of the horizontal filmstrip for the current filter state.
pub fn content_width(entries: &[Entry], state: &ViewState) -> f32 {
    let n = visible_default(entries, state).len() as f32;
    if n <= 0.0 {
        0.0
    } else {
        n * CARD_W + (n - 1.0) * CARD_GAP
    }
}

/// Total horizontal scroll distance for the history filmstrip.
pub fn hist_scroll_max(fw: f32, fh: f32, top: f32, entries: &[Entry], state: &ViewState) -> f32 {
    let band = history_band(fw, fh, top);
    (content_width(entries, state) - band.w).max(0.0)
}

/// Lay out the cards inside the history band, scrolled horizontally.
/// The first two tuples are kept empty for callers that only need the cards.
pub fn cards(
    fw: f32,
    fh: f32,
    top: f32,
    entries: &[Entry],
    state: &ViewState,
    _now: u64,
) -> (Vec<(String, Rect)>, Vec<Rect>, Vec<Card>, f32) {
    let band = history_band(fw, fh, top);
    let list = visible_default(entries, state);
    let max_scroll = hist_scroll_max(fw, fh, top, entries, state);
    let scroll = state.hist_scroll_drawn(max_scroll);
    let mut out = Vec::new();
    for (i, idx) in list.into_iter().enumerate() {
        let x = band.x + i as f32 * (CARD_W + CARD_GAP) - scroll;
        out.push(Card {
            entry: idx,
            rect: Rect::new(x, band.y, CARD_W, band.h),
        });
    }
    (Vec::new(), Vec::new(), out, scroll)
}

/// Star button rect inside a card (top-right).
pub fn star_rect(card: &Card) -> Rect {
    Rect::new(
        card.rect.max_x() - 6.0 - ACTION,
        card.rect.y + 5.0,
        ACTION,
        ACTION,
    )
}

/// Trash button rect inside a card (left of the star, with a small gap).
pub fn trash_rect(card: &Card) -> Rect {
    let s = star_rect(card);
    Rect::new(s.x - ACTION_GAP - ACTION, s.y, ACTION, ACTION)
}

/// Eye/preview button rect inside a card, grouped with trash and star on
/// the top-right edge with the same small gap between every action.
pub fn eye_rect(card: &Card) -> Rect {
    let t = trash_rect(card);
    Rect::new(t.x - ACTION_GAP - ACTION, t.y, ACTION, ACTION)
}

/// What a click on the Clipboard tab landed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Search,
    /// Toolbar action circle, indexing [`tools::CLIPBOARD_TOOLS`].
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
    /// Eye/preview: open the full-copy overlay for an entry.
    Eye(usize),
    /// Click anywhere on the history band while the preview overlay is open.
    DismissPreview,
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
    let (_, _, cs, _) = cards(fw, fh, top, entries, state, now);
    cs.iter().find(|c| c.rect.contains(x, y)).map(|c| c.entry)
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
    // The full-copy preview is modal over the whole Clipboard body: any click
    // dismisses it instead of reaching the toolbar, chips or cards behind.
    if state.clip_preview.is_some() {
        return Some(Hit::DismissPreview);
    }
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
        let chip_scroll =
            state.chip_scroll_drawn(chip_scroll_max(entries, &state.clip_custom, band.w));
        for (r, _, id) in chip_rects(fw, top, entries, &state.clip_custom, chip_scroll) {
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
        let (_, _, cs, _) = cards(fw, fh, top, entries, state, now);
        for c in cs {
            if c.rect.contains(x, y) {
                if eye_rect(&c).contains(x, y) {
                    return Some(Hit::Eye(c.entry));
                }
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

fn border(r: Rect, color: Rgba, width: f32) -> Node {
    Node::RoundRectStroke {
        rect: r,
        radii: CornerRadii::uniform(CARD_RAD),
        color,
        thickness: width,
    }
}

fn glyph_node(rect: Rect, name: &'static str, color: Rgba) -> Node {
    Node::Glyph { rect, name, color }
}

fn glyph_box(fw: f32, fh: f32, r: Rect, name: &'static str, color: Rgba) -> Node {
    glyph_node(put(fw, fh, r), name, color)
}

/// The Clipboard tab's content, laid out under `top`.
pub fn content(fw: f32, fh: f32, top: f32, state: &ViewState, now: u64) -> Vec<Node> {
    let entries = &state.clip_entries;
    let mut out = Vec::new();
    let focus_t = state.clip_focus_t.clamp(0.0, 1.0);

    // 1. Toolbar: rounded iOS-style search pill (left) + four circular action buttons.
    // Opaque colours: the renderer premultiplies fills/glyphs, so translucent
    // constants got squared into near-black seams and washed-out icons.
    let (s, tools) = toolbar(fw, top);
    out.push(Node::RoundRect {
        rect: put(fw, fh, s),
        radii: CornerRadii::uniform(SEARCH_H * 0.5),
        fill: blend(SEARCH_BORDER, SEARCH_BORDER_FOCUS, focus_t),
    });
    let inset = SEARCH_BORDER_W;
    out.push(Node::RoundRect {
        rect: put(
            fw,
            fh,
            Rect::new(
                s.x + inset,
                s.y + inset,
                (s.w - inset * 2.0).max(0.0),
                (s.h - inset * 2.0).max(0.0),
            ),
        ),
        radii: CornerRadii::uniform(SEARCH_H * 0.5 - inset),
        fill: blend(FIELD, FIELD_FOCUS, focus_t),
    });
    let mag = 16.0;
    out.push(glyph_box(
        fw,
        fh,
        Rect::new(s.x + 10.0, s.y + (s.h - mag) * 0.5, mag, mag),
        "search",
        blend(INK_DIM, INK, focus_t),
    ));
    let style = TextStyle::numeric(12.0);
    let tx = s.x + 10.0 + mag + 8.0;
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
        let v = 0.46 + 0.10 * focus_t;
        Rgba::rgb(v, v, v + 0.03)
    } else {
        INK
    };
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(tx, ty, max_w, th)),
        text: shown.clone(),
        style: TextStyle {
            color: text_col,
            size: 12.0,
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
            fill: Rgba::rgba(1.0, 1.0, 1.0, a.sqrt()),
        });
    }
    for (r, name) in &tools {
        out.push(Node::RoundRect {
            rect: put(fw, fh, *r),
            radii: CornerRadii::uniform(CIRCLE * 0.5),
            fill: CHIP_BG,
        });
        let g = 17.0;
        out.push(glyph_box(
            fw,
            fh,
            Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
            name,
            INK,
        ));
    }

    // 2. Chips row: horizontally scrollable, clipped to the content width.
    let band = chips_band(fw, top);
    let mut chip_nodes = Vec::new();
    let chip_style = TextStyle::numeric(10.0);
    let chip_lh = line_height(&chip_style);
    let total_custom = state.clip_custom.len();
    let last_custom_id = FIRST_CUSTOM
        .checked_add(total_custom)
        .and_then(|n| n.checked_sub(1));
    let chip_draw = state.chip_scroll_drawn(chip_scroll_max(entries, &state.clip_custom, band.w));
    let rects: Vec<(Rect, String, usize)> =
        chip_rects(fw, top, entries, &state.clip_custom, chip_draw)
            .into_iter()
            .map(|(r, label, id)| (r, label.to_string(), id))
            .collect();
    let ease = if state.clip_chip_from.is_some() {
        let t = state.clip_chip_sel.clamp(0.0, 1.0);
        1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
    } else {
        1.0
    };

    // Backgrounds first, so the sliding selected pill can sit under the labels.
    for (r, _, id) in &rects {
        let r = *r;
        if (100..=102).contains(id) {
            let fill = if *id == 100 {
                blend(
                    CHIP_BG,
                    chip_fill("star"),
                    state.clip_star_t.clamp(0.0, 1.0),
                )
            } else {
                CHIP_BG
            };
            chip_nodes.push(Node::RoundRect {
                rect: strip(r),
                radii: CornerRadii::uniform(CIRCLE * 0.5),
                fill,
            });
            let g = 16.0;
            let ink = if *id == 100 {
                blend(INK_DIM, STAR_ON, state.clip_star_t.clamp(0.0, 1.0))
            } else {
                INK_DIM
            };
            chip_nodes.push(glyph_node(
                Rect::new(r.x + (r.w - g) * 0.5, r.y + (r.h - g) * 0.5, g, g),
                CIRCLE_ICONS[*id - 100],
                ink,
            ));
            continue;
        }
        if *id == 999 {
            // Plus circle: dark disc with inner air around the glyph.
            chip_nodes.push(Node::RoundRect {
                rect: strip(r),
                radii: CornerRadii::uniform(CIRCLE * 0.5),
                fill: CHIP_BG,
            });
            chip_nodes.push(Node::Text {
                rect: strip(Rect::new(r.x, r.y + (r.h - chip_lh) * 0.5, r.w, chip_lh)),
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
        chip_nodes.push(Node::RoundRect {
            rect: strip(r),
            radii: CornerRadii::uniform(r.h * 0.5),
            fill: CHIP_BG,
        });
    }

    // One blue pill slides from the old filter chip to the new one; its fill
    // blends between the two chip colors while the labels crossfade.
    let sel_label = rects
        .iter()
        .find(|(_, _, id)| *id == state.clip_filter)
        .cloned();
    let from_label = state
        .clip_chip_from
        .filter(|fid| *fid != state.clip_filter)
        .and_then(|fid| rects.iter().find(|(_, _, id)| *id == fid).cloned());
    if let Some((mut pr, label, _)) = sel_label {
        let mut fill = chip_fill(&label);
        let mut alpha = 1.0;
        if let Some((fr, flabel, _)) = from_label {
            if ease < 1.0 {
                pr = lerp_rect(fr, pr, ease);
                fill = blend(chip_fill(&flabel), fill, ease);
            }
        }
        if last_custom_id == Some(state.clip_filter) && state.clip_chip_anim < 0.999 {
            let t = state.clip_chip_anim.clamp(0.0, 1.0);
            let w = pr.w * (0.45 + 0.55 * t);
            let h = pr.h * (0.55 + 0.45 * t);
            pr = Rect::new(
                pr.x + (pr.w - w) * 0.5,
                pr.y + (pr.h - h) * 0.5 + (1.0 - t) * 5.0,
                w,
                h,
            );
            alpha = t;
        }
        chip_nodes.push(Node::RoundRect {
            rect: strip(pr),
            radii: CornerRadii::uniform(pr.h * 0.5),
            fill: Rgba::rgba(fill.r, fill.g, fill.b, fill.a * alpha),
        });
    }

    for (r, label, id) in &rects {
        if *id >= 100 {
            continue;
        }
        let r = *r;
        let t = if *id == state.clip_filter {
            ease
        } else if state.clip_chip_from == Some(*id) {
            1.0 - ease
        } else {
            0.0
        };
        let pop_alpha = if last_custom_id == Some(*id) && state.clip_chip_anim < 0.999 {
            state.clip_chip_anim.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let ink = blend(Rgba::rgb(0.70, 0.70, 0.75), Rgba::rgb(0.94, 0.93, 0.92), t);
        let num_ink = blend(Rgba::rgb(0.46, 0.46, 0.51), Rgba::rgb(0.72, 0.71, 0.70), t);
        let (name, num) = label.rsplit_once(' ').unwrap_or((label.as_str(), ""));
        let nw = measure(name, &chip_style);
        let cw = measure(num, &chip_style);
        let gap = 5.0;
        let total = nw + gap + cw;
        let cxp = r.x + (r.w - total) * 0.5;
        chip_nodes.push(Node::Text {
            rect: strip(Rect::new(
                cxp,
                r.y + (r.h - chip_lh) * 0.5,
                nw.max(1.0),
                chip_lh,
            )),
            text: name.to_string(),
            style: TextStyle {
                color: Rgba::rgb(ink.r * pop_alpha, ink.g * pop_alpha, ink.b * pop_alpha),
                size: 10.0,
                ..Default::default()
            },
        });
        chip_nodes.push(Node::Text {
            rect: strip(Rect::new(
                cxp + nw + gap,
                r.y + (r.h - chip_lh) * 0.5,
                cw.max(1.0),
                chip_lh,
            )),
            text: num.to_string(),
            style: TextStyle {
                color: Rgba::rgb(
                    num_ink.r * pop_alpha,
                    num_ink.g * pop_alpha,
                    num_ink.b * pop_alpha,
                ),
                size: 10.0,
                ..Default::default()
            },
        });
    }
    out.push(Node::Clip {
        rect: put(fw, fh, band),
        children: chip_nodes,
    });

    // 3. History band: one horizontally scrollable filmstrip of cards.
    let hband = history_band(fw, fh, top);
    let mut hist_nodes = Vec::new();
    if !state.clip_enabled {
        let r = Rect::new(
            hband.x,
            hband.y + (hband.h - 32.0).max(0.0) * 0.5,
            hband.w,
            32.0,
        );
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
            text: "Clipboard history is off — enable it in Settings to capture copies.".to_string(),
            style: TextStyle {
                color: Rgba::rgb(0.72, 0.65, 0.46),
                size: 11.0,
                ..Default::default()
            },
        });
    } else {
        let (_, _, cs, _) = cards(fw, fh, top, entries, state, now);
        if cs.is_empty() {
            let h = line_height(&TextStyle::numeric(11.0));
            let y = hband.y + (hband.h - h).max(0.0) * 0.5;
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
        for c in &cs {
            let entry = &entries[c.entry];
            let r = c.rect;
            if r.max_x() < hband.x || r.x > hband.max_x() {
                continue;
            }
            let col = parse_color(&entry.text);
            let hovered = state.clip_hover == Some(c.entry);
            let hover_out = state.clip_hover_out == Some(c.entry);
            let hover_t = if hovered {
                state.clip_hover_anim
            } else if hover_out {
                state.clip_hover_out_anim
            } else {
                0.0
            }
            .clamp(0.0, 1.0);
            let selected = state.clip_sel == Some(c.entry);
            let fav = state.clip_fav.contains(&entry.at);
            let trimmed = entry.text.trim();
            let is_link = trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("www.");
            let kname = if entry.is_image() {
                "image"
            } else if col.is_some() {
                "dropper"
            } else {
                "clipboard"
            };

            // Card body: saved clipboard image cover-fit full bleed, or the
            // gradient placeholder when no preview was captured; solid colour
            // for colour entries; neutral surface otherwise.
            let image_preview = if entry.is_image() {
                crate::services::clipboard::preview_handle(entry.at)
            } else {
                None
            };
            if let Some(handle) = image_preview {
                hist_nodes.push(Node::Image {
                    rect: strip(r),
                    handle: crate::core::scene::ImageHandle(handle),
                    radii: CornerRadii::uniform(CARD_RAD),
                    opacity: 1.0,
                    blur: 0.0,
                    cover: true,
                    src: None,
                });
            } else if entry.is_image() {
                hist_nodes.push(Node::GradientFill {
                    rect: strip(r),
                    radii: CornerRadii::uniform(CARD_RAD),
                    angle: 315.0,
                    colors: vec![Rgba::rgb(0.14, 0.18, 0.26), Rgba::rgb(0.065, 0.08, 0.115)],
                });
            } else {
                hist_nodes.push(Node::RoundRect {
                    rect: strip(r),
                    radii: CornerRadii::uniform(CARD_RAD),
                    fill: col.unwrap_or(ROW_BG),
                });
            }

            // Preview area above the footer, below the hover-header strip.
            let preview_h = (r.h - FOOT_H).max(0.0);
            if entry.is_image() {
                if image_preview.is_none() {
                    let gg = 26.0;
                    let avail = (preview_h - HEADER_H).max(0.0);
                    hist_nodes.push(glyph_node(
                        Rect::new(
                            r.x + (r.w - gg) * 0.5,
                            r.y + HEADER_H + (avail - gg).max(0.0) * 0.5,
                            gg,
                            gg,
                        ),
                        "image",
                        Rgba::rgb(0.62, 0.66, 0.74),
                    ));
                }
            } else if col.is_none() {
                let tstyle = TextStyle::numeric(10.5);
                let tlh = line_height(&tstyle);
                let pad = 10.0;
                let max_w = (r.w - pad * 2.0).max(20.0);
                let (l1, l2) = wrap_two(&entry.text, &tstyle, max_w);
                let y0 = r.y + HEADER_H + 4.0;
                let tcol = if is_link {
                    Rgba::rgb(0.56, 0.70, 0.90)
                } else {
                    Rgba::rgb(0.84, 0.84, 0.87)
                };
                if preview_h >= HEADER_H + tlh + 2.0 {
                    hist_nodes.push(Node::Text {
                        rect: strip(Rect::new(r.x + pad, y0, max_w, tlh)),
                        text: l1,
                        style: TextStyle {
                            color: tcol,
                            size: 10.5,
                            ..Default::default()
                        },
                    });
                }
                if !l2.is_empty() && preview_h >= HEADER_H + tlh * 2.0 + 3.0 {
                    hist_nodes.push(Node::Text {
                        rect: strip(Rect::new(r.x + pad, y0 + tlh + 1.0, max_w, tlh)),
                        text: l2,
                        style: TextStyle {
                            color: tcol,
                            size: 10.5,
                            ..Default::default()
                        },
                    });
                }
            }

            // Footer: a soft transparent-to-dark wash fills the lower half
            // of the card, clipped to its rounded bottom corners. The content
            // row sits at the bottom: source-app icon, relative time, meta.
            let foot_top = r.y + r.h * 0.5;
            hist_nodes.push(Node::GradientFill {
                rect: strip(Rect::new(r.x, foot_top, r.w, r.max_y() - foot_top)),
                radii: CornerRadii {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_right: CARD_RAD,
                    bottom_left: CARD_RAD,
                },
                angle: std::f32::consts::FRAC_PI_2,
                colors: vec![
                    Rgba::rgba(0.0, 0.0, 0.0, 0.0),
                    Rgba::rgba(0.0, 0.0, 0.0, 0.46),
                ],
            });
            let mstyle = TextStyle::numeric(8.8);
            let mlh = line_height(&mstyle);
            let fy = r.max_y() - FOOT_H + (FOOT_H - mlh) * 0.5;
            let fpad = 8.0;
            let meta = meta_for(entry, col);
            let right_style = TextStyle {
                align: Align::End,
                ..TextStyle::numeric(8.8)
            };
            let meta_w = measure(&meta, &right_style).min(r.w * 0.5).max(10.0);
            let meta_x = r.max_x() - fpad - meta_w;
            hist_nodes.push(Node::Text {
                rect: strip(Rect::new(meta_x, fy, meta_w, mlh)),
                text: fit(&meta, &right_style, meta_w),
                style: TextStyle {
                    color: Rgba::rgb(0.54, 0.54, 0.59),
                    align: Align::End,
                    size: 8.8,
                    ..Default::default()
                },
            });
            // Source-app icon leads the row, then the relative time, then the
            // right-aligned dimensions/hex/size metadata. Older entries with
            // no attribution fall back to the generic kind glyph in the same
            // leading slot so the row keeps its rhythm.
            let icon_size = 12.0;
            let icon_x = r.x + fpad;
            let icon = crate::services::clipboard::app_icon(&entry.source);
            let mut lead_w = icon_size;
            if let Some(handle) = icon {
                hist_nodes.push(Node::Image {
                    rect: strip(Rect::new(
                        icon_x,
                        fy + (mlh - icon_size) * 0.5,
                        icon_size,
                        icon_size,
                    )),
                    handle: crate::core::scene::ImageHandle(handle),
                    radii: CornerRadii::uniform(3.0),
                    opacity: 1.0,
                    blur: 0.0,
                    cover: true,
                    src: None,
                });
            } else {
                let ig = 11.0;
                lead_w = ig;
                hist_nodes.push(glyph_node(
                    Rect::new(icon_x, fy + (mlh - ig) * 0.5, ig, ig),
                    kname,
                    Rgba::rgb(0.68, 0.68, 0.73),
                ));
            }
            let tx = icon_x + lead_w + 4.0;
            let left_w = (meta_x - 6.0 - tx).max(8.0);
            hist_nodes.push(Node::Text {
                rect: strip(Rect::new(tx, fy, left_w, mlh)),
                text: fit(&ago(entry.at, now), &mstyle, left_w),
                style: TextStyle {
                    color: Rgba::rgb(0.70, 0.70, 0.75),
                    size: 8.8,
                    ..Default::default()
                },
            });

            if selected {
                let a = state.clip_card_anim.clamp(0.0, 1.0);
                if a > 0.01 {
                    let c = Rgba::rgb(0.24, 0.48, 0.78);
                    hist_nodes.push(border(r, Rgba::rgba(c.r, c.g, c.b, a), 1.6));
                }
            } else if hover_t > 0.01 {
                let c = Rgba::rgb(0.44, 0.44, 0.49);
                hist_nodes.push(border(r, Rgba::rgba(c.r, c.g, c.b, hover_t), 1.0));
            }

            // Header row: eye (preview), trash, star — revealed on hover or
            // selection with a short fade/slide so the top of the card stays
            // clean while browsing. Favourites keep a lone star badge at rest.
            // A card fading out of hover keeps drawing these controls until
            // the fade reaches zero instead of snapping them away.
            let selected_t = state.clip_card_anim.clamp(0.0, 1.0);
            let header_t = if selected && !hovered {
                // Selection pins the header open; leaving the card must not
                // replay the hover-out fade or dip the selected controls.
                selected_t
            } else if hovered || hover_out {
                hover_t.max(if selected { selected_t } else { 0.0 })
            } else {
                0.0
            };
            let header_ink = Rgba::rgb(0.86, 0.86, 0.90);
            if header_t > 0.01 {
                let dy = -4.0 * (1.0 - header_t);
                let entries: [(Rect, &'static str, Rgba); 3] = [
                    (eye_rect(c), "eye", header_ink),
                    (trash_rect(c), "trash", header_ink),
                    (star_rect(c), "star", if fav { STAR_ON } else { header_ink }),
                ];
                for (rect, name, ink) in entries {
                    let br = Rect::new(rect.x, rect.y + dy, rect.w, rect.h);
                    hist_nodes.push(Node::RoundRect {
                        rect: strip(br),
                        radii: CornerRadii::uniform(ACTION * 0.5),
                        fill: Rgba::rgba(0.0, 0.0, 0.0, (0.42 * header_t).sqrt()),
                    });
                    let gg = 12.0;
                    hist_nodes.push(glyph_node(
                        Rect::new(br.x + (br.w - gg) * 0.5, br.y + (br.h - gg) * 0.5, gg, gg),
                        name,
                        Rgba::rgba(ink.r, ink.g, ink.b, header_t.sqrt()),
                    ));
                }
            } else if fav {
                let br = star_rect(c);
                hist_nodes.push(Node::RoundRect {
                    rect: strip(br),
                    radii: CornerRadii::uniform(ACTION * 0.5),
                    fill: Rgba::rgba(0.0, 0.0, 0.0, 0.42_f32.sqrt()),
                });
                let gg = 12.0;
                hist_nodes.push(glyph_node(
                    Rect::new(br.x + (br.w - gg) * 0.5, br.y + (br.h - gg) * 0.5, gg, gg),
                    "star",
                    STAR_ON,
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
            source: String::new(),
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
                source: String::new(),
            },
        ]
    }

    #[test]
    fn chip_pill_slides_and_blends_mid_transition() {
        let e = entries();
        let rects = chip_rects(800.0, 60.0, &e, &[], 0.0);
        let r0 = rects.iter().find(|(_, _, id)| *id == 0).unwrap().0;
        let l0 = rects.iter().find(|(_, _, id)| *id == 0).unwrap().1.clone();
        let r1 = rects.iter().find(|(_, _, id)| *id == 1).unwrap().0;
        let l1 = rects.iter().find(|(_, _, id)| *id == 1).unwrap().1.clone();
        let state = ViewState {
            island_width: 800.0,
            island_height: 400.0,
            clip_enabled: true,
            clip_entries: e,
            clip_filter: 1,
            clip_chip_from: Some(0),
            clip_chip_sel: 0.5,
            ..Default::default()
        };
        let nodes = content(800.0, 400.0, 60.0, &state, 100);
        let ease = 1.0 - 0.5f32.powi(3);
        let want = lerp_rect(r0, r1, ease);
        let want_fill = blend(chip_fill(&l0), chip_fill(&l1), ease);
        let found = nodes.iter().any(|n| match n {
            Node::Clip { children, .. } => children.iter().any(|c| match c {
                Node::RoundRect { rect, fill, .. } => {
                    (*rect == want) && (fill.r - want_fill.r).abs() < 1e-4
                }
                _ => false,
            }),
            _ => false,
        });
        assert!(
            found,
            "interpolated pill at eased midpoint with blended color"
        );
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
        for (r, _, _) in chip_rects(800.0, top, &entries(), &[], 0.0) {
            assert!(
                r.y >= band.y && r.max_y() <= band.max_y() + 0.01,
                "chip inside its band"
            );
        }
        let hband = history_band(800.0, 400.0, top);
        assert!(hband.y >= band.max_y());
    }

    #[test]
    fn cards_scroll_in_a_horizontal_row() {
        let mut e = entries();
        for i in 0..6 {
            e.push(entry(&format!("extra item {i}"), 100));
        }
        let hband = history_band(640.0, 248.0, 48.0);
        let mut state = ViewState {
            island_width: 640.0,
            island_height: 248.0,
            clip_enabled: true,
            clip_entries: e.clone(),
            ..Default::default()
        };
        let (headers, containers, cs, scroll) = cards(640.0, 248.0, 48.0, &e, &state, 100);
        assert!(headers.is_empty(), "no day headers in the filmstrip");
        assert!(
            containers.is_empty(),
            "no group containers in the filmstrip"
        );
        assert_eq!(cs.len(), e.len(), "all visible entries become cards");
        assert_eq!(scroll, 0.0);
        for c in &cs {
            assert!(
                (c.rect.y - hband.y).abs() < 0.01 && (c.rect.max_y() - hband.max_y()).abs() < 0.01,
                "cards fill the history band height"
            );
            assert!(c.rect.w > c.rect.h, "cards are landscape tiles");
            assert!(star_rect(c).max_x() <= c.rect.max_x());
            assert!(trash_rect(c).max_x() <= star_rect(c).x);
        }
        for w in cs.windows(2) {
            assert!(
                (w[1].rect.x - w[0].rect.max_x() - CARD_GAP).abs() < 0.01,
                "cards sit side by side with one gap"
            );
            assert!((w[1].rect.y - w[0].rect.y).abs() < 0.01, "single row");
        }
        let max_s = hist_scroll_max(640.0, 248.0, 48.0, &e, &state);
        assert!(max_s > 0.0, "long history overflows horizontally");
        state.clip_hist_scroll = max_s;
        let (_, _, cs2, scroll2) = cards(640.0, 248.0, 48.0, &e, &state, 100);
        assert!((scroll2 - max_s).abs() < 0.01);
        assert!((cs2[0].rect.x - (hband.x - max_s)).abs() < 0.01);
        assert!(
            cs2.last().unwrap().rect.max_x() <= hband.max_x() + 0.01,
            "scrolled to the end reveals the last card flush with the band edge"
        );
        state.clip_hist_scroll = 1e6;
        let (_, _, _, clamped) = cards(640.0, 248.0, 48.0, &e, &state, 100);
        assert!((clamped - max_s).abs() < 0.01, "scroll clamps at the end");
    }

    fn history_clip(children: &[Node]) -> Option<&Vec<Node>> {
        children.iter().find_map(|n| match n {
            Node::Clip { rect, children }
                if (rect.h - history_band(640.0, 300.0, 60.0).h).abs() < 1.0
                    && (rect.y - history_band(640.0, 300.0, 60.0).y).abs() < 1.0 =>
            {
                Some(children)
            }
            _ => None,
        })
    }

    #[test]
    fn scrolled_cards_keep_offscreen_positions_inside_the_clip() {
        let mut e = entries();
        for i in 0..6 {
            e.push(entry(&format!("extra item {i}"), 100));
        }
        let mut state = ViewState {
            island_width: 640.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e.clone(),
            ..Default::default()
        };
        state.clip_hist_scroll = 60.0;
        let (_, _, cs, _) = cards(640.0, 300.0, 60.0, &e, &state, 100);
        let band = history_band(640.0, 300.0, 60.0);
        assert!(
            cs[0].rect.x < band.x,
            "first card is half-scrolled off the left"
        );
        assert!(
            cs.iter()
                .any(|c| c.rect.x < band.max_x() && c.rect.max_x() > band.max_x()),
            "a card is half-entering from the right"
        );

        let nodes = content(640.0, 300.0, 60.0, &state, 100);
        let hist = history_clip(&nodes).expect("history clip");
        let bodies: Vec<Rect> = hist
            .iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, radii, .. } if (radii.top_left - CARD_RAD).abs() < 0.01 => {
                    Some(*rect)
                }
                Node::GradientFill { rect, radii, .. }
                    if (radii.top_left - CARD_RAD).abs() < 0.01 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        for c in cs
            .iter()
            .filter(|c| c.rect.x < band.max_x() && c.rect.max_x() > band.x)
        {
            assert!(
                bodies.iter().any(|r| (r.x - c.rect.x).abs() < 0.01),
                "card body at raw off-screen x {:?} must not clamp to {:?}",
                c.rect.x,
                band.x
            );
        }
        assert!(
            !bodies.iter().any(|r| (r.x - 0.0).abs() < 0.01),
            "nothing pinned to frame x=0"
        );
    }

    #[test]
    fn scrolled_chips_keep_offscreen_positions_inside_the_clip() {
        let e = entries();
        let mut state = ViewState {
            island_width: 320.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e.clone(),
            ..Default::default()
        };
        let top = 60.0;
        let band = chips_band(320.0, top);
        let max_s = chip_scroll_max(&e, &[], band.w);
        assert!(max_s > 50.0);
        state.clip_chip_scroll = 50.0;
        let chips = chip_rects(320.0, top, &e, &[], state.clip_chip_scroll);
        assert!(
            chips[0].0.x < band.x,
            "first chip is half-scrolled off the left"
        );

        let nodes = content(320.0, 300.0, top, &state, 100);
        let chip_kids = nodes
            .iter()
            .find_map(|n| match n {
                Node::Clip { rect, children }
                    if (rect.y - band.y).abs() < 0.01 && (rect.h - band.h).abs() < 0.01 =>
                {
                    Some(children)
                }
                _ => None,
            })
            .expect("chip clip");
        let (first, _, _) = chips[0];
        assert!(
            chip_kids.iter().any(|n| matches!(
                n,
                Node::RoundRect { rect, .. }
                    if (rect.x - first.x).abs() < 0.01 && (rect.w - first.w).abs() < 0.01
            )),
            "scrolled chip keeps raw x {:?} under the clip instead of pinning to {}",
            first.x,
            band.x
        );
    }

    fn history_glyphs(state: &ViewState, now: u64) -> Vec<(&'static str, Rect)> {
        content(640.0, 300.0, 60.0, state, now)
            .into_iter()
            .filter_map(|n| match n {
                Node::Clip { rect, children } => {
                    // The history band is the clip whose rect matches the
                    // filmstrip's band (the chip row sits above it).
                    if (rect.h - history_band(640.0, 300.0, 60.0).h).abs() < 1.0 {
                        Some(children)
                    } else {
                        None
                    }
                }
                _ => None,
            })
            .flatten()
            .filter_map(|n| match n {
                Node::Glyph { name, rect, .. } => Some((name, rect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn header_reveals_actions_on_hover_and_eye_is_clickable() {
        let e = entries();
        let mut state = ViewState {
            island_width: 640.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e.clone(),
            ..Default::default()
        };
        // At rest the card shows no header buttons at all.
        let rest: Vec<&str> = history_glyphs(&state, 100)
            .into_iter()
            .map(|g| g.0)
            .collect();
        assert!(!rest.contains(&"eye"), "eye stays hidden at rest");
        assert!(!rest.contains(&"trash"), "trash stays hidden at rest");

        // Hovering the first card fades the header in: eye, trash and star
        // glyphs appear inside that card's top strip.
        state.clip_hover = Some(0);
        state.clip_hover_anim = 1.0;
        let shown: Vec<(&str, Rect)> = history_glyphs(&state, 100)
            .into_iter()
            .filter(|(n, _)| matches!(*n, "eye" | "trash" | "star"))
            .collect();
        for name in ["eye", "trash", "star"] {
            assert!(
                shown.iter().any(|(n, _)| *n == name),
                "hover header must show {name}"
            );
        }
        let (_, _, cs, _) = cards(640.0, 300.0, 60.0, &e, &state, 100);
        let eye = eye_rect(&cs[0]);
        assert!((trash_rect(&cs[0]).x - eye.max_x() - ACTION_GAP).abs() < 0.01);
        assert!((star_rect(&cs[0]).x - trash_rect(&cs[0]).max_x() - ACTION_GAP).abs() < 0.01);
        assert_eq!(
            hit(
                640.0,
                300.0,
                60.0,
                &e,
                &state,
                100,
                eye.x + eye.w * 0.5,
                eye.y + eye.h * 0.5
            ),
            Some(Hit::Eye(0))
        );
    }

    #[test]
    fn selected_card_keeps_header_actions_after_unhover() {
        let e = entries();
        let state = ViewState {
            island_width: 640.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e,
            clip_sel: Some(0),
            clip_card_anim: 1.0,
            clip_hover: None,
            clip_hover_out: Some(0),
            clip_hover_out_anim: 0.0,
            ..Default::default()
        };
        let shown: Vec<&str> = history_glyphs(&state, 100)
            .into_iter()
            .map(|g| g.0)
            .filter(|n| matches!(*n, "eye" | "trash" | "star"))
            .collect();
        for name in ["eye", "trash", "star"] {
            assert!(
                shown.contains(&name),
                "selected card must keep {name} after unhover"
            );
        }
    }

    #[test]
    fn hover_header_and_border_fade_out_instead_of_vanishing() {
        let e = entries();
        let mut state = ViewState {
            island_width: 640.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e,
            ..Default::default()
        };
        let rest: Vec<&str> = history_glyphs(&state, 100)
            .into_iter()
            .map(|g| g.0)
            .collect();
        assert!(!rest.contains(&"eye"));

        // Pointer has left the first card: no active hover, only the outgoing
        // fade halfway through. Its controls must still be drawn.
        state.clip_hover = None;
        state.clip_hover_out = Some(0);
        state.clip_hover_out_anim = 0.5;
        let shown: Vec<&str> = history_glyphs(&state, 100)
            .into_iter()
            .map(|g| g.0)
            .filter(|n| matches!(*n, "eye" | "trash" | "star"))
            .collect();
        for name in ["eye", "trash", "star"] {
            assert!(shown.contains(&name), "fade-out must keep drawing {name}");
        }
        let border_alpha = content(640.0, 300.0, 60.0, &state, 100)
            .into_iter()
            .filter_map(|n| match n {
                Node::Clip { children, .. } => Some(children),
                _ => None,
            })
            .flatten()
            .find_map(|n| match n {
                Node::RoundRectStroke { color, .. } if (color.r - 0.44).abs() < 0.001 => {
                    Some(color.a)
                }
                _ => None,
            });
        assert!(
            border_alpha.is_some_and(|a| (a - 0.5).abs() < 0.01),
            "hover border should fade with the outgoing card, got {border_alpha:?}"
        );
    }

    #[test]
    fn preview_is_detached_and_never_drawn_inline() {
        let mut e = entries();
        e[0].text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi \nomicron pi rho sigma tau upsilon phi chi psi omega".into();
        e[0].source = "C:\\Apps\\Telegram.exe".into();
        let mut state = ViewState {
            island_width: 640.0,
            island_height: 300.0,
            clip_enabled: true,
            clip_entries: e.clone(),
            clip_hover: Some(0),
            clip_hover_anim: 1.0,
            clip_preview: Some(0),
            clip_preview_anim: 1.0,
            ..Default::default()
        };
        let (_, _, cs, _) = cards(640.0, 300.0, 60.0, &e, &state, 100);
        let inside = cs[0].rect;
        assert_eq!(
            hit(
                640.0,
                300.0,
                60.0,
                &e,
                &state,
                100,
                inside.x + 10.0,
                inside.y + 10.0
            ),
            Some(Hit::DismissPreview)
        );
        let texts: Vec<String> = content(640.0, 300.0, 60.0, &state, 100)
            .into_iter()
            .filter_map(|n| match n {
                Node::Clip { children, .. } => Some(children),
                _ => None,
            })
            .flatten()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert!(
            !texts
                .iter()
                .any(|t| t == "click to close" || t == "Telegram"),
            "preview lives in the detached window, not inline: {texts:?}"
        );
        state.clip_preview = Some(0);
        state.select_tab(1);
        assert!(state.clip_preview.is_none());
    }

    #[test]
    fn wheel_scroll_glides_instead_of_jumping() {
        let mut state = ViewState::default();
        state.clip_hist_target = 120.0;
        let mut frames = 0;
        let mut first = 0.0;
        while step_scroll(&mut state, 1.0 / 60.0, 400.0, 400.0, false) && frames < 240 {
            if frames == 0 {
                first = state.clip_hist_scroll;
            }
            frames += 1;
        }
        assert!(
            first > 0.5 && first < 40.0,
            "first frame should start the glide, got {first}"
        );
        assert!(frames > 8 && frames < 90, "glide lasted {frames} frames");
        assert!(
            (state.clip_hist_scroll - 120.0).abs() < 0.1,
            "settled at {}",
            state.clip_hist_scroll
        );
        assert_eq!(state.clip_hist_vel, 0.0);
    }

    #[test]
    fn release_fling_coasts_and_lands_on_projected_target() {
        let mut state = ViewState::default();
        state.clip_hist_scroll = 100.0;
        state.clip_hist_vel = 1800.0;
        state.clip_hist_target = 100.0 + 1800.0 * 0.22;
        step_scroll(&mut state, 1.0 / 60.0, 0.0, 2000.0, false);
        let after_one = state.clip_hist_scroll;
        for _ in 0..4 {
            step_scroll(&mut state, 1.0 / 60.0, 0.0, 2000.0, false);
        }
        assert!(
            state.clip_hist_scroll > after_one + 10.0,
            "flick should keep coasting: {after_one} -> {}",
            state.clip_hist_scroll
        );
        let mut frames = 0;
        while step_scroll(&mut state, 1.0 / 60.0, 0.0, 2000.0, false) && frames < 240 {
            frames += 1;
        }
        assert!((state.clip_hist_scroll - 496.0).abs() < 0.2);
        assert!(
            (state.clip_hist_vel).abs() < 0.01,
            "velocity should decay to rest"
        );
    }

    #[test]
    fn pushing_past_the_end_loads_and_returns_the_rubber_band() {
        let mut state = ViewState::default();
        state.clip_hist_scroll = 200.0;
        state.clip_hist_target = 200.0;
        wheel_strip(
            state.clip_hist_scroll,
            &mut state.clip_hist_target,
            &mut state.clip_hist_bounce,
            &mut state.clip_hist_bounce_vel,
            -60.0,
            200.0,
        );
        assert_eq!(state.clip_hist_target, 200.0);
        let peak = state.clip_hist_bounce;
        assert!(peak > 1.0 && peak <= MAX_OVERSCROLL, "peak {peak}");
        assert!(
            state.hist_scroll_drawn(200.0) > 200.0,
            "the overscroll must be visible while drawn"
        );
        let mut frames = 0;
        while step_scroll(&mut state, 1.0 / 60.0, 0.0, 200.0, false) && frames < 240 {
            frames += 1;
        }
        assert!(frames > 3 && frames < 90, "bounce lasted {frames} frames");
        assert_eq!(state.clip_hist_bounce, 0.0);
        assert_eq!(state.clip_hist_bounce_vel, 0.0);
        assert!(state.clip_hist_scroll <= 200.0 + 0.01);
        assert!((state.clip_hist_scroll - 200.0).abs() < 0.1);
    }
}
