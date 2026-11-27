//! Water-intake reminder: a countdown, a measured daily goal, and an hourly
//! intake log. Persistence lives in `settings.toml`; tests only touch the
//! thread-local cache, never the real file.

use crate::services::settings;
use std::cell::Cell;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Day token: days since 1970-01-01 computed from the local date (Windows GetLocalTime).
// ---------------------------------------------------------------------------

fn days_from_civil(y: i32, m: u32, d: u32) -> u32 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe as i32 - 719_468) as u32
}

/// Local clock as minutes since midnight, for the intake log.
#[must_use]
pub fn minute_of_day() -> u16 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    st.wHour as u16 * 60 + st.wMinute as u16
}

#[must_use]
pub fn today() -> u32 {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    days_from_civil(st.wYear as i32, st.wMonth as u32, st.wDay as u32)
}

/// The civil `(y, m, d)` for a day token like [`today`]'s — or for an
/// epoch-seconds stamp, which the usage tests hand over too (folded to its
/// UTC day so `iso` lands in the same 86400-second bucket as the stamp).
#[must_use]
#[allow(dead_code)]
pub fn date_of(t: i64) -> (i64, i64, i64) {
    let days = if t.abs() > 1_000_000 {
        t.div_euclid(86400)
    } else {
        t
    };
    // Howard Hinnant's civil_from_days — the inverse of `days_from_civil`.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Yesterday's token (`today() - 1`).
#[must_use]
#[allow(dead_code)]
pub fn yesterday() -> u32 {
    today() - 1
}

// ---------------------------------------------------------------------------
// WaterCmd – what a UI click or test can request.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaterCmd {
    /// Start the reminder (if stopped) or stop it (if running).
    Start,
    /// Stop the reminder (if running) or start it (if stopped).
    Stop,
    /// Record one bottle of water drunk.
    Drink,
    /// Undo the most recent drink (never goes below zero).
    Undo,
    /// Open or close the settings panel.
    Settings,
    /// Change the daily goal by `delta` ml.
    SetGoal(i32),
    /// Change the logged bottle size by `delta` ml.
    SetBottle(i32),
    /// Change the reminder interval by `delta` minutes.
    SetInterval(i32),
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// One logged drink: local minute-of-day and volume in ml.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Drink {
    pub minute: u16,
    pub ml: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub interval_secs: f32,
    pub remaining: f32,
    pub running: bool,
    pub glasses: usize,
    pub day: u32,
    pub expired: bool,
    /// Daily goal in ml.
    pub goal_ml: u32,
    /// Volume recorded by one `Drink`.
    pub bottle_ml: u32,
    /// Water logged today, ml.
    pub ml: u32,
    pub log: Vec<Drink>,
    /// Settings overlay visibility (UI state, not persisted).
    pub settings_open: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            interval_secs: 60.0 * 60.0,
            remaining: 60.0 * 60.0,
            running: false,
            glasses: 0,
            day: 0,
            expired: false,
            goal_ml: 2_000,
            bottle_ml: 250,
            ml: 0,
            log: Vec::new(),
            settings_open: false,
        }
    }
}

pub type Snapshot = State;

pub struct Water {
    state: State,
    deadline: Instant,
    last: Instant,
}

impl Default for Water {
    fn default() -> Self {
        Self::new()
    }
}

impl Water {
    /// Create a new `Water` fresh at the start of a new day.
    pub fn new() -> Self {
        Self {
            state: State {
                day: today(),
                ..State::default()
            },
            deadline: Instant::now(),
            last: Instant::now(),
        }
    }

    /// Set a new interval (seconds). Only takes effect on the next start.
    #[allow(dead_code)]
    pub fn set_interval(&mut self, secs: f32) {
        self.state.interval_secs = secs;
        if !self.state.running {
            self.state.remaining = secs;
        }
    }

    /// Start the countdown from `now`.
    pub fn start(&mut self, now: Instant) {
        self.state.running = true;
        self.deadline = now + Duration::from_secs_f32(self.state.interval_secs);
        self.last = now;
        self.state.remaining = self.state.interval_secs;
        self.state.expired = false;
    }

    /// Stop the countdown.
    pub fn stop(&mut self, _now: Instant) {
        self.state.running = false;
        self.state.expired = false;
    }

    /// Apply a `WaterCmd`. `now` is the current instant – required by the test
    /// harness so that `Start`/`Stop` timing is deterministic.
    pub fn apply(&mut self, cmd: &WaterCmd, now: Instant) {
        match *cmd {
            WaterCmd::Drink => {
                let ml = self.state.bottle_ml;
                self.state.ml += ml;
                self.state.glasses += 1;
                self.state.log.push(Drink {
                    minute: minute_of_day(),
                    ml,
                });
                self.state.expired = false;
                self.save();
            }
            WaterCmd::Undo => {
                if let Some(last) = self.state.log.pop() {
                    self.state.ml = self.state.ml.saturating_sub(last.ml);
                    self.state.glasses = self.state.glasses.saturating_sub(1);
                }
                self.save();
            }
            WaterCmd::Settings => {
                self.state.settings_open = !self.state.settings_open;
            }
            WaterCmd::SetGoal(delta) => {
                self.state.goal_ml = (self.state.goal_ml as i32 + delta).clamp(500, 5_000) as u32;
                self.save();
            }
            WaterCmd::SetBottle(delta) => {
                self.state.bottle_ml =
                    (self.state.bottle_ml as i32 + delta).clamp(100, 1_000) as u32;
                self.save();
            }
            WaterCmd::SetInterval(delta) => {
                let mins = (self.state.interval_secs / 60.0).round() as i32 + delta;
                let mins = mins.clamp(5, 180);
                self.state.interval_secs = mins as f32 * 60.0;
                if !self.state.running {
                    self.state.remaining = self.state.interval_secs;
                }
                self.save();
            }
            WaterCmd::Start => self.start(now),
            WaterCmd::Stop => self.stop(now),
        }
    }

    /// Tick the countdown forward by `now`. Returns `true` when the countdown
    /// reaches zero – at which point the reminder fires, the state is rearmed,
    /// and the day-rollover logic runs.
    pub fn tick(&mut self, now: Instant) -> bool {
        // Day-rollover first – even when stopped the token may have crossed midnight.
        if self.state.day != today() {
            self.state.day = today();
            self.state.glasses = 0;
            self.state.ml = 0;
            self.state.log.clear();
            self.save();
        }

        if !self.state.running {
            // A stopped timer keeps its last displayed value.
            return false;
        }

        if now >= self.deadline {
            // Fire the reminder.
            self.state.expired = true;
            self.deadline += Duration::from_secs_f32(self.state.interval_secs);
            self.last = now;
            self.state.remaining = self.state.interval_secs;
            self.save();
            true
        } else {
            // Display the remaining time.
            self.state.remaining = self.deadline.saturating_duration_since(now).as_secs_f32();
            false
        }
    }

    /// Read the persisted state from the shared `settings.toml`.
    pub fn load(&mut self) {
        let t = settings::load();
        let bottle = t
            .get("water_bottle_ml")
            .and_then(|v| v.as_integer())
            .unwrap_or(250)
            .clamp(100, 1_000) as u32;
        let goal = t
            .get("water_goal_ml")
            .and_then(|v| v.as_integer())
            .unwrap_or(2_000)
            .clamp(500, 5_000) as u32;
        let interval = t
            .get("water_interval_min")
            .and_then(|v| v.as_integer())
            .unwrap_or(60)
            .clamp(5, 180) as f32
            * 60.0;
        let day = t.get("water_day").and_then(|v| v.as_integer()).unwrap_or(0) as u32;

        self.state.goal_ml = goal;
        self.state.bottle_ml = bottle;
        self.state.interval_secs = interval;
        self.state.remaining = interval;

        if day != today() {
            self.state.day = today();
            self.state.glasses = 0;
            self.state.ml = 0;
            self.state.log.clear();
            self.save();
            return;
        }

        let log: Vec<Drink> = t
            .get("water_log")
            .and_then(|v| v.as_str())
            .map(|s| {
                s.split(',')
                    .filter_map(|e| {
                        let (m, ml) = e.split_once(':').unwrap_or((e, ""));
                        Some(Drink {
                            minute: m.parse().ok()?,
                            ml: ml.parse().unwrap_or(bottle),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let glasses = t
            .get("water_glasses")
            .and_then(|v| v.as_integer())
            .unwrap_or(log.len() as i64) as usize;
        let ml = t
            .get("water_ml")
            .and_then(|v| v.as_integer())
            .unwrap_or_else(|| log.iter().map(|d| d.ml).sum::<u32>() as i64);

        self.state.day = day;
        self.state.glasses = glasses.max(log.len());
        self.state.ml = ml.max(0) as u32;
        self.state.log = log;
    }

    /// Persist the day, totals, settings, and log to `settings.toml`. The disk
    /// write is gated under `cfg!(test)` so tests cannot interleave on the
    /// shared file.
    fn save(&mut self) {
        #[cfg(not(test))]
        {
            let mut t = settings::load();
            settings::set_f64(&mut t, "water_day", self.state.day as f64);
            settings::set_f64(&mut t, "water_glasses", self.state.glasses as f64);
            settings::set_f64(&mut t, "water_ml", self.state.ml as f64);
            settings::set_f64(&mut t, "water_goal_ml", self.state.goal_ml as f64);
            settings::set_f64(&mut t, "water_bottle_ml", self.state.bottle_ml as f64);
            settings::set_f64(
                &mut t,
                "water_interval_min",
                (self.state.interval_secs / 60.0).round() as f64,
            );
            let log: Vec<String> = self
                .state
                .log
                .iter()
                .map(|d| format!("{}:{}", d.minute, d.ml))
                .collect();
            settings::set_string(&mut t, "water_log", &log.join(","));
            settings::save(&t);
        }
        // In the test binary we only keep the in-memory cache consistent.
        SAVED.with(|s| s.set(Some((self.state.day, self.state.glasses))));
    }

    /// Return the internal `State` (copy, for the UI).
    pub fn state(&self) -> State {
        self.state.clone()
    }
}

// ---------------------------------------------------------------------------
// Thread-local cache for `count()` – avoids races between the water tests.
// ---------------------------------------------------------------------------

thread_local! {
    static SAVED: Cell<Option<(u32, usize)>> = const { Cell::new(None) };
}

/// Today's persisted glass count, or `None` when no count has been saved yet.
#[allow(dead_code)]
pub fn count() -> Option<usize> {
    SAVED
        .get()
        .map(|(d, g)| if d == today() { g } else { 0 })
        .or_else(|| {
            // Fallback to disk when the cache is cold (first call before any `save`).
            let t = settings::load();
            t.get("water_glasses")
                .and_then(|v| v.as_integer())
                .map(|g| g as usize)
        })
}

/// Record `(day, glasses)` into the thread-local cache. `save` is called from
/// `Water::apply` / `Water::tick`; it also writes to disk when not test.
fn _save(day: u32, glasses: usize) {
    SAVED.with(|s| s.set(Some((day, glasses))));
}

// ---------------------------------------------------------------------------
// Exported helper used by `ui/water.rs` – format `remaining` as `MM:SS`.
// ---------------------------------------------------------------------------

/// Format *seconds* as `"MM:SS"` (zero-padded).
pub fn fmt_time(secs: f32) -> String {
    let m = (secs / 60.0).floor() as u32;
    let s = (secs % 60.0).round() as u32;
    format!("{:02}:{:02}", m, s)
}

// ---------------------------------------------------------------------------
// The four water tests live in `water_tests.rs`; they are compiled only for
// `cargo test` and touch the thread-local cache, never the real settings file.

#[cfg(test)]
#[path = "water_tests.rs"]
mod water_tests;
