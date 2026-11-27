//! Wake word + dictation, fully offline: Vosk (Kaldi) over a vendored model,
//! fed by a WASAPI capture stream.
//!
//! The WinRT `SpeechRecognizer` was dropped: it is on-device, but the first
//! `RecognizeAsync` dies with `0x80045509` until the user flips the global
//! "Online speech recognition" toggle — a consent gate that reads as "this is
//! online". Vosk ships with the app instead: no consent, no network, and the
//! model is a folder of files next to the exe (placed there by `build.rs`).
//!
//! Ownership: the model and recognizer live on one dedicated thread that also
//! drains the mic channel; the UI thread only touches the shared [`Speech`]
//! handle, which exposes the last finished utterance via [`Speech::poll`].

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    eCapture, eConsole, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX,
};
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

/// Vosk models are 16 kHz mono.
const TARGET_HZ: u32 = 16_000;

/// COM interface pointers are not `Send` by declaration, but the WASAPI
/// objects are free-threaded and we hand them over exactly once, to the
/// capture thread.
#[repr(transparent)]
struct SendPtr(*mut std::ffi::c_void);
unsafe impl Send for SendPtr {}
impl SendPtr {
    /// Consuming accessor: keeps closure capture on the Send wrapper, not on
    /// the raw field.
    fn take(self) -> *mut std::ffi::c_void {
        self.0
    }
}

pub struct SpeechState {
    /// False until the model is loaded and the mic is streaming.
    pub available: bool,
    /// The last finished utterance, consumed by the app's poll loop.
    pub heard: Option<String>,
    /// The words of the utterance in progress, as far as they are recognized.
    /// The pill appends them one by one while the user speaks.
    pub partial: Option<String>,
    /// True while a wake-triggered listening run is open (mirrors `woke`).
    pub listening: bool,
}

/// Handle the app keeps; the recognizer thread owns everything else.
#[derive(Clone)]
pub struct Speech {
    shared: Arc<Mutex<SpeechState>>,
}

impl Speech {
    /// Load the model and start listening on a background thread.
    pub fn start() -> Speech {
        let shared = Arc::new(Mutex::new(SpeechState {
            available: false,
            heard: None,
            partial: None,
            listening: false,
        }));
        let thread_state = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("speech".into())
            .spawn(move || run(thread_state))
            .expect("spawn speech thread");
        Speech { shared }
    }

    /// Take the last finished utterance, if any.
    pub fn poll(&self) -> Option<String> {
        self.shared.lock().unwrap().heard.take()
    }

    /// True once the model is loaded and audio is flowing.
    pub fn available(&self) -> bool {
        self.shared.lock().unwrap().available
    }

    /// Take the interim words of the utterance being spoken, if any.
    pub fn partial(&self) -> Option<String> {
        self.shared.lock().unwrap().partial.take()
    }

    /// True while the pill is in a listening run.
    pub fn listening(&self) -> bool {
        self.shared.lock().unwrap().listening
    }
}

/// Find the model next to the exe (`build.rs` copies it there), falling back
/// to the source tree for `cargo run` layouts where OUT_DIR shuffling differs.
fn model_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ARC_VOSK_MODEL") {
        return Some(PathBuf::from(dir));
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models/vosk-en"));
            // `cargo run` from the source tree: target/<profile>/arc.exe
            candidates.push(dir.join("../../assets/models/vosk-model-small-en-us-0.15"));
        }
    }
    candidates.into_iter().find(|p| p.join("conf").is_dir())
}

/// Is this phrase the wake word?
pub fn is_wake(text: &str) -> bool {
    let fold = text.to_lowercase();
    ["hey arc", "heyarc", "hi arc"].iter().any(|w| fold.contains(w))
}

/// Split a heard phrase into `Some(command)` when it contains the wake word.
/// Bare wake → `Some("")`. Lowercases once so match and slice share a byte
/// range (ASCII variants only, so `to_lowercase` keeps offsets stable).
pub fn wake_payload(text: &str) -> Option<String> {
    let fold = text.to_lowercase();
    let (word, at) = ["hey arc", "heyarc", "hi arc"]
        .iter()
        .find_map(|w| fold.find(w).map(|i| (*w, i)))?;
    let after = &text[at + word.len()..];
    // "hey arc, open chrome" → drop the separator with the phrase.
    Some(
        after
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .trim()
            .to_string(),
    )
}

/// The recognizer thread: WASAPI capture in, Vosk decode out.
fn run(shared: Arc<Mutex<SpeechState>>) {
    // COM on this thread for the capture objects below.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let Some(dir) = model_dir() else {
        log::warn!("speech: no Vosk model found (looked beside the exe and in assets/)");
        return;
    };
    // Vosk's C layer is chatty on stdout (model load, decoding graphs); the
    // app's own log is what we want to read.
    vosk::set_log_level(vosk::LogLevel::Error);
    let Some(model) = vosk::Model::new(dir.to_string_lossy().as_ref()) else {
        log::warn!("speech: could not load model at {}", dir.display());
        return;
    };
    let Some(mut rec) = vosk::Recognizer::new(&model, TARGET_HZ as f32) else {
        log::warn!("speech: could not create recognizer");
        return;
    };
    // A second recognizer constrained to the wake phrase: the small free model
    // mangles "arc" (→ "are", "okay"), but under a grammar it is reliable.
    let Some(mut wake_rec) = vosk::Recognizer::new_with_grammar(
        &model,
        TARGET_HZ as f32,
        &["hey arc [unk]", "hi arc [unk]", "heyark [unk]"],
    ) else {
        log::warn!("speech: could not create wake recognizer");
        return;
    };
    log::info!("speech: vosk ready ({})", dir.display());

    // Test seam: `ARC_VOSK_FILE=some.wav` replays a file through the same
    // decode path at real-time pace, so the whole chain (resample → model →
    // wake match → UI) can be exercised without a microphone.
    let source = match std::env::var_os("ARC_VOSK_FILE") {
        Some(path) => wav_source(PathBuf::from(path)),
        None => capture().ok(),
    };
    let rx = match source {
        Some(rx) => rx,
        None => {
            log::warn!("speech: no audio source");
            return;
        }
    };
    shared.lock().unwrap().available = true;
    // `woke` mirrors the app's listening run; after LISTEN_TAIL of quiet
    // both sides drop the run and the next "hey arc" re-arms.
    let mut woke = false;
    let mut last_said = std::time::Instant::now();
    // Rolling ~1.5 s of recent audio. The full-LM recognizer only decodes
    // while a run is open (idle decode was ~2/3 of the process's CPU); the
    // backlog replays what was said across the wake moment so a continuous
    // "hey arc open the lights" still lands whole.
    let mut backlog: std::collections::VecDeque<(std::time::Instant, Vec<i16>)> =
        std::collections::VecDeque::new();

    loop {
        // 500 ms ceiling: a dead mic should not hang the thread silently.
        let chunk = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Same tail as the UI's LISTEN_TAIL: 6 s without a finished phrase
        // closes the run and re-arms the wake word. Checked on every chunk,
        // not just on timeout — the mic streams silence too, so the timeout
        // never fired and `woke` stayed true after the first wake, which
        // silenced every later "hey arc".
        if woke && last_said.elapsed() > Duration::from_secs(6) {
            woke = false;
            let mut s = shared.lock().unwrap();
            s.listening = false;
            s.partial = None;
        }
        let Some(chunk) = chunk else { continue };
        // Wake from the grammar recognizer's partials so the pill opens while
        // the phrase is still forming; the free recognizer carries the words.
        if !woke {
            backlog.push_back((std::time::Instant::now(), chunk.clone()));
            while backlog.len() > 15 {
                backlog.pop_front();
            }
            // Idle only: feeding it through an open run left its next partial
            // spanning stale audio, so the wake match degraded after each run.
            if wake_rec.accept_waveform(&chunk).is_ok() {
                let partial = wake_rec.partial_result().partial.to_lowercase();
                if is_wake(&partial) {
                    wake_rec.reset();
                    log::info!("speech: wake!");
                    let mut s = shared.lock().unwrap();
                    s.heard = Some("hey arc".to_string());
                    s.listening = true;
                    s.partial = None;
                    drop(s); // release before CPU-heavy recognizer work
                    // The free recognizer is CPU-throttled to the run and only
                    // starts feeding now; the backlog replays what was said
                    // during and just before the wake phrase.
                    rec.reset();
                    for (_, b) in backlog.drain(..) {
                        let _ = rec.accept_waveform(&b);
                    }
                    last_said = std::time::Instant::now();
                    woke = true;
                }
            }
        }
        // CPU: the full-LM recognizer only decodes while a run is open —
        // the app ignores non-wake phrases when the pill is closed anyway.
        if !woke {
            continue;
        }
        let state = rec.accept_waveform(&chunk).ok();
        // Interim words under the visualizer: publish the partial after every
        // chunk, wake phrase stripped, so the pill shows words one by one.
        {
            let p = rec.partial_result().partial;
            let p = match wake_payload(&p) {
                Some(rest) if !rest.is_empty() => rest,
                Some(_) => String::new(),
                None => p.to_string(),
            };
            let mut s = shared.lock().unwrap();
            s.partial = if p.is_empty() { None } else { Some(p) };
        }
        if !matches!(state, Some(vosk::DecodingState::Finalized)) {
            continue;
        }
        let vosk::CompleteResult::Single(r) = rec.result() else {
            continue;
        };
        let text = r.text.trim();
        if text.is_empty() {
            continue;
        }
        // The wake phrase already opened the run; strip it so the app appends
        // the command instead of re-arming on the same words.
        let said = wake_payload(text);
        let text = match &said {
            Some(rest) if woke && rest.is_empty() => continue,
            Some(rest) if !rest.is_empty() => rest.clone(),
            _ => text.to_string(),
        };
        log::info!("speech: heard: {text}");
        last_said = std::time::Instant::now();
        {
            let mut s = shared.lock().unwrap();
            s.heard = Some(text);
            s.partial = None;
        }
    }
}

/// Open the default capture device and stream mono 16 kHz i16 over a channel.
/// Shared-mode WASAPI: Arc reads the mix format and resamples itself, so it
/// never fights other apps for the microphone.
/// Replay a 16-bit PCM WAV into the recognizer at real-time pace. Test seam
/// only — the app never sets `ARC_VOSK_FILE`.
fn wav_source(path: PathBuf) -> Option<mpsc::Receiver<Vec<i16>>> {
    let bytes = std::fs::read(&path).ok()?;
    let mut hz = 0u32;
    let mut ch = 1usize;
    let mut data: &[u8] = &[];
    let mut i = 12; // past "RIFF....WAVE"
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let len = u32::from_le_bytes(bytes[i + 4..i + 8].try_into().ok()?) as usize;
        let body = bytes.get(i + 8..i + 8 + len).unwrap_or_default();
        match id {
            b"fmt " => {
                hz = u32::from_le_bytes(body[4..8].try_into().ok()?);
                ch = u16::from_le_bytes(body[2..4].try_into().ok()?) as usize;
            }
            b"data" => data = body,
            _ => {}
        }
        i += 8 + len + (len & 1);
    }
    if hz == 0 || data.is_empty() {
        log::warn!("speech: {} is not a PCM wav", path.display());
        return None;
    }
    // i16 PCM → mono f32 → 16 kHz, exactly the mic path's conversion.
    let frames: Vec<f32> = data
        .chunks_exact(2 * ch)
        .map(|f| {
            let sum: i32 = f
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]) as i32)
                .sum();
            sum as f32 / ch as f32 / i16::MAX as f32
        })
        .collect();
    let mut phase = 0.0;
    let mut pcm = Vec::new();
    resample(&frames, hz as f64, &mut phase, &mut pcm);

    let (tx, rx) = mpsc::channel::<Vec<i16>>();
    std::thread::spawn(move || {
        for chunk in pcm.chunks(1_600) {
            if tx.send(chunk.to_vec()).is_err() {
                return;
            }
            // 100 ms of audio per 100 ms of wall clock: Vosk's endpointer needs
            // the same silence it would see live.
            std::thread::sleep(Duration::from_millis(100));
        }
        // Feed 2 s of trailing silence so Vosk's endpointer fires and the
        // last utterance is published; then hold the channel open.
        for _ in 0..20 {
            if tx.send(vec![0i16; 1_600]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(3600));
    });
    Some(rx)
}

fn capture() -> windows::core::Result<mpsc::Receiver<Vec<i16>>> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = &*client.GetMixFormat()?;
        let (src_hz, src_ch, is_float) = (fmt.nSamplesPerSec, fmt.nChannels, is_float(fmt));
        // 1 s device buffer; drained every 20 ms, so latency stays invisible.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, fmt, None)?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let (tx, rx) = mpsc::channel::<Vec<i16>>();
        // WASAPI interfaces are not Send; smuggle the raw COM pointers across
        // and rebuild them on the capture thread — same objects, new owner.
        let (client_raw, cap_raw) = (SendPtr(client.into_raw()), SendPtr(cap.into_raw()));
        std::thread::Builder::new()
            .name("speech-capture".into())
            .spawn(move || unsafe {
                pump(
                    IAudioClient::from_raw(client_raw.take()),
                    IAudioCaptureClient::from_raw(cap_raw.take()),
                    src_hz,
                    src_ch,
                    is_float,
                    tx,
                )
            })
            .expect("spawn capture thread");
        Ok(rx)
    }
}

/// Shared-mode mix formats are float32 (WAVE_FORMAT_EXTENSIBLE or IEEE_FLOAT);
/// anything else is treated as 16-bit PCM.
fn is_float(fmt: &WAVEFORMATEX) -> bool {
    fmt.wFormatTag == 3 || (fmt.wFormatTag == 0xFFFE && fmt.wBitsPerSample == 32)
}

/// Drain capture packets, downmix to mono, resample to 16 kHz i16, ship.
fn pump(
    client: IAudioClient,
    cap: IAudioCaptureClient,
    src_hz: u32,
    src_ch: u16,
    is_float: bool,
    tx: mpsc::Sender<Vec<i16>>,
) {
    let ch = src_ch.max(1) as usize;
    // Position within the source stream, in source samples (fractional).
    let mut phase = 0.0f64;
    let mut mono: Vec<f32> = Vec::new();
    let mut out: Vec<i16> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(20));
        loop {
            let packet = match unsafe { cap.GetNextPacketSize() } {
                Ok(n) => n,
                Err(_) => return,
            };
            if packet == 0 {
                break;
            }
            let mut data = std::ptr::null_mut::<u8>();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe {
                if cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None).is_err() {
                    break;
                }
                // AUDCLNT_BUFFERFLAGS_SILENT: the packet is all zeros — skip it.
                if flags & 0x1 == 0 && !data.is_null() {
                    mono.clear();
                    let samples = frames as usize * ch;
                    if is_float {
                        let s = std::slice::from_raw_parts(data as *const f32, samples);
                        for f in 0..frames as usize {
                            mono.push(s[f * ch..(f + 1) * ch].iter().sum::<f32>() / ch as f32);
                        }
                    } else {
                        let s = std::slice::from_raw_parts(data as *const i16, samples);
                        for f in 0..frames as usize {
                            let sum: i32 = s[f * ch..(f + 1) * ch].iter().map(|&x| x as i32).sum();
                            mono.push(sum as f32 / ch as f32 / i16::MAX as f32);
                        }
                    }
                    resample(&mono, src_hz as f64, &mut phase, &mut out);
                    // ~100 ms chunks keep channel traffic trivial.
                    if out.len() >= 1_600 && tx.send(std::mem::take(&mut out)).is_err() {
                        return; // recognizer gone; nothing left to feed
                    }
                }
                let _ = cap.ReleaseBuffer(frames);
            }
        }
    }
}

/// Nearest-neighbour decimation with a fractional phase: cheap, and plenty for
/// speech — Vosk's own tooling does the same style of downmix.
fn resample(mono: &[f32], src_hz: f64, phase: &mut f64, out: &mut Vec<i16>) {
    let step = src_hz / TARGET_HZ as f64;
    while *phase < mono.len() as f64 {
        let s = mono[*phase as usize].clamp(-1.0, 1.0);
        out.push((s * i16::MAX as f32) as i16);
        *phase += step;
    }
    *phase -= mono.len() as f64;
}

#[cfg(test)]
mod tests {
    use super::{is_wake, wake_payload};

    #[test]
    fn wake_payload_cuts_only_the_phrase_and_keeps_the_command() {
        assert_eq!(wake_payload("hey arc"), Some(String::new()));
        assert_eq!(
            wake_payload("Hey Arc, open the office lights"),
            Some("open the office lights".to_string())
        );
        assert_eq!(wake_payload("okay hey arc play lofi"), Some("play lofi".into()));
        assert_eq!(wake_payload("hey mark open the door"), None);
        assert_eq!(wake_payload("open the lights"), None);
    }

    #[test]
    fn wake_matches_the_phrase_not_the_noise() {
        assert!(is_wake("hey arc"));
        assert!(is_wake("Hey Arc, open chrome"));
        assert!(is_wake("HEYARC"));
        assert!(is_wake("hi arc"));
        assert!(!is_wake("hey mark"));
        assert!(!is_wake("arc"));
        assert!(!is_wake(""));
    }

    #[test]
    fn resample_lands_on_the_right_sample_count() {
        let mut out = Vec::new();
        let mut phase = 0.0;
        // 48 kHz → 16 kHz: exactly a third of the frames.
        super::resample(&vec![0.5; 4_800], 48_000.0, &mut phase, &mut out);
        assert_eq!(out.len(), 1_600);
        assert!(phase < 1.0);
    }
}
