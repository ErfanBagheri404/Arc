//! The listening pill: what the collapsed island shows once "hey arc" lands.
//!
//! Two jobs, both pure:
//! 1. `push_phrase` keeps the newest dictated words as one line, and
//!    `width_for` says how wide the pill must be to show them.
//! 2. `content` draws one frame: the words, centred in the capsule.
//!
//! A run does not open a second surface: it keeps the resting pill's height and
//! only widens it, so the notch grows a little rather than popping a slab.
//!
//! The edge light is Sentient's underlight: a fixed blue/purple/pink/beige
//! ramp hugging the capsule, breathing softly and brightening with the run's
//! state. No spin, no burst.

use crate::app::LISTEN_H;
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::ui::{line_height, measure};

/// Breathing room at both ends of the transcript.
const LEAD: f32 = 13.0;

/// How long the Sentient underlight takes to fade up on the wake.
const INTRO: f32 = 0.8;

/// Seconds the words stay on screen after the run ends, before dissolving
/// while the body folds back to the pill on the drop spring.
/// Matches the hover-out spring's settle time (~200 ms).
pub const OUT_SECS: f32 = 0.2;

/// How long the answer takes to type itself in, start to finish. Fixed rather
/// than per character so a long line still finishes well inside the pill.
const TYPE_SECS: f32 = 1.2;

/// Sentient's underlight breathes between 88% and full, one cycle / 3.2 s.
const BREATHE_SECS: f32 = 3.2;

/// The listening state the pill draws. Owned by the app thread, mirrored into
/// `ViewState` so `build` stays pure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listen {
    /// The newest phrase, unwrapped: the pill widens instead of wrapping.
    pub lines: Vec<String>,
    /// Seconds since the run woke. Drives the intro fade and the breath, and
    /// it restarts with every run so the light never continues an older run's
    /// phase. When `out` is set this is the seconds since the run ended.
    pub t: f32,
    /// Run ended: the pill is folding back. The app keeps the slot alive for
    /// `OUT_SECS` so the words fade with the morph instead of popping out in
    /// one frame while the glyph flashes back in.
    pub out: bool,
    /// Answer landed: the pill shows the reply instead of the transcript.
    pub done: bool,
    /// Seconds the answer has been typing itself in — also its on-screen age.
    pub hold: f32,
    /// Run seconds when the final transcript landed: from here the decision is
    /// in flight and the underlight dims to its working strength. `None` while
    /// the mic is still open — the light stays at its listening strength. Also
    /// the agent's working glow, a run with no transcript yet.
    pub heard: Option<f32>,
}

/// Start a run: the clock restarts, so the intro fade and the breath always
/// play from the wake instead of picking up an older run's phase.
pub fn arm(listen: &mut Listen) {
    listen.t = 0.0;
    listen.out = false;
    listen.lines.clear();
    listen.done = false;
    listen.hold = 0.0;
    listen.heard = None;
}

/// The run's answer replaces the transcript and types itself in over
/// `TYPE_SECS`; `hold` is both the typing clock and the reading beat.
pub fn answer(listen: &mut Listen, text: &str) {
    push_phrase(&mut listen.lines, text);
    listen.done = true;
    listen.hold = 0.0;
    listen.out = false;
}

/// Sentient's `refined` `GlowHalo.stops`: blue, purple, pink, beige, purple,
/// blue. Fixed left-to-right ramp — no hue travel, no spin, just the light
/// the notch uses when a glyph is open.
const REFINED: [Rgba; 6] = [
    Rgba::rgb(0.322, 0.596, 1.000), // #5299ff blue
    Rgba::rgb(0.478, 0.404, 0.910), // #7a67e8 purple
    Rgba::rgb(0.949, 0.435, 0.686), // #f26faf pink
    Rgba::rgb(0.984, 0.784, 0.656), // #fbc8a8 beige
    Rgba::rgb(0.478, 0.404, 0.910), // #7a67e8 purple back
    Rgba::rgb(0.322, 0.596, 1.000), // #5299ff blue back
];

/// Sentient's `underlightStrength`: 1.0 while the finished answer is on
/// screen, 0.20 while a decision is in flight, 0.40 while listening.
fn strength(listen: &Listen) -> f32 {
    if listen.done {
        1.0
    } else if listen.heard.is_some() {
        0.20
    } else {
        0.40
    }
}

/// The underlight hugging the pill's rounded edge. Sentient's exact shape:
/// opacity `(0.38 + 0.55 * strength) * strengthFactor`, a 3.2 s breath from
/// 0.88 to 1.0, and an ease-out fade-up over `INTRO`. The renderer lays three
/// Gaussian strokes (haze / mid / core) outside the edge, so the light spills
/// out of the capsule instead of being clipped to a band inside it.
pub fn aura(rect: Rect, top_r: f32, bottom_r: f32, listen: &Listen, alpha: f32) -> Node {
    let p = (listen.t / INTRO).clamp(0.0, 1.0);
    let intro = 1.0 - (1.0 - p).powi(3);
    let breathe = 0.88
        + 0.12 * (0.5 + 0.5 * (listen.t * std::f32::consts::TAU / BREATHE_SECS).sin());
    let a = ((0.38 + 0.55 * strength(listen)) * alpha * breathe * intro).min(1.0);
    Node::EdgeGradient {
        rect,
        radii: CornerRadii {
            top_left: top_r,
            top_right: top_r,
            bottom_right: bottom_r,
            bottom_left: bottom_r,
        }
        .clamped(rect.w, rect.h),
        // Glow scale, not a rim width: Sentient's layers are 10 / 3 / 1.4 px.
        thickness: 1.0,
        angle: 0.0,
        colors: REFINED.iter().map(|c| Rgba { a, ..*c }).collect(),
    }
}

/// Transcript style: small, centred in the capsule. Public because the app
/// thread measures the wake phrase with the same style it will be drawn in.
pub fn style() -> TextStyle {
    TextStyle {
        size: 12.0,
        color: Rgba::rgba(1.0, 1.0, 1.0, 0.92),
        align: Align::Center,
        ..TextStyle::default()
    }
}

/// Pill width that shows `phrase` on one line, up to `cap` (the screen it has
/// to fit on).
pub fn width_for(phrase: &str, cap: f32) -> f32 {
    let cap = cap.max(LEAD * 2.0);
    (measure(phrase, &style()) + LEAD * 2.0).min(cap)
}

/// The longest prefix of `line` that fits `w`, with an ellipsis when it had to
/// cut. Smallest-first: the pill is already as wide as the screen allows, so a
/// phrase past that loses letters, never the screen edge.
fn fitted(line: &str, w: f32) -> String {
    if measure(line, &style()) <= w {
        return line.to_string();
    }
    let mut chars: Vec<char> = line.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let mut cut: String = chars.iter().collect();
        cut.push('…');
        if measure(&cut, &style()) <= w {
            return cut;
        }
    }
    String::new()
}

/// Keep one dictated phrase as the run's visible line, whitespace normalized.
pub fn push_phrase(lines: &mut Vec<String>, phrase: &str) {
    let line = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    lines.clear();
    if !line.is_empty() {
        lines.push(line);
    }
}

/// One frame of the listening pill's interior: the words, centred. The pill's
/// own size is not this module's business — it draws inside whatever it is
/// handed.
pub fn content(fw: f32, fh: f32, listen: &Listen, alpha: f32) -> Vec<Node> {
    let Some(line) = listen.lines.iter().find(|l| !l.is_empty()) else {
        return Vec::new();
    };
    // The answer types itself in: reveal a share of the line over TYPE_SECS
    // from the moment it lands. The transcript (still listening) shows whole.
    let line = if listen.done {
        let chars: Vec<char> = line.chars().collect();
        let n = ((listen.hold / TYPE_SECS).clamp(0.0, 1.0) * chars.len() as f32).ceil() as usize;
        chars[..n].iter().collect::<String>()
    } else {
        line.clone()
    };
    if line.is_empty() {
        return Vec::new();
    }
    let mut st = style();
    st.color.a *= alpha;
    let lh = line_height(&st);

    // The pill keeps its resting size at the frame's top centre even while the
    // panel around it is open, so lay out in pill space and shift into frame.
    let pw = fw.max(0.0);
    let ph = LISTEN_H.min(fh);
    let ox = (fw - pw) * 0.5;
    // The same breathing room `width_for` budgeted: the words never run into
    // the capsule's sides, however wide the pill has grown.
    let tw = (pw - LEAD * 2.0).max(0.0);

    vec![Node::Text {
        rect: Rect::new(ox + LEAD, (ph - lh) * 0.5, tw, lh),
        text: fitted(&line, tw),
        style: st,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{LISTEN_MAX_W, LISTEN_W};

    fn frame(phrase: Option<&str>, t: f32) -> Vec<Node> {
        content(
            LISTEN_W,
            LISTEN_H,
            &Listen {
                lines: phrase.map(|p| vec![p.to_string()]).unwrap_or_default(),
                t,
                out: false,
                ..Default::default()
            },
            1.0,
        )
    }

    /// A run at `t` with nothing else set — the light only needs the clock and
    /// whether the answer has landed.
    fn run(t: f32, done: bool) -> Listen {
        Listen {
            t,
            done,
            ..Default::default()
        }
    }

    #[test]
    fn the_spectrum_hits_sentients_stops_exactly() {
        let rect = Rect::new(0.0, 0.0, 220.0, 32.0);
        let stops = |t: f32| match aura(rect, 16.0, 16.0, &run(t, false), 1.0) {
            Node::EdgeGradient { colors, angle, .. } => {
                assert_eq!(angle, 0.0, "the ramp never rotates");
                colors
            }
            _ => panic!("aura must be an edge gradient"),
        };
        let colors = stops(1.0);
        for (i, (got, want)) in colors.iter().zip(REFINED.iter()).enumerate() {
            assert!((got.r - want.r).abs() < 1e-6, "stop {i}: r");
            assert!((got.g - want.g).abs() < 1e-6, "stop {i}: g");
            assert!((got.b - want.b).abs() < 1e-6, "stop {i}: b");
        }
        // No hue travel: identical stops a whole run later.
        for (a, b) in colors.iter().zip(stops(9.0).iter()) {
            assert_eq!(a.r, b.r);
            assert_eq!(a.g, b.g);
            assert_eq!(a.b, b.b);
        }
    }

    #[test]
    fn the_words_sit_centred_in_the_capsule() {
        let talking = frame(Some("open the lights"), 1.0);
        let text = talking
            .iter()
            .find_map(|n| match n {
                Node::Text { rect, text, .. } if text == "open the lights" => Some(*rect),
                _ => None,
            })
            .expect("transcript line");
        // Dead centre, horizontally and vertically.
        assert!(
            (text.x + text.w * 0.5 - LISTEN_W * 0.5).abs() < 0.01,
            "{text:?}"
        );
        assert!(
            (text.y + text.h * 0.5 - LISTEN_H * 0.5).abs() < 0.01,
            "{text:?}"
        );
        // No visualiser left: nothing but the words.
        assert_eq!(talking.len(), 1);
        assert!(frame(None, 1.0).is_empty());
        // An open panel frame still parks the pill at top centre.
        let wide = content(
            850.0,
            310.0,
            &Listen {
                lines: vec!["open the lights".into()],
                t: 1.0,
                out: false,
                ..Default::default()
            },
            1.0,
        );
        for r in wide.iter().filter_map(|n| match n {
            Node::Text { rect, .. } => Some(*rect),
            _ => None,
        }) {
            assert!(r.y + r.h <= LISTEN_H + 0.01, "escaped pill: {r:?}");
            assert!(
                (r.x + r.w * 0.5 - 425.0).abs() <= LISTEN_W * 0.5 + 1.0,
                "off centre: {r:?}"
            );
        }
    }

    #[test]
    fn a_phrase_widens_the_pill_but_never_past_the_cap() {
        // The layout clamps the pill to LISTEN_W; this only measures the words.
        let short = width_for("hey arc", LISTEN_MAX_W);
        assert!(short > LEAD * 2.0 && short < LISTEN_MAX_W);
        assert!(
            width_for("open the lights please", LISTEN_MAX_W) > width_for("open", LISTEN_MAX_W)
        );
        assert_eq!(width_for(&"word ".repeat(200), LISTEN_MAX_W), LISTEN_MAX_W);
    }

    #[test]
    fn the_phrase_cap_holds_on_any_width() {
        // The cap is whatever the caller passes, and a long phrase always fills
        // it exactly rather than spilling past it.
        assert_eq!(width_for(&"word ".repeat(200), 1860.0), 1860.0);
        assert_eq!(width_for(&"word ".repeat(200), 500.0), 500.0);
        assert!(width_for("hey arc", 1860.0) < 1860.0);
    }

    #[test]
    fn words_that_still_do_not_fit_are_cut_with_an_ellipsis() {
        let mut l = Listen::default();
        answer(&mut l, &"word ".repeat(200));
        l.hold = TYPE_SECS;
        let Node::Text { text, rect, .. } = &content(300.0, LISTEN_H, &l, 1.0)[0] else {
            panic!("words must be a text node");
        };
        assert!(text.ends_with('…'), "text must be cut: {text:?}");
        assert!(measure(text, &style()) <= rect.w + 0.01);
    }

    #[test]
    fn one_line_whitespace_normalized() {
        let mut lines = vec!["old".into()];
        push_phrase(&mut lines, "  open   the\tlights ");
        assert_eq!(lines, vec!["open the lights"]);
        push_phrase(&mut lines, "   ");
        assert!(lines.is_empty());
    }

    #[test]
    fn the_run_restarts_its_clock() {
        let mut l = Listen {
            lines: vec!["old".into()],
            t: 12.5,
            out: true,
            heard: Some(9.0),
            ..Default::default()
        };
        arm(&mut l);
        assert_eq!(l.t, 0.0);
        assert!(!l.out);
        assert!(l.heard.is_none());
        assert!(l.lines.is_empty());
    }

    #[test]
    fn the_light_is_a_fixed_horizontal_ramp() {
        // Sentient's halo runs blue -> purple -> pink -> beige from left to
        // right. It never rotates and never changes hue with the run's clock.
        let rect = Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H);
        let sample = |t: f32| match aura(rect, 16.0, 16.0, &run(t, false), 1.0) {
            Node::EdgeGradient { colors, angle, thickness, .. } => (colors, angle, thickness),
            _ => panic!("aura must be an edge gradient"),
        };
        let (c0, angle0, thickness0) = sample(0.5);
        let (c1, angle1, thickness1) = sample(4.0);
        assert_eq!(angle0, 0.0);
        assert_eq!(angle1, 0.0);
        assert_eq!(thickness0, thickness1);
        assert_eq!(c0.len(), c1.len());
        for (a, b) in c0.iter().zip(&c1) {
            assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b), "hue must not travel");
        }
        assert!(c0[0].b > c0[0].r, "left end must be blue");
        assert!(c0[3].r > c0[3].b, "middle must be warm");
    }

    #[test]
    fn the_light_tracks_the_run_state_and_breathes() {
        let rect = Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H);
        let alpha = |l: &Listen| match aura(rect, 16.0, 16.0, l, 1.0) {
            Node::EdgeGradient { colors, .. } => colors[0].a,
            _ => panic!("aura must be an edge gradient"),
        };
        // Past the intro: reading the finished answer (1.0) is brightest,
        // listening (.40) sits over the working dip (.20).
        let listening = Listen {
            t: 2.0,
            ..Default::default()
        };
        let working = Listen {
            t: 2.0,
            heard: Some(0.5),
            ..Default::default()
        };
        let reading = Listen {
            t: 2.0,
            heard: Some(0.5),
            done: true,
            ..Default::default()
        };
        let (l, w, r) = (alpha(&listening), alpha(&working), alpha(&reading));
        assert!(l > w, "{l} vs {w}");
        assert!(r > l, "{r} vs {l}");
        let breath = 0.88
            + 0.12 * (0.5 + 0.5 * (2.0 * std::f32::consts::TAU / BREATHE_SECS).sin());
        assert!((r - 0.93 * breath).abs() < 1e-5, "{r} vs {}", 0.93 * breath);

        // The 3.2 s breath moves the alpha without moving the hue.
        let low = Listen { t: 2.4, ..listening.clone() };
        let high = Listen { t: 4.0, ..listening.clone() };
        assert!(alpha(&high) > alpha(&low));
    }

    #[test]
    fn the_light_fades_up_instead_of_popping() {
        let rect = Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H);
        let alpha = |t: f32| match aura(rect, 16.0, 16.0, &run(t, false), 1.0) {
            Node::EdgeGradient { colors, .. } => colors[0].a,
            _ => panic!("aura must be an edge gradient"),
        };
        assert_eq!(alpha(0.0), 0.0);
        assert!(alpha(0.4) > alpha(0.0));
        assert!(alpha(0.8) > alpha(0.4));
        let expected = (0.38 + 0.55 * 0.4)
            * (0.88 + 0.12 * (0.5 + 0.5 * (0.8 * std::f32::consts::TAU / BREATHE_SECS).sin()));
        assert!((alpha(0.8) - expected).abs() < 1e-5);
    }

    #[test]
    fn the_run_dissolves_instead_of_popping() {
        let full = frame(Some("open the lights"), 1.0);
        let faded = content(
            LISTEN_W,
            LISTEN_H,
            &Listen {
                lines: vec!["open the lights".into()],
                t: 0.0,
                out: true,
                ..Default::default()
            },
            0.25,
        );
        let alpha = |nodes: &[Node]| match &nodes[0] {
            Node::Text { style, .. } => style.color.a,
            _ => panic!("words must be a text node"),
        };
        assert!(alpha(&faded) < alpha(&full));

        let rect = Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H);
        let ring_alpha = |a: f32| match aura(rect, 16.0, 16.0, &run(0.5, false), a) {
            Node::EdgeGradient { colors, .. } => colors[0].a,
            _ => panic!("aura must be an edge gradient"),
        };
        assert!(ring_alpha(0.25) < ring_alpha(1.0));
    }

    #[test]
    fn the_answer_types_itself_in_and_the_pill_widens_to_fit() {
        let mut l = Listen::default();
        answer(&mut l, "battery   87%");
        assert!(l.done);
        assert_eq!(l.lines, vec!["battery 87%".to_string()]);
        assert!(frame(None, 0.0).is_empty());

        let at = |hold: f32| {
            let mut l = l.clone();
            l.hold = hold;
            match content(LISTEN_MAX_W, LISTEN_H, &l, 1.0).first() {
                None => String::new(),
                Some(Node::Text { text, .. }) => text.clone(),
                Some(_) => panic!("the answer must be a text node"),
            }
        };
        // Nothing before the clock starts, a share partway, the whole line
        // once the typing beat is over — and never more than the line.
        assert_eq!(at(0.0), "");
        let mid = at(TYPE_SECS * 0.5);
        assert!(!mid.is_empty() && "battery 87%".starts_with(&mid) && mid != "battery 87%");
        assert_eq!(at(TYPE_SECS), "battery 87%");
        assert_eq!(at(TYPE_SECS * 4.0), "battery 87%");

        assert!(width_for("battery", LISTEN_MAX_W) < width_for("battery 87%", LISTEN_MAX_W));
        assert!(width_for("battery 87%", LISTEN_MAX_W) <= LISTEN_MAX_W);
    }

    #[test]
    fn the_words_keep_off_the_capsule_sides() {
        // A long answer clamps the pill to the cap; the text box must still
        // leave the same LEAD at both ends so the glyphs never touch the edge.
        let mut l = Listen::default();
        answer(&mut l, &"word ".repeat(200));
        l.hold = TYPE_SECS;
        let Node::Text { rect, .. } = &content(LISTEN_MAX_W, LISTEN_H, &l, 1.0)[0] else {
            panic!("words must be a text node");
        };
        assert!((rect.x - LEAD).abs() < 0.01, "{rect:?}");
        assert!(
            (rect.w - (LISTEN_MAX_W - LEAD * 2.0)).abs() < 0.01,
            "{rect:?}"
        );
    }
}