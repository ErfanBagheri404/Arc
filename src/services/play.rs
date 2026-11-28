//! Play music the user asks for: focus Spotify, wait for its player UI, open
//! quick search with Ctrl+K, type the query, wait until the result rows are
//! in the automation tree, then press Shift+Enter to play the top result.
//! When Spotify is unavailable the query is handed to
//! `streamify-desktop://play`.

use crate::platform::input;
use crate::services::media::urlencode;
use crate::services::shelf;

pub fn start(query: &str) {
    let q = query.trim().to_string();
    if q.is_empty() {
        return;
    }
    // Off the UI thread: Spotify takes keystrokes and may need launching.
    std::thread::spawn(move || {
        if !spotify(&q) {
            handoff(&q);
        }
    });
}

/// Play `q` through Spotify's quick search. Returns false when Spotify cannot
/// be found, launched, or focused, so the caller can hand off.
fn spotify(q: &str) -> bool {
    let Some((hwnd, _)) = spotify_window() else {
        return false;
    };
    // A minimised CEF window exposes no automation tree, so the document gate
    // below would time out on a perfectly live app. Restore it first.
    if !input::focus(hwnd) {
        log::warn!("play: could not focus Spotify");
    }
    // A just-launched Spotify has a window long before its web view has drawn
    // anything; keystrokes sent in that gap go nowhere. Wait for the document
    // element, which only exists once the player UI is loaded.
    if !spotify_loaded(hwnd, 8_000) {
        log::warn!("play: Spotify UI did not load");
        return false;
    }
    if !spotify_type_search(hwnd, q) {
        log::warn!("play: Spotify search box never took {q:?}");
        return false;
    }
    if !spotify_results(hwnd, q, 5_000) {
        log::warn!("play: no Spotify result for {q:?}");
        return false;
    }
    // Spotify's own shortcut: Shift+Enter plays the top result without
    // leaving quick search.
    input::chord(&[0x10], 0x0D);
    true
}

/// Focus Spotify's quick search and replace the box's text with `q`. False
/// unless the box actually holds the query: Spotify drops fast keystrokes.
fn spotify_type_search(hwnd: isize, q: &str) -> bool {
    if !input::focus(hwnd) || input::foreground().map(|(h, _)| h) != Some(hwnd) {
        return false;
    }
    // Esc leaves whatever page is open so Ctrl+K lands on the overlay, not in
    // a search field that would swallow the keystrokes.
    input::chord(&[], 0x1B);
    // Spotify's own shortcut into quick search; UIA SetFocus alone
    // reports success without moving keyboard focus into the web view.
    input::chord(&[0x11], 0x4B);
    // The overlay animates in; keys sent in that gap land on the page instead
    // of the box and are lost.
    std::thread::sleep(std::time::Duration::from_millis(600));
    // Ctrl+A replaces an earlier query; Spotify keeps the old text otherwise.
    for attempt in 1..=2 {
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
        log::warn!("play: search box did not take {q:?} (attempt {attempt})");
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
/// landed before the result tree is trusted. The box is a combo box named
/// "What do you want to play?" — the only edit on the window is CEF's hidden
/// omnibox, which never holds the query.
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
        // Spotify exposes a stale, empty copy of the box before the live one;
        // the overlay's input is the last combo box in tree order.
        let mut last = None;
        for i in 0..boxes.Length().unwrap_or(0) {
            let Ok(edit) = boxes.GetElement(i) else {
                continue;
            };
            let Ok(value) =
                edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            else {
                continue;
            };
            last = value.CurrentValue().ok().map(|v| v.to_string());
        }
        last
    })
}

/// Names of the visible "Play …" row buttons. The left rail keeps the old
/// page's cards, so anything there is skipped.
fn spotify_play_names(hwnd: isize) -> Vec<String> {
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    };
    let mut found = Vec::new();
    with_root(hwnd, |automation, root| unsafe {
        let condition = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0),
            )
            .ok()?;
        let buttons = root.FindAll(TreeScope_Descendants, &condition).ok()?;
        for i in 0..buttons.Length().unwrap_or(0) {
            let Ok(button) = buttons.GetElement(i) else {
                continue;
            };
            let Ok(name) = button.CurrentName() else {
                continue;
            };
            let name = name.to_string();
            let right = button
                .CurrentBoundingRectangle()
                .is_ok_and(|r| r.left > 240);
            if name.starts_with("Play ") && right {
                found.push(name);
            }
        }
        Some(())
    });
    found
}

/// Wait for a play button matching every query word: Spotify only builds
/// result rows once the search lands.
fn spotify_results(hwnd: isize, q: &str, max_ms: u64) -> bool {
    let tokens = query_tokens(q);
    if tokens.is_empty() {
        return false;
    }
    wait_until(max_ms, || {
        spotify_play_names(hwnd)
            .iter()
            .any(|name| play_name_matches(name, &tokens))
    })
}

fn play_name_matches(name: &str, tokens: &[String]) -> bool {
    let rest = name.trim_start_matches("Play ").to_lowercase();
    tokens.iter().all(|token| rest.contains(token))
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

/// Poll the window's UI Automation tree for its document element. The element
/// is absent while the web view is still starting, so finding it is the only
/// reliable "the player can take keys now" signal.
fn spotify_loaded(hwnd: isize, max_ms: u64) -> bool {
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
            return false;
        };
        let Ok(root) = automation.ElementFromHandle(HWND(hwnd as *mut _)) else {
            log::warn!("play: ElementFromHandle {hwnd:#x} failed");
            return false;
        };
        let mut kind: VARIANT = core::mem::zeroed();
        (*kind.Anonymous.Anonymous).vt = VT_I4;
        (*kind.Anonymous.Anonymous).Anonymous.lVal = UIA_DocumentControlTypeId.0;
        let Ok(condition) = automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)
        else {
            log::warn!("play: CreatePropertyCondition failed");
            return false;
        };
        let mut waited = 0;
        let mut first_err = true;
        loop {
            // `FindFirst` returns `Err(E_NOTFOUND)` while the document is
            // still missing, so `is_ok()` is exactly "the UI is loaded".
            match root.FindFirst(TreeScope_Descendants, &condition) {
                Ok(_) => return true,
                Err(e) => {
                    if first_err {
                        log::info!("play: no document yet: {e}");
                        first_err = false;
                    }
                }
            }
            if waited >= max_ms {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            waited += 250;
        }
    }
}

fn handoff(q: &str) {
    let link = link(q);
    if !shelf::open_uri(&link) {
        log::warn!("play: could not open {link}");
    }
}

fn link(q: &str) -> String {
    format!("streamify-desktop://play?q={}", urlencode(q))
}

#[cfg(test)]
mod tests {
    use super::link;

    #[test]
    fn link_encodes_the_query() {
        assert_eq!(
            link("Daft Punk & Pharrell"),
            "streamify-desktop://play?q=Daft%20Punk%20%26%20Pharrell"
        );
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
        assert!(super::spotify_loaded(hwnd, 20_000), "UI never loaded");
    }
}
