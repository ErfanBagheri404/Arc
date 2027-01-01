//! Local neural TTS: the mesmer `mesm-tts` voices, on ONNX Runtime, on device.
//!
//! One voice is one 2.3–6.5 MB ONNX file fetched on demand from Hugging Face
//! into `%APPDATA%\Arc\voices\<id>.onnx`. Text goes through the `misaki-rs`
//! phonemizer (the G2P the voices were trained on, US-English), the phoneme
//! string through the model's own 3.5 kB tokenizer, and the model returns
//! 24 kHz mono float32 audio that a WASAPI render client plays.
//!
//! Ownership: one worker thread owns the ONNX environment, the lazily loaded
//! session, the G2P (heavy to build, so built once on first use) and the COM
//! render client. Callers push `Msg` over an mpsc channel; `stop()` only sets a
//! flag the playback loop polls every ~5 ms, so barge-in cuts mid-word.
//!
//! ponytail: no sentence-join tuning (voices.json `join` gap scaling) and no
//! espeak fallback — unknown words are dropped by the phonemizer
//! (`G2P::unk = ""`). Add the join table when multi-sentence replies sound
//! clipped, and an espeak crate only if rare names matter.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::GUID;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};

use misaki_rs::{Language, G2P};
use ort::session::Session;
use ort::value::Tensor;

/// The models' output rate; also the WASAPI stream rate (AUTOCONVERTPCM lets
/// the endpoint resample to its mix format).
pub const SAMPLE_RATE: u32 = 24_000;

/// The model's context window is 512 phoneme ids, BOS/EOS included.
const MAX_IDS: usize = 512;

/// One downloadable voice. `gain_db` is the voice's level from the model's
/// `voices.json`; applied with a soft knee above 0.9 so it never clips.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceDef {
    pub id: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
    pub url: &'static str,
    pub gain_db: f32,
}

const HF: &str = "https://huggingface.co/mesmertech/mesm-tts/resolve/main/";

pub const VOICES: &[VoiceDef] = &[
    VoiceDef {
        id: "heart",
        name: "Heart",
        detail: "US female · 2.6 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/heart/v2f_lite.onnx",
        gain_db: 2.4,
    },
    VoiceDef {
        id: "wren",
        name: "Wren",
        detail: "US female · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/wren.onnx",
        gain_db: 1.4,
    },
    VoiceDef {
        id: "everly",
        name: "Everly",
        detail: "US female · soft · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/everly.onnx",
        gain_db: 1.7,
    },
    VoiceDef {
        id: "hadley",
        name: "Hadley",
        detail: "US female · calm · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/hadley.onnx",
        gain_db: 2.2,
    },
    VoiceDef {
        id: "bryony",
        name: "Bryony",
        detail: "UK female · warm · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/bryony.onnx",
        gain_db: 0.1,
    },
    VoiceDef {
        id: "maeve",
        name: "Maeve",
        detail: "UK female · bright · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/maeve.onnx",
        gain_db: 1.4,
    },
    VoiceDef {
        id: "miles",
        name: "Miles",
        detail: "US male · resonant · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/miles.onnx",
        gain_db: 2.8,
    },
    VoiceDef {
        id: "trevor",
        name: "Trevor",
        detail: "US male · lively · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/trevor.onnx",
        gain_db: 1.2,
    },
    VoiceDef {
        id: "edwin",
        name: "Edwin",
        detail: "UK male · crisp · 6.5 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/edwin.onnx",
        gain_db: -1.8,
    },
    VoiceDef {
        id: "hugh",
        name: "Hugh",
        detail: "UK male · gentle · 5.3 MB",
        url: "https://huggingface.co/mesmertech/mesm-tts/resolve/main/onnx/voices/hugh.onnx",
        gain_db: -1.8,
    },
];

const _: () = assert!(!HF.is_empty());

pub fn voice_def(id: &str) -> Option<&'static VoiceDef> {
    VOICES.iter().find(|v| v.id == id)
}

/// `%APPDATA%\Arc\voices` — created on first install.
fn voices_dir() -> PathBuf {
    crate::services::settings::app_dir().join("voices")
}

fn voice_path(id: &str) -> PathBuf {
    voices_dir().join(format!("{id}.onnx"))
}

pub fn is_installed(id: &str) -> bool {
    voice_path(id).is_file()
}

/// What the settings sheet and the app poll: the voice list plus the worker's
/// busy/version state.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceRow {
    pub id: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
    pub installed: bool,
    pub busy: bool,
}

/// One in-flight spoken line: per-sentence (char_count, audio_seconds)
/// segments plus the moment playback started. The app polls `progress()` to
/// reveal the pill's text in step with what is being said.
struct Speech {
    started: Option<Instant>,
    segments: Vec<(usize, f32)>,
    total_chars: usize,
}

#[derive(Default)]
struct State {
    busy: Option<&'static str>,
    version: u64,
    speech: Option<Speech>,
}

/// Character fraction spoken after `elapsed` seconds of playback: each
/// sentence owns its share of the audio and its share of the characters, so a
/// long pause in one sentence never lets the text run ahead of the voice.
pub fn char_frac_at(segments: &[(usize, f32)], elapsed: f32) -> f32 {
    let total_chars: usize = segments.iter().map(|(c, _)| *c).sum();
    if total_chars == 0 || elapsed <= 0.0 {
        return 0.0;
    }
    let mut done_chars = 0.0f32;
    let mut t = elapsed;
    for (chars, dur) in segments {
        let dur = dur.max(1e-4);
        if t >= dur {
            done_chars += *chars as f32;
            t -= dur;
        } else {
            done_chars += *chars as f32 * (t / dur).clamp(0.0, 1.0);
            break;
        }
    }
    (done_chars / total_chars as f32).clamp(0.0, 1.0)
}

/// Progress of the line the worker is speaking, as a 0..1 character fraction,
/// or `None` when nothing is being spoken. `0.0` while synthesis is still
/// running (playback has not started yet), so the pill waits for the voice.
pub fn progress() -> Option<f32> {
    let st = state().lock().ok()?;
    let sp = st.speech.as_ref()?;
    let Some(started) = sp.started else {
        return Some(0.0);
    };
    Some(char_frac_at(&sp.segments, started.elapsed().as_secs_f32()))
}

/// True while a spoken line is queued, synthesising or playing.
pub fn speaking() -> bool {
    state().lock().ok().is_some_and(|s| s.speech.is_some())
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn bump() {
    if let Ok(mut s) = state().lock() {
        s.version = s.version.wrapping_add(1);
    }
}

/// A counter that changes whenever a voice appears or disappears, so the app
/// can repaint the settings window without polling the filesystem every frame.
pub fn version() -> u64 {
    state().lock().map_or(0, |s| s.version)
}

pub fn snapshot() -> Vec<VoiceRow> {
    let busy = state().lock().ok().and_then(|s| s.busy);
    VOICES
        .iter()
        .map(|v| VoiceRow {
            id: v.id,
            name: v.name,
            detail: v.detail,
            installed: is_installed(v.id),
            busy: busy == Some(v.id),
        })
        .collect()
}

enum Cmd {
    Install(&'static str),
    Remove(&'static str),
    Speak { text: String, voice: &'static str },
}

static TX: OnceLock<mpsc::Sender<Cmd>> = OnceLock::new();

/// Set by `stop()`; the playback loop checks it every few ms.
static STOP: AtomicBool = AtomicBool::new(false);

/// Model speaking rate, as f32 bits. 1.0 is the voice's natural pace; the
/// Settings sheet steps it and the synth tensor reads it per request.
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// Set the speaking rate (0.6–1.6). Kept outside the worker so a change
/// applies to the next line without rebuilding the ONNX session.
pub fn set_speed(speed: f32) {
    SPEED.store(speed.clamp(0.6, 1.6).to_bits(), Ordering::Relaxed);
}

pub fn speed() -> f32 {
    f32::from_bits(SPEED.load(Ordering::Relaxed))
}

fn tx() -> &'static mpsc::Sender<Cmd> {
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Cmd>();
        std::thread::Builder::new()
            .name("arc-tts".into())
            .spawn(move || worker(rx))
            .expect("spawn tts worker");
        tx
    })
}

/// Download a voice (id key of [`VOICES`]) on the worker thread.
pub fn install(id: &str) {
    if let Some(v) = voice_def(id) {
        let _ = tx().send(Cmd::Install(v.id));
    }
}

/// Delete a downloaded voice. The caller clears `tts_voice` if it was equipped.
pub fn remove(id: &str) {
    if let Some(v) = voice_def(id) {
        let _ = tx().send(Cmd::Remove(v.id));
    }
}

/// Speak `text` in `voice` (an id from [`VOICES`]). Any line already speaking
/// is cut and replaced.
pub fn speak(text: &str, voice: &str) {
    let Some(v) = voice_def(voice) else {
        log::warn!("tts: unknown voice {voice}");
        return;
    };
    if !is_installed(v.id) {
        log::warn!("tts: voice {} is not installed", v.id);
        return;
    }
    STOP.store(true, Ordering::SeqCst);
    if let Ok(mut s) = state().lock() {
        s.speech = None;
    }
    let _ = tx().send(Cmd::Speak {
        text: text.to_string(),
        voice: v.id,
    });
}

/// Barge-in: cut whatever is playing. Takes effect within a few ms.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    if let Ok(mut s) = state().lock() {
        s.speech = None;
    }
}

fn worker(rx: mpsc::Receiver<Cmd>) {
    // SAFETY: MTA apartment owned by this thread, same model as the audio
    // poller; the COM pointers never leave it.
    let _com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
    let mut engine: Option<Engine> = None;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Install(id) => {
                if let Ok(mut s) = state().lock() {
                    s.busy = Some(id);
                }
                bump();
                let ok = voice_def(id)
                    .and_then(|v| crate::services::net::get_bytes(v.url, 16 * 1024 * 1024))
                    .filter(|b| b.len() > 1_000_000)
                    .is_some_and(|bytes| {
                        let dir = voices_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        let tmp = dir.join(format!("{id}.onnx.tmp"));
                        std::fs::write(&tmp, &bytes).is_ok()
                            && std::fs::rename(&tmp, voice_path(id)).is_ok()
                    });
                if !ok {
                    log::warn!("tts: install {id} failed");
                }
                if let Ok(mut s) = state().lock() {
                    s.busy = None;
                }
                bump();
            }
            Cmd::Remove(id) => {
                let _ = std::fs::remove_file(voice_path(id));
                if let Ok(mut s) = state().lock() {
                    s.busy = None;
                }
                bump();
            }
            Cmd::Speak { text, voice } => {
                // `speak()` raises STOP to cut the previous line; this line
                // starts fresh, so clear it before synth (a later stop() sets
                // it again and is honoured by the synth/play loops).
                STOP.store(false, Ordering::SeqCst);
                if engine.is_none() {
                    engine = Engine::new().map(Some).unwrap_or_else(|e| {
                        log::warn!("tts: {e}");
                        None
                    });
                }
                let Some(e) = engine.as_mut() else { continue };
                let t0 = Instant::now();
                let synth = e.synth_segments(&text, voice, &STOP);
                match synth {
                    Ok(segs) if !segs.is_empty() => {
                        let samples: Vec<f32> =
                            segs.iter().flat_map(|(_, s)| s.iter().copied()).collect();
                        let segments: Vec<(usize, f32)> = segs
                            .iter()
                            .map(|(chars, s)| (*chars, s.len() as f32 / SAMPLE_RATE as f32))
                            .collect();
                        let total_chars: usize =
                            segments.iter().map(|(c, _)| *c).sum::<usize>().max(1);
                        if let Ok(mut st) = state().lock() {
                            st.speech = Some(Speech {
                                started: None,
                                segments,
                                total_chars,
                            });
                        }
                        bump();
                        let synth_done = Instant::now();
                        if let Ok(mut st) = state().lock() {
                            if let Some(sp) = st.speech.as_mut() {
                                sp.started = Some(Instant::now());
                            }
                        }
                        let played = play(&samples, &STOP);
                        if let Err(e) = played {
                            log::warn!("tts: play: {e}");
                        }
                        if let Ok(mut st) = state().lock() {
                            st.speech = None;
                        }
                        bump();
                        if std::env::var("ARC_TTS_DEBUG").is_ok() {
                            let dur = samples.len() as f32 / SAMPLE_RATE as f32;
                            let ms = synth_done.duration_since(t0).as_millis();
                            log::info!(
                                "tts: '{}' -> {:.2}s audio, synth {} ms, total {} ms",
                                text,
                                dur,
                                ms,
                                Instant::now().duration_since(t0).as_millis()
                            );
                        }
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("tts: synth: {e}"),
                }
            }
        }
    }
}

/// The ONNX session for whichever voice is equipped, plus the phonemizer and
/// tokenizer. Built lazily on the worker thread and kept warm; the session is
/// swapped when a different voice is asked for.
struct Engine {
    _env: ort::environment::Environment,
    session: Option<(String, Session)>,
    g2p: G2P,
    vocab: HashMap<char, i64>,
}

impl Engine {
    fn new() -> Result<Self, String> {
        let dll = ort_dll().ok_or_else(|| "onnxruntime.dll not found".to_string())?;
        let env = ort::init_from(&dll)
            .map_err(|e| format!("ort load {}: {e}", dll.display()))?
            .with_name("arc-tts")
            .build()
            .map_err(|e| format!("ort env: {e}"))?;
        let mut g2p = G2P::new(Language::EnglishUS);
        // Unknown words (rare names, raw "wifi") are skipped rather than
        // spoken as "question mark"; a normalisation pass smooths the common
        // ones (see `normalize`).
        g2p.unk = String::new();
        let vocab = load_vocab()?;
        Ok(Self {
            _env: env,
            session: None,
            g2p,
            vocab,
        })
    }

    fn ensure_session(&mut self, voice: &str) -> Result<&mut Session, String> {
        let need = !matches!(&self.session, Some((id, _)) if id == voice);
        if need {
            let path = voice_path(voice);
            let mut builder = Session::builder(&self._env)
                .map_err(|e| format!("session builder: {e}"))?
                .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)
                .map_err(|e| format!("opt level: {e}"))?;
            let session = builder
                .commit_from_file(&path)
                .map_err(|e| format!("load {}: {e}", path.display()))?;
            self.session = Some((voice.to_string(), session));
        }
        Ok(&mut self.session.as_mut().expect("session loaded").1)
    }

    /// text -> per-sentence (char_count, 24 kHz mono float32) segments, each
    /// levelled with the voice's gain_db. Sentence segmentation is what lets
    /// the UI reveal characters in step with the audio clock.
    fn synth_segments(
        &mut self,
        text: &str,
        voice_id: &str,
        stop: &AtomicBool,
    ) -> Result<Vec<(usize, Vec<f32>)>, String> {
        let gain_db = voice_def(voice_id).map_or(0.0, |v| v.gain_db);
        let sentences = split_sentences(&normalize(text));
        let mut segs: Vec<(usize, Vec<f32>)> = Vec::new();
        for sentence in sentences {
            if stop.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            let chars = sentence.chars().count().max(1);
            let (phonemes, _) = self.g2p.g2p(&sentence).map_err(|e| format!("g2p: {e}"))?;
            let mut piece: Vec<f32> = Vec::new();
            for chunk in split_phonemes(&phonemes, MAX_IDS - 12) {
                let mut ids: Vec<i64> = Vec::with_capacity(chunk.len() + 2);
                ids.push(0);
                for c in chunk.chars() {
                    if let Some(&id) = self.vocab.get(&c) {
                        ids.push(id);
                    }
                }
                ids.push(0);
                if ids.len() <= 2 {
                    continue;
                }
                let session = self.ensure_session(voice_id)?;
                let n = ids.len() as i64;
                let input = Tensor::from_array((vec![1i64, n], ids))
                    .map_err(|e| format!("input tensor: {e}"))?;
                let speed = Tensor::from_array((vec![1i64], vec![speed()]))
                    .map_err(|e| format!("speed tensor: {e}"))?;
                let outputs = session
                    .run(ort::inputs!["input_ids" => input, "speed" => speed])
                    .map_err(|e| format!("run: {e}"))?;
                let (_, wav) = outputs[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| format!("waveform: {e}"))?;
                piece.extend_from_slice(wav);
                piece.extend(std::iter::repeat_n(0.0f32, SAMPLE_RATE as usize / 8));
            }
            if !piece.is_empty() {
                apply_gain(&mut piece, gain_db);
                segs.push((chars, piece));
            }
        }
        Ok(segs)
    }

    /// Flat synthesis used by probes/tests and callers that don't need
    /// sentence timing.
    fn synth(&mut self, text: &str, voice_id: &str, stop: &AtomicBool) -> Result<Vec<f32>, String> {
        let segs = self.synth_segments(text, voice_id, stop)?;
        let mut out = Vec::new();
        for (_, s) in segs {
            out.extend_from_slice(&s);
        }
        Ok(out)
    }
}

/// Synthesise `text` with `voice` and return the levelled samples. Blocks; use
/// for probes and tests, not from the UI thread.
#[cfg(test)]
pub fn synth(text: &str, voice: &str) -> Result<Vec<f32>, String> {
    Engine::new()?.synth(text, voice, &AtomicBool::new(false))
}

/// Test seam: synthesise straight to a 16-bit mono WAV at `out`.
#[cfg(test)]
pub fn synth_to_wav(text: &str, voice: &str, out: &std::path::Path) -> Result<usize, String> {
    let samples = synth(text, voice)?;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    let data_len = (samples.len() * 2) as u32;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in &samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(out, bytes).map_err(|e| format!("write {}: {e}", out.display()))?;
    Ok(samples.len())
}

fn ort_dll() -> Option<PathBuf> {
    // Beside the exe; test exes live in target/<profile>/deps/, so also look
    // one level up (build.rs copies the DLL to both the profile dir).
    let beside = std::env::current_exe().ok().and_then(|exe| {
        let dir = exe.parent()?.to_path_buf();
        [
            dir.join("onnxruntime.dll"),
            dir.parent()?.join("onnxruntime.dll"),
        ]
        .into_iter()
        .find(|p| p.is_file())
    });
    beside
}

fn load_vocab() -> Result<HashMap<char, i64>, String> {
    let raw = include_str!("../../assets/tts/tokenizer.json");
    let doc: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("tokenizer.json: {e}"))?;
    let obj = doc
        .get("model")
        .and_then(|m| m.get("vocab"))
        .and_then(|v| v.as_object())
        .ok_or_else(|| "tokenizer.json: no model.vocab".to_string())?;
    let mut map = HashMap::with_capacity(obj.len());
    for (k, v) in obj {
        if let (Some(c), Some(id)) = (k.chars().next(), v.as_i64()) {
            // Only single-character keys are phoneme tokens; the vocab has none
            // longer, so this is exact.
            if k.chars().count() == 1 {
                map.insert(c, id);
            }
        }
    }
    Ok(map)
}

/// Speak-time clean-up for Arc's generated answers: `4:32` is read digit by
/// digit (`4 32`), `·` separators become commas, `a/b` becomes `a b`, and the
/// spellings `wifi` / `wi fi` become the hyphenated `Wi-Fi` the lexicon knows.
pub fn normalize(text: &str) -> String {
    let chars: Vec<char> = text.replace('·', ", ").chars().collect();
    let mut s = String::with_capacity(text.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        let colon_time = c == ':'
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit();
        if colon_time {
            s.push(' ');
        } else if c == '/' {
            s.push(' ');
        } else {
            s.push(c);
        }
    }
    // Word-level fixes.
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let lo = w.to_ascii_lowercase();
        let trimmed = lo.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if trimmed == "wifi" {
            out.push("Wi-Fi".into());
        } else if trimmed == "wi"
            && i + 1 < words.len()
            && words[i + 1]
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .eq_ignore_ascii_case("fi")
        {
            out.push("Wi-Fi".into());
            i += 1;
        } else {
            out.push(w.to_string());
        }
        i += 1;
    }
    out.join(" ")
}

/// Split on `.` `!` `?` `…` when followed by whitespace + something that starts
/// a new sentence (uppercase, digit, quote or bracket), or at the end. Answers
/// are one or two short sentences, so the abbreviation edge cases do not arise.
pub fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..chars.len() {
        if !matches!(chars[i], '.' | '!' | '?' | '…') {
            continue;
        }
        // Include any closing quotes/brackets in the sentence.
        let mut end = i + 1;
        while end < chars.len() && matches!(chars[end], '"' | '”' | '’' | ')' | ']') {
            end += 1;
        }
        let next = chars.get(end).copied();
        let boundary = match next {
            None => true,
            Some(c) if c.is_whitespace() => chars
                .iter()
                .skip(end)
                .find(|c| !c.is_whitespace())
                .map_or(true, |c| {
                    c.is_uppercase() || c.is_ascii_digit() || matches!(c, '"' | '“' | '(')
                }),
            Some(_) => false,
        };
        if boundary {
            let piece: String = chars[start..end].iter().collect();
            let piece = piece.trim();
            if !piece.is_empty() {
                out.push(piece.to_string());
            }
            start = end;
        }
    }
    if start < chars.len() {
        let piece: String = chars[start..].iter().collect();
        let piece = piece.trim();
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
    }
    out
}

/// A phoneme string longer than the model's window is cut at the last clause
/// punctuation (after a third of the window), else the last space.
pub fn split_phonemes(ps: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = ps.chars().collect();
    while rest.len() > limit {
        let head: Vec<char> = rest[..limit].to_vec();
        let head_s: String = head.iter().collect();
        let mut k = 0usize;
        for p in [", ", "; ", ": ", "— ", "… "] {
            if let Some(idx) = head_s.rfind(p) {
                let end = head_s[..idx + p.len()].chars().count();
                if end > limit / 3 {
                    k = k.max(end);
                }
            }
        }
        if k == 0 {
            k = head_s.rfind(' ').filter(|&i| i > 0).unwrap_or(limit);
        }
        let piece: String = head_s.chars().take(k).collect();
        let piece = piece.trim();
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
        rest = rest[k..].to_vec();
        while rest.first().is_some_and(|c| c.is_whitespace()) {
            rest.remove(0);
        }
    }
    let tail: String = rest.iter().collect();
    let tail = tail.trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

/// The voice's gain, then a soft knee above 0.9 (identity below), so loud
/// voices like Miles never clip.
fn apply_gain(samples: &mut [f32], gain_db: f32) {
    let g = 10f32.powf(gain_db / 20.0);
    for s in samples.iter_mut() {
        let y = *s * g;
        let a = y.abs();
        *s = if a <= 0.9 {
            y
        } else {
            y.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh())
        };
    }
}

/// The CLSID isn't vendored by the `windows` crate; public and fixed (mmdevapi.dll).
const MMDEVICE_ENUMERATOR_CLSID: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// Win7+ shared-mode conversion flags: a 24 kHz mono stream is accepted
/// whatever the device's mix format is.
const STREAM_FLAGS_CONVERT: u32 = 0x8000_0000 | 0x0800_0000;

/// Play float32 mono at [`SAMPLE_RATE`] through the default render endpoint
/// (shared mode, converted to the mix format). Polls `stop` between buffer
/// writes so barge-in cuts mid-word.
fn play(samples: &[f32], stop: &AtomicBool) -> Result<(), String> {
    if samples.is_empty() {
        return Ok(());
    }
    // SAFETY: MTA apartment owned by the tts worker thread; COM pointers stay
    // on it and are dropped before returning.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDEVICE_ENUMERATOR_CLSID, None, CLSCTX_ALL)
                .map_err(|e| format!("enumerator: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("render endpoint: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("activate: {e}"))?;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                STREAM_FLAGS_CONVERT,
                200_000, // 20 ms buffer: short enough that Stop cuts cleanly
                0,
                &fmt,
                None,
            )
            .map_err(|e| format!("initialize: {e}"))?;
        let render: IAudioRenderClient = client
            .GetService()
            .map_err(|e| format!("render client: {e}"))?;
        let buffer_frames = client
            .GetBufferSize()
            .map_err(|e| format!("buffer size: {e}"))? as usize;
        client.Start().map_err(|e| format!("start: {e}"))?;
        let mut pos = 0usize;
        let mut aborted = false;
        while pos < samples.len() {
            if stop.load(Ordering::Relaxed) {
                aborted = true;
                break;
            }
            let padding = client
                .GetCurrentPadding()
                .map_err(|e| format!("padding: {e}"))? as usize;
            let avail = buffer_frames.saturating_sub(padding);
            if avail == 0 {
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            let n = avail.min(samples.len() - pos).min(buffer_frames);
            let ptr = render
                .GetBuffer(n as u32)
                .map_err(|e| format!("get buffer: {e}"))?;
            std::ptr::copy_nonoverlapping(samples[pos..].as_ptr(), ptr as *mut f32, n);
            render
                .ReleaseBuffer(n as u32, 0)
                .map_err(|e| format!("release: {e}"))?;
            pos += n;
        }
        if !aborted {
            // Let the queued tail finish (buffer is 20 ms, allow for one extra).
            std::thread::sleep(Duration::from_millis(45));
        }
        let _ = client.Stop();
        let _ = client.Reset();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_handles_times_wifi_and_separators() {
        assert_eq!(
            normalize("It is 4:32 PM · Wi Fi is on"),
            "It is 4 32 PM , Wi-Fi is on"
        );
        assert_eq!(normalize("wifi on"), "Wi-Fi on");
        assert_eq!(normalize("play/pause"), "play pause");
    }

    #[test]
    fn sentences_split_on_terminal_punctuation() {
        assert_eq!(
            split_sentences("Battery is at 84 percent. It will last 3 hours."),
            vec!["Battery is at 84 percent.", "It will last 3 hours."]
        );
        assert_eq!(split_sentences("3.5 GB free"), vec!["3.5 GB free"]);
        assert_eq!(
            split_sentences("CPU 12% · RAM 5.2 GB."),
            vec!["CPU 12% · RAM 5.2 GB."]
        );
    }

    #[test]
    fn long_phoneme_strings_cut_at_clause_or_space() {
        let ps = "abcde fghij, klmno pqr"; // 20 chars
        let parts = split_phonemes(ps, 12);
        assert!(parts.iter().all(|p| p.chars().count() <= 12), "{parts:?}");
        assert_eq!(parts.concat().replace(' ', ""), "abcdefghij,klmnopqr");
        assert!(split_phonemes("short", 12) == vec!["short"]);
    }

    #[test]
    fn gain_soft_knees_loud_samples_and_keeps_quiet_ones() {
        let mut s = vec![0.25f32, 1.0];
        apply_gain(&mut s, 0.0);
        assert!((s[0] - 0.25).abs() < 1e-6);
        assert!(s[1] > 0.9 && s[1] <= 1.0);
    }

    #[test]
    fn vocab_is_loaded_from_the_embedded_tokenizer() {
        let v = load_vocab().expect("vocab");
        assert_eq!(v.get(&'$'), Some(&0));
        assert_eq!(v.get(&' '), Some(&16));
        assert!(v.len() > 100);
    }

    #[test]
    fn every_voice_url_is_under_the_repo_and_gain_is_sane() {
        for v in VOICES {
            assert!(v
                .url
                .starts_with("https://huggingface.co/mesmertech/mesm-tts/resolve/main/"));
            assert!(v.gain_db.abs() < 6.0);
            assert!(v.detail.contains("MB"));
        }
        assert_eq!(VOICES.len(), 10);
    }

    #[test]
    fn hearth_and_wifi_normalization_survives_tokenizer() {
        let v = load_vocab().unwrap();
        for s in ["bˈæTəɹi ɪz æt ˈATi fˈɔɹ pəɹsˈɛnt.", "wˈIfˌI ɪz ˌɔn."] {
            let ids: Vec<i64> = s.chars().filter_map(|c| v.get(&c).copied()).collect();
            assert!(ids.len() > 10, "{s}");
        }
        assert!(!v.contains_key(&'❓'));
    }

    #[test]
    #[ignore = "needs a downloaded voice in %APPDATA%\\Arc\\voices"]
    fn probe_synthesizes_real_speech() {
        let voice = std::env::var("ARC_TTS_VOICE").unwrap_or_else(|_| "heart".to_string());
        let text = std::env::var("ARC_TTS_TEXT")
            .unwrap_or_else(|_| "Battery is at 84 percent.".to_string());
        let out = std::env::temp_dir().join("arc-tts-probe.wav");
        let n = synth_to_wav(&text, &voice, &out).expect("synth");
        let dur = n as f32 / SAMPLE_RATE as f32;
        eprintln!("probe: {n} samples = {dur:.2}s of audio for {text:?}");
        assert!(n > 24_000, "expected > 1 s of audio, got {n} samples");
        assert!(dur > 1.0, "audio too short: {dur}s");
        let len = out.metadata().unwrap().len();
        assert!(len > 44 + 48_000, "wav too small: {len} bytes");
    }

    #[test]
    fn char_fraction_tracks_sentence_timings() {
        // Two sentences: 10 chars over 1 s, 30 chars over 3 s.
        let segs = [(10usize, 1.0f32), (30, 3.0)];
        assert_eq!(char_frac_at(&segs, 0.0), 0.0);
        assert!((char_frac_at(&segs, 0.5) - 0.125).abs() < 1e-3);
        assert!((char_frac_at(&segs, 1.0) - 0.25).abs() < 1e-3);
        assert!((char_frac_at(&segs, 2.5) - 0.625).abs() < 1e-3);
        assert_eq!(char_frac_at(&segs, 10.0), 1.0);
        assert_eq!(char_frac_at(&[], 1.0), 0.0);
    }

    /// End-to-end: queue a real spoken line through the worker, poll
    /// `progress()` while it plays, and prove it is monotonic 0..1 and then
    /// clears when playback finishes. Run:
    /// `cargo test probe_speech_progress -- --ignored --nocapture`
    #[test]
    #[ignore = "plays audio; needs a downloaded voice"]
    fn probe_speech_progress_tracks_playback() {
        let text = "The build has finished with all four hundred seventy tests passing.";
        speak(text, "heart");
        let mut saw_speaking = false;
        let mut last = -1.0f32;
        let mut monotonic = true;
        let t0 = Instant::now();
        loop {
            match progress() {
                Some(f) => {
                    saw_speaking = true;
                    if f + 1e-4 < last {
                        monotonic = false;
                    }
                    last = f;
                    if t0.elapsed().as_secs() > 12 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }
                None => {
                    if saw_speaking {
                        break;
                    }
                    if t0.elapsed().as_secs() > 12 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
        }
        eprintln!("speech progress: speaking={saw_speaking} last={last:.3} mono={monotonic}");
        assert!(saw_speaking, "worker never reported progress");
        assert!(monotonic, "progress went backwards");
        assert!(last > 0.90, "playback ended early at {last}");
        assert!(progress().is_none(), "progress must clear after playback");
    }
}
