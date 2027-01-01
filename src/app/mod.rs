//! App layer: state machine + frame loop + event routing.
//!
//! Owns the run loop. The loop is *dirty-frame driven*: it renders only when state
//! changed or a spring is mid-flight, and parks otherwise. Idle cost must be zero
//! presents and ~0% CPU — that budget is a release gate (docs/05 §9).

pub mod hud;
mod state;
pub mod timer;

#[allow(unused_imports)] // LISTEN_W is the tests' yardstick
pub use state::{IslandState, LISTEN_H, LISTEN_MAX_W, LISTEN_W};

use std::time::{Duration, Instant};

use crate::core::anim::{Spring, SpringConfig};
use crate::platform::settings_window::{self, SettingsEvent, SettingsWindow};
use crate::platform::{Event, Overlay, Renderer};
use crate::services::answers;
use crate::services::audio::{self, Audio};
use crate::services::calendars::Calendar;
use crate::services::camera::{self, Camera};
use crate::services::clipboard::Clipboard;
use crate::services::downloads;
use crate::services::media::Media;
use crate::services::metrics::Sampler;
use crate::services::net::{self, NetState};
use crate::services::power;
use crate::services::processes::Processes;
use crate::services::shelf::Shelf;
use crate::services::status;
use crate::services::weather::Weather;
use crate::services::{pet, settings};
use crate::ui;
use hud::Hud;
use std::path::PathBuf;
use timer::{Timer, PRESETS};
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Apply a Settings sheet click and persist it. Sheet clicks are how the user
/// reaches every knob now, so the view carries the mirrored state (pet on/off,
/// name, size, notch color) and the caller repaints from it. Every knob writes
/// to `settings.toml` immediately — settings are read at boot, so a change that
/// was not written would not survive a restart.
///
/// Returns the newly configured pet slug when the equipped pet changed, so the
/// caller can keep its boot-time copy in sync with what was just written —
/// `None` for every other action.
fn apply_settings_action(
    action: &ui::settings::Action,
    pet: &mut pet::PetState,
    pet_on: &mut bool,
    clip: &Clipboard,
    view: &mut ui::ViewState,
) -> Option<String> {
    let mut t = settings::load();
    let equipped = match action {
        ui::settings::Action::PetToggle => {
            *pet_on = !*pet_on;
            settings::set_bool(&mut t, "pet_enabled", *pet_on);
            view.pet_on = *pet_on;
            None
        }
        ui::settings::Action::Equip(slug) => {
            pet.reload(slug);
            pet::set_equipped(slug);
            settings::set_string(&mut t, "pet_slug", slug);
            Some(slug.clone())
        }
        ui::settings::Action::Install(slug) => {
            pet::request_install(slug);
            None
        }
        ui::settings::Action::Remove(slug) => {
            pet::request_uninstall(slug);
            None
        }
        ui::settings::Action::NotchColor(i) => {
            if let Some(color) = ui::settings::NOTCH_SWATCHES.get(*i) {
                // The swatch is stored as the hex it came from, so a restart
                // restores exactly the color that was clicked.
                settings::set_string(&mut t, "notch_bg", &color.to_hex());
                view.notch_bg = *color;
            }
            None
        }
        ui::settings::Action::Section(_)
        | ui::settings::Action::SearchFocus
        | ui::settings::Action::ClearSearch
        | ui::settings::Action::SearchHit(_) => None,
        ui::settings::Action::ClipToggle => {
            let next = !clip.enabled();
            clip.set_enabled(next);
            settings::set_bool(&mut t, "clip_enabled", next);
            view.clip_enabled = next;
            None
        }
        ui::settings::Action::AccentProgressToggle => {
            let next = !view.accent_progress;
            settings::set_bool(&mut t, "accent_progress", next);
            view.accent_progress = next;
            None
        }
        ui::settings::Action::DockFixedToggle => {
            let next = !view.dock_fixed;
            settings::set_bool(&mut t, "dock_fixed", next);
            view.dock_fixed = next;
            None
        }
        ui::settings::Action::VizToggle => {
            view.viz_off = !view.viz_off;
            settings::set_bool(&mut t, "viz_enabled", !view.viz_off);
            None
        }
        ui::settings::Action::AmbientToggle => {
            view.ambient_off = !view.ambient_off;
            settings::set_bool(&mut t, "ambient_enabled", !view.ambient_off);
            None
        }
        ui::settings::Action::AutostartToggle => {
            let next = !view.autostart;
            crate::platform::registry::set_autostart(next);
            // Reflect what the registry actually holds, not what was asked for.
            view.autostart = crate::platform::registry::autostart_enabled();
            None
        }
        ui::settings::Action::PetScaleDown | ui::settings::Action::PetScaleUp => {
            let up = matches!(action, ui::settings::Action::PetScaleUp);
            let step = ui::settings::SCALE_STEP * if up { 1.0 } else { -1.0 };
            let next = ui::settings::scale_snapped(settings::get_f64(&t, "pet_scale", 1.0) + step);
            settings::set_f64(&mut t, "pet_scale", next);
            // The view carries the offset from neutral, not the absolute size,
            // so `ViewState::default()` already reads as the un-zoomed pet.
            view.pet_zoom = (next - 1.0) as f32;
            None
        }
        ui::settings::Action::TtsToggle => {
            let next = !view.tts_on;
            settings::set_bool(&mut t, "tts_enabled", next);
            view.tts_on = next;
            if !next {
                crate::services::tts::stop();
            }
            None
        }
        ui::settings::Action::TtsSpeedDown | ui::settings::Action::TtsSpeedUp => {
            let up = matches!(action, ui::settings::Action::TtsSpeedUp);
            let step = ui::settings::TTS_SPEED_STEP * if up { 1.0 } else { -1.0 };
            let next =
                ui::settings::tts_speed_snapped(settings::get_f64(&t, "tts_speed", 1.0) + step);
            settings::set_f64(&mut t, "tts_speed", next);
            crate::services::tts::set_speed(next as f32);
            None
        }
        ui::settings::Action::VoiceInstall(id) => {
            crate::services::tts::install(id);
            None
        }
        ui::settings::Action::VoiceRemove(id) => {
            crate::services::tts::remove(id);
            if view.tts_voice == *id {
                view.tts_voice.clear();
                settings::set_string(&mut t, "tts_voice", "");
                crate::services::tts::stop();
            }
            None
        }
        ui::settings::Action::VoiceEquip(id) => {
            if crate::services::tts::is_installed(id) {
                crate::services::tts::stop();
                view.tts_voice = id.clone();
                settings::set_string(&mut t, "tts_voice", id);
            }
            None
        }
    };
    settings::save(&t);
    equipped
}

/// The notch body background color from settings. Falls back to the notch's
/// historical black for a missing or hand-mangled value: a settings file that
/// was edited by hand must not surface as a color nobody picked.
fn notch_bg_from(table: &toml::Table) -> crate::core::geom::Rgba {
    crate::core::geom::Rgba::parse_hex(&settings::get_string(table, "notch_bg", ""))
        .unwrap_or(crate::core::geom::Rgba::BLACK)
}

/// Freeze a shelf tile's last on-screen cell as delete dust before the
/// service drops it. The rect comes from the same layout `ui::build` last
/// drew, so the dissolve starts exactly where the card sat.
fn spawn_shelf_dust(view: &mut ui::ViewState, path: &str) {
    let count = view.shelf.len();
    let Some(index) = view.shelf.iter().position(|item| item.path == path) else {
        return;
    };
    let top = ui::row_band_top();
    let aspect = ui::shelf::feed_aspect(view.camera_frame.as_ref().map(|v| &v[..]));
    let Some(rect) = ui::shelf::tile_rect(
        view.island_width,
        view.island_height,
        top,
        count,
        view.shelf_page,
        index,
        aspect,
    ) else {
        return;
    };
    let with_label = ui::shelf::labels_shown(
        view.island_width,
        view.island_height,
        top,
        count,
        view.shelf_page,
        aspect,
    );
    let item = view.shelf[index].clone();
    view.shelf_dust
        .push(ui::shelf::Dust::new(rect, item, with_label));
}

/// End a listening run without cutting its words and ring off mid-paint. The
/// pill's collapse spring needs ~220 ms to settle; keeping the slot alive for
/// that long lets the words fade on the same curve instead of flashing the
/// glyph back over a still-wide pill.
/// Launch one desktop utility, wherever its icon lives (Home circles or the
/// Clipboard toolbar). Returns whether a tool started, so the caller can fold
/// the panel out of the way.
fn launch_tool(tool: ui::tools::Hit) -> bool {
    use crate::services::tools;
    use ui::tools::Hit;
    match tool {
        Hit::QuickLaunch => tools::quick_launch(),
        Hit::Draw => tools::draw(),
        Hit::TextExtractor => tools::text_extractor(),
        Hit::Qr => tools::qr_code(),
        Hit::Lens => tools::lens(),
        Hit::FontDetector => tools::font_detector(),
    }
}

fn mark_listen_out(view: &mut ui::ViewState) {
    if let Some(l) = view.listen.as_mut() {
        l.out = true;
        l.t = 0.0;
    }
}

/// Window-local settings state: what the search box holds, what the pointer is
/// over, and the two animation clocks (hover fade + tab reveal).
#[derive(Default)]
struct SettingsUi {
    search: String,
    focus: bool,
    caret: bool,
    hover: Option<ui::settings::Action>,
    hover_t: f32,
    tab_t: f32,
}

/// Build the Settings sheet's state for one paint: the knobs' current values
/// plus the gallery the user is actually looking at.
fn settings_model(
    pet_on: bool,
    pet_slugs: &[String],
    equipped: Option<String>,
    view: &ui::ViewState,
    gallery: pet::GallerySnapshot,
    scroll: f32,
    section: usize,
    sui: &SettingsUi,
) -> ui::settings::Model {
    ui::settings::Model {
        pet_on,
        pet_count: pet_slugs.len(),
        equipped,
        notch_bg: view.notch_bg,
        knob_t: view.knob_t,
        pet_scale: settings::get_f64(&settings::load(), "pet_scale", 1.0),
        tts_speed: crate::services::tts::speed(),
        tts_equipped: if view.tts_voice.is_empty() {
            None
        } else {
            Some(view.tts_voice.clone())
        },
        voices: crate::services::tts::snapshot()
            .into_iter()
            .map(|v| ui::settings::VoiceTile {
                id: v.id.to_string(),
                name: v.name.to_string(),
                detail: v.detail.to_string(),
                installed: v.installed,
                busy: v.busy,
            })
            .collect(),
        gallery: Some(gallery),
        scroll,
        section,
        search: sui.search.clone(),
        search_focus: sui.focus,
        caret: sui.caret,
        hover: sui.hover.clone(),
        hover_t: sui.hover_t,
        tab_t: sui.tab_t,
    }
}

/// Hold the Settings sheet's scroll inside its content, so the wheel can never
/// leave the sheet parked past its last row with the window looking empty.
/// Rebuilds the sheet from the caller's already-built model to learn its height,
/// which is cheap (it is pure layout, no I/O) and keeps the two from disagreeing.
/// `content_h` does not depend on the model's scroll, so the caller's value is fine.
fn clamp_settings_scroll(fw: f32, fh: f32, model: &ui::settings::Model, wanted: f32) -> f32 {
    let max = (ui::settings::sheet(fw, fh, model).content_h - fh).max(0.0);
    wanted.clamp(0.0, max)
}

/// The wall-clock runner entry point.
struct Countdown {
    /// Snapshot handed to the UI each frame.
    view: Timer,
    /// When the current second last rolled over.
    last: Instant,
    /// True between a preset click and the run reaching zero.
    running: bool,
    /// Digits typed since the numbers were clicked; `None` = not editing.
    typed: Option<String>,
    /// Snapshot to restore when the edit is abandoned with Escape.
    typed_before: Timer,
    /// Last keystroke; an edit left alone commits instead of eating keys forever.
    typed_at: Instant,
}

/// How long a typed edit survives without a keystroke before it commits.
const EDIT_IDLE: Duration = Duration::from_secs(8);

impl Countdown {
    fn new(now: Instant) -> Self {
        Self {
            view: Timer::default(),
            last: now,
            running: false,
            typed: None,
            typed_before: Timer::default(),
            typed_at: now,
        }
    }

    /// Start (or restart) a run from preset `index`.
    fn start(&mut self, index: usize, now: Instant) {
        let preset = index.min(PRESETS.len() - 1);
        self.view = Timer {
            remaining: PRESETS[preset],
            preset,
            running: true,
            total: 0,
            editing: false,
        };
        self.last = now;
        self.running = true;
    }

    /// Roll the countdown down. Returns `true` on the tick where the run hit
    /// zero, so the caller fires exactly one notification.
    fn step(&mut self, now: Instant) -> bool {
        if self.typed.is_some() && now.duration_since(self.typed_at) > EDIT_IDLE {
            self.end_edit(true);
        }
        if !self.running {
            return false;
        }
        if now.duration_since(self.last) < Duration::from_secs(1) {
            return false;
        }
        self.last = now;
        match self.view.remaining.checked_sub(1) {
            Some(0) | None => {
                self.view.remaining = 0;
                self.view.running = false;
                self.running = false;
                true
            }
            Some(left) => {
                self.view.remaining = left;
                false
            }
        }
    }

    /// Apply a click from the timer column. Returns whether the snapshot
    /// changed, so the caller knows to copy `view` back and repaint.
    fn click(&mut self, hit: crate::ui::timer::Hit, now: Instant) -> bool {
        use crate::ui::timer::Hit;
        // Clicking anywhere but the numbers is a way out of a typed edit.
        if hit != Hit::Digits {
            self.end_edit(true);
        }
        match hit {
            Hit::Preset(i) => self.select(i),
            Hit::Toggle => return self.toggle(now),
            Hit::Reset => self.reset(),
            Hit::Digits => {
                self.edit(now);
                return false;
            }
        }
        true
    }

    /// The numbers were clicked: open a typed edit. Keystrokes arrive through
    /// the platform's low-level relay, never through focus — the island is
    /// `WS_EX_NOACTIVATE` and must stay that way.
    fn edit(&mut self, now: Instant) {
        if self.typed.is_none() {
            self.typed_before = self.view;
            self.typed = Some(String::new());
            crate::platform::window::set_typing(true);
        }
        self.typed_at = now;
        self.running = false;
        self.view.running = false;
        self.view.editing = true;
    }

    /// Close the edit. `keep` commits the typed length; otherwise the pre-edit
    /// snapshot comes back (Escape).
    fn end_edit(&mut self, keep: bool) {
        if self.typed.take().is_some() {
            crate::platform::window::set_typing(false);
            if !keep {
                self.view = self.typed_before;
            }
            self.view.editing = false;
            self.last = Instant::now();
        }
    }

    /// A key relayed while editing. Returns whether it was consumed.
    fn key(&mut self, vk: u32, now: Instant) -> bool {
        if self.typed.is_none() {
            return false;
        }
        self.typed_at = now;
        match vk {
            // Top-row and numpad digits.
            0x30..=0x39 | 0x60..=0x69 => {
                let base = if vk >= 0x60 { 0x60 } else { 0x30 };
                let buf = self.typed.get_or_insert_with(String::new);
                if buf.len() < 4 {
                    buf.push((b'0' + (vk - base) as u8) as char);
                }
                self.apply_typed();
                true
            }
            0x08 => {
                if let Some(buf) = self.typed.as_mut() {
                    buf.pop();
                }
                self.apply_typed();
                true
            }
            0x0D => {
                self.end_edit(true);
                true
            }
            0x1B => {
                self.end_edit(false);
                true
            }
            _ => false,
        }
    }

    /// Paint the typed digits into the countdown: two or fewer digits are
    /// seconds, three or four read as `m:ss` / `mm:ss` (1234 → 12:34).
    fn apply_typed(&mut self) {
        let Some(buf) = self.typed.as_deref() else {
            return;
        };
        let n: u32 = buf.parse().unwrap_or(0);
        let secs = if buf.len() <= 2 {
            n
        } else {
            (n / 100) * 60 + (n % 100).min(59)
        };
        // Zero is a real state while editing: an emptied buffer has to clear
        // the digits, otherwise the last value survives deletion.
        self.view.remaining = secs;
        self.view.total = secs;
    }

    /// Pick a duration without starting it: the digits show the new length so
    /// the Start pill has something to start.
    fn select(&mut self, index: usize) {
        let preset = index.min(PRESETS.len() - 1);
        self.view = Timer {
            remaining: PRESETS[preset],
            preset,
            running: false,
            total: 0,
            editing: false,
        };
        self.running = false;
    }

    /// Start pill: run when idle, pause mid-run, resume a paused one.
    fn toggle(&mut self, now: Instant) -> bool {
        if (self.view.remaining == 0 || self.view.remaining == PRESETS[self.view.preset])
            && !self.running
        {
            self.start(self.view.preset, now);
            return true;
        }
        self.running = !self.running;
        self.view.running = self.running;
        self.last = now;
        true
    }

    /// Reset glyph: back to the selected duration, stopped.
    fn reset(&mut self) {
        self.select(self.view.preset);
    }
}

/// When fully idle, yield this long between message-queue polls instead of spinning.
/// Also the hover-polling cadence: a collapsed island is click-through, so the
/// pointer has to be sampled rather than awaited. 25 ms is under one frame at
/// 40 Hz and still leaves the process ~0% CPU.
const IDLE_POLL: Duration = Duration::from_millis(200);

/// TEMP DEBUG: which site set redraw this iteration.
static DBG_REASON: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const DBG_REASONS: [&str; 37] = [
    "none",
    "vis_toggle",
    "filedrop",
    "pill_toggle",
    "media_cmd",
    "timer_preset",
    "unused6",
    "cal_hit",
    "shelf_hit",
    "settings_hit",
    "tab_click",
    "cursor_moved",
    "cursor_left",
    "key",
    "resize",
    "media_snap",
    "stats_snap",
    "petframe",
    "hud_expire",
    "power",
    "drive",
    "picker",
    "clip_snap",
    "cal_snap",
    "usage_snap",
    "dl_snap",
    "mic",
    "volume",
    "timer_view",
    "timer_zero",
    "timer_run",
    "ctl_hit",
    "hud_fade",
    "camera_state",
    "camera_frame",
    "shelf_menu",
    "shelf_menu_close",
];
/// TEMP DEBUG: microseconds spent in the draw block of the last painted frame.
static DBG_DRAW_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_BUILD_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_PRESENT_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_POLL_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_SVC_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_SLEEP_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_WANT_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_AT_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_SPAWN_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// TEMP DEBUG: where the loop is right now, sampled by a watchdog thread.
pub(crate) static STAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_PARK_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_EV_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_POLLS_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_PRE_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DBG_POST_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn dbg_reason(i: usize) {
    DBG_REASON.fetch_or(1 << i, std::sync::atomic::Ordering::Relaxed);
}
fn dbg_take_reasons() -> String {
    let bits = DBG_REASON.swap(0, std::sync::atomic::Ordering::Relaxed);
    let mut out = Vec::new();
    for (i, name) in DBG_REASONS.iter().enumerate() {
        if bits & (1 << i) != 0 {
            out.push(*name);
        }
    }
    if out.is_empty() {
        "none".to_string()
    } else {
        out.join("+")
    }
}

/// TEMP DEBUG
pub fn dbg_spawn_log(name: &str) {
    use std::io::Write as _;
    if std::env::var("ARC_DBG_LOOP").is_err() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(r"C:\Users\mrenm\AppData\Local\hermes\cache\scratch\arc_dbg.log")
    {
        let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let _ = writeln!(f, "SPAWN {} tid={}", name, tid);
    }
    let _ = name;
}
/// Power-state poll cadence. `GetSystemPowerStatus` is cheap, but there is no
/// change notification worth wiring, and 500 ms is well inside the HUD's 3 s
/// window, so a plug/unplug is never missed.
const POWER_POLL: Duration = Duration::from_millis(500);
/// Connectivity, VPN tunnel, brightness: state, not events — 2 s is plenty
/// and keeps the GetIfTable2 walk off the hot path.
const NET_POLL: Duration = Duration::from_secs(2);
/// One display refresh at 60 Hz. Morph frames are paced to this.
const FRAME_PERIOD: Duration = Duration::from_micros(16_667);
/// Frame cadence for the unsettlingly slow Media mesh drift: 20 fps is plenty
/// for 20–40 s loops and lets the UI thread spend most of each period parked.
const AMBIENT_FRAME_PERIOD: Duration = Duration::from_millis(50);

/// Arm a volume HUD when the master volume or mute state *changes*. Same rule as
/// the battery: the transition is the event, holding the key just extends it.
/// Returns `true` when the layer was armed and a repaint is due.
/// Is either shift key down right now? Modifiers are not delivered as window
/// messages to a click-through overlay, so this is polled at the click.
fn shift_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LSHIFT, VK_RSHIFT, VK_SHIFT,
    };
    // SAFETY: a pure state query, no pointers.
    unsafe {
        [VK_SHIFT, VK_LSHIFT, VK_RSHIFT]
            .iter()
            .any(|k| GetAsyncKeyState(k.0 as i32) < 0)
    }
}

/// Map a Win32 virtual-key code to the character it types on a US layout.
/// Only printable keys reach here — the keyboard relay swallows them while
/// the Clipboard search is focused.
fn vk_char(vk: u32, shift: bool) -> Option<char> {
    let c = match vk {
        0x20 => ' ',
        0x30..=0x39 => {
            if shift {
                match vk {
                    0x30 => ')',
                    0x31 => '!',
                    0x32 => '@',
                    0x33 => '#',
                    0x34 => '$',
                    0x35 => '%',
                    0x36 => '^',
                    0x37 => '&',
                    0x38 => '*',
                    0x39 => '(',
                    _ => return None,
                }
            } else {
                char::from_u32(vk)?
            }
        }
        0x41..=0x5A => {
            let c = char::from_u32(vk)?;
            if shift {
                c
            } else {
                c.to_ascii_lowercase()
            }
        }
        0xBA => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        0xBB => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        0xBC => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        0xBD => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        0xBE => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        0xBF => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        0xC0 => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        0xDB => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        0xDC => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        0xDD => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        0xDE => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        _ => return None,
    };
    Some(c)
}

/// A subscription's display name from its URL: the host, which is what the
/// user recognises. `None` when the clipboard text is not a URL at all.
fn sub_name(url: &str) -> Option<String> {
    let t = url.trim();
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (!host.is_empty() && host.contains('.')).then(|| host.to_string())
}

fn volume_hud(
    a: &audio::AudioState,
    last: &mut Option<(u8, bool)>,
    now: Instant,
    layer: &mut hud::HudLayer,
) -> bool {
    let (Some(percent), Some(muted)) = (a.volume, a.muted) else {
        return false;
    };
    // Zero is already silent. Windows can flip the endpoint mute bit while the
    // volume sits at 0, and treating that as a state change made the HUD
    // re-arm and flash amber on every poll; normalise zero to unmuted.
    let muted = muted && percent > 0;
    // First reading only announces a muted endpoint; a routine 30 % at startup
    // is not news.
    let show = match last.replace((percent, muted)) {
        None => muted,
        Some(prev) => prev != (percent, muted),
    };
    if !show {
        return false;
    }
    layer.arm(hud::Hud::Volume { percent, muted }, now);
    true
}

/// Arm a battery HUD when the power state *changes* to something worth showing.
///
/// Firing on every poll would pin the HUD to the pill forever; the point is the
/// transition (plugged in, unplugged, crossed into low), not the steady state.
/// Returns `true` when the layer was armed and a repaint is due.
fn power_hud(
    p: &power::Power,
    last: &mut Option<power::Power>,
    now: Instant,
    layer: &mut hud::HudLayer,
) -> bool {
    let previous = last.replace(*p);
    // No battery (desktop): nothing to show, and no transition to react to.
    let Some(percent) = p.percent else {
        return false;
    };
    let show = match previous {
        // First reading: only announce a low battery, never a routine 80 %.
        None => power::is_low(Some(percent)),
        Some(prev) => {
            prev.plugged != p.plugged
                || prev.charging != p.charging
                || power::is_low(Some(percent)) != power::is_low(prev.percent)
        }
    };
    if !show {
        return false;
    }
    layer.arm(
        hud::Hud::Battery {
            percent,
            // The bolt and the charging fill mean "charging", not merely AC.
            charging: p.plugged || p.charging,
            low: !p.plugged && power::is_low(Some(percent)),
        },
        now,
    );
    true
}

/// Arm a connectivity HUD when the network state *changes*.
///
/// VPN shows once per tunnel appearance (not every poll), offline shows on
/// loss, online shows on recovery. Same transition rule as `power_hud`: the
/// event is the change, not the steady state.
fn net_hud(
    s: &NetState,
    last: &mut Option<NetState>,
    now: Instant,
    layer: &mut hud::HudLayer,
) -> bool {
    let previous = last.replace(s.clone());
    let hud = match previous {
        // First reading: a connected VPN is worth naming; a plain network isn't.
        None => s.vpn.as_ref().map(|n| hud::Hud::Vpn(Some(n.clone()))),
        Some(prev) => {
            if prev.online && !s.online {
                Some(hud::Hud::Online(false, None))
            } else if !prev.online && s.online {
                Some(hud::Hud::Online(true, s.ssid.clone()))
            } else if prev.vpn != s.vpn {
                Some(hud::Hud::Vpn(s.vpn.clone()))
            } else {
                None
            }
        }
    };
    match hud {
        Some(h) => {
            layer.arm(h, now);
            true
        }
        None => false,
    }
}

/// Virtual-key codes for the two chords Arc speaks: Ctrl+C, Ctrl+V.
const VK_CTRL: u16 = 0x11;
const VK_C: u16 = 0x43;
const VK_V: u16 = 0x56;

/// Carry out one voice decision's effects: every arm is a single service call,
/// so a retrained label set that gains no code still drives the app. Labels
/// `effects_for` does not know arrive as an empty list and never get here.
fn run_effects(
    effects: &[crate::services::actions::Effect],
    audio: &Audio,
    media: &Media,
    timer: &mut Countdown,
    view: &mut ui::ViewState,
    now: Instant,
) {
    use crate::services::actions::Effect;
    for e in effects {
        match e {
            Effect::OpenUri(target) => {
                crate::services::shelf::open_uri(target);
            }
            Effect::OpenOwned(target) => {
                crate::services::shelf::open_uri(target);
            }
            Effect::VolumeSet(pct) => {
                let v = (*pct).min(100);
                audio.set_volume(v);
                view.volume_pct = v;
            }
            Effect::VolumeUp | Effect::VolumeDown => {
                let step: i16 = if matches!(e, Effect::VolumeUp) { 5 } else { -5 };
                let base = audio.snapshot().volume.unwrap_or(50) as i16;
                let v = (base + step).clamp(0, 100) as u8;
                audio.set_volume(v);
                view.volume_pct = v;
            }
            Effect::MuteToggle => {
                let muted = audio.snapshot().muted.unwrap_or(false);
                audio.set_mute(!muted);
            }
            // Brightness goes through the coalescing writer, never the UI
            // thread: DDC is a ~100 ms round-trip per call.
            Effect::BrightnessUp | Effect::BrightnessDown => {
                let step: i16 = if matches!(e, Effect::BrightnessUp) {
                    10
                } else {
                    -10
                };
                let base = crate::services::brightness::cached()
                    .or(view.bright_pct)
                    .unwrap_or(50) as i16;
                let v = (base + step).clamp(0, 100) as u8;
                crate::services::brightness::queue_brightness(v);
                view.bright_pct = Some(v);
            }
            Effect::BrightnessSet(pct) => {
                let v = (*pct).min(100);
                crate::services::brightness::queue_brightness(v);
                view.bright_pct = Some(v);
            }
            // A toggle trusts the radio's last known state; with no reading,
            // "connected SSID" is the honest guess for WiFi, "on" for BT.
            Effect::Wifi(want) => {
                let on = want.unwrap_or_else(|| {
                    !crate::services::net::wifi_requested()
                        .unwrap_or_else(|| crate::services::net::wifi_ssid().is_some())
                });
                crate::services::net::set_wifi(on);
                log::info!("wifi {}", if on { "on" } else { "off" });
            }
            Effect::Bluetooth(want) => {
                let on =
                    want.unwrap_or_else(|| !crate::services::net::bluetooth_on().unwrap_or(false));
                crate::services::net::set_bluetooth(on);
                log::info!("bluetooth {}", if on { "on" } else { "off" });
            }
            Effect::CloseApp => match crate::platform::input::close_foreground() {
                Some(t) => log::info!("closed \"{t}\""),
                None => log::warn!("close_app: nothing closeable in front"),
            },
            Effect::FocusApp(name) => match crate::platform::input::find(name) {
                Some((hwnd, t)) => {
                    crate::platform::input::focus(hwnd);
                    log::info!("focused \"{t}\"");
                }
                None => log::warn!("focus_app: no window matching \"{name}\""),
            },
            Effect::Copy => crate::platform::input::chord(&[VK_CTRL], VK_C),
            Effect::Paste => crate::platform::input::chord(&[VK_CTRL], VK_V),
            Effect::Media(command) => media.send(*command),
            Effect::TimerStart => timer.start(crate::app::timer::DEFAULT_PRESET, now),
            Effect::TimerStop => {
                timer.running = false;
                timer.view.running = false;
            }
            Effect::ShowTab(tab) => view.select_tab(*tab),
            Effect::TypeText(text) => crate::platform::input::type_text(text),
            Effect::ShowSettings => crate::platform::settings_window::request_open(),
            Effect::Run(exe, args) => {
                // CREATE_NO_WINDOW: the child must never flash a console over
                // the notch. Nothing waits on it — rundll32 exits on its own.
                use std::os::windows::process::CommandExt as _;
                let _ = std::process::Command::new(exe)
                    .arg(args)
                    .creation_flags(0x0800_0000)
                    .stdin(std::process::Stdio::null())
                    .spawn();
            }
        }
    }
}

/// Entry point.
/// Write a control-centre slider's value through to its service and mirror it
/// into the view (used by click and drag paths).
fn apply_slider(view: &mut ui::ViewState, audio: &Audio, i: usize, frac: f32) {
    let v = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
    match i {
        0 => {
            audio.set_volume(v);
            view.volume_pct = v;
        }
        1 => {
            // Never touch the panel from the window thread: a drag fires
            // this once per mouse-move and the DDC/WMI round-trip blocks,
            // which is what killed the app mid-drag.
            crate::services::brightness::queue_brightness(v);
            view.bright_pct = Some(v);
        }
        _ => {}
    }
}

pub fn run() -> std::process::ExitCode {
    let Some(mut overlay) = Overlay::new() else {
        log::info!("arc: could not create the overlay window");
        return std::process::ExitCode::FAILURE;
    };
    let Some(mut renderer) = Renderer::new(overlay.hwnd()) else {
        log::info!("arc: could not create the render device chain");
        return std::process::ExitCode::FAILURE;
    };

    if !overlay.hotkey_ok() {
        // Never fatal: the island still works, the user just cannot toggle it
        // from a hotkey (another app owns Ctrl+Shift+A, or a locked-down session
        // refused registration).
        log::warn!("global hotkey Ctrl+Shift+A was not registered; toggle unavailable");
    }

    // The media worker owns its own COM apartment and only publishes plain data,
    // so the UI thread never touches WinRT. Started once for the process.
    // The metrics sampler also runs on its own thread and publishes a plain
    // snapshot; PDH and Win32 reads never happen on the UI thread.
    let stats = Sampler::spawn();
    let media = Media::start();

    // HUD layer + the power reading it reacts to. Owned by the run loop; the UI
    // only ever sees the current HUD through `ViewState`.
    let mut hud = hud::HudLayer::default();
    // Deadline the next morph frame is paced to. Anchored on the first
    let mut last_power = Instant::now() - POWER_POLL;
    let mut last_net = Instant::now() - NET_POLL;
    // The picker's scan result is polled far faster than `NET_POLL`: a scan
    // finishes in about a second and the rows should appear the moment they do.
    let mut last_scan_poll = Instant::now();
    let mut last_bt_poll = Instant::now();
    let mut last_net_state: Option<NetState> = None;
    let mut next_notif = Instant::now();
    let mut last_brightness: Option<u8> = None;
    // drives: outer None = first reading, inner None = nothing plugged in
    let mut last_drive: Option<Option<String>> = None;
    let mut last_power_state: Option<power::Power> = None;
    // Latched slider-drag index: set on LeftDown over a control track, cleared
    // on release. While set, cursor moves write the value straight from the
    // track's x (the 4 px band is too easy to leave mid-gesture).
    let mut sliding: Option<usize> = None;
    // Latched horizontal drag of the clipboard filmstrip: press anchors the
    // scroll offset, movement past a small threshold scrolls 1:1 with a
    // rolling pointer velocity, and the release is swallowed so a drag never
    // counts as a card copy. The release velocity feeds the filmstrip's
    // inertial glide so a flick keeps coasting like a native scroll view.
    #[derive(Clone, Copy)]
    struct ClipDrag {
        start_x: f32,
        start_scroll: f32,
        moved: bool,
        /// Last pointer sample and its instant, plus the low-passed scroll
        /// velocity in logical px/s (positive means content moves left).
        last_x: f32,
        last_time: Instant,
        velocity: f32,
    }
    let mut clip_drag: Option<ClipDrag> = None;
    // Audio (volume / mic) runs on its own worker thread — the COM pointer and
    // 250 ms cadence live there, the app only reads the snapshot.
    let audio = Audio::start();
    let procs = Processes::start();
    let clip = Clipboard::start();
    // The worker's copy counter, so a capture arms the copied HUD exactly
    // once. Primed on start: the clipboard's past state is not this app's
    // copy.
    let mut last_copies = clip.copy_count();
    // DDC/WMI brightness reads hang this thread; poll on a worker.
    crate::services::brightness::start_reader();
    let weather = Weather::new();
    let cals = Calendar::new();
    let usage = crate::services::usage::Usage::new();
    let downloads = downloads::Downloads::new();
    let mut shelf = Shelf::load();
    let mut water = crate::services::water::Water::default();
    water.load();
    let mut water_clock = Instant::now();
    let mut water_acc = 0.0f32;
    let mut last_audio_state: Option<(u8, bool)> = None;

    // Countdown: the app owns the clock, the UI only formats. Kept next to the
    // island state because the run continues while the island is collapsed.
    let mut timer = Countdown::new(Instant::now());
    if std::env::var("ARC_TEST_EDIT").is_ok() {
        // Debug/verification: arm the typed edit with no click, so the key
        // relay can be exercised by synthesised keystrokes alone.
        timer.edit(Instant::now());
        crate::platform::window::set_typing(true);
    }

    let mut state = IslandState::collapsed();
    if std::env::var("ARC_OPEN_SETTINGS").is_ok() {
        // Debug/verification path: open the settings sheet on launch so it can
        // be captured without synthesising the tray click.
        crate::platform::settings_window::request_open();
    }
    if std::env::var("ARC_FORCE_EXPANDED").is_ok() {
        // Debug/verification path: launch already expanded so the panel can be
        // captured without synthesising input the overlay can't see.
        state.open_for_playback();
    }
    // The tab selection and hover persist across frames; everything else the UI
    // needs is derived from the size springs.
    // Control centre is the expanded notch's home: that is the panel a fresh
    // expansion lands on, not last session's tab. `ARC_START_TAB=<n>` overrides
    // it for verification captures, matching `ARC_FORCE_EXPANDED`'s job.
    let mut view = ui::ViewState {
        active_tab: std::env::var("ARC_START_TAB")
            .ok()
            .and_then(|t| t.parse().ok())
            .filter(|&t| t < ui::TABS.len())
            .unwrap_or(ui::HOME_TAB),
        ..Default::default()
    };
    // The view starts empty and is only refreshed on drop/unpin, so the
    // persisted shelf must be seeded here or a pin made in the last session
    // draws nothing on the next launch.
    view.set_shelf(shelf.items().to_vec(), false);
    // Interactive controls use the native iOS-style spring (snappy with a
    // light bounce) rather than the softer generic transition.
    view.ctl_hover.set_config(SpringConfig::IOS);
    for spring in &mut view.ctl_fill {
        spring.set_config(SpringConfig::IOS);
    }
    view.water = water.state();
    // Seed the Water tab's motion to the loaded day: a restart with drinks
    // already logged must start split, not animate the pills apart, and the
    // chart bars must not grow from zero on the first frame.
    view.water_motion
        .actions
        .snap(if view.water.log.is_empty() { 0.0 } else { 1.0 });
    view.water_motion.sheet.snap(0.0);
    view.water_motion
        .run
        .snap(if view.water.running { 1.0 } else { 0.0 });
    view.water_motion.bars = ui::water::bars(&view.water);
    if let Ok(text) = std::env::var("ARC_TTS_SAY") {
        // Debug/verification: speak a line on launch, no mic/LLM needed. With
        // ARC_TTS_DEBUG=1 the worker logs synth timings to arc.log.
        let voice = std::env::var("ARC_TTS_VOICE").unwrap_or_else(|_| "heart".to_string());
        crate::services::tts::speak(&text, &voice);
    }
    if std::env::var("ARC_DBG_LISTEN").is_ok() {
        // Debug/verification: hold the listening pill open so its edge can be
        // captured without a live mic run.
        // A sample phrase so the demo shows the pill's centred transcript at
        // the width a real answer gives it, not the resting pill's width.
        let line = "opening microsoft visual studio code and searching the web";
        state.set_listen(true);
        state.set_listen_w(ui::listen::width_for(line, LISTEN_MAX_W));
        view.listen = Some(ui::listen::Listen {
            lines: vec![line.into()],
            ..Default::default()
        });
    }
    let mut settings_win: Option<SettingsWindow> = None;
    let mut settings_dirty = false;
    // Settings-sheet knob springs (pet / clip / accent / dock) and the media
    // cover's crossfade spring — stepped with the frame, retargeted from live
    // state.
    let mut knob_springs: [Spring; 8] =
        std::array::from_fn(|_| Spring::new(0.0, SpringConfig::GENERIC));
    // Settings window animation clocks: hover fade and the tab-switch reveal.
    let mut hover_s = Spring::new(0.0, SpringConfig::GENERIC);
    let mut tab_s = Spring::new(1.0, SpringConfig::GENERIC);
    let mut settings_ui = SettingsUi {
        tab_t: 1.0,
        ..Default::default()
    };
    let mut last_caret_blink = Instant::now();
    let mut art_fade = Spring::new(1.0, SpringConfig::SWAP);
    // Media's cover wash joins and leaves with the tab instead of snapping.
    // Target is retargeted from `view.active_tab` on every frame.
    let mut media_bg_s = Spring::new(0.0, SpringConfig::SWAP);
    // The idle-notch pet: settings decide whether it shows and which petdex
    // install it uses. Only the selected sheet is read and interned; the
    // Settings picker needs the install count and the current name, nothing more.
    let boot = settings::load();
    let mut pet = pet::PetState::default();
    let mut pet_on = settings::get_bool(&boot, "pet_enabled", true);
    let mut pet_slug = settings::get_string(&boot, "pet_slug", "");
    let mut pet_slugs = pet::installed();
    pet.reload(&pet_slug);
    view.pet_on = pet_on;
    view.notch_bg = notch_bg_from(&boot);
    view.pet_zoom =
        (ui::settings::scale_snapped(settings::get_f64(&boot, "pet_scale", 1.0)) - 1.0) as f32;
    view.accent_progress = settings::get_bool(&boot, "accent_progress", false);
    // Dock Mode survives restarts; the tile's "Peek"/"Fixed" reads it.
    view.dock_fixed = settings::get_bool(&boot, "dock_fixed", false);
    // Media ambience opts out per surface; both are on unless the user turned
    // them off. Startup lives in the registry, not the settings file.
    view.viz_off = !settings::get_bool(&boot, "viz_enabled", true);
    view.ambient_off = !settings::get_bool(&boot, "ambient_enabled", true);
    view.autostart = crate::platform::registry::autostart_enabled();
    // Spoken answers: master switch + which downloaded voice is equipped
    // ("" = none, so the pill stays text-only).
    view.tts_on = settings::get_bool(&boot, "tts_enabled", false);
    view.tts_voice = settings::get_string(&boot, "tts_voice", "");
    crate::services::tts::set_speed(ui::settings::tts_speed_snapped(settings::get_f64(
        &boot,
        "tts_speed",
        1.0,
    )) as f32);
    let mut tts_v = crate::services::tts::version();
    // The gallery lives in the pet service's worker; asking for a snapshot at
    // boot starts the manifest fetch, so the sheet has tiles to show the first
    // time the user opens it instead of an empty "Loading…".
    let mut gallery = pet::snapshot();
    let mut gallery_v = gallery.version;
    pet::request_thumbs(
        &gallery
            .tiles
            .iter()
            .map(|t| t.slug.clone())
            .collect::<Vec<_>>(),
    );
    // Settings window scroll, in logical px. The window is fixed-size, so this
    // is the only thing that moves the sheet's contents.
    let mut settings_scroll = 0.0_f32;
    // Which rail tab is open; remembered across restarts. Scroll stays
    // per-session, so switching resets it.
    let mut settings_section = {
        let boot_t = settings::load();
        let named = settings::get_string(&boot_t, "settings_pane", "");
        ui::settings::SECTIONS
            .iter()
            .position(|n| *n == named)
            .unwrap_or_else(|| {
                (settings::get_f64(&boot_t, "settings_section", 0.0) as usize)
                    .min(ui::settings::SECTIONS.len() - 1)
            })
    };
    overlay.show();

    // First paint before the loop: with no events yet, the dirty-frame loop would
    // park on frame zero and show an undefined (never-presented) window until the
    // first hotkey or click.
    overlay.resize(state.frame_width(), state.frame_height());
    renderer.resize(
        overlay.dpi().snap(state.frame_width()),
        overlay.dpi().snap(state.frame_height()),
    );
    view.island_width = state.logical_width();
    view.island_height = state.logical_height();
    // The header pin mirrors the island's pinned/hidden user-vis state so
    // the corner icon and the Ctrl+Shift+Z hotkey can never disagree.
    view.pinned = state.user_vis() == crate::app::state::UserVis::Pinned;
    view.peek = state.mode() == crate::app::state::WindowMode::Peek;
    view.peek_t = (state.body_offset_y() / crate::app::state::PEEK_DROP).clamp(0.0, 1.0);
    view.dragging = state.dragging();
    // Warm both ends of the morph, twice each (one pass per back buffer).
    // DirectWrite rasterises glyph runs on the CPU inside `EndDraw` and caches
    // them per render target, so the first frame at a size it has never drawn
    // pays ~25 ms to build that cache — which is the hitch at the start of
    // every expand, not a rendering cost of the morph itself. Priming the
    // expanded and collapsed layouts here, before `show()`, moves that cost to
    // boot and the morph then runs at a flat display rate.
    let frame = ui::build(&view);
    renderer.present(
        &frame,
        overlay.dpi().scale,
        0.0,
        state.body_offset_x(),
        state.body_offset_y(),
        true,
    );

    // 1 ms timer resolution for the morph's frame pacing; without it every
    // `sleep` rounds up to 15.6 ms and the morph runs at ~45 fps with jitter.
    unsafe { windows::Win32::Media::timeBeginPeriod(1) };
    let mut frame_clock = Instant::now();
    let mut last = Instant::now();
    // Opened once: an open/append/close per frame cost 40-100 ms spikes that
    // swamped the very stalls this log exists to measure.
    let mut dbg_lines: u64 = 0;
    let dbg_at0 = std::time::Instant::now();
    let mut dbg_log: Option<std::io::BufWriter<std::fs::File>> =
        if std::env::var("ARC_DBG_LOOP").is_ok() {
            std::fs::File::create(r"C:\Users\mrenm\AppData\Local\hermes\cache\scratch\arc_dbg.log")
                .ok()
                .map(|f| std::io::BufWriter::with_capacity(64 << 10, f))
        } else {
            None
        };
    // Live write-through: BufWriter would hold the tail in memory when the
    // harness terminates the process, losing the last morph — the only one
    // that matters. A 64 KB buffer flushed per line is still one syscall.
    if let Some(f) = dbg_log.as_mut() {
        f.get_mut().set_len(0).ok();
    }
    // VLM hand-off: `decide` runs llama over a screen grab and takes seconds,
    // so it lives on a worker thread; this channel carries the answer back to
    // the loop (polled every pass, at worst 200 ms late while parked).
    // Two stages, because they are two waits: the transcript lands in about a
    // second, the decision takes tens. The pill shows each as it arrives.
    enum VlmReply {
        Heard(String),
        /// Decision ready. The token names the run that asked for it — an
        /// answer whose token no longer matches `run_gen` belongs to a run
        /// the user cancelled (or superseded) and is dropped without acting.
        Done(Option<u64>, Option<crate::services::vlm::Decision>),
        /// Speech onset, from the capture thread: nothing is transcribed yet.
        Listening,
        /// The running transcript of the burst, refreshed while the user is
        /// still speaking, so the pill types the sentence out.
        Partial(String),
        /// A caption for what the run is doing right now ("peeking out the
        /// window…") — the pill narrates instead of parking on a transcript.
        Stage(String),
        /// The run is cancelling: drop the recording/decision, back to idle.
        /// Ignored when nothing is in flight, so a stray cancel never
        /// paints a banner over an idle pill.
        Cancelled,
    }
    let (vlm_tx, vlm_rx) = std::sync::mpsc::channel::<VlmReply>();
    // Generation counter stamped on every accepted phrase. `decide` runs on
    // its own thread and cannot be interrupted, so a cancelled run's answer
    // is dropped by mismatch instead: `ask` stamps it, cancel bumps it, the
    // receiver refuses anything whose stamp no longer matches.
    let run_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Last accepted phrase + when: a wake command can arrive twice (wake text
    // and the armed re-listen), and without a dedupe the second copy starts a
    // run whose whole job is to notice it is a duplicate. Same normalized
    // text inside 2 s is the same utterance.
    let last_ask: std::sync::Arc<std::sync::Mutex<Option<(String, Instant)>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    // Shared by the wake, hotkey and panel paths: dedupe, stamp, caption the
    // pill, then `decide` on its own thread. Each site takes a clone — the
    // closure only borrows its captures, and the sites need owned copies.
    let ask = {
        let tx = vlm_tx.clone();
        let gen = run_gen.clone();
        let dedupe = last_ask.clone();
        move |phrase: String| {
            let norm: String = phrase
                .to_ascii_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            {
                let mut slot = dedupe.lock().unwrap_or_else(|e| e.into_inner());
                if slot
                    .as_ref()
                    .is_some_and(|(p, t)| *p == norm && t.elapsed() < Duration::from_secs(2))
                {
                    log::info!("ask: dropped duplicate {norm:?}");
                    return;
                }
                *slot = Some((norm, Instant::now()));
            }
            // Stamp after the dedupe: a dropped duplicate must not bump the
            // counter and kill the run it duplicates.
            let token = gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let _ = tx.send(VlmReply::Heard(phrase.clone()));
            if crate::services::vlm::cancel_intent(&phrase) {
                // The cancel phrase is its own run: the bump invalidates any
                // decision still in flight, `Cancelled` closes it, and with
                // nothing open the receiver ignores this silently.
                let _ = tx.send(VlmReply::Cancelled);
                return;
            }
            crate::services::stt::set_cancel_armed(true);
            let _ = tx.send(VlmReply::Stage(crate::services::vlm::thinking_line(
                &phrase,
            )));
            let tx_done = tx.clone();
            std::thread::spawn(move || {
                let _ = tx_done.send(VlmReply::Done(
                    Some(token),
                    crate::services::vlm::decide(&phrase),
                ));
            });
        }
    };
    if let Ok(phrase) = std::env::var("ARC_ASK") {
        // Debug/verification: feed one phrase through the same ask path on
        // launch, so a live mic run is not needed to exercise the VLM pill.
        let ask_dbg = ask.clone();
        let delay = std::env::var("ARC_ASK_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1200);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay));
            ask_dbg(phrase);
        });
    }
    // Wake word: "hey arc" instead of the hotkey. The listener blocks on the
    // mic for the life of the process, so it is spawned once; the hotkey stays
    // as the manual fallback. Commands rejoin the same channel the hotkey path
    // uses, so the pill and the decision code do not know which one fired.
    {
        let tx = vlm_tx.clone();
        let tx_hook = tx.clone();
        crate::services::stt::set_speech_hook(move || {
            // Barge-in: the moment the user starts talking, cut anything the
            // voice is still saying so the mic hears them.
            crate::services::tts::stop();
            let _ = tx_hook.send(VlmReply::Listening);
        });
        let tx_partial = tx.clone();
        crate::services::stt::set_partial_hook(move |text| {
            let _ = tx_partial.send(VlmReply::Partial(text.to_string()));
        });
        // Cancel from the always-listening mic: bump first so `decide`'s
        // answer — arriving whenever — is already stale by the time the loop
        // would read it. This is the path that works while the main loop is
        // blocked, where a queued message would sit unread.
        let tx_cancel = tx.clone();
        let gen_cancel = run_gen.clone();
        crate::services::stt::set_cancel_hook(move |text| {
            if crate::services::vlm::cancel_intent(text) {
                gen_cancel.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = tx_cancel.send(VlmReply::Cancelled);
            }
        });
        let ask_wake = ask.clone();
        crate::services::stt::spawn_wake(move |phrase| {
            ask_wake(phrase);
        });
    }
    let mut vlm_busy = false;
    // A wake run with no command behind it never sends `Done`, so the pill
    // would sit on "listening" forever: close it once the armed window
    // (stt::ARM_SECS = 10 s) has clearly passed with nothing heard.
    let mut listen_opened: Option<Instant> = None;
    // TEMP DEBUG: sample the loop stage even when the loop itself is wedged.
    std::thread::spawn(|| {
        for _ in 0..600 {
            std::thread::sleep(std::time::Duration::from_secs(2));
            log::info!(
                "wd stage={}",
                STAGE.load(std::sync::atomic::Ordering::Relaxed)
            );
        }
    });
    // TEMP DEBUG: the camera pipeline, measured around construction.
    let cam_init0 = Instant::now();
    let mut cam = Camera::new();
    // The camera comes up with the app (the shelf tile shows the live
    // picture), so the start is attempted once and never repeated behind
    // the user's back.
    let mut cam_tried = false;
    DBG_SPAWN_US.store(
        cam_init0.elapsed().as_micros() as usize,
        std::sync::atomic::Ordering::Relaxed,
    );
    let mut last_beat = u64::MAX;
    loop {
        STAGE.store(1, std::sync::atomic::Ordering::Relaxed);
        let dbg_loop0 = Instant::now();
        DBG_AT_US.store(
            dbg_at0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        let mut redraw = false;
        // TEMP: liveness beat so a silent death shows which side died.
        if dbg_at0.elapsed().as_secs() != last_beat {
            last_beat = dbg_at0.elapsed().as_secs();
            log::info!("beat {last_beat}s");
        }
        // The shelf tile shows the live picture, so the pipeline comes up
        // with the app instead of waiting for a tap. One attempt: a refusal
        // (no device, consent off) leaves the tile dark with "Camera off",
        // and a tap retries.
        if !cam_tried {
            cam_tried = true;
            match cam.start(overlay.hwnd()) {
                Ok(()) => {
                    view.camera = ui::CameraState::Starting;
                    view.camera_err = None;
                }
                Err(e) => {
                    view.camera = ui::CameraState::Error;
                    view.camera_err = Some(e.clone());
                    log::warn!("camera: start refused: {e}");
                }
            }
        }
        // Camera tile: drain the newest wire frame, decode it once here, and
        // mirror the pipeline's own liveness — the worker flips `running` off
        // on its way out (device vanished, format refused — its last words
        // land in the HUD log), so the tile goes dark with it.
        if let Some(bytes) = cam.poll() {
            if let Some((w, h)) = camera::frame_size(&bytes) {
                // The wire packet IS the renderer's frame format (magic,
                // size, pixels) — keep it whole, header included.
                let frame = Some(std::sync::Arc::new(bytes));
                view.camera_size = (w, h);
                if view.camera_frame != frame {
                    view.camera_frame = frame;
                    dbg_reason(33);
                    redraw = true;
                }
                if view.camera != ui::CameraState::Live {
                    view.camera = ui::CameraState::Live;
                    view.camera_err = None;
                    dbg_reason(32);
                    redraw = true;
                }
            }
        }
        if !cam.running()
            && matches!(
                view.camera,
                ui::CameraState::Starting | ui::CameraState::Live
            )
        {
            view.camera = ui::CameraState::Off;
            view.camera_frame = None;
            view.camera_err = None;
            dbg_reason(32);
            redraw = true;
        }
        STAGE.store(2, std::sync::atomic::Ordering::Relaxed);
        let scale = overlay.dpi().scale;
        // The persistent view must carry the current geometry: this iteration's
        // clicks are hit-tested against it.
        view.island_width = state.logical_width();
        view.island_height = state.logical_height();
        // The header pin mirrors the island's pinned/hidden user-vis state so
        // the corner icon and the Ctrl+Shift+Z hotkey can never disagree.
        view.pinned = state.user_vis() == crate::app::state::UserVis::Pinned;
        view.peek = state.mode() == crate::app::state::WindowMode::Peek;
        view.peek_t = (state.body_offset_y() / crate::app::state::PEEK_DROP).clamp(0.0, 1.0);
        view.dragging = state.dragging();
        // Clipboard search focus only survives while its tab is open and the
        // panel is expanded; leaving either releases the keyboard relay.
        if view.clip_focus && (view.active_tab != ui::CLIPBOARD_TAB || !state.expanded()) {
            view.clip_focus = false;
            crate::platform::window::set_typing(false);
            redraw = true;
        }
        // The detached preview window (and its inline editor / copy menu) only
        // lives while an expanded Clipboard tab has a previewed entry; any
        // other state releases them and hands the keyboard relay back to the
        // search box if that is focused.
        let popout_open = state.expanded()
            && view.active_tab == ui::CLIPBOARD_TAB
            && view
                .clip_preview
                .and_then(|pi| view.clip_entries.get(pi))
                .is_some();
        if !popout_open
            && (view.clip_edit.is_some() || view.clip_menu_open || view.clip_menu_hover.is_some())
        {
            let was_editing = view.clip_edit.is_some();
            view.clip_edit = None;
            view.clip_menu_open = false;
            view.clip_menu_hover = None;
            if was_editing {
                crate::platform::window::set_typing(view.clip_focus);
            }
            redraw = true;
        }
        crate::platform::window::set_nav(view.active_tab == ui::CLIPBOARD_TAB && state.expanded());
        // Publish the detached preview window's rect every frame so the
        // shell's click-through, hover bridge and window region follow it.
        overlay.set_preview(if popout_open {
            let pr =
                ui::clipboard_preview::window_rect(state.logical_width(), state.logical_height());
            Some((pr.x, pr.y, pr.w, pr.h))
        } else {
            None
        });
        overlay.set_body(
            state.logical_width(),
            state.logical_height(),
            state.frame_width(),
            state.body_offset_y(),
            !state.busy(),
        );
        // The hover machine reads a STABLE rect (spring targets) so a cursor
        // resting near the pill's edge cannot flip Collapsed↔Peek while the
        // live body slides under it mid-morph.
        let (hover_w, hover_h, hover_oy) = state.hover_box();
        overlay.set_hover_target(hover_w, hover_h, hover_oy);
        STAGE.store(3, std::sync::atomic::Ordering::Relaxed);
        let dbg_e0 = Instant::now();
        let events = overlay.pump_events();
        DBG_EV_US.store(
            dbg_e0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        for event in events {
            match event {
                Event::ToggleIsland => {
                    // A live wake run owns the pill: clicking it means "open the
                    // notch", not "grow the capsule", so the run is dropped and
                    // the panel morphs open in its place.
                    if state.listening() {
                        crate::services::stt::request_stop();
                        state.set_listen(false);
                        mark_listen_out(&mut view);
                        dbg_reason(21);
                        redraw = true;
                    }
                    state.toggle();
                }
                // Ctrl+Shift+Z: user owns visibility from here on.
                Event::ToggleVisibility => {
                    state.toggle_visibility();
                    dbg_reason(1);
                    redraw = true;
                }
                // Ctrl+Shift+V: speak a command at the mic, the transcript goes
                // to the VLM with a screen grab. Pressing it again while the
                // pill listens cuts the recording short instead of being
                // swallowed — the silence gate covers the normal case.
                Event::AskVlm => {
                    if vlm_busy {
                        // Second press mid-run cancels the whole run: the
                        // arm stops the recording if one is open, the bump
                        // makes any in-flight decision's answer go stale, and
                        // `Cancelled` closes the pill.
                        run_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let _ = vlm_tx.send(VlmReply::Cancelled);
                        continue;
                    }
                    vlm_busy = true;
                    // The capsule is the whole listening affordance now; the
                    // old "Listening…" banner sat on top of it saying the same
                    // thing in words. `set_listen` folds any open panel, so the
                    // words always get the pill's own surface.
                    state.set_listen(true);
                    ui::listen::arm(view.listen.get_or_insert_with(Default::default));
                    listen_opened = Some(Instant::now());
                    // The mic hears the whole recording: "never mind" lands
                    // even before whisper has the words.
                    crate::services::stt::set_cancel_armed(true);
                    redraw = true;
                    let tx = vlm_tx.clone();
                    let ask_hot = ask.clone();
                    // Stamped at press: if this recording is cancelled, the
                    // counter has moved by the time whisper returns, so the
                    // no-speech answer is dropped instead of printing
                    // "nothing heard" over the cancel banner.
                    let gen0 = run_gen.load(std::sync::atomic::Ordering::SeqCst);
                    std::thread::spawn(move || {
                        let Some(phrase) = crate::services::stt::listen() else {
                            let _ = tx.send(VlmReply::Done(Some(gen0), None));
                            return;
                        };
                        // Everything else — dedupe, stamp, caption, decide —
                        // is the shared path, so the hotkey cannot drift from
                        // the wake word.
                        ask_hot(phrase);
                    });
                }
                // A file drag is over the island: open the panel onto the
                // Shelf while the cursor is still holding the file, so the
                // drop lands somewhere visible instead of on a bare pill.
                Event::DragEnter => {
                    if state.drag_enter() {
                        dbg_reason(2);
                    }
                    view.select_tab(ui::SHELF_TAB);
                    redraw = true;
                }
                Event::DragLeave => {
                    if state.drag_leave() {
                        dbg_reason(2);
                        redraw = true;
                    }
                }
                // A file dropped on the island pins to the shelf.
                Event::FilesDropped { paths } => {
                    state.drag_end();
                    // NotchDrop's gesture: the notch answers the drop by
                    // opening on the Shelf so the user sees where the file
                    // went, instead of a file silently vanishing into a tab
                    // they were not looking at.
                    if state.open_for_drop() {
                        dbg_reason(2);
                        redraw = true;
                    }
                    if !paths.is_empty() {
                        view.select_tab(ui::SHELF_TAB);
                    }
                    for p in paths {
                        if shelf.pin(std::path::Path::new(&p)) {
                            dbg_reason(2);
                            redraw = true;
                        }
                    }
                    view.set_shelf(shelf.items().to_vec(), true);
                }
                Event::FullscreenEnter => state.fullscreen_enter(),
                // Back to whatever we were showing before the fullscreen app —
                // not unconditionally the panel.
                Event::FullscreenExit => state.fullscreen_exit(),
                // Clicks arrive in physical client pixels; the UI lays out in
                // logical ones, so scale before hit-testing.
                // Slider drags latch on press: the thumb then follows the
                // pointer's x (even with y far off the 4 px track) until
                // release, instead of only updating while grazing the band.
                Event::LeftDown { x, y } => {
                    if !state.expanded() {
                        continue;
                    }
                    let lx = x / scale - state.body_offset_x();
                    let ly = y / scale - state.body_offset_y();
                    clip_drag = None;
                    if let Some(ui::ControlHit::Slider(i, _)) = view.control_hit(lx, ly) {
                        sliding = Some(i);
                        let frac = view.slider_frac(i, lx).unwrap_or(0.0);
                        apply_slider(&mut view, &audio, i, frac);
                        redraw = true;
                    } else {
                        // Pressing the clipboard filmstrip arms a horizontal drag.
                        if view.active_tab == ui::CLIPBOARD_TAB && view.content_visible() {
                            let band = ui::clipboard::history_band(
                                view.island_width,
                                view.island_height,
                                ui::row_band_top(),
                            );
                            if band.contains(lx, ly) {
                                clip_drag = Some(ClipDrag {
                                    start_x: lx,
                                    start_scroll: view.clip_hist_scroll,
                                    moved: false,
                                    last_x: lx,
                                    last_time: Instant::now(),
                                    velocity: 0.0,
                                });
                                // Pressing a settling strip stops its main scroll
                                // dead, the way touching a native scroll view
                                // does; any rubber-band already showing stays
                                // visible until the pointer moves again.
                                view.clip_hist_target = view.clip_hist_scroll;
                                view.clip_hist_vel = 0.0;
                            }
                        }
                        // Water controls sink while held: latch what the pointer
                        // went down on so draw can press it before release.
                        view.water_motion.pressed = view.water_hit(lx, ly);
                        redraw |= view.water_motion.pressed.is_some();
                    }
                }
                Event::LeftClick { x, y } => {
                    // A release that ends a slider drag or a card drag is not a
                    // click: it must not fall through and hit whatever control is
                    // under the pointer now.
                    let drag = clip_drag.take();
                    let dragged = drag.map(|d| d.moved).unwrap_or(false);
                    if let Some(d) = drag {
                        if d.moved {
                            // A flick carries into an inertial glide: project a
                            // short coast target from the release velocity and
                            // hand the velocity to the spring so the strip
                            // keeps moving after the finger lifts. Releases
                            // after a pause drop the stale velocity.
                            let fresh = Instant::now().duration_since(d.last_time)
                                < std::time::Duration::from_millis(100);
                            let v = if fresh {
                                d.velocity.clamp(-4500.0, 4500.0)
                            } else {
                                0.0
                            };
                            let max_s = ui::clipboard::hist_scroll_max(
                                view.island_width,
                                view.island_height,
                                ui::row_band_top(),
                                &view.clip_entries,
                                &view,
                            );
                            view.clip_hist_target =
                                (view.clip_hist_scroll + v * 0.22).clamp(0.0, max_s);
                            view.clip_hist_vel = v;
                            view.clip_hist_bounce_vel = 0.0;
                        }
                    }
                    if sliding.take().is_some() || dragged {
                        view.water_motion.pressed = None;
                        redraw = true;
                        continue;
                    }
                    view.water_motion.pressed = None;
                    // The window is the fixed max frame; the body sits centred
                    // inside it. Translate into body space and ignore clicks on
                    // the transparent ear margins — they look like desktop and
                    // must behave like desktop.
                    let mut lx = x / scale - state.body_offset_x();
                    let mut ly = y / scale - state.body_offset_y();
                    // Debug sprite: ARC_CLICK_FILE holds one "lx,ly" per line;
                    // each click consumes the next line, so a script can drive
                    // controls exactly without solving screen geometry.
                    if let Ok(path) = std::env::var("ARC_CLICK_FILE") {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                            if !lines.is_empty() {
                                let first = lines.remove(0);
                                if let Some((a, b)) = first.split_once(',') {
                                    if let (Ok(a), Ok(b)) = (a.trim().parse(), b.trim().parse()) {
                                        lx = a;
                                        ly = b;
                                        let _ = std::fs::write(&path, lines.join("\n"));
                                    }
                                }
                            }
                        }
                    }
                    log::info!(
                        "click {x},{y} scale {scale} -> lx {lx:.1} ly {ly:.1} sheet {:?} expanded {} island {}x{} top {:.1} tab {} vis {} wifi {} bt {}",
                        view.sheet,
                        state.expanded(),
                        view.island_width,
                        view.island_height,
                        ui::row_band_top(),
                        view.active_tab,
                        view.content_visible(),
                        view.wifi_open,
                        view.bt_open
                    );
                    if lx < 0.0 || lx > state.logical_width() {
                        log::info!("guard drop lx={lx} ly={ly} lw={}", state.logical_width());
                        continue;
                    }
                    // An open shelf context menu owns the click: a row runs its
                    // action, plate padding is swallowed, and anywhere outside
                    // dismisses the menu without falling through to the tiles
                    // underneath.
                    if let Some(menu) = view.shelf_menu.clone() {
                        if state.expanded() {
                            if ui::shelf::menu_contains(
                                view.island_width,
                                view.island_height,
                                &menu,
                                lx,
                                ly,
                            ) {
                                if let Some(action) = ui::shelf::menu_hit(
                                    view.island_width,
                                    view.island_height,
                                    &menu,
                                    lx,
                                    ly,
                                )
                                .and_then(ui::shelf::MenuAction::from_index)
                                {
                                    use ui::shelf::MenuAction;
                                    let path = std::path::Path::new(&menu.path);
                                    log::info!("shelf menu action {action:?} path {}", menu.path);
                                    match action {
                                        MenuAction::Open => {
                                            if !crate::services::shelf::open(path) {
                                                spawn_shelf_dust(&mut view, &menu.path);
                                                shelf.unpin(&menu.path);
                                                view.set_shelf(shelf.items().to_vec(), false);
                                                view.hover_shelf = None;
                                            }
                                        }
                                        MenuAction::ShowInExplorer => {
                                            crate::services::shelf::reveal(path);
                                        }
                                        MenuAction::CopyPath => {
                                            crate::services::clipboard::copy_text(&menu.path);
                                        }
                                        MenuAction::Remove => {
                                            spawn_shelf_dust(&mut view, &menu.path);
                                            shelf.unpin(&menu.path);
                                            view.set_shelf(shelf.items().to_vec(), false);
                                            view.hover_shelf = None;
                                        }
                                    }
                                    view.close_shelf_menu();
                                    dbg_reason(35);
                                    redraw = true;
                                    continue;
                                }
                                // Padding or separator: consume, keep the menu up.
                                continue;
                            }
                            view.close_shelf_menu();
                            dbg_reason(36);
                            redraw = true;
                            continue;
                        }
                        view.close_shelf_menu();
                    }
                    // Detached clipboard detail window: modal over the
                    // Clipboard tab, with its controls below the panel
                    // (outside the ordinary clipboard hit-test bands). Clicks
                    // anywhere else — the panel behind, the seam gap — close
                    // it without reaching the controls underneath.
                    if popout_open {
                        let pr = ui::clipboard_preview::window_rect(
                            view.island_width,
                            view.island_height,
                        );
                        let entry = view
                            .clip_preview
                            .and_then(|pi| view.clip_entries.get(pi))
                            .cloned();
                        if let Some(entry) = entry {
                            let edit_owned = view.clip_edit.clone();
                            let edit = edit_owned.as_deref();
                            // An open copy-transformations dropdown owns the
                            // click; selecting a row copies its text and
                            // dismisses the menu without closing the window.
                            if view.clip_menu_open {
                                if let Some(row) =
                                    ui::clipboard_preview::menu_hit(pr, &entry, lx, ly)
                                {
                                    if let Some(value) =
                                        ui::clipboard_preview::menu_value(&entry, edit, row)
                                    {
                                        crate::services::clipboard::copy_text(&value);
                                    }
                                }
                                view.clip_menu_open = false;
                                view.clip_menu_hover = None;
                                dbg_reason(37);
                                redraw = true;
                                continue;
                            }
                            if let Some(ph) = ui::clipboard_preview::hit(pr, &entry, edit, lx, ly) {
                                match ph {
                                    ui::clipboard_preview::Hit::Folder => {
                                        // Reveal the settings directory that
                                        // holds clipboard history and state.
                                        let dir = crate::services::settings::app_dir();
                                        let file = dir.join("settings.toml");
                                        if !crate::services::shelf::reveal(&file) {
                                            let _ = std::fs::create_dir_all(&dir);
                                            crate::services::shelf::open(&dir);
                                        }
                                    }
                                    ui::clipboard_preview::Hit::Settings => {
                                        crate::platform::settings_window::request_open();
                                    }
                                    ui::clipboard_preview::Hit::Open => {
                                        if ui::clipboard_preview::kind_of(&entry)
                                            == ui::clipboard_preview::Kind::Link
                                        {
                                            let value =
                                                ui::clipboard_preview::copy_value(&entry, edit);
                                            crate::services::shelf::open_uri(value.trim());
                                        } else if !entry.source.is_empty() {
                                            crate::services::shelf::open(std::path::Path::new(
                                                &entry.source,
                                            ));
                                        }
                                    }
                                    ui::clipboard_preview::Hit::Copy => {
                                        let value = ui::clipboard_preview::copy_value(&entry, edit);
                                        crate::services::clipboard::copy_text(&value);
                                    }
                                    ui::clipboard_preview::Hit::CopyMenu => {
                                        view.clip_menu_open = !view.clip_menu_open;
                                        view.clip_menu_hover = None;
                                    }
                                    ui::clipboard_preview::Hit::Edit => {
                                        if let Some(buf) = view.clip_edit.clone() {
                                            if let Some(value) =
                                                ui::clipboard_preview::commit_value(&entry, &buf)
                                            {
                                                clip.update_text(entry.at, &value);
                                                view.clip_entries = clip.snapshot();
                                                view.clip_edit = None;
                                                crate::platform::window::set_typing(
                                                    view.clip_focus,
                                                );
                                            }
                                        } else {
                                            let initial = if ui::clipboard_preview::kind_of(&entry)
                                                == ui::clipboard_preview::Kind::Color
                                            {
                                                "#".to_string()
                                            } else {
                                                entry.text.clone()
                                            };
                                            view.clip_edit = Some(initial);
                                            crate::platform::window::set_typing(true);
                                        }
                                    }
                                    ui::clipboard_preview::Hit::Close => {
                                        view.clip_preview = None;
                                        view.clip_preview_anim = 0.0;
                                        view.clip_edit = None;
                                        view.clip_menu_open = false;
                                        view.clip_menu_hover = None;
                                        crate::platform::window::set_typing(view.clip_focus);
                                    }
                                    ui::clipboard_preview::Hit::HexRow => {
                                        if view.clip_edit.is_none() {
                                            view.clip_edit = Some("#".to_string());
                                            crate::platform::window::set_typing(true);
                                        }
                                    }
                                    ui::clipboard_preview::Hit::Format(i) => {
                                        let vals =
                                            ui::clipboard_preview::format_values(&entry, edit);
                                        if let Some(v) = vals.get(i) {
                                            crate::services::clipboard::copy_text(v);
                                        }
                                    }
                                }
                                dbg_reason(37);
                                redraw = true;
                                continue;
                            }
                        }
                        view.clip_preview = None;
                        view.clip_preview_anim = 0.0;
                        view.clip_edit = None;
                        view.clip_menu_open = false;
                        view.clip_menu_hover = None;
                        crate::platform::window::set_typing(view.clip_focus);
                        dbg_reason(38);
                        redraw = true;
                        continue;
                    }
                    // A collapsed pill is pressable: any click inside it
                    // toggles the island (DynamicNotch/Atoll behaviour).
                    if !state.expanded() {
                        // A woken pill must hand the click to the notch, not
                        // leave the live transcript layered on the panel and
                        // let the same click fall through to a tab/control hit.
                        let was_listening = state.listening();
                        if was_listening {
                            state.set_listen(false);
                            mark_listen_out(&mut view);
                            crate::services::stt::request_stop();
                        }
                        state.toggle();
                        dbg_reason(3);
                        redraw = true;
                        // Pressing the collapsed media pill opens the media tab,
                        // so the cover → expanded notch lands on the lyrics view.
                        // A paused track is still a session: keying this on
                        // `playing` left the previous tab (usually Control) up
                        // with no cover, which read as the artwork vanishing.
                        if view.media.playing || !view.media.title.is_empty() {
                            view.active_tab = ui::MEDIA_TAB;
                        }
                        if was_listening {
                            continue;
                        }
                    }
                    // Clicking anywhere but the Clipboard search box drops its
                    // focus and hands the keyboard back to the app underneath.
                    let on_search = view.clipboard_hit(lx, ly) == Some(ui::clipboard::Hit::Search);
                    if view.clip_focus && !on_search {
                        view.clip_focus = false;
                        crate::platform::window::set_typing(false);
                    }
                    // The tab strip is checked FIRST, above every content
                    // hit. Content controls may be drawn close to the strip;
                    // letting them win meant a content hit swallowed the
                    // click and the island refused to leave the tab.
                    if let Some(t) = view.click_tab(lx, ly) {
                        log::info!("tab click {t} at {lx},{ly}");
                        dbg_reason(10);
                        redraw = true;
                    } else if let Some(corner) = view.corner_at(lx, ly) {
                        log::info!("corner hit {corner:?}");
                        match corner {
                            ui::CornerIcon::Settings => {
                                // Same path as the tray item: raise the flag,
                                // let the app loop own window creation.
                                crate::platform::settings_window::request_open();
                                dbg_reason(16);
                                redraw = true;
                            }
                        }
                    } else if let Some(cmd) = view.media_command(lx, ly) {
                        log::info!("media hit {cmd:?}");
                        media.send(cmd);
                        dbg_reason(4);
                        redraw = true;
                    } else if let Some(hit) = view.timer_hit(lx, ly) {
                        if timer.click(hit, Instant::now()) {
                            view.timer = timer.view;
                            dbg_reason(5);
                            redraw = true;
                        }
                    } else if let Some(hit) = view.water_hit(lx, ly) {
                        log::info!("water hit {hit:?}");
                        use crate::services::water::WaterCmd;
                        use crate::ui::water::Hit;
                        let cmd = match hit {
                            Hit::Drink => WaterCmd::Drink,
                            Hit::Undo => WaterCmd::Undo,
                            Hit::Toggle => {
                                if water.state().running {
                                    WaterCmd::Stop
                                } else {
                                    WaterCmd::Start
                                }
                            }
                            Hit::Settings | Hit::Close => WaterCmd::Settings,
                            Hit::Goal(d) => WaterCmd::SetGoal(d),
                            Hit::Bottle(d) => WaterCmd::SetBottle(d),
                            Hit::Interval(d) => WaterCmd::SetInterval(d),
                        };
                        water.apply(&cmd, Instant::now());
                        if hit == Hit::Drink {
                            view.water_motion.kick_drink();
                        }
                        view.water = water.state();
                        dbg_reason(5);
                        redraw = true;
                    } else if let Some(hit) = view.calendar_hit(lx, ly) {
                        log::info!("calendar hit {hit:?}");
                        // The grid has no visible add control; the month title
                        // pastes an `.ics` URL off the clipboard as a new
                        // subscription. Shift-click unsubscribes the last one.
                        if hit == 0 {
                            if shift_held() {
                                if let Some(sub) = view.cal.subs.last() {
                                    cals.unsubscribe(&sub.url.clone());
                                    view.cal = cals.snapshot();
                                }
                            } else if let Some(url) = crate::services::clipboard::paste() {
                                if let Some(name) = sub_name(url.trim()) {
                                    cals.subscribe(&name, url.trim());
                                    view.cal = cals.snapshot();
                                }
                            }
                        }
                        dbg_reason(7);
                        redraw = true;
                    } else if let Some(hit) = view.clipboard_hit(lx, ly) {
                        use ui::clipboard::Hit;
                        match hit {
                            Hit::Search => {
                                view.clip_focus = true;
                                view.clip_caret = 0.0;
                                crate::platform::window::set_typing(true);
                            }
                            Hit::Tool(i) => {
                                if let Some(&tool) = ui::tools::CLIPBOARD_TOOLS.get(i) {
                                    log::info!("clipboard tool click {tool:?}");
                                    if launch_tool(tool) && state.expanded() {
                                        state.toggle();
                                    }
                                }
                            }
                            Hit::Circle(0) => {
                                view.clip_star_only = !view.clip_star_only;
                            }
                            Hit::Circle(_) => {}
                            Hit::Chip(999) => {
                                let label = {
                                    let q = view.clip_query.trim();
                                    if q.is_empty() {
                                        format!("Custom {}", view.clip_custom.len() + 1)
                                    } else {
                                        q.to_string()
                                    }
                                };
                                view.clip_custom.push(label);
                                view.clip_filter = 6 + view.clip_custom.len() - 1;
                                view.clip_chip_anim = 0.0;
                                view.clip_chip_from = None;
                                view.clip_chip_sel = 1.0;
                                // Reveal the freshly added chip at the row end.
                                let top = ui::row_band_top();
                                let max_s = ui::clipboard::chip_scroll_max(
                                    &view.clip_entries,
                                    &view.clip_custom,
                                    ui::clipboard::chips_band(view.island_width, top).w,
                                );
                                view.clip_chip_scroll = max_s;
                                view.clip_chip_target = max_s;
                                view.clip_chip_vel = 0.0;
                                view.clip_chip_bounce = 0.0;
                                view.clip_chip_bounce_vel = 0.0;
                            }
                            Hit::Chip(id) => {
                                if id != view.clip_filter {
                                    view.clip_chip_from = Some(view.clip_filter);
                                    view.clip_filter = id;
                                    view.clip_chip_sel = 0.0;
                                }
                            }
                            Hit::Card(index) => {
                                if let Some(entry) = view.clip_entries.get(index) {
                                    if !entry.is_image() {
                                        let text = entry.text.clone();
                                        let _ = Clipboard::restore(&text);
                                    }
                                }
                                view.clip_sel = Some(index);
                                view.clip_card_anim = 0.0;
                            }
                            Hit::Star(index) => {
                                if let Some(entry) = view.clip_entries.get(index) {
                                    let key = entry.at;
                                    if let Some(pos) = view.clip_fav.iter().position(|&k| k == key)
                                    {
                                        view.clip_fav.remove(pos);
                                    } else {
                                        view.clip_fav.push(key);
                                    }
                                }
                            }
                            Hit::Trash(index) => {
                                clip.remove(index);
                                view.clip_entries = clip.snapshot();
                                view.clip_sel = None;
                                view.clip_hover = None;
                                view.clip_hover_out = None;
                                view.clip_hover_out_anim = 0.0;
                                view.clip_card_anim = 0.0;
                                view.clip_hover_anim = 0.0;
                                view.clip_preview = None;
                                view.clip_preview_anim = 0.0;
                                view.clip_edit = None;
                                view.clip_menu_open = false;
                                view.clip_menu_hover = None;
                            }
                            Hit::Eye(index) => {
                                if index < view.clip_entries.len() {
                                    view.clip_preview = Some(index);
                                    view.clip_preview_anim = 0.0;
                                    view.clip_sel = Some(index);
                                    view.clip_card_anim = 0.0;
                                    view.clip_edit = None;
                                    view.clip_menu_open = false;
                                    view.clip_menu_hover = None;
                                    crate::platform::window::set_typing(view.clip_focus);
                                }
                            }
                            Hit::DismissPreview => {
                                view.clip_preview = None;
                                view.clip_preview_anim = 0.0;
                                view.clip_edit = None;
                                view.clip_menu_open = false;
                                view.clip_menu_hover = None;
                                crate::platform::window::set_typing(view.clip_focus);
                            }
                        }
                        dbg_reason(5);
                        redraw = true;
                    } else if let Some(hit) = view.shelf_hit(lx, ly) {
                        log::info!("shelf consumed {hit:?}");
                        // A pinned tile opens with its default handler;
                        // a missing one drops from the shelf, and shift sends
                        // that one file to LocalSend instead. A clipboard tile
                        // copies its stored text back, confirmed with the same
                        // pill a live copy shows.
                        match hit {
                            ui::shelf::Hit::Camera => {
                                // A tap on a live frame shoots it: the
                                // picture lands in the Pictures folder and
                                // pins itself on the shelf. Shift keeps the
                                // older trick of copying the frame instead. A
                                // tap while the camera is down starts (or
                                // retries) the pipeline.
                                if view.camera == ui::CameraState::Live {
                                    if let (Some(pix), (w, h)) =
                                        (view.camera_frame.as_ref(), view.camera_size)
                                    {
                                        if w > 0 && h > 0 {
                                            // The stored frame is the wire
                                            // packet; the writers want the
                                            // bare BGRA body.
                                            let body = camera::frame_body(pix);
                                            if shift_held() {
                                                if crate::services::clipboard::set_bgra(w, h, body)
                                                {
                                                    hud.arm(
                                                        hud::Hud::Copied("Camera shot".into()),
                                                        Instant::now(),
                                                    );
                                                    view.hud = hud.current();
                                                    view.hud_alpha = hud.fade;
                                                    view.hud_pct = hud.display_pct();
                                                }
                                            } else {
                                                match camera::save_shot(w, h, body) {
                                                    Ok(path) => {
                                                        shelf.pin(&path);
                                                        view.set_shelf(
                                                            shelf.items().to_vec(),
                                                            true,
                                                        );
                                                        hud.arm(
                                                            hud::Hud::Copied(
                                                                "Saved to shelf".into(),
                                                            ),
                                                            Instant::now(),
                                                        );
                                                        view.hud = hud.current();
                                                        view.hud_alpha = hud.fade;
                                                        view.hud_pct = hud.display_pct();
                                                    }
                                                    Err(e) => {
                                                        log::warn!("camera: shot failed: {e}");
                                                        hud.arm(
                                                            hud::Hud::Copied("Save failed".into()),
                                                            Instant::now(),
                                                        );
                                                        view.hud = hud.current();
                                                        view.hud_alpha = hud.fade;
                                                        view.hud_pct = hud.display_pct();
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if !cam.running() {
                                    match cam.start(overlay.hwnd()) {
                                        Ok(()) => {
                                            view.camera = ui::CameraState::Starting;
                                            view.camera_err = None;
                                        }
                                        Err(e) => {
                                            view.camera = ui::CameraState::Error;
                                            view.camera_err = Some(e.clone());
                                            log::warn!("camera: start refused: {e}");
                                            hud.arm(
                                                hud::Hud::Copied("Camera disabled".into()),
                                                Instant::now(),
                                            );
                                            view.hud = hud.current();
                                            view.hud_alpha = hud.fade;
                                            view.hud_pct = hud.display_pct();
                                        }
                                    }
                                }
                            }
                            ui::shelf::Hit::Page(i) => {
                                // A dot jumps straight to its page; the hover
                                // slot belongs to the old page, so drop it.
                                view.shelf_page = i;
                                view.hover_shelf = None;
                            }
                            ui::shelf::Hit::Tile(i) => {
                                if let Some(item) = view.shelf.get(i) {
                                    if shift_held() {
                                        crate::services::localsend::handoff(&[PathBuf::from(
                                            &item.path,
                                        )]);
                                    } else if !crate::services::shelf::open(std::path::Path::new(
                                        &item.path,
                                    )) {
                                        shelf.unpin(&item.path.clone());
                                        view.set_shelf(shelf.items().to_vec(), false);
                                    }
                                }
                            }
                        }
                        dbg_reason(8);
                        redraw = true;
                    } else if let Some(hit) = view.control_hit(lx, ly) {
                        log::info!("dispatch {hit:?}");
                        // Home control center: the Wi-Fi and Bluetooth tiles open
                        // their picker sheets (the radio toggle is row 0 of the
                        // Bluetooth sheet), Dock Mode and Notch Mode act here, and
                        // the two sliders write through their services. The app
                        // thread only mirrors the value it just asked for, and the
                        // next poll corrects it if the write failed.
                        match hit {
                            ui::ControlHit::Tile(0) => {
                                view.bt_open = false;
                                view.wifi_open = true;
                                view.wifi_scanning = true;
                                crate::services::net::wifi_scan_now();
                            }
                            ui::ControlHit::WifiRow(i) => {
                                if let Some(ap) = view.wifi_aps.get(i) {
                                    if !crate::services::net::wifi_join(ap) {
                                        // Secure, no saved profile: only the
                                        // OS flyout can take the password.
                                        crate::services::shelf::open_uri(
                                            "ms-settings:network-wifi",
                                        );
                                    }
                                }
                            }
                            ui::ControlHit::WifiScan => {
                                view.wifi_scanning = true;
                                crate::services::net::wifi_scan_now();
                            }
                            ui::ControlHit::WifiPower => {
                                let next = !view.wifi.unwrap_or(false);
                                log::info!("wifi power click -> {next}");
                                if crate::services::net::set_wifi(next).is_some() {
                                    view.wifi = Some(next);
                                }
                            }
                            ui::ControlHit::WifiBack => view.wifi_open = false,
                            ui::ControlHit::BtRow(_) => {
                                // WinRT has no connect call for an already
                                // paired device, so the row hands off.
                                crate::services::shelf::open_uri("ms-settings:bluetooth");
                            }
                            ui::ControlHit::BtScan => {
                                view.bt_scanning = true;
                                crate::services::net::bt_scan_now();
                            }
                            ui::ControlHit::BtBack => view.bt_open = false,
                            ui::ControlHit::BtPower => {
                                let next = !view.bluetooth.unwrap_or(false);
                                log::info!("bt power click next={next} view={:?}", view.bluetooth);
                                if crate::services::net::set_bluetooth(next).is_some() {
                                    view.bluetooth = Some(next);
                                }
                            }
                            ui::ControlHit::Tile(1) => {
                                view.dock_fixed = !view.dock_fixed;
                                let mut t = crate::services::settings::load();
                                crate::services::settings::set_bool(
                                    &mut t,
                                    "dock_fixed",
                                    view.dock_fixed,
                                );
                                crate::services::settings::save(&t);
                            }
                            ui::ControlHit::Tile(2) => {
                                // The tile opens the sheet; the radio toggle
                                // itself lives there as row 0.
                                view.wifi_open = false;
                                view.bt_open = true;
                                view.bt_scanning = true;
                                crate::services::net::bt_scan_now();
                            }
                            ui::ControlHit::Tile(3) => state.set_pinned(!view.pinned),
                            ui::ControlHit::Tile(_) => {}
                            ui::ControlHit::Circle(0) => {
                                // Do Not Disturb (focus).
                                crate::services::shelf::open_uri("ms-settings:quiethours");
                            }
                            ui::ControlHit::Circle(1) => {
                                // Screen clip / record — the OS shell's own.
                                crate::services::shelf::open_uri("ms-screenclip:");
                            }
                            ui::ControlHit::Circle(2) => {
                                crate::services::shelf::open_uri("ms-settings:appsfeatures");
                            }
                            ui::ControlHit::Circle(3) => {
                                crate::services::shelf::open_uri("ms-settings:notifications");
                            }
                            ui::ControlHit::Circle(4) => settings_window::request_open(),
                            ui::ControlHit::Circle(5) => {
                                // Refresh: rewind the poll clocks so the next
                                // frame re-reads network + volume + brightness
                                // instead of waiting out their intervals.
                                last_net = Instant::now() - NET_POLL;
                            }
                            ui::ControlHit::Circle(_) => {}
                            ui::ControlHit::Mute => {
                                let next = !view.muted;
                                audio.set_mute(next);
                                view.muted = next;
                            }
                            ui::ControlHit::Slider(0, frac) => {
                                let v = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
                                audio.set_volume(v);
                                view.volume_pct = v;
                            }
                            ui::ControlHit::Slider(1, frac) => {
                                let v = (frac * 100.0).round().clamp(0.0, 100.0) as u8;
                                crate::services::brightness::queue_brightness(v);
                                view.bright_pct = Some(v);
                            }
                            ui::ControlHit::Slider(_, _) => {}
                        }
                        dbg_reason(31);
                        redraw = true;
                    }
                }
                Event::RightClick { x, y } => {
                    let lx = x / scale - state.body_offset_x();
                    let ly = y / scale - state.body_offset_y();
                    // A right-click inside the open menu leaves it alone; a
                    // right-click on another tile moves the menu there, and a
                    // right-click anywhere else dismisses it.
                    if view.shelf_menu.as_ref().is_some_and(|m| {
                        ui::shelf::menu_contains(view.island_width, view.island_height, m, lx, ly)
                    }) {
                        continue;
                    }
                    if let Some(ui::shelf::Hit::Tile(i)) = view.shelf_hit(lx, ly) {
                        if let Some(item) = view.shelf.get(i) {
                            view.open_shelf_menu(ui::shelf::Menu {
                                path: item.path.clone(),
                                x: lx,
                                y: ly,
                                hover: None,
                            });
                            view.hover_shelf = None;
                            dbg_reason(35);
                            redraw = true;
                        }
                    } else if view.shelf_menu.is_some() {
                        view.close_shelf_menu();
                        dbg_reason(36);
                        redraw = true;
                    }
                }
                Event::CursorMoved { x, y } => {
                    // Same body-space translation as clicks (only arrives while
                    // the panel is interactive, so the frame-vs-body gap is the
                    // ear margin plus the collapsed-width centring).
                    let lx = x / scale - state.body_offset_x();
                    let ly = y / scale - state.body_offset_y();
                    let tab = view.tab_at(lx, ly);
                    let row = view.row_at(lx, ly);
                    let ctl = view.control_hit(lx, ly);
                    // The context menu floats above the tiles: hovering its rows
                    // highlights them and never lights the tile underneath.
                    let menu_hover = view.shelf_menu.as_ref().and_then(|m| {
                        ui::shelf::menu_hit(view.island_width, view.island_height, m, lx, ly)
                    });
                    if let Some(m) = view.shelf_menu.as_mut() {
                        m.hover = menu_hover;
                    }
                    // Copy-dropdown highlight while the detached preview's
                    // transformations menu is open.
                    let clip_menu_hover =
                        if view.clip_menu_open && view.active_tab == ui::CLIPBOARD_TAB {
                            view.clip_preview
                                .and_then(|pi| view.clip_entries.get(pi))
                                .and_then(|e| {
                                    let pr = ui::clipboard_preview::window_rect(
                                        view.island_width,
                                        view.island_height,
                                    );
                                    ui::clipboard_preview::menu_hit(pr, e, lx, ly)
                                })
                        } else {
                            None
                        };
                    if clip_menu_hover != view.clip_menu_hover {
                        view.clip_menu_hover = clip_menu_hover;
                    }
                    let shelf = if view.shelf_menu.is_some() {
                        None
                    } else {
                        view.shelf_hit(lx, ly).map(ui::shelf::Hit::index)
                    };
                    let clip = if view.active_tab == ui::CLIPBOARD_TAB && view.content_visible() {
                        ui::clipboard::card_at(
                            view.island_width,
                            view.island_height,
                            ui::row_band_top(),
                            &view.clip_entries,
                            &view,
                            crate::services::usage::now_secs(),
                            lx,
                            ly,
                        )
                    } else {
                        None
                    };
                    let lyric = ui::media::lyric_at(
                        view.island_width,
                        view.island_height,
                        ui::row_band_top(),
                        &view.media,
                        view.lyric_focus,
                        lx,
                        ly,
                    );
                    if tab != view.hover_tab
                        || row != view.hover_row
                        || ctl != view.hover_ctl
                        || shelf != view.hover_shelf
                        || lyric != view.hover_lyric
                        || clip != view.clip_hover
                    {
                        if clip != view.clip_hover {
                            // Hand the card we are leaving to the fade-out
                            // track before starting the new card's reveal.
                            // A selected card keeps its actions at rest, so it
                            // is never handed to the hover-out fade.
                            if let Some(old) = view.clip_hover {
                                retire_clip_hover(&mut view, old);
                            }
                            // Only a different card restarts the reveal; moving
                            // across other hit zones must not replay it.
                            view.clip_hover_anim = 0.0;
                        }
                        view.hover_tab = tab;
                        view.hover_row = row;
                        view.hover_ctl = ctl;
                        view.hover_shelf = shelf;
                        view.hover_lyric = lyric;
                        view.clip_hover = clip;
                        dbg_reason(11);
                    }
                    // Latched slider drag: the value follows the pointer's x.
                    if let Some(i) = sliding {
                        let frac = view.slider_frac(i, lx).unwrap_or(0.0);
                        apply_slider(&mut view, &audio, i, frac);
                    }
                    // Latched filmstrip drag: pointer delta scrolls horizontally
                    // 1:1, rubber-bands past either end, and tracks a rolling
                    // velocity for the inertial release.
                    if let Some(d) = clip_drag.as_mut() {
                        let dx = lx - d.start_x;
                        if dx.abs() >= 4.0 {
                            d.moved = true;
                        }
                        let now = Instant::now();
                        let elapsed = now.duration_since(d.last_time).as_secs_f32();
                        if elapsed > 0.001 && (lx - d.last_x).abs() > 0.01 {
                            let inst_v = (-(lx - d.last_x) / elapsed).clamp(-5000.0, 5000.0);
                            let alpha = (elapsed * 20.0).clamp(0.15, 1.0);
                            d.velocity += (inst_v - d.velocity) * alpha;
                            d.last_x = lx;
                            d.last_time = now;
                        }
                        let max_s = ui::clipboard::hist_scroll_max(
                            view.island_width,
                            view.island_height,
                            ui::row_band_top(),
                            &view.clip_entries,
                            &view,
                        );
                        let raw = d.start_scroll - dx;
                        if raw < 0.0 {
                            view.clip_hist_scroll = 0.0;
                            view.clip_hist_bounce =
                                (raw * 0.30).max(-ui::clipboard::MAX_OVERSCROLL);
                        } else if raw > max_s {
                            view.clip_hist_scroll = max_s;
                            view.clip_hist_bounce =
                                ((raw - max_s) * 0.30).min(ui::clipboard::MAX_OVERSCROLL);
                        } else {
                            view.clip_hist_scroll = raw;
                            view.clip_hist_bounce = 0.0;
                        }
                        view.clip_hist_bounce_vel = 0.0;
                        view.clip_hist_target = view.clip_hist_scroll;
                        view.clip_hist_vel = 0.0;
                    }
                    // The pointer moving is itself the reason to re-evaluate the
                    // peek/busy state on this frame.
                    redraw = true;
                }
                Event::CursorLeft => {
                    // The menu stays up until a click dismisses it, but its row
                    // highlight follows the pointer off the panel.
                    if let Some(m) = view.shelf_menu.as_mut() {
                        m.hover = None;
                    }
                    view.clip_menu_hover = None;
                    if let Some(old) = view.clip_hover.take() {
                        retire_clip_hover(&mut view, old);
                    }
                    if view.hover_tab.take().is_some()
                        | view.hover_row.take().is_some()
                        | view.hover_ctl.take().is_some()
                        | view.hover_shelf.take().is_some()
                        | view.hover_lyric.take().is_some()
                    {
                        dbg_reason(12);
                    }
                    // Treat leaving like a hover poll: the pill hears about it
                    // on this frame instead of at the next idle timeout.
                    redraw = true;
                }
                // Only the timer's typed edit listens; the relay that feeds it
                // is armed just while an edit is open (`window::set_typing`).
                Event::Key { vk } => {
                    let edit_kind =
                        if view.active_tab == ui::CLIPBOARD_TAB && view.clip_edit.is_some() {
                            view.clip_preview
                                .and_then(|pi| view.clip_entries.get(pi))
                                .map(ui::clipboard_preview::kind_of)
                        } else {
                            None
                        };
                    if let Some(kind) = edit_kind {
                        // Inline editor for the detached preview. Colour rows
                        // accept hex digits/#, text-like kinds accept any
                        // printable character (Shift+Enter breaks a line).
                        // Backspace, Enter (save) and Escape (cancel) work for
                        // both; the typing relay swallows them so they cannot
                        // leak to the app below.
                        let is_color = kind == ui::clipboard_preview::Kind::Color;
                        if vk == 0x1B {
                            view.clip_edit = None;
                            crate::platform::window::set_typing(view.clip_focus);
                        } else if vk == 0x0D && shift_held() && !is_color {
                            if let Some(buf) = view.clip_edit.as_mut() {
                                if buf.chars().count() < ui::clipboard_preview::MAX_EDIT_CHARS {
                                    buf.push('\n');
                                }
                            }
                        } else if vk == 0x0D {
                            let buf = view.clip_edit.clone().unwrap_or_default();
                            let entry = view
                                .clip_preview
                                .and_then(|pi| view.clip_entries.get(pi))
                                .cloned();
                            if let Some(entry) = entry {
                                if let Some(value) =
                                    ui::clipboard_preview::commit_value(&entry, &buf)
                                {
                                    clip.update_text(entry.at, &value);
                                    view.clip_entries = clip.snapshot();
                                    view.clip_edit = None;
                                    crate::platform::window::set_typing(view.clip_focus);
                                    view.clip_menu_open = false;
                                    view.clip_menu_hover = None;
                                }
                            }
                        } else if vk == 0x08 {
                            if let Some(buf) = view.clip_edit.as_mut() {
                                if is_color {
                                    if buf.chars().count() > 1 {
                                        buf.pop();
                                    }
                                } else {
                                    buf.pop();
                                }
                            }
                        } else if let Some(c) = vk_char(vk, shift_held()) {
                            if is_color {
                                if c.is_ascii_hexdigit() || c == '#' {
                                    if let Some(buf) = view.clip_edit.as_mut() {
                                        if buf.chars().count() < 9
                                            && !(c == '#' && buf.contains('#'))
                                        {
                                            buf.push(c);
                                        }
                                    }
                                }
                            } else if !c.is_control() {
                                if let Some(buf) = view.clip_edit.as_mut() {
                                    if buf.chars().count() < ui::clipboard_preview::MAX_EDIT_CHARS {
                                        buf.push(c);
                                    }
                                }
                            }
                        }
                        redraw = true;
                    } else if timer.key(vk, Instant::now()) {
                        view.timer = timer.view;
                        dbg_reason(5);
                        redraw = true;
                    } else if view.active_tab == ui::CLIPBOARD_TAB && view.clip_preview.is_some() {
                        // The preview overlay is modal: Esc, Enter/Space or a
                        // click dismisses it; arrows do not move the card
                        // selection underneath. Esc closes an open copy menu
                        // before dismissing the window itself.
                        if view.clip_menu_open && vk == 0x1B {
                            view.clip_menu_open = false;
                            view.clip_menu_hover = None;
                        } else if matches!(vk, 0x1B | 0x0D | 0x20) {
                            view.clip_preview = None;
                            view.clip_preview_anim = 0.0;
                            view.clip_edit = None;
                            view.clip_menu_open = false;
                            view.clip_menu_hover = None;
                            crate::platform::window::set_typing(view.clip_focus);
                        }
                        redraw = true;
                    } else if view.active_tab == ui::CLIPBOARD_TAB && (0x25..=0x28).contains(&vk) {
                        // Arrow-key card navigation: right starts at the first
                        // card; further presses walk along the single row.
                        let list = ui::clipboard::visible_default(&view.clip_entries, &view);
                        if !list.is_empty() {
                            let cur = view
                                .clip_sel
                                .and_then(|sel| list.iter().position(|&i| i == sel));
                            let next = match vk {
                                0x27 | 0x28 => cur.map_or(0, |p| (p + 1).min(list.len() - 1)),
                                0x25 | 0x26 => cur.map_or(0, |p| p.saturating_sub(1)),
                                _ => 0,
                            };
                            view.clip_sel = Some(list[next]);
                            view.clip_card_anim = 0.0;
                            // Keep the selected card inside the visible strip.
                            let top = ui::row_band_top();
                            let band_w = ui::clipboard::history_band(
                                view.island_width,
                                view.island_height,
                                top,
                            )
                            .w;
                            let left =
                                next as f32 * (ui::clipboard::CARD_W + ui::clipboard::CARD_GAP);
                            let right = left + ui::clipboard::CARD_W;
                            let max_s = ui::clipboard::hist_scroll_max(
                                view.island_width,
                                view.island_height,
                                top,
                                &view.clip_entries,
                                &view,
                            );
                            let mut s = view.clip_hist_scroll;
                            if left < s {
                                s = left;
                            } else if right > s + band_w {
                                s = right - band_w;
                            }
                            // Glide to reveal the selected card instead of
                            // teleporting the strip; touch/drag still writes
                            // the displayed scroll directly.
                            view.clip_hist_target = s.clamp(0.0, max_s);
                        }
                        redraw = true;
                    } else if view.clip_focus && view.active_tab == ui::CLIPBOARD_TAB {
                        if vk == 0x1B {
                            view.clip_focus = false;
                            crate::platform::window::set_typing(false);
                        } else if vk == 0x08 {
                            view.clip_query.pop();
                        } else if let Some(c) = vk_char(vk, shift_held()) {
                            if view.clip_query.chars().count() < 64 {
                                view.clip_query.push(c);
                            }
                        }
                        view.clip_caret = 0.0;
                        redraw = true;
                    }
                }
                Event::Wheel { delta, x, y } => {
                    // The detached colour window is modal: the wheel must not
                    // scroll the filmstrip or chips behind it.
                    let popout_modal = view.active_tab == ui::CLIPBOARD_TAB
                        && view
                            .clip_preview
                            .and_then(|pi| view.clip_entries.get(pi))
                            .is_some_and(|e| ui::clipboard::parse_color(&e.text).is_some());
                    if popout_modal {
                        // consumed
                    } else if view.active_tab == ui::CLIPBOARD_TAB && !view.peek {
                        let lx = x / scale - state.body_offset_x();
                        let ly = y / scale - state.body_offset_y();
                        let top = ui::row_band_top();
                        let steps =
                            delta as f32 / crate::platform::settings_window::WHEEL_DELTA as f32;
                        let band = ui::clipboard::chips_band(view.island_width, top);
                        if band.contains(lx, ly) {
                            let max_s = ui::clipboard::chip_scroll_max(
                                &view.clip_entries,
                                &view.clip_custom,
                                band.w,
                            );
                            let step = steps * 46.0;
                            ui::clipboard::wheel_strip(
                                view.clip_chip_scroll,
                                &mut view.clip_chip_target,
                                &mut view.clip_chip_bounce,
                                &mut view.clip_chip_bounce_vel,
                                step,
                                max_s,
                            );
                        } else {
                            let max_s = ui::clipboard::hist_scroll_max(
                                view.island_width,
                                view.island_height,
                                top,
                                &view.clip_entries,
                                &view,
                            );
                            let step = steps * 60.0;
                            ui::clipboard::wheel_strip(
                                view.clip_hist_scroll,
                                &mut view.clip_hist_target,
                                &mut view.clip_hist_bounce,
                                &mut view.clip_hist_bounce_vel,
                                step,
                                max_s,
                            );
                        }
                        redraw = true;
                    } else if view.active_tab == ui::USAGE_TAB && !view.peek {
                        let top = ui::row_band_top();
                        let col = ui::usage::column_at(
                            view.island_width,
                            view.island_height,
                            top,
                            &view.usage,
                            x / scale - state.body_offset_x(),
                        );
                        let max = ui::usage::max_scroll(
                            view.island_width,
                            view.island_height,
                            top,
                            &view.usage,
                            col,
                        );
                        let step = delta as f32
                            / crate::platform::settings_window::WHEEL_DELTA as f32
                            * crate::platform::settings_window::SCROLL_STEP;
                        // Only the column under the pointer moves; the frame
                        // loop eases `usage_scroll` toward this target.
                        view.usage_target[col] = (view.usage_target[col] - step).clamp(0.0, max);
                        redraw = true;
                    }
                }
                Event::Resized { .. } | Event::Redraw => {
                    dbg_reason(14);
                    redraw = true;
                }
                Event::Quit => return std::process::ExitCode::SUCCESS,
                // Tray right-click → "Settings…": the standalone window answers,
                // not the notch. This arm only nudges the renderer; the real
                // toggle lives next to the settings window's pump further down.
                // `WM_CLIPBOARDUPDATE`: cut the clipboard worker's sleep short
                // so the sequence counter is re-read this frame.
                Event::ClipboardChange => clip.wake(),

                Event::OpenSettings => {
                    crate::platform::settings_window::request_open();
                }
            }
        }
        // Wi-Fi/Bluetooth sheets belong to an open panel: folding it discards
        // them, so re-opening the notch starts on the control tiles again. A
        // shelf context menu is anchored to the open panel the same way.
        if !state.expanded() && (view.wifi_open || view.bt_open || view.shelf_menu.is_some()) {
            view.wifi_open = false;
            view.bt_open = false;
            view.close_shelf_menu();
            redraw = true;
        }
        STAGE.store(11, std::sync::atomic::Ordering::Relaxed);

        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 1
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }
        // Pull the latest snapshot every iteration. The worker publishes at 1 Hz,
        // so this is a mutex read, not a COM call.
        // A probe switch for the playback visuals: the app renders as if a
        // track is playing (placeholder art + fake title), so the pill row and
        // the auto-expand can be verified without a live media session.
        let snapshot = if std::env::var("ARC_DEMO_MEDIA").ok().as_deref() == Some("1") {
            // Visual probe: point the demo at a real cover file so the
            // art-dependent paths (mesh background, crossfade) can be verified
            // without a live playback session. The mesh comes from the same
            // palette extractor + 96px texture the worker uses.
            let (demo_art, demo_mesh) = std::env::var("ARC_ART_DEMO")
                .ok()
                .and_then(|p| std::fs::read(p).ok())
                .map(|bytes| crate::services::media::demo_art_handles(&bytes))
                .map_or((None, None), |(art, mesh)| (Some(art), mesh));
            // Synced lyrics + accent, so the media tab's lyric column can be
            // verified without a live player that happens to have LRCLIB hits.
            crate::services::media::MediaState {
                title: "Late Night Drive".into(),
                artist: "Example Artist".into(),
                source: "Demo".into(),
                playing: true,
                // Anchored at first use so the lyric column actually advances
                // while this probe runs, instead of freezing on one line.
                position: std::time::Duration::from_secs(
                    40 + {
                        static T0: std::sync::OnceLock<std::time::Instant> =
                            std::sync::OnceLock::new();
                        T0.get_or_init(std::time::Instant::now).elapsed().as_secs() % 170
                    },
                ),
                duration: Some(std::time::Duration::from_secs(210)),
                // `ARC_DEMO_LYRICS=0` keeps the demo track but drops lyrics, so
                // the no-lyrics media layout can be captured with the same cover.
                lyrics: if std::env::var("ARC_DEMO_LYRICS").ok().as_deref() == Some("0") {
                    Vec::new()
                } else {
                    crate::services::media::parse_lrc(
                        "[00:05.00] City lights are running slow\n\
                         [00:20.00] Every window's burning low\n\
                         [00:35.00] I keep the wheel and let it roll\n\
                         [00:50.00] Late night drive, nowhere to go\n\
                         [01:05.00] Static on the radio\n\
                         [01:20.00] Counting exits as they go",
                    )
                },
                accent: Some(crate::core::geom::Rgba::rgb(0.36, 0.55, 0.92)),
                art: demo_art,
                mesh: demo_mesh,
                ..Default::default()
            }
        } else {
            media.snapshot()
        };
        if snapshot != view.media {
            let lyrics_changed = snapshot.lyrics != view.media.lyrics;
            // The island does NOT open itself for playback. A Windows media
            // session can report "playing" forever (a browser tab left open,
            // a muted player, a stream the user forgot), and then the notch sat
            // open as a full panel with the pill unreachable — hovering it did
            // nothing because there was no pill to hover. Now-playing shows in
            // the pill and in the hover (peek) row; the panel opens on hover,
            // click or the hotkey, like every other surface.
            // A new cover dissolves over the old one instead of popping: keep
            // the outgoing art (unless a fade is already running) and restart
            // the crossfade spring for the incoming one.
            if snapshot.art != view.media.art
                // The colour morphs on the same spring as the cover. While
                // it runs, `accent_prev` holds the outgoing colour, so the
                // diff below (against the blended `media.accent`) cannot read
                // as a fresh target and restart the spring every frame.
                || (view.accent_prev.is_none()
                    && snapshot.accent != view.media.accent)
            {
                if view.art_prev.is_none() {
                    view.art_prev = view.media.art;
                }
                if view.accent_prev.is_none() {
                    view.accent_prev = view.media.accent;
                }
                art_fade = Spring::new(0.0, SpringConfig::SWAP);
                art_fade.set_target(1.0);
            }
            view.media = snapshot;
            // A new track brings a new palette mesh: keep the outgoing texture
            // and dissolve to the new one on the mesh clock.
            let new_mesh = view.media.mesh;
            if new_mesh != view.mesh_cur {
                view.mesh_prev = if new_mesh.is_some() { view.mesh_cur } else { None };
                view.mesh_cur = new_mesh;
                view.mesh_t = if view.mesh_prev.is_some() { 0.0 } else { 1.0 };
            }
            // A different lyric sheet is a hard cut: place the focus on the
            // new current line so the list does not roll in from the old
            // track's verse. Ordinary line changes ease below.
            if lyrics_changed {
                let target = view.media.current_lyric().unwrap_or(0) as f32;
                view.lyric_focus = target;
                view.lyric_age = 0.0;
                view.lyric_last = view.media.current_lyric();
            }
            dbg_reason(15);
            redraw = true;
        }

        STAGE.store(12, std::sync::atomic::Ordering::Relaxed);
        // Same rule for the sampler: the 1 Hz worker republishes, this only
        // notices a change and marks the frame dirty.
        let latest = stats.snapshot();
        if latest.current != view.stats.current {
            view.stats = latest;
            dbg_reason(16);
            redraw = true;
        }

        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 2
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }
        let now = Instant::now();
        // Cap the integrator's step at two display frames. A click or hotkey
        // can land after a 200 ms park, and a 100 ms step threw the morph
        // springs ~43 % of the way to their targets in one frame: the panel
        // "opened instantly, no animation". 33 ms keeps a late transition a
        // late transition instead of a jump.
        let dt = now.duration_since(last).min(Duration::from_millis(33));
        DBG_POLL_US.store(
            now.duration_since(dbg_loop0).as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );

        // The idle pet animates on its own clock: the frame index is a pure
        // function of wall time, so a changed frame means repaint. Only the
        // collapsed pill draws the sprite, so the panel-open case skips the
        // check entirely — no 5 Hz wakeups while the user reads the panel.
        // The listening pill hides the pet, so it also stops its repaints.
        if !state.expanded() && pet_on && view.listen.is_none() {
            let frame = pet.frame_at(now);
            if frame != view.pet {
                view.pet = frame;
                dbg_reason(17);
                redraw = true;
            }
        }

        // VLM answer: shown as a banner. `None` is "no runtime / model /
        // capture" — a miss, not a crash, so it gets a plain banner too.
        // The transcript arrives first, while `decide` still grinds on the
        // screen grab, so the pill proves it heard the right words.
        // The listening capsule owns the pill while a command is in flight:
        // grown on speech onset (or the hotkey), given the transcript when it
        // lands, and dropped the moment the answer exists — the result rides
        // the HUD banner, so the capsule never lingers showing stale words.
        if let Ok(reply) = vlm_rx.try_recv() {
            // A cancelled or superseded run's answer: drop it without acting.
            // The mic may have moved on while `decide` was still grinding on
            // a screen grab; an answer from that old run must not execute.
            if let VlmReply::Done(Some(token), _) = &reply {
                if *token != run_gen.load(std::sync::atomic::Ordering::SeqCst) {
                    log::info!("vlm: dropped stale answer from run {token}");
                    continue;
                }
            }
            let mut run_token: Option<u64> = None;
            let done = match reply {
                VlmReply::Listening => {
                    // The mic takes the notch: an open panel folds so the
                    // transcript has the capsule's full surface.
                    state.set_listen(true);
                    ui::listen::arm(view.listen.get_or_insert_with(Default::default));
                    listen_opened = Some(now);
                    crate::services::stt::set_cancel_armed(true);
                    dbg_reason(21);
                    redraw = true;
                    None
                }
                VlmReply::Partial(text) => {
                    // The words arrive as they are spoken; each refresh
                    // replaces the line rather than appending to it.
                    let mut l = view.listen.take().unwrap_or_default();
                    ui::listen::push_phrase(&mut l.lines, &text);
                    if let Some(line) = l.lines.first() {
                        state.set_listen_w(ui::listen::width_for(line, LISTEN_MAX_W));
                    }
                    view.listen = Some(l);
                    state.set_listen(true);
                    listen_opened = Some(now);
                    dbg_reason(21);
                    redraw = true;
                    None
                }
                VlmReply::Heard(phrase) => {
                    let mut l = view.listen.take().unwrap_or_default();
                    ui::listen::push_phrase(&mut l.lines, &phrase);
                    if let Some(line) = l.lines.first() {
                        state.set_listen_w(ui::listen::width_for(line, LISTEN_MAX_W));
                    }
                    view.listen = Some(l);
                    state.set_listen(true);
                    listen_opened = None;
                    dbg_reason(21);
                    redraw = true;
                    None
                }
                VlmReply::Cancelled => {
                    // Only a run in flight reacts; a stray cancel with the
                    // pill idle is ignored rather than painting a banner
                    // over nothing. The banner is built here — the shared
                    // `Done` path only knows how to narrate a decision.
                    if vlm_busy || state.listening() {
                        run_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        crate::services::stt::set_cancel_armed(false);
                        crate::services::stt::request_stop();
                        vlm_busy = false;
                        listen_opened = None;
                        state.set_listen(false);
                        mark_listen_out(&mut view);
                        hud.arm(
                            hud::Hud::Notification {
                                app: "Arc".into(),
                                title: "cancelled".into(),
                                body: "nothing happened — ask again whenever".into(),
                            },
                            now,
                        );
                        view.hud = hud.current();
                        view.hud_alpha = hud.fade;
                        view.hud_pct = hud.display_pct();
                        dbg_reason(21);
                        redraw = true;
                    }
                    None
                }
                VlmReply::Stage(line) => {
                    // One caption while the screen is being grabbed, so the
                    // pill narrates ("peeking out the window…") instead of
                    // parking on the transcript for tens of seconds.
                    if state.listening() && !state.expanded() {
                        let mut l = view.listen.take().unwrap_or_default();
                        l.lines.clear();
                        ui::listen::push_phrase(&mut l.lines, &line);
                        if let Some(line) = l.lines.first() {
                            state.set_listen_w(ui::listen::width_for(line, LISTEN_MAX_W));
                        }
                        view.listen = Some(l);
                        dbg_reason(21);
                        redraw = true;
                    }
                    None
                }
                VlmReply::Done(token, done) => {
                    run_token = token;
                    Some(done)
                }
            };
            if let Some(done) = done {
                listen_opened = None;
                // Armed the whole time effects run: a cancel landing between
                // two steps sets this, so the rest of the chain is skipped
                // and the banner says what actually happened.
                let mut run_cancelled = false;
                let mut speak_answer = false;
                // Action commands already act; a pill restating the action
                // name and a made-up confidence says nothing. Only answers,
                // failures and cancellations get a banner.
                let mut quiet = false;
                let (mut title, mut body) = match done {
                    Some(d) if d.action == "answer" => {
                        vlm_busy = false;
                        // A general question answered by the local model: the
                        // text is the reply (no action to run) and, like a
                        // status answer, it is worth saying aloud when TTS is on.
                        speak_answer = true;
                        let reply = d.query.as_deref().unwrap_or("").trim().to_string();
                        if reply.is_empty() {
                            quiet = true;
                        }
                        ("answer".into(), reply)
                    }
                    Some(d) if d.action != "none" => {
                        vlm_busy = false;
                        // Status answers are the ones worth saying aloud;
                        // action commands already act, so their banner stays
                        // silent.
                        speak_answer = answers::is_status(&d.action);
                        // One level of `then` gives compound phrases two steps
                        // without a planner: "open notepad and type hi" arrives
                        // as open_app + type_text.
                        let mut steps = vec![d.clone()];
                        steps.extend(d.then.clone().unwrap_or_default());
                        // Windows present before the run: a step that opens an
                        // app hands the focus to whatever window is new.
                        let mut known = crate::platform::input::windows();
                        for (i, step) in steps.iter().enumerate() {
                            // Cancel landed while an earlier step ran: this
                            // step's effects are computed but not yet run, so
                            // stopping here leaves at most the previous step
                            // on screen — the honest "partial" cut.
                            if run_token.is_some_and(|t| {
                                t != run_gen.load(std::sync::atomic::Ordering::SeqCst)
                            }) {
                                run_cancelled = true;
                                break;
                            }
                            let q = step.query.as_deref().unwrap_or("");
                            let mut effects = crate::services::actions::effects_for(&step.action);
                            // "open chrome and search X" comes back as
                            // open_chrome with the words in query; the search
                            // wins over the bare launch.
                            let hit = match step.action.as_str() {
                                "search_web" | "open_chrome" => {
                                    crate::services::actions::search_effect(q)
                                }
                                "search_images" => crate::services::actions::image_search_effect(q),
                                "open_app" => crate::services::actions::open_app_effect(q),
                                "open_settings" => crate::services::actions::settings_effect(q),
                                "open_website" => crate::services::actions::website_effect(q),
                                "play_music" => {
                                    crate::services::play::start(q);
                                    None
                                }
                                "volume_set" => crate::services::actions::volume_effect(q),
                                "brightness_set" => crate::services::actions::brightness_effect(q),
                                "focus_app" => crate::services::actions::focus_effect(q),
                                "type_text" if !q.trim().is_empty() => {
                                    Some(crate::services::actions::Effect::TypeText(q.to_string()))
                                }
                                _ => None,
                            };
                            if let Some(e) = hit {
                                effects = vec![e];
                            }
                            log::info!("act: {:?} -> {:?}", step.action, effects);
                            if i > 0 {
                                // The previous step opened a window; typing before
                                // it owns the focus lands in the window the user
                                // was on. Wait for the newcomer, then focus it.
                                crate::platform::input::focus_new_window(&known, 4000);
                            }
                            if !effects.is_empty() {
                                run_effects(
                                    &effects,
                                    &audio,
                                    &media,
                                    &mut timer,
                                    &mut view,
                                    Instant::now(),
                                );
                                known = crate::platform::input::windows();
                            }
                        }
                        // Status queries have nothing to run: the banner is the
                        // answer, built from state Arc already reads every frame
                        // (GetLocalTime, the media worker's snapshot).
                        match d.action.as_str() {
                            "check_time" => {
                                let st = unsafe { GetLocalTime() };
                                (
                                    "check time".into(),
                                    format!("{:02}:{:02}", st.wHour, st.wMinute),
                                )
                            }
                            "weather" => {
                                let body = weather
                                    .snapshot()
                                    .map(|s| s.answer())
                                    .unwrap_or_else(|| "no forecast — offline".into());
                                ("weather".into(), body)
                            }
                            "what_is_playing" => {
                                let ms = media.snapshot();
                                let body = if ms.title.is_empty() {
                                    "nothing playing".to_string()
                                } else {
                                    let mut b = if ms.playing {
                                        ms.title.clone()
                                    } else {
                                        format!("paused — {}", ms.title)
                                    };
                                    if !ms.artist.is_empty() {
                                        b.push_str(&format!(" · {}", ms.artist));
                                    }
                                    b
                                };
                                ("now playing".into(), body)
                            }
                            "check_date" => {
                                let st = unsafe { GetLocalTime() };
                                (
                                    "check date".into(),
                                    answers::date(st.wYear, st.wMonth, st.wDay, st.wDayOfWeek),
                                )
                            }
                            "battery" => {
                                let p = power::read();
                                (
                                    "battery".into(),
                                    answers::battery(
                                        p.as_ref().and_then(|p| p.percent),
                                        p.is_some_and(|p| p.plugged),
                                        p.is_some_and(|p| p.charging),
                                    ),
                                )
                            }
                            "check_cpu" => (
                                "check cpu".into(),
                                answers::cpu(view.stats.current.cpu_percent),
                            ),
                            "check_memory" => {
                                let c = &view.stats.current;
                                (
                                    "check memory".into(),
                                    answers::memory(c.memory_used, c.memory_total),
                                )
                            }
                            "check_disk" => {
                                let c = &view.stats.current;
                                (
                                    "check disk".into(),
                                    answers::disk(c.disk_free, c.disk_total),
                                )
                            }
                            "check_network" => {
                                let n = net::sample(false);
                                (
                                    "check network".into(),
                                    answers::network(n.online, n.ssid.as_deref(), n.vpn.as_deref()),
                                )
                            }
                            "check_timer" => (
                                "check timer".into(),
                                answers::timer(timer.view.remaining, timer.view.running),
                            ),
                            _ => {
                                match answers::receipt(&d.action, d.query.as_deref().unwrap_or(""))
                                {
                                    Some(body) => (d.action.clone(), body),
                                    None => {
                                        quiet = true;
                                        (d.action.clone(), String::new())
                                    }
                                }
                            }
                        }
                    }
                    Some(_) | None => {
                        // Nothing to say: a wake with no matching action (or no
                        // transcript at all) just closes the capsule. A banner
                        // for every empty run is noise over the notch.
                        vlm_busy = false;
                        quiet = true;
                        (String::new(), String::new())
                    }
                };
                if run_cancelled {
                    // At most one step ran before the cut; say that instead
                    // of narrating the steps that never happened.
                    speak_answer = false;
                    title = "cancelled".into();
                    body = "stopped — the rest was not done".into();
                }
                if speak_answer && view.tts_on && !view.tts_voice.is_empty() && !body.is_empty() {
                    crate::services::tts::speak(&body, &view.tts_voice);
                }
                // Answers and action receipts stay on the pill: it holds the
                // reply, types it in, then folds on its own clock. Panel
                // commands stay quiet, cancellations keep the banner.
                if !quiet && !run_cancelled {
                    // The pill owns the receipt: fold an open panel first so the
                    // pill has its own surface instead of drawing over the panel.
                    if state.expanded() {
                        state.toggle();
                    }
                    let mut l = view.listen.take().unwrap_or_default();
                    ui::listen::answer(&mut l, &body);
                    if let Some(line) = l.lines.last() {
                        state.set_listen_w(ui::listen::width_for(line, LISTEN_MAX_W));
                    }
                    view.listen = Some(l);
                    state.set_listen(true);
                } else {
                    state.set_listen(false);
                    mark_listen_out(&mut view);
                    if !quiet || run_cancelled {
                        hud.arm(
                            hud::Hud::Notification {
                                app: "Arc".into(),
                                title,
                                body,
                            },
                            now,
                        );
                    }
                }
                view.hud = hud.current();
                view.hud_alpha = hud.fade;
                view.hud_pct = hud.display_pct();
                dbg_reason(21);
                redraw = true;
                // Every resolution of the run ends the cancel window; the next
                // record arms it again at its open. Disarming only here keeps
                // the window open while the steps above execute.
                crate::services::stt::set_cancel_armed(false);
            }
        }
        // A wake run with nothing behind it: stt gives up after ARM_SECS, so
        // drop the capsule here too instead of leaving it up forever.
        if listen_opened.is_some_and(|t| now.duration_since(t) > std::time::Duration::from_secs(13))
        {
            listen_opened = None;
            crate::services::stt::request_stop();
            state.set_listen(false);
            mark_listen_out(&mut view);
            dbg_reason(21);
            redraw = true;
        }
        // The glow's clock runs at frame rate for as long as the run is up:
        // the intro, the burst and the hue drift all read from it, and
        // advancing it on a coarser cadence is what made the ring visibly
        // jump. Nothing here reads the mic — the level meter went away with
        // the bars.
        // The outro clock keeps running with the mic already off, so the fade
        // finishes even though nothing is transcribing anymore; only then does
        // the slot go away.
        let mut listen_done = false;
        let mut listen_fold = false;
        if let Some(l) = view.listen.as_mut() {
            if l.out {
                l.t += dt.as_secs_f32();
                listen_done = l.t >= ui::listen::OUT_SECS;
            } else if l.done {
                // The answer's clock: while TTS is speaking, the words follow
                // the voice's own progress (held at zero so the fold waits for
                // the audio); once silent, the reading hold counts and folds.
                l.t += dt.as_secs_f32();
                if let Some(f) = crate::services::tts::progress() {
                    l.speech = Some(f);
                    l.hold = 0.0;
                } else {
                    l.speech = None;
                    l.hold += dt.as_secs_f32();
                }
                listen_fold = l.hold >= ui::listen::HOLD_SECS && l.speech.is_none();
                redraw = true;
            } else if state.listening() {
                l.t += dt.as_secs_f32();
                redraw = true;
            }
        }
        if listen_fold {
            state.set_listen(false);
            mark_listen_out(&mut view);
        }
        if listen_done {
            view.listen = None;
            redraw = true;
        }
        STAGE.store(13, std::sync::atomic::Ordering::Relaxed);
        // HUD layer: expiry first (a HUD that just went away needs a repaint),
        // then the power poll. The getter is cheap and in-process, so it runs on
        // a half-second cadence right here rather than on a worker thread.
        if hud.step(now) {
            // The dissolve keeps the expired copy on screen for its ramp:
            // `last_shown` hands back the old HUD until the fade bottoms out.
            view.hud = hud.last_shown();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(18);
            redraw = true;
        }
        // Notification-banner probe: `ARC_DEMO_NOTIFY=1` fires a toast every
        // 5 s so the two-line banner can be verified without a real listener.
        if std::env::var("ARC_DEMO_NOTIFY").ok().as_deref() == Some("1") && now >= next_notif {
            next_notif = now + std::time::Duration::from_secs(5);
            hud.arm(
                hud::Hud::Notification {
                    app: "Outlook".into(),
                    title: "Design review".into(),
                    body: "Arc notch dock is ready for review".into(),
                },
                now,
            );
            view.hud = hud.current();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(20);
            redraw = true;
        }
        // Both polls below block on the OS (power: a WMI/API read; net: a
        // WLAN query that costs ~80 ms). Running them mid-morph stalls the
        // spring by a whole display frame, so they wait for the island to
        // settle — a HUD that arms 300 ms later is invisible, a morph that
        // hitches is not.
        STAGE.store(14, std::sync::atomic::Ordering::Relaxed);
        let settled = !state.busy();
        if settled && now.duration_since(last_power) >= POWER_POLL {
            last_power = now;
            STAGE.store(21, std::sync::atomic::Ordering::Relaxed);
            if let Some(p) = power::read() {
                STAGE.store(22, std::sync::atomic::Ordering::Relaxed);
                let armed = power_hud(&p, &mut last_power_state, now, &mut hud);
                if armed {
                    view.hud = hud.current();
                    view.hud_alpha = hud.fade;
                    view.hud_pct = hud.display_pct();
                    dbg_reason(19);
                }
                view.power = Some(p);
                redraw = true;
            }
        }
        if settled && now.duration_since(last_net) >= NET_POLL {
            last_net = now;
            // WinRT Bluetooth probe only while the Home tab can show it.
            STAGE.store(23, std::sync::atomic::Ordering::Relaxed);
            let want_radio = view.active_tab == ui::HOME_TAB || view.wifi_open || view.bt_open;
            let net_state = net::sample(want_radio);
            STAGE.store(24, std::sync::atomic::Ordering::Relaxed);
            let mut armed = net_hud(&net_state, &mut last_net_state, now, &mut hud);
            // The SSID is not just a HUD: the Home tab shows it standing, and
            // so are the radio states their picker switches draw.
            view.ssid = net_state.ssid.clone();
            if want_radio {
                // A probe that fails says nothing; keep the last known state
                // instead of blinking both switches off.
                if net_state.wifi.is_some() {
                    view.wifi = net_state.wifi;
                }
                if net_state.bluetooth.is_some() {
                    view.bluetooth = net_state.bluetooth;
                }
            }
            // Removable drives: appear/eject transitions only, same rule.
            let drive = status::removable_drive();
            STAGE.store(27, std::sync::atomic::Ordering::Relaxed);
            if matches!(last_drive, Some(prev) if prev != drive) {
                hud.arm(hud::Hud::Drive(drive.clone()), now);
                armed = true;
            }
            last_drive = Some(drive);
            if armed {
                view.hud = hud.current();
                view.hud_alpha = hud.fade;
                view.hud_pct = hud.display_pct();
                dbg_reason(20);
                redraw = true;
            }
        }
        if view.wifi_open
            && now.duration_since(last_scan_poll) >= std::time::Duration::from_millis(200)
        {
            last_scan_poll = now;
            let (scanning, aps) = net::wifi_scan();
            if view.wifi_scanning != scanning || view.wifi_aps != aps {
                view.wifi_scanning = scanning;
                view.wifi_aps = aps;
                redraw = true;
            }
        }

        if view.bt_open && now.duration_since(last_bt_poll) >= std::time::Duration::from_millis(200)
        {
            last_bt_poll = now;
            let (scanning, devs) = net::bt_devices();
            if view.bt_scanning != scanning || view.bt_devices != devs {
                view.bt_scanning = scanning;
                view.bt_devices = devs;
                redraw = true;
            }
        }

        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 3
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }
        STAGE.store(15, std::sync::atomic::Ordering::Relaxed);
        // Audio: read the worker's snapshot every frame (a mutex read) and arm
        // the volume HUD on change.
        let a = audio.snapshot();
        view.procs = procs.snapshot();
        let clip_entries = clip.snapshot();
        let clip_enabled = clip.enabled();
        view.weather = weather.snapshot();
        if clip_entries != view.clip_entries || clip_enabled != view.clip_enabled {
            // Keep an open preview pointing at the same copy when a new clip
            // lands at the top and shifts every index down by one.
            if let Some(p) = view.clip_preview {
                let at = view.clip_entries.get(p).map(|e| e.at);
                view.clip_preview = at.and_then(|at| clip_entries.iter().position(|e| e.at == at));
            }
            view.clip_entries = clip_entries;
            view.clip_enabled = clip_enabled;
            dbg_reason(22);
            redraw = true;
        }
        // A fresh copy: the pill bounces and shows the payload's head,
        // shortened with `...` (vnotch-copy). The worker's counter moves once
        // per clipboard change — consent off still counts, because the HUD is
        // the click's feedback, not history — so this fires once per copy even
        // when the same text is copied twice.
        let copies = clip.copy_count();
        if copies != last_copies {
            last_copies = copies;
            if !state.expanded() {
                state.kick_pop();
            }
            // Consent off means no history, but the HUD is feedback, not
            // storage — read the head straight off the clipboard without
            // recording it so the confirm pill still shows what was copied.
            let preview = view
                .clip_entries
                .first()
                .map(|e| e.preview(24))
                .or_else(|| {
                    crate::services::clipboard::paste()
                        .map(|t| crate::services::clipboard::preview(&t, 24))
                        .or_else(crate::services::clipboard::image_label)
                })
                .unwrap_or_default();
            hud.arm(hud::Hud::Copied(preview), now);
            view.hud = hud.current();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(27);
            redraw = true;
        }
        let cal = cals.snapshot();
        if cal != view.cal {
            view.cal = cal;
            dbg_reason(23);
            redraw = true;
        }
        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 4
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }

        let usg = if std::env::var("ARC_MOCK_USAGE").is_ok() {
            crate::services::usage::mock_snapshot(crate::services::usage::now_secs() as i64)
        } else {
            usage.snapshot()
        };
        if usg != view.usage {
            view.usage = usg;
            dbg_reason(24);
            redraw = true;
        }
        let dl = downloads.snapshot();
        if dl != view.downloads {
            view.downloads = dl;
            dbg_reason(25);
            redraw = true;
        }
        // Wall clock for the header status strip: one GetLocalTime per tick,
        // redraw only when the displayed minute rolls over.
        let st = unsafe { GetLocalTime() };
        let clock = format!("{:02}:{:02}", st.wHour, st.wMinute);
        if clock != view.clock {
            view.clock = clock;
            redraw = true;
        }
        let today = crate::ui::calendar::Today {
            y: st.wYear as i32,
            m: st.wMonth as u32,
            d: st.wDay as u32,
        };
        if view.today != today {
            view.today = today;
            redraw = true;
        }
        // While the volume slider is being dragged the pointer owns the value:
        // the endpoint read-back lands a frame behind the write, and letting it
        // win here would yank the fill backwards mid-drag.
        if let Some(v) = a.volume {
            if sliding != Some(0) && v != view.volume_pct {
                view.volume_pct = v;
                redraw = true;
            }
        }
        // Brightness: the value Arc last wrote (the panel's read-back is a
        // 1.5 s poll of the hardware, so it only owns the value once the panel
        // has caught up). Armed on every change, not on a poll's worth of
        // change: the gauge shows the value at once, so a slider drag tracks
        // the pointer instead of stepping at the poll's cadence.
        let bright = crate::services::brightness::cached();
        if bright != view.bright_pct {
            view.bright_pct = bright;
            redraw = true;
        }
        if let Some(b) = bright {
            let changed = match last_brightness.replace(b) {
                Some(prev) => prev != b,
                None => false,
            };
            if changed {
                hud.arm(hud::Hud::Brightness(b), now);
                view.hud = hud.current();
                view.hud_alpha = hud.fade;
                view.hud_pct = hud.display_pct();
                dbg_reason(26);
                redraw = true;
            }
        }
        // Brightness: the value Arc last wrote (the panel's read-back is a
        // 1.5 s poll of the hardware, so it only owns the value once the panel
        // has caught up). Armed on every change, not on a poll's worth of
        // change: the gauge shows the value at once, so a slider drag tracks
        // the pointer instead of stepping at the poll's cadence.
        let bright = crate::services::brightness::cached();
        if bright != view.bright_pct {
            view.bright_pct = bright;
            redraw = true;
        }
        if let Some(b) = bright {
            let changed = match last_brightness.replace(b) {
                Some(prev) => prev != b,
                None => false,
            };
            if changed {
                hud.arm(hud::Hud::Brightness(b), now);
                view.hud = hud.current();
                view.hud_alpha = hud.fade;
                view.hud_pct = hud.display_pct();
                dbg_reason(26);
                redraw = true;
            }
        }
        // Brightness: the value Arc last wrote (the panel's read-back is a
        // 1.5 s poll of the hardware, so it only owns the value once the panel
        // has caught up). Armed on every change, not on a poll's worth of
        // change: the gauge shows the value at once, so a slider drag tracks
        // the pointer instead of stepping at the poll's cadence.
        let bright = crate::services::brightness::cached();
        if bright != view.bright_pct {
            view.bright_pct = bright;
            redraw = true;
        }
        if let Some(b) = bright {
            let changed = match last_brightness.replace(b) {
                Some(prev) => prev != b,
                None => false,
            };
            if changed {
                hud.arm(hud::Hud::Brightness(b), now);
                view.hud = hud.current();
                view.hud_alpha = hud.fade;
                view.hud_pct = hud.display_pct();
                dbg_reason(26);
                redraw = true;
            }
        }
        match a.muted {
            Some(m) if m != view.muted => {
                view.muted = m;
                redraw = true;
            }
            _ => {}
        }
        if volume_hud(&a, &mut last_audio_state, now, &mut hud) {
            view.hud = hud.current();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(27);
            redraw = true;
        }

        // The countdown runs on its own clock: while one is up the pill shows
        // it, so the frame is dirty every second regardless of hover or media.
        if timer.view.remaining != view.timer.remaining
            || timer.view.preset != view.timer.preset
            || timer.view.editing != view.timer.editing
        {
            view.timer = timer.view;
            dbg_reason(28);
            redraw = true;
        }
        if timer.step(now) {
            // Hit zero: tray balloon, then the pill returns to idle.
            crate::platform::tray::notify("Timer", &format!("{} is up", view.timer.label()));
            hud.arm(
                Hud::Timer {
                    remaining: 0,
                    running: false,
                },
                now,
            );
            view.hud = hud.current();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(29);
            redraw = true;
        } else if timer.running {
            hud.arm(
                Hud::Timer {
                    remaining: timer.view.remaining,
                    running: true,
                },
                now,
            );
            view.hud = hud.current();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(30);
            redraw = true;
        }
        // Countdown digits turn like an odometer: any label change (a tick, a
        // preset, a typed edit) starts a roll from the old face.
        let timer_label = view.timer.label();
        if timer_label != view.timer_label {
            let from = std::mem::take(&mut view.timer_label);
            view.timer_roll = Some(ui::TimerRoll { from, t: 0.0 });
            view.timer_label = timer_label;
            redraw = true;
        }
        if let Some(r) = &mut view.timer_roll {
            r.t += dt.as_secs_f32();
            if r.t < ui::TIMER_ROLL_SECS + ui::TIMER_ROLL_STAGGER * 8.0 {
                redraw = true;
            } else {
                view.timer_roll = None;
            }
        }
        // The water reminder runs on its own clock; hitting zero fires the
        // tray balloon and the day's count is persisted, so the drink the
        // notification asks for is recorded.
        let wdt = now.duration_since(water_clock);
        water_clock = now;
        water_acc += wdt.as_secs_f32();
        let whole = water_acc.floor();
        water_acc -= whole;
        if whole >= 1.0 && water.tick(now) {
            crate::platform::tray::notify("Water", "Time to drink water");
        }
        if view.water != water.state() {
            view.water = water.state();
            dbg_reason(28);
            redraw = true;
        }

        // The crossfade runs last, after every arm/expiry of this iteration,
        // so the alpha it paints with already reflects this frame's HUD.
        if hud.advance(dt.as_secs_f32()) {
            view.hud = hud.last_shown();
            view.hud_alpha = hud.fade;
            view.hud_pct = hud.display_pct();
            dbg_reason(32);
            redraw = true;
        }

        // Hover is polled, not message-driven (the collapsed window is
        // click-through), so it has to be stepped even on frames where nothing
        // else woke us up. The raw-input wake relay (`WM_MOUSE_WAKE`) makes
        // the poll land within milliseconds of an approach/leave while
        // resting on the pill. The machine's pause is hysteresis, not a
        // timeout: the exact band decides entry, the band (grown by a few px)
        // decides folding — a hand resting on the pill's edge holds the
        // current mode instead of entering/leaving every jitter step.
        let stay_margin = overlay.dpi().snap(8.0) as i32;
        // Dock Mode "Fixed": hover never peeks the island (clicks still open
        // the panel), so the enter signal is suppressed at the source.
        let po = if view.dock_fixed {
            false
        } else {
            overlay.pointer_over(0)
        };
        let po_stay = overlay.pointer_over(stay_margin);
        let hover_changed = state.hover_step(po, po_stay);
        // The tab swap runs its own springs; while either is live the island
        // repaints so the crossfade/rise plays out.
        let swap_busy = view.tab_swap.step(dt.as_secs_f32());
        // Visualizer bars chase the loopback spectrum. When capture is
        // unavailable (no endpoint, non-float mix format) the meter peak feeds
        STAGE.store(16, std::sync::atomic::Ordering::Relaxed);
        // all four with a per-bar slant so the row still reads as motion.
        let a = audio.snapshot();
        // ARC_SPECTRUM_ALWAYS opens loopback with no player attached — the only
        // way to test the capture path in isolation.
        let want_viz = !view.viz_off;
        audio.set_spectrum(
            want_viz && (view.media.playing || std::env::var_os("ARC_SPECTRUM_ALWAYS").is_some()),
        );
        let levels = a.bands.unwrap_or_else(|| {
            let p = a.peak.unwrap_or(0.0);
            std::array::from_fn(|i| (p * (1.0 - 0.12 * i as f32)).max(0.0))
        });
        let viz_busy = want_viz && view.viz.step(dt.as_secs_f32(), levels, view.media.playing);
        // ARC_DBG_VIZ: sample peak/playing/busy so a stuck rest state is
        // distinguishable from a paused player (~4 lines/s on stderr).
        if std::env::var_os("ARC_DBG_VIZ").is_some() {
            use std::io::Write as _;
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            if N.fetch_add(1, Ordering::Relaxed) % 15 == 0 {
                let _ = writeln!(
                    std::io::stderr(),
                    "VIZ p={:.3} bands={:?} playing={} busy={viz_busy} t={:?}",
                    a.peak.unwrap_or(0.0),
                    a.bands,
                    view.media.playing,
                    levels,
                );
            }
        }
        // A morph that starts on this iteration must not integrate the gap
        // since the last painted frame: after a park that gap is the whole poll
        // interval (clamped to 100 ms), which threw the drop spring 43 % of the
        // way to its target in a single step — the pill popped, then crawled.
        // Starting from a zero step lets the spring ramp from rest on the next
        // frame's normal dt.
        // Settings-sheet knobs and the cover crossfade ride the same frame:
        // the knob springs retarget to each toggle's state, the art spring
        // blends a track's new cover over the old one (started when the
        // snapshot swaps it).
        let mut knob_busy = false;
        for (i, target) in [
            pet_on,
            clip.enabled(),
            view.accent_progress,
            view.dock_fixed,
            view.tts_on,
            !view.viz_off,
            !view.ambient_off,
            view.autostart,
        ]
        .into_iter()
        .enumerate()
        {
            knob_springs[i].set_target(if target { 1.0 } else { 0.0 });
            knob_busy |= knob_springs[i].step(dt.as_secs_f32());
            view.knob_t[i] = knob_springs[i].value().clamp(0.0, 1.0);
        }
        // Settings window: hover fade + the tab-reveal spring (0 on a section
        // switch → 1 settled). Both keep repainting only while the window is up.
        hover_s.set_target(if settings_ui.hover.is_some() {
            1.0
        } else {
            0.0
        });
        knob_busy |= hover_s.step(dt.as_secs_f32());
        settings_ui.hover_t = hover_s.value().clamp(0.0, 1.0);
        tab_s.set_target(1.0);
        knob_busy |= tab_s.step(dt.as_secs_f32());
        settings_ui.tab_t = tab_s.value().clamp(0.0, 1.0);
        if settings_ui.focus {
            let on = (last_caret_blink.elapsed().as_millis() / 530) % 2 == 0;
            if on != settings_ui.caret {
                settings_ui.caret = on;
                settings_dirty = true;
            }
        } else {
            settings_ui.caret = false;
        }
        // New tiles fade and settle upward; the delayed springs keep the
        // island repainting until the last one has arrived.
        let pop_busy = view.step_shelf_pop(dt.as_secs_f32());
        let shelf_hover_busy = view.step_shelf_hover(
            if view.active_tab == ui::SHELF_TAB {
                view.hover_shelf
            } else {
                None
            },
            dt.as_secs_f32(),
        );
        // The context menu pops in from the pointer on the open spring. Only
        // step it while a menu exists: closing parks the spring at zero.
        let shelf_menu_busy = view.shelf_menu.is_some() && view.shelf_menu_t.step(dt.as_secs_f32());
        let dust_busy = view.step_shelf_dust(dt.as_secs_f32());
        let art_busy = view.art_prev.is_some() && art_fade.step(dt.as_secs_f32());
        media_bg_s.set_target(if view.active_tab == ui::MEDIA_TAB {
            1.0
        } else {
            0.0
        });
        let media_bg_busy = media_bg_s.step(dt.as_secs_f32());
        view.media_bg_t = media_bg_s.value().clamp(0.0, 1.0);
        // The ambient light's own clock; wrapping on its loop keeps the sines
        // precise and the seam invisible. It only ticks while the Media tab is
        // open and music is actually playing, so pause/collapse freeze the
        // mesh and ambient fields where they stand.
        if view.media.playing && !view.ambient_off && view.active_tab == ui::MEDIA_TAB {
            view.media_t = (view.media_t + dt.as_secs_f32()) % ui::AMBIENT_LOOP;
        }
        let mesh_busy = view.mesh_t < 1.0;
        if mesh_busy {
            view.mesh_t = (view.mesh_t + dt.as_secs_f32() / ui::MESH_FADE_SECS).min(1.0);
            if view.mesh_t >= 1.0 {
                view.mesh_prev = None;
            }
        }
        if view.art_prev.is_some() && !art_busy {
            view.art_prev = None;
            view.accent_prev = None;
        }
        view.art_t = art_fade.value().clamp(0.0, 1.0);
        // Cover colour rides the art's spring: the accent the pill, the wash
        // and the panel content read is a morph from the outgoing colour to
        // the incoming one, not a snap at the snapshot. `media.accent` holds
        // the raw target until this line each frame.
        // While the spring is at rest the accent has landed: stop blending
        // (and stop comparing against a near-target colour, which would keep
        // the panel redrawing forever).
        if !art_busy {
            view.accent_prev = None;
        }
        if let Some(prev) = view.accent_prev {
            match view.media.accent {
                Some(cur) => {
                    let k = view.art_t;
                    view.media.accent = Some(ui::blend_accent(prev, cur, k));
                }
                // Accent gone (media stopped): no incoming colour to morph
                // toward, fall back at once with the art.
                None => view.accent_prev = None,
            }
        }
        // Usage columns ease toward their wheel targets instead of jumping:
        // exponential ease-out over ~60 ms, snapped when within half a pixel
        // so the island can go idle.
        let scroll_tau = (-dt.as_secs_f32() / 0.06).exp();
        let mut scroll_busy = false;
        for (cur, target) in view.usage_scroll.iter_mut().zip(view.usage_target) {
            let d = target - *cur;
            if d.abs() > 0.5 {
                *cur += d * (1.0 - scroll_tau);
                scroll_busy = true;
            } else {
                *cur = target;
            }
        }
        // The water ring chases the real ratio on the same exponential ease, so
        // a drink or undo sweeps the dots instead of blinking a new arc.
        let water_pct = if view.water.goal_ml == 0 {
            0.0
        } else {
            (view.water.ml as f32 / view.water.goal_ml as f32).clamp(0.0, 1.0)
        };
        let ring_tau = (-dt.as_secs_f32() / 0.18).exp();
        let ring_d = water_pct - view.water_ring;
        let ring_busy = ring_d.abs() > 0.001;
        if ring_busy {
            view.water_ring += ring_d * (1.0 - ring_tau);
        } else {
            view.water_ring = water_pct;
        }
        // Water tab motion rides the same frame: the add pill splits apart as
        // soon as something is logged (and merges back when the last drink is
        // undone), the settings sheet slides in/out, and each hourly bar eases
        // toward its measured height so a drink grows a bar instead of popping
        // one. Targets come from the snapshot, so they survive a tab swap.
        view.water_motion
            .actions
            .set_target(if view.water.log.is_empty() { 0.0 } else { 1.0 });
        view.water_motion
            .sheet
            .set_target(if view.water.settings_open { 1.0 } else { 0.0 });
        // Press sinks follow the latched control, the drink kick decays back to
        // rest, and the timer pill reads live from the service.
        view.water_motion
            .press
            .set_target(if view.water_motion.pressed.is_some() {
                1.0
            } else {
                0.0
            });
        view.water_motion.pulse.set_target(0.0);
        view.water_motion.ml.set_target(0.0);
        view.water_motion
            .run
            .set_target(if view.water.running { 1.0 } else { 0.0 });
        view.water_motion.actions.step(dt.as_secs_f32());
        view.water_motion.sheet.step(dt.as_secs_f32());
        view.water_motion.press.step(dt.as_secs_f32());
        view.water_motion.pulse.step(dt.as_secs_f32());
        view.water_motion.ml.step(dt.as_secs_f32());
        view.water_motion.run.step(dt.as_secs_f32());
        let water_bars = ui::water::bars(&view.water);
        let bar_tau = (-dt.as_secs_f32() / 0.20).exp();
        for (shown, next) in view.water_motion.bars.iter_mut().zip(water_bars) {
            let d = next - *shown;
            if d.abs() > 0.002 {
                *shown += d * (1.0 - bar_tau);
            } else {
                *shown = next;
            }
        }
        let water_motion_busy = view.water_motion.actions.is_animating()
            || view.water_motion.sheet.is_animating()
            || view.water_motion.press.is_animating()
            || view.water_motion.pulse.is_animating()
            || view.water_motion.ml.is_animating()
            || view.water_motion.run.is_animating()
            || view.water_motion.bars != water_bars;
        // Control tab: the hover glow and the slider fills chase their targets
        // on a spring, so a control eases under the cursor and a volume key
        // slides the bar instead of jumping it.
        let dtf = dt.as_secs_f32();
        // Lyric karaoke: the active line changes at the snapshot's cadence, so
        // the list has to close the gap on the frame clock instead of jumping
        // between rows. The first placement snaps (no roll-in from line 0).
        let lyric_target = view.media.current_lyric();
        if view.lyric_last != lyric_target {
            view.lyric_last = lyric_target;
            view.lyric_age = 0.0;
        }
        let lyric_target_f = lyric_target.unwrap_or(0) as f32;
        if !view.lyric_init {
            view.lyric_focus = lyric_target_f;
            view.lyric_init = true;
        } else {
            view.lyric_focus += (lyric_target_f - view.lyric_focus)
                * (1.0 - (-dtf / ui::media::LYRIC_SCROLL_TAU).exp());
            if (lyric_target_f - view.lyric_focus).abs() < 0.001 {
                view.lyric_focus = lyric_target_f;
            }
        }
        view.lyric_age = (view.lyric_age + dtf).min(ui::media::LYRIC_ENTER_WINDOW);
        let lyric_busy = view.active_tab == ui::MEDIA_TAB
            && ((view.lyric_focus - lyric_target_f).abs() > 0.0005
                || view.lyric_age < ui::media::LYRIC_ENTER_WINDOW);
        // The hover pill expands from a narrow core under the pointer and
        // collapses back after it leaves. `lyric_hover` outlives the raw hover
        // so the collapse has a row to draw.
        let desired_lyric_hover = if view.active_tab == ui::MEDIA_TAB {
            view.hover_lyric
        } else {
            None
        };
        if let Some(row) = desired_lyric_hover {
            if view.lyric_hover != Some(row) {
                view.lyric_hover = Some(row);
                view.lyric_hover_t = 0.0;
            }
        }
        let hover_target = if desired_lyric_hover.is_some() {
            1.0
        } else {
            0.0
        };
        let lyric_hover_before = view.lyric_hover_t;
        view.lyric_hover_t +=
            (hover_target - view.lyric_hover_t) * (1.0 - (-dtf / ui::media::LYRIC_HOVER_TAU).exp());
        if (hover_target - view.lyric_hover_t).abs() < 0.002 {
            view.lyric_hover_t = hover_target;
            if hover_target == 0.0 {
                view.lyric_hover = None;
            }
        }
        let lyric_hover_busy =
            view.active_tab == ui::MEDIA_TAB && view.lyric_hover_t != lyric_hover_before;
        view.ctl_hover
            .set_target(if view.hover_ctl.is_some() { 1.0 } else { 0.0 });
        view.ctl_fill[0].set_target(view.volume_pct as f32 / 100.0);
        view.ctl_fill[1].set_target(view.bright_pct.unwrap_or(0) as f32 / 100.0);
        // The Wi-Fi/Bluetooth picker cross-fades over the Home body. A fresh
        // open snaps to zero so the sheet rises in; switching faces or closing
        // retargets the same spring. `sheet` keeps the last face so the close
        // still has rows to paint.
        let kind = if view.wifi_open {
            ui::Sheet::Wifi
        } else if view.bt_open {
            ui::Sheet::Bt
        } else {
            view.sheet
        };
        let sheet_open = view.wifi_open || view.bt_open;
        if sheet_open && view.sheet != kind {
            view.sheet = kind;
            view.sheet_t.snap(0.0);
        }
        view.sheet_t.set_target(if sheet_open { 1.0 } else { 0.0 });
        view.wifi_t
            .set_target(view.wifi.unwrap_or(false) as u8 as f32);
        view.bt_t
            .set_target(view.bluetooth.unwrap_or(false) as u8 as f32);
        let ctl_busy = view.ctl_hover.step(dtf)
            | view.ctl_fill[0].step(dtf)
            | view.ctl_fill[1].step(dtf)
            | view.sheet_t.step(dtf)
            | view.wifi_t.step(dtf)
            | view.bt_t.step(dtf);
        STAGE.store(17, std::sync::atomic::Ordering::Relaxed);
        // The battery pill crossfades on AC in/out, low charge and each level
        // change; retarget here so a fade interrupted mid-flight keeps its
        // on-screen mix instead of snapping to the old end state.
        view.battery_anim.retarget(view.power.as_ref());
        let battery_busy = view.battery_anim.step(dtf);
        // Shelf dock: the accept wash eases in with the drag and out after the
        // drop. Exponential approach rather than a spring — the fill has no
        // overshoot to spend, and a drop mid-flight keeps its on-screen mix.
        let drag_target = if view.dragging { 1.0 } else { 0.0 };
        let drag_before = view.drag_t;
        view.drag_t += (drag_target - view.drag_t) * (1.0 - (-dtf / 0.09).exp());
        if (drag_target - view.drag_t).abs() < 0.002 {
            view.drag_t = drag_target;
        }
        let drag_busy = view.drag_t != drag_before;
        let caret_busy = view.clip_focus && view.active_tab == ui::CLIPBOARD_TAB;
        if caret_busy {
            view.clip_caret = (view.clip_caret + dtf * 0.9) % 1.0;
        }
        let focus_target = if view.clip_focus { 1.0 } else { 0.0 };
        let focus_before = view.clip_focus_t;
        view.clip_focus_t += (focus_target - view.clip_focus_t) * (1.0 - (-dtf / 0.09).exp());
        if (focus_target - view.clip_focus_t).abs() < 0.002 {
            view.clip_focus_t = focus_target;
        }
        let focus_busy = view.clip_focus_t != focus_before;
        let chip_anim_busy = view.active_tab == ui::CLIPBOARD_TAB && view.clip_chip_anim < 0.999;
        if chip_anim_busy {
            view.clip_chip_anim = (view.clip_chip_anim + dtf / 0.28).min(1.0);
        }
        let chip_slide_busy = view.active_tab == ui::CLIPBOARD_TAB && view.clip_chip_from.is_some();
        if chip_slide_busy {
            view.clip_chip_sel = (view.clip_chip_sel + dtf / 0.20).min(1.0);
            if view.clip_chip_sel >= 0.999 {
                view.clip_chip_sel = 1.0;
                view.clip_chip_from = None;
            }
        }
        let clip_tab = view.active_tab == ui::CLIPBOARD_TAB;
        let card_target = if clip_tab && view.clip_sel.is_some() {
            1.0
        } else {
            0.0
        };
        let card_before = view.clip_card_anim;
        view.clip_card_anim += (card_target - view.clip_card_anim) * (1.0 - (-dtf / 0.09).exp());
        if (card_target - view.clip_card_anim).abs() < 0.002 {
            view.clip_card_anim = card_target;
        }
        let hover_target = if clip_tab && view.clip_hover.is_some() {
            1.0
        } else {
            0.0
        };
        let hover_before = view.clip_hover_anim;
        view.clip_hover_anim += (hover_target - view.clip_hover_anim) * (1.0 - (-dtf / 0.07).exp());
        if (hover_target - view.clip_hover_anim).abs() < 0.002 {
            view.clip_hover_anim = hover_target;
        }
        // Fade the card we last left alongside the new card's reveal, so both
        // the hover-on and hover-off transitions stay visible on the frame
        // clock instead of unmounting the hover chrome the moment it ends.
        let hover_out_busy = if view.clip_hover_out.is_some() {
            view.clip_hover_out_anim *= (-dtf / 0.07).exp();
            if view.clip_hover_out_anim < 0.004 {
                view.clip_hover_out = None;
                view.clip_hover_out_anim = 0.0;
            }
            true
        } else {
            false
        };
        let star_target = if clip_tab && view.clip_star_only {
            1.0
        } else {
            0.0
        };
        let star_before = view.clip_star_t;
        view.clip_star_t += (star_target - view.clip_star_t) * (1.0 - (-dtf / 0.10).exp());
        if (star_target - view.clip_star_t).abs() < 0.002 {
            view.clip_star_t = star_target;
        }
        let preview_target = if clip_tab && view.clip_preview.is_some() {
            1.0
        } else {
            0.0
        };
        let preview_before = view.clip_preview_anim;
        view.clip_preview_anim +=
            (preview_target - view.clip_preview_anim) * (1.0 - (-dtf / 0.11).exp());
        if (preview_target - view.clip_preview_anim).abs() < 0.002 {
            view.clip_preview_anim = preview_target;
        }
        let clip_anim_busy = view.clip_card_anim != card_before
            || view.clip_hover_anim != hover_before
            || hover_out_busy
            || view.clip_star_t != star_before
            || view.clip_preview_anim != preview_before;
        // Both clipboard strips glide after their wheel target and settle on
        // an edge spring; keep the island awake until every strip is at rest.
        let scroll_top = ui::row_band_top();
        let chip_max = ui::clipboard::chip_scroll_max(
            &view.clip_entries,
            &view.clip_custom,
            ui::clipboard::chips_band(view.island_width, scroll_top).w,
        );
        let hist_max = ui::clipboard::hist_scroll_max(
            view.island_width,
            view.island_height,
            scroll_top,
            &view.clip_entries,
            &view,
        );
        let clip_scroll_busy =
            ui::clipboard::step_scroll(&mut view, dtf, chip_max, hist_max, clip_drag.is_some());
        let morph_dt = if hover_changed { 0.0 } else { dt.as_secs_f32() };
        let active = state.step_dt(morph_dt)
            || swap_busy
            || viz_busy
            || pop_busy
            || shelf_hover_busy
            || shelf_menu_busy
            || dust_busy
            || hud.in_flight()
            || art_busy
            || media_bg_busy
            || scroll_busy
            || ring_busy
            || battery_busy
            || drag_busy
            || caret_busy
            || focus_busy
            || chip_anim_busy
            || chip_slide_busy
            || clip_anim_busy
            || clip_scroll_busy
            || lyric_busy
            || lyric_hover_busy
            || water_motion_busy
            || ctl_busy
            || (knob_busy && settings_win.as_ref().is_some_and(|w| w.visible()));
        // Ambient mesh drift is the only thing still moving: run it on the slow
        // 20 fps cadence. Any spring, hover morph or lyric tick above keeps the
        // full 60 Hz loop.
        let ambient_busy = mesh_busy || ui::media_ambient(&view);
        let animating = active || ambient_busy;

        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 5
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }

        // A hidden island is not just un-drawn: it is removed from the screen so
        // it cannot sit over the fullscreen app it is hiding for.
        if state.hidden() {
            overlay.hide();
        } else {
            overlay.show();
        }

        // The tray's "Settings…" lands here: the callback only raises a flag, so
        // the window is created on the app thread. Kept alive for the process —
        // closing it hides it, and reopening is instant.
        STAGE.store(19, std::sync::atomic::Ordering::Relaxed);
        if settings_window::open_requested() {
            settings_win = match settings_win.take() {
                Some(mut existing) => {
                    existing.show();
                    Some(existing)
                }
                None => SettingsWindow::open(),
            };
            settings_dirty = true;
        }
        // The pet gallery lives on its own worker thread (manifest fetch,
        // thumbnail and full downloads), so the app polls its version instead of
        // blocking on it. A bumped version means the sheet's tiles changed —
        // mark it dirty if it is open, and refresh the installed list so a
        // finished download can be equipped. Thumbs are requested for every
        // tile that does not yet have one; the worker ignores slugs it has
        // already tried, so this converges instead of looping.
        let snap = pet::snapshot();
        let now_tts = crate::services::tts::version();
        if now_tts != tts_v {
            tts_v = now_tts;
            settings_dirty = true;
        }
        if snap.version != gallery_v {
            gallery_v = snap.version;
            gallery = snap;
            let missing: Vec<String> = gallery
                .tiles
                .iter()
                .filter(|t| t.thumb.is_none() && !t.busy && !t.failed)
                .map(|t| t.slug.clone())
                .collect();
            if !missing.is_empty() {
                pet::request_thumbs(&missing);
            }
            let installed_now = pet::installed();
            if installed_now != pet_slugs {
                pet_slugs = installed_now;
                // Auto-load the pet if its install just finished and it is the
                // configured one — the notch should light up without the user
                // having to click Equipped after downloading.
                if !pet_slug.is_empty()
                    && pet_slugs.iter().any(|s| s == &pet_slug)
                    && pet.slug().map_or(true, |s| s != pet_slug)
                {
                    pet.reload(&pet_slug);
                }
            }
            settings_dirty = true;
        }
        if let Some(win) = settings_win.as_mut() {
            win.pump();
            let (fw, fh) = win.logical_size();
            let mut changed = false;
            for ev in win.take_events() {
                changed = true;
                match ev {
                    SettingsEvent::Click { x, y } => {
                        let model = settings_model(
                            pet_on,
                            &pet_slugs,
                            pet.name().map(str::to_string),
                            &view,
                            gallery.clone(),
                            settings_scroll,
                            settings_section,
                            &settings_ui,
                        );
                        match ui::settings::window_hit(fw, fh, &model, x, y) {
                            Some(ui::settings::Action::SearchFocus) => {
                                settings_ui.focus = true;
                                last_caret_blink = Instant::now();
                                settings_ui.caret = true;
                            }
                            Some(ui::settings::Action::ClearSearch) => {
                                settings_ui.search.clear();
                                settings_ui.focus = false;
                                settings_scroll = 0.0;
                            }
                            Some(ui::settings::Action::Section(i)) => {
                                if i != settings_section {
                                    settings_section = i;
                                    settings_scroll = 0.0;
                                    tab_s.snap(0.0);
                                    settings_ui.tab_t = 0.0;
                                    let mut t = settings::load();
                                    settings::set_f64(&mut t, "settings_section", i as f64);
                                    settings::set_string(
                                        &mut t,
                                        "settings_pane",
                                        ui::settings::SECTIONS[i],
                                    );
                                    settings::save(&t);
                                }
                                settings_ui.focus = false;
                            }
                            Some(ui::settings::Action::SearchHit(i)) => {
                                settings_ui.search.clear();
                                settings_ui.focus = false;
                                settings_scroll = 0.0;
                                if i != settings_section {
                                    settings_section = i;
                                    tab_s.snap(0.0);
                                    settings_ui.tab_t = 0.0;
                                    let mut t = settings::load();
                                    settings::set_f64(&mut t, "settings_section", i as f64);
                                    settings::set_string(
                                        &mut t,
                                        "settings_pane",
                                        ui::settings::SECTIONS[i],
                                    );
                                    settings::save(&t);
                                }
                            }
                            Some(action) => {
                                settings_ui.focus = false;
                                if let Some(slug) = apply_settings_action(
                                    &action,
                                    &mut pet,
                                    &mut pet_on,
                                    &clip,
                                    &mut view,
                                ) {
                                    pet_slug = slug;
                                }
                            }
                            None => {
                                settings_ui.focus = false;
                            }
                        }
                    }
                    SettingsEvent::Hover { x, y } => {
                        let model = settings_model(
                            pet_on,
                            &pet_slugs,
                            pet.name().map(str::to_string),
                            &view,
                            gallery.clone(),
                            settings_scroll,
                            settings_section,
                            &settings_ui,
                        );
                        let hit = ui::settings::window_hit(fw, fh, &model, x, y);
                        if hit != settings_ui.hover {
                            settings_ui.hover = hit;
                        }
                    }
                    SettingsEvent::Leave => {
                        settings_ui.hover = None;
                    }
                    SettingsEvent::Scroll { delta } => {
                        let step = delta as f32 / settings_window::WHEEL_DELTA as f32;
                        let model = settings_model(
                            pet_on,
                            &pet_slugs,
                            pet.name().map(str::to_string),
                            &view,
                            gallery.clone(),
                            settings_scroll,
                            settings_section,
                            &settings_ui,
                        );
                        settings_scroll = clamp_settings_scroll(
                            fw,
                            fh,
                            &model,
                            settings_scroll - step * settings_window::SCROLL_STEP,
                        );
                    }
                    SettingsEvent::Char(c) if settings_ui.focus => {
                        match c {
                            '\u{8}' => {
                                settings_ui.search.pop();
                            }
                            '\u{1b}' => {
                                settings_ui.search.clear();
                                settings_ui.focus = false;
                            }
                            '\n' | '\r' => {
                                settings_ui.focus = false;
                            }
                            c if !c.is_control() => {
                                if settings_ui.search.chars().count() < 48 {
                                    settings_ui.search.push(c);
                                }
                            }
                            _ => {}
                        }
                        settings_scroll = 0.0;
                        last_caret_blink = Instant::now();
                    }
                    SettingsEvent::Char(_) => {}
                    SettingsEvent::Focus(on) => {
                        if !on {
                            settings_ui.focus = false;
                        }
                    }
                    SettingsEvent::Resized => {
                        let model = settings_model(
                            pet_on,
                            &pet_slugs,
                            pet.name().map(str::to_string),
                            &view,
                            gallery.clone(),
                            settings_scroll,
                            settings_section,
                            &settings_ui,
                        );
                        settings_scroll = clamp_settings_scroll(fw, fh, &model, settings_scroll);
                    }
                    SettingsEvent::Closed => {
                        settings_ui.focus = false;
                        settings_ui.hover = None;
                    }
                }
            }
            // A knob/hover/tab spring in flight repaints the sheet until it settles.
            if knob_busy || changed {
                settings_dirty = true;
            }
            if settings_dirty && win.visible() {
                settings_dirty = false;
                let model = settings_model(
                    pet_on,
                    &pet_slugs,
                    pet.name().map(str::to_string),
                    &view,
                    gallery.clone(),
                    settings_scroll,
                    settings_section,
                    &settings_ui,
                );
                let frame = ui::settings::window_frame(fw, fh, &model);
                win.present(&frame);
            }
        }
        STAGE.store(18, std::sync::atomic::Ordering::Relaxed);
        if let Some(f) = dbg_log.as_mut() {
            {
                use std::io::Write as _;
                let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
                let _ = writeln!(
                    f,
                    "{} at={} park={} raw={} mv={} lv={} dt={} lw={} lh={} loy={} staym={} poS={} hx={} hy={} l={} r={} b={} ev={} polls={} slp={} want={} pre={} post={} poll={} svc={} tid={} anim={} swap={} viz={} hover={} redraw={} po={} mode={:?} hw={} bh={} draw={} build={} present={} why={} acq={} enddraw={} rpresent={} nodes={} tus={} tn={} tlen={} vp={} av={:?} sl={:?}",
                    now.elapsed().as_micros(),
                    DBG_AT_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_PARK_US.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::window::DBG_RAWINPUT.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::window::DBG_MOUSEMOVE.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::window::DBG_MOUSELEAVE.load(std::sync::atomic::Ordering::Relaxed),
                    dt.as_micros(),
                    // hover machine inputs this pass: body targets (logical),
                    // drop, the stay margin, the stay poll, then the
                    // exact-band poll reads packed below.
                    state.logical_width(),
                    state.logical_height(),
                    state.body_offset_y(),
                    stay_margin,
                    po_stay,
                    crate::platform::window::DBG_HOVER.load(std::sync::atomic::Ordering::Relaxed) as u16 as i32,
                    (crate::platform::window::DBG_HOVER.load(std::sync::atomic::Ordering::Relaxed) >> 16) as u16 as i32,
                    (crate::platform::window::DBG_HOVER_R.load(std::sync::atomic::Ordering::Relaxed) & 0xffff) as i32,
                    (crate::platform::window::DBG_HOVER_R.load(std::sync::atomic::Ordering::Relaxed) >> 16) as i32,
                    crate::platform::window::DBG_HOVER_B.load(std::sync::atomic::Ordering::Relaxed) as i32,
                    DBG_EV_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_POLLS_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_SLEEP_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_WANT_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_PRE_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_POST_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_POLL_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_SVC_US.load(std::sync::atomic::Ordering::Relaxed),
                    tid,
                    animating,
                    view.tab_swap.debug_busy(),
                    view.viz.debug_busy(),
                    hover_changed,
                    redraw,
                    po,
                    state.mode(),
                    overlay.hover_width_px(),
                    overlay.body_height(),
                    DBG_DRAW_US.load(std::sync::atomic::Ordering::Relaxed),
                    DBG_BUILD_US.load(std::sync::atomic::Ordering::Relaxed),
                    // TEMP: glyph CPU time within this frame
                    DBG_PRESENT_US.load(std::sync::atomic::Ordering::Relaxed),
                    dbg_take_reasons(),
                    crate::platform::render::DBG_ACQ_US.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_ENDDRAW_US.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_RS_PRESENT_US.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_NODES.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_TEXT_US.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_TEXT_N.load(std::sync::atomic::Ordering::Relaxed),
                    crate::platform::render::DBG_TEXT_LEN.load(std::sync::atomic::Ordering::Relaxed),
                    view.volume_pct,
                    a.volume,
                    sliding,
                );
                // Flush every 16 lines, not per line: a per-line flush is a
                // synchronous disk round-trip inside the frame loop and it
                // showed up as 40-70 ms "hitches" that were the logger, not
                // the renderer. The harness kills the process, so the tail is
                // lost — 16 lines of slack is invisible in the percentiles.
                dbg_lines += 1;
                if dbg_lines % 4 == 0 {
                    let _ = f.flush();
                }
            }
        }

        STAGE.store(20, std::sync::atomic::Ordering::Relaxed);
        if std::env::var("ARC_DBG_SKIP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0)
            == 6
        {
            last = Instant::now();
            std::thread::sleep(IDLE_POLL);
            continue;
        }
        if animating || hover_changed || redraw {
            last = now;
            // Pace to the display. `Present(0)` only queues the buffer, so an
            // unpaced loop free-runs at ~180 fps and DWM drops most of the
            // frames — the morph then looks like it stutters while the log
            // says 5 ms a frame. `timeBeginPeriod(1)` in `run` makes this
            // sleep land within a millisecond instead of rounding up to the
            // 15.6 ms system tick.
            let deadline = frame_clock
                + if ambient_busy && !active {
                    AMBIENT_FRAME_PERIOD
                } else {
                    FRAME_PERIOD
                };
            frame_clock = if deadline.elapsed().as_millis() > 4 {
                Instant::now()
            } else {
                deadline
            };
            // Pace the morph to the display, not to how fast D2D can draw.
            // `Present(1)` on a composition swapchain only queues the buffer —
            // it does not wait for a vblank — so an unpaced loop free-runs at
            // 200+ fps of 640x248 transparent frames on an iGPU and DWM drops
            // most of them: the morph then *looks* like it is stuttering while
            // the log says 8 ms a frame. Sleeping to a 60 Hz deadline costs
            // nothing when a frame already overran it.
            let dbg_draw_t0 = Instant::now();
            DBG_POLLS_US.store(
                dbg_draw_t0.duration_since(dbg_loop0).as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );

            // Fixed frame: these calls early-out unless mode/DPI/monitor
            // changed, so the morph costs no SetWindowPos and no ResizeBuffers.
            overlay.resize(state.frame_width(), state.frame_height());
            renderer.resize(
                overlay.dpi().snap(state.frame_width()),
                overlay.dpi().snap(state.frame_height()),
            );
            view.island_width = state.logical_width();
            view.island_height = state.logical_height();
            let dbg_t1 = Instant::now();
            STAGE.store(4, std::sync::atomic::Ordering::Relaxed);
            let frame = ui::build(&view);
            STAGE.store(5, std::sync::atomic::Ordering::Relaxed);
            let dbg_t2 = Instant::now();
            renderer.present(
                &frame,
                overlay.dpi().scale,
                dt.as_secs_f32(),
                state.body_offset_x(),
                state.body_offset_y(),
                // Sync 0: the loop's own `frame_clock` sleep paces the morph
                // (see below). Present(1) here does not wait for a vblank on a
                // composition swapchain — it only added a DWM round-trip.
                false,
            );
            let dbg_t3 = Instant::now();
            DBG_DRAW_US.store(
                dbg_t2.duration_since(dbg_draw_t0).as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            DBG_BUILD_US.store(
                dbg_t1.duration_since(dbg_draw_t0).as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            DBG_PRESENT_US.store(
                dbg_t3.duration_since(dbg_t2).as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            DBG_PRE_US.store(
                dbg_t3.duration_since(dbg_loop0).as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            let dbg_sl0 = Instant::now();
            let dbg_want = frame_clock.saturating_duration_since(dbg_sl0);
            std::thread::sleep(dbg_want);
            DBG_POST_US.store(
                dbg_sl0.elapsed().as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            DBG_SLEEP_US.store(
                dbg_sl0.elapsed().as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            DBG_WANT_US.store(
                dbg_want.as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
        } else {
            // Park: no presents, no spring integration. The clock is re-armed
            // *after* the sleep, not before: otherwise the first frame of the
            // next morph measures the whole idle gap (200 ms, clamped to the
            // integrator's 66 ms ceiling) and the spring jumps a third of the
            // way to its target in one step — a visible pop at the start of
            // every transition.
            // Park on the *input queue*, not on a bare sleep: the posted
            // `WM_MOUSE_WAKE` relay (raw mouse input near the body) is what
            // should start a hover morph, and `sleep` made it wait out the
            // whole poll interval first.
            let dbg_p0 = Instant::now();
            STAGE.store(6, std::sync::atomic::Ordering::Relaxed);
            overlay.wait_for_input(IDLE_POLL);
            STAGE.store(7, std::sync::atomic::Ordering::Relaxed);
            DBG_PARK_US.store(
                dbg_p0.elapsed().as_micros() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
            last = Instant::now();
        }

        // No manual frame pacing: `present(sync = animating)` already blocks on
        // vblank while a spring is live, so a sleep here would stack a second
        // 16 ms wait on top of vsync and halve the morph's frame rate.
    }
}

/// Retire the card the pointer just left. A selected card keeps its action
/// header at rest, so it must not enter the hover-out fade track; if an old
/// fade for that same card was already running, drop it instead.
fn retire_clip_hover(view: &mut ui::ViewState, old: usize) {
    if view.clip_sel == Some(old) {
        if view.clip_hover_out == Some(old) {
            view.clip_hover_out = None;
            view.clip_hover_out_anim = 0.0;
        }
    } else {
        view.clip_hover_out = Some(old);
        view.clip_hover_out_anim = view.clip_hover_anim.clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod clip_hover_tests {
    use super::*;

    #[test]
    fn leaving_a_selected_card_does_not_start_the_hover_out_fade() {
        let mut view = ui::ViewState {
            clip_sel: Some(2),
            clip_hover: Some(2),
            clip_hover_anim: 0.8,
            ..Default::default()
        };
        retire_clip_hover(&mut view, 2);
        assert!(view.clip_hover_out.is_none());
        assert_eq!(view.clip_hover_out_anim, 0.0);

        // An already-running fade for the card that became selected is dropped.
        view.clip_hover_out = Some(2);
        view.clip_hover_out_anim = 0.4;
        retire_clip_hover(&mut view, 2);
        assert!(view.clip_hover_out.is_none());
        assert_eq!(view.clip_hover_out_anim, 0.0);

        // An unselected card still fades out normally.
        view.clip_sel = Some(2);
        view.clip_hover = Some(1);
        view.clip_hover_anim = 0.8;
        retire_clip_hover(&mut view, 1);
        assert_eq!(view.clip_hover_out, Some(1));
        assert_eq!(view.clip_hover_out_anim, 0.8);
    }
}

#[cfg(test)]
mod countdown_tests {
    use super::*;

    #[test]
    fn typed_digits_read_as_mm_ss_and_escape_restores_the_old_run() {
        let t0 = Instant::now();
        let mut c = Countdown::new(t0);
        c.edit(t0);
        for vk in [0x31, 0x32, 0x33, 0x34] {
            assert!(c.key(vk, t0));
        }
        assert_eq!(c.view.remaining, 12 * 60 + 34);
        assert_eq!(c.view.label(), "12:34");
        assert!(c.view.editing);
        c.key(0x1B, t0);
        assert_eq!(c.view.remaining, 0);
        assert!(!c.view.editing);
    }
}

#[cfg(test)]
mod volume_hud_tests {
    use super::*;

    fn state(volume: u8, muted: bool) -> audio::AudioState {
        audio::AudioState {
            volume: Some(volume),
            muted: Some(muted),
            ..audio::AudioState::default()
        }
    }

    #[test]
    fn zero_ignores_the_os_mute_bit_so_it_cannot_flash_amber() {
        let t0 = Instant::now();
        let mut layer = hud::HudLayer::default();
        let mut last = None;
        assert!(!volume_hud(&state(5, false), &mut last, t0, &mut layer));
        assert!(volume_hud(
            &state(0, false),
            &mut last,
            t0 + Duration::from_millis(250),
            &mut layer
        ));
        assert_eq!(
            layer.current(),
            Some(hud::Hud::Volume {
                percent: 0,
                muted: false
            })
        );
        // The endpoint flipping its mute bit at zero is not news: no re-arm.
        assert!(!volume_hud(
            &state(0, true),
            &mut last,
            t0 + Duration::from_millis(500),
            &mut layer
        ));
        assert!(!volume_hud(
            &state(0, false),
            &mut last,
            t0 + Duration::from_millis(750),
            &mut layer
        ));
    }

    #[test]
    fn muting_above_zero_still_shows_the_amber_muted_readout() {
        let t0 = Instant::now();
        let mut layer = hud::HudLayer::default();
        let mut last = None;
        assert!(!volume_hud(&state(40, false), &mut last, t0, &mut layer));
        assert!(volume_hud(
            &state(40, true),
            &mut last,
            t0 + Duration::from_millis(250),
            &mut layer
        ));
        assert_eq!(
            layer.current(),
            Some(hud::Hud::Volume {
                percent: 40,
                muted: true
            })
        );
    }
}
