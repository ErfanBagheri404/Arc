//! Calendar tab (left column): the current month as a grid with today
//! wearing a white pill — the reference layout, not a subscription list.
//!
//! Subscriptions still load in the background and still fire their reminder
//! toasts; the tab itself is a month view. Pure builder, same contract as
//! `ui::stats`: `content(fw, fh, top, today)` returns scene nodes in panel
//! space and reads nothing else.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::ui::{layout, line_height, measure, PANEL_PAD};

/// Clamp a rect inside the frame, as every ui module does before emitting.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Today's local date, computed by the app thread (it owns the wall clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Today {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

impl Default for Today {
    fn default() -> Self {
        // Only seen before the app thread's first tick; any valid month works.
        Self {
            y: 1970,
            m: 1,
            d: 1,
        }
    }
}

/// DirectWrite measures a hair wider than the `measure` table, so boxes
/// sized to it alone get word-trimmed (`October 2…`) — same reason
/// `ui::TAB_SLACK` exists: the renderer is the authority, the table is not.
const TEXT_SLACK: f32 = 8.0;
/// The same slack at cell scale, kept small so centring survives.
const CELL_SLACK: f32 = 3.0;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// Sunday-first, like the reference.
const WEEKDAYS: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];

/// Height of one date cell. Taller than the text needs: the slack is the
/// row's own top and bottom breathing room.
const CELL_H: f32 = 26.0;
/// Rows of dates drawn — always six, so the grid never reflows mid-month.
const ROWS: usize = 6;
/// The today pill's box.
const PILL_W: f32 = 22.0;
const PILL_H: f32 = 17.0;

/// Days since 1970-01-01 for a civil date (Hinnant's `days_from_civil`).
fn civil_days(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 = Sunday.
fn weekday_of(y: i32, m: u32, d: u32) -> usize {
    ((civil_days(y, m, d) + 4).rem_euclid(7)) as usize
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in(y: i32, m: u32) -> u32 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The calendar stack's top, vertically centred in the band between `top` and
/// the footer (shared by `content` and `title_rect`).
fn grid_top(fh: f32, top: f32) -> f32 {
    let header_h = line_height(&TextStyle {
        size: 13.0,
        weight: Weight::Semibold,
        ..Default::default()
    });
    let weekday_h = line_height(&TextStyle {
        size: 10.0,
        ..Default::default()
    });
    let h = header_h + 2.0 + weekday_h + 2.0 + ROWS as f32 * CELL_H;
    let band_bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    top + ((band_bottom - top - h).max(0.0) * 0.5)
}

/// The month title's rect — the calendar's one invisible control. There is no
/// visible "add calendar" chrome in the reference, so the click gesture moved
/// here: a normal click pastes an `.ics` URL off the clipboard, Shift-click
/// unsubscribes the last source (mirroring `app`'s `calendar_hit`).
pub fn title_rect(_fw: f32, fh: f32, top: f32, today: Today) -> Rect {
    let tstyle = TextStyle {
        size: 13.0,
        weight: Weight::Semibold,
        ..Default::default()
    };
    let title = format!(
        "{} {}",
        MONTHS[(today.m.clamp(1, 12) - 1) as usize],
        today.y
    );
    Rect::new(
        PANEL_PAD,
        grid_top(fh, top),
        measure(&title, &tstyle) + TEXT_SLACK,
        line_height(&tstyle),
    )
}

/// Whether panel-space `(x, y)` lands on the month title.
pub fn title_hit(fw: f32, fh: f32, top: f32, today: Today, x: f32, y: f32) -> bool {
    let r = title_rect(fw, fh, top, today);
    x >= r.x && x <= r.max_x() && y >= r.y && y <= r.max_y()
}

/// The Calendar column's content, laid out under `top`.
pub fn content(fw: f32, fh: f32, top: f32, today: Today) -> Vec<Node> {
    let mut out = Vec::with_capacity(60);

    let tstyle = TextStyle {
        size: 13.0,
        weight: Weight::Semibold,
        ..Default::default()
    };
    let wstyle = TextStyle {
        size: 10.0,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.42),
        // The box carries CELL_SLACK and is centred on the column, but a
        // leading run draws from the box's left edge — every weekday letter
        // and date would sit ~slack/2 left of its column (and the date left
        // of today's pill, which is centred on cx exactly).
        align: Align::Center,
        ..Default::default()
    };
    let nstyle = TextStyle {
        size: 11.0,
        tabular: true,
        align: Align::Center,
        ..Default::default()
    };

    let header_h = line_height(&tstyle);
    let weekday_h = line_height(&wstyle);
    let cell_w = (fw - PANEL_PAD * 2.0) / 7.0;
    let y0 = grid_top(fh, top);

    // Month title, left-aligned like the reference.
    let title = format!(
        "{} {}",
        MONTHS[(today.m.clamp(1, 12) - 1) as usize],
        today.y
    );
    let tw = measure(&title, &tstyle) + TEXT_SLACK;
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(PANEL_PAD, y0, tw, header_h)),
        text: title,
        style: tstyle,
    });

    // Weekday header.
    let wy = y0 + header_h + 2.0;
    for (i, wd) in WEEKDAYS.iter().enumerate() {
        let w = measure(wd, &wstyle) + CELL_SLACK;
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(
                    PANEL_PAD + cell_w * i as f32 + (cell_w - w) * 0.5,
                    wy,
                    w,
                    weekday_h,
                ),
            ),
            text: (*wd).into(),
            style: wstyle.clone(),
        });
    }

    // The month's dates, Sunday-first, blanks before the 1st.
    let gy = wy + weekday_h + 2.0;
    let lead = weekday_of(today.y, today.m, 1);
    let count = days_in(today.y, today.m);
    for day in 1..=count {
        let idx = lead + (day - 1) as usize;
        if idx / 7 >= ROWS {
            break;
        }
        let cx = PANEL_PAD + cell_w * (idx % 7) as f32 + cell_w * 0.5;
        let cy = gy + CELL_H * (idx / 7) as f32 + CELL_H * 0.5;
        let is_today = day == today.d;
        if is_today {
            out.push(Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(cx - PILL_W * 0.5, cy - PILL_H * 0.5, PILL_W, PILL_H),
                ),
                radii: CornerRadii::uniform(6.0),
                fill: Rgba::WHITE,
            });
        }
        let num = day.to_string();
        let nw = measure(&num, &nstyle) + CELL_SLACK;
        let nh = line_height(&nstyle);
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(cx - nw * 0.5, cy - nh * 0.5, nw, nh)),
            text: num,
            style: TextStyle {
                color: if is_today { Rgba::BLACK } else { Rgba::WHITE },
                ..nstyle.clone()
            },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FW: f32 = 292.0;
    const FH: f32 = 248.0;
    const TOP: f32 = 46.0;

    fn today_oct_2026() -> Today {
        Today {
            y: 2026,
            m: 10,
            d: 27,
        }
    }

    #[test]
    fn the_grid_starts_on_the_right_weekday_and_counts_the_right_days() {
        // October 2026 starts on a Thursday (Sunday-first column 4), so the 1st
        // is drawn in that column — the whole grid is anchored on this.
        assert_eq!(weekday_of(2026, 10, 1), 4);
        assert_eq!(days_in(2026, 10), 31);
        assert_eq!(days_in(2028, 2), 29);
        assert_eq!(weekday_of(1970, 1, 1), 4);
    }

    #[test]
    fn every_date_and_the_today_pill_stay_inside_the_column() {
        let nodes = content(FW, FH, TOP, today_oct_2026());
        let bottom = FH - crate::ui::FOOTER_BOTTOM_PAD;
        for n in &nodes {
            let r = n.rect();
            assert!(r.x >= PANEL_PAD - 0.01 && r.max_x() <= FW - PANEL_PAD + 0.01);
            assert!(r.max_y() <= bottom + 0.01, "{r:?}");
        }
        // The 27th wears the white pill.
        assert!(nodes
            .iter()
            .any(|n| matches!(n, Node::RoundRect { fill, .. } if *fill == Rgba::WHITE)));
    }

    #[test]
    fn grid_text_is_centred_in_its_slack_padded_box() {
        // Every grid box is measure()+CELL_SLACK wide and centred on the
        // column, and today's pill is centred on that same point. A leading
        // run draws from the box's left edge, so the date would render
        // ~slack/2 left of the pill — the misalignment the user sees. The
        // emitted styles are the only thing that can fix that.
        let nodes = content(FW, FH, TOP, today_oct_2026());
        let mut grid_texts = 0;
        for n in &nodes {
            if let Node::Text { text, style, .. } = n {
                if text == "October 2026" {
                    // The month title is left-aligned by design.
                    assert_eq!(style.align, Align::Start, "title must stay leading");
                    continue;
                }
                assert_eq!(style.align, Align::Center, "{text:?} must be centred");
                grid_texts += 1;
            }
        }
        // 7 weekday letters + 31 dates.
        assert_eq!(grid_texts, 38);
    }
}
