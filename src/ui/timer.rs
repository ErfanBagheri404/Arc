//! Timer tab (right column): a big countdown, a Start pill with a reset
//! beside it, and the preset row underneath — Pomodoro-style, matching the
//! reference layout (big digits + pill, not the old vertical button list).
//!
//! Pure builder, same contract as `ui::stats`: `content(fw, fh, top, timer)`
//! returns scene nodes in panel space and reads nothing else. Drawing and
//! hit-testing both go through [`parts`], so a click can never land on a
//! control other than the one drawn.

use crate::app::timer::{Timer, PRESETS};
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::ui::{
    layout, line_height, measure, TimerRoll, PANEL_PAD, TIMER_ROLL_SECS, TIMER_ROLL_STAGGER,
};

/// Clamp a rect inside the frame, as every ui module does before emitting.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// What a click on the timer column did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The Start pill: start a fresh run, or pause/resume the current one.
    Toggle,
    /// The reset glyph: drop the run back to the idle duration.
    Reset,
    /// The big digits: open the typed length edit.
    Digits,
    /// A preset button — select the duration (does not start it).
    Preset(usize),
}

/// Font size of the big countdown digits.
const DIGIT_H: f32 = 38.0;
const LABEL_SLACK: f32 = 4.0;
/// The Start pill's box.
const START_W: f32 = 92.0;
const START_H: f32 = 30.0;
/// The reset glyph's box and the gap after the pill.
const RESET: f32 = 16.0;
const RESET_GAP: f32 = 12.0;
/// Preset chip height.
const PRESET_H: f32 = 22.0;

/// A preset's button label, short form ("25m") like the reference.
fn preset_label(secs: u32) -> String {
    format!("{}m", secs / 60)
}

/// Every clickable rect of the column, computed once and shared by drawing
/// and hit-testing.
pub struct Parts {
    pub digits: Rect,
    pub start: Rect,
    pub reset: Rect,
    pub presets: Vec<Rect>,
}

/// The preset chips, evenly spread across the column and sized to their label.
pub fn preset_boxes(fw: f32, y: f32) -> Vec<Rect> {
    let style = TextStyle {
        size: 11.0,
        ..Default::default()
    };
    let n = PRESETS.len() as f32;
    let cell = ((fw - PANEL_PAD * 2.0) / n).max(0.0);
    (0..PRESETS.len())
        .map(|i| {
            let label = preset_label(PRESETS[i]);
            let w = (measure(&label, &style) + 16.0).max(30.0);
            let cx = PANEL_PAD + cell * (i as f32 + 0.5);
            Rect::new(cx - w * 0.5, y, w, PRESET_H)
        })
        .collect()
}

/// Column layout: digits -> Start pill + reset -> preset row, the whole stack
/// centred in the content band like the reference.
fn parts(fw: f32, fh: f32, top: f32) -> Parts {
    let band_bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    let digit_lh = line_height(&TextStyle {
        size: DIGIT_H,
        tabular: true,
        ..Default::default()
    });
    let hint_h = line_height(&TextStyle {
        size: 10.0,
        ..Default::default()
    });
    let h = hint_h + 4.0 + digit_lh + 10.0 + START_H + 14.0 + PRESET_H;
    let y0 = top + ((band_bottom - top - h).max(0.0) * 0.5) + hint_h + 4.0;
    let inner = fw - PANEL_PAD * 2.0;
    let digits = Rect::new(PANEL_PAD, y0, inner, digit_lh);

    // The pill is the hero and sits dead centre, so it lines up with the digits
    // above it; the reset is an accessory trailing it, not part of a centred
    // pair (centring the pair pushed the pill 14 px left of the digits).
    let by = y0 + digit_lh + 10.0;
    let start = Rect::new(PANEL_PAD + (inner - START_W) * 0.5, by, START_W, START_H);
    let reset = Rect::new(
        start.max_x() + RESET_GAP,
        by + (START_H - RESET) * 0.5,
        RESET,
        RESET,
    );

    let presets = preset_boxes(fw, by + START_H + 14.0);
    Parts {
        digits,
        start,
        reset,
        presets,
    }
}

/// Which control panel-space `(x, y)` hits, if any.
pub fn hit(fw: f32, fh: f32, top: f32, x: f32, y: f32) -> Option<Hit> {
    fn inside(r: &Rect, x: f32, y: f32) -> bool {
        x >= r.x && x <= r.max_x() && y >= r.y && y <= r.max_y()
    }
    let p = parts(fw, fh, top);
    if inside(&p.digits, x, y) {
        return Some(Hit::Digits);
    }
    if inside(&p.start, x, y) {
        return Some(Hit::Toggle);
    }
    if inside(&p.reset, x, y) {
        return Some(Hit::Reset);
    }
    p.presets
        .iter()
        .position(|r| inside(r, x, y))
        .map(Hit::Preset)
}

/// The Timer column's content, laid out under `top`. `roll` carries a digit
/// change in flight; when set the old label slides out above the new one.
pub fn content(fw: f32, fh: f32, top: f32, timer: &Timer, roll: Option<&TimerRoll>) -> Vec<Node> {
    let p = parts(fw, fh, top);
    let mut out = Vec::with_capacity(12);
    let white = Rgba::WHITE;

    // The hint above the digits.
    let hint = TextStyle {
        size: 10.0,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.40),
        align: Align::Center,
        ..Default::default()
    };
    let hh = line_height(&hint);
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new(PANEL_PAD, p.digits.y - 4.0 - hh, fw - PANEL_PAD * 2.0, hh),
        ),
        text: if timer.editing {
            "Type a length · Enter to set · Esc to cancel".into()
        } else {
            "Click to edit".into()
        },
        style: hint,
    });

    // The big countdown: thin, wide, tabular so it never jitters.
    let dstyle = TextStyle {
        size: DIGIT_H,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.85),
        tabular: true,
        weight: Weight::Regular,
        // The box is the whole column: `measure` only approximates the advance
        // width, so a shrink-wrapped box un-centres the digits by a few px.
        // DirectWrite is authoritative, and it centres on the true width.
        align: Align::Center,
        ..Default::default()
    };
    let digits = put(
        fw,
        fh,
        Rect::new(PANEL_PAD, p.digits.y, fw - PANEL_PAD * 2.0, p.digits.h),
    );
    match roll {
        None => out.push(Node::Text {
            rect: digits,
            text: timer.label(),
            style: dstyle,
        }),
        Some(r) => {
            // Odometer roll, one reel per column. Only columns whose glyph
            // actually changed move; the colon and untouched figures stay
            // put. Each reel is clipped to its own advance box, so the old
            // and new glyphs can never spill into a neighbour.
            let label = timer.label();
            let chars: Vec<char> = label.chars().collect();
            let from: Vec<char> = r.from.chars().collect();
            // A countdown wheel turns backwards: the old glyph drops away and
            // the next one arrives from above. A jump to a longer time rolls
            // the other way.
            let secs = |s: &str| {
                s.split(':')
                    .try_fold(0u32, |acc, p| Some(acc * 60 + p.parse::<u32>().ok()?))
            };
            let down = match (secs(&r.from), secs(&label)) {
                (Some(a), Some(b)) => b < a,
                _ => true,
            };
            // Digits take turns: the ones column turns first, then each column
            // to its left, so every digit visibly changes itself instead of the
            // whole group swapping at once.
            let mut delay = vec![0.0f32; chars.len()];
            let mut reels = 0u32;
            for i in (0..chars.len()).rev() {
                if from.get(i).is_some_and(|old| *old != chars[i]) {
                    delay[i] = TIMER_ROLL_STAGGER * reels as f32;
                    reels += 1;
                }
            }
            let mut x = digits.x + (digits.w - measure(&label, &dstyle)) * 0.5;
            let mut children = Vec::with_capacity(chars.len());
            for (i, ch) in chars.iter().enumerate() {
                let w = measure(&ch.to_string(), &dstyle);
                let t = ((r.t - delay[i]) / TIMER_ROLL_SECS).clamp(0.0, 1.0);
                let t = t * t * (3.0 - 2.0 * t);
                let dy = t * digits.h;
                let (old_dy, new_dy) = if down {
                    (dy, dy - digits.h)
                } else {
                    (-dy, digits.h - dy)
                };
                match from.get(i) {
                    // Still waiting its turn: show the face it has now.
                    Some(old) if *old != *ch && r.t < delay[i] => children.push(Node::Text {
                        rect: Rect::new(x, digits.y, w, digits.h),
                        text: old.to_string(),
                        style: dstyle.clone(),
                    }),
                    Some(old) if *old != *ch && t < 1.0 => children.push(Node::Clip {
                        rect: Rect::new(x - 1.0, digits.y, w + 2.0, digits.h),
                        children: vec![
                            Node::Text {
                                rect: Rect::new(x - 1.0, digits.y + old_dy, w + 2.0, digits.h),
                                text: old.to_string(),
                                style: dstyle.clone(),
                            },
                            Node::Text {
                                rect: Rect::new(x - 1.0, digits.y + new_dy, w + 2.0, digits.h),
                                text: ch.to_string(),
                                style: dstyle.clone(),
                            },
                        ],
                    }),
                    _ => children.push(Node::Text {
                        rect: Rect::new(x, digits.y, w, digits.h),
                        text: ch.to_string(),
                        style: dstyle.clone(),
                    }),
                }
                x += w;
            }
            out.push(Node::Group {
                rect: digits,
                children,
            });
        }
    }

    // Start pill: white, black label + play/pause glyph.
    out.push(Node::RoundRect {
        rect: put(fw, fh, p.start),
        radii: CornerRadii::uniform(START_H * 0.5),
        fill: white,
    });
    let (gname, glabel) = if timer.running {
        ("pause", "Pause")
    } else {
        ("play", "Start")
    };
    let lstyle = TextStyle {
        size: 12.0,
        weight: Weight::Semibold,
        color: Rgba::BLACK,
        ..Default::default()
    };
    let lw = measure(glabel, &lstyle) + LABEL_SLACK;
    let gi = 9.0;
    let gx = (gi + 4.0 + lw) * 0.5;
    out.push(Node::Glyph {
        rect: put(
            fw,
            fh,
            Rect::new(
                p.start.center().0 - gx,
                p.start.center().1 - gi * 0.5,
                gi,
                gi,
            ),
        ),
        name: gname,
        color: Rgba::BLACK,
    });
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new(
                p.start.center().0 - gx + gi + 4.0,
                p.start.y + (START_H - lstyle.size * 1.25) * 0.5,
                lw,
                lstyle.size * 1.25,
            ),
        ),
        text: glabel.into(),
        style: lstyle,
    });

    // Reset glyph, dimmed grey like the reference.
    out.push(Node::Glyph {
        rect: put(fw, fh, p.reset),
        name: "reset",
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.55),
    });

    // Presets: the selected one wears a dark chip.
    for (i, r) in p.presets.iter().enumerate() {
        let active = i == timer.preset.min(PRESETS.len() - 1);
        if active {
            out.push(Node::RoundRect {
                rect: put(fw, fh, *r),
                radii: CornerRadii::uniform(PRESET_H * 0.5),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.14),
            });
        }
        out.push(Node::Text {
            rect: put(fw, fh, *r),
            text: preset_label(PRESETS[i]),
            style: TextStyle {
                size: 11.0,
                color: Rgba::rgba(1.0, 1.0, 1.0, if active { 0.95 } else { 0.45 }),
                ..Default::default()
            },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 292-wide column inside the 640 panel, the reference frame.
    const FW: f32 = 292.0;
    const FH: f32 = 248.0;
    const TOP: f32 = 46.0;

    #[test]
    fn the_preset_chips_fit_inside_their_column_and_do_not_overlap() {
        let b = preset_boxes(FW, 100.0);
        assert_eq!(b.len(), PRESETS.len());
        for r in &b {
            assert!(r.x >= PANEL_PAD - 0.01 && r.max_x() <= FW - PANEL_PAD + 0.01);
        }
        for w in b.windows(2) {
            assert!(w[0].max_x() <= w[1].x + 0.01);
        }
    }

    #[test]
    fn every_control_sits_inside_the_content_band() {
        let p = parts(FW, FH, TOP);
        let bottom = FH - crate::ui::FOOTER_BOTTOM_PAD;
        for r in [&p.digits, &p.start, &p.reset] {
            assert!(r.y >= TOP && r.max_y() <= bottom + 0.01);
        }
        for r in &p.presets {
            assert!(r.max_y() <= bottom + 0.01);
        }
    }

    #[test]
    fn a_click_lands_on_the_control_it_is_over() {
        let p = parts(FW, FH, TOP);
        assert_eq!(
            hit(FW, FH, TOP, p.start.center().0, p.start.center().1),
            Some(Hit::Toggle)
        );
        assert_eq!(
            hit(FW, FH, TOP, p.reset.center().0, p.reset.center().1),
            Some(Hit::Reset)
        );
        assert_eq!(
            hit(
                FW,
                FH,
                TOP,
                p.presets[2].center().0,
                p.presets[2].center().1
            ),
            Some(Hit::Preset(2))
        );
        assert_eq!(hit(FW, FH, TOP, 0.0, 0.0), None);
    }

    #[test]
    fn only_the_digits_that_change_roll() {
        let roll = TimerRoll {
            from: "25:00".into(),
            t: 0.1,
        };
        let running = Timer {
            remaining: 120,
            preset: 1,
            running: true,
            total: 0,
            editing: false,
        };
        let nodes = content(FW, FH, TOP, &running, Some(&roll));
        let Some(Node::Group { children, .. }) =
            nodes.iter().find(|n| matches!(n, Node::Group { .. }))
        else {
            panic!("no group in the rolled frame");
        };
        // 25:00 -> 02:00 changes the two minute digits; the colon and the
        // two seconds digits stay still.
        let clips: Vec<&Vec<Node>> = children
            .iter()
            .filter_map(|n| match n {
                Node::Clip { children, .. } => Some(children),
                _ => None,
            })
            .collect();
        assert_eq!(clips.len(), 2);
        let rolled: Vec<Vec<&str>> = clips
            .iter()
            .map(|c| {
                c.iter()
                    .filter_map(|n| match n {
                        Node::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        assert_eq!(rolled, [vec!["2", "0"], vec!["5", "2"]]);
        // Countdown direction: the outgoing glyph has dropped below the
        // incoming one, which is arriving from above.
        let ys: Vec<f32> = clips[0]
            .iter()
            .filter_map(|n| match n {
                Node::Text { rect, .. } => Some(rect.y),
                _ => None,
            })
            .collect();
        assert!(ys[0] > ys[1], "countdown should roll downward: {ys:?}");
        let still: Vec<&str> = children
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(still, [":", "0", "0"]);
        // At rest there is no clip: the digits are one plain Text node.
        let rest = content(FW, FH, TOP, &Timer::default(), None);
        assert!(!rest.iter().any(|n| matches!(n, Node::Clip { .. })));
    }

    #[test]
    fn a_length_change_still_draws_the_controls() {
        let roll = TimerRoll {
            from: "59:00".into(),
            // Seconds since the turn started; 0.1 leaves every reel mid-turn.
            t: 0.1,
        };
        let timer = Timer {
            remaining: 3600,
            preset: 1,
            running: true,
            total: 0,
            editing: false,
        };
        let nodes = content(FW, FH, TOP, &timer, Some(&roll));
        let Some(Node::Group { children, .. }) =
            nodes.iter().find(|n| matches!(n, Node::Group { .. }))
        else {
            panic!("no group in the rolled frame");
        };
        assert_eq!(
            children
                .iter()
                .filter(|n| matches!(n, Node::Clip { .. }))
                .count(),
            // 59:00 -> 1:00:00 shifts the colon: three columns turn.
            3,
            "59:00 -> 1:00:00 turns the three changed digits"
        );
        assert!(nodes
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "Pause")));
    }

    #[test]
    fn the_idle_tab_shows_the_selected_preset_and_the_running_tab_counts_down() {
        let idle = content(FW, FH, TOP, &Timer::default(), None);
        assert!(idle
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "25:00")));
        let running = content(
            FW,
            FH,
            TOP,
            &Timer {
                remaining: 120,
                preset: 1,
                running: true,
                total: 0,
                editing: false,
            },
            None,
        );
        assert!(running
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "02:00")));
        assert!(idle
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "Start")));
        assert!(running
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "Pause")));
    }
}