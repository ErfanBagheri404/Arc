//! The Media tab: a two-column now-playing surface.
//!
//! Left column: category, cover art, track title/artist/album and a thin
//! accent progress line. Right column: the playing track's title above a
//! four-row lyric list with the current line highlighted. The layout is
//! anchored under the header and above the bottom dock; pure builder, no I/O.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::services::media::{Command, MediaState};
use crate::ui::layout;
use crate::ui::{line_height, measure};

/// Album art edge in logical pixels.
pub const ART: f32 = 104.0;
/// Width of the left (now playing) column.
const LEFT_W: f32 = 218.0;
/// Space between cover and the track metadata beside it.
const ART_GAP: f32 = 12.0;
/// Gap between the left and right columns.
const COL_GAP: f32 = 20.0;
/// Cover corner radius.
const ART_RADIUS: f32 = 14.0;
/// Space between the category label and the cover's top edge.
const CATEGORY_GAP: f32 = 18.0;
/// Vertical space between the cover's bottom and the clock row.
const CLOCK_TOP_GAP: f32 = 3.0;
/// Gap between the clock row and the progress line.
const CLOCK_BAR_GAP: f32 = 5.0;
/// Progress line height and corner radius.
const BAR_H: f32 = 3.0;
const BAR_RADIUS: f32 = 1.5;
/// Gap between the right column's title and the lyric list.
const LIST_GAP: f32 = 6.0;
/// Fixed lyric row pitch (four rows fill the band evenly).
pub const LYRIC_ROWS: usize = 4;
pub const LYRIC_PITCH: f32 = 32.0;
/// At-rest lyric text alpha; the current line is near white.
const LYRIC_ALPHA_REST: f32 = 0.42;
const LYRIC_ALPHA_ACTIVE: f32 = 0.96;
/// Legacy timing constants still observed by the app's animation loop. The
/// compact list no longer rolls, but the hover pill still eases and the app
/// uses these for its frame scheduling.
pub const LYRIC_ENTER_WINDOW: f32 = 0.78;
pub const LYRIC_SCROLL_TAU: f32 = 0.16;
pub const LYRIC_HOVER_TAU: f32 = 0.10;

/// Dim colour for secondary text.
const DIM: Rgba = Rgba {
    r: 0.42,
    g: 0.42,
    b: 0.46,
    a: 1.0,
};
/// Default album-art accent until a cover is decoded.
const FALLBACK_ACCENT: Rgba = Rgba::rgb(0.8, 0.2, 0.3);

/// Format a duration as `m:ss` or `h:mm:ss` past an hour.
fn fmt(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Right column's left edge.
fn right_col_x(fw: f32) -> f32 {
    (crate::ui::PANEL_PAD + LEFT_W + COL_GAP).min(fw)
}

/// Right column width (inner panel width minus the left column and gutter).
fn right_col_w(fw: f32) -> f32 {
    (fw - crate::ui::PANEL_PAD - right_col_x(fw)).max(0.0)
}

/// Top of the lyric list's first row.
fn list_top(top: f32) -> f32 {
    let title_h = line_height(&right_title_style());
    top + title_h + LIST_GAP
}

fn right_title_style() -> TextStyle {
    TextStyle {
        size: 12.5,
        weight: Weight::Semibold,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.94),
        ..Default::default()
    }
}

/// Which lyric row is current: the timestamped line at the current position,
/// falling back to the nearest line for hand-built states in tests/demos.
fn active_lyric(state: &MediaState, focus: f32) -> Option<usize> {
    if state.lyrics.is_empty() {
        return None;
    }
    state.current_lyric().or_else(|| {
        let f = focus.round();
        (f >= 0.0).then(|| (f as usize).min(state.lyrics.len() - 1))
    })
}

/// First visible lyric index. Keep the current line one row from the top
/// whenever the list is taller than the window, matching the compact view.
fn lyric_window_start(state: &MediaState, focus: f32) -> usize {
    let n = state.lyrics.len();
    if n <= LYRIC_ROWS {
        return 0;
    }
    let active = active_lyric(state, focus).unwrap_or(0);
    active.saturating_sub(1).min(n - LYRIC_ROWS)
}

/// Visible lyric index range for the compact list.
fn lyric_window(state: &MediaState, focus: f32) -> Option<(usize, usize)> {
    let n = state.lyrics.len();
    if n == 0 || !focus.is_finite() {
        return None;
    }
    let first = lyric_window_start(state, focus);
    let last = (first + LYRIC_ROWS - 1).min(n - 1);
    (first <= last).then_some((first, last))
}

/// Lyric row under the cursor, using the same geometry `lyrics` draws from.
pub fn lyric_at(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    focus: f32,
    x: f32,
    y: f32,
) -> Option<usize> {
    let _ = fh;
    let x0 = right_col_x(fw);
    if x < x0 || x > x0 + right_col_w(fw) {
        return None;
    }
    let (first, last) = lyric_window(state, focus)?;
    let y0 = list_top(top);
    if y < y0 {
        return None;
    }
    let i = ((y - y0) / LYRIC_PITCH).floor() as usize;
    let idx = first + i;
    if idx <= last && ((y - y0) % LYRIC_PITCH) <= 31.0 {
        Some(idx)
    } else {
        None
    }
}

/// Cover rectangle for the left column.
fn art_rect(fw: f32, top: f32) -> Rect {
    let _ = fw;
    Rect::new(crate::ui::PANEL_PAD, top + CATEGORY_GAP, ART, ART)
}

/// The info block's text column, right of the cover.
fn info_col(fw: f32, top: f32) -> Rect {
    let a = art_rect(fw, top);
    let x = a.x + a.w + ART_GAP;
    let end = (crate::ui::PANEL_PAD + LEFT_W).min(fw);
    Rect::new(x, a.y, (end - x).max(0.0), a.h)
}

/// Progress line geometry, shared by drawing and seek hit-testing.
fn progress_row(fw: f32, top: f32) -> (Rect, Rect, Rect) {
    let a = art_rect(fw, top);
    let col_left = crate::ui::PANEL_PAD;
    let col_w = LEFT_W.min((fw - crate::ui::PANEL_PAD * 2.0).max(0.0));
    let time_style = clock_style();
    let th = line_height(&time_style);
    let ty = a.max_y() + CLOCK_TOP_GAP;
    let elapsed = Rect::new(col_left, ty, col_w * 0.5, th);
    let total = Rect::new(col_left + col_w * 0.5, ty, col_w * 0.5, th);
    let bar = Rect::new(col_left, ty + th + CLOCK_BAR_GAP, col_w, BAR_H);
    (elapsed, bar, total)
}

fn clock_style() -> TextStyle {
    TextStyle::numeric(10.0)
}

/// Clickable seek bar in panel space.
pub fn bar_rect(fw: f32, fh: f32, top: f32) -> Rect {
    let _ = fh;
    progress_row(fw, top).1
}

/// Transport hit targets. The compact reference layout draws no button row;
/// play/pause is the cover art itself (hotkeys still drive prev/next).
pub fn transport(_fw: f32, _fh: f32, _top: f32) -> Vec<(Rect, Command)> {
    Vec::new()
}

/// Panel-space cover rect, used by hit-testing for the play/pause on the art.
pub fn art_at(fw: f32, top: f32) -> Rect {
    art_rect(fw, top)
}

/// Wrap text to at most two lines using the shared measurement table.
fn wrap_two(text: &str, style: &TextStyle, w: f32) -> (String, String) {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return (String::new(), String::new());
    }
    if measure(&clean, style) <= w {
        return (clean, String::new());
    }
    let words: Vec<&str> = clean.split(' ').collect();
    let mut first = String::new();
    let mut idx = 0usize;
    while idx < words.len() {
        let cand = if first.is_empty() {
            words[idx].to_string()
        } else {
            format!("{first} {}", words[idx])
        };
        if first.is_empty() && measure(&cand, style) > w {
            first = crate::ui::fit_one_line(words[idx], style, w);
            idx += 1;
            break;
        }
        if measure(&cand, style) <= w {
            first = cand;
            idx += 1;
        } else {
            break;
        }
    }
    let rest = words[idx..].join(" ");
    let second = crate::ui::fit_one_line(&rest, style, w);
    (first, second)
}

/// Media body: left now-playing column + right column title.
pub fn content(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    _accent_progress: bool,
    art_prev: Option<u64>,
    art_t: f32,
) -> Vec<Node> {
    if !state.has_session() {
        return empty(fw, fh);
    }

    let accent = state.accent.unwrap_or(FALLBACK_ACCENT);
    let mut out = Vec::new();

    // Category label above the left cover.
    let cat_style = TextStyle {
        size: 10.0,
        weight: Weight::Semibold,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.52),
        ..Default::default()
    };
    let cat_h = line_height(&cat_style);
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new(crate::ui::PANEL_PAD, top, LEFT_W.min(fw), cat_h),
        ),
        text: "Made For You".to_string(),
        style: cat_style,
    });

    // Cover art with gradient placeholder and crossfade on track change.
    let art = art_rect(fw, top);
    let art_out = put(fw, fh, art);
    let fading = art_prev.filter(|&p| Some(p) != state.art);
    let shade = Rgba::rgba(
        0.10 + accent.r * 0.20,
        0.10 + accent.g * 0.20,
        0.12 + accent.b * 0.20,
        1.0,
    );
    out.push(Node::GradientFill {
        rect: art_out,
        radii: CornerRadii::uniform(ART_RADIUS),
        angle: 315.0,
        colors: vec![shade, Rgba::rgba(0.10, 0.10, 0.12, 1.0)],
    });
    let note = ART * 0.34;
    out.push(Node::Glyph {
        rect: Rect::new(
            art_out.x + (art_out.w - note) * 0.5,
            art_out.y + (art_out.h - note) * 0.5,
            note,
            note,
        ),
        name: "note",
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.42),
    });
    if let Some(prev) = fading {
        out.push(Node::Image {
            opacity: 1.0,
            blur: 0.0,
            cover: true,
            rect: art_out,
            handle: crate::core::scene::ImageHandle(prev),
            radii: CornerRadii::uniform(ART_RADIUS),
        });
    }
    if let Some(handle) = state.art {
        out.push(Node::Image {
            opacity: if fading.is_some() {
                art_t.clamp(0.0, 1.0)
            } else {
                1.0
            },
            blur: 0.0,
            cover: true,
            rect: art_out,
            handle: crate::core::scene::ImageHandle(handle),
            radii: CornerRadii::uniform(ART_RADIUS),
        });
    }
    if !state.playing {
        // Paused: a small play badge over the cover, the compact layout's
        // play/pause target.
        let badge = 30.0;
        let br = Rect::new(
            art_out.x + (art_out.w - badge) * 0.5,
            art_out.y + (art_out.h - badge) * 0.5,
            badge,
            badge,
        );
        out.push(Node::RoundRect {
            rect: put(fw, fh, br),
            radii: CornerRadii::uniform(badge * 0.5),
            fill: Rgba::rgba(0.04, 0.04, 0.05, 0.62),
        });
        let g = 13.0;
        out.push(Node::Glyph {
            rect: Rect::new(
                br.x + (badge - g) * 0.5 + 0.8,
                br.y + (badge - g) * 0.5,
                g,
                g,
            ),
            name: "play",
            color: Rgba::WHITE,
        });
    }

    // Track metadata to the right of the cover.
    let col = info_col(fw, top);
    let title_style = TextStyle {
        size: 12.8,
        weight: Weight::Semibold,
        color: Rgba::WHITE,
        ..Default::default()
    };
    let title_h = line_height(&title_style);
    let (line1, line2) = wrap_two(&state.title, &title_style, col.w);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(col.x, col.y, col.w, title_h)),
        text: line1,
        style: title_style.clone(),
    });
    let mut next_y = col.y + title_h;
    if !line2.is_empty() {
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(col.x, next_y, col.w, title_h)),
            text: line2,
            style: title_style,
        });
        next_y += title_h;
    }

    let sub_style = TextStyle {
        size: 11.2,
        weight: Weight::Regular,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.66),
        ..Default::default()
    };
    let sub_h = line_height(&sub_style);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(col.x, next_y + 3.0, col.w, sub_h)),
        text: crate::ui::fit_one_line(&state.artist, &sub_style, col.w),
        style: sub_style.clone(),
    });

    let meta = if !state.album.trim().is_empty() {
        state.album.trim().to_string()
    } else if !state.source.trim().is_empty() {
        state.source.trim_end_matches(".exe").to_string()
    } else {
        "Now Playing".to_string()
    };
    let meta_style = TextStyle {
        size: 9.6,
        weight: Weight::Regular,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.38),
        ..Default::default()
    };
    let meta_h = line_height(&meta_style);
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new(col.x, next_y + 3.0 + sub_h + 1.0, col.w, meta_h),
        ),
        text: crate::ui::fit_one_line(&meta, &meta_style, col.w),
        style: meta_style,
    });

    // Thin progress line under the cover block: elapsed left, total right.
    let (elapsed_r, bar_r, total_r) = progress_row(fw, top);
    let clock = clock_style();
    let elapsed = fmt(state.position);
    let total = state.duration.map(fmt).unwrap_or_default();
    out.push(Node::Text {
        rect: put(fw, fh, elapsed_r),
        text: elapsed,
        style: TextStyle {
            color: Rgba::rgba(1.0, 1.0, 1.0, 0.82),
            ..clock.clone()
        },
    });
    out.push(Node::Text {
        rect: put(fw, fh, total_r),
        text: total,
        style: TextStyle {
            align: Align::End,
            color: Rgba::rgba(1.0, 1.0, 1.0, 0.56),
            ..clock
        },
    });
    let progress = state.progress().unwrap_or(0.0);
    out.push(Node::Bar {
        rect: put(fw, fh, bar_r),
        progress,
        track: Rgba::rgba(1.0, 1.0, 1.0, 0.14),
        fill: Rgba::rgba(accent.r, accent.g, accent.b, 0.95),
        radii: CornerRadii::uniform(BAR_RADIUS),
    });

    // Right column's song title above the lyric list.
    let rstyle = right_title_style();
    let rh = line_height(&rstyle);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(right_col_x(fw), top, right_col_w(fw), rh)),
        text: crate::ui::fit_one_line(&state.title, &rstyle, right_col_w(fw)),
        style: rstyle,
    });

    if state.lyrics.is_empty() {
        let empty_style = TextStyle {
            size: 12.0,
            color: Rgba::rgba(1.0, 1.0, 1.0, 0.34),
            ..Default::default()
        };
        let eh = line_height(&empty_style);
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(right_col_x(fw), list_top(top) + 6.0, right_col_w(fw), eh),
            ),
            text: "No synced lyrics".to_string(),
            style: empty_style,
        });
    }

    out
}

/// Lyric list: four rows, number + line. The active row is highlighted with a
/// subtle rounded pill and accent line number; the hovered row gets a lighter
/// pill whose strength follows `hover_t`.
pub fn lyrics(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    hover: Option<usize>,
    hover_t: f32,
    focus: f32,
    _age: f32,
) -> Vec<Node> {
    let Some((first, last)) = lyric_window(state, focus) else {
        return Vec::new();
    };
    let accent = state.accent.unwrap_or(FALLBACK_ACCENT);
    let active = active_lyric(state, focus);
    let x0 = right_col_x(fw);
    let w = right_col_w(fw);
    let y0 = list_top(top);
    let hover_t = hover_t.clamp(0.0, 1.0);
    let mut pills: Vec<Node> = Vec::new();
    let mut texts: Vec<Node> = Vec::new();

    for i in first..=last {
        let Some(line) = state.lyrics.get(i) else {
            continue;
        };
        let row = i - first;
        let y = y0 + row as f32 * LYRIC_PITCH;
        let rect = Rect::new(x0, y, w, LYRIC_PITCH - 2.0);
        let is_active = active == Some(i);
        let is_hover = hover == Some(i) && hover_t > 0.0;

        if is_active {
            pills.push(Node::RoundRect {
                rect: put(fw, fh, rect),
                radii: CornerRadii::uniform(12.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.065),
            });
        } else if is_hover {
            let t = layout::ease(hover_t);
            pills.push(Node::RoundRect {
                rect: put(fw, fh, rect),
                radii: CornerRadii::uniform(12.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.045 * t),
            });
        }

        // Line number: two digits, accent-tinted; current row full strength.
        let num_style = TextStyle {
            size: 9.6,
            weight: Weight::Semibold,
            color: Rgba::rgba(
                accent.r,
                accent.g,
                accent.b,
                if is_active { 0.98 } else { 0.36 },
            ),
            tabular: true,
            align: Align::Start,
            mono: false,
        };
        let num_h = line_height(&num_style);
        texts.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(
                    x0 + 10.0,
                    y + (LYRIC_PITCH - 2.0 - num_h) * 0.5,
                    26.0,
                    num_h,
                ),
            ),
            text: format!("{:02}", i + 1),
            style: num_style,
        });

        let mut style = TextStyle {
            size: 12.0,
            weight: if is_active {
                Weight::Semibold
            } else {
                Weight::Regular
            },
            color: Rgba::rgba(1.0, 1.0, 1.0, LYRIC_ALPHA_REST),
            ..Default::default()
        };
        if is_active {
            style.color.a = LYRIC_ALPHA_ACTIVE;
        }
        if is_hover {
            style.color.a += (0.96 - style.color.a) * 0.72 * layout::ease(hover_t);
        }
        let text_h = line_height(&style);
        let tx = x0 + 38.0;
        let tw = (w - 48.0).max(0.0);
        texts.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(tx, y + (LYRIC_PITCH - 2.0 - text_h) * 0.5, tw, text_h),
            ),
            text: crate::ui::fit_one_line(&line.text, &style, tw),
            style,
        });
    }
    pills.extend(texts);
    pills
}

/// Empty state: a dimmed line telling the user nothing is playing.
fn empty(fw: f32, fh: f32) -> Vec<Node> {
    let style = TextStyle {
        size: 14.0,
        weight: Weight::Regular,
        color: DIM,
        align: Align::Center,
        ..Default::default()
    };
    let msg = "Nothing playing";
    let h = line_height(&style);
    let w = (fw - crate::ui::PANEL_PAD * 2.0).max(0.0);
    vec![Node::Text {
        rect: put(fw, fh, Rect::new((fw - w) / 2.0, (fh - h) / 2.0, w, h)),
        text: msg.to_string(),
        style,
    }]
}

/// Clamp a rect into the frame, exactly as `ui::build` does.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::media::MediaState;
    use crate::ui::layout::{PANEL_H_REF, PANEL_W_REF};

    fn top() -> f32 {
        crate::ui::row_band_top()
    }

    fn playing() -> MediaState {
        MediaState {
            title: "Slow Dancing in the Dark".into(),
            artist: "Joji".into(),
            album: "BALLADS 1".into(),
            source: "Spotify.exe".into(),
            playing: true,
            position: std::time::Duration::from_secs(83),
            duration: Some(std::time::Duration::from_secs(222)),
            ..Default::default()
        }
    }

    fn with_lines() -> MediaState {
        let mut st = playing();
        let lines = [
            "[00:05.00] I don't want a friend",
            "[00:20.00] I want my life in two",
            "[00:35.00] Waiting to get there",
            "[00:50.00] Waiting for you",
            "[01:05.00] 'Til I'm done",
            "[01:20.00] I don't want a friend",
        ];
        let lrc: String = lines.join("\n");
        st.lyrics = crate::services::media::parse_lrc(&lrc);
        st.position = std::time::Duration::from_secs(36);
        st
    }

    fn find_text(nodes: &[Node], want: &str) -> (Rect, TextStyle) {
        nodes
            .iter()
            .find_map(|n| match n {
                Node::Text { rect, text, style } if text == want => Some((*rect, style.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text node {want:?}"))
    }

    #[test]
    fn two_columns_fit_the_panel() {
        let st = with_lines();
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top(), &st, true, None, 0.0);
        let art = art_rect(PANEL_W_REF, top());
        assert_eq!(art.w, ART);
        assert_eq!(art.h, ART);
        assert!((art.x - crate::ui::PANEL_PAD).abs() < 0.01);

        let (title, _) = nodes
            .iter()
            .find_map(|n| match n {
                Node::Text { rect, text, style } if text.starts_with("Slow") => {
                    Some((*rect, style.clone()))
                }
                _ => None,
            })
            .expect("wrapped title line");
        let (artist, _) = find_text(&nodes, "Joji");
        assert!(
            title.x >= art.x + art.w,
            "title should sit beside the cover"
        );
        assert!(artist.y > title.y, "artist below title");
        assert!(artist.x >= art.x + art.w);

        let (elapsed, _) = find_text(&nodes, "0:36");
        let (total, _) = find_text(&nodes, "3:42");
        let bar = bar_rect(PANEL_W_REF, PANEL_H_REF, top());
        assert!(bar.y >= art.max_y(), "progress line below art");
        assert!(
            (elapsed.x - art.x).abs() < 0.01,
            "elapsed flush left under art"
        );
        assert!((total.x + total.w - (art.x + LEFT_W)).abs() < 0.01);
        assert!(bar.x + bar.w <= right_col_x(PANEL_W_REF) - COL_GAP + 0.5);
        assert!(bar.max_y() + crate::ui::FOOTER_BOTTOM_PAD <= PANEL_H_REF);

        let lyrics_nodes = lyrics(
            PANEL_W_REF,
            PANEL_H_REF,
            top(),
            &st,
            None,
            0.0,
            2.0,
            LYRIC_ENTER_WINDOW,
        );
        let (line, _) = find_text(&lyrics_nodes, "Waiting to get there");
        assert!(line.x >= right_col_x(PANEL_W_REF));
        assert!(line.x > bar.x + bar.w, "lyrics right of left column");
        let (first, _) = find_text(&lyrics_nodes, "I want my life in two");
        assert!(first.y < line.y, "lyrics top-to-bottom");
        let (last_line, last_style) = find_text(&lyrics_nodes, "'Til I'm done");
        assert!((last_line.y - first.y - 3.0 * LYRIC_PITCH).abs() < 0.05);
        let bottom = last_line.y + line_height(&last_style);
        let footer_top = PANEL_H_REF - crate::ui::FOOTER_BOTTOM_PAD;
        assert!(
            bottom <= footer_top,
            "lyrics run into the dock: {bottom} > {footer_top}"
        );
    }

    #[test]
    fn empty_session_shows_placeholder_only() {
        let st = MediaState::default();
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top(), &st, true, None, 0.0);
        assert_eq!(nodes.len(), 1);
        assert!(matches!(&nodes[0], Node::Text { text, .. } if text == "Nothing playing"));
    }

    #[test]
    fn media_nodes_respect_panel_padding() {
        let pad = crate::ui::PANEL_PAD;
        let mut nodes = content(
            PANEL_W_REF,
            PANEL_H_REF,
            top(),
            &with_lines(),
            true,
            None,
            0.0,
        );
        nodes.extend(lyrics(
            PANEL_W_REF,
            PANEL_H_REF,
            top(),
            &with_lines(),
            Some(1),
            1.0,
            2.0,
            1.0,
        ));
        for n in nodes {
            let r = n.rect();
            assert!(r.x >= pad - 0.5, "node escapes left pad: {r:?}");
            assert!(
                r.x + r.w <= PANEL_W_REF - pad + 0.5,
                "node escapes right pad: {r:?}"
            );
            assert!(
                r.y >= 0.0 && r.y + r.h <= PANEL_H_REF + 0.5,
                "node escapes frame: {r:?}"
            );
        }
    }

    #[test]
    fn active_lyric_is_highlighted_and_hover_pill_eases() {
        let st = with_lines();
        let nodes = lyrics(
            PANEL_W_REF,
            PANEL_H_REF,
            top(),
            &st,
            None,
            0.0,
            2.0,
            LYRIC_ENTER_WINDOW,
        );
        let (active, active_style) = find_text(&nodes, "Waiting to get there");
        let (_, rest_style) = find_text(&nodes, "Waiting for you");
        assert!(active_style.color.a > rest_style.color.a);
        assert_eq!(active_style.weight, Weight::Semibold);
        let pills: Vec<Rect> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(pills.len(), 1, "current line gets a pill");
        assert!(pills[0].y <= active.y && pills[0].max_y() >= active.y + active.h);

        let hover_pill = |t: f32| -> Option<Rgba> {
            lyrics(PANEL_W_REF, PANEL_H_REF, top(), &st, Some(3), t, 2.0, 1.0)
                .into_iter()
                .filter_map(|n| match n {
                    Node::RoundRect { rect, fill, .. } if rect.y > pills[0].y + 1.0 => Some(fill),
                    _ => None,
                })
                .next()
        };
        assert!(hover_pill(0.0).is_none(), "no hover pill at rest");
        let half = hover_pill(0.5).expect("half hover pill");
        let full = hover_pill(1.0).expect("full hover pill");
        assert!(full.a > half.a, "hover pill darkens in");
    }

    #[test]
    fn each_visible_lyric_row_is_clickable() {
        let st = with_lines();
        let x = right_col_x(PANEL_W_REF) + 30.0;
        let y0 = list_top(top());
        let (first, last) = lyric_window(&st, 2.0).unwrap();
        for i in first..=last {
            let y = y0 + (i - first) as f32 * LYRIC_PITCH + LYRIC_PITCH * 0.5;
            assert_eq!(
                lyric_at(PANEL_W_REF, PANEL_H_REF, top(), &st, 2.0, x, y),
                Some(i),
                "row {i} should hit"
            );
        }
        assert_eq!(
            lyric_at(PANEL_W_REF, PANEL_H_REF, top(), &st, 2.0, 50.0, y0 + 5.0),
            None,
            "left column is not a lyric target"
        );
    }

    #[test]
    fn bar_hit_test_matches_drawn_bar() {
        let st = playing();
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top(), &st, true, None, 0.0);
        let drawn = nodes
            .iter()
            .find_map(|n| match n {
                Node::Bar { rect, fill, .. } => Some((*rect, *fill)),
                _ => None,
            })
            .expect("progress bar");
        let bar = bar_rect(PANEL_W_REF, PANEL_H_REF, top());
        assert_eq!(drawn.0, bar);
        let accent = st.accent.unwrap_or(FALLBACK_ACCENT);
        assert_eq!(drawn.1.r, accent.r);
        assert_eq!(drawn.1.g, accent.g);
    }

    #[test]
    fn paused_cover_keeps_position_and_shows_play_badge() {
        let mut st = playing();
        st.art = Some(5);
        let at = |st: &MediaState| {
            content(PANEL_W_REF, PANEL_H_REF, top(), st, true, None, 0.0)
                .into_iter()
                .find_map(|n| match n {
                    Node::Image { rect, handle, .. } => Some((rect, handle)),
                    _ => None,
                })
        };
        let playing_pos = at(&st).unwrap().0;
        st.playing = false;
        let paused = at(&st).unwrap();
        assert_eq!(paused.0, playing_pos);
        assert_eq!(paused.1, crate::core::scene::ImageHandle(5));
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top(), &st, true, None, 0.0);
        assert!(nodes
            .iter()
            .any(|n| matches!(n, Node::Glyph { name: "play", .. })));
        let art = art_rect(PANEL_W_REF, top());
        let hit = art_at(PANEL_W_REF, top());
        assert_eq!(hit, art);
    }

    #[test]
    fn cover_crossfades_over_the_previous_art() {
        let mut st = playing();
        st.art = Some(5);
        let images = |prev: Option<u64>, t: f32| -> Vec<(f32, crate::core::scene::ImageHandle)> {
            content(PANEL_W_REF, PANEL_H_REF, top(), &st, true, prev, t)
                .into_iter()
                .filter_map(|n| match n {
                    Node::Image {
                        opacity, handle, ..
                    } => Some((opacity, handle)),
                    _ => None,
                })
                .collect()
        };
        let rest = images(None, 0.0);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].0, 1.0);
        let fading = images(Some(3), 0.4);
        assert_eq!(fading.len(), 2, "old cover under, new over");
        assert_eq!(fading[0].1, crate::core::scene::ImageHandle(3));
        assert_eq!(fading[0].0, 1.0);
        assert!((fading[1].0 - 0.4).abs() < 1e-6);
    }

    #[test]
    fn lyric_window_keeps_active_line_near_the_top() {
        let st = with_lines();
        let (first, last) = lyric_window(&st, 2.0).unwrap();
        assert_eq!(
            (first, last),
            (1, 4),
            "active index 2 shows as the second row"
        );
        let mut last_st = with_lines();
        last_st.position = std::time::Duration::from_secs(125);
        let (first, last) = lyric_window(&last_st, 5.0).unwrap();
        assert_eq!((first, last), (2, 5));
    }
}
