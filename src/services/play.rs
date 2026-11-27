//! Play music the user already has: open Spotify's quick search, wait for the
//! matching row, then start the selected result with Shift+Enter, launching
//! Spotify first when it is installed but closed. When Spotify is unavailable the old
//! in-process path resolves the top JioSaavn match through the Streamify API
//! and streams it with WinRT's `MediaPlayer`; a resolution failure still falls
//! back to the `streamify-desktop://play` handoff.

use parking_lot::Mutex;
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Media::Core::MediaSource;
use windows::Media::MediaPlaybackType;
use windows::Media::Playback::MediaPlayer;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::platform::input;
use crate::services::media::urlencode;
use crate::services::net::get_bytes_h;
use crate::services::shelf;

/// Origin the Streamify API allows. Playback happens in Arc, not a browser,
/// but the API rejects requests without this header.
const ORIGIN: &str = "Origin: http://localhost:3000";
const API: &str = "https://api.streamify.workers.dev";

static PLAYER: Mutex<Option<MediaPlayer>> = Mutex::new(None);

pub fn start(query: &str) {
    let q = query.trim().to_string();
    if q.is_empty() {
        return;
    }
    // Off the UI thread: Spotify takes keystrokes and may need launching;
    // search + stream resolution are network calls.
    std::thread::spawn(move || {
        if spotify(&q) {
            return;
        }
        match resolve(&q) {
            Some(track) => {
                if let Err(e) = play(&track) {
                    log::warn!("play: {} failed: {e}", track.title);
                    handoff(&q);
                }
            }
            None => handoff(&q),
        }
    });
}

/// Play `q` through Spotify's quick search. Returns false when Spotify cannot
/// be found, launched, or focused, so the caller can use the in-process path.
fn spotify(q: &str) -> bool {
    let Some((hwnd, title)) = spotify_window() else {
        return false;
    };
    log::info!("play: Spotify window {hwnd:#x} {title:?}");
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
    // Snapshot after the empty overlay opens, before typing: the page's own
    // rows are then the only ones in the tree, so any later new row is a
    // suggestion for this query.
    let Some(before) = spotify_type_search(hwnd, q) else {
        return false;
    };
    // The overlay's first suggestion is already highlighted, so Shift+Enter
    // starts it without an extra Enter/Down round trip. Wait for rows that were
    // not on screen before typing: the home page's own cards also match `q`.
    if !spotify_play_top(hwnd, q, &before, 5_000) {
        log::warn!("play: Spotify suggestions for {q:?} did not arrive, retyping");
        input::chord(&[0x11], 0x41);
        input::type_text(q);
        if !spotify_play_top(hwnd, q, &before, 5_000) {
            log::warn!("play: no Spotify result for {q:?}");
            return false;
        }
    }
    true
}

/// Focus Spotify's quick search, snapshot the rows already on the page, and
/// replace the box's text with `q`.
fn spotify_type_search(hwnd: isize, q: &str) -> Option<Vec<String>> {
    if !input::focus(hwnd) || input::foreground().map(|(h, _)| h) != Some(hwnd) {
        log::warn!("play: could not focus Spotify");
        return None;
    }
    // Escape closes a quick search left open by an earlier run; Ctrl+K would
    // otherwise toggle it shut and the query would land on the page.
    input::chord(&[], 0x1B);
    std::thread::sleep(std::time::Duration::from_millis(80));
    // Ctrl+K is Spotify's own shortcut into quick search; UIA SetFocus alone
    // reports success without moving keyboard focus into the web view.
    input::chord(&[0x11], 0x4B);
    // The overlay animates in; keys sent in that gap land on the page instead
    // of the box and are lost.
    std::thread::sleep(std::time::Duration::from_millis(150));
    let before = spotify_row_names(hwnd);
    // Ctrl+A replaces an earlier query; Spotify keeps the old text otherwise.
    input::chord(&[0x11], 0x41);
    input::type_text(q);
    Some(before)
}

/// Wait until a row that was not on screen before typing matches every query
/// word, then start the highlighted suggestion with Shift+Enter. Spotify keeps
/// the old rows visible while the new query loads, so "new and matching" is the
/// only reliable ready signal.
fn spotify_play_top(hwnd: isize, q: &str, before: &[String], max_ms: u64) -> bool {
    let tokens = query_tokens(q);
    if tokens.is_empty() {
        return false;
    }
    let start = std::time::Instant::now();
    let ready = wait_until(max_ms, || {
        spotify_row_names(hwnd).into_iter().any(|name| {
            if before.contains(&name) {
                return false;
            }
            let rest = name.trim_start_matches("Play ").to_lowercase();
            tokens.iter().all(|token| rest.contains(token))
        })
    });
    if !ready {
        return false;
    }
    // Quick search highlights its first row; Shift+Enter plays it while a plain
    // Enter would only open the row's page.
    input::chord(&[0x10], 0x0D);
    log::info!(
        "play: Spotify results ready in {} ms",
        start.elapsed().as_millis()
    );
    true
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

/// Quick-search row names, used only to wait for results. The rows are list
/// items, not buttons: only the full search page has per-row play buttons. The
/// left rail is skipped because its cards keep showing the old page.
fn spotify_row_names(hwnd: isize) -> Vec<String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ControlTypePropertyId,
        UIA_ListItemControlTypeId,
    };

    let mut found = Vec::new();
    // SAFETY: COM is initialized on this thread; UIA is created in-proc and
    // every call is a documented getter on live automation objects.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(automation) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return found;
        };
        let Ok(root) = automation.ElementFromHandle(HWND(hwnd as *mut _)) else {
            return found;
        };
        let Ok(condition) = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ListItemControlTypeId.0),
        ) else {
            return found;
        };
        let Ok(rows) = root.FindAll(TreeScope_Descendants, &condition) else {
            return found;
        };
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
            let Ok(rect) = row.CurrentBoundingRectangle() else {
                continue;
            };
            if rect.left <= 240 {
                continue;
            }
            found.push(name);
        }
    }
    found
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
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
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

struct Track {
    title: String,
    artist: String,
    album: String,
    url: String,
    art: Option<String>,
}

fn resolve(q: &str) -> Option<Track> {
    let search = format!(
        "{API}/search?q={}&source=jiosaavn&filter=songs&limit=5",
        urlencode(q)
    );
    let hits: serde_json::Value =
        serde_json::from_slice(&get_bytes_h(&search, Some(ORIGIN), 1 << 20)?).ok()?;
    let hit = hits["items"].as_array()?.first()?;
    let id = hit["id"].as_str()?;

    let info = format!("{API}/video?id={}&source=jiosaavn", urlencode(id));
    let video: serde_json::Value =
        serde_json::from_slice(&get_bytes_h(&info, Some(ORIGIN), 1 << 20)?).ok()?;
    let audio = video["audioUrl"].as_str()?;
    let url = match audio.strip_prefix(&format!("{API}/audio-proxy?url=")) {
        Some(inner) => percent_decode(inner.split('&').next().unwrap_or(inner)),
        None => audio.to_string(),
    };

    Some(Track {
        title: hit["title"].as_str().unwrap_or(q).to_string(),
        artist: hit["primaryArtists"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        album: hit["album"].as_str().unwrap_or_default().to_string(),
        url,
        art: hit["image"]
            .as_array()
            .and_then(|a| a.last())
            .and_then(|i| i["url"].as_str())
            .map(str::to_string),
    })
}

fn play(t: &Track) -> windows::core::Result<()> {
    // SAFETY: MTA is the apartment WinRT playback expects; S_FALSE and
    // RPC_E_CHANGED_MODE both mean COM is already usable on this thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let source = MediaSource::CreateFromUri(&Uri::CreateUri(&HSTRING::from(&t.url))?)?;
    // Serialize handovers: two quick requests must not leave two streams
    // playing with only the newest one reachable.
    let mut slot = PLAYER.lock();
    let player = MediaPlayer::new()?;
    player.SetSource(&source)?;
    set_metadata(&player, t);
    player.Play()?;
    if let Some(old) = slot.replace(player) {
        let _ = old.Close();
    }
    Ok(())
}

fn set_metadata(player: &MediaPlayer, t: &Track) {
    let Ok(smtc) = player.SystemMediaTransportControls() else {
        return;
    };
    let _ = smtc.SetIsEnabled(true);
    let _ = smtc.SetIsPlayEnabled(true);
    let _ = smtc.SetIsPauseEnabled(true);
    let Ok(updater) = smtc.DisplayUpdater() else {
        return;
    };
    let _ = updater.SetType(MediaPlaybackType::Music);
    if let Ok(props) = updater.MusicProperties() {
        let _ = props.SetTitle(&HSTRING::from(&t.title));
        if !t.artist.is_empty() {
            let _ = props.SetArtist(&HSTRING::from(&t.artist));
        }
        if !t.album.is_empty() {
            let _ = props.SetAlbumTitle(&HSTRING::from(&t.album));
        }
    }
    if let Some(art) = &t.art {
        if let Ok(uri) = Uri::CreateUri(&HSTRING::from(art)) {
            if let Ok(thumb) = RandomAccessStreamReference::CreateFromUri(&uri) {
                let _ = updater.SetThumbnail(&thumb);
            }
        }
    }
    let _ = updater.Update();
}

fn percent_decode(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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
    use super::{link, percent_decode};

    #[test]
    fn link_encodes_the_query() {
        assert_eq!(
            link("Daft Punk & Pharrell"),
            "streamify-desktop://play?q=Daft%20Punk%20%26%20Pharrell"
        );
    }

    #[test]
    fn proxy_url_decodes_to_the_cdn_url() {
        assert_eq!(
            percent_decode("https%3A%2F%2Faac.saavncdn.com%2F087%2Fx_320.mp4"),
            "https://aac.saavncdn.com/087/x_320.mp4"
        );
    }

    /// Live smoke test: real search, real CDN stream. Run with
    /// `cargo test plays_top_result -- --ignored`.
    #[test]
    #[ignore = "network + audio device"]
    fn plays_top_result() {
        use windows::Media::Playback::MediaPlaybackState;
        let track = super::resolve("get lucky daft punk").expect("resolve");
        assert!(track.url.starts_with("https://"), "{}", track.url);
        super::play(&track).expect("play");
        // Slow links can sit in Opening/Buffering for a while; poll instead of
        // sleeping a fixed time.
        let mut state = MediaPlaybackState::None;
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            state = super::PLAYER
                .lock()
                .as_ref()
                .expect("player kept alive")
                .PlaybackSession()
                .expect("session")
                .PlaybackState()
                .expect("state");
            if state == MediaPlaybackState::Playing {
                break;
            }
        }
        assert_eq!(
            state,
            MediaPlaybackState::Playing,
            "{track_title}",
            track_title = track.title
        );
    }

    /// Live smoke test: search Spotify and play the first result. Run with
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
