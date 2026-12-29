//! The listening pill: what the collapsed island shows once "hey arc" lands.
//!
//! Two jobs, both pure:
//! 1. `push_phrase` keeps the newest dictated words as one line, and
//!    `width_for` says how wide the pill must be to show them.
//! 2. `content` draws one frame: the words, centred in the capsule.
//!
//! A run does not open a second surface: it keeps the resting pill's height and
//! widens with the words, so the notch grows sideways to fit the transcript.
//!
//! The edge light is Aurora's: a hue ring hugging the capsule that comes up on
//! the wake, pops (a burst: thickness, brightness and hue speed all spike and
//! decay), and then drifts.

use crate::app::LISTEN_H;
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::ui::{line_height, measure};

/// Breathing room at both ends of the transcript.
const LEAD: f32 = 13.0;

/// The pure advance table under-measures the bundled Inter by a few percent at
/// transcript size, so budget extra width: the pill grows past the words and
/// `fitted` cuts early enough that DirectWrite's wider ink still clears LEAD.
const FIT_SLACK: f32 = 1.08;

/// How long the ring takes to come up to full thickness.
const INTRO: f32 = 0.35;

/// Seconds the words and ring stay on screen after the answer lands, before
/// dissolving while the body folds back to the pill on the drop spring.
/// Matches the hover-out spring's settle time (~200 ms).
pub const OUT_SECS: f32 = 0.2;

/// Beat the finished answer stays up before it folds away. The user reads it
/// at a glance, so it gets a real pause, not a flash.
pub const HOLD_SECS: f32 = 3.2;

/// How long the answer takes to type itself in, start to finish. Fixed rather
/// than per character so a long line still finishes well inside the hold.
const TYPE_SECS: f32 = 1.2;

/// Burst decay: the pop is gone within about a second.
const BURST_DECAY: f32 = 3.6;

/// The listening state the pill draws. Owned by the app thread, mirrored into
/// `ViewState` so `build` stays pure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listen {
    /// The newest phrase, unwrapped: the pill widens instead of wrapping.
    pub lines: Vec<String>,
    /// Seconds since the run woke. Drives the intro, the burst and the drift,
    /// and it restarts with every run so the light never continues an older
    /// run's phase. When `out` is set this is the seconds since the run ended.
    pub t: f32,
    /// Run ended: the pill is folding back. The app keeps the slot alive for
    /// `OUT_SECS` so the words and ring fade with the morph instead of
    /// popping out in one frame while the glyph flashes back in.
    pub out: bool,
    /// Answer landed: the pill holds `HOLD_SECS`, then folds away.
    pub done: bool,
    /// Seconds the finished answer has been sitting on screen, so it holds a
    /// beat before dissolving instead of vanishing the moment it lands.
    pub hold: f32,
    /// Run seconds when the final transcript landed: from here the decision is
    /// in flight, and the ring runs the working beat. `None` while the mic is
    /// still open — the ring stays on the calm gear.
    pub heard: Option<f32>,
    /// Spoken-character fraction from the TTS worker (0..1), when a voice is
    /// actually playing this answer. Drives the typewriter so the words land
    /// exactly with the speech instead of on a fixed 1.2 s clock.
    pub speech: Option<f32>,
}

/// Start a run: the clock restarts, so the intro and the burst always play
/// from the wake instead of picking up where the previous run left off.
pub fn arm(listen: &mut Listen) {
    listen.t = 0.0;
    listen.out = false;
    listen.lines.clear();
    listen.done = false;
    listen.hold = 0.0;
    listen.heard = None;
    listen.speech = None;
}

/// The run's answer replaces the transcript and types itself in over
/// `TYPE_SECS`; `hold` is both the typing clock and the reading beat.
pub fn answer(listen: &mut Listen, text: &str) {
    push_phrase(&mut listen.lines, text);
    listen.done = true;
    listen.hold = 0.0;
    listen.out = false;
    listen.speech = None;
}

/// Hue travel on the calm gear, in turns of the ring per second: the light
/// drifts, so the ring reads as alive instead of spinning.
const SLOW: f32 = 0.30;

/// The brisk gear of the working beat, about twice the calm one: the change of
/// pace is unmistakable and still slow enough for the eye to follow the hues.
const FAST: f32 = 0.65;

/// The working beat: this long brisk, then this long calm, on repeat, from the
/// moment the transcript lands until the answer does.
const WORK_FAST: f32 = 2.0;
const WORK_SLOW: f32 = 1.0;
const BEAT: f32 = WORK_FAST + WORK_SLOW;

/// Radians of gradient rotation per turn of hue travel: one clock, so the
/// ring's spin and its colours quicken and slow as a single motion.
const SPIN_PER_TURN: f32 = 4.42;

/// Hue travel in turns, warped by the run's state: calm under the mic, the
/// 2 s brisk / 1 s calm beat while the decision runs, calm again under the
/// finished answer — an open mic, a thinking model and a landed answer each
/// look like themselves. The gears are integrated rather than `speed * t`:
/// switching one mid-run must move the light, not jump it.
fn travel(t: f32, heard: Option<f32>, hold: f32, done: bool) -> f32 {
    // The answer stops the beat: the calm gear alone from the landing on.
    let t = if done { t - hold } else { t };
    // Never heard: the mic was open the whole run, so calm the whole run.
    let heard = heard.unwrap_or(f32::INFINITY);
    let mut w = SLOW * t.min(heard);
    if t > heard {
        let d = t - heard;
        let cycles = (d / BEAT).floor();
        let rem = d - cycles * BEAT;
        w += cycles * (FAST * WORK_FAST + SLOW * WORK_SLOW)
            + FAST * rem.min(WORK_FAST)
            + SLOW * (rem - WORK_FAST).max(0.0);
    }
    if done {
        w += SLOW * hold;
    }
    w
}

/// Sentient's AI spectrum (`GlowHalo.stops`), the same ring the website logo
/// spins: warm yellow -> orange -> red -> pink -> purple -> indigo -> blue,
/// wrapping back to the yellow.
const GLOW: [Rgba; 7] = [
    Rgba::rgb(0.992, 0.886, 0.639), // #fde2a3
    Rgba::rgb(1.000, 0.557, 0.235), // #ff8e3c
    Rgba::rgb(1.000, 0.275, 0.275), // #ff4646
    Rgba::rgb(0.910, 0.220, 0.561), // #e8388f
    Rgba::rgb(0.608, 0.282, 0.831), // #9b48d4
    Rgba::rgb(0.424, 0.361, 0.898), // #6c5ce5
    Rgba::rgb(0.290, 0.565, 0.886), // #4a90e2
];

/// The spectrum at `phase` (0..1 around the ring), blended between the two
/// nearest stops and wrapping blue back into yellow at the seam.
fn glow(phase: f32) -> Rgba {
    let n = GLOW.len() as f32;
    let x = phase.rem_euclid(1.0) * n;
    let i = x.floor() as usize % GLOW.len();
    let f = x - x.floor();
    let a = GLOW[i];
    let b = GLOW[(i + 1) % GLOW.len()];
    Rgba::rgb(
        a.r + (b.r - a.r) * f,
        a.g + (b.g - a.g) * f,
        a.b + (b.b - a.b) * f,
    )
}

/// Aurora ring hugging the pill's rounded edge. A Gaussian halo falls off
/// inward from the band, and the run's clock plays the intro, the burst and
/// the drift, so the light travels instead of sitting still. The drift's pace
/// follows the run's state: calm, then a working beat, then calm again.
/// Aurora ring hugging the pill's rounded edge. A Gaussian halo falls off
/// inward from the band, and the run's clock plays the intro, the burst and
/// the drift, so the light travels instead of sitting still. The drift's pace
/// follows the run's state: calm, then a working beat, then calm again.
pub fn aura(rect: Rect, top_r: f32, bottom_r: f32, listen: &Listen, alpha: f32) -> Node {
    const STOPS: usize = 7;
    let t = listen.t;
    let done = listen.done;
    // Intro: the ring comes up on the wake, ease-out, from a dim half band.
    let p = (t / INTRO).clamp(0.0, 1.0);
    let intro = 0.55 + 0.45 * (1.0 - (1.0 - p).powi(3));
    // Burst: the wake pops the ring — thicker, brighter, faster hue. The
    // finished answer holds a share of it: the burst is long gone by the time
    // the run lands, and a cold ring under the answer's white words read as the
    // glow dropping out.
    let burst = (-t * BURST_DECAY).exp().max(if done { 0.5 } else { 0.0 });
    let w = travel(t, listen.heard, listen.hold, done);
    let phase = w + 1.4 * burst;
    let colors = (0..STOPS)
        .map(|i| {
            let ph = (i as f32 / (STOPS - 1) as f32 + phase).rem_euclid(1.0);
            let mut c = glow(ph);
            // The burst burns the ring hot before it cools back down.
            let hot = 0.35 * burst;
            c.r = c.r + (1.0 - c.r) * hot;
            c.g = c.g + (1.0 - c.g) * hot;
            c.b = c.b + (1.0 - c.b) * hot;
            Rgba {
                a: (0.92 * intro * alpha).min(1.0),
                ..c
            }
        })
        .collect();
    Node::EdgeGradient {
        rect,
        radii: CornerRadii {
            top_left: top_r,
            top_right: top_r,
            bottom_right: bottom_r,
            bottom_left: bottom_r,
        }
        .clamped(rect.w, rect.h),
        thickness: (1.6 * intro * (1.0 + 1.6 * burst)).clamp(0.0, 7.0),
        angle: w * SPIN_PER_TURN,
        colors,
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
    (text_w(phrase) + LEAD * 2.0).min(cap)
}

/// Conservative width of one transcript line: the UI's advance table plus the
/// slack the renderer's real face needs.
fn text_w(line: &str) -> f32 {
    measure(line, &style()) * FIT_SLACK
}

/// The longest prefix of `line` that fits `w`, with an ellipsis when it had to
/// cut. Smallest-first: the pill is already as wide as the screen allows, so a
/// phrase past that loses letters, never the screen edge.
fn fitted(line: &str, w: f32) -> String {
    if text_w(line) <= w {
        return line.to_string();
    }
    let mut chars: Vec<char> = line.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let mut cut: String = chars.iter().collect();
        cut.push('…');
        if text_w(&cut) <= w {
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
        // With a voice playing, reveal exactly what has been spoken; without
        // one, keep the old fixed type-in clock.
        let frac = listen
            .speech
            .unwrap_or((listen.hold / TYPE_SECS).clamp(0.0, 1.0))
            .clamp(0.0, 1.0);
        let n = (frac * chars.len() as f32).ceil() as usize;
        chars[..n.min(chars.len())].iter().collect::<String>()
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

    /// A run at `t` with nothing else set — the ring only needs the clock and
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
        for (i, stop) in GLOW.iter().enumerate() {
            let c = glow(i as f32 / GLOW.len() as f32);
            for (got, want) in [(c.r, stop.r), (c.g, stop.g), (c.b, stop.b)] {
                assert!((got - want).abs() < 1e-6, "stop {i}: {got} vs {want}");
            }
        }
        // Blue wraps back into yellow, not black.
        let seam = glow(6.5 / GLOW.len() as f32);
        assert!(seam.r > GLOW[6].r && seam.b < GLOW[6].b);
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
    }

    #[test]
    fn the_ring_pops_on_the_wake_and_then_settles() {
        let rect = Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H);
        let thickness = |t: f32| match aura(rect, 16.0, 16.0, &run(t, false), 1.0) {
            Node::EdgeGradient { thickness, .. } => thickness,
            _ => panic!("aura must be an edge gradient"),
        };
        // The burst is at its peak right after the wake and decays away.
        assert!(thickness(0.05) > thickness(0.6), "burst must decay");
        assert!(thickness(0.05) > thickness(2.0), "burst must swell");
        // The intro brings the band up to its resting thickness.
        assert!(thickness(0.35) > thickness(0.0), "intro must grow");
        assert!(
            (thickness(2.0) - 1.6).abs() < 2e-2,
            "resting rim must stay at 1.6px"
        );
        // The finished answer holds the glow: the ring may cool while the run
        // is still listening, never while the answer is on screen.
        let held = match aura(rect, 16.0, 16.0, &run(2.0, true), 1.0) {
            Node::EdgeGradient { thickness, .. } => thickness,
            _ => panic!("aura must be an edge gradient"),
        };
        assert!(held > thickness(2.0) * 1.4, "{held} vs {}", thickness(2.0));

        let Node::EdgeGradient {
            rect: r,
            radii,
            colors,
            ..
        } = aura(rect, 16.0, 16.0, &run(0.5, false), 1.0)
        else {
            panic!("aura must be an edge gradient");
        };
        assert_eq!((r.w, r.h), (LISTEN_W, LISTEN_H));
        assert_eq!(radii.top_left, 16.0);
        assert!(colors.len() >= 2 && colors.iter().all(|c| c.a > 0.0));

        // The hue keeps travelling once the ring is lit.
        let angle = |t: f32| match aura(rect, 16.0, 16.0, &run(t, false), 1.0) {
            Node::EdgeGradient { angle, .. } => angle,
            _ => panic!("aura must be an edge gradient"),
        };
        assert!(angle(2.0) != angle(0.0));
    }

    #[test]
    fn the_light_stays_calm_under_the_mic() {
        // Mic open the whole run: one steady gear, so the drift reads as
        // listening, not as work already in flight.
        let calm = |t: f32| travel(t, None, 0.0, false);
        assert!((calm(2.0) - 2.0 * SLOW).abs() < 1e-5);
        assert!((calm(9.5) - 9.5 * SLOW).abs() < 1e-5);
    }

    #[test]
    fn the_light_quickens_once_the_transcript_lands() {
        // Landed at 1 s: the next 2 s are brisk, then 1 s calm, on repeat.
        let w = |t: f32| travel(t, Some(1.0), 0.0, false);
        assert!((w(2.0) - w(1.0) - FAST).abs() < 1e-5);
        assert!((w(4.0) - w(3.0) - SLOW).abs() < 1e-5);
        // The beat repeats exactly one period later.
        assert!((w(7.5) - w(4.5) - (FAST * WORK_FAST + SLOW * WORK_SLOW)).abs() < 1e-4);
        // And the brisk leg is visibly quicker than the calm one.
        assert!(w(2.0) - w(1.0) > 1.5 * (w(4.0) - w(3.0)));

        // The ring's spin and its colours ride the same clock.
        let l = Listen {
            t: 3.0,
            heard: Some(1.0),
            ..Default::default()
        };
        match aura(Rect::new(0.0, 0.0, LISTEN_W, LISTEN_H), 16.0, 16.0, &l, 1.0) {
            Node::EdgeGradient { angle, .. } => {
                assert!((angle - travel(3.0, Some(1.0), 0.0, false) * SPIN_PER_TURN).abs() < 1e-4);
            }
            _ => panic!("aura must be an edge gradient"),
        }
    }

    #[test]
    fn the_answer_lands_on_the_calm_gear_without_a_jump() {
        // 4 s in the decision is the brisk leg; holding the beat under the
        // answer would keep the ring racing, so it drops to calm — and the
        // drop must not move the light.
        let before = travel(4.0, Some(1.0), 0.0, false);
        let landed = travel(4.0, Some(1.0), 0.0, true);
        assert!((landed - before).abs() < 1e-5, "landing jumped the light");
        // From the landing on it drifts calm.
        assert!((travel(4.5, Some(1.0), 0.5, true) - landed - 0.5 * SLOW).abs() < 1e-5);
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

    #[test]
    fn spoken_answer_reveals_chars_by_speech_progress() {
        let mut l = Listen {
            lines: vec!["Battery is at 84 percent.".to_string()],
            done: true,
            speech: Some(0.5),
            ..Default::default()
        };
        let n = content(400.0, 40.0, &l, 1.0)
            .into_iter()
            .find_map(|n| match n {
                Node::Text { text, .. } => Some(text),
                _ => None,
            })
            .expect("text");
        let total = l.lines[0].chars().count();
        assert_eq!(n.chars().count(), (total as f32 * 0.5).ceil() as usize);
        // Before any speech fraction, nothing has been revealed yet.
        l.speech = Some(0.0);
        assert!(content(400.0, 40.0, &l, 1.0).is_empty());
        // Finished speech shows the whole line.
        l.speech = Some(1.0);
        let all = content(400.0, 40.0, &l, 1.0)
            .into_iter()
            .find_map(|n| match n {
                Node::Text { text, .. } => Some(text),
                _ => None,
            })
            .unwrap();
        assert_eq!(all, l.lines[0]);
    }
}
