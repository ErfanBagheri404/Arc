//! HUD state: transient pill content that replaces the idle pill for a few
//! seconds, then dismisses (Atoll's live-activity behaviour).
//!
//! The service polls cheap Win32 getters on their own thread and publishes a
//! plain snapshot; the app decides when a change is worth showing. Arming and
//! expiry live here, in one clock, so a HUD can never get stuck on screen.

use std::time::{Duration, Instant};

/// How long a HUD stays up after it is armed (Atoll: 3 s for battery).
pub const HUD_DURATION: Duration = Duration::from_secs(3);
/// How long a countdown stays pinned between 1 Hz refreshes. Slack around the
/// re-arm interval, so a slow frame never blanks the pill early.
pub const TIMER_HUD_DURATION: Duration = Duration::from_millis(2_500);

/// What the pill is currently showing instead of the idle dot.
#[derive(Debug, Clone, PartialEq)]
pub enum Hud {
    Battery {
        percent: u8,
        /// Plugged in — draws the bolt and the charging fill.
        charging: bool,
        /// At or below the low threshold: the fill turns amber.
        low: bool,
    },
    Volume {
        percent: u8,
        muted: bool,
    },
    /// A running timer: the pill counts down and stays down until the run ends,
    /// so this one has no expiry — a 15-minute timer cannot be hidden after 3 s.
    Timer {
        remaining: u32,
        running: bool,
    },
    /// Connectivity change: `false` is the offline warning, `true` the recovery
    /// with the network name when the SSID is known.
    Online(bool, Option<String>),
    /// VPN indicator with the tunnel adapter's display name.
    Vpn(Option<String>),
    /// Focus / windowless mode entered or left.
    Focus(bool),
    /// Brightness changed: the OSD number, 0..=100.
    Brightness(u8),
    /// A removable drive appeared (`Some(label)`) or was unplugged (`None`).
    Drive(Option<String>),
    /// A notification banner (NotchStar/TopNotch's toast): the app name, the
    /// title, and the body. Wider than a gauge HUD, two lines, no fraction.
    Notification {
        app: String,
        title: String,
        body: String,
    },
    /// A clipboard copy: the pill bounces and shows the captured text (shortened
    /// with `...` when long). One HUD, not a gauge — the banner track is wide
    /// enough to hold a line of text.
    Copied(String),
}

/// How long the copy banner stays up. It's a confirmation, not a readout:
/// ~1 s, then the pill returns to its previous HUD.
#[allow(dead_code)]
const HUD_COPIED_DURATION: Duration = Duration::from_millis(1_200);

/// Length of the HUD crossfade. 0 = hidden, 1 = shown; a straight ramp
/// because the swap should read as a dissolve, not a bounce.
pub const HUD_FADE_SECS: f32 = 0.18;

/// Time constant of the gauge readout easing toward its value: short enough
/// that a tap reads as immediate, long enough that a held key sweeps.
const GAUGE_EASE_SECS: f32 = 0.09;

/// The 0..=100 readout a HUD carries, if it has one.
fn gauge_target(hud: &Hud) -> Option<f32> {
    match hud {
        Hud::Volume { percent, .. } => Some(f32::from(*percent)),
        Hud::Brightness(pct) => Some(f32::from(*pct)),
        _ => None,
    }
}

/// Battery/AC state, straight from `GetSystemPowerStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Power {
    /// `None` on a machine with no battery (desktop), which must not show 0 %.
    pub percent: Option<u8>,
    /// AC line online: the pill turns green (Atoll's `isPluggedIn`).
    pub plugged: bool,
    /// BatteryFlag's charging bit — AC online *and* actually charging
    /// (Atoll's `isCharging`: the bolt, not just the cord).
    pub charging: bool,
    /// Battery saver engaged (`SYSTEM_POWER_STATUS.SystemStatusFlag`).
    pub saver: bool,
}

/// The HUD layer: at most one HUD at a time, with an expiry.
#[derive(Debug, Default)]
pub struct HudLayer {
    active: Option<(Hud, Instant)>,
    /// Copy of the last HUD, kept on screen while it dissolves out after
    /// expiry (and after a fresh arm replaced its data). Cleared once the
    /// ramp reaches 0.
    fading: Option<Hud>,
    /// Crossfade opacity for the surface, driven by [`Self::advance`].
    pub fade: f32,
    /// Eased 0..=100 readout for the gauge HUDs (volume, brightness). The bar
    /// and the digits trail the new value instead of snapping per key tick.
    gauge: f32,
}

impl HudLayer {
    /// Show `hud`, or refresh its timer if the same HUD is already up (holding
    /// the volume key must not stack timers or flicker the panel).
    ///
    /// A timer HUD is pinned: it survives [`Self::step`] for as long as it runs.
    pub fn arm(&mut self, hud: Hud, now: Instant) {
        // A gauge's new number is a value update, not fresh content: the pill
        // stays up and the readout eases to it, instead of restarting the
        // dissolve on every tick of a held volume key.
        let same_gauge = gauge_target(&hud).is_some()
            && self
                .last_shown()
                .is_some_and(|cur| std::mem::discriminant(&cur) == std::mem::discriminant(&hud));
        // Nothing of this kind was up: seed the readout so the first frame
        // shows the real value instead of sweeping in from the last one.
        if !same_gauge {
            if let Some(t) = gauge_target(&hud) {
                self.gauge = t;
            }
        }
        match &hud {
            Hud::Timer { .. } => {
                self.active = Some((hud, now + TIMER_HUD_DURATION));
            }
            _ => {
                if same_gauge || !self.different(&hud) {
                    // Same content (or the same gauge with a new number):
                    // refresh the timer, keep the surface up.
                    self.active = Some((hud, now + HUD_DURATION));
                } else {
                    // Fresh content: the dissolve restarts from 0, so the new
                    // HUD rises instead of popping over the old one.
                    self.fade = 0.0;
                    self.active = Some((hud, now + HUD_DURATION));
                }
            }
        }
    }

    /// Is `hud` content the app has not shown yet? A live countdown refreshes
    /// every second with a new remaining value; that must count as the SAME
    /// HUD or the surface would blink each tick.
    fn different(&self, hud: &Hud) -> bool {
        match self.active.as_ref() {
            Some((Hud::Timer { running: true, .. }, _)) => !matches!(hud, Hud::Timer { .. }),
            Some((cur, _)) => *cur != *hud,
            None => true,
        }
    }

    /// Show the copy banner for its own (shorter) window.
    #[allow(dead_code)]
    pub fn arm_copied(&mut self, text: String, now: Instant) {
        self.fade = 0.0;
        self.active = Some((Hud::Copied(text), now + HUD_COPIED_DURATION));
    }

    /// Drop the HUD once its timer expires. Returns `true` when it went away,
    /// so the caller knows a repaint is due.
    pub fn step(&mut self, now: Instant) -> bool {
        if let Some((_, until)) = self.active.as_ref() {
            if now < *until {
                return false;
            }
        } else {
            return false;
        }
        // Expiry hands the HUD to the dissolve: the copy stays drawable until
        // the ramp bottoms out, so the pill eases back to idle instead of
        // blanking on the frame the countdown runs out.
        self.fading = self.current();
        self.active = None;
        true
    }

    pub fn current(&self) -> Option<Hud> {
        self.active.as_ref().map(|(h, _)| h.clone())
    }

    /// The HUD the app should paint right now: the armed one, or the copy
    /// still dissolving out.
    pub fn last_shown(&self) -> Option<Hud> {
        self.current().or_else(|| self.fading.clone())
    }

    /// The eased gauge readout (0..=100) for the HUD on screen, or `None` when
    /// that HUD carries no magnitude. The renderer draws both the fill and the
    /// number from this, so they move together.
    pub fn display_pct(&self) -> Option<f32> {
        self.last_shown()
            .as_ref()
            .and_then(gauge_target)
            .map(|_| self.gauge)
    }

    /// Is the crossfade, or the gauge readout, still in flight (needs repaints)?
    pub fn in_flight(&self) -> bool {
        let target = if self.active.is_some() { 1.0 } else { 0.0 };
        self.fade != target || self.gauge_moving()
    }

    fn gauge_moving(&self) -> bool {
        self.last_shown()
            .as_ref()
            .and_then(gauge_target)
            .is_some_and(|t| (t - self.gauge).abs() > 0.01)
    }

    /// Advance the crossfade by `dt` seconds. Returns `true` when it moved,
    /// so the caller repaints while the dissolve runs.
    pub fn advance(&mut self, dt: f32) -> bool {
        let d = (dt / HUD_FADE_SECS).clamp(0.0, 1.0);
        let before = self.fade;
        if self.active.is_some() {
            self.fade = (self.fade + d).min(1.0);
        } else {
            self.fade = (self.fade - d).max(0.0);
            if self.fade == 0.0 {
                self.fading = None;
            }
        }
        // Ease the gauge readout on the same clock: the fill and the digits
        // trail a held key instead of stepping with it.
        let mut moved = self.fade != before;
        if let Some(t) = self.last_shown().as_ref().and_then(gauge_target) {
            let d = (dt / GAUGE_EASE_SECS).clamp(0.0, 1.0);
            let next = self.gauge + (t - self.gauge) * d;
            let next = if (t - next).abs() < 0.25 { t } else { next };
            if next != self.gauge {
                self.gauge = next;
                moved = true;
            }
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bat(p: u8) -> Hud {
        Hud::Battery {
            percent: p,
            charging: false,
            low: false,
        }
    }

    #[test]
    fn a_hud_dismisses_after_its_window() {
        let mut l = HudLayer::default();
        let t0 = Instant::now();
        l.arm(bat(42), t0);
        assert!(l.current().is_some());
        assert!(!l.step(t0 + Duration::from_millis(2999)));
        assert!(l.step(t0 + HUD_DURATION), "expiry must report the change");
        assert!(l.current().is_none());
    }

    #[test]
    fn re_arming_the_same_hud_extends_its_timer() {
        let mut l = HudLayer::default();
        let t0 = Instant::now();
        l.arm(bat(42), t0);
        // Held volume key: re-arm just before expiry...
        l.arm(bat(42), t0 + Duration::from_millis(2900));
        // ...must not expire at the original deadline.
        assert!(!l.step(t0 + Duration::from_millis(3100)));
        assert!(l.current().is_some());
    }

    #[test]
    fn the_gauge_readout_eases_to_its_target() {
        let mut l = HudLayer::default();
        let t0 = Instant::now();
        l.arm(
            Hud::Volume {
                percent: 40,
                muted: false,
            },
            t0,
        );
        // First appearance has nothing to ease from: it shows the real value.
        assert_eq!(l.display_pct(), Some(40.0));
        l.arm(
            Hud::Volume {
                percent: 80,
                muted: false,
            },
            t0 + Duration::from_millis(16),
        );
        assert_eq!(
            l.display_pct(),
            Some(40.0),
            "a live value update must not snap the readout"
        );
        assert!(l.advance(0.016), "a moving readout needs repaints");
        let eased = l.display_pct().unwrap();
        assert!(eased > 40.0 && eased < 80.0, "the readout must trail");
        for _ in 0..120 {
            l.advance(0.016);
        }
        assert_eq!(l.display_pct(), Some(80.0));
    }

    #[test]
    fn a_different_hud_replaces_the_current_one_immediately() {
        let mut l = HudLayer::default();
        let t0 = Instant::now();
        l.arm(bat(42), t0);
        l.arm(
            Hud::Volume {
                percent: 42,
                muted: true,
            },
            t0 + Duration::from_millis(100),
        );
        assert_eq!(
            l.current(),
            Some(Hud::Volume {
                percent: 42,
                muted: true
            })
        );
    }
}
