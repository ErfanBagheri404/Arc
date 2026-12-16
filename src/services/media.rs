//! Media session provider: SMTC transport state + album art, off the UI thread.
//!
//! Windows' `GlobalSystemMediaTransportControlsSessionManager` is WinRT and its
//! calls are async. The UI thread must never block on them, so this module owns a
//! dedicated worker thread with its own COM apartment (MTA) and publishes an
//! immutable `MediaState` snapshot into a shared cell. The UI reads the last
//! snapshot; it never calls WinRT directly.
//!
//! Contract:
//! - [`Media::start`] once, after COM exists on the *calling* thread.
//! - [`Media::snapshot`] any number of times, from the UI thread, never blocking.
//! - Transport actions are fire-and-forget requests onto the worker queue.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IInputStream, InputStreamOptions};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// What the UI needs to draw the Media tab. Plain data: no COM handles escape.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaState {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Source app id, e.g. `Spotify.exe` — shown so the user knows what is playing.
    pub source: String,
    pub playing: bool,
    pub position: Duration,
    pub duration: Option<Duration>,
    /// Handle into `core::imagedb` for the current cover, if one decoded.
    pub art: Option<u64>,
    /// Accent extracted from the art, when art exists.
    pub accent: Option<crate::core::geom::Rgba>,
    /// Time-synced lyrics for the current track (empty when none/unknown).
    pub lyrics: Vec<LyricLine>,
}

/// One line of synced lyrics, keyed by its start time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LyricLine {
    pub t_ms: u64,
    pub text: String,
}

impl MediaState {
    /// Progress in `0.0..=1.0`, or `None` for live streams with no duration.
    pub fn progress(&self) -> Option<f32> {
        let total = self.duration?.as_secs_f32();
        if total <= 0.0 {
            return None;
        }
        Some((self.position.as_secs_f32() / total).clamp(0.0, 1.0))
    }

    /// True when there is a session worth showing.
    pub fn has_session(&self) -> bool {
        !self.title.is_empty() || !self.source.is_empty()
    }

    /// The lyric line in effect at the current position: the last line whose
    /// start time has passed. `None` before the first timestamp or with no
    /// lyrics for this track.
    pub fn current_lyric(&self) -> Option<usize> {
        let pos_ms = self.position.as_millis() as u64;
        let mut found = None;
        for (i, line) in self.lyrics.iter().enumerate() {
            if line.t_ms > pos_ms {
                break;
            }
            found = Some(i);
        }
        found
    }
}

/// Fire-and-forget transport commands, applied on the worker thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
    /// Seek to an absolute position, in seconds.
    Seek(u64),
}

/// Handle to the running sampler. Dropping it stops the worker.
pub struct Media {
    state: Arc<Mutex<MediaState>>,
    commands: Sender<Command>,
    stop: Arc<Mutex<bool>>,
}

impl Media {
    /// Spawn the worker. Cheap and non-blocking: the first snapshot is `Default`
    /// until the worker's first successful poll.
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(MediaState::default()));
        let (commands, queue) = mpsc::channel();
        let stop = Arc::new(Mutex::new(false));

        let worker_state = Arc::clone(&state);
        let worker_stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("arc-media".into())
            .spawn(move || {
                // The worker owns its apartment: WinRT activation from an MTA
                // thread is what lets `GetCurrentSession` be called at all.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                run(worker_state, queue, worker_stop);
            })
            .ok();

        Self {
            state,
            commands,
            stop,
        }
    }

    /// Last published snapshot. Never blocks on the worker.
    pub fn snapshot(&self) -> MediaState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Queue a transport action. Silently dropped if the worker has exited.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Ok(mut stop) = self.stop.lock() {
            *stop = true;
        }
    }
}

/// Poll cadence. 1 Hz is enough for a progress bar that ticks per second; the
/// position is interpolated by the UI between ticks, so this stays cheap.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

fn run(state: Arc<Mutex<MediaState>>, queue: Receiver<Command>, stop: Arc<Mutex<bool>>) {
    let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut last_art_key: Option<String> = None;
    let mut last_art: Option<(crate::core::scene::ImageHandle, crate::core::geom::Rgba)> = None;
    let mut art_attempts: u32 = 0;
    // `None` = not looked up yet for this track; `Some(empty)` = looked, nothing
    // found. One network attempt per track, never a retry loop.
    let mut last_lyrics: Option<Vec<LyricLine>> = None;
    let mut next_poll = Instant::now();

    loop {
        crate::app::dbg_spawn_log("media.rs");
        if stop.lock().map(|s| *s).unwrap_or(true) {
            return;
        }

        // Drain commands first so a click feels immediate. Applying a transport
        // command is not enough on its own: the notch only redraws when a
        // *published snapshot* changes, so without forcing a re-read here the
        // pause took effect in the player while the pill kept showing "pause"
        // for up to a full poll interval. Any command therefore ends the
        // cadence early and the same iteration re-reads the session.
        let mut applied = false;
        while let Ok(command) = queue.try_recv() {
            if let Some(session) = current_session(&mut manager) {
                let _ = apply(&session, command);
                applied = true;
            }
        }
        if applied {
            next_poll = Instant::now();
        }

        if Instant::now() >= next_poll {
            next_poll = Instant::now() + POLL_INTERVAL;
            if let Some(session) = current_session(&mut manager) {
                let mut snapshot = read(&session);
                // Cover + lyrics both key off the track, so one key drives both
                // caches. `read()` never produces artwork itself, so the art
                // block always runs; the guard stays for clarity.
                let key = format!(
                    "{}\u{1}{}\u{1}{}\u{1}{}",
                    snapshot.source, snapshot.title, snapshot.artist, snapshot.album
                );
                if last_art_key.as_deref() != Some(key.as_str()) {
                    // New track: forget any cover and lyrics from the previous one.
                    last_art_key = Some(key.clone());
                    last_art = None;
                    art_attempts = 0;
                    last_lyrics = None;
                }
                // Publish the read before artwork and lyrics: both fetch over
                // the network, and holding the new title back until they
                // finish leaves the pill on the previous track for seconds.
                if let Ok(mut guard) = state.lock() {
                    *guard = snapshot.clone();
                }
                if snapshot.art.is_none() {
                    // Retry until the cover actually arrives; a session that
                    // publishes its title before its thumbnail stream must not be
                    // locked out until the track changes. Bounded so a source that
                    // only ever offers an undecodable image stops costing a
                    // network read four times a second.
                    const ART_ATTEMPTS: u32 = 120;
                    if last_art.is_none() && art_attempts < ART_ATTEMPTS {
                        art_attempts += 1;
                        if let Some((handle, accent)) = fetch_art(&session) {
                            last_art = Some((handle, accent));
                        } else if art_attempts == ART_ATTEMPTS {
                            log::warn!("media: no decodable artwork for {key:?}");
                        }
                    }
                    // Carry the (possibly just fetched) cover onto this snapshot,
                    // since `read()` never produces artwork itself.
                    if let Some((handle, accent)) = last_art {
                        snapshot.art = Some(handle.0);
                        snapshot.accent = Some(accent);
                    }
                }
                // Lyrics: ONE attempt per track; an empty result is remembered
                // as "no lyrics" so an instrumental never re-hits the network.
                if last_lyrics.is_none() && !snapshot.title.is_empty() {
                    last_lyrics = Some(fetch_lyrics(&snapshot.title, &snapshot.artist));
                }
                if let Some(lyrics) = &last_lyrics {
                    snapshot.lyrics = lyrics.clone();
                }
                if let Ok(mut guard) = state.lock() {
                    *guard = snapshot;
                }
            } else if let Ok(mut guard) = state.lock() {
                // No session: clear, so a closed Spotify stops showing its last
                // track forever.
                *guard = MediaState::default();
                last_art_key = None;
                last_art = None;
                art_attempts = 0;
                last_lyrics = None;
            }
        }

        // Sleep, but stay responsive to a stop request.
        std::thread::sleep(POLL_INTERVAL.min(Duration::from_millis(250)));
    }
}

fn current_session(
    manager: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
) -> Option<windows::Media::Control::GlobalSystemMediaTransportControlsSession> {
    if manager.is_none() {
        *manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()?
            .join()
            .ok();
    }
    manager.as_ref()?.GetCurrentSession().ok()
}

fn read(
    session: &windows::Media::Control::GlobalSystemMediaTransportControlsSession,
) -> MediaState {
    let mut state = MediaState::default();

    if let Ok(source) = session.SourceAppUserModelId() {
        state.source = source.to_string();
    }

    if let Ok(properties) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
    {
        state.title = properties
            .Title()
            .map(|s| s.to_string())
            .unwrap_or_default();
        state.artist = properties
            .Artist()
            .map(|s| s.to_string())
            .unwrap_or_default();
        state.album = properties
            .AlbumTitle()
            .map(|s| s.to_string())
            .unwrap_or_default();
    }

    if let Ok(timeline) = session.GetTimelineProperties() {
        let position = timeline.Position().map(duration_of).unwrap_or_default();
        let end = timeline.EndTime().map(duration_of).unwrap_or_default();
        state.position = position;
        if end > Duration::ZERO {
            state.duration = Some(end);
        }
    }

    if let Ok(info) = session.GetPlaybackInfo() {
        if let Ok(status) = info.PlaybackStatus() {
            state.playing =
                status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        }
    }

    state
}

fn duration_of(span: windows::Foundation::TimeSpan) -> Duration {
    // WinRT TimeSpan is 100 ns ticks.
    let ticks = span.Duration.max(0) as u64;
    Duration::from_nanos(ticks.saturating_mul(100))
}

fn apply(
    session: &windows::Media::Control::GlobalSystemMediaTransportControlsSession,
    command: Command,
) -> windows::core::Result<()> {
    match command {
        Command::PlayPause => {
            let playing = session
                .GetPlaybackInfo()
                .and_then(|i| i.PlaybackStatus())
                .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);
            if playing {
                session.TryPauseAsync()?.join()?;
            } else {
                session.TryPlayAsync()?.join()?;
            }
            Ok(())
        }
        Command::Next => session.TrySkipNextAsync()?.join().map(|_| ()),
        Command::Previous => session.TrySkipPreviousAsync()?.join().map(|_| ()),
        // Clicking the bar seeks absolutely, so no current-position readback is
        // needed and the target can't drift from what the user clicked.
        Command::Seek(secs) => session
            .TryChangePlaybackPositionAsync((secs as i64) * 10_000_000)?
            .join()
            .map(|_| ()),
    }
}

/// Decode the cover into `core::imagedb` and extract its accent. Returns the
/// handle plus accent, or `None` when the session has no thumbnail or it does
/// not decode. A handle we cannot decode must never be published: the renderer
/// caches a failed decode for the handle's lifetime, so it would paint the gray
/// box until the track changed, with no second look.
fn fetch_art(
    session: &windows::Media::Control::GlobalSystemMediaTransportControlsSession,
) -> Option<(crate::core::scene::ImageHandle, crate::core::geom::Rgba)> {
    let reference = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .ok()?
        .Thumbnail()
        .ok()?;
    let stream = reference.OpenReadAsync().ok()?.join().ok()?;
    let bytes = read_stream(&stream)?;
    if bytes.is_empty() {
        return None;
    }
    // Decode once for the accent, and use that same pass as the gate for
    // display: WIC here and in the renderer agree on what they can read.
    let (pixels, w, h) = decode_rgba(&bytes)?;
    let accent = crate::core::color::extract_accent(&pixels, w, h);
    Some((crate::core::imagedb::intern(&bytes), accent))
}

fn read_stream(
    stream: &windows::Storage::Streams::IRandomAccessStreamWithContentType,
) -> Option<Vec<u8>> {
    const MAX: usize = 16 * 1024 * 1024;
    // Do not trust `Size()`: for HTTP-backed thumbnails it can be reported as
    // zero before the response lands, and `LoadAsync` may hand back fewer bytes
    // than asked for. Read to EOF in chunks and go by what actually loaded.
    let input = stream.clone().cast::<IInputStream>().ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader
        .SetInputStreamOptions(InputStreamOptions::ReadAhead)
        .ok()?;
    let mut bytes = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let loaded = reader.LoadAsync(buf.len() as u32).ok()?.join().ok()? as usize;
        if loaded == 0 {
            break;
        }
        bytes.reserve(loaded);
        let end = bytes.len() + loaded;
        if end > MAX {
            return None;
        }
        reader.ReadBytes(&mut buf[..loaded]).ok()?;
        bytes.extend_from_slice(&buf[..loaded]);
        if loaded < buf.len() {
            break;
        }
    }
    if bytes.is_empty() {
        return None;
    }
    Some(bytes)
}

/// Minimal RGBA decode for accent extraction, via WIC. Mirrors the renderer's
/// decode but yields CPU pixels instead of a D2D bitmap.
fn decode_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::SHCreateMemStream;

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateMemStream(Some(bytes))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&windows::Win32::Graphics::Imaging::IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        converter.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        // Cap the pixels we copy: accent extraction downsamples anyway, so a
        // full-resolution copy of a 4K cover is wasted bandwidth.
        let (sw, sh) = (w.min(128), h.min(128));
        let stride = sw * 4;
        let mut pixels = vec![0u8; (stride * sh) as usize];
        let rect = windows::Win32::Graphics::Imaging::WICRect {
            X: 0,
            Y: 0,
            Width: sw as i32,
            Height: sh as i32,
        };
        converter.CopyPixels(&rect, stride, &mut pixels).ok()?;
        Some((pixels, sw, sh))
    }
}

// ------------------------------------------------------------------ lyrics

/// Fetch synced lyrics for a track from LRCLIB (free, no auth). Empty when
/// nothing is found or the network fails — a status feature, not a critical path.
fn fetch_lyrics(title: &str, artist: &str) -> Vec<LyricLine> {
    #[derive(serde::Deserialize)]
    struct Resp {
        #[serde(default)]
        #[serde(rename = "syncedLyrics")]
        synced_lyrics: Option<String>,
    }
    let url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}",
        urlencode(artist),
        urlencode(title)
    );
    // Status feature, not a critical path: any failure is just "no lyrics".
    let Some(raw) = crate::services::weather::http(&url) else {
        return Vec::new();
    };
    let Ok(resp) = serde_json::from_str::<Resp>(&raw) else {
        return Vec::new();
    };
    parse_lrc(resp.synced_lyrics.as_deref().unwrap_or(""))
}

/// LRC text → timed lines: `[mm:ss.xx] line`. Timestamps inside a line are
/// `m:ss` + optional fraction; anything unparsable is skipped.
pub(crate) fn parse_lrc(src: &str) -> Vec<LyricLine> {
    let mut out: Vec<LyricLine> = Vec::new();
    for raw in src.lines() {
        let text = match raw.rfind(']') {
            Some(end) => raw[end + 1..].trim(),
            None => continue,
        };
        if text.is_empty() || text == "♪" {
            continue;
        }
        // First `[m:s.f]` before the text is the line's start time.
        let stamp = match raw.strip_prefix('[').and_then(|r| r.find(']')) {
            Some(end) => &raw[1..1 + end],
            None => continue,
        };
        let (min, rest) = match stamp.split_once(':') {
            Some(p) => p,
            None => continue,
        };
        let (sec, frac) = match rest.split_once('.') {
            Some(p) => p,
            None => (rest, "0"),
        };
        let (min, sec, frac) = match (min.parse::<u64>(), sec.parse::<u64>(), frac.parse::<u64>()) {
            (Ok(m), Ok(s), Ok(f)) => (m, s, f),
            _ => continue,
        };
        // Fraction digits vary by provider: `.5` = tenths, `.34` =
        // centiseconds, `.345` = milliseconds.
        let ms = match frac {
            f if f < 10 => f * 100,
            f if f < 100 => f * 10,
            f => f,
        };
        out.push(LyricLine {
            t_ms: min * 60_000 + sec * 1_000 + ms,
            text: text.to_string(),
        });
    }
    // Timestamps must be ascending for `current_lyric`'s linear scan.
    out.sort_by_key(|l| l.t_ms);
    out
}

/// Percent-encode a query value: unreserved bytes pass, everything else
/// becomes `%XX` over its UTF-8 bytes.
pub(crate) fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_none_without_duration() {
        let state = MediaState::default();
        assert_eq!(state.progress(), None);
    }

    #[test]
    fn progress_clamps_at_one() {
        let state = MediaState {
            position: Duration::from_secs(300),
            duration: Some(Duration::from_secs(100)),
            ..Default::default()
        };
        assert_eq!(state.progress(), Some(1.0));
    }

    #[test]
    fn zero_duration_is_not_a_division_by_zero() {
        let state = MediaState {
            position: Duration::from_secs(5),
            duration: Some(Duration::ZERO),
            ..Default::default()
        };
        assert_eq!(state.progress(), None);
    }

    #[test]
    fn has_session_needs_a_title_or_source() {
        assert!(!MediaState::default().has_session());
        assert!(MediaState {
            source: "Spotify.exe".into(),
            ..Default::default()
        }
        .has_session());
    }

    #[test]
    fn lrc_parses_timestamps_and_skips_junk() {
        let src = "[00:12.34] First line\n[00:20.00] Second\n\nnot a line\n[01:05.5] Third";
        let lines = parse_lrc(src);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].t_ms, 12_340);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[2].t_ms, 65_500, "a one-digit fraction is tenths");
    }

    #[test]
    fn current_lyric_follows_position() {
        let mut state = MediaState {
            lyrics: parse_lrc("[00:10.00] a\n[00:20.00] b"),
            ..Default::default()
        };
        state.position = Duration::from_secs(5);
        assert_eq!(state.current_lyric(), None, "before the first line");
        state.position = Duration::from_secs(15);
        assert_eq!(state.current_lyric(), Some(0));
        state.position = Duration::from_secs(25);
        assert_eq!(state.current_lyric(), Some(1));
    }

    #[test]
    fn urlencode_escapes_spaces_and_non_ascii() {
        assert_eq!(urlencode("a b&c"), "a%20b%26c");
        assert_eq!(urlencode("é"), "%C3%A9");
    }

    #[test]
    fn snapshot_is_default_before_first_poll() {
        // `start` must not block on WinRT, so this returns immediately.
        let media = Media::start();
        assert!(!media.snapshot().has_session());
    }

    /// Manual diagnostic for the artwork pipeline; run with a live player:
    /// `cargo test live_smtc_art_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_smtc_art_probe() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .unwrap()
            .join()
            .unwrap();
        match manager.GetCurrentSession() {
            Ok(s) => eprintln!(
                "current: {:?}",
                s.SourceAppUserModelId().map(|v| v.to_string())
            ),
            Err(e) => eprintln!("current: ERR {e:?}"),
        }
        for session in manager.GetSessions().unwrap() {
            let source = session
                .SourceAppUserModelId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let props = session
                .TryGetMediaPropertiesAsync()
                .and_then(|op| op.join())
                .ok();
            let title = props
                .as_ref()
                .and_then(|p| p.Title().ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let info = session.GetPlaybackInfo().ok();
            let status = info
                .as_ref()
                .and_then(|i| i.PlaybackStatus().ok())
                .map(|s| format!("{s:?}"))
                .unwrap_or_default();
            let thumb_size = props
                .as_ref()
                .and_then(|p| p.Thumbnail().ok())
                .and_then(|t| t.OpenReadAsync().ok())
                .and_then(|op| op.join().ok())
                .and_then(|s| s.Size().ok());
            let bytes = props
                .as_ref()
                .and_then(|p| p.Thumbnail().ok())
                .and_then(|t| t.OpenReadAsync().ok())
                .and_then(|op| op.join().ok())
                .and_then(|s| read_stream(&s));
            eprintln!(
                "source={source} playing={status} thumb={thumb_size:?} bytes={} title={title}",
                bytes.as_ref().map(|b| b.len()).unwrap_or(0)
            );
            if let Some(b) = &bytes {
                let magic = &b[..b.len().min(12)];
                eprintln!(
                    "  magic={:02X?} decode={:?}",
                    magic,
                    decode_rgba(b).map(|(_, w, h)| (w, h))
                );
                let _ = std::fs::write("thumbnail-probe.bin", b);
            }
            let art = fetch_art(&session).map(|(h, a)| (h.0, a.a));
            eprintln!("  fetch_art: {art:?}");
            for i in 0..3 {
                let again = fetch_art(&session).map(|(h, a)| (h.0, a.a));
                eprintln!("  fetch_art again[{i}]: {again:?}");
            }
        }
    }
}
