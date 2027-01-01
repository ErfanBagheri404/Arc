//! The Media tab: album art, transport, progress — the flagship surface.
//!
//! Pure builder, same contract as the rest of `ui`: `content(fw, fh, state)`
//! returns scene nodes from a `services::media::MediaState`. No Win32, no I/O.
//! The service owns the worker thread and the decoded art handle; this module
//! only arranges what that state describes.
//!
//! Layout mirrors the reference: a 64 px art square at the left, a two-line
//! title/artist block beside it, tabular progress beneath, then the transport
//! glyph row. When nothing is playing the art slot becomes a subtle placeholder.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::services::media::MediaState;
use crate::ui::layout;
use crate::ui::{line_height, measure};

/// Album art edge in logical pixels. The cover is the hero at a fixed size
/// and position in every playback state.
pub const ART: f32 = 128.0;
/// Gap between the art column and the title/artist block beside it.
const ART_GAP: f32 = 16.0;
/// Gap between the left info block and the lyrics column.
const COL_GAP: f32 = 16.0;
/// The info block (art + title/artist + transport) owns the left two thirds;
/// lyrics own the right third.
const INFO_SHARE: f32 = 2.0 / 3.0;
/// Tight leading between the info block's rows.
const ROW_GAP: f32 = 4.0;
/// Gap between the progress row and the transport buttons.
const STACK_LEAD: f32 = 10.0;
/// Play/pause glyph size.
const TRANSPORT: f32 = 22.0;
/// Gap between transport buttons. NotchStar spaces its three transport glyphs
/// 85–86 px apart on a 1022 px panel (≈0.084 of panel width); at Arc's 640 that
/// is a 53 px pitch, so the gap is 53 − 22 = 31.
const TRANSPORT_GAP: f32 = 31.0;
/// Radius used for the progress track.
const BAR_RADIUS: f32 = 3.0;
/// Gap between the clock row and the full-width progress bar beneath it.
const CLOCK_BAR_GAP: f32 = 6.0;
/// Dim colour for disabled transport buttons (shuffle/repeat).
const DIM: Rgba = Rgba {
    r: 0.42,
    g: 0.42,
    b: 0.46,
    a: 1.0,
};

/// Default album-art accent, used until the cover decodes.
const FALLBACK_ACCENT: Rgba = Rgba::rgb(0.8, 0.2, 0.3);

/// Format a `Duration` as `m:ss` or `h:mm:ss` when it exceeds an hour.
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

/// The media content block, laid out under `top` (the tab strip's bottom).
pub fn content(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    accent_progress: bool,
    art_prev: Option<u64>,
    art_t: f32,
) -> Vec<Node> {
    if !state.has_session() {
        return empty(fw, fh);
    }
    let y0 = body_top(fh, top);

    let accent = state.accent.unwrap_or(FALLBACK_ACCENT);
    let mut out = Vec::new();

    // 1. Album art: the left hero, fixed at `ART` and centred in the band so
    //    play/pause never resizes or shifts it. When the handle is `None` the
    //    renderer draws a placeholder fill, so the square is always present
    //    and the layout never jumps. A track swap crossfades: the outgoing
    //    cover stays full-strength underneath while the incoming one dissolves
    //    in over it, so the blend never dips to the background.
    let art_side = ART;
    let band_bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    let art_y = top + ((band_bottom - top - art_side).max(0.0) * 0.5);
    let art = Rect::new(crate::ui::PANEL_PAD, art_y, art_side, art_side);
    let art_out = put(fw, fh, art);
    let fading = art_prev.filter(|&p| Some(p) != state.art);

    // The dynamic background for the open media notch is the blurred cover plus
    // the accent gradient painted in `build`, under every element.

    // Always painted under the cover. With no thumbnail it is the whole tile;
    // with one, the image covers it.
    let shade = Rgba::rgba(
        0.10 + accent.r * 0.20,
        0.10 + accent.g * 0.20,
        0.12 + accent.b * 0.20,
        1.0,
    );
    out.push(Node::GradientFill {
        rect: art_out,
        radii: CornerRadii::uniform(10.0),
        angle: 315.0,
        colors: vec![shade, Rgba::rgba(0.10, 0.10, 0.12, 1.0)],
    });
    let note = art_side * 0.34;
    out.push(Node::Glyph {
        rect: Rect::new(
            art_out.x + (art_out.w - note) * 0.5,
            art_out.y + (art_out.h - note) * 0.5,
            note,
            note,
        ),
        name: "note",
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.45),
    });

    if let Some(prev) = fading {
        out.push(Node::Image {
            opacity: 1.0,
            blur: 0.0,
            cover: true,
            src: None,
            rect: art_out,
            handle: crate::core::scene::ImageHandle(prev),
            radii: CornerRadii::uniform(10.0),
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
            src: None,
            rect: art_out,
            handle: crate::core::scene::ImageHandle(handle),
            radii: CornerRadii::uniform(10.0),
        });
    }

    // 2. Title / artist block to the right of the art. When the track has
    //    lyrics the block shares the row with the right-hand lyric column;
    //    without lyrics it fills that space so no dead area is left open.
    // `has_lyrics` is derived from the track state inside every geometry
    // helper, so drawing and hit-testing can never disagree.
    let col = info_col(fw, &state);
    let tx = col.x;
    let ty = y0;
    let tw = col.w;

    let title_style = TextStyle::title();
    let title_h = line_height(&title_style);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(tx, ty, tw, title_h)),
        // Silent cut to the column: the app's only sanctioned truncation spot
        // (media title), and it must not draw "…".
        text: crate::ui::fit_one_line(&state.title, &title_style, tw),
        style: title_style,
    });

    // The reference's artist line is grey, not accent-tinted: a red/pink
    // subtitle read as an error state, and the accent is already carried by the
    // progress fill. Accent belongs to ONE element per surface.
    let sub_style = TextStyle {
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.62),
        ..TextStyle::subtitle(accent)
    };
    let sy = ty + title_h + ROW_GAP;
    let sub_h = line_height(&sub_style);
    // The artist stays under the title even when lyrics exist: the lyric
    // column is separate now, so hiding the artist would leave the left side
    // incomplete.
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(tx, sy, tw, sub_h)),
        text: crate::ui::fit_one_line(&state.artist, &sub_style, tw),
        style: sub_style.clone(),
    });

    // Lyrics are drawn by `lyrics` in the right-hand column, on top of this
    // block.

    // 3. Progress: elapsed and remaining clocks on their own row, then a
    //    full-column-width bar underneath. Both derive from `progress_row` so
    //    drawing and hit-testing read the same rects.
    let (elapsed_r, bar_r, remain_slot) = progress_row(fw, y0, &state);
    let clock_style = TextStyle::numeric(11.0);
    let progress = state.progress().unwrap_or(0.0);
    let pos = fmt(state.position);
    let total_secs = state.duration.map(|d| d.as_secs() as f32).unwrap_or(0.0);
    let remain = fmt_total(total_secs, state.duration);

    if elapsed_r.w > 0.0 {
        out.push(Node::Text {
            rect: put(fw, fh, elapsed_r),
            text: pos,
            style: clock_style.clone(),
        });
    }
    // Hug the right padding: the SLOT is fixed (so the bar never shifts), and
    // the label is right-aligned INSIDE it. Sizing the box from `measure()` was
    // the bug: the UI measures with an approximation while DirectWrite advances
    // the real glyphs, so a label measured a hair too narrow got trimmed to
    // `−3:....`. The slot is always wider than the string, and a trailing
    // alignment keeps the digits flush to the padding whatever they measure.
    // Mid-opening the column can be narrower than both slots; the remaining
    // clock is dropped until it fits so the two labels never draw over each
    // other.
    if remain_slot.w > 0.0 {
        out.push(Node::Text {
            rect: put(fw, fh, remain_slot),
            text: remain,
            style: TextStyle {
                align: Align::End,
                ..clock_style
            },
        });
    }

    out.push(Node::Bar {
        rect: put(fw, fh, bar_r),
        progress,
        // NotchStar's bar is monochrome: #4A4A4E track with a WHITE fill. The
        // Spotify skin (opt-in) tints the fill with the album-art accent, which
        // has no place on the progress bar otherwise.
        track: Rgba::rgba(0.29, 0.29, 0.31, 1.0),
        fill: if accent_progress { accent } else { Rgba::WHITE },
        radii: CornerRadii::uniform(BAR_RADIUS),
    });

    // 4. Transport glyph row, drawn from the same rects the click handler uses.
    for (rect, cmd) in transport(fw, fh, top, &state) {
        let name = match cmd {
            crate::services::media::Command::Previous => "prev",
            crate::services::media::Command::Next => "next",
            crate::services::media::Command::PlayPause => {
                if state.playing {
                    "pause"
                } else {
                    "play"
                }
            }
            crate::services::media::Command::Seek(_) => "seek",
        };
        out.push(Node::Glyph {
            rect: put(fw, fh, rect),
            name,
            color: Rgba::WHITE,
        });
    }

    out
}

/// Lyric rows shown around the focus line in the settled state: the active
/// line plus three either side.
const LYRIC_ROWS: usize = 7;
/// Vertical pitch between lyric centres.
const LYRIC_PITCH: f32 = 19.0;
/// Line size at the centre (active) and at rest (past/upcoming).
const LYRIC_SIZE_ACTIVE: f32 = 12.3;
const LYRIC_SIZE_REST: f32 = 10.8;
/// Alpha at the centre and at rest. Active is near-white, neighbours recede.
const LYRIC_ALPHA_ACTIVE: f32 = 0.96;
const LYRIC_ALPHA_REST: f32 = 0.30;
/// Delay between successive upcoming lines entering, and one line's reveal.
const LYRIC_ENTER_STAGGER: f32 = 0.08;
const LYRIC_ENTER_SECS: f32 = 0.32;
/// How long the staggered entrance runs after the active line changes. The
/// app keeps the frame loop awake for this long and no longer.
pub const LYRIC_ENTER_WINDOW: f32 = 0.78;
/// Exponential time constants for the list scroll and the hover pill.
pub const LYRIC_SCROLL_TAU: f32 = 0.16;
pub const LYRIC_HOVER_TAU: f32 = 0.10;

/// The lyric column's vertical centre: the middle of the band between the tab
/// strip and the footer. The active line always sits here.
fn lyric_center_y(fh: f32, top: f32) -> f32 {
    let bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(top);
    top + (bottom - top) * 0.5
}

/// Visible lyric index range around a continuous focus. At rest this is
/// `focus ± 3`; mid-scroll one extra row on the leading edge keeps the next
/// line ready before it reaches the fade band.
fn lyric_window(focus: f32, n: usize) -> Option<(usize, usize)> {
    if n == 0 || !focus.is_finite() {
        return None;
    }
    let half = (LYRIC_ROWS / 2) as f32;
    let first = (focus.floor() - half).max(0.0) as usize;
    let last = (focus.ceil() + half).min(n as f32 - 1.0).max(0.0) as usize;
    (first <= last).then_some((first, last))
}

/// Lyric under the cursor. Rows are laid out by continuous centre distance,
/// the same function `lyrics` draws from, so a click and a hover always name
/// the line the pointer is actually over.
pub fn lyric_at(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    focus: f32,
    x: f32,
    y: f32,
) -> Option<usize> {
    let col = lyric_col(fw);
    if x < col.x || x > col.x + col.w {
        return None;
    }
    let raw = focus + (y - lyric_center_y(fh, top)) / LYRIC_PITCH;
    let nearest = raw.round();
    if (raw - nearest).abs() > 0.5 || nearest < 0.0 {
        return None;
    }
    let idx = nearest as usize;
    let (first, last) = lyric_window(focus, state.lyrics.len())?;
    (first..=last).contains(&idx).then_some(idx)
}

/// Synced lyrics: the right third of the panel, the line in effect centred,
/// its neighbours receding in size and alpha. The list follows `focus` (eased
/// by the app) instead of snapping, upcoming lines stagger in after an active
/// change, and the hovered row's pill expands under the pointer. Drawn on top
/// of `content` so the info block stays unchanged.
pub fn lyrics(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
    hover: Option<usize>,
    hover_t: f32,
    focus: f32,
    age: f32,
) -> Vec<Node> {
    let Some((first, last)) = lyric_window(focus, state.lyrics.len()) else {
        return Vec::new();
    };
    let col = lyric_col(fw);
    let center_y = lyric_center_y(fh, top);
    let cur = state.current_lyric();
    let hover_t = hover_t.clamp(0.0, 1.0);
    let mut pills = Vec::new();
    let mut texts = Vec::new();
    for i in first..=last {
        let Some(line) = state.lyrics.get(i) else {
            continue;
        };
        let d = i as f32 - focus;
        let dist = d.abs();
        // Proximity to the centre drives size and ink: 1 at the active line,
        // 0 one row away and beyond.
        let prox = (1.0 - dist).clamp(0.0, 1.0);
        let prox = prox * prox * (3.0 - 2.0 * prox);
        let mut size = LYRIC_SIZE_REST + (LYRIC_SIZE_ACTIVE - LYRIC_SIZE_REST) * prox;
        let mut alpha = LYRIC_ALPHA_REST + (LYRIC_ALPHA_ACTIVE - LYRIC_ALPHA_REST) * prox;
        let mut row_y = center_y + d * LYRIC_PITCH;

        // Fade the outermost rows so an extra leading row never pops in or out
        // at the column's top/bottom edge.
        let edge = ((3.9 - dist) / 0.9).clamp(0.0, 1.0);
        alpha *= edge;

        // Upcoming lines enter one by one after the active line changes. Past
        // lines stay put; the active line is already fully lit.
        if let Some(c) = cur {
            if i > c {
                let ahead = (i - c) as f32;
                let delay = (ahead - 1.0) * LYRIC_ENTER_STAGGER;
                let reveal =
                    crate::ui::layout::ease(((age - delay) / LYRIC_ENTER_SECS).clamp(0.0, 1.0));
                alpha *= 0.15 + 0.85 * reveal;
                row_y += (1.0 - reveal) * 8.0;
                size = 10.0 + (size - 10.0) * (0.55 + 0.45 * reveal);
            }
        }

        let hovered = hover == Some(i) && hover_t > 0.0;
        if hovered {
            let t = crate::ui::layout::ease(hover_t);
            alpha += (0.99 - alpha) * 0.70 * t;
            size += 0.3 * t;
            let max_w = col.w.max(0.0);
            let w = max_w * (0.72 + 0.28 * t);
            let h = 17.0 + 5.0 * t;
            let cx = col.x + col.w * 0.5;
            pills.push(Node::RoundRect {
                rect: put(fw, fh, Rect::new(cx - w * 0.5, row_y - h * 0.5, w, h)),
                radii: CornerRadii::uniform(8.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.10 * t),
            });
        }

        let style = TextStyle {
            size,
            color: Rgba::rgba(1.0, 1.0, 1.0, alpha.clamp(0.0, 1.0)),
            align: Align::Center,
            ..Default::default()
        };
        if style.color.a < 0.004 {
            continue;
        }
        let h = line_height(&style);
        let text_w = col.w.max(0.0);
        let rect = Rect::new(col.x, row_y - h * 0.5, text_w, h);
        texts.push(Node::Text {
            rect: put(fw, fh, rect),
            text: crate::ui::fit_one_line(&line.text, &style, text_w),
            style,
        });
    }
    // Pills first: a hover pill is taller than the pitch, so drawing it after
    // an adjacent line's glyphs would wash them out.
    pills.extend(texts);
    pills
}

/// The info block's real stack: title, subtitle, clock row, full-width
/// progress bar, transport. Fixed height whether or not the track has lyrics,
/// so the seek bar and buttons never move between tracks (hit-testing reads
/// only the frame).
fn body_h() -> f32 {
    let title_h = line_height(&TextStyle::title());
    let sub_h = line_height(&TextStyle::subtitle(Rgba::WHITE));
    let clock_h = line_height(&TextStyle::numeric(11.0)).max(4.0);
    title_h
        + ROW_GAP
        + sub_h
        + ROW_GAP
        + STACK_LEAD
        + clock_h
        + CLOCK_BAR_GAP
        + 4.0
        + STACK_LEAD
        + TRANSPORT
}

/// True when the track owns (or is about to own) the right-hand lyric column:
/// synced lines are present, or the background lookup has not finished yet.
/// Keeping the column reserved while pending stops a track that does have
/// lyrics from flashing the full-width layout before its lines arrive.
fn reserves_lyric_column(state: &MediaState) -> bool {
    !state.lyrics.is_empty() || state.lyrics_pending
}

/// The info block's text column: from just right of the art to either the end
/// of the left two thirds (when a lyric column is reserved) or the panel's
/// right padding (when there are no lyrics to make room for). `y`/`h` unused.
fn info_col(fw: f32, state: &MediaState) -> Rect {
    let x = crate::ui::PANEL_PAD + ART + ART_GAP;
    let end = if reserves_lyric_column(state) {
        let inner = (fw - crate::ui::PANEL_PAD * 2.0).max(0.0);
        let left_w = ((inner - COL_GAP).max(0.0) * INFO_SHARE).max(0.0);
        (crate::ui::PANEL_PAD + left_w).min(fw)
    } else {
        (fw - crate::ui::PANEL_PAD).max(0.0)
    };
    Rect::new(x, 0.0, (end - x).max(0.0), 0.0)
}

/// The lyrics column: the right third, with the gap carved out of the inner
/// width. `y`/`h` are unused.
fn lyric_col(fw: f32) -> Rect {
    let inner = (fw - crate::ui::PANEL_PAD * 2.0).max(0.0);
    let avail = (inner - COL_GAP).max(0.0);
    let w = (avail - avail * INFO_SHARE).max(0.0);
    let x = fw - crate::ui::PANEL_PAD - w;
    Rect::new(x, 0.0, w, 0.0)
}

/// Top of the media block: the tab strip's bottom, with the block centred in
/// the band between it and the footer. Shared by drawing and hit-testing.
///
/// The block is also clamped to the footer band: when the band is shorter than
/// the block (a short frame mid-morph), centring alone would let the transport
/// row run off the panel's bottom edge, so the block hugs the top instead.
fn body_top(fh: f32, top: f32) -> f32 {
    let band_bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    let body_h = body_h();
    let centred = top + ((band_bottom - top - body_h).max(0.0) * 0.5);
    centred.min((band_bottom - body_h).max(top))
}

/// Widest clock the row can ever show (`−10:00:00`). Reserving this instead of
/// measuring the live string keeps the bar's x/width — and therefore the seek
/// hit-test — identical on every tick, and sizes the slot with U+2212 MINUS,
/// which is wider than the ASCII hyphen a guessed literal would use (that
/// clipped the label to `-4...`).
const CLOCK_SLOT_REF: &str = "−10:00:00";

/// Progress geometry: elapsed clock (left) and remaining clock (right) on
/// their own row, then a full-column-width bar beneath them. Shared by drawing
/// (`content`) and the seek hit-test (`bar_rect`), so the clickable bar is the
/// drawn bar. Geometry depends on the panel dimensions and whether a lyric
/// column is reserved, never on the live clock strings or track time.
fn progress_row(fw: f32, y0: f32, state: &MediaState) -> (Rect, Rect, Rect) {
    let clock_style = TextStyle::numeric(11.0);
    let clock_h = line_height(&clock_style);
    let slot = measure(CLOCK_SLOT_REF, &clock_style);
    let col = info_col(fw, state);
    let y = y0
        + line_height(&TextStyle::title())
        + ROW_GAP
        + line_height(&TextStyle::subtitle(Rgba::WHITE))
        + ROW_GAP
        + STACK_LEAD;
    // While the panel is still opening the column can be narrower than two
    // reserved clock slots. Clamp the slots to the column and keep a gap
    // between them so the labels never overlap; `content` skips a zero-width
    // slot entirely.
    let clock_gap = 4.0;
    let elapsed_w = slot.min(col.w.max(0.0));
    let elapsed = Rect::new(col.x, y, elapsed_w, clock_h);
    let remain_w = slot.min((col.w - elapsed_w - clock_gap).max(0.0));
    let remain = Rect::new(col.x + col.w - remain_w, y, remain_w, clock_h);
    let bar = Rect::new(col.x, y + clock_h + CLOCK_BAR_GAP, col.w.max(0.0), 4.0);
    (elapsed, bar, remain)
}

/// Panel-space rect of the progress bar, the one clickable seek target.
/// Delegates to `progress_row`, so the clickable bar IS the drawn bar: the
/// geometry never reads the live clock strings, so it cannot shift between the
/// frame the user clicked and the frame the seek is applied in.
pub fn bar_rect(fw: f32, fh: f32, top: f32, state: &MediaState) -> Rect {
    let y0 = body_top(fh, top);
    progress_row(fw, y0, &state).1
}

/// Panel-space rect of the cover art, used by hit-testing (the art is the
/// play/pause target in the compact layout). Mirrors the rect `content` draws
/// at the reference panel height.
pub fn art_at(fw: f32, top: f32) -> Rect {
    let _ = fw;
    let band_bottom = (crate::ui::layout::PANEL_H_REF - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    let art_y = top + ((band_bottom - top - ART).max(0.0) * 0.5);
    Rect::new(crate::ui::PANEL_PAD, art_y, ART, ART)
}

/// Panel-space rectangles of the transport buttons, in layout order.
///
/// Shared by drawing and hit-testing so a click never lands on a different
/// button than the one that was drawn — the same rule `tab_boxes` follows.
pub fn transport(
    fw: f32,
    fh: f32,
    top: f32,
    state: &MediaState,
) -> Vec<(Rect, crate::services::media::Command)> {
    use crate::services::media::Command;
    // Below the progress bar, inside the info block so the buttons sit under
    // the title rather than under the cover.
    let controls_y = progress_row(fw, body_top(fh, top), state).1.max_y() + STACK_LEAD;
    let cmds = [Command::Previous, Command::PlayPause, Command::Next];
    let n = cmds.len() as f32;
    let total_w = n * TRANSPORT + (n - 1.0) * TRANSPORT_GAP;
    let col = info_col(fw, state);
    let x0 = col.x + (col.w - total_w).max(0.0) / 2.0;
    cmds.iter()
        .enumerate()
        .map(|(i, cmd)| {
            let x = x0 + i as f32 * (TRANSPORT + TRANSPORT_GAP);
            (Rect::new(x, controls_y, TRANSPORT, TRANSPORT), *cmd)
        })
        .collect()
}

/// Helper: remaining-total label. The reference shows `−3:43` for the total.
fn fmt_total(total_secs: f32, dur: Option<std::time::Duration>) -> String {
    match dur {
        Some(d) => format!("−{}", fmt(d)),
        None => format!("{:.0}", total_secs),
    }
}

/// Empty state: a dimmed placeholder line telling the user nothing is playing.
fn empty(fw: f32, fh: f32) -> Vec<Node> {
    let style = TextStyle {
        mono: false,
        size: 14.0,
        weight: Weight::Regular,
        color: DIM,
        tabular: false,
        align: Align::Center,
    };
    let msg = "Nothing playing";
    let h = line_height(&style);
    // Full padded width, not `measure()`: the UI's measure is an approximation
    // and DirectWrite advances real glyphs, so a box cut to the measured width
    // trimmed the label to "Nothing playi…". Centred text in a generous box is
    // always safe, and the string is far shorter than the panel.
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

    fn playing() -> MediaState {
        MediaState {
            title: "Dorcci - Ghatle Amd [Piano Version] (Slowed + Reverb)".into(),
            artist: "Slowed Vibe | Slowed + Reverb Music | Rap | Remix".into(),
            source: "Spotify.exe".into(),
            playing: true,
            position: std::time::Duration::from_secs(70),
            duration: Some(std::time::Duration::from_secs(223)),
            ..Default::default()
        }
    }

    /// The media column never overlaps and never escapes the frame: title ->
    /// subtitle, then a clock row (elapsed left, remaining right), a
    /// full-column-width progress bar beneath it, then transport.
    #[test]
    fn media_column_rows_do_not_touch() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let st = playing();
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0);
        // Long title/artist lines are silently cut to the column. Match the
        // longest drawn prefix of the expected string instead of requiring
        // the whole line.
        let text = |want: &str| {
            let mut best: Option<(Rect, usize)> = None;
            for n in &nodes {
                if let Node::Text { rect, text, .. } = n {
                    if !text.is_empty()
                        && want.starts_with(text.as_str())
                        && best.map_or(true, |(_, len)| text.len() > len)
                    {
                        best = Some((*rect, text.len()));
                    }
                }
            }
            best.map(|(r, _)| r)
                .unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let title = text(&st.title);
        let sub = text(&st.artist);
        let elapsed = text("1:10");
        let remain = text("−3:43");
        // Title above subtitle with breathing room (glyph ink overflows the
        // line box, so this is gap between boxes, not between ink).
        assert!(sub.y - (title.y + title.h) >= 4.0, "subtitle crowds title");
        // Clocks share their own row below the subtitle: elapsed hugs the left
        // edge, remaining hugs the right edge of the info column.
        assert!(
            (elapsed.y - remain.y).abs() < 1e-3,
            "clocks off-row: {} vs {}",
            elapsed.y,
            remain.y
        );
        assert!(
            elapsed.y - (sub.y + sub.h) >= 0.0,
            "clock row overlaps subtitle: {} < {}",
            elapsed.y,
            sub.y + sub.h
        );
        let col = info_col(PANEL_W_REF, &st);
        assert!(
            (elapsed.x - col.x).abs() < 1e-3,
            "elapsed not flush left: {elapsed:?}"
        );
        assert!(
            ((remain.x + remain.w) - (col.x + col.w)).abs() < 1e-3,
            "remaining not flush right: {remain:?}"
        );
        assert!(
            elapsed.x + elapsed.w <= remain.x + 1e-3,
            "clocks overlap each other: {elapsed:?} vs {remain:?}"
        );
        // Full-width bar sits beneath the clocks, spanning the info column.
        let bar = crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top, &st);
        let clocks_bottom = elapsed.max_y().max(remain.max_y());
        assert!(
            bar.y >= clocks_bottom,
            "bar overlaps clock row: {bar:?} above {clocks_bottom}"
        );
        assert!(
            (bar.x - col.x).abs() < 1e-3 && (bar.x + bar.w - (col.x + col.w)).abs() < 1e-3,
            "bar is not full column width: {bar:?} vs {col:?}"
        );
        // Transport below the progress bar.
        for (r, _) in crate::ui::media::transport(PANEL_W_REF, PANEL_H_REF, top, &st) {
            assert!(r.y >= bar.y + bar.h, "transport overlaps bar: {r:?}");
        }
        // Whole column inside the frame with footer clearance.
        let bottom = crate::ui::media::transport(PANEL_W_REF, PANEL_H_REF, top, &st)
            .iter()
            .map(|(r, _)| r.y + r.h)
            .fold(0.0f32, f32::max);
        assert!(
            bottom + crate::ui::FOOTER_BOTTOM_PAD <= PANEL_H_REF + 0.5,
            "column escapes panel: {bottom}"
        );
    }

    /// Every media node must sit inside the panel's padded box.
    #[test]
    fn media_nodes_respect_panel_padding() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let pad = crate::ui::PANEL_PAD;
        for n in content(
            PANEL_W_REF,
            PANEL_H_REF,
            top,
            &playing(),
            false,
            None,
            0.0,
        ) {
            let r = n.rect();
            assert!(r.x >= pad - 0.5, "node escapes left pad: {r:?}");
            assert!(
                r.x + r.w <= PANEL_W_REF - pad + 0.5,
                "node escapes right pad: {r:?}"
            );
        }
    }

    #[test]
    fn media_transport_row_fits_inside_the_panel() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let nodes = content(
            PANEL_W_REF,
            PANEL_H_REF,
            top,
            &playing(),
            false,
            None,
            0.0,
        );
        let max_y = nodes
            .iter()
            .map(|n| n.rect().max_y())
            .fold(0.0f32, f32::max);
        let footer_top = PANEL_H_REF - crate::ui::FOOTER_BOTTOM_PAD;
        assert!(
            max_y <= footer_top + 0.5,
            "media content overflows the footer band: max_y={max_y} footer_top={footer_top}"
        );
    }

    /// Without lyrics the info block takes over the lyric column's width so
    /// the row has no dead right third: title, artist, clocks, progress bar and
    /// transport all widen, while the cover stays exactly the same square.
    #[test]
    fn no_lyrics_fills_the_lyric_column_without_resizing_the_cover() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut plain = playing();
        plain.art = Some(7);
        let mut sung = plain.clone();
        sung.lyrics = crate::services::media::parse_lrc(
            "[00:10.00] first line\n[00:30.00] second line\n[01:00.00] third line",
        );
        let plain_nodes = content(PANEL_W_REF, PANEL_H_REF, top, &plain, false, None, 0.0);
        let sung_nodes = content(PANEL_W_REF, PANEL_H_REF, top, &sung, false, None, 0.0);

        let image = |nodes: &[Node]| {
            nodes
                .iter()
                .find_map(|n| match n {
                    Node::Image { rect, .. } => Some(*rect),
                    _ => None,
                })
                .expect("cover missing")
        };
        let expected_cover = crate::ui::media::art_at(PANEL_W_REF, top);
        assert_eq!(
            image(&plain_nodes),
            expected_cover,
            "no-lyrics cover must stay the full ART square at the fixed art position"
        );
        assert_eq!(
            image(&sung_nodes),
            expected_cover,
            "cover must not move or resize when lyrics appear"
        );
        assert_eq!(expected_cover.w, ART);
        assert_eq!(expected_cover.h, ART);
        assert_eq!(expected_cover.x, crate::ui::PANEL_PAD);

        let text = |nodes: &[Node], want: &str| -> (Rect, String, TextStyle) {
            let mut best: Option<(Rect, String, TextStyle)> = None;
            for n in nodes {
                if let Node::Text {
                    rect, text, style, ..
                } = n
                {
                    if !text.is_empty()
                        && want.starts_with(text.as_str())
                        && best
                            .as_ref()
                            .map_or(true, |(_, prev, _)| text.len() > prev.len())
                    {
                        best = Some((*rect, text.clone(), style.clone()));
                    }
                }
            }
            best.unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let bar = |nodes: &[Node]| {
            nodes
                .iter()
                .find_map(|n| match n {
                    Node::Bar { rect, .. } => Some(*rect),
                    _ => None,
                })
                .expect("bar missing")
        };

        let plain_col = info_col(PANEL_W_REF, &plain);
        let sung_col = info_col(PANEL_W_REF, &sung);
        assert!((plain_col.x - (crate::ui::PANEL_PAD + ART + ART_GAP)).abs() < 1e-3);
        assert!(
            ((plain_col.x + plain_col.w) - (PANEL_W_REF - crate::ui::PANEL_PAD)).abs() < 1e-3,
            "no-lyrics column should end at the right padding: {plain_col:?}"
        );
        assert!(
            plain_col.w > sung_col.w + 100.0,
            "no-lyrics column should reclaim the lyric third: {:?} vs {:?}",
            plain_col,
            sung_col
        );

        let (title, title_text, title_style) = text(&plain_nodes, &plain.title);
        let (artist, artist_text, artist_style) = text(&plain_nodes, &plain.artist);
        let (elapsed, elapsed_text, _) = text(&plain_nodes, "1:10");
        let (remain, remain_text, remain_style) = text(&plain_nodes, "−3:43");
        let plain_bar = bar(&plain_nodes);
        assert!((title.w - plain_col.w).abs() < 1e-3, "title not full width");
        assert!(
            (artist.w - plain_col.w).abs() < 1e-3,
            "artist not full width"
        );
        // The drawn strings themselves must be fitted to the widened column,
        // not merely placed inside a wider box.
        assert_eq!(
            title_text,
            crate::ui::fit_one_line(&plain.title, &title_style, plain_col.w)
        );
        assert_eq!(
            artist_text,
            crate::ui::fit_one_line(&plain.artist, &artist_style, plain_col.w)
        );
        let narrow_title = crate::ui::fit_one_line(&plain.title, &title_style, sung_col.w);
        let narrow_artist = crate::ui::fit_one_line(&plain.artist, &artist_style, sung_col.w);
        assert!(
            title_text.len() > narrow_title.len(),
            "title should reveal more text in the wide column: {title_text:?} vs {narrow_title:?}"
        );
        assert!(
            artist_text.len() > narrow_artist.len(),
            "artist should reveal more text in the wide column: {artist_text:?} vs {narrow_artist:?}"
        );
        assert_eq!(elapsed_text, "1:10");
        assert_eq!(remain_text, "−3:43");
        assert_eq!(
            remain_style.align,
            Align::End,
            "remaining clock must be right-aligned inside its slot"
        );
        assert!((plain_bar.x - plain_col.x).abs() < 1e-3);
        assert!((plain_bar.x + plain_bar.w - (plain_col.x + plain_col.w)).abs() < 1e-3);
        assert!((remain.x + remain.w - (plain_col.x + plain_col.w)).abs() < 1e-3);
        assert!(
            elapsed.x + elapsed.w < remain.x,
            "clocks collide in the wide column"
        );
        // The geometry helpers agree with what was drawn.
        assert_eq!(
            crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top, &plain),
            plain_bar
        );
        let plain_transport = transport(PANEL_W_REF, PANEL_H_REF, top, &plain);
        let glyphs: Vec<Rect> = plain_nodes
            .iter()
            .filter_map(|n| match n {
                Node::Glyph { rect, name, .. }
                    if matches!(*name, "prev" | "pause" | "play" | "next") =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            glyphs,
            plain_transport.iter().map(|(r, _)| *r).collect::<Vec<_>>()
        );
        let mid = (plain_transport[0].0.x
            + plain_transport.last().unwrap().0.x
            + plain_transport.last().unwrap().0.w)
            * 0.5;
        assert!(
            (mid - (plain_col.x + plain_col.w * 0.5)).abs() < 0.01,
            "transport should be centred in the full-width column: {mid} vs {:?}",
            plain_col
        );

        // While the background lyrics lookup is still pending, the lyric
        // column stays reserved: the layout must not flash full-width and jump
        // back when synced lines arrive.
        let mut pending = plain.clone();
        pending.lyrics_pending = true;
        let pending_col = info_col(PANEL_W_REF, &pending);
        assert_eq!(
            pending_col, sung_col,
            "a pending lyrics lookup should reserve the lyric column"
        );
        let pending_nodes = content(PANEL_W_REF, PANEL_H_REF, top, &pending, false, None, 0.0);
        assert!((text(&pending_nodes, &pending.title).0.w - pending_col.w).abs() < 1e-3);
        assert_eq!(bar(&pending_nodes), bar(&sung_nodes));
        assert!(lyrics(PANEL_W_REF, PANEL_H_REF, top, &pending, None, 0.0, 0.0, 0.0).is_empty());

        // With lyrics the narrower two-column geometry from before is intact.
        let sung_bar = bar(&sung_nodes);
        assert!((text(&sung_nodes, &sung.title).0.w - sung_col.w).abs() < 1e-3);
        assert!((sung_bar.x + sung_bar.w - (sung_col.x + sung_col.w)).abs() < 1e-3);
        assert_eq!(
            crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top, &sung),
            sung_bar
        );
        let lyr = lyric_col(PANEL_W_REF);
        assert!(
            (lyr.x - (sung_col.x + sung_col.w + COL_GAP)).abs() < 1e-3,
            "lyric column must start one gap past the narrowed info block: {lyr:?} vs {sung_col:?}"
        );
    }

    /// Opening the panel animates through widths narrower than two reserved
    /// clock slots; the slots must clamp instead of overlapping, and the full
    /// slots must come back once there is room.
    #[test]
    fn progress_clocks_do_not_overlap_at_opening_widths() {
        let st = playing();
        let slot = measure(CLOCK_SLOT_REF, &TextStyle::numeric(11.0));
        let mut saw_elapsed = false;
        let mut saw_remain = false;
        for px in 150..=700 {
            let fw = px as f32;
            let (elapsed, bar, remain) = progress_row(fw, 100.0, &st);
            assert!(
                elapsed.x + elapsed.w <= remain.x + 1e-3,
                "clock slots overlap at fw={fw}: {elapsed:?} vs {remain:?}"
            );
            assert!(elapsed.w <= slot + 1e-3 && remain.w <= slot + 1e-3);
            assert!(remain.w >= 0.0 && bar.w >= 0.0);
            if (elapsed.w - slot).abs() < 1e-3 {
                saw_elapsed = true;
            }
            if (remain.w - slot).abs() < 1e-3 {
                saw_remain = true;
            }
        }
        assert!(
            saw_elapsed && saw_remain,
            "full-size clock slots should appear once the column is wide enough"
        );
    }

    /// Synced lyrics live in their own right-hand column: the artist stays
    /// under the title on the left, the active line sits centred on the right,
    /// larger and brighter than its neighbours, and both lines are clickable.
    #[test]
    fn lyrics_live_in_the_right_column_and_keep_the_artist() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        st.lyrics = crate::services::media::parse_lrc(
            "[00:10.00] first line\n[00:30.00] second line\n[01:00.00] third line",
        );
        st.position = std::time::Duration::from_secs(20);
        let mut nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0);
        nodes.extend(lyrics(
            PANEL_W_REF,
            PANEL_H_REF,
            top,
            &st,
            None,
            0.0,
            0.0,
            1.0,
        ));
        let text = |want: &str| {
            let mut best: Option<(Rect, TextStyle)> = None;
            let mut best_len = 0;
            for n in &nodes {
                if let Node::Text {
                    rect, text, style, ..
                } = n
                {
                    if !text.is_empty() && want.starts_with(text.as_str()) && text.len() > best_len
                    {
                        best = Some((*rect, style.clone()));
                        best_len = text.len();
                    }
                }
            }
            best.unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let (artist, _) = text(&st.artist);
        let (cur, cur_style) = text("first line");
        let (next, next_style) = text("second line");
        let bar = crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top, &st);
        assert!(
            cur.x > bar.x + bar.w,
            "lyrics should be to the right of the info block: {cur:?} vs {bar:?}"
        );
        assert!(
            artist.x < cur.x,
            "artist should stay in the left column: {artist:?} vs {cur:?}"
        );
        assert!(cur.y < next.y, "lyrics out of order: {cur:?} {next:?}");
        let centre = lyric_center_y(PANEL_H_REF, top);
        assert!(
            ((cur.y + cur.h * 0.5) - centre).abs() < 0.6,
            "active line is not centred: {cur:?} centre={centre}"
        );
        assert!(
            cur_style.size > next_style.size,
            "active line should be larger: {} vs {}",
            cur_style.size,
            next_style.size
        );
        assert!(
            cur_style.color.a > next_style.color.a,
            "active line should be brighter: {} vs {}",
            cur_style.color.a,
            next_style.color.a
        );
        // Every row is a hit target: clicking a line seeks to its timestamp.
        assert_eq!(
            lyric_at(
                PANEL_W_REF,
                PANEL_H_REF,
                top,
                &st,
                0.0,
                cur.x + cur.w * 0.5,
                cur.y + cur.h * 0.5
            ),
            Some(0),
            "active line not clickable"
        );
        assert_eq!(
            lyric_at(
                PANEL_W_REF,
                PANEL_H_REF,
                top,
                &st,
                0.0,
                next.x + next.w * 0.5,
                next.y + next.h * 0.5
            ),
            Some(1),
            "upcoming line not clickable"
        );
        assert_eq!(st.lyrics[0].t_ms, 10_000);
    }

    /// Upcoming lines enter one after another: the nearest one is further
    /// through its reveal than the one after it, and both settle by the end of
    /// the entrance window.
    #[test]
    fn upcoming_lyrics_stagger_in_one_by_one() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        st.lyrics = crate::services::media::parse_lrc(
            "[00:10.00] first line\n[00:30.00] second line\n[01:00.00] third line\n[01:30.00] fourth line",
        );
        st.position = std::time::Duration::from_secs(20);
        let line = |age: f32, want: &str| {
            lyrics(PANEL_W_REF, PANEL_H_REF, top, &st, None, 0.0, 0.0, age)
                .into_iter()
                .find_map(|n| match n {
                    Node::Text {
                        rect, text, style, ..
                    } if text == want => Some((rect, style)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let (second_early, style_second_early) = line(0.10, "second line");
        let (_, style_third_early) = line(0.10, "third line");
        let (_, style_second_late) = line(LYRIC_ENTER_WINDOW, "second line");
        let (second_late, _) = line(LYRIC_ENTER_WINDOW, "second line");
        assert!(
            style_second_early.color.a > style_third_early.color.a,
            "second line should lead the third: {} vs {}",
            style_second_early.color.a,
            style_third_early.color.a
        );
        assert!(
            second_early.y > second_late.y,
            "upcoming line should rise into place: {} -> {}",
            second_early.y,
            second_late.y
        );
        assert!(
            style_second_late.color.a > style_second_early.color.a,
            "upcoming line should fade in: {} -> {}",
            style_second_early.color.a,
            style_second_late.color.a
        );
    }

    /// Every demo line fits the right third whole when it is active: the
    /// narrow column must not crop the words the song is on.
    #[test]
    fn demo_lines_are_not_cropped_when_active() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        let lines = [
            (
                "[00:05.00] City lights are running slow",
                "City lights are running slow",
            ),
            (
                "[00:20.00] Every window's burning low",
                "Every window's burning low",
            ),
            (
                "[00:35.00] I keep the wheel and let it roll",
                "I keep the wheel and let it roll",
            ),
            (
                "[00:50.00] Late night drive, nowhere to go",
                "Late night drive, nowhere to go",
            ),
            ("[01:05.00] Static on the radio", "Static on the radio"),
            (
                "[01:20.00] Counting exits as they go",
                "Counting exits as they go",
            ),
        ];
        let starts = [5u64, 20, 35, 50, 65, 80];
        let lrc: String = lines.iter().map(|(l, _)| *l).collect::<Vec<_>>().join("\n");
        st.lyrics = crate::services::media::parse_lrc(&lrc);
        for (i, (_, want)) in lines.iter().enumerate() {
            st.position = std::time::Duration::from_secs(starts[i] + 1);
            let drawn: Vec<String> = lyrics(
                PANEL_W_REF,
                PANEL_H_REF,
                top,
                &st,
                None,
                0.0,
                i as f32,
                LYRIC_ENTER_WINDOW,
            )
            .into_iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
            assert!(
                drawn.iter().any(|t| t == want),
                "active line {i} cropped: want {want:?}, drawn {drawn:?}"
            );
        }
    }

    /// Hovering a lyric row expands its pill and lifts the text; the expansion
    /// is a pure function of `hover_t`, so the app can ease it without jumps.
    #[test]
    fn lyric_hover_pill_expands_smoothly() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        st.lyrics = crate::services::media::parse_lrc(
            "[00:10.00] first line\n[00:30.00] second line\n[01:00.00] third line",
        );
        st.position = std::time::Duration::from_secs(20);
        let pill = |t: f32| {
            lyrics(PANEL_W_REF, PANEL_H_REF, top, &st, Some(1), t, 0.0, 1.0)
                .into_iter()
                .find_map(|n| match n {
                    Node::RoundRect { rect, fill, .. } => Some((rect, fill)),
                    _ => None,
                })
        };
        let (half, half_fill) = pill(0.5).expect("half-expanded pill");
        let (full, full_fill) = pill(1.0).expect("expanded pill");
        assert!(
            full.w > half.w,
            "pill should grow: {} vs {}",
            half.w,
            full.w
        );
        assert!(
            full_fill.a > half_fill.a,
            "pill should darken in: {} vs {}",
            half_fill.a,
            full_fill.a
        );
        assert!(pill(0.0).is_none(), "collapsed pill should not paint");
    }

    /// The Spotify skin is opt-in: default is NotchStar's monochrome white
    /// fill, the accent only appears when the setting is on.
    #[test]
    fn accent_progress_tints_the_bar_fill_only_when_enabled() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let st = playing();
        let fill = |on: bool| {
            content(PANEL_W_REF, PANEL_H_REF, top, &st, on, None, 0.0)
                .iter()
                .find_map(|n| match n {
                    Node::Bar { fill, .. } => Some(*fill),
                    _ => None,
                })
                .expect("no bar node")
        };
        assert_eq!(fill(false), Rgba::WHITE, "default fill is monochrome");
        assert_eq!(
            fill(true),
            st.accent.unwrap_or(FALLBACK_ACCENT),
            "enabled fill is the album-art accent"
        );
    }

    /// Pausing leaves the cover exactly where it was: no resize, no shift,
    /// and no hidden art. With no thumbnail it still paints the gradient
    /// placeholder instead of an empty image node.
    #[test]
    fn paused_media_keeps_the_cover_fixed() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let cover = |st: &MediaState| {
            content(PANEL_W_REF, PANEL_H_REF, top, st, false, None, 0.0)
                .into_iter()
                .find_map(|n| match n {
                    Node::Image { handle, rect, .. } => Some((handle, rect)),
                    _ => None,
                })
        };
        let mut st = playing();
        st.art = Some(5);
        let playing_rect = cover(&st).expect("playing art drawn").1;
        assert_eq!(playing_rect.w, ART);
        assert_eq!(playing_rect.h, ART);
        st.playing = false;
        let paused = cover(&st).expect("paused art still drawn");
        assert_eq!(paused.0, crate::core::scene::ImageHandle(5));
        assert_eq!(
            paused.1, playing_rect,
            "paused cover does not move or scale"
        );

        st.art = None;
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0);
        assert!(
            !nodes.iter().any(|n| matches!(n, Node::Image { .. })),
            "no thumbnail: no empty image node"
        );
        assert!(
            nodes.iter().any(|n| matches!(n, Node::GradientFill { .. })),
            "placeholder gradient still paints"
        );
    }

    /// A track swap dissolves the new cover in over the old one: the outgoing
    /// art stays full-strength underneath, the incoming one fades with `t`.
    #[test]
    fn cover_crossfades_over_the_previous_art() {
        let mut st = playing();
        st.art = Some(5);
        let images = |prev: Option<u64>, t: f32| -> Vec<(f32, crate::core::scene::ImageHandle)> {
            content(
                PANEL_W_REF,
                PANEL_H_REF,
                crate::ui::HEADER_Y,
                &st,
                false,
                prev,
                t,
            )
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
        assert_eq!(rest.len(), 1, "no fade: one cover");
        assert_eq!(rest[0].0, 1.0);
        let fading = images(Some(3), 0.4);
        assert_eq!(fading.len(), 2, "old cover under, new over");
        assert_eq!(fading[0].1, crate::core::scene::ImageHandle(3));
        assert_eq!(fading[0].0, 1.0, "outgoing cover stays full-strength");
        assert!(
            (fading[1].0 - 0.4).abs() < 1e-6,
            "incoming cover fades with t"
        );
    }
}
