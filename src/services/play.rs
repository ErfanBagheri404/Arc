//! Play music the user asks for: focus Spotify, wait for its player UI, open
//! quick search with Ctrl+K, type the query, wait until the result rows are
//! in the automation tree, then press Shift+Enter to play the top result.
//! Spotify is the only player: nothing falls back to another app.

use crate::platform::input;
use crate::services::shelf;

pub fn start(query: &str) {
    let q = query.trim().to_string();
    if q.is_empty() {
        return;
    }
    // Off the UI thread: Spotify takes keystrokes and may need launching.
    std::thread::spawn(move || {
        note(&format!("start {q:?}"));
        if !spotify(&q) {
            note(&format!("spotify unusable for {q:?}"));
        }
    });
}

/// Play `q` through Spotify's quick search. Returns false when Spotify cannot
/// be found, launched, or focused.
fn spotify(q: &str) -> bool {
    let Some((hwnd, _)) = spotify_window() else {
        return false;
    };
    note(&format!("window {hwnd:#x}"));
    // A just-launched Spotify has a window long before its web view has drawn
    // anything; keystrokes sent in that gap go nowhere. Wait for the document
    // element, which only exists once the player UI is loaded. The window is
    // re-looked-up every poll: a cold start can replace the splash window, and
    // a minimised one exposes no automation tree until restored.
    let Some(hwnd) = spotify_loaded(30_000) else {
        note("Spotify UI did not load");
        return false;
    };
    note(&format!("UI loaded on {hwnd:#x}"));
    // A cold start shows its window before Windows will hand it the
    // foreground, so keep asking instead of typing at whatever is in front.
    if !wait_until(4_000, || input::focus(hwnd)) {
        note("could not focus Spotify");
        // Spotify owns the request now; typing into the app the user is in
        // would fire Ctrl+K and Esc at it.
        return true;
    }
    // From here on Spotify owns the request: a failed search must not open a
    // second player.
    if !spotify_type_search(hwnd, q) {
        note(&format!("search box never took {q:?}"));
        return true;
    }
    if !spotify_results(hwnd, q, 5_000) {
        note(&format!("no Spotify result for {q:?}"));
        return true;
    }
    // Spotify's own shortcut: Shift+Enter plays the top result without
    // leaving quick search. A slow paint can drop the first one, so check the
    // player bar and retry once instead of trusting the keystroke.
    // The transport can already show Pause from the previous track, so the
    // bar's title is the only proof that this query started.
    let started =
        || spotify_playing(hwnd) == Some(true) && bar_matches(&spotify_now_playing(hwnd), q);
    for attempt in 1..=2 {
        input::chord(&[0x10], 0x0D);
        if wait_until(2_500, started) {
            note(&format!("playing {q:?} -> {:?}", spotify_now_playing(hwnd)));
            return true;
        }
        note(&format!(
            "Shift+Enter did not start {q:?} (attempt {attempt})"
        ));
    }
    note(&format!(
        "bar still {:?} after {q:?}",
        spotify_now_playing(hwnd)
    ));
    true
}

/// Whether the player bar's track title names the query (one shared word is
/// enough: the bar shows "Timeless · The Weeknd" for "timeless by the weekend").
fn bar_matches(bar: &str, q: &str) -> bool {
    let bar = bar.to_lowercase();
    !bar.is_empty() && query_tokens(q).iter().any(|token| bar.contains(token))
}

/// Whether Spotify's transport shows Pause (playing) or Play (paused). The
/// quick-search overlay has neither, so this only answers once a track owns
/// the bar.
fn spotify_playing(hwnd: isize) -> Option<bool> {
    use windows::Win32::UI::Accessibility::*;
    with_root(hwnd, |automation, root| unsafe {
        let all = root
            .FindAll(
                TreeScope_Descendants,
                &automation.CreateTrueCondition().ok()?,
            )
            .ok()?;
        let bottom = root.CurrentBoundingRectangle().ok()?.bottom - 120;
        for i in 0..all.Length().unwrap_or(0) {
            let Ok(element) = all.GetElement(i) else {
                continue;
            };
            let Ok(name) = element.CurrentName() else {
                continue;
            };
            let name = name.to_string();
            if name != "Play" && name != "Pause" {
                continue;
            }
            let Ok(rect) = element.CurrentBoundingRectangle() else {
                continue;
            };
            if rect.top >= bottom {
                return Some(name == "Pause");
            }
        }
        None
    })
}

/// Focus Spotify's quick search and replace the box's text with `q`. False
/// unless the box actually holds the query: Spotify drops fast keystrokes.
fn spotify_type_search(hwnd: isize, q: &str) -> bool {
    if !input::focus(hwnd) || input::foreground().map(|(h, _)| h) != Some(hwnd) {
        return false;
    }
    // The document element appears while the window is still blank, so wait
    // for the page's own search box before trusting any keystroke. A cold
    // start can spend the first half-minute just drawing the home page.
    if !wait_until(30_000, || spotify_search_value(hwnd).is_some()) {
        note("no search box appeared");
        return false;
    }
    // Cold starts draw the home page long before Ctrl+K does anything, so the
    // shortcut is retried until the overlay's box actually exists.
    for attempt in 1..=4 {
        // Esc leaves whatever page is open so Ctrl+K lands on the overlay, not
        // in a search field that would swallow the keystrokes.
        input::chord(&[], 0x1B);
        // Spotify's own shortcut into quick search; UIA SetFocus alone
        // reports success without moving keyboard focus into the web view.
        input::chord(&[0x11], 0x4B);
        // The overlay animates in; keys sent in that gap land on the page
        // instead of the box and are lost.
        std::thread::sleep(std::time::Duration::from_millis(600));
        if spotify_search_value(hwnd).is_none() {
            note(&format!("no search overlay yet (attempt {attempt})"));
            continue;
        }
        // The overlay draws before Chromium moves keyboard focus into the box;
        // keys typed in that gap land on the page behind it and vanish.
        if !wait_until(2_000, || spotify_search_focused(hwnd)) {
            note(&format!("search box never focused (attempt {attempt})"));
            continue;
        }
        // Ctrl+A replaces an earlier query; Spotify keeps the old text.
        input::chord(&[0x11], 0x41);
        input::chord(&[], 0x2E);
        for ch in q.chars() {
            input::type_text(&ch.to_string());
            std::thread::sleep(std::time::Duration::from_millis(45));
        }
        if wait_until(1_500, || {
            spotify_search_value(hwnd).is_some_and(|v| v.trim().eq_ignore_ascii_case(q))
        }) {
            return true;
        }
        note(&format!(
            "search box did not take {q:?} (attempt {attempt}, box {:?})",
            spotify_search_value(hwnd)
        ));
    }
    false
}

/// Run `f` against the window's automation root; None when UIA cannot start.
fn with_root<T>(
    hwnd: isize,
    f: impl FnOnce(
        &windows::Win32::UI::Accessibility::IUIAutomation,
        &windows::Win32::UI::Accessibility::IUIAutomationElement,
    ) -> Option<T>,
) -> Option<T> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
    // SAFETY: COM is initialized on this thread; UIA is created in-proc and
    // every call is a documented getter on live automation objects.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = automation.ElementFromHandle(HWND(hwnd as *mut _)).ok()?;
        f(&automation, &root)
    }
}

/// The text currently in quick search's box; the only proof that keystrokes
/// landed before the result tree is trusted. The box is the combo box named
/// "What do you want to play?" — the home page has its own sort combo box
/// ("Recents"), so the name is what identifies the overlay. None means the
/// overlay is not open.
fn spotify_search_value(hwnd: isize) -> Option<String> {
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        IUIAutomationValuePattern, TreeScope_Descendants, UIA_ComboBoxControlTypeId,
        UIA_ControlTypePropertyId, UIA_ValuePatternId,
    };
    with_root(hwnd, |automation, root| unsafe {
        let condition = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ComboBoxControlTypeId.0),
            )
            .ok()?;
        let boxes = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        // The home page keeps its own box with the same name; the overlay's
        // live copy is the last one in tree order.
        let mut last = None;
        for i in 0..boxes.Length().unwrap_or(0) {
            let Ok(edit) = boxes.GetElement(i) else {
                continue;
            };
            let Ok(name) = edit.CurrentName() else {
                continue;
            };
            if !name
                .to_string()
                .eq_ignore_ascii_case("What do you want to play?")
            {
                continue;
            }
            let Ok(value) =
                edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            else {
                continue;
            };
            if let Ok(value) = value.CurrentValue() {
                last = Some(value.to_string());
            }
        }
        last
    })
}

/// Whether the overlay's search box owns keyboard focus. Typing before this
/// is true loses every keystroke.
fn spotify_search_focused(hwnd: isize) -> bool {
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        TreeScope_Descendants, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
    };
    with_root(hwnd, |automation, root| unsafe {
        let condition = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ComboBoxControlTypeId.0),
            )
            .ok()?;
        let boxes = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        let mut focused = false;
        for i in 0..boxes.Length().unwrap_or(0) {
            let Ok(edit) = boxes.GetElement(i) else {
                continue;
            };
            if edit.CurrentName().is_ok_and(|n| {
                n.to_string()
                    .eq_ignore_ascii_case("What do you want to play?")
            }) {
                focused = edit.CurrentHasKeyboardFocus().is_ok_and(|f| f.as_bool());
            }
        }
        Some(focused)
    })
    .unwrap_or(false)
}

/// The track in Spotify's bottom bar ("Now playing: …"), empty when the bar
/// has not drawn yet.
fn spotify_now_playing(hwnd: isize) -> String {
    use windows::Win32::UI::Accessibility::*;
    with_root(hwnd, |automation, root| unsafe {
        let all = root
            .FindAll(
                TreeScope_Descendants,
                &automation.CreateTrueCondition().ok()?,
            )
            .ok()?;
        for i in 0..all.Length().unwrap_or(0) {
            let Ok(element) = all.GetElement(i) else {
                continue;
            };
            let Ok(name) = element.CurrentName() else {
                continue;
            };
            if let Some(rest) = name.to_string().strip_prefix("Now playing: ") {
                return Some(rest.to_string());
            }
        }
        None
    })
    .unwrap_or_default()
}

/// Names of the visible "Play …" row buttons. The left rail keeps the old
/// page's cards, so anything there is skipped.
fn spotify_rows(hwnd: isize) -> Vec<String> {
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_ListItemControlTypeId,
    };
    let mut found = Vec::new();
    with_root(hwnd, |automation, root| unsafe {
        let condition = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ListItemControlTypeId.0),
            )
            .ok()?;
        let rows = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        let walker = automation.RawViewWalker().ok()?;
        for i in 0..rows.Length().unwrap_or(0) {
            let Ok(row) = rows.GetElement(i) else {
                continue;
            };
            let Ok(name) = row.CurrentName() else {
                continue;
            };
            let name = name.to_string();
            if name.is_empty() {
                continue;
            }
            // Only rows inside the quick-search overlay count. The page under
            // it keeps its own list items ("Recents", home cards) with names
            // that can match the query before any result has arrived.
            let mut node = row.clone();
            let mut in_overlay = false;
            for _ in 0..5 {
                let Ok(parent) = walker.GetParentElement(&node) else {
                    break;
                };
                if parent
                    .CurrentName()
                    .is_ok_and(|p| p.to_string().eq_ignore_ascii_case("Search"))
                {
                    in_overlay = true;
                    break;
                }
                node = parent;
            }
            if in_overlay {
                found.push(name);
            }
        }
        Some(())
    });
    found
}

/// Wait for a quick-search row matching every query word: Spotify only builds
/// result rows once the search lands.
fn spotify_results(hwnd: isize, q: &str, max_ms: u64) -> bool {
    let tokens = query_tokens(q);
    if tokens.is_empty() {
        return false;
    }
    // One shared word is enough: the planner may say "Queen Bohemian
    // Rhapsody" while the row is just the track title. This only gates on the
    // results being fresh — Shift+Enter always plays the top row.
    wait_until(max_ms, || {
        spotify_rows(hwnd).iter().any(|name| {
            let name = name.to_lowercase();
            tokens.iter().any(|token| name.contains(token))
        })
    })
}

fn query_tokens(q: &str) -> Vec<String> {
    let mut tokens: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .collect();
    if tokens.is_empty() {
        tokens = q
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
    }
    tokens
}

fn wait_until(max_ms: u64, mut ready: impl FnMut() -> bool) -> bool {
    let mut waited = 0;
    loop {
        if ready() {
            return true;
        }
        if waited >= max_ms {
            return false;
        }
        let step = 100.min(max_ms - waited);
        std::thread::sleep(std::time::Duration::from_millis(step));
        waited += step;
    }
}

/// The window to type into: the running app, or the one its protocol handler
/// starts. The `spotify:` URI is registered by both Store and desktop installs,
/// so no install path is guessed.
fn spotify_window() -> Option<(isize, String)> {
    if let Some(found) = input::find_exe("Spotify.exe") {
        return Some(found);
    }
    if !shelf::open_uri("spotify:") {
        return None;
    }
    let mut waited = 0;
    while waited < 15_000 {
        std::thread::sleep(std::time::Duration::from_millis(300));
        waited += 300;
        if let Some(found) = input::find_exe("Spotify.exe") {
            return Some(found);
        }
    }
    None
}

/// Poll the running window's UI Automation tree for its document element. The
/// element is absent while the web view is still starting, so finding it is the
/// only reliable "the player can take keys now" signal. Returns the window that
/// passed, which may differ from the one first spotted.
fn spotify_loaded(max_ms: u64) -> Option<isize> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Variant::{VARIANT, VT_I4};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ControlTypePropertyId,
        UIA_DocumentControlTypeId,
    };

    // SAFETY: COM is initialized on this thread; UIA is created in-proc and
    // every call is a documented getter on live automation objects.
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        let Ok(automation) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return None;
        };
        let mut kind: VARIANT = core::mem::zeroed();
        (*kind.Anonymous.Anonymous).vt = VT_I4;
        (*kind.Anonymous.Anonymous).Anonymous.lVal = UIA_DocumentControlTypeId.0;
        let Ok(condition) = automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)
        else {
            note("CreatePropertyCondition failed");
            return None;
        };
        let mut waited = 0;
        let mut woken = false;
        loop {
            // A window with no document is a half-dead instance: the process
            // still owns a top-level handle but its web view is gone, and it
            // never recovers on its own. Asking the shell to open Spotify again
            // gets a fresh window while this loop keeps polling for it.
            // A cold start can legitimately take longer than this to draw; a
            // reopen in that gap only adds a second window.
            if !woken && waited >= 15_000 {
                woken = true;
                note("window has no UI, asking the shell to reopen Spotify");
                shelf::open_uri("spotify:");
            }
            if let Some((hwnd, _)) = input::find_exe("Spotify.exe") {
                if let Ok(root) = automation.ElementFromHandle(HWND(hwnd as *mut _)) {
                    // `FindFirst` returns `Err(E_NOTFOUND)` while the document
                    // is still missing, so `is_ok()` is exactly "UI loaded".
                    if root.FindFirst(TreeScope_Descendants, &condition).is_ok() {
                        return Some(hwnd);
                    }
                }
            }
            if waited >= max_ms {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            waited += 250;
        }
    }
}

/// One line per step in `%LOCALAPPDATA%\Arc\play.log`. The crate has no
/// logger, and a failed search is otherwise invisible once the thread ends.
fn note(message: &str) {
    use std::io::Write as _;
    let Ok(base) = std::env::var("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::Path::new(&base).join("Arc");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("play.log"))
    {
        let _ = writeln!(file, "{message}");
    }
}

#[cfg(test)]
mod tests {
    /// Text of Spotify's bottom bar, e.g. "No Surprises by Radiohead".
    fn now_playing(hwnd: isize) -> String {
        super::spotify_now_playing(hwnd)
    }

    /// Live: different songs, each paused before the run so a leftover track
    /// cannot satisfy the assertion. The last entry repeats the first one: a
    /// warm search must still land. Run with
    /// `cargo test spotify_plays_several_songs -- --ignored --nocapture`.
    #[test]
    #[ignore = "launches Spotify and plays"]
    fn spotify_plays_several_songs() {
        // A cold instance has a window before it has a player bar; wait for
        // the UI the way the real call does.
        let hwnd = super::spotify_loaded(30_000).expect("UI");
        for (q, key) in [
            ("blinding lights", "blinding"),
            ("no surprises radiohead", "surprises"),
            ("queen bohemian rhapsody", "bohemian"),
            ("blinding lights", "blinding"),
        ] {
            // Pause from the keyboard: no clicks, and the next assert cannot
            // pass on the previous track.
            crate::platform::input::focus(hwnd);
            std::thread::sleep(std::time::Duration::from_millis(400));
            crate::platform::input::chord(&[], 0x1B);
            std::thread::sleep(std::time::Duration::from_millis(300));
            if super::spotify_playing(hwnd) == Some(true) {
                crate::platform::input::chord(&[], 0x20);
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
            assert_ne!(
                super::spotify_playing(hwnd),
                Some(true),
                "still playing before {q:?}"
            );
            assert!(super::spotify(q), "spotify refused {q:?}");
            assert!(
                super::wait_until(6_000, || super::spotify_playing(hwnd) == Some(true)),
                "not playing {q:?}"
            );
            assert!(
                super::wait_until(6_000, || { now_playing(hwnd).to_lowercase().contains(key) }),
                "bar does not show {key:?} for {q:?} (bar {:?})",
                now_playing(hwnd)
            );
            eprintln!("played {q:?} -> {:?}", now_playing(hwnd));
        }
    }

    /// Live: a query with no Spotify result must leave the player alone and
    /// must not open another player. Run with
    /// `cargo test spotify_no_result_does_not_play -- --ignored --nocapture`.
    #[test]
    #[ignore = "launches Spotify"]
    fn spotify_no_result_does_not_play() {
        let (hwnd, _) = super::spotify_window().expect("window");
        crate::platform::input::focus(hwnd);
        std::thread::sleep(std::time::Duration::from_millis(400));
        crate::platform::input::chord(&[], 0x1B);
        std::thread::sleep(std::time::Duration::from_millis(300));
        if super::spotify_playing(hwnd) == Some(true) {
            crate::platform::input::chord(&[], 0x20);
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        assert_eq!(super::spotify_playing(hwnd), Some(false), "could not pause");
        let before = now_playing(hwnd);
        assert!(super::spotify("zzzqqqxywv"));
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(
            super::spotify_playing(hwnd),
            Some(false),
            "gibberish played"
        );
        assert_eq!(now_playing(hwnd), before, "bar changed");
        crate::platform::input::chord(&[], 0x1B);
        eprintln!("no result -> nothing played");
    }

    /// Live: the phrasing that failed in the field. Run with
    /// `cargo test spotify_plays_timeless -- --ignored --nocapture`.
    #[test]
    #[ignore = "launches Spotify and plays"]
    fn spotify_plays_timeless() {
        let (hwnd, _) = super::spotify_window().expect("window");
        crate::platform::input::focus(hwnd);
        std::thread::sleep(std::time::Duration::from_millis(400));
        crate::platform::input::chord(&[], 0x1B);
        std::thread::sleep(std::time::Duration::from_millis(300));
        if super::spotify_playing(hwnd) == Some(true) {
            crate::platform::input::chord(&[], 0x20);
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        assert!(super::spotify("timeless by the weekend"));
        assert!(
            super::wait_until(6_000, || now_playing(hwnd)
                .to_lowercase()
                .contains("timeless")),
            "bar does not show Timeless (bar {:?})",
            now_playing(hwnd)
        );
        eprintln!("played -> {:?}", now_playing(hwnd));
    }

    /// Live smoke test: search Spotify and play the top result. Run with
    /// `cargo test spotify_search_plays -- --ignored --nocapture`.
    #[test]
    #[ignore = "launches Spotify and plays"]
    fn spotify_search_plays() {
        assert!(
            super::spotify("bohemian rhapsody queen"),
            "search never played"
        );
        let media = super::super::media::Media::start();
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let s = media.snapshot();
            if s.playing && s.title.to_lowercase().contains("bohemian") {
                return;
            }
        }
        panic!("Spotify did not start Bohemian Rhapsody");
    }

    #[test]
    #[ignore = "launches Spotify"]
    fn spotify_launch_waits_for_ui() {
        let (hwnd, _) = super::spotify_window().expect("Spotify window");
        assert!(crate::platform::input::focus(hwnd), "focus");
        assert!(super::spotify_loaded(20_000).is_some(), "UI never loaded");
    }
}
