//! Voice decision -> concrete effects. Pure mapping: the app thread applies
//! whatever [`effects_for`] returns, so swapping the model's label set never
//! touches the app loop, and unknown labels (a checkpoint trained for a
//! different action set) fall out harmlessly.

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// ShellExecuteW URL-scheme or path (`ms-settings:`, `ms-screenclip:`).
    OpenUri(&'static str),
    /// Owned target: built at runtime from a spoken query.
    OpenOwned(String),
    /// Literal characters typed into the focused window.
    TypeText(String),
    VolumeUp,
    VolumeDown,
    /// Absolute target from a spoken percentage ("volume 100").
    VolumeSet(u8),
    MuteToggle,
    Media(crate::services::media::Command),
    /// Start a 25 min run and open the Timer tab so it is visible.
    TimerStart,
    TimerStop,
    ShowSettings,
    /// Jump to a dock tab by index (`ui::` constants).
    ShowTab(usize),
    /// Fire-and-exit program: `(exe, args)`. The two shell verbs with no API
    /// worth binding (`rundll32` lock / suspend).
    Run(&'static str, &'static str),
    /// One step of the cached brightness, so a double tap is +20.
    BrightnessUp,
    BrightnessDown,
    /// Absolute target from a spoken percentage ("brightness 40").
    BrightnessSet(u8),
    /// Radio state: `None` is a toggle, resolved against the cached reading.
    Wifi(Option<bool>),
    Bluetooth(Option<bool>),
    /// WM_CLOSE to the foreground window — the title-bar ×, save prompts kept.
    CloseApp,
    /// Foreground the first window whose caption contains this word.
    FocusApp(String),
    /// The two clipboard chords, sent to whatever has focus.
    Copy,
    Paste,
}

pub fn effects_for(action: &str) -> Vec<Effect> {
    use crate::services::media::Command;
    use crate::ui::{HOME_TAB, SHELF_TAB, TIMER_TAB};
    match action.trim().to_ascii_lowercase().as_str() {
        // App Paths lookup keys include the extension: `chrome` (no .exe)
        // misses, and without NO_UI that miss was a modal OS error dialog
        // on the app thread — Windows killed the resulting hang.
        "open_chrome" => vec![Effect::OpenUri("chrome.exe")],
        "open_explorer" => vec![Effect::OpenUri("explorer.exe")],
        "open_vscode" => vec![Effect::OpenUri("code.exe")],
        "open_terminal" => vec![Effect::OpenUri("wt.exe")],
        "screenshot" => vec![Effect::OpenUri("ms-screenclip:")],
        // The Clipboard tab is gone; copied entries live in the shelf row.
        "open_clipboard" | "show_clipboard" => vec![Effect::ShowTab(SHELF_TAB)],
        "show_settings" => vec![Effect::ShowSettings],
        "show_home" => vec![Effect::ShowTab(HOME_TAB)],
        "show_timer" => vec![Effect::ShowTab(TIMER_TAB)],
        "show_shelf" => vec![Effect::ShowTab(SHELF_TAB)],
        "volume_up" => vec![Effect::VolumeUp],
        "volume_down" => vec![Effect::VolumeDown],
        "mute_toggle" | "toggle_mute" => vec![Effect::MuteToggle],
        "play_pause" => vec![Effect::Media(Command::PlayPause)],
        "next_track" => vec![Effect::Media(Command::Next)],
        "prev_track" | "previous_track" => vec![Effect::Media(Command::Previous)],
        "brightness_up" => vec![Effect::BrightnessUp],
        "brightness_down" => vec![Effect::BrightnessDown],
        // `None` toggles; the app resolves it against the cached radio state.
        "wifi_on" => vec![Effect::Wifi(Some(true))],
        "wifi_off" => vec![Effect::Wifi(Some(false))],
        "wifi_toggle" => vec![Effect::Wifi(None)],
        "bluetooth_on" => vec![Effect::Bluetooth(Some(true))],
        "bluetooth_off" => vec![Effect::Bluetooth(Some(false))],
        "bluetooth_toggle" => vec![Effect::Bluetooth(None)],
        "close_app" => vec![Effect::CloseApp],
        "copy" => vec![Effect::Copy],
        "paste" => vec![Effect::Paste],
        "timer_start" => vec![Effect::ShowTab(TIMER_TAB), Effect::TimerStart],
        "timer_stop" => vec![Effect::ShowTab(TIMER_TAB), Effect::TimerStop],
        "search_web" => vec![Effect::OpenUri("chrome.exe")],
        // No keydown API for these two, and neither is worth an unsafe
        // LockWorkStation/SetSuspendState binding: rundll32 is the documented
        // shell verb and exits in milliseconds.
        "lock_pc" => vec![Effect::Run("rundll32.exe", "user32.dll,LockWorkStation")],
        "sleep_pc" => vec![Effect::Run(
            "rundll32.exe",
            "powrprof.dll,SetSuspendState 0,1,0",
        )],
        _ => Vec::new(),
    }
}

/// `search_web` needs the spoken words, so it cannot ride the static table.
/// Percent-encodes everything outside the unreserved set; a missing query
/// falls back to the plain browser launch above.
pub fn search_effect(query: &str) -> Option<Effect> {
    search_uri(query, "")
}

/// Same query, the image tab of the same engine.
pub fn image_search_effect(query: &str) -> Option<Effect> {
    search_uri(query, "&iax=images&ia=images")
}

/// A spoken site name or URL: `start` needs a scheme or it treats the words as
/// a file, so a bare host gets `https://`.
pub fn website_effect(query: &str) -> Option<Effect> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    Some(Effect::OpenOwned(if q.contains("://") {
        q.to_string()
    } else {
        format!("https://{q}")
    }))
}

/// Engine lives here, one line to change: the browser's own default engine is
/// not reachable from a CLI, so Arc has to name one.
fn search_uri(query: &str, suffix: &str) -> Option<Effect> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let mut enc = String::with_capacity(q.len() * 3);
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                enc.push(b as char)
            }
            b' ' => enc.push('+'),
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    Some(Effect::OpenOwned(format!(
        "https://duckduckgo.com/?q={enc}{suffix}"
    )))
}

/// Any spoken app name with no per-app label: `open_app` puts the words in
/// `query` and Windows resolves them. `notepad` -> `notepad.exe` (PATH + App
/// Paths), anything only installed as a shortcut hits the Start Menu cache.
pub fn open_app_effect(query: &str) -> Option<Effect> {
    let name = query.trim().trim_matches(['"', '\'']).trim();
    if name.is_empty() {
        return None;
    }
    if let Some(p) = start_menu_hit(name) {
        return Some(Effect::OpenOwned(p));
    }
    // A path or an exe name is used verbatim; App Paths keys carry the
    // extension, so a bare word needs `.exe` welded on.
    let sep = name.contains('\\') || name.contains('/');
    let target = if sep || name.to_ascii_lowercase().ends_with(".exe") {
        name.to_string()
    } else {
        format!("{name}.exe")
    };
    Some(Effect::OpenOwned(target))
}

/// Shortcut stem -> `.lnk` path, lowercased. Scanned once: the two Start Menu
/// trees are ~260 files, and only the first `open_app` pays for it.
fn start_menu_hit(name: &str) -> Option<String> {
    static INDEX: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut out = Vec::new();
        for base in [std::env::var("ProgramData"), std::env::var("APPDATA")]
            .into_iter()
            .flatten()
        {
            walk(
                &std::path::Path::new(&format!(r"{base}\Microsoft\Windows\Start Menu\Programs")),
                &mut out,
            );
        }
        out
    });
    let want = name.to_ascii_lowercase();
    index
        .iter()
        .find(|(n, _)| *n == want)
        .or_else(|| index.iter().find(|(n, _)| n.contains(&want)))
        .map(|(_, p)| p.clone())
}

fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                out.push((stem.to_ascii_lowercase(), p.to_string_lossy().into_owned()));
            }
        }
    }
}

/// Spoken words -> documented `ms-settings:` route. Longest phrases first, so
/// "night light" wins before "light" and "default apps" before "apps".
const SETTINGS: &[(&str, &str)] = &[
    ("night light", "nightlight"),
    ("nightlight", "nightlight"),
    ("quiet hours", "quietmomentshome"),
    ("focus assist", "quietmomentshome"),
    ("do not disturb", "quietmomentshome"),
    ("mobile hotspot", "network-mobilehotspot"),
    ("airplane", "network-airplanemode"),
    ("airplane mode", "network-airplanemode"),
    ("default apps", "defaultapps"),
    ("default browser", "defaultapps"),
    ("startup apps", "startupapps"),
    ("installed apps", "installedapps"),
    ("optional features", "optionalfeatures"),
    ("background", "personalization-background"),
    ("lock screen", "lockscreen"),
    ("screen saver", "screensaver"),
    ("date", "dateandtime"),
    ("time zone", "dateandtime"),
    ("time", "dateandtime"),
    ("sign in", "signinoptions"),
    ("signin", "signinoptions"),
    ("developer", "developers"),
    ("windows update", "windowsupdate"),
    ("update", "windowsupdate"),
    ("storage", "storagesense"),
    ("battery", "batterysaver"),
    ("power", "powersleep"),
    ("sleep", "powersleep"),
    ("display", "display"),
    ("screen", "display"),
    ("brightness", "display"),
    ("sound", "sound"),
    ("volume", "sound"),
    ("speakers", "sound"),
    ("notifications", "notifications"),
    ("bluetooth", "bluetooth"),
    ("wifi", "network-wifi"),
    ("wi-fi", "network-wifi"),
    ("wireless", "network-wifi"),
    ("vpn", "network-vpn"),
    ("proxy", "network-proxy"),
    ("ethernet", "network-ethernet"),
    ("network", "network"),
    ("camera", "privacy-camera"),
    ("microphone", "privacy-microphone"),
    ("location", "privacy-location"),
    ("privacy", "privacy"),
    ("mouse", "mouse"),
    ("touchpad", "touchpad"),
    ("keyboard", "keyboard"),
    ("pen", "pen"),
    ("printer", "printers"),
    ("printers", "printers"),
    ("taskbar", "taskbar"),
    ("colors", "colors"),
    ("colour", "colors"),
    ("themes", "themes"),
    ("theme", "themes"),
    ("region", "regionformat"),
    ("language", "keyboard"),
    ("apps", "appsfeatures"),
    ("about", "about"),
    ("accounts", "account"),
    ("clipboard", "clipboard"),
];

/// Unknown page still opens Settings rather than doing nothing: the surface
/// matters more than the exact pane.
pub fn settings_effect(query: &str) -> Option<Effect> {
    let q = query.trim().to_ascii_lowercase();
    let slug = SETTINGS
        .iter()
        .find(|(k, _)| q.contains(k))
        .map(|(_, s)| *s)
        .unwrap_or("home");
    Some(Effect::OpenOwned(format!("ms-settings:{slug}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_percent_is_absolute() {
        assert_eq!(volume_effect("100"), Some(Effect::VolumeSet(100)));
        assert_eq!(volume_effect("to 40 percent"), Some(Effect::VolumeSet(40)));
        assert_eq!(volume_effect("250"), Some(Effect::VolumeSet(100)));
        assert_eq!(volume_effect("loud"), None);
    }

    /// `none` is the label the question file lists for "do nothing".
    const NONE: &str = "none";

    #[test]
    fn every_question_label_has_a_mapping_or_is_none() {
        // The question file drives the model; a label drifting out of this
        // table means a spoken command that can never do anything.
        let Ok(raw) = std::fs::read_to_string("assets/laya/questions.json") else {
            return;
        };
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        for opt in v["action"]["criteria"].as_array().unwrap() {
            let label = opt.as_str().unwrap();
            if label != NONE {
                assert!(!effects_for(label).is_empty(), "no effect for {label}");
            }
        }
    }

    #[test]
    fn settings_words_pick_a_page() {
        let Some(Effect::OpenOwned(u)) = settings_effect("open the night light settings") else {
            panic!("no uri");
        };
        assert_eq!(u, "ms-settings:nightlight");
        let Some(Effect::OpenOwned(u)) = settings_effect("something nobody named") else {
            panic!("no uri");
        };
        assert_eq!(u, "ms-settings:home");
    }

    #[test]
    fn bare_app_words_get_the_exe_suffix() {
        let Some(Effect::OpenOwned(u)) = open_app_effect("notepad") else {
            panic!("no target");
        };
        assert!(u.ends_with("notepad.exe"), "{u}");
        assert!(open_app_effect("   ").is_none());
    }

    #[test]
    fn unknown_labels_are_harmless() {
        assert!(effects_for("open_garage").is_empty());
        assert!(effects_for("turn_on_lights").is_empty());
    }

    #[test]
    fn a_spoken_site_gets_a_scheme() {
        let Some(Effect::OpenOwned(u)) = website_effect(" youtube.com ") else {
            panic!("no target");
        };
        assert_eq!(u, "https://youtube.com");
        let Some(Effect::OpenOwned(u)) = website_effect("https://docs.rs/x") else {
            panic!("no target");
        };
        assert_eq!(u, "https://docs.rs/x");
        assert!(website_effect("   ").is_none());
    }

    #[test]
    fn search_effect_encodes_the_query() {
        let Some(Effect::OpenOwned(uri)) = search_effect("banana bread") else {
            panic!("no uri");
        };
        assert_eq!(uri, "https://duckduckgo.com/?q=banana+bread");
        assert!(search_effect("   ").is_none());
        let Some(Effect::OpenOwned(uri)) = image_search_effect("banana bread") else {
            panic!("no uri");
        };
        assert_eq!(
            uri,
            "https://duckduckgo.com/?q=banana+bread&iax=images&ia=images"
        );
    }
}

/// `"100"` / `"to 40 percent"` -> clamped percent. The decision carries the
/// spoken number in `query`; a bare "louder" still takes the 5-point step.
pub fn volume_effect(query: &str) -> Option<Effect> {
    percent_in(query).map(Effect::VolumeSet)
}

/// Same spoken-number parse, aimed at the panel instead of the speaker.
pub fn brightness_effect(query: &str) -> Option<Effect> {
    percent_in(query).map(Effect::BrightnessSet)
}

/// `focus_app` carries the spoken window name; captions are matched by
/// substring, so "focus arc" finds "Arc — Notes".
pub fn focus_effect(query: &str) -> Option<Effect> {
    let q = query.trim().trim_matches(['"', '\'']).trim();
    (!q.is_empty()).then(|| Effect::FocusApp(q.to_string()))
}

/// First run of digits in the utterance, clamped to 0..=100.
fn percent_in(query: &str) -> Option<u8> {
    let digits: String = query
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c: &char| c.is_ascii_digit())
        .collect();
    digits.parse::<u8>().ok().map(|p| p.min(100))
}
