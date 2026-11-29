//! Countdown timer: presets, run state, and the countdown text.
//!
//! Pure — the app thread owns the wall clock and the notification, this only
//! answers "what should the pill show" and "which preset is highlighted".

/// Preset lengths offered in the Timer tab, in seconds.
pub const PRESETS: [u32; 4] = [300, 900, 1500, 3000];

/// The preset a fresh timer sits on (25 min), like the reference.
pub const DEFAULT_PRESET: usize = 2;

/// A preset button's label. Every preset is under an hour, so minutes only.
#[allow(dead_code)]
pub fn preset_label(secs: u32) -> String {
    format!("{} min", secs / 60)
}

/// The running (or idle) countdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    /// Seconds left when running, else 0.
    pub remaining: u32,
    /// The preset this run started from.
    pub preset: usize,
    /// Whether the run is currently ticking.
    pub running: bool,
    /// Length of a typed-in run, in seconds. 0 = use the preset's length.
    pub total: u32,
    /// The user is typing a length into the digits right now.
    pub editing: bool,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            remaining: 0,
            preset: DEFAULT_PRESET,
            running: false,
            total: 0,
            editing: false,
        }
    }
}

impl Timer {
    /// Seconds left, formatted `MM:SS` (or `H:MM:SS` past an hour). An idle
    /// timer shows the selected preset's length, so Start has a visible target.
    pub fn label(&self) -> String {
        // Mid-edit the buffer is the truth, including "empty" (00:00) — the
        // preset fallback below would resurrect the old length and eat the
        // first `0` the user types.
        let total = if self.remaining == 0 && !self.editing {
            self.length()
        } else {
            self.remaining
        };
        let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m:02}:{s:02}")
        }
    }

    /// The duration this run counts down from: a typed length if one was set,
    /// else the selected preset.
    pub fn length(&self) -> u32 {
        if self.total > 0 {
            self.total
        } else {
            PRESETS[self.preset.min(PRESETS.len() - 1)]
        }
    }

    /// Fraction of the run already elapsed, `0.0..=1.0`. The ring draws this.
    #[allow(dead_code)]
    pub fn progress(&self) -> f32 {
        let total = self.length().max(1);
        1.0 - (self.remaining as f32 / total as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_timer_shows_the_selected_preset() {
        assert_eq!(Timer::default().label(), "25:00");
    }

    #[test]
    fn an_empty_edit_shows_zero_not_the_old_length() {
        // Deleting every digit must clear the digits: the preset fallback
        // would otherwise resurrect the value and swallow a leading `0`.
        let t = Timer {
            remaining: 0,
            preset: 2,
            running: false,
            total: 0,
            editing: true,
        };
        assert_eq!(t.label(), "00:00");
        let idle = Timer {
            editing: false,
            ..t
        };
        assert_eq!(idle.label(), "25:00");
    }

    #[test]
    fn a_five_minute_run_counts_down_under_a_minute_first() {
        let t = Timer {
            remaining: 5 * 60 + 7,
            preset: 2,
            running: true,
            total: 0,
            editing: false,
        };
        assert_eq!(t.label(), "05:07");
    }

    #[test]
    fn a_run_past_an_hour_gains_the_hour_field() {
        let t = Timer {
            remaining: 3600 + 65,
            preset: 3,
            running: true,
            total: 0,
            editing: false,
        };
        assert_eq!(t.label(), "1:01:05");
    }

    #[test]
    fn the_ring_fills_as_the_run_elapses() {
        let t0 = Timer {
            remaining: 1500,
            preset: 2,
            running: true,
            total: 0,
            editing: false,
        };
        let t1 = Timer {
            remaining: 750,
            preset: 2,
            running: true,
            total: 0,
            editing: false,
        };
        assert!(t0.progress() < t1.progress());
        assert!(t0.progress() < 0.01 && t1.progress() > 0.49);
    }

    #[test]
    fn a_zero_timer_reads_as_finished() {
        assert!(
            (Timer {
                remaining: 0,
                preset: 0,
                running: false,
                total: 0,
                editing: false,
            }
            .progress())
                >= 1.0
        );
    }

    #[test]
    fn every_preset_labels_in_minutes() {
        assert_eq!(preset_label(300), "5 min");
        assert_eq!(preset_label(1500), "25 min");
    }
}
