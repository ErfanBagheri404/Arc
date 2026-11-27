//! The Usage tab: quota rings + meters on the left, live sessions on the right.
//!
//! Pure builder, same contract as `ui::stats`: `content(fw, fh, top, snap,
//! now)` arranges what `services::usage` parsed. The service owns every file
//! read; this module only draws.
//!
//! The panel body is short (~132 px), so the old 7-column chart — nearly all
//! empty grid — is gone. A ring carries the first window's percentage; two
//! meters carry the 5-hour / 7-day windows; colour is the alert (green →
//! amber → red). The right column watches live sessions. One [`Layout`]
//! drives drawing, so columns and rows can never overlap.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::services::usage::{
    fmt_age, fmt_countdown, fmt_elapsed, Runner, Severity, Snapshot, Status, Window,
};
use crate::ui::layout::fade;
use crate::ui::{line_height, measure, put, FOOTER_BOTTOM_PAD, PANEL_PAD};

/// Unscaled body height the sections are laid out against.
const BODY_NAT: f32 = 122.0;
/// Provider column width, unscaled.
const LEFT_W: f32 = 356.0;
/// Space between the provider and live columns, unscaled.
const GAP: f32 = 16.0;
/// Provider row height and gap, unscaled.
const ROW_H: f32 = 56.0;
const ROW_GAP: f32 = 10.0;
/// Ring diameter and band thickness, unscaled.
const RING: f32 = 46.0;
const RING_T: f32 = 4.0;
/// Live row pitch, unscaled.
const LIVE_ROW: f32 = 30.0;

/// Muted label colour for secondary text.
fn muted() -> Rgba {
    Rgba::rgba(1.0, 1.0, 1.0, 0.5)
}

/// Bar colour for a severity band.
fn bar_color(sev: Severity) -> Rgba {
    match sev {
        Severity::Ok => Rgba::rgb(0.3, 0.85, 0.55),
        Severity::Warn => Rgba::rgb(0.95, 0.75, 0.25),
        Severity::Danger => Rgba::rgb(0.95, 0.3, 0.3),
    }
}

/// Alert text stays legible on the dark panel: reds softened for type.
fn sev_text(sev: Severity) -> Rgba {
    match sev {
        Severity::Danger => Rgba::rgb(1.0, 0.5, 0.5),
        Severity::Warn => Rgba::rgb(1.0, 0.82, 0.4),
        Severity::Ok => muted(),
    }
}

/// Status colour: muted waiting, bright thinking, blue tools, green done,
/// red stalled.
fn status_color(s: &Status) -> Rgba {
    match s {
        Status::Waiting => muted(),
        Status::Thinking | Status::Responding => Rgba::WHITE,
        Status::Tool(_) => Rgba::rgb(0.44, 0.72, 0.98),
        Status::Done => bar_color(Severity::Ok),
        Status::Stalled => bar_color(Severity::Danger),
    }
}

/// Format a token count the way the rows have always read it.
fn fmt_tokens(t: u64) -> String {
    const M: u64 = 1_000_000;
    const K: u64 = 1_000;
    if t >= M {
        format!("{:.1}M", t as f64 / M as f64)
    } else if t >= K {
        format!("{}K", t / K)
    } else {
        t.to_string()
    }
}

/// Rectangles drawn this frame. Kept in one struct so tests can assert the
/// columns and rows never cross.
#[derive(Debug, Clone, PartialEq)]
struct Layout {
    /// Shrink-to-fit scale; `0.0` when the frame has no room at all.
    s: f32,
    left: Rect,
    live: Rect,
    /// Provider rows, in `snapshot.rows()` order.
    rows: Vec<Rect>,
}

fn layout(fw: f32, fh: f32, top: f32, rows: usize) -> Layout {
    let empty = Layout {
        s: 0.0,
        left: Rect::new(0.0, 0.0, 0.0, 0.0),
        live: Rect::new(0.0, 0.0, 0.0, 0.0),
        rows: vec![],
    };
    if fw <= 0.0 || fh <= 0.0 {
        return empty;
    }
    let avail = fh - FOOTER_BOTTOM_PAD - top - PANEL_PAD * 0.5;
    if avail <= 20.0 {
        return empty;
    }
    let s = (avail / BODY_NAT).clamp(0.5, 1.0);
    let w = (fw - PANEL_PAD * 2.0).max(0.0);
    let lw = LEFT_W.min(w - (GAP + 160.0) * s).max(140.0 * s);
    let stack_h = (rows.max(1) as f32 * (ROW_H + ROW_GAP) - ROW_GAP) * s;
    let y = top + PANEL_PAD * 0.5 * s;
    let left = Rect::new(PANEL_PAD, y, lw, stack_h);
    let live = Rect::new(
        left.max_x() + GAP * s,
        y,
        (w - lw - GAP * s).max(0.0),
        // Centring the provider stack moves `y` down, so the live column takes
        // the height left above the footer instead of the whole `avail`.
        (fh - FOOTER_BOTTOM_PAD - y).max(0.0),
    );
    let rows = (0..rows)
        .map(|i| {
            Rect::new(
                left.x,
                left.y + i as f32 * (ROW_H + ROW_GAP) * s,
                left.w,
                ROW_H * s,
            )
        })
        .collect();
    Layout {
        s,
        left,
        live,
        rows,
    }
}

/// One text node in frame-local coordinates.
fn text(out: &mut Vec<Node>, fw: f32, fh: f32, r: Rect, s: String, style: TextStyle) {
    out.push(Node::Text {
        rect: put(fw, fh, r),
        text: s,
        style,
    });
}

/// The two window slots a runner card shows: reported (5 h) first, weekly
/// second. A runner with only weekly data uses the first slot and leaves the
/// second empty.
fn windows(r: &Runner) -> [(&'static str, Option<&Window>); 2] {
    if r.reported.is_some() {
        [("5h", r.reported.as_ref()), ("7d", r.weekly.as_ref())]
    } else {
        [("7d", r.weekly.as_ref()), ("", None)]
    }
}

/// One provider card: ring, identity, two meters, alert colour. `a` scales
/// every colour so a card leaving the scroll fades out like a live row does.
fn draw_runner(
    out: &mut Vec<Node>,
    fw: f32,
    fh: f32,
    rect: Rect,
    r: &Runner,
    now: i64,
    s: f32,
    a: f32,
) {
    if !r.installed {
        let st = TextStyle {
            size: (11.0 * s).max(7.0),
            color: fade(muted(), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(rect.x, rect.y + 14.0 * s, rect.w, line_height(&st)),
            format!("{} not installed", r.name),
            st,
        );
        return;
    }

    let wins = windows(r);
    let primary = wins[0].1;
    let pct = primary.map_or(0.0, |w| w.fraction());
    let sev = primary.map_or(Severity::Ok, |w| w.tone());
    // No reported window: a dim ring, never a green 0% — green reads as
    // "all good", and unknown is not good news.
    let color = primary.map_or_else(muted, |_| bar_color(sev));

    // Ring: quiet track, used arc from twelve o'clock clockwise. The number
    // inside is the used percent, in the alert colour.
    let ring = Rect::new(
        rect.x,
        rect.y + (rect.h - RING * s) * 0.5,
        RING * s,
        RING * s,
    );
    out.push(Node::Arc {
        rect: put(fw, fh, ring),
        progress: pct,
        track: fade(Rgba::rgba(1.0, 1.0, 1.0, 0.1), a),
        fill: fade(color, a),
        thickness: RING_T * s,
    });
    let num_st = TextStyle {
        size: (13.0 * s).max(7.0),
        weight: Weight::Semibold,
        tabular: true,
        align: Align::Center,
        color: fade(color, a),
        ..Default::default()
    };
    let nh = line_height(&num_st);
    text(
        out,
        fw,
        fh,
        Rect::new(ring.x, ring.y + (ring.h - nh) * 0.5, ring.w, nh),
        format!("{:.0}%", pct * 100.0),
        num_st,
    );

    let tx = ring.max_x() + 11.0 * s;
    let tw = (rect.max_x() - tx).max(0.0);
    let name = r.name;
    let name_st = TextStyle {
        size: (12.0 * s).max(7.0),
        weight: Weight::Semibold,
        color: fade(Rgba::WHITE, a),
        ..Default::default()
    };
    text(
        out,
        fw,
        fh,
        Rect::new(tx, rect.y + 1.0 * s, tw, line_height(&name_st)),
        name.into(),
        name_st.clone(),
    );

    // Meta follows the name: token total, or request count where the
    // store carries no token columns, then estimate flag, staleness hint.
    let mut meta = match r.requests {
        Some(n) => format!("{n} requests"),
        None => format!("{} tok", fmt_tokens(r.tokens)),
    };
    if r.estimated {
        meta.push_str(" · est");
    }
    if let Some(last) = r.last_activity {
        let age = now - last;
        if age > 900 {
            meta.push_str(" · ");
            meta.push_str(&fmt_age(age));
        }
    }
    let meta_st = TextStyle {
        size: (9.5 * s).max(7.0),
        color: fade(muted(), a),
        ..Default::default()
    };
    let nx = tx + measure(name, &name_st) + 7.0 * s;
    text(
        out,
        fw,
        fh,
        Rect::new(
            nx,
            rect.y + 3.0 * s,
            (rect.max_x() - nx).max(0.0),
            line_height(&meta_st),
        ),
        meta,
        meta_st,
    );

    // Reset countdown, right-aligned on the identity line.
    if let Some(secs) = primary.and_then(|w| w.secs_until_reset(now)) {
        let cd_st = TextStyle {
            size: (10.0 * s).max(7.0),
            tabular: true,
            align: Align::End,
            color: fade(sev_text(sev), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(
                rect.max_x() - 74.0 * s,
                rect.y + 2.0 * s,
                74.0 * s,
                line_height(&cd_st),
            ),
            fmt_countdown(secs),
            cd_st,
        );
    }

    // Two short meters — no card chrome, no grid.
    for (i, (label, win)) in wins.iter().enumerate() {
        if label.is_empty() {
            continue;
        }
        let wy = rect.y + (20.0 + i as f32 * 16.0) * s;
        let lab_st = TextStyle {
            size: (9.5 * s).max(7.0),
            color: fade(muted(), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(tx, wy, 20.0 * s, line_height(&lab_st)),
            (*label).into(),
            lab_st,
        );
        let bar_x = tx + 24.0 * s;
        let bar_w = (rect.max_x() - bar_x - 46.0 * s).max(8.0 * s);
        let bar_h = 5.0 * s;
        let (frac, tint) = win.map_or((0.0, Rgba::rgba(1.0, 1.0, 1.0, 0.08)), |w| {
            (w.fraction(), bar_color(w.tone()))
        });
        out.push(Node::Bar {
            rect: put(fw, fh, Rect::new(bar_x, wy + 4.0 * s, bar_w, bar_h)),
            progress: frac,
            track: fade(Rgba::rgba(1.0, 1.0, 1.0, 0.08), a),
            fill: fade(tint, a),
            radii: CornerRadii::uniform(bar_h * 0.5),
        });
        let pct_st = TextStyle {
            size: (10.0 * s).max(7.0),
            weight: Weight::Semibold,
            tabular: true,
            align: Align::End,
            color: fade(sev_text(win.map_or(Severity::Ok, |w| w.tone())), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(
                rect.max_x() - 42.0 * s,
                wy - 1.0 * s,
                42.0 * s,
                line_height(&pct_st),
            ),
            format!("{:.0}%", frac * 100.0),
            pct_st,
        );
    }
}

/// Live column: header, then a status dot, identity and elapsed per session.
fn draw_live(
    out: &mut Vec<Node>,
    fw: f32,
    fh: f32,
    rect: Rect,
    snap: &Snapshot,
    s: f32,
    off: f32,
    bottom: f32,
) {
    let head_st = TextStyle {
        size: (9.5 * s).max(7.0),
        weight: Weight::Bold,
        color: muted(),
        ..Default::default()
    };
    text(
        out,
        fw,
        fh,
        Rect::new(rect.x, rect.y + 1.0 * s, rect.w, line_height(&head_st)),
        "LIVE".into(),
        head_st,
    );
    if !snap.sessions.is_empty() {
        let count_st = TextStyle {
            size: (9.5 * s).max(7.0),
            tabular: true,
            align: Align::End,
            color: muted(),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(
                rect.max_x() - 30.0 * s,
                rect.y + 1.0 * s,
                30.0 * s,
                line_height(&count_st),
            ),
            snap.sessions.len().to_string(),
            count_st,
        );
    }

    if snap.sessions.is_empty() {
        let st = TextStyle {
            size: (11.0 * s).max(7.0),
            color: muted(),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(rect.x, rect.y + 20.0 * s, rect.w, line_height(&st)),
            "no live sessions".into(),
            st,
        );
        return;
    }

    for (i, sess) in snap.sessions.iter().enumerate() {
        let y = rect.y + (16.0 + i as f32 * LIVE_ROW) * s - off;
        // A row leaving the viewport fades over its own height instead of
        // popping in and out at the edge.
        let row_h = 18.0 * s;
        let top_edge = rect.y + 14.0 * s;
        let vis = (y + row_h).min(bottom) - y.max(top_edge);
        let a = (vis / row_h).clamp(0.0, 1.0);
        if a <= 0.0 {
            continue;
        }
        let dot = 5.0 * s;
        out.push(Node::RoundRect {
            rect: put(fw, fh, Rect::new(rect.x, y + 5.0 * s, dot, dot)),
            radii: CornerRadii::uniform(dot * 0.5),
            fill: fade(status_color(&sess.status), a),
        });
        let tx = rect.x + 11.0 * s;
        let el_st = TextStyle {
            size: (9.0 * s).max(7.0),
            tabular: true,
            align: Align::End,
            color: fade(muted(), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(
                rect.max_x() - 50.0 * s,
                y + 1.0 * s,
                50.0 * s,
                line_height(&el_st),
            ),
            fmt_elapsed(sess.elapsed),
            el_st,
        );
        let id_st = TextStyle {
            size: (10.0 * s).max(7.0),
            weight: Weight::Semibold,
            color: fade(Rgba::WHITE, a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(tx, y, (rect.w - 63.0 * s).max(0.0), line_height(&id_st)),
            format!("{} · {}", sess.agent, sess.project),
            id_st,
        );
        let st_st = TextStyle {
            size: (9.5 * s).max(7.0),
            color: fade(status_color(&sess.status), a),
            ..Default::default()
        };
        text(
            out,
            fw,
            fh,
            Rect::new(
                tx,
                y + 10.0 * s,
                (rect.w - 63.0 * s).max(0.0),
                line_height(&st_st),
            ),
            sess.status.label(),
            st_st,
        );
    }
}

/// Build the Usage tab's nodes. Pure over the snapshot; `now` drives the
/// reset countdowns and the staleness hint.
#[must_use]
pub fn build(fw: f32, fh: f32, top: f32, snap: &Snapshot, scroll: [f32; 2], now: i64) -> Vec<Node> {
    let rows = snap.rows();
    let l = layout(fw, fh, top, rows.len());
    if l.s <= 0.0 {
        return vec![];
    }
    let off = scroll[LEFT_COL]
        .max(0.0)
        .min(max_scroll(fw, fh, top, snap, LEFT_COL));
    let live_off = scroll[LIVE_COL]
        .max(0.0)
        .min(max_scroll(fw, fh, top, snap, LIVE_COL));
    let bottom = fh - FOOTER_BOTTOM_PAD;
    let mut out = vec![];
    for (r, rect) in rows.iter().zip(l.rows.iter()) {
        let rect = Rect::new(rect.x, rect.y - off, rect.w, rect.h);
        // Same edge treatment as the live column: a card fades over its own
        // height near either edge instead of popping out at the clip test.
        let zone = ROW_H * l.s;
        let a = ((rect.y - l.left.y) / zone + 1.0)
            .min((bottom - rect.max_y()) / zone + 1.0)
            .clamp(0.0, 1.0);
        if a <= 0.0 {
            continue;
        }
        draw_runner(&mut out, fw, fh, rect, r, now, l.s, a);
    }
    if l.live.w > 0.0 {
        draw_live(&mut out, fw, fh, l.live, snap, l.s, live_off, bottom);
    }
    out
}

/// The two scrollable columns: provider stack first, live list second.
pub const LEFT_COL: usize = 0;
/// See [`LEFT_COL`].
pub const LIVE_COL: usize = 1;

/// Which column a wheel event at window-space `x` belongs to.
#[must_use]
pub fn column_at(fw: f32, fh: f32, top: f32, snap: &Snapshot, x: f32) -> usize {
    let l = layout(fw, fh, top, snap.rows().len());
    if l.s > 0.0 && x >= l.live.x {
        LIVE_COL
    } else {
        LEFT_COL
    }
}

/// Largest useful wheel offset for one column, in logical px.
#[must_use]
pub fn max_scroll(fw: f32, fh: f32, top: f32, snap: &Snapshot, col: usize) -> f32 {
    let l = layout(fw, fh, top, snap.rows().len());
    if l.s <= 0.0 {
        return 0.0;
    }
    let visible = (fh - FOOTER_BOTTOM_PAD - l.left.y).max(0.0);
    if col == LIVE_COL {
        // The LIVE header is pinned, so only the rows below it scroll.
        let head = 16.0 * l.s;
        let rows_h = snap.sessions.len() as f32 * LIVE_ROW * l.s;
        return (rows_h - (visible - head).max(0.0)).max(0.0);
    }
    (l.left.h - visible).max(0.0)
}

/// The Usage tab content — pure builder over `services::usage::Snapshot`.
#[must_use]
pub fn content(
    fw: f32,
    fh: f32,
    top: f32,
    snap: &Snapshot,
    scroll: [f32; 2],
    now: i64,
) -> Vec<Node> {
    build(fw, fh, top, snap, scroll, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::usage::Session;

    fn win(used: f32) -> Window {
        Window {
            used_percent: used,
            window_minutes: 300,
            resets_at: Some(2_000),
        }
    }

    fn snap() -> Snapshot {
        let mut s = Snapshot::default();
        s.claude = Runner {
            name: "Claude Code",
            installed: true,
            tokens: 4_200_000,
            reported: Some(win(66.0)),
            weekly: Some(win(90.0)),
            ..Default::default()
        };
        s.codex = Runner {
            name: "Codex",
            installed: true,
            ..Default::default()
        };
        s.sessions.push(Session {
            agent: "Claude",
            project: "Arc".into(),
            branch: "main".into(),
            status: Status::Tool("Bash".into()),
            elapsed: 73,
        });
        s
    }

    #[test]
    fn columns_and_rows_never_overlap() {
        let l = layout(640.0, 248.0, 56.0, 2);
        assert!(l.left.max_x() < l.live.x);
        assert!(l.rows[0].max_y() < l.rows[1].y);
        assert!(l.live.max_y() <= 248.0 - FOOTER_BOTTOM_PAD);
        assert!(l
            .rows
            .iter()
            .all(|r| r.max_y() <= 248.0 - FOOTER_BOTTOM_PAD));
    }

    #[test]
    fn ring_uses_reported_fraction_and_alert_color() {
        let nodes = build(640.0, 248.0, 56.0, &snap(), [0.0; 2], 1_000);
        let arcs: Vec<_> = nodes
            .iter()
            .filter(|n| matches!(n, Node::Arc { progress, .. } if *progress > 0.0))
            .collect();
        assert_eq!(arcs.len(), 1, "one runner reports a window");
        match arcs[0] {
            Node::Arc { progress, fill, .. } => {
                assert!((*progress - 0.66).abs() < 0.001);
                assert_eq!(*fill, bar_color(Severity::Warn));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn live_rows_scroll_inside_the_body() {
        let mut s = snap();
        s.sessions = (0..12)
            .map(|i| Session {
                agent: "Claude",
                project: format!("p{i}"),
                branch: "main".into(),
                status: Status::Waiting,
                elapsed: i,
            })
            .collect();
        let max = max_scroll(640.0, 248.0, 56.0, &s, LIVE_COL);
        assert!(max > 0.0, "twelve sessions overflow the live column");
        assert_eq!(
            max_scroll(640.0, 248.0, 56.0, &s, LEFT_COL),
            0.0,
            "two runner rows fit: the left column has nothing to scroll"
        );
        let bottom = 248.0 - FOOTER_BOTTOM_PAD;
        for scroll in [0.0, max] {
            let nodes = build(640.0, 248.0, 56.0, &s, [0.0, scroll], 1_000);
            for n in &nodes {
                let r = match n {
                    Node::Text { rect, .. } | Node::Bar { rect, .. } | Node::Arc { rect, .. } => {
                        *rect
                    }
                    Node::RoundRect { rect, .. } => *rect,
                    _ => continue,
                };
                // Edge rows fade out instead of popping, so a rect may
                // graze the dock — but only at reduced alpha.
                let faded = match n {
                    Node::Text { style, .. } => style.color.a < 1.0,
                    Node::RoundRect { fill, .. } => fill.a < 1.0,
                    Node::Arc { fill, .. } => fill.a < 1.0,
                    _ => false,
                };
                assert!(
                    r.max_y() <= bottom + 0.01 || faded,
                    "unfaded content ran into the dock"
                );
            }
        }
        let top = build(640.0, 248.0, 56.0, &s, [0.0; 2], 1_000);
        assert!(
            top.iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "Claude · p0")),
            "first session visible at rest"
        );
        let nodes = build(640.0, 248.0, 56.0, &s, [0.0, max], 1_000);
        assert!(
            nodes
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "Claude · p11")),
            "last session reachable by scrolling"
        );
    }

    #[test]
    fn empty_snapshot_draws_no_chart_grid() {
        let nodes = build(640.0, 248.0, 56.0, &Snapshot::default(), [0.0; 2], 1_000);
        assert!(nodes.iter().all(|n| !matches!(n, Node::Bar { .. })));
        assert!(nodes
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "no live sessions")));
    }

    #[test]
    fn tiny_frames_degrade_to_nothing() {
        assert!(build(0.0, 0.0, 56.0, &snap(), [0.0; 2], 1_000).is_empty());
        let nodes = build(200.0, 150.0, 56.0, &snap(), [0.0; 2], 1_000);
        assert!(!nodes.is_empty());
        for n in &nodes {
            let r = match n {
                Node::Text { rect, .. } | Node::Bar { rect, .. } | Node::Arc { rect, .. } => *rect,
                Node::RoundRect { rect, .. } => *rect,
                _ => continue,
            };
            assert!(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite());
        }
    }
}
