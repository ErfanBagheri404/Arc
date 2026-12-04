//! Water tab: a dot ring for goal progress, a compact reminder timer, a
//! measured "I drank" action, and an hourly intake chart. Pure builder — draw
//! and hit-testing both go through [`parts`].

use crate::core::anim::Spring;
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};
use crate::services::water::{fmt_time, Snapshot};
use crate::ui::{layout, line_height, PANEL_PAD};
use std::f32::consts::TAU;

/// What a click on the water tab did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Drink,
    Undo,
    Toggle,
    Settings,
    Close,
    Goal(i32),
    Bottle(i32),
    Interval(i32),
}

/// How far the settings sheet starts below its resting spot, in logical px.
/// It rises that distance while it fades up, so the panel slides in.
const PANEL_RISE: f32 = 16.0;

/// Eased motion the Water tab draws from. The app thread owns and steps these
/// each frame; the pure builders here only read the settled values, which
/// keeps the tab stateless and the split, sheet and bars in one place.
#[derive(Debug, Clone, Default)]
pub struct Motion {
    /// 0 = one full-width add pill; 1 = split add/undo pair.
    pub actions: Spring,
    /// 0..1 reveal of the settings sheet.
    pub sheet: Spring,
    /// Eased hourly chart bar heights, each 0..1 of the chart's peak.
    pub bars: [f32; 24],
    /// Press feedback: 1 while a control is held, so it sinks under the
    /// pointer instead of acting on release with no acknowledgment.
    pub press: Spring,
    /// Drink kick: rung once per logged drink, the ring and total surge.
    pub pulse: Spring,
    /// Fill surge: rung once per logged drink, the chart overshoots then
    /// settles into its new heights.
    pub ml: Spring,
    /// 0 = reminder stopped, 1 = running; tints the timer pill live.
    pub run: Spring,
    /// Which control the pointer is holding, if any.
    pub pressed: Option<Hit>,
}

impl Motion {
    /// Ring the drink springs: a quick pulse plus a slow liquid surge.
    pub fn kick_drink(&mut self) {
        self.pulse.set_velocity(26.0);
        self.ml.set_velocity(18.0);
    }

    /// The scale a control draws at: sinks while held, springs back on
    /// release because the press spring carries the overshoot.
    pub fn sink(&self, hit: Hit) -> f32 {
        if self.pressed == Some(hit) {
            1.0 - 0.06 * self.press.value()
        } else {
            1.0
        }
    }
}

/// Shrink a rect about its centre, for press feedback.
fn sunk(r: Rect, s: f32) -> Rect {
    Rect::new(
        r.x + r.w * (1.0 - s) * 0.5,
        r.y + r.h * (1.0 - s) * 0.5,
        r.w * s,
        r.h * s,
    )
}

const BLUE: Rgba = Rgba {
    r: 0.28,
    g: 0.62,
    b: 1.0,
    a: 1.0,
};
const TEXT_DIM: Rgba = Rgba {
    r: 0.58,
    g: 0.58,
    b: 0.62,
    a: 1.0,
};
const HAIRLINE: Rgba = Rgba {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 0.08,
};

fn style(size: f32, weight: Weight, color: Rgba) -> TextStyle {
    TextStyle {
        size,
        weight,
        color,
        ..Default::default()
    }
}

/// Scale a colour's alpha, for elements that fade with a spring.
fn fade(color: Rgba, alpha: f32) -> Rgba {
    Rgba {
        a: color.a * alpha.clamp(0.0, 1.0),
        ..color
    }
}

fn fmt_l(ml: u32) -> String {
    let l = ml as f32 / 1000.0;
    if (l - l.round()).abs() < 0.001 {
        format!("{} L", l.round() as u32)
    } else {
        format!("{l:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
            + " L"
    }
}

/// Every clickable rect of the tab, shared by drawing and hit-testing.
pub struct Parts {
    pub drink: Rect,
    pub undo: Rect,
    pub toggle: Rect,
    pub settings: Rect,
    pub close: Rect,
    pub goal_minus: Rect,
    pub goal_plus: Rect,
    pub bottle_minus: Rect,
    pub bottle_plus: Rect,
    pub interval_minus: Rect,
    pub interval_plus: Rect,
    pub ring: Rect,
    pub right_x: f32,
    pub right_w: f32,
    pub chart: Rect,
    pub panel: Rect,
}

fn parts(fw: f32, fh: f32, top: f32, actions: f32) -> Parts {
    let band_bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(0.0);
    let band_h = (band_bottom - top).max(0.0);
    let inner = (fw - PANEL_PAD * 2.0).max(0.0);

    let left_w = (inner * 0.36).clamp(170.0, 236.0);
    let right_x = PANEL_PAD + left_w + 22.0;
    let right_w = (fw - PANEL_PAD - right_x).max(0.0);

    let ring_d = (band_h - 78.0).clamp(60.0, 112.0);
    let ring = Rect::new(PANEL_PAD + (left_w - ring_d) * 0.5, top, ring_d, ring_d);

    let toggle_w = 58.0;
    let timer_y = ring.y + ring_d + 8.0;
    let toggle = Rect::new(PANEL_PAD + left_w - toggle_w, timer_y, toggle_w, 24.0);

    let action_h = 32.0;
    let action_y = (band_bottom - action_h).max(timer_y + 28.0);
    // One full-width add pill when nothing is logged; it splits in half once
    // there is a drink to undo. The spring value may overshoot slightly, so
    // the width is left unclamped for a natural settle.
    let t = actions;
    let full = left_w;
    let half = ((left_w - 6.0) * 0.5).max(40.0);
    let action_w = full + (half - full) * t;
    let drink = Rect::new(PANEL_PAD, action_y, action_w, action_h);
    let undo = Rect::new(PANEL_PAD + action_w + 6.0, action_y, action_w, action_h);

    let settings = Rect::new(right_x + right_w - 62.0, top, 62.0, 20.0);
    let chart_top = top + 42.0;
    let chart = Rect::new(
        right_x,
        chart_top,
        right_w,
        (band_bottom - 14.0 - chart_top).max(20.0),
    );

    // Settings overlay: right column, full content height.
    let panel = Rect::new(
        (right_x - 10.0).max(PANEL_PAD),
        (top - 4.0).max(0.0),
        (right_w + 10.0).min(fw - PANEL_PAD - (right_x - 10.0).max(PANEL_PAD)),
        (band_h + 4.0).max(0.0),
    );
    let row_h = ((panel.h - 44.0) / 3.0).clamp(28.0, 36.0);
    let row_y = |i: usize| panel.y + 34.0 + row_h * i as f32;
    let step = |i: usize, plus: bool| {
        Rect::new(
            panel.x + panel.w - 12.0 - 22.0 - if plus { 0.0 } else { 56.0 },
            row_y(i) + (row_h - 22.0) * 0.5,
            22.0,
            22.0,
        )
    };
    let close = Rect::new(panel.x + panel.w - 46.0, panel.y + 8.0, 38.0, 18.0);

    Parts {
        drink,
        undo,
        toggle,
        settings,
        close,
        goal_minus: step(0, false),
        goal_plus: step(0, true),
        bottle_minus: step(1, false),
        bottle_plus: step(1, true),
        interval_minus: step(2, false),
        interval_plus: step(2, true),
        ring,
        right_x,
        right_w,
        chart,
        panel,
    }
}

fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Collapse one visual section into a single node so the tab-swap stagger
/// treats it as a row. Left flat, the dot ring alone is 42 leaves and eats
/// the whole stagger budget, making the tab land late and all at once.
fn section(nodes: Vec<Node>) -> Node {
    let (mut x0, mut y0) = (f32::MAX, f32::MAX);
    let (mut x1, mut y1) = (f32::MIN, f32::MIN);
    for n in &nodes {
        let r = n.rect();
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.max_x());
        y1 = y1.max(r.max_y());
    }
    let rect = if nodes.is_empty() {
        Rect::new(0.0, 0.0, 0.0, 0.0)
    } else {
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    };
    Node::Group {
        rect,
        children: nodes,
    }
}

fn rounded(fw: f32, fh: f32, rect: Rect, r: f32, fill: Rgba, out: &mut Vec<Node>) {
    out.push(Node::RoundRect {
        rect: put(fw, fh, rect),
        radii: CornerRadii::uniform(r),
        fill,
    });
}

#[allow(clippy::too_many_arguments)] // one flat helper beats a builder for twelve call sites
fn text(fw: f32, fh: f32, x: f32, y: f32, w: f32, s: &str, st: TextStyle, out: &mut Vec<Node>) {
    let lh = line_height(&st);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(x, y, w, lh)),
        text: s.to_string(),
        style: st,
    });
}

fn centered(fw: f32, fh: f32, rect: Rect, s: &str, mut st: TextStyle, out: &mut Vec<Node>) {
    st.align = Align::Center;
    let lh = line_height(&st);
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new(rect.x, rect.y + (rect.h - lh) * 0.5, rect.w, lh),
        ),
        text: s.to_string(),
        style: st,
    });
}

fn pill(fw: f32, fh: f32, rect: Rect, label: &str, st: TextStyle, fill: Rgba, out: &mut Vec<Node>) {
    rounded(fw, fh, rect, rect.h * 0.5, fill, out);
    centered(fw, fh, rect, label, st, out);
}

fn ring(fw: f32, fh: f32, r: Rect, water: &Snapshot, pct: f32, m: &Motion, out: &mut Vec<Node>) {
    let d = r.w.min(r.h);
    let cx = r.x + r.w * 0.5;
    let cy = r.y + r.h * 0.5;
    let rad = d * 0.5 - 3.0;
    let dots = 40usize;
    let filled = pct * dots as f32;
    let pulse = m.pulse.value();
    let dot = 3.6;
    for i in 0..dots {
        // A dot fills as the water rises past it: the tail dot grows from
        // the track size instead of snapping to blue on the next drink.
        let fill = (filled - i as f32).clamp(0.0, 1.0);
        let size = dot * (0.72 + 0.4 * fill) * (1.0 + 0.5 * pulse * fill);
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 / dots as f32 * TAU;
        let x = cx + a.cos() * rad - size * 0.5;
        let y = cy + a.sin() * rad - size * 0.5;
        let c = if fill > 0.0 {
            Rgba::rgba(0.28, 0.62, 1.0, 0.55 + 0.45 * fill)
        } else {
            Rgba::rgba(1.0, 1.0, 1.0, 0.13)
        };
        rounded(fw, fh, Rect::new(x, y, size, size), size * 0.5, c, out);
    }

    let big = style(
        24.0 + 4.0 * m.pulse.value().max(0.0),
        Weight::Bold,
        Rgba::WHITE,
    );
    let bh = line_height(&big);
    let label = format!("{}%", (pct * 100.0).round() as u32);
    text(
        fw,
        fh,
        r.x,
        cy - bh * 0.5 - 6.0,
        r.w,
        &label,
        TextStyle {
            align: Align::Center,
            tabular: true,
            ..big
        },
        out,
    );
    let sub = style(9.5, Weight::Semibold, TEXT_DIM);
    text(
        fw,
        fh,
        r.x,
        cy + bh * 0.5 - 2.0,
        r.w,
        &format!("of {}", fmt_l(water.goal_ml)),
        TextStyle {
            align: Align::Center,
            ..sub
        },
        out,
    );
}

/// Hourly intake as a fraction of the chart's peak, one value per hour. The
/// frame loop eases toward this, so a logged drink grows its bar into place
/// instead of popping to full height (and a last-drink undo shrinks it back).
pub fn bars(water: &Snapshot) -> [f32; 24] {
    let mut buckets = [0u32; 24];
    for d in &water.log {
        buckets[(d.minute as usize / 60).min(23)] += d.ml;
    }
    let peak = buckets
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .max(water.bottle_ml)
        .max(1) as f32;
    std::array::from_fn(|h| buckets[h] as f32 / peak)
}

fn chart(
    fw: f32,
    fh: f32,
    p: &Parts,
    bars: &[f32; 24],
    water: &Snapshot,
    m: &Motion,
    out: &mut Vec<Node>,
) {
    let c = p.chart;
    let base = c.y + c.h;
    // A drink lands in the hour that was current when it was logged, so the
    // column of that hour glows while the rest stay quiet.
    let now_h = water
        .log
        .last()
        .map(|d| (d.minute as f32 / 60.0).round() as usize % 24)
        .unwrap_or(24);
    let surge = 1.0 + 0.15 * m.ml.value();

    // Three faint grid lines, then the baseline.
    for k in 1..=3 {
        let y = base - c.h * 0.25 * k as f32;
        rounded(
            fw,
            fh,
            Rect::new(c.x, y, c.w, 1.0),
            0.5,
            Rgba::rgba(1.0, 1.0, 1.0, 0.045),
            out,
        );
    }
    rounded(fw, fh, Rect::new(c.x, base, c.w, 1.0), 0.5, HAIRLINE, out);

    if bars.iter().all(|f| *f <= 0.0) {
        text(
            fw,
            fh,
            c.x,
            c.y + c.h * 0.45,
            c.w,
            "No water logged yet",
            TextStyle {
                align: Align::Center,
                ..style(10.0, Weight::Regular, TEXT_DIM)
            },
            out,
        );
    } else {
        let slot = c.w / 24.0;
        let bw = (slot * 0.55).clamp(3.0, 10.0);
        let pulse = m.pulse.value();
        for (h, &f) in bars.iter().enumerate() {
            if f <= 0.0 {
                continue;
            }
            let lift = (surge * (1.0 + 0.08 * pulse * f)).clamp(0.0, 1.15);
            let bh = (f * (c.h - 6.0) * lift).min(c.h - 4.0).max(2.0);
            let x = c.x + h as f32 * slot + (slot - bw) * 0.5;
            let hot = h == now_h;
            let tint = if hot {
                Rgba::rgba(0.52, 0.78, 1.0, 0.95)
            } else {
                Rgba::rgba(0.28, 0.62, 1.0, 0.7)
            };
            // Tall columns get a bead above them: the chart reads as liquid
            // rising, not a histogram.
            if bh > 10.0 {
                let bead = 2.6;
                rounded(
                    fw,
                    fh,
                    Rect::new(
                        c.x + h as f32 * slot + (slot - bead) * 0.5,
                        base - bh - bead - 2.0,
                        bead,
                        bead,
                    ),
                    bead * 0.5,
                    Rgba::rgba(0.52, 0.78, 1.0, 0.5),
                    out,
                );
            }
            rounded(
                fw,
                fh,
                Rect::new(x, base - bh, bw, bh),
                (bw * 0.3).min(3.0),
                tint,
                out,
            );
        }
    }

    // Hour ticks every four hours.
    let tick = style(8.5, Weight::Regular, TEXT_DIM);
    for (h, label) in [
        (0, "12a"),
        (4, "4a"),
        (8, "8a"),
        (12, "12p"),
        (16, "4p"),
        (20, "8p"),
    ] {
        let x = c.x + h as f32 * (c.w / 24.0) - c.w / 48.0;
        text(fw, fh, x, base + 3.0, c.w / 24.0, label, tick.clone(), out);
    }
}

fn settings_panel(fw: f32, fh: f32, p: &Parts, water: &Snapshot, m: &Motion, out: &mut Vec<Node>) {
    let r = p.panel;
    rounded(
        fw,
        fh,
        Rect::new(r.x + 1.0, r.y + 2.0, r.w, r.h),
        12.0,
        Rgba::rgba(0.0, 0.0, 0.0, 0.35),
        out,
    );
    rounded(fw, fh, r, 12.0, Rgba::rgba(0.10, 0.10, 0.11, 1.0), out);
    rounded(
        fw,
        fh,
        Rect::new(r.x, r.y, r.w, 30.0),
        12.0,
        Rgba::rgba(1.0, 1.0, 1.0, 0.03),
        out,
    );

    text(
        fw,
        fh,
        r.x + 12.0,
        r.y + 10.0,
        r.w - 60.0,
        "Water settings",
        style(10.5, Weight::Semibold, Rgba::WHITE),
        out,
    );
    centered(
        fw,
        fh,
        sunk(p.close, m.sink(Hit::Close)),
        "Done",
        style(9.5, Weight::Semibold, BLUE),
        out,
    );

    let rows = [
        ("Daily goal", fmt_l(water.goal_ml)),
        ("Bottle", format!("{} ml", water.bottle_ml)),
        (
            "Reminder",
            format!("{} min", (water.interval_secs / 60.0).round() as u32),
        ),
    ];
    let row_h = ((r.h - 44.0) / 3.0).clamp(28.0, 36.0);
    let label = style(10.0, Weight::Regular, Rgba::rgba(0.86, 0.86, 0.88, 1.0));
    let value = style(10.0, Weight::Semibold, Rgba::WHITE);
    for (i, (name, val)) in rows.iter().enumerate() {
        let y = r.y + 34.0 + row_h * i as f32;
        if i > 0 {
            rounded(
                fw,
                fh,
                Rect::new(r.x + 12.0, y, r.w - 24.0, 1.0),
                0.5,
                HAIRLINE,
                out,
            );
        }
        text(
            fw,
            fh,
            r.x + 12.0,
            y + (row_h - 12.0) * 0.5,
            72.0,
            name,
            label.clone(),
            out,
        );

        let (minus, plus) = match i {
            0 => (p.goal_minus, p.goal_plus),
            1 => (p.bottle_minus, p.bottle_plus),
            _ => (p.interval_minus, p.interval_plus),
        };
        let value_w = (minus.x - 6.0 - (r.x + 80.0)).max(40.0);
        text(
            fw,
            fh,
            r.x + 80.0,
            y + (row_h - 12.0) * 0.5,
            value_w,
            val,
            TextStyle {
                align: Align::End,
                ..value
            },
            out,
        );
        let hits = match i {
            0 => (Hit::Goal(-250), Hit::Goal(250)),
            1 => (Hit::Bottle(-50), Hit::Bottle(50)),
            _ => (Hit::Interval(-5), Hit::Interval(5)),
        };
        for (rect, sign) in [(minus, "−"), (plus, "+")] {
            rounded(
                fw,
                fh,
                rect,
                rect.h * 0.5,
                Rgba::rgba(1.0, 1.0, 1.0, 0.07),
                out,
            );
            // The glyph rides the same press spring as the hit rect so the
            // label and the button never drift apart.
            let (hit, other) = hits;
            let press = if sign == "−" { hit } else { other };
            centered(
                fw,
                fh,
                sunk(rect, m.sink(press)),
                sign,
                style(12.0, Weight::Semibold, Rgba::rgba(0.9, 0.9, 0.92, 1.0)),
                out,
            );
        }
    }
}

/// Build the scene nodes for the water tab.
pub fn content(fw: f32, fh: f32, top: f32, water: &Snapshot, pct: f32, m: &Motion) -> Vec<Node> {
    let p = parts(fw, fh, top, m.actions.value());

    // Left: progress ring.
    let mut ring_nodes = Vec::new();
    ring(fw, fh, p.ring, water, pct, m, &mut ring_nodes);

    // Reminder timer + start/pause toggle.
    let mut timer_nodes = Vec::new();
    let timer = Rect::new(
        PANEL_PAD,
        p.toggle.y,
        p.toggle.x - 6.0 - PANEL_PAD,
        p.toggle.h,
    );
    let running = water.running;
    let run = m.run.value().clamp(0.0, 1.0);
    rounded(
        fw,
        fh,
        timer,
        timer.h * 0.5,
        Rgba::rgba(1.0, 1.0, 1.0, 0.05 + 0.04 * run),
        &mut timer_nodes,
    );
    // A thin liquid strip drains with the countdown, so the pill reads as a
    // glass with a waterline instead of plain text.
    if water.interval_secs > 0.0 {
        let frac = (water.remaining / water.interval_secs).clamp(0.0, 1.0);
        if frac > 0.0 {
            let strip = Rect::new(
                timer.x + 1.0,
                timer.y + timer.h - 2.0,
                (timer.w - 2.0) * frac,
                1.6,
            );
            rounded(
                fw,
                fh,
                strip,
                strip.h * 0.5,
                Rgba::rgba(0.28, 0.62, 1.0, 0.25 + 0.5 * run),
                &mut timer_nodes,
            );
        }
    }
    let clock = if water.expired {
        "Time to drink".to_string()
    } else {
        fmt_time(water.remaining)
    };
    text(
        fw,
        fh,
        timer.x + 10.0,
        timer.y + (timer.h - 12.0) * 0.5,
        timer.w - 14.0,
        &clock,
        TextStyle {
            tabular: true,
            color: if water.expired {
                BLUE
            } else {
                Rgba::rgba(1.0, 1.0, 1.0, 0.82 + 0.18 * run)
            },
            ..style(11.0, Weight::Semibold, Rgba::WHITE)
        },
        &mut timer_nodes,
    );
    pill(
        fw,
        fh,
        sunk(p.toggle, m.sink(Hit::Toggle)),
        if running { "Pause" } else { "Start" },
        style(9.5, Weight::Semibold, Rgba::WHITE),
        if running {
            Rgba::rgba(0.28, 0.62, 1.0, 0.18 + 0.14 * run)
        } else {
            Rgba::rgba(0.28, 0.62, 1.0, 0.28)
        },
        &mut timer_nodes,
    );

    // Drink + undo. At rest the add pill owns the column; pressing it springs
    // the pair apart and the undo pill fades in behind the split.
    let mut action_nodes = Vec::new();
    let pulse = m.pulse.value().max(0.0);
    // The add pill brightens with the drink kick, then settles back to blue.
    let glow = |a: f32| Rgba::rgba(0.28 + 0.34 * a, 0.62 + 0.24 * a, 1.0, 1.0);
    pill(
        fw,
        fh,
        sunk(p.drink, m.sink(Hit::Drink)),
        &format!("{} ml", water.bottle_ml),
        style(11.0, Weight::Semibold, Rgba::WHITE),
        glow(pulse.min(1.0)),
        &mut action_nodes,
    );
    let can_undo = !water.log.is_empty();
    let appear = m.actions.value().clamp(0.0, 1.0);
    if appear > 0.001 {
        pill(
            fw,
            fh,
            sunk(p.undo, m.sink(Hit::Undo)),
            "Undo",
            style(
                9.0,
                Weight::Semibold,
                fade(
                    if can_undo {
                        TEXT_DIM
                    } else {
                        Rgba::rgba(1.0, 1.0, 1.0, 0.2)
                    },
                    appear,
                ),
            ),
            fade(Rgba::rgba(1.0, 1.0, 1.0, 0.06), appear),
            &mut action_nodes,
        );
    }

    // Right: header, total, settings button, hourly chart.
    let mut header_nodes = Vec::new();
    text(
        fw,
        fh,
        p.right_x,
        top,
        120.0,
        "TODAY",
        style(8.5, Weight::Semibold, TEXT_DIM),
        &mut header_nodes,
    );
    pill(
        fw,
        fh,
        sunk(p.settings, m.sink(Hit::Settings)),
        "Settings",
        style(9.0, Weight::Semibold, TEXT_DIM),
        Rgba::rgba(1.0, 1.0, 1.0, 0.05),
        &mut header_nodes,
    );
    let total = format!("{} ml", water.ml);
    let total_style = TextStyle {
        tabular: true,
        ..style(21.0, Weight::Bold, Rgba::WHITE)
    };
    let tw = crate::ui::text::measure(&total, &total_style);
    // The number lifts a hair on every logged drink, like the scale settling.
    let lift = 2.0 * m.pulse.value().max(0.0);
    text(
        fw,
        fh,
        p.right_x,
        top + 13.0 - lift,
        p.right_w,
        &total,
        total_style,
        &mut header_nodes,
    );
    text(
        fw,
        fh,
        p.right_x + tw + 8.0,
        top + 22.0,
        70.0,
        &format!("of {}", fmt_l(water.goal_ml)),
        style(9.5, Weight::Regular, TEXT_DIM),
        &mut header_nodes,
    );

    let mut chart_nodes = Vec::new();
    chart(fw, fh, &p, &m.bars, water, m, &mut chart_nodes);

    // One top-level node per section: the swap cascade then reads as five
    // distinct beats instead of a queue of leaves.
    let mut nodes = vec![
        section(ring_nodes),
        section(timer_nodes),
        section(action_nodes),
        section(header_nodes),
        section(chart_nodes),
    ];

    // The sheet rides its own spring: it rises from below the panel edge and
    // fades up, so opening settings slides over the column instead of swapping.
    let sheet = m.sheet.value().clamp(0.0, 1.0);
    if sheet > 0.001 {
        let mut panel_nodes = Vec::new();
        settings_panel(fw, fh, &p, water, m, &mut panel_nodes);
        let mut panel = section(panel_nodes);
        panel.translate(0.0, (1.0 - sheet) * PANEL_RISE);
        crate::ui::fade_node(&mut panel, sheet);
        nodes.push(panel);
    }
    nodes
}

/// Hit-test a click against the water tab's controls.
pub fn hit(x: f32, y: f32, fw: f32, fh: f32, top: f32, open: bool, m: &Motion) -> Option<Hit> {
    let actions = m.actions.value();
    let p = parts(fw, fh, top, actions);
    let inside = |r: Rect| x >= r.x && x <= r.max_x() && y >= r.y && y <= r.max_y();
    // The sheet only takes clicks once it is more than halfway up, and its
    // rect follows the draw offset so late-slide clicks still land.
    let sheet = m.sheet.value().clamp(0.0, 1.0);
    if open && sheet > 0.5 && p.panel.w > 0.0 {
        let slide = (1.0 - sheet) * PANEL_RISE;
        let lifted = |r: Rect| Rect::new(r.x, r.y + slide, r.w, r.h);
        if inside(lifted(p.panel)) {
            // The overlay owns every click inside it.
            if inside(lifted(p.close)) {
                return Some(Hit::Close);
            }
            for (rect, hit) in [
                (p.goal_minus, Hit::Goal(-250)),
                (p.goal_plus, Hit::Goal(250)),
                (p.bottle_minus, Hit::Bottle(-50)),
                (p.bottle_plus, Hit::Bottle(50)),
                (p.interval_minus, Hit::Interval(-5)),
                (p.interval_plus, Hit::Interval(5)),
            ] {
                if inside(lifted(rect)) {
                    return Some(hit);
                }
            }
            return None;
        }
    }
    if inside(p.drink) {
        return Some(Hit::Drink);
    }
    if actions > 0.5 && inside(p.undo) {
        return Some(Hit::Undo);
    }
    if inside(p.toggle) {
        return Some(Hit::Toggle);
    }
    if inside(p.settings) {
        return Some(Hit::Settings);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::water::Drink;

    /// Motion snapped to a fixed value, so tests read one settled frame.
    fn motion(actions: f32, sheet: f32) -> Motion {
        let mut m = Motion::default();
        m.actions.snap(actions);
        m.sheet.snap(sheet);
        m
    }

    #[test]
    fn the_add_pill_owns_the_column_until_it_splits_for_undo() {
        let rest = parts(900.0, 600.0, 100.0, 0.0);
        let full = rest.drink.w;
        let undo_center = (rest.undo.x + rest.undo.w * 0.5, rest.undo.y + 8.0);
        assert_ne!(
            hit(
                undo_center.0,
                undo_center.1,
                900.0,
                600.0,
                100.0,
                false,
                &motion(0.0, 0.0)
            ),
            Some(Hit::Undo),
            "undo must not be clickable before the split"
        );

        let split = parts(900.0, 600.0, 100.0, 1.0);
        assert!((split.drink.w * 2.0 + 6.0 - full).abs() < 0.01);
        assert!((split.drink.w - split.undo.w).abs() < 0.01);
        assert!(split.undo.x > split.drink.max_x());
        assert_eq!(
            hit(
                split.undo.x + split.undo.w * 0.5,
                split.undo.y + 8.0,
                900.0,
                600.0,
                100.0,
                false,
                &motion(1.0, 0.0)
            ),
            Some(Hit::Undo)
        );
    }

    #[test]
    fn the_tab_cascades_as_a_handful_of_rows() {
        let closed = content(
            900.0,
            600.0,
            100.0,
            &Snapshot::default(),
            0.5,
            &motion(1.0, 0.0),
        );
        assert!(closed.len() <= 6, "{} top-level nodes", closed.len());
        assert!(closed.iter().all(|n| matches!(n, Node::Group { .. })));

        let opened = content(
            900.0,
            600.0,
            100.0,
            &Snapshot::default(),
            0.5,
            &motion(1.0, 1.0),
        );
        assert!(opened.len() <= 6, "{} top-level nodes", opened.len());
    }

    #[test]
    fn the_settings_sheet_slides_up_and_fades_in() {
        let at = |sheet| {
            content(
                900.0,
                600.0,
                100.0,
                &Snapshot::default(),
                0.5,
                &motion(0.0, sheet),
            )
        };
        let hidden = at(0.0);
        let up = at(1.0);
        let mid = at(0.5);
        assert_eq!(up.len(), hidden.len() + 1, "open sheet adds one section");
        assert_eq!(mid.len(), up.len());
        // Mid-rise the sheet sits half a lift below where it rests, proving it
        // slides over the column instead of appearing in place.
        let rest_y = up.last().unwrap().rect().y;
        let mid_y = mid.last().unwrap().rect().y;
        assert!(
            (mid_y - rest_y - PANEL_RISE * 0.5).abs() < 0.5,
            "{mid_y} vs {rest_y}"
        );
    }

    #[test]
    fn bars_scale_to_the_tallest_hour() {
        assert_eq!(bars(&Snapshot::default()), [0.0; 24]);
        let w = Snapshot {
            bottle_ml: 250,
            log: vec![
                Drink {
                    minute: 8 * 60,
                    ml: 500,
                },
                Drink {
                    minute: 9 * 60,
                    ml: 250,
                },
            ],
            ..Default::default()
        };
        let b = bars(&w);
        assert_eq!(b[8], 1.0);
        assert_eq!(b[9], 0.5);
        assert_eq!(b[0], 0.0);
    }
}
