//! Spoken status answers.
//!
//! The fast path resolves these phrases without a vision model, so the only
//! work left is turning a raw reading into a sentence. Every function takes
//! the bytes/percent already read by the app thread: the syscall stays where
//! the poll lives and this module stays testable on any host.

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Every status action and the utterances that resolve to it.
///
/// One table drives three things that would otherwise drift apart: the fast
/// path's phrase match, the VLM's action whitelist, and the app's spoken
/// answers. A phrase missing here costs a screen grab and a 2.7 GB model;
/// a row with no arm in the answer match below is a wrong "none", so every
/// row here is one the app can answer.
pub const PHRASES: &[(&str, &[&str])] = &[
    (
        "check_time",
        &[
            "what time is it",
            "what's the time",
            "tell me the time",
            "check time",
            "current time",
            "what hour is it",
        ],
    ),
    (
        "check_date",
        &[
            "date",
            "today's date",
            "what's the date",
            "what date is it",
            "what day is it",
            "what's today",
        ],
    ),
    (
        "battery",
        &[
            "battery",
            "battery level",
            "battery status",
            "how much battery",
            "how much battery left",
            "am i charging",
        ],
    ),
    (
        "check_cpu",
        &[
            "cpu",
            "cpu usage",
            "check cpu",
            "how busy is the cpu",
            "cpu load",
            "how hard is the cpu working",
        ],
    ),
    (
        "check_memory",
        &[
            "memory",
            "ram",
            "memory usage",
            "how much ram",
            "how much ram is used",
            "free memory",
        ],
    ),
    (
        "check_disk",
        &[
            "disk",
            "disk space",
            "storage",
            "free space",
            "how much space is left",
            "how full is the disk",
        ],
    ),
    (
        "check_network",
        &[
            "network",
            "wifi status",
            "internet status",
            "am i online",
            "are we online",
            "do i have internet",
            "what wifi am i on",
            "wifi name",
            "which network am i on",
            "ssid",
            "what's the wifi called",
        ],
    ),
    (
        "check_timer",
        &[
            "timer status",
            "how long left",
            "time left on the timer",
            "how much time is left",
            "when does the timer end",
        ],
    ),
    (
        "what_is_playing",
        &[
            "what's playing",
            "what is playing",
            "now playing",
            "what song is playing",
            "what track is this",
        ],
    ),
    (
        "weather",
        &[
            "weather",
            "what's the weather",
            "what is the weather",
            "how's the weather",
            "what's the temperature",
            "how cold is it",
            "how hot is it",
            "is it cold",
            "is it going to rain",
            "will it rain",
            "forecast",
        ],
    ),
];

/// Is this action one of the spoken statuses?
pub fn is_status(action: &str) -> bool {
    PHRASES.iter().any(|(a, _)| *a == action)
}

/// What to say on the pill while an action runs; `None` means the action
/// already owns the notch (panel tabs, HUD sliders) and a receipt would just
/// flicker over it.
pub fn receipt(action: &str, query: &str) -> Option<String> {
    let q = query.trim();
    Some(match action {
        "open_chrome" => "opening chrome".into(),
        "open_explorer" => "opening explorer".into(),
        "open_vscode" => "opening vscode".into(),
        "open_terminal" => "opening terminal".into(),
        "open_app" | "focus_app" if !q.is_empty() => format!("opening {q}"),
        "open_app" | "focus_app" => "opening app".into(),
        "open_website" if !q.is_empty() => format!("opening {q}"),
        "open_website" => "opening site".into(),
        "search_web" if !q.is_empty() => format!("searching {q}"),
        "search_web" => "searching".into(),
        "search_images" if !q.is_empty() => format!("images {q}"),
        "search_images" => "image search".into(),
        "copy" => "copied".into(),
        "paste" => "pasted".into(),
        "play_pause" => "play/pause".into(),
        "play_music" if q.is_empty() => "music".into(),
        "play_music" => format!("playing {q}"),
        "next_track" => "next track".into(),
        "prev_track" => "previous track".into(),
        "timer_start" => "timer started".into(),
        "timer_stop" => "timer stopped".into(),
        "wifi_on" => "wifi on".into(),
        "wifi_off" => "wifi off".into(),
        "wifi_toggle" => "wifi toggled".into(),
        "bluetooth_on" => "bluetooth on".into(),
        "bluetooth_off" => "bluetooth off".into(),
        "bluetooth_toggle" => "bluetooth toggled".into(),
        "mute_toggle" => "mute toggled".into(),
        "screenshot" => "screenshot".into(),
        "close_app" => "closing app".into(),
        "type_text" => "typing".into(),
        "lock_pc" => "locking".into(),
        "sleep_pc" => "sleeping".into(),
        _ => return None,
    })
}

/// `SYSTEMTIME` day-of-week is 0 = Sunday; month is 1-based.
pub fn date(year: u16, month: u16, day: u16, weekday: u16) -> String {
    let m = if (1..=12).contains(&month) {
        MONTHS[month as usize - 1]
    } else {
        "?"
    };
    let w = DAYS.get(weekday as usize).copied().unwrap_or("?");
    format!("{w}, {day} {m} {year}")
}

pub fn battery(percent: Option<u8>, plugged: bool, charging: bool) -> String {
    match percent {
        None => "no battery".into(),
        Some(p) if charging => format!("{p}% · charging"),
        Some(p) if plugged => format!("{p}% · plugged in"),
        Some(p) => format!("{p}% · on battery"),
    }
}

pub fn cpu(percent: Option<f32>) -> String {
    match percent {
        Some(p) => format!("{p:.0}%"),
        None => "cpu reading unavailable".into(),
    }
}

pub fn memory(used: Option<u64>, total: Option<u64>) -> String {
    match (used, total) {
        (Some(u), Some(t)) if t > 0 => format!(
            "{} of {} · {:.0}%",
            gb(u),
            gb(t),
            u as f64 / t as f64 * 100.0
        ),
        _ => "memory reading unavailable".into(),
    }
}

pub fn disk(free: Option<u64>, total: Option<u64>) -> String {
    match (free, total) {
        (Some(f), Some(t)) if t > 0 => format!("{} free of {}", gb(f), gb(t)),
        _ => "disk reading unavailable".into(),
    }
}

pub fn network(online: bool, ssid: Option<&str>, vpn: Option<&str>) -> String {
    let mut s = if online { "online" } else { "offline" }.to_string();
    if let Some(name) = ssid {
        s.push_str(&format!(" · {name}"));
    }
    if let Some(name) = vpn {
        s.push_str(&format!(" · vpn {name}"));
    }
    s
}

pub fn timer(remaining: u32, running: bool) -> String {
    if !running {
        return "no timer running".into();
    }
    format!("{:02}:{:02} left", remaining / 60, remaining % 60)
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_names_month_and_weekday() {
        assert_eq!(date(2026, 11, 16, 1), "Monday, 16 Nov 2026");
        // Out-of-range fields from a dead RTC must not panic.
        assert_eq!(date(2026, 0, 16, 9), "?, 16 ? 2026");
    }

    #[test]
    fn receipts_name_the_action_and_leave_panels_blank() {
        assert_eq!(
            receipt("open_app", "notepad").as_deref(),
            Some("opening notepad")
        );
        assert_eq!(receipt("screenshot", "").as_deref(), Some("screenshot"));
        assert!(receipt("show_timer", "").is_none());
    }

    #[test]
    fn battery_says_where_the_power_comes_from() {
        assert_eq!(battery(Some(72), false, true), "72% · charging");
        assert_eq!(battery(Some(72), true, false), "72% · plugged in");
        assert_eq!(battery(Some(72), false, false), "72% · on battery");
        assert_eq!(battery(None, false, false), "no battery");
    }

    #[test]
    fn memory_and_disk_report_gigabytes() {
        let gb = 1_073_741_824;
        assert_eq!(
            memory(Some(8 * gb), Some(16 * gb)),
            "8.0 GB of 16.0 GB · 50%"
        );
        assert_eq!(
            disk(Some(250 * gb), Some(1000 * gb)),
            "250.0 GB free of 1000.0 GB"
        );
        // A zero total is a failed read, not an answer of 0%.
        assert_eq!(memory(Some(0), Some(0)), "memory reading unavailable");
    }

    #[test]
    fn network_lists_only_what_is_known() {
        assert_eq!(network(false, None, None), "offline");
        assert_eq!(network(true, Some("Home"), None), "online · Home");
        assert_eq!(
            network(true, Some("Home"), Some("WG")),
            "online · Home · vpn WG"
        );
    }

    #[test]
    fn timer_reports_remaining_or_nothing() {
        assert_eq!(timer(0, false), "no timer running");
        assert_eq!(timer(1500, true), "25:00 left");
        assert_eq!(timer(7, true), "00:07 left");
    }
}
