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

/// Album art edge in logical pixels, playing (the spring's 1 end).
pub const ART: f32 = 128.0;
/// Album art edge when paused (the spring's 0 end): still the hero, a little
/// calmer.
pub const ART_MIN: f32 = 104.0;
/// Gap between the art column and the text column.
const ART_GAP: f32 = 16.0;
/// Height of one lyric row in the right column.
const LYRIC_ROW_H: f32 = 15.0;
/// Tight leading between the right column's rows; the two-column layout has
/// less vertical room than the old stacked one.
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
/// Gap between a clock label and the bar on the shared progress row.
const BAR_SIDE_GAP: f32 = 10.0;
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
    cover_t: f32,
) -> Vec<Node> {
    if !state.has_session() {
        return empty(fw, fh);
    }
    let y0 = body_top(fh, top);

    let accent = state.accent.unwrap_or(FALLBACK_ACCENT);
    let mut out = Vec::new();

    // 1. Album art: the left hero, vertically centred in the band and sized by
    //    the playing spring. When the handle is `None` the renderer draws a
    //    placeholder fill, so the square is always present and the layout never
    //    jumps. A track swap crossfades: the outgoing cover stays full-strength
    //    underneath while the incoming one dissolves in over it, so the blend
    //    never dips to the background.
    let art_side = ART_MIN + (ART - ART_MIN) * cover_t.clamp(0.0, 1.0);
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
            rect: art_out,
            handle: crate::core::scene::ImageHandle(handle),
            radii: CornerRadii::uniform(10.0),
        });
    }

    // 2. Title / artist column to the right of the art, stacked from the same
    //    geometry the hit-tests use (`body_top` / `progress_row`).
    let col = right_col(fw);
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
    if state.lyrics.is_empty() {
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(tx, sy, tw, sub_h)),
            text: crate::ui::fit_one_line(&state.artist, &sub_style, tw),
            style: sub_style.clone(),
        });
    }

    // Lyrics are drawn by `lyrics`, on top of this block.

    // 3. Progress on ONE row: elapsed clock, bar, remaining clock. Stacking the
    //    clocks on their own row above a full-width bar needed 124 px of
    //    column and the band between the tab strip and the footer is only 120.
    //    Flanking the bar (Apple Music) fits in 112 and keeps the type sizes.
    let (elapsed_r, bar_r, remain_slot) = progress_row(fw, y0);
    let clock_style = TextStyle::numeric(11.0);
    let progress = state.progress().unwrap_or(0.0);
    let pos = fmt(state.position);
    let total_secs = state.duration.map(|d| d.as_secs() as f32).unwrap_or(0.0);
    let remain = fmt_total(total_secs, state.duration);

    out.push(Node::Text {
        rect: put(fw, fh, elapsed_r),
        text: pos,
        style: clock_style.clone(),
    });
    // Hug the right padding: the SLOT is fixed (so the bar never shifts), and
    // the label is right-aligned INSIDE it. Sizing the box from `measure()` was
    // the bug: the UI measures with an approximation while DirectWrite advances
    // the real glyphs, so a label measured a hair too narrow got trimmed to
    // `−3:....`. The slot is always wider than the string, and a trailing
    // alignment keeps the digits flush to the padding whatever they measure.
    out.push(Node::Text {
        rect: put(fw, fh, remain_slot),
        text: remain,
        style: TextStyle {
            align: Align::End,
            ..clock_style
        },
    });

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
    for (rect, cmd) in transport(fw, fh, top) {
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

/// Visible lyric lines in the scrolling list. Two rows sit under the artist in
/// the right column, between it and the progress row.
const LYRIC_ROWS: usize = 2;

/// Top of the right column's lyric slot.
fn lyric_top(y0: f32) -> f32 {
    y0 + line_height(&TextStyle::title())
        + ROW_GAP
        + line_height(&TextStyle::subtitle(Rgba::WHITE))
        + ROW_GAP
}

/// One rect per visible lyric row, paired with the lyric index. Shared by
/// drawing, hover and click, so all three agree on where a line sits.
fn lyric_rows(fw: f32, fh: f32, top: f32, state: &MediaState) -> Vec<(Rect, usize)> {
    let n = state.lyrics.len();
    if n == 0 {
        return Vec::new();
    }
    let y0 = body_top(fh, top);
    let col = right_col(fw);
    let x = col.x;
    let w = col.w;
    let y = lyric_top(y0);
    let rows = LYRIC_ROWS.min(n).max(1);
    let first = state
        .current_lyric()
        .unwrap_or(0)
        .saturating_sub(rows / 2)
        .min(n - rows);
    (0..rows)
        .map(|i| {
            (
                Rect::new(x, y + i as f32 * LYRIC_ROW_H, w, LYRIC_ROW_H),
                first + i,
            )
        })
        .collect()
}

/// Lyric under the cursor, in the same frame as the drawn rows.
pub fn lyric_at(fw: f32, fh: f32, top: f32, state: &MediaState, x: f32, y: f32) -> Option<usize> {
    lyric_rows(fw, fh, top, state)
        .into_iter()
        .find_map(|(rect, i)| rect.contains(x, y).then_some(i))
}

/// Synced lyrics: a scrolling list in the column beside the art, the line in
/// effect near-white, its neighbours receding. Drawn on top of `content` so
/// the block itself stays unchanged. The row under the cursor lifts and seeks
/// to its timestamp on click (`media_command`).
pub fn lyrics(fw: f32, fh: f32, top: f32, state: &MediaState, hover: Option<usize>) -> Vec<Node> {
    let cur = state.current_lyric();
    let mut out = Vec::new();
    for (rect, i) in lyric_rows(fw, fh, top, state) {
        let Some(line) = state.lyrics.get(i) else {
            continue;
        };
        let active = cur == Some(i);
        if hover == Some(i) {
            out.push(Node::RoundRect {
                rect: put(fw, fh, rect),
                radii: CornerRadii::uniform(6.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.1),
            });
        }
        let style = TextStyle {
            size: 12.0,
            color: Rgba::rgba(1.0, 1.0, 1.0, if active { 0.92 } else { 0.4 }),
            ..Default::default()
        };
        out.push(Node::Text {
            rect: put(fw, fh, rect),
            text: crate::ui::fit_one_line(&line.text, &style, rect.w),
            style,
        });
    }
    out
}

/// The text column's real stack: title, subtitle, lyric slot, progress row,
/// transport. Fixed height even without lyrics so the seek bar and buttons
/// never move between tracks (hit-testing reads only the frame).
fn body_h() -> f32 {
    let title_h = line_height(&TextStyle::title());
    let sub_h = line_height(&TextStyle::subtitle(Rgba::WHITE));
    let clock_h = line_height(&TextStyle::numeric(11.0)).max(4.0);
    title_h
        + ROW_GAP
        + sub_h
        + ROW_GAP
        + LYRIC_ROWS as f32 * LYRIC_ROW_H
        + STACK_LEAD
        + clock_h
        + STACK_LEAD
        + TRANSPORT
}

/// The right column: the panel minus the art column. `y`/`h` are unused.
fn right_col(fw: f32) -> Rect {
    let x = crate::ui::PANEL_PAD + ART + ART_GAP;
    Rect::new(x, 0.0, (fw - x - crate::ui::PANEL_PAD).max(0.0), 0.0)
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

/// One progress ROW: elapsed clock, bar, remaining clock. Shared by drawing
/// (`content`) and the seek hit-test (`bar_rect`), so the clickable bar is
/// the drawn bar. Geometry depends only on `fw`/`y0`, never on the track time.
fn progress_row(fw: f32, y0: f32) -> (Rect, Rect, Rect) {
    let clock_style = TextStyle::numeric(11.0);
    let clock_h = line_height(&clock_style);
    let slot = measure(CLOCK_SLOT_REF, &clock_style);
    let col = right_col(fw);
    let y = y0
        + line_height(&TextStyle::title())
        + ROW_GAP
        + line_height(&TextStyle::subtitle(Rgba::WHITE))
        + ROW_GAP
        + LYRIC_ROWS as f32 * LYRIC_ROW_H
        + STACK_LEAD;
    let bar_x = col.x + slot + BAR_SIDE_GAP;
    let bar_end = col.x + col.w - slot - BAR_SIDE_GAP;
    let bar_w = (bar_end - bar_x).max(0.0);
    // Bar vertically centred on the clock line box.
    let bar_y = y + (clock_h - 4.0).max(0.0) * 0.5;
    let elapsed = Rect::new(col.x, y, slot, clock_h);
    let remain = Rect::new(col.x + col.w - slot, y, slot, clock_h);
    (elapsed, Rect::new(bar_x, bar_y, bar_w, 4.0), remain)
}

/// Panel-space rect of the progress bar, the one clickable seek target.
/// Delegates to `progress_row`, so the clickable bar IS the drawn bar: the
/// geometry never reads the live clock strings, so it cannot shift between the
/// frame the user clicked and the frame the seek is applied in.
pub fn bar_rect(fw: f32, fh: f32, top: f32) -> Rect {
    let y0 = body_top(fh, top);
    progress_row(fw, y0).1
}

/// Panel-space rectangles of the transport buttons, in layout order.
///
/// Shared by drawing and hit-testing so a click never lands on a different
/// button than the one that was drawn — the same rule `tab_boxes` follows.
pub fn transport(fw: f32, fh: f32, top: f32) -> Vec<(Rect, crate::services::media::Command)> {
    use crate::services::media::Command;
    // Below the progress row, inside the right column so the buttons sit under
    // the text rather than under the cover.
    let controls_y = progress_row(fw, body_top(fh, top)).1.max_y() + STACK_LEAD;
    let cmds = [Command::Previous, Command::PlayPause, Command::Next];
    let n = cmds.len() as f32;
    let total_w = n * TRANSPORT + (n - 1.0) * TRANSPORT_GAP;
    let col = right_col(fw);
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
    /// subtitle, then ONE progress row (elapsed clock, bar, remaining clock),
    /// then transport. The two clocks are side-by-side on the same line, so
    /// the check names each role instead of scanning emission order.
    #[test]
    fn media_column_rows_do_not_touch() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let st = playing();
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0, 1.0);
        let text = |want: &str| {
            nodes
                .iter()
                .find_map(|n| match n {
                    Node::Text { rect, text, .. } if text == want => Some(*rect),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let title = text(&st.title);
        let sub = text(&st.artist);
        let elapsed = text("1:10");
        let remain = text("−3:43");
        // Title above subtitle with breathing room (glyph ink overflows the
        // line box, so this is gap between boxes, not between ink).
        assert!(sub.y - (title.y + title.h) >= 4.0, "subtitle crowds title");
        // Clocks on one row below the subtitle.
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
        // Bar between the clocks, on the clock line.
        let bar = crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top);
        assert!(
            bar.x >= elapsed.x + elapsed.w,
            "bar crowds elapsed: {bar:?}"
        );
        assert!(
            bar.x + bar.w <= remain.x + 0.5,
            "bar crowds remaining: {bar:?}"
        );
        assert!(
            (bar.y - elapsed.y).abs() <= (elapsed.h - bar.h).max(0.0) + 0.5,
            "bar off the clock line: {bar:?} vs {elapsed:?}"
        );
        // Transport below the progress row.
        for (r, _) in crate::ui::media::transport(PANEL_W_REF, PANEL_H_REF, top) {
            assert!(r.y >= bar.y + bar.h, "transport overlaps bar: {r:?}");
        }
        // Whole column inside the frame with footer clearance.
        let bottom = crate::ui::media::transport(PANEL_W_REF, PANEL_H_REF, top)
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
            1.0,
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
            1.0,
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

    /// Synced lyrics replace the artist column: the line in effect at the play
    /// position, its dimmed neighbour under it, and no artist line at all.
    #[test]
    fn lyrics_take_the_artist_column_when_the_track_has_them() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        st.lyrics = crate::services::media::parse_lrc(
            "[00:10.00] first line\n[00:30.00] second line\n[01:00.00] third line",
        );
        st.position = std::time::Duration::from_secs(20);
        let mut nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0, 1.0);
        nodes.extend(lyrics(PANEL_W_REF, PANEL_H_REF, top, &st, None));
        let texts: Vec<&str> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            texts.contains(&"first line"),
            "current lyric drawn: {texts:?}"
        );
        assert!(
            texts.contains(&"second line"),
            "next lyric drawn: {texts:?}"
        );
        assert!(
            !texts.contains(&st.artist.as_str()),
            "artist line still drawn beside lyrics"
        );
        let rect = |want: &str| {
            nodes
                .iter()
                .find_map(|n| match n {
                    Node::Text { rect, text, .. } if text == want => Some(*rect),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text node {want:?}"))
        };
        let cur = rect("first line");
        let next = rect("second line");
        assert!(cur.y < next.y, "lyrics out of order: {cur:?} {next:?}");
        assert!(
            next.y < crate::ui::media::bar_rect(PANEL_W_REF, PANEL_H_REF, top).y,
            "lyrics spill onto the progress row: {next:?}"
        );
        // Every row is a hit target: clicking a line seeks to its timestamp.
        assert_eq!(
            lyric_at(
                PANEL_W_REF,
                PANEL_H_REF,
                top,
                &st,
                cur.x + 1.0,
                cur.y + cur.h * 0.5
            ),
            Some(0),
            "first line not clickable"
        );
        assert_eq!(st.lyrics[0].t_ms, 10_000);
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
            content(PANEL_W_REF, PANEL_H_REF, top, &st, on, None, 0.0, 1.0)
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

    /// Pausing settles the cover spring to its small end but never hides the
    /// art: the tile keeps the handle, and with no thumbnail it still paints
    /// the gradient placeholder instead of an empty image node.
    #[test]
    fn paused_media_keeps_the_cover_visible() {
        let top = crate::ui::HEADER_Y
            + line_height(&TextStyle::title())
            + crate::ui::HEADER_GAP
            + crate::ui::TAB_H;
        let mut st = playing();
        st.playing = false;
        st.art = Some(5);
        let images: Vec<_> = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0, 0.0)
            .into_iter()
            .filter_map(|n| match n {
                Node::Image { handle, rect, .. } => Some((handle, rect)),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 1, "paused art still drawn");
        assert_eq!(images[0].0, crate::core::scene::ImageHandle(5));
        assert!(
            images[0].1.w >= ART_MIN,
            "paused cover keeps its floor size"
        );

        st.art = None;
        let nodes = content(PANEL_W_REF, PANEL_H_REF, top, &st, false, None, 0.0, 0.0);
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
                1.0,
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
