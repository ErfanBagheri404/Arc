//! Offline speech to text: WASAPI capture → 16 kHz mono WAV → whisper.cpp.
//!
//! Everything is local: the default capture endpoint is opened in shared mode
//! (no exclusive lock on the mic, no permission prompt), the samples are mixed
//! down and resampled in this file. The first clip spawns a resident
//! `whisper-server.exe` beside the configured `whisper-cli.exe`; only a missing
//! or wedged server falls back to the CLI reading a WAV from disk. No network,
//! no cloud, no new crates — the WASAPI bindings already come in through
//! `windows`, exactly like the rest of `platform/`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::Interface as _;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, AudioClientProperties, IAudioCaptureClient, IAudioClient, IAudioClient2,
    IAudioClient3, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMOPTIONS_RAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::Sleep;

/// Second press of the talk hotkey cuts the recording short. The auto-stop on
/// silence is the normal path; this is the escape hatch for a noisy room.
static STOP: AtomicBool = AtomicBool::new(false);

pub fn request_stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// A clip is at most this long; the model is fast enough that a stuck key must
/// not hold the worker thread for a minute.
const MAX_SECS: f32 = 15.0;
/// Voice activity gate: the pill opens on the hotkey, so the first sound may be
/// a beat late. Wait this long for speech before giving up.
const LEAD_IN_SECS: f32 = 5.0;
/// Speech ends after this much quiet. 0.7 s still covers the gap between words
/// in a normal phrase, and it is dead air the user sits through on every
/// command — 1.2 s read as lag.
const TAIL_SECS: f32 = 0.7;
/// How long "hey arc" stays armed waiting for the command that follows it.
const ARM_SECS: std::time::Duration = std::time::Duration::from_secs(10);
/// A pause this long after speech is a candidate spot to look for the wake
/// word: probing mid-word would starve the raw capture stream, and silence
/// costs nothing to spend on a transcription.
const WAKE_PAUSE_SECS: f32 = 0.25;
/// Shortest clip worth probing: "hey arc" is about half a second.
const WAKE_MIN_SPEECH_SECS: f32 = 0.3;
/// Probe at most this often, so a long sentence cannot queue up requests.
const WAKE_PROBE_EVERY_SECS: f32 = 0.6;

/// Called once per burst, on the capture thread, at the first frame above the
/// gate. The app uses it to show "Listening…" instead of the ~2 s of silence
/// that whisper spends on the clip.
static SPEECH_HOOK: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// Whether this capture is one the user started, and is therefore worth a
/// "Listening…" flash. Set per call by `listen_with`.
static HUD_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Called with the running transcript of the burst, every few hundred
/// milliseconds, so the pill types the words out as they are spoken instead of
/// dropping the whole sentence at the end.
static PARTIAL_HOOK: std::sync::Mutex<Option<Box<dyn Fn(&str) + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// How often the partial transcript is refreshed. Every probe is a whisper
/// round trip, so this is the pill's typing cadence and the GPU's load.
const PARTIAL_EVERY_SECS: f32 = 0.7;

/// Armed while a command is in flight (thinking or executing): every
/// transcription the wake listener produces is then offered to the cancel
/// hook, so "never mind" lands mid-run even when the main loop is blocked
/// on whisper or on running effects.
static CANCEL_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called with text heard while armed; the app decides what counts as a
/// cancel (the mic also hears the assistant's own voice and the room).
static CANCEL_HOOK: std::sync::Mutex<Option<Box<dyn Fn(&str) + Send + Sync>>> =
    std::sync::Mutex::new(None);

pub fn set_cancel_armed(on: bool) {
    CANCEL_ARMED.store(on, std::sync::atomic::Ordering::SeqCst);
}

pub fn set_cancel_hook(f: impl Fn(&str) + Send + Sync + 'static) {
    // `unwrap_or_else(into_inner)`: a panicking hook poisons the lock, and
    // cancel must keep working after that — it is the recovery path.
    let mut slot = CANCEL_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(Box::new(f));
}

/// Offer `text` to the cancel hook if armed. Never panics on a poisoned lock.
fn fire_cancel(text: &str) {
    let slot = CANCEL_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = slot.as_ref() {
        f(text);
    }
}

/// Where the capture thread hands a snapshot for transcription. Capacity one:
/// whisper takes longer than the refresh interval, and a queue of stale
/// snapshots would type the same words over and over.
static PARTIAL_TX: std::sync::Mutex<Option<std::sync::mpsc::SyncSender<Vec<f32>>>> =
    std::sync::Mutex::new(None);

pub fn set_partial_hook(f: impl Fn(&str) + Send + Sync + 'static) {
    if let Ok(mut slot) = PARTIAL_HOOK.lock() {
        *slot = Some(Box::new(f));
    }
    // Its own thread: transcribing on the capture thread would stall the
    // reads for half a second at a time and drop the words being typed.
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<f32>>(1);
    std::thread::spawn(move || {
        while let Ok(clip) = rx.recv() {
            // Skip the backlog: only the newest snapshot matters.
            let newest = rx.try_iter().last().unwrap_or(clip);
            if let Some(text) = transcribe_pcm(&newest) {
                fire_partial(&text);
            }
        }
    });
    if let Ok(mut slot) = PARTIAL_TX.lock() {
        *slot = Some(tx);
    }
}

fn fire_partial(text: &str) {
    if let Ok(slot) = PARTIAL_HOOK.lock() {
        if let Some(f) = slot.as_ref() {
            f(text);
        }
    }
}

pub fn set_speech_hook(f: impl Fn() + Send + Sync + 'static) {
    if let Ok(mut slot) = SPEECH_HOOK.lock() {
        *slot = Some(Box::new(f));
    }
}

/// Tell the app the mic is live. Called on speech onset and when the wake word
/// lands, so the pill answers a tap instead of sitting silent for the second
/// and a half whisper needs.
fn fire_hook() {
    if let Ok(slot) = SPEECH_HOOK.lock() {
        if let Some(f) = slot.as_ref() {
            f();
        }
    }
}

/// Record one utterance and transcribe it. `None` when there is no runtime, no
/// model, no microphone, no speech, or the model returns nothing usable.
pub fn listen() -> Option<String> {
    listen_with(true, false)
}

/// `hud = false` for the always-on sniff that only looks for the wake word: it
/// runs on every noise in the room, so flashing "Listening…" there would fire
/// at the TV. The captured command and the hotkey both pass `true`.
///
/// `probe` asks the capture loop to look for the wake word mid-burst, at the
/// first pause. That is what makes "hey arc" answer in about a second and keeps
/// the same clip running, so the command spoken right after it is recorded too.
fn listen_with(hud: bool, probe: bool) -> Option<String> {
    HUD_ON.store(hud, Ordering::Relaxed);
    STOP.store(false, Ordering::Relaxed);
    let pcm = capture(probe);
    transcribe_pcm(&pcm?)
}

/// "Hey arc" as whisper actually spells it: the model writes "arc", "ark" or
/// "hark" depending on the accent, and the greeting half is optional because
/// the tail of a sentence often swallows it.
fn wake_split(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    // Two tiers: the spellings that only exist as this word may stand alone,
    // the ones that are also ordinary English ("mark", "art") need the
    // greeting in front, or the TV arms the mic by itself.
    let greeting_before =
        |i: usize| i > 0 && matches!(words[i - 1].as_str(), "hey" | "hi" | "ok" | "okay" | "a");
    let idx = words
        .iter()
        .enumerate()
        .position(|(i, w)| match w.as_str() {
            "arc" | "arcs" | "ark" | "arks" => true,
            // "are" is whisper's favourite spelling of a slurred "arc" after a
            // greeting; alone it is far too common to arm the mic.
            "hark" | "art" | "arts" | "arch" | "arkh" | "arck" | "marc" | "mark" | "are" => {
                greeting_before(i)
            }
            _ => false,
        })?;
    let greeting = greeting_before(idx);
    // A bare "arc" is only a wake word when it opens the phrase: "the arc of
    // history" must not arm the mic.
    if !greeting && idx > 0 {
        return None;
    }
    // "hey arc arc play x" / "hey arc hey play x": the model echoes the wake
    // word while the user restarts, so drop further wake words out front.
    let rest = words[idx + 1..]
        .iter()
        .skip_while(|w| {
            matches!(
                w.as_str(),
                "arc"
                    | "arcs"
                    | "ark"
                    | "arks"
                    | "hark"
                    | "art"
                    | "arts"
                    | "arch"
                    | "arkh"
                    | "arck"
                    | "marc"
                    | "mark"
                    | "are"
                    | "hey"
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    Some(rest.join(" "))
}

/// Always-on wake listener. Blocks the calling thread forever: each spoken
/// burst is transcribed (the same `listen()` path the hotkey uses), and once
/// "hey arc" is heard the rest of that burst — or, when the speaker paused
/// after the wake word, the next one — is handed to `on_command`.
pub fn spawn_wake<F>(on_command: F)
where
    F: Fn(String) + Send + 'static,
{
    std::thread::spawn(move || {
        let mut armed = None::<std::time::Instant>;
        loop {
            log::info!("stt: listening (armed={})", armed.is_some());
            let started = std::time::Instant::now();
            let heard = listen_with(armed.is_some(), true);
            log::info!(
                "stt: burst done in {} ms -> {:?}",
                started.elapsed().as_millis(),
                heard
            );
            let Some(text) = heard else {
                // Silence or a failed capture: keep the arm if it is still warm.
                if armed.is_some_and(|t| t.elapsed() > ARM_SECS) {
                    armed = None;
                }
                // A dead endpoint (mic unplugged, device switch) fails instantly,
                // and without a breather this loop logs a warning a thousand
                // times a second and pins a core until the device comes back.
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            };
            // A run in flight hears every burst, not just wake-gated ones:
            // this is how "never mind" lands while the main loop is blocked
            // on whisper or on running effects.
            if CANCEL_ARMED.load(std::sync::atomic::Ordering::SeqCst) {
                fire_cancel(&text);
            }
            if let Some(rest) = wake_split(&text) {
                armed = Some(std::time::Instant::now());
                if rest.is_empty() {
                    log::info!("wake: armed");
                    // The pill answers the wake word right away; the command
                    // itself is another second of capture plus whisper away.
                    fire_hook();
                    continue;
                }
                log::info!("wake: {rest}");
                on_command(rest);
                armed = None;
            } else if armed.take().is_some() {
                log::info!("wake command: {text}");
                on_command(text);
            }
        }
    });
}

/// `whisper-cli.exe` next to the models, overridable for machines that keep
/// them elsewhere. Both files must exist: a missing model is not an error worth
/// a window, it is the same silent "unavailable" the VLM path has.
fn runtime_paths() -> Option<(PathBuf, PathBuf)> {
    let cli = std::env::var_os("ARC_WHISPER_CLI")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"E:\models\whisper-bin\Release\whisper-cli.exe"));
    let model = std::env::var_os("ARC_WHISPER_MODEL")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"E:\models\whisper-models\ggml-large-v3-turbo-q5_0.bin"));
    if !cli.exists() || !model.exists() {
        log::warn!(
            "stt: runtime or model missing ({} / {})",
            cli.display(),
            model.display()
        );
        return None;
    }
    Some((cli, model))
}

/// Open the default capture endpoint and record until the speaker stops.
/// Returns 16 kHz mono f32 samples, or `None` when nothing was said.
fn capture(probe: bool) -> Option<Vec<f32>> {
    // A worker thread, so there is no apartment to adopt; RPC_E_CHANGED_MODE
    // means another COM apartment already owns this thread and is fine to use.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let raw = unsafe { capture_inner(probe) };
    if std::env::var_os("ARC_STT_TRACE").is_some() {
        log::info!("stt trace: inner returned");
    }
    unsafe { CoUninitialize() };
    if std::env::var_os("ARC_STT_TRACE").is_some() {
        log::info!("stt trace: uninitialized");
    }
    match raw {
        Ok(samples) => Some(samples),
        Err(err) => {
            log::warn!("stt: capture failed: {err}");
            None
        }
    }
}

unsafe fn capture_inner(probe: bool) -> windows::core::Result<Vec<f32>> {
    // The raw HRESULTs do not say which call handed them back, and "The handle
    // is invalid" from five different call sites reads the same in the log.
    let mut stage = "enumerate";
    let raw = unsafe { capture_stages(probe, &mut stage) };
    if let Err(err) = raw {
        log::warn!("stt: capture failed at {stage}: {err}");
        return Err(err);
    }
    raw
}

unsafe fn capture_stages(probe: bool, stage: &mut &'static str) -> windows::core::Result<Vec<f32>> {
    let trace = std::env::var_os("ARC_STT_TRACE").is_some();
    if trace {
        log::info!("stt trace: enter probe={probe}");
    }
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    if trace {
        log::info!("stt trace: enumerator");
    }
    *stage = "endpoint";
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)? };
    if std::env::var("ARC_STT_DEBUG").is_ok() {
        // Which endpoint the loop actually opened, by id: the registry name
        // behind this id is the only way to catch a loopback/Stereo Mix device
        // being the default, which hears the speakers and never the user.
        if let Ok(id) = unsafe { device.GetId() } {
            log::info!(
                "stt: device {}",
                unsafe { id.to_string() }.unwrap_or_default()
            );
        }
    }
    if trace {
        log::info!("stt trace: endpoint");
    }
    *stage = "activate";
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
    if trace {
        log::info!("stt trace: activated");
    }
    // `ARC_STT_DEBUG=1` turns the gates off and logs levels: the fastest way
    // to tell a dead mic, a muted mic and a quiet room apart.
    let debug = std::env::var_os("ARC_STT_DEBUG").is_some();
    if debug {
        // A muted endpoint returns perfect zeros, which looks exactly like a
        // dead capture path. Say which one it is.
        if let Ok(vol) = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) } {
            log::info!(
                "stt: endpoint mute={:?} volume={:?}",
                unsafe { vol.GetMute() },
                unsafe { vol.GetMasterVolumeLevelScalar() }
            );
            // Debug runs unmute the endpoint: a muted mic records perfect
            // zeros, and chasing that as a bug costs more than the click.
            if unsafe { vol.GetMute() }
                .map(|m| m.as_bool())
                .unwrap_or(false)
            {
                unsafe {
                    let _ = vol.SetMute(false, std::ptr::null());
                }
                log::info!("stt: unmuted the endpoint for this run");
            }
        }
    }
    *stage = "mixformat";
    let format = unsafe { client.GetMixFormat()? };
    if trace {
        log::info!("stt trace: mixformat");
    }
    // Shared-mode RAW skips the endpoint's APO chain. Realtek's Nahimic APO
    // hands every app a stream of zeros on some laptops, which from inside the
    // process looks exactly like a dead mic (shared mode here peaks at 0.0004).
    // Raw is also what whisper wants: no AGC, no noise suppression mangling the
    // words. It does arrive with the driver's gain baked in, so the clip is
    // normalised below instead of being fed to the model at peak 4.2.
    // Ask AudioSes for a RAW shared stream without IAudioClient3's
    // InitializeSharedAudioStream: that entry point intermittently wedges
    // inside AudioSes on this Intel+Nahimic endpoint, taking the audio engine
    // lock with it so even the audio worker's volume polling blocks. The v2
    // client properties are the supported contract for RAW shared mode: set
    // them, then initialize through the v1 path with a normal 1 s buffer.
    *stage = "initialize";
    let mut raw = false;
    unsafe {
        if let Ok(c2) = client.cast::<IAudioClient2>() {
            let props = AudioClientProperties {
                cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                Options: AUDCLNT_STREAMOPTIONS_RAW,
                ..Default::default()
            };
            let r = c2.SetClientProperties(&props);
            if trace {
                log::info!("stt trace: raw props {r:?}");
            }
            if r.is_ok() {
                raw = true;
            }
        }
        if let Err(err) =
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None)
        {
            if raw {
                // Drop the RAW request and retry as an ordinary shared stream.
                if let Ok(c2) = client.cast::<IAudioClient2>() {
                    let _ = c2.SetClientProperties(&AudioClientProperties {
                        cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                        ..Default::default()
                    });
                }
                if trace {
                    log::info!("stt trace: raw init failed {err:?}, retrying shared");
                }
                raw = false;
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None)?;
            } else {
                return Err(err);
            }
        }
        if trace {
            log::info!("stt trace: raw init ok raw={raw}");
        }
    }
    if debug {
        log::info!("stt: raw stream={raw}");
    }
    *stage = "service";
    let capture: IAudioCaptureClient = unsafe { client.GetService()? };
    if trace {
        log::info!("stt trace: service");
    }
    let rate = unsafe { (*format).nSamplesPerSec };
    let channels = unsafe { (*format).nChannels } as usize;
    let bits = unsafe { (*format).wBitsPerSample };
    if debug {
        let tag = unsafe { (*format).wFormatTag };
        log::info!("stt: format tag={tag} bits={bits} ch={channels} rate={rate}");
    }
    // Shared-mode mix format is float32 on every Windows endpoint in practice;
    // 16-bit is the only other thing the mixer offers, so anything else bails
    // rather than silently transcribing noise.
    if bits != 32 && bits != 16 {
        log::warn!("stt: unsupported mix format {bits} bits");
        return Ok(Vec::new());
    }

    ensure_wake_probe();
    *stage = "start";
    if trace {
        log::info!("stt trace: starting");
    }
    unsafe { client.Start()? };
    if trace {
        log::info!("stt trace: started");
    }
    let mut mono: Vec<f32> = Vec::with_capacity(rate as usize * 8);
    let mut spoken = 0.0_f32; // seconds of speech so far
    let mut quiet = 0.0_f32; // trailing silence
    let mut heard = false;
    let mut elapsed = 0.0_f32;
    // Wake sniffing state. A probe runs only inside the pause right after
    // speech; once the wake word lands the same burst keeps recording, so the
    // command spoken straight after it lands in this clip instead of needing a
    // second capture round trip.
    let mut woke = false;
    // Gates ride the room's median level instead of a fixed 0.012 or a
    // drifting floor: this mic idles at rms 0.012–0.025, and a floor that only
    // tracks sub-gate audio parks the gate right on the room tone, which then
    // reads as speech forever — whisper transcribes the noise and invents
    // words. The median ignores the speech bursts themselves, so the gate sits
    // above the room whatever the room does.
    // `ARC_STT_GATE` scales the median gate for testing with quiet playback;
    // unset it is 2.5, tuned so this hot mic's room tone (rms ~0.03) sits
    // below the gate.
    let scale: f32 = std::env::var("ARC_STT_GATE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2.5);
    let mut median_age = 0.0_f32;
    let mut after_wake = 0.0_f32;
    let mut wake_at = 0.0_f32;
    let mut last_probe = -WAKE_PROBE_EVERY_SECS;
    let mut last_partial = -PARTIAL_EVERY_SECS;
    let mut ticks = 0u32;
    let mut probes = 0u32;

    while elapsed < MAX_SECS {
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        Sleep(10);
        ticks += 1;
        if trace && ticks % 20 == 0 {
            log::info!("stt trace: tick {ticks} elapsed={elapsed:.2} heard={heard} woke={woke}");
        }
        loop {
            *stage = "packetsize";
            let pending = unsafe { capture.GetNextPacketSize()? };
            if pending == 0 {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            // Device position and QPC are not needed: the loop tracks its own
            // seconds from the frame count, which is what the gates are on.
            unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
            let n = frames as usize;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if !silent && !data.is_null() {
                mono.extend(to_mono(data, n, channels, bits));
            } else {
                mono.extend(std::iter::repeat(0.0).take(n));
            }
            unsafe { capture.ReleaseBuffer(frames)? };

            let seconds = n as f32 / rate as f32;
            let rms = rms_of(&mono[mono.len().saturating_sub(n)..]);
            LEVELS.lock().unwrap().push_back(rms.to_bits());
            median_age += seconds;
            if median_age >= 0.25 {
                median_age = 0.0;
                let mut v: Vec<f32> = LEVELS
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|b| f32::from_bits(*b))
                    .collect();
                v.sort_by(|a, b| a.total_cmp(b));
                FLOOR.store((v[v.len() / 2] * scale).to_bits(), Ordering::Relaxed);
            }
            let floor = match f32::from_bits(FLOOR.load(Ordering::Relaxed)) {
                0.0 => 0.004,
                f => f,
            };
            let gate = floor.max(0.006);
            elapsed += seconds;
            if debug {
                log::info!("stt: t={elapsed:.2}s rms={rms:.4} gate={gate:.4}");
            }
            if rms > gate {
                if !heard && HUD_ON.load(Ordering::Relaxed) {
                    // Speech just started: the app flashes "Listening…" now,
                    // ~2 s before whisper has anything to show. The wake loop
                    // spends that gap transcribing, and silence reads as a hang.
                    fire_hook();
                }
                heard = true;
                quiet = 0.0;
                spoken += seconds;
                if woke {
                    after_wake += seconds;
                }
            } else if heard {
                quiet += seconds;
            }
            if heard {
                // A pause right after the wake word is the user gathering the
                // command, not the end of the turn: hold the mic until they
                // speak (or the arm expires) so nothing is cut off.
                if quiet >= TAIL_SECS && (!woke || after_wake > 0.0) {
                    break;
                }
                if woke && elapsed - wake_at >= ARM_SECS.as_secs_f32() {
                    break;
                }
                // A command is a short phrase: holding the mic for the whole
                // arm while the room is loud (music playing) delayed the reply
                // by ten seconds for no extra words.
                if woke && after_wake >= 3.0 {
                    break;
                }
                // Live words: the pill types the sentence while it is still
                // being spoken. Only for a turn the user started — the
                // always-on sniff would type the TV.
                if HUD_ON.load(Ordering::Relaxed) && elapsed - last_partial >= PARTIAL_EVERY_SECS {
                    last_partial = elapsed;
                    let clip = probe_clip(&mono, rate);
                    // Hand it off, never transcribe here: the capture thread
                    // must keep draining the endpoint or audio is lost.
                    if let Some(tx) = PARTIAL_TX.lock().ok().and_then(|g| g.clone()) {
                        let _ = tx.try_send(clip);
                    }
                }
                if probe
                    && !woke
                    && quiet >= WAKE_PAUSE_SECS
                    && spoken >= WAKE_MIN_SPEECH_SECS
                    && elapsed - last_probe >= WAKE_PROBE_EVERY_SECS
                {
                    last_probe = elapsed;
                    if trace {
                        log::info!("stt trace: send probe at {elapsed:.2}s");
                    }
                    // `probe_clip` only reads a snapshot; the whisper round
                    // trip happens on the probe thread so the endpoint keeps
                    // being drained while it runs.
                    if let Some(tx) = WAKE_PROBE_TX.lock().ok().and_then(|g| g.clone()) {
                        let _ = tx.try_send(probe_clip(&mono, rate));
                    }
                }
                if !woke && WAKE_HIT.swap(false, Ordering::Relaxed) {
                    woke = true;
                    wake_at = elapsed;
                    // The user is now talking to us: from here the rest of the
                    // burst shows in the pill.
                    HUD_ON.store(true, Ordering::Relaxed);
                    log::info!("wake: heard mid-burst at {elapsed:.2}s");
                    fire_hook();
                }
            } else if debug && elapsed >= 5.0 {
                break;
            } else if !debug && elapsed >= LEAD_IN_SECS {
                // Nothing but room tone: stay silent instead of feeding the
                // model a clip it would hallucinate words onto.
                if trace {
                    log::info!("stt trace: leadin stop");
                }
                unsafe {
                    let _ = client.Stop();
                }
                if trace {
                    log::info!("stt trace: leadin stopped");
                }
                return Ok(Vec::new());
            }
        }
        if heard && quiet >= TAIL_SECS && (!woke || after_wake > 0.0) {
            break;
        }
    }
    if trace {
        log::info!("stt trace: end stop");
    }
    unsafe {
        let _ = client.Stop();
    }
    if trace {
        log::info!("stt trace: end stopped");
    }
    if debug {
        let peak = mono.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
        log::info!(
            "stt: captured {} samples @ {rate} Hz, peak {peak:.4}",
            mono.len()
        );
    }
    if !heard || spoken < 0.15 {
        return Ok(Vec::new());
    }
    // Speech lands wherever the driver's gain puts it. A hot device goes past
    // 1.0 and clips ("Ah" instead of "hey arc"); a quiet one sits at 0.05 and
    // whisper invents "Thank you" over it. f32 has the headroom for both, so
    // scale to the top of the range — except room tone, which stays quiet or
    // the gate below loses its floor.
    let peak = mono.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
    if peak > 0.02 {
        let gain = 0.9 / peak;
        mono.iter_mut().for_each(|s| *s *= gain);
    }
    Ok(resample(&mono, rate, 16_000))
}

/// Interleaved device frames → mono in [-1, 1]. Shared by the capture loop and
/// the tests: the byte layout is the part worth verifying without a mic.
///
/// # Safety
///
/// `data` must point at `frames * channels` samples of `bits` bits each.
unsafe fn to_mono(data: *const u8, frames: usize, channels: usize, bits: u16) -> Vec<f32> {
    let block = if bits == 32 { 4 } else { 2 };
    (0..frames)
        .map(|f| {
            let mut acc = 0.0_f32;
            for c in 0..channels {
                let off = (f * channels + c) * block;
                acc += if bits == 32 {
                    *(data.add(off) as *const f32)
                } else {
                    (*(data.add(off) as *const i16)) as f32 / 32768.0
                };
            }
            acc / channels as f32
        })
        .collect()
}

/// Wake probes run on their own thread: `heard_wake` is a whisper round trip,
/// and doing it on the capture thread stops the reads long enough for the
/// shared-mode endpoint to overflow and go silent until the app restarts.
static WAKE_PROBE_TX: std::sync::Mutex<Option<std::sync::mpsc::SyncSender<Vec<f32>>>> =
    std::sync::Mutex::new(None);
static WAKE_PROBE_RUNNING: std::sync::Once = std::sync::Once::new();
static WAKE_HIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ensure_wake_probe() {
    WAKE_PROBE_RUNNING.call_once(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<f32>>(1);
        std::thread::spawn(move || {
            while let Ok(clip) = rx.recv() {
                // Skip the backlog: the newest snapshot is the one the user is
                // still speaking into.
                let newest = rx.try_iter().last().unwrap_or(clip);
                if heard_wake(&newest, 16_000) {
                    WAKE_HIT.store(true, Ordering::Relaxed);
                }
            }
        });
        if let Ok(mut slot) = WAKE_PROBE_TX.lock() {
            *slot = Some(tx);
        }
    });
}

/// Room tone tracker, deliberately spanning bursts. It used to live inside a
/// single record() call, so a short burst threw its 4 s window away before the
/// median could form: the gate stuck at 0.006, room tone read as speech, and
/// the mic transcribed noise forever instead of hearing the wake word.
static LEVELS: std::sync::Mutex<std::collections::VecDeque<u32>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
/// Median of LEVELS times `scale`, in bits; 0 means "not measured yet".
static FLOOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn rms_of(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

/// Box-filtered decimation when the ratio is whole (48k → 16k, the common
/// mixer rate), linear interpolation otherwise. Whisper's front end is 16 kHz
/// mono; anything fancier buys nothing it can hear.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    if from % to == 0 {
        let factor = (from / to) as usize;
        return input
            .chunks_exact(factor)
            .map(|c| c.iter().sum::<f32>() / factor as f32)
            .collect();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            let x = i as f64 * ratio;
            let i0 = x.floor() as usize;
            let frac = (x - i0 as f64) as f32;
            let a = input[i0.min(input.len() - 1)];
            let b = input[(i0 + 1).min(input.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// 44-byte RIFF header, 16-bit mono PCM. The server takes it in memory; the
/// CLI fallback drops the same bytes in a file.
fn wav_bytes(pcm: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Does this clip open with the wake word? Same split the finished transcript
/// goes through, so the probe and the real turn cannot disagree.
/// The newest six seconds, resampled to what whisper wants. One definition, so
/// the wake probe and the live transcript never disagree about the window.
fn probe_clip(pcm: &[f32], rate: u32) -> Vec<f32> {
    let span = (rate as usize * 6).min(pcm.len());
    resample(&pcm[pcm.len() - span..], rate, 16_000)
}

fn heard_wake(pcm: &[f32], rate: u32) -> bool {
    // The newest three seconds, not the first three: a burst opens whenever the
    // room crosses the gate, so the TV or a cough owns the head and the wake
    // word lands seconds later. Probing the head meant "hey arc" spoken over any
    // background noise was never looked at.
    // Six seconds, not three: "hey arc, open youtube" is one breath, and the
    // probe only runs at a pause — by then a 3 s window has already scrolled
    // past the wake word.
    if pcm.is_empty() {
        return false;
    }
    let clip = probe_clip(pcm, rate);
    if std::env::var("ARC_STT_DEBUG").is_ok() {
        // The exact audio the probe judged, for when the verdict looks wrong.
        let path = std::env::temp_dir().join("arc-probe-last.wav");
        let _ = std::fs::write(path, wav_bytes(&clip, 16_000));
    }
    let heard = transcribe_pcm(&clip);
    if std::env::var("ARC_STT_DEBUG").is_ok() {
        // The only way to see what the probe actually heard: without it a
        // missed wake word is indistinguishable from a dead mic.
        log::info!("stt: probe {:?}", heard);
    }
    heard.is_some_and(|t| wake_split(&t).is_some())
}

/// One resident `whisper-server.exe`, loaded on first use. Every fresh
/// `whisper-cli.exe` pays ~2.4 s of GPU init and a 574 MB model map before it
/// can answer anything, which is exactly the dead air between "hey arc" and
/// the pill; the server pays that once and then answers in ~0.3 s.
struct Server {
    port: u16,
    // Held for its lifetime: the job object below is what cleans up after a
    // crash, this is the graceful path.
    child: std::process::Child,
}

static SERVER: std::sync::Mutex<Option<Server>> = std::sync::Mutex::new(None);

fn server() -> Option<u16> {
    let mut slot = SERVER.lock().ok()?;
    if let Some(s) = slot.as_mut() {
        if s.child.try_wait().ok().flatten().is_none() {
            return Some(s.port);
        }
        log::warn!("stt: whisper-server exited, starting another");
        *slot = None;
    }
    let (cli, model) = runtime_paths()?;
    let exe = cli.with_file_name("whisper-server.exe");
    if !exe.exists() {
        log::warn!("stt: no {} next to whisper-cli.exe", exe.display());
        return None;
    }
    // Bind-and-drop for a free port: the server wants a number, not a socket.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .ok()?
        .local_addr()
        .ok()?
        .port();
    let mut cmd = std::process::Command::new(&exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd
        .arg("-m")
        .arg(model)
        .args(["--host", "127.0.0.1", "--port"])
        .arg(port.to_string())
        .args(["-t", "4"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    adopt_children(&child);
    // Cold start is a couple of seconds; a request sent before the listener is
    // up just fails, so wait for the port instead of retrying blind.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            log::info!("stt: whisper-server on :{port}");
            *slot = Some(Server { port, child });
            return Some(port);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    log::warn!("stt: whisper-server never opened port {port}");
    None
}

/// Children must not outlive Arc: a 3 GB GPU resident left behind holds the
/// model file and the VRAM until reboot. A kill-on-close job is the only
/// cleanup that survives `panic = "abort"`, and it costs one call.
fn adopt_children(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let job = HANDLE(*JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, windows::core::PCWSTR::null()) else {
            return 0;
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::addr_of!(info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        // No self-assignment: Arc must stay OUT of the job, or every app it
        // launches (Spotify, browser, ...) inherits kill-on-close and dies with
        // us. The whisper child is assigned by hand below, which is all the
        // cleanup this needs.
        job.0 as usize
    }) as *mut _);
    if !job.is_invalid() {
        // The child was spawned before the job existed, so add it by hand.
        let raw = child.as_raw_handle() as *mut _;
        unsafe {
            let _ = AssignProcessToJobObject(job, HANDLE(raw));
        }
    }
}

/// POST the clip to the resident server. Hand-rolled multipart over a loopback
/// socket: one file part, one field, and a crate for that would cost more than
/// the twenty lines it saves.
/// `None` when the server could not be reached (the caller falls back to the
/// CLI); `Some(None)` when it answered but heard nothing worth acting on.
fn post_wav(port: u16, wav: &[u8]) -> Option<Option<String>> {
    use std::io::{Read as _, Write as _};
    const B: &str = "arcboundary";
    let mut body = Vec::with_capacity(wav.len() + 256);
    body.extend_from_slice(
        format!(
            "\r\n--{B}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"arc.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(
        format!(
            "\r\n--{B}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nen\r\n--{B}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n--{B}--\r\n"
        )
        .as_bytes(),
    );
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    sock.set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .ok()?;
    sock.set_write_timeout(Some(std::time::Duration::from_secs(10)))
        .ok()?;
    let head = format!(
        "POST /inference HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: multipart/form-data; boundary={B}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).ok()?;
    sock.write_all(&body).ok()?;
    let mut resp = Vec::new();
    let _ = sock.read_to_end(&mut resp);
    let split = resp.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&resp[..split]).to_ascii_lowercase();
    let body = &resp[split + 4..];
    let payload = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&payload) else {
        log::warn!(
            "stt: reply {:.160} (clip {} bytes)",
            String::from_utf8_lossy(&payload),
            wav.len()
        );
        return None;
    };
    Some(accept(json.get("text")?.as_str()?))
}

/// Undo `Transfer-Encoding: chunked`. The server answers like this whenever it
/// cannot size the body up front, and the framing is not JSON.
fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = b.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&b[..pos])
            .ok()
            .and_then(|s| s.split(';').next())
            .and_then(|s| usize::from_str_radix(s.trim(), 16).ok());
        let (Some(n), true) = (size, pos + 2 <= b.len()) else {
            break;
        };
        let start = pos + 2;
        if n == 0 || start + n > b.len() {
            break;
        }
        out.extend_from_slice(&b[start..start + n]);
        b = &b[(start + n + 2).min(b.len())..];
    }
    out
}

/// Transcribe a 16 kHz mono clip. The resident server is the fast path; the
/// one-shot CLI stays as the fallback for a missing server binary or a wedged
/// process, so a bad morning for the server is still a working microphone.
fn transcribe_pcm(pcm: &[f32]) -> Option<String> {
    // Below ~0.2 s there is nothing to hear, and whisper answers a header-only
    // WAV with exit 11 and a server 400 instead of an empty transcript.
    if pcm.len() < 3_200 {
        return None;
    }
    let wav = wav_bytes(pcm, 16_000);
    if std::env::var("ARC_STT_DEBUG").is_ok() {
        // Leave the last clip on disk so a bad transcript can be listened to
        // and re-run through whisper-cli with different flags.
        let path = std::env::temp_dir().join("arc-stt-last.wav");
        let _ = std::fs::write(&path, &wav);
        log::info!("stt: dumped {}", path.display());
    }
    if let Some(port) = server() {
        if let Some(text) = post_wav(port, &wav) {
            // The server answered: whatever it heard (or did not) is final.
            // Only a dead server earns the slow CLI retry.
            return text;
        }
        log::warn!("stt: whisper-server did not answer, using whisper-cli");
    }
    let (cli, model) = runtime_paths()?;
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "arc-stt-{}-{}.wav",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(err) = std::fs::write(&path, &wav) {
        log::warn!("stt: could not write {}: {err}", path.display());
        return None;
    }
    let text = transcribe(&cli, &model, &path);
    let _ = std::fs::remove_file(&path);
    text
}

/// Model output worth acting on, cleaned and logged once.
fn accept(raw: &str) -> Option<String> {
    let text = clean(raw);
    // whisper hallucinates cue-style noise (*music*, [BLANK_AUDIO]) and
    // staff-room filler over an idle mic; none of it is a command, and left in
    // it keeps the wake loop transcribing the room all day.
    let (mut star, mut depth, mut kept) = (false, 0u8, String::new());
    for c in text.chars() {
        match c {
            '*' => star = !star,
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if !star && depth == 0 => kept.push(c),
            _ => {}
        }
    }
    let kept = kept
        .trim_matches(|c: char| c.is_whitespace() || "-–—.:,;!?".contains(c))
        .to_string();
    const FILLER: &[&str] = &["okay", "ok", "thank you", "thanks", "you"];
    if kept.chars().count() < 2 || FILLER.contains(&kept.to_lowercase().as_str()) {
        return None;
    }
    log::info!("stt: {kept}");
    Some(kept)
}

fn transcribe(
    cli: &std::path::Path,
    model: &std::path::Path,
    wav: &std::path::Path,
) -> Option<String> {
    let mut cmd = std::process::Command::new(cli);
    // Console child under a GUI parent dies in DLL init without this; same
    // reason as the VLM's llama spawn.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd
        .arg("-m")
        .arg(model)
        .arg("-f")
        .arg(wav)
        .args([
            // Plain text, no timestamps, no banner: stdout is the transcript.
            "-nt", "-np", "-t", "4",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        log::warn!("stt: whisper exited {:?}", out.status.code());
        return None;
    }
    accept(&String::from_utf8_lossy(&out.stdout))
}

/// whisper-cli still prints `whisper_*` diagnostics on some builds, and a
/// hallucinated `(silence)` marker must not become a command.
fn clean(raw: &str) -> String {
    let body: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| !l.starts_with("whisper_") && !l.starts_with("ggml_"))
        .filter(|l| !l.contains("-->"))
        .collect();
    let joined = body.join(" ");
    let trimmed = joined
        .trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace())
        .trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "silence" | "blank_audio" | "music" | "no speech" => String::new(),
        _ => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A burst that starts on room noise and only later carries "hey arc" —
    /// the case the head probe missed. `ARC_STT_PCM` is raw f32le 16 kHz mono.
    #[test]
    #[ignore = "needs the whisper runtime and ARC_STT_PCM pointing at a wake clip"]
    fn heard_wake_catches_a_late_wake_word() {
        let path = std::env::var("ARC_STT_PCM").expect("ARC_STT_PCM=path/to/16k.f32");
        let bytes = std::fs::read(&path).expect("clip");
        let clip: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert!(heard_wake(&clip, 16_000), "wake word at the head");
        // Four seconds of near-silence in front: the head window sees nothing,
        // the tail window is the only one that can match.
        let mut late = vec![0.0_f32; 16_000 * 4];
        late.extend_from_slice(&clip);
        assert!(heard_wake(&late, 16_000), "wake word 4 s into the burst");
    }

    /// What whisper actually hands the matcher, spelled out.
    #[test]
    fn wake_split_accepts_whisper_spellings() {
        assert_eq!(wake_split("Hey ARC.").as_deref(), Some(""));
        assert_eq!(
            wake_split("Hey Ark, open the door").as_deref(),
            Some("open the door")
        );
        assert_eq!(wake_split("Arc").as_deref(), Some(""));
        assert_eq!(wake_split("the arc of history").as_deref(), None);
        assert_eq!(wake_split("Mmm"), None);
        // Ordinary words only count when addressed: the TV must not arm it.
        assert_eq!(wake_split("Mark, come here").as_deref(), None);
        assert_eq!(
            wake_split("Hey Mark, what time is it").as_deref(),
            Some("what time is it")
        );
    }

    /// Speech in, text out, straight through the real whisper binary.
    /// `cargo test --bin arc stt_ -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the whisper runtime, the model, and a recording"]
    fn stt_transcribes_a_clip() {
        let clip = std::env::var("ARC_STT_CLIP").expect("ARC_STT_CLIP=path/to/16k.wav");
        let (cli, model) = runtime_paths().expect("whisper runtime");
        let text = transcribe(&cli, &model, std::path::Path::new(&clip)).expect("transcript");
        println!("transcript: {text}");
        assert!(!text.is_empty());
    }

    /// The whole path: default mic, voice-activity stop, resample, whisper.
    /// Play something at the speakers first; `ARC_STT_EXPECT` is a word that
    /// must appear in the transcript (lowercase substring).
    #[test]
    #[ignore = "needs a mic and someone speaking into it"]
    fn stt_capture_from_mic() {
        let text = listen().expect("a transcript");
        println!("heard: {text}");
        if let Ok(expect) = std::env::var("ARC_STT_EXPECT") {
            assert!(
                text.to_lowercase().contains(&expect.to_lowercase()),
                "{text:?} missing {expect:?}"
            );
        }
    }

    #[test]
    fn wake_word_splits_the_command_off_the_greeting() {
        // whisper's usual spellings, and the command riding in the same burst.
        assert_eq!(
            wake_split("Hey Arc, turn on the kitchen light.").as_deref(),
            Some("turn on the kitchen light")
        );
        assert_eq!(wake_split("Hey ark").as_deref(), Some(""));
        assert_eq!(
            wake_split("Hey Art, turn on the kitchen lights").as_deref(),
            Some("turn on the kitchen lights")
        );
        assert_eq!(wake_split("Arc, lights off").as_deref(), Some("lights off"));
        // Whisper's "hey are": only the greeting makes "are" count.
        assert_eq!(
            wake_split("Hey are, play some jazz").as_deref(),
            Some("play some jazz")
        );
        assert_eq!(
            wake_split("Hey are you there").as_deref(),
            Some("you there")
        );
        assert_eq!(wake_split("are you there"), None);
        // The model echoes the wake word when the user restarts the phrase.
        assert_eq!(
            wake_split("Hey arc arc play jazz").as_deref(),
            Some("play jazz")
        );
        assert_eq!(
            wake_split("Hey arc hey play jazz").as_deref(),
            Some("play jazz")
        );
        // Ordinary sentences that merely contain the word must not arm the mic.
        assert_eq!(wake_split("The arc of history is long"), None);
        assert_eq!(wake_split("the dark room"), None);
        assert_eq!(wake_split(""), None);
    }

    #[test]
    fn to_mono_averages_the_channels() {
        // L = full scale, R = full negative → cancels; L = R = half → 0.5.
        let frames = [(i16::MAX, i16::MIN), (16_384, 16_384)];
        let bytes: Vec<u8> = frames
            .iter()
            .flat_map(|(l, r)| [l.to_le_bytes(), r.to_le_bytes()].concat())
            .collect();
        let mono = unsafe { to_mono(bytes.as_ptr(), frames.len(), 2, 16) };
        assert_eq!(mono.len(), 2);
        assert!(mono[0].abs() < 0.001, "{}", mono[0]);
        assert!((mono[1] - 0.5).abs() < 0.001, "{}", mono[1]);
    }

    #[test]
    fn resample_decimates_48k_to_16k() {
        let input: Vec<f32> = (0..4800).map(|i| (i % 3) as f32).collect();
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 1600);
        assert!((out[0] - 1.0).abs() < 1e-6); // mean of 0,1,2
    }

    #[test]
    fn clean_drops_markers() {
        assert_eq!(clean("(silence)"), "");
        assert_eq!(
            clean("whisper_init: ok\n turn on the lights \n"),
            "turn on the lights"
        );
    }
}
