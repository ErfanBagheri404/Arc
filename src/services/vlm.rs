//! Zero-shot System-1: a screen grab + a spoken phrase -> one JSON decision.
//!
//! Replaces the trained `laya` decision head with a prompted Qwen3.5-4B
//! (Q4_K_M + mmproj-F16) behind a local `llama-server`: capture the primary
//! screen to a temp BMP, POST it as a data URI, parse one JSON object. The
//! server is spawned once, GPU-offloaded, and kept warm — a per-call
//! `llama-mtmd-cli` spawn burned ~73 s of CPU reloading the weights.
//!
//! The action/door/room vocab mirrors `laya-home-en/questions.json`, so a
//! decision stays a drop-in for the old `laya::Decision` consumers.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One phrase -> action. Mirrors the old laya question schema, flattened.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Decision {
    /// Winning action label; `none` when the phrase is not a command.
    pub action: String,
    /// Door slot — `null` unless the action needs one.
    #[serde(default)]
    #[allow(dead_code)] // ponytail: door fan-out is not wired; parsed so the schema matches.
    pub door: Option<String>,
    /// Room slot — `null` unless the action needs one.
    #[serde(default)]
    #[allow(dead_code)] // ponytail: room fan-out is not wired; parsed so the schema matches.
    pub room: Option<String>,
    /// Web query for `search_web`; `null` otherwise.
    #[serde(default)]
    pub query: Option<String>,
    /// Model-reported confidence, 0..1 (zero-shot, so calibration is soft).
    pub confidence: f32,
    /// Follow-up steps for a compound phrase ("open notepad and type hi").
    /// One level only: a reply that nests deeper is rejected for the extra
    /// steps, not the first one.
    #[serde(default)]
    pub then: Option<Vec<Decision>>,
}

const ACTIONS: &[&str] = &[
    "open_chrome",
    "open_explorer",
    "open_vscode",
    "open_terminal",
    "screenshot",
    "show_settings",
    "show_home",
    "show_timer",
    "show_shelf",
    "volume_up",
    "volume_down",
    "volume_set",
    "brightness_up",
    "brightness_down",
    "brightness_set",
    "wifi_on",
    "wifi_off",
    "wifi_toggle",
    "bluetooth_on",
    "bluetooth_off",
    "bluetooth_toggle",
    "close_app",
    "focus_app",
    "copy",
    "paste",
    "mute_toggle",
    "play_pause",
    "play_music",
    "next_track",
    "prev_track",
    "timer_start",
    "timer_stop",
    "search_web",
    "search_images",
    "open_website",
    "open_app",
    "open_settings",
    "check_time",
    "check_date",
    "battery",
    "check_cpu",
    "check_memory",
    "check_disk",
    "check_network",
    "check_timer",
    "what_is_playing",
    "weather",
    "lock_pc",
    "sleep_pc",
    "type_text",
    "answer",
    "none",
];

/// Instant, model-free decisions for phrases that need no screen context.
/// A screen grab plus a 2.7 GB vision model is seconds of GPU for "open
/// discord", and the answer there is a string match. Anything with a screen
/// reference, a conjunction or an unseen verb still falls through to the VLM.
pub fn fast(phrase: &str) -> Option<Decision> {
    let p = phrase
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || c == ' ')
        .to_ascii_lowercase();
    let p = p.strip_prefix("please ").unwrap_or(&p).trim();
    let base = |action: &str, query: Option<&str>| Decision {
        action: action.to_string(),
        door: None,
        room: None,
        query: query.map(str::to_string),
        confidence: 1.0,
        then: None,
    };
    // Statuses resolve from one table shared with the answer path and the
    // action whitelist. Hand-copied arms drifted (the table said
    // "now_playing", the answer match "what_is_playing") and fell through to
    // a wrong "none"; a phrase in the table now cannot miss.
    if let Some((action, _)) = crate::services::answers::PHRASES
        .iter()
        .find(|(_, phrases)| phrases.contains(&p))
    {
        return Some(base(action, None));
    }
    // Exact table first: a phrase that is one of these is unambiguous.
    match p {
        "volume up" | "louder" | "turn it up" | "turn the volume up" => {
            return Some(base("volume_up", None))
        }
        "volume down" | "quieter" | "turn it down" | "turn the volume down" => {
            return Some(base("volume_down", None))
        }
        "mute" | "mute it" | "unmute" => return Some(base("mute_toggle", None)),
        "screenshot" | "take a screenshot" => return Some(base("screenshot", None)),
        "start timer" | "start the timer" | "set timer" => return Some(base("timer_start", None)),
        "stop timer" | "stop the timer" | "cancel timer" => return Some(base("timer_stop", None)),
        "settings" | "open settings" | "show settings" => return Some(base("open_settings", None)),
        "go home" | "show home" | "home" => return Some(base("show_home", None)),
        "show timer" | "timer" => return Some(base("show_timer", None)),
        "show shelf" | "shelf" => return Some(base("show_shelf", None)),
        "play" | "pause" | "play pause" | "play or pause" => return Some(base("play_pause", None)),
        "next track" | "next song" => return Some(base("next_track", None)),
        "previous track" | "prev track" | "previous song" => return Some(base("prev_track", None)),
        "brightness up" | "brighter" | "screen brighter" => {
            return Some(base("brightness_up", None))
        }
        "brightness down" | "dimmer" | "screen dimmer" => {
            return Some(base("brightness_down", None))
        }
        "wifi on" | "turn on wifi" | "enable wifi" => return Some(base("wifi_on", None)),
        "wifi off" | "turn off wifi" | "disable wifi" => return Some(base("wifi_off", None)),
        "toggle wifi" | "wifi" => return Some(base("wifi_toggle", None)),
        "bluetooth on" | "turn on bluetooth" => return Some(base("bluetooth_on", None)),
        "bluetooth off" | "turn off bluetooth" => return Some(base("bluetooth_off", None)),
        "toggle bluetooth" | "bluetooth" => return Some(base("bluetooth_toggle", None)),
        "close app" | "close the app" | "close window" | "close this" => {
            return Some(base("close_app", None))
        }
        "copy" | "copy this" | "copy that" => return Some(base("copy", None)),
        "paste" | "paste here" | "paste that" => return Some(base("paste", None)),
        "lock pc" | "lock the pc" | "lock computer" | "lock screen" => {
            return Some(base("lock_pc", None))
        }
        "sleep pc" | "sleep the computer" | "sleep this pc" => return Some(base("sleep_pc", None)),
        _ => {}
    }
    // A named day is a parameter, not another command: "weather tomorrow"
    // must answer tomorrow, and the answer path reads the day from `query`.
    if let Some(day) = crate::services::weather::day_of_phrase(&p) {
        return Some(base("weather", Some(day)));
    }
    // A spoken question trails filler the table does not carry: "what's the
    // weather today", "what time is it now". Drop the tail and retry the table
    // instead of paying a screen grab and a 2.7 GB model for a string match.
    const TAIL: &[&str] = &[
        " right now",
        " at the moment",
        " today",
        " now",
        " currently",
        " outside",
        " like",
    ];
    if let Some(cut) = TAIL.iter().filter_map(|t| p.strip_suffix(t)).next() {
        if let Some(d) = fast(cut) {
            return Some(d);
        }
    }
    // "volume 100" / "increase the volume to 40%" / "set volume 30": a number
    // next to "volume" is a target, and the ±5 step starves it.
    if p.contains("volume") {
        let digits: String = p
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c: &char| c.is_ascii_digit())
            .collect();
        if let Ok(pct) = digits.parse::<u8>() {
            return Some(base("volume_set", Some(&pct.min(100).to_string())));
        }
    }
    // "brightness 40" is a target for the panel, same parse as volume.
    if p.contains("brightness") || p.contains("bright") {
        let digits: String = p
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c: &char| c.is_ascii_digit())
            .collect();
        if let Ok(pct) = digits.parse::<u8>() {
            return Some(base("brightness_set", Some(&pct.min(100).to_string())));
        }
    }
    // "play daft punk" / "put on some jazz": the words are a Spotify search,
    // not a transport key. Bare "play" stays play_pause in the table above.
    for lead in ["play ", "put on "] {
        if let Some(q) = p.strip_prefix(lead) {
            let q = q.strip_prefix("some ").unwrap_or(q).trim();
            if !q.is_empty() && !q.starts_with("next") && !q.starts_with("previous") {
                return Some(base("play_music", Some(q)));
            }
        }
    }
    // "focus chrome" / "switch to chrome": the window name is the query.
    for lead in ["focus ", "switch to ", "bring up "] {
        if let Some(name) = p.strip_prefix(lead) {
            let name = name.trim();
            if !name.is_empty() {
                return Some(base("focus_app", Some(name)));
            }
        }
    }
    // "in notepad write hello" / "open notepad and write hello": the app and
    // the words are both in the phrase, so parse them here. The model reliably
    // names the app and drops the typing step, which reads as "it did nothing".
    if let Some((app, text)) = typed_into(&p) {
        let mut d = base("open_app", Some(&app));
        d.then = Some(vec![base("type_text", Some(&text))]);
        return Some(d);
    }
    // Long or compound phrasing reads better through the model than a prefix.
    if p.contains(" and ") || p.split_whitespace().count() > 4 {
        return None;
    }
    // "open website youtube.com" / "open site news.ycombinator.com": the word
    // "website" is the request, not part of the site name.
    if let Some(site) = p
        .strip_prefix("open website ")
        .or_else(|| p.strip_prefix("open site "))
        .or_else(|| p.strip_prefix("go to website "))
    {
        let site = site.trim();
        if !site.is_empty() {
            return Some(base("open_website", Some(site)));
        }
    }
    for prefix in ["open ", "launch ", "run ", "start ", "go to "] {
        if let Some(rest) = p.strip_prefix(prefix) {
            let rest = rest
                .strip_prefix("the ")
                .or_else(|| rest.strip_prefix("a "))
                .unwrap_or(rest)
                .trim();
            if !rest.is_empty() {
                // A bare host (`youtube.com`) is a site, not a program: the
                // App Paths lookup would fail and the banner would say so.
                if rest.contains('.') && !rest.contains(' ') {
                    return Some(base("open_website", Some(rest)));
                }
                return Some(base("open_app", Some(rest)));
            }
        }
    }
    if let Some(q) = p.strip_prefix("search ") {
        let q = q.strip_prefix("for ").unwrap_or(q).trim();
        if !q.is_empty() {
            return Some(base("search_web", Some(q)));
        }
    }
    if let Some(t) = p.strip_prefix("type ") {
        if !t.trim().is_empty() {
            return Some(base("type_text", Some(t)));
        }
    }
    None
}

/// Split "<app> write|type <text>" (optionally "in ", "into ", "open ") into
/// the app to focus and the words to type. `None` when the phrase is not that
/// shape, which sends it to the model unchanged.
fn typed_into(phrase: &str) -> Option<(String, String)> {
    let p = phrase.trim();
    let p = p.strip_prefix("open ").unwrap_or(p);
    let p = p.strip_prefix("in ").unwrap_or(p);
    let p = p.strip_prefix("into ").unwrap_or(p);
    let p = p.trim().trim_end_matches('.');
    for verb in [
        " and write ",
        " to write ",
        " write ",
        " and type ",
        " to type ",
        " type ",
    ] {
        if let Some((app, text)) = p.split_once(verb) {
            let app = app.trim().trim_start_matches("the ").trim();
            let text = text.trim();
            if !app.is_empty() && !text.is_empty() && app.split_whitespace().count() <= 3 {
                return Some((app.to_string(), text.to_string()));
            }
        }
    }
    None
}

/// Is this phrase a cancellation of whatever is currently running? Checked
/// before `fast`, so "cancel timer"/"stop timer" stay timer commands: the
/// gate only fires when there is no real action behind the cancel word.
pub fn cancel_intent(phrase: &str) -> bool {
    // Bare "exit" is "let me out of this listening run", not a request to
    // close an app: the VLM used to hear it as `close_app` and kill the
    // current window. With an app name ("exit chrome") it stays a real
    // close-app command.
    let normalized = phrase
        .trim()
        .trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
        .to_ascii_lowercase();
    let bare = normalized
        .strip_prefix("please ")
        .unwrap_or(&normalized)
        .trim();
    if bare == "exit" {
        return true;
    }
    if fast(phrase).is_some() {
        return false;
    }
    let p = phrase.to_ascii_lowercase();
    // "cancel the timer" means the timer, not the run.
    if p.contains("timer") && (p.contains("cancel") || p.contains("stop")) {
        return false;
    }
    const WORDS: &[&str] = &["cancel", "abort", "nevermind", "stop", "nope"];
    if p.split_whitespace().any(|w| WORDS.contains(&w)) {
        return true;
    }
    const PHRASES: &[&str] = &[
        "never mind",
        "forget it",
        "scratch that",
        "call it off",
        "dont bother",
        "don't bother",
    ];
    PHRASES.iter().any(|s| p.contains(s))
}

/// One line for the pill while `decide` grabs the screen: a quip about the
/// phrase — bare "thinking…" says nothing about what was heard.
pub fn thinking_line(phrase: &str) -> String {
    let p = phrase.to_ascii_lowercase();
    let quip = if p.contains("weather") {
        "peeking out the window"
    } else if p.contains("time") || p.contains("date") {
        "checking the clock"
    } else if p.contains("battery") {
        "checking my will to live"
    } else if p.contains("cpu") || p.contains("memory") || p.contains("disk") {
        "asking the task manager nicely"
    } else if p.contains("volume") || p.contains("mute") {
        "warming up the eardrums"
    } else if p.contains("timer") {
        "counting on my fingers"
    } else if p.contains("wifi") || p.contains("bluetooth") {
        "waving at the antennae"
    } else if p.contains("screenshot") {
        "squinting at the screen"
    } else if p.contains("search") || p.contains("google") {
        "googling like it is a skill"
    } else if p.contains("play") || p.contains("music") || p.contains("track") {
        "air-drumming first"
    } else if p.contains("lock") || p.contains("sleep") {
        "checking if you are really leaving"
    } else if p.contains("open") || p.contains("launch") {
        "finding the right button"
    } else {
        "untangling your words"
    };
    format!("{quip}…")
}

/// Ask the model for one decision. `None` when the runtime, the model files,
/// the capture or the parse fails — a zero-shot miss is `action: "none"`,
/// a missing runtime is `None`.
pub fn decide(phrase: &str) -> Option<Decision> {
    if let Some(d) = fast(phrase) {
        log::info!("vlm: fast {phrase:?} -> {}", d.action);
        return Some(d);
    }
    let (server, model, mmproj) = match runtime_paths() {
        Some(p) => p,
        None => {
            log::warn!("vlm: no runtime (gguf or llama-server missing)");
            return None;
        }
    };
    let bmp = std::env::temp_dir().join("arc-vlm-screen.bmp");
    if !capture_primary(&bmp) {
        log::warn!("vlm: screen grab failed");
        return None;
    }
    let bytes = std::fs::read(&bmp).ok()?;
    let _ = std::fs::remove_file(&bmp);
    log::info!("vlm: grabbed {} bytes of screen", bytes.len());
    ensure_server(&server, &model, &mmproj)?;
    log::info!("vlm: server up, posting");
    // The port answers before the weights are in: a just-spawned server returns
    // 503 ("Loading model") for ~15 s, which a single try reads as a miss.
    let body = body_for(phrase, &bytes);
    let mut respawned = false;
    let mut busy = 0u32;
    let reply = loop {
        match post(&body) {
            Ok(r) => break r,
            // A cold server answers 503 while the weights load, and can drop a
            // socket mid-load (status 0). Both are "still warming", not a miss:
            // keep polling for up to 20 s before treating it as a dead server.
            Err(503) | Err(0) if busy < 40 => {
                busy += 1;
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            Err(_) if !respawned => {
                respawned = true;
                log::info!("vlm: post missed, one respawn");
                // Server died between the health check and the POST: one respawn.
                ensure_server(&server, &model, &mmproj)?;
            }
            Err(status) => {
                log::warn!("vlm: gave up after status {status} ({busy} busy polls)");
                return None;
            }
        }
    };
    log::info!("vlm: reply {} bytes", reply.len());
    let decided = parse_reply(&reply).or_else(|| {
        let head: String = reply.chars().take(200).collect();
        log::warn!("vlm: no decision in model output: {head}");
        None
    });
    // TEMP: one line per turn so a silent miss is auditable in the stderr log.
    log::info!(
        "vlm: {phrase:?} -> {:?}",
        decided
            .as_ref()
            .map(|d| (&d.action, d.query.as_deref(), d.confidence))
    );
    decided
}

const PORT: u16 = 8765;

/// Chat body: the prompt, then the screenshot as a data URI. Thinking stays
/// off — the reasoning block eats the whole token budget before the JSON.
fn body_for(phrase: &str, bmp: &[u8]) -> String {
    format!(
        r#"{{"model":"arc","temperature":0,"max_tokens":200,"chat_template_kwargs":{{"enable_thinking":false}},"messages":[{{"role":"system","content":"Reply with JSON only."}},{{"role":"user","content":[{{"type":"text","text":{}}},{{"type":"image_url","image_url":{{"url":"data:image/bmp;base64,{}"}}}}]}}]}}"#,
        serde_json::to_string(&prompt_for(phrase)).unwrap_or_default(),
        base64(bmp),
    )
}

/// Bring the server up if it is not already listening. Returns `false` when it
/// never came up (no runtime, driver, or model) so the caller reports a miss.
fn ensure_server(server: &PathBuf, model: &Path, mmproj: &Path) -> Option<()> {
    if TcpStream::connect(("127.0.0.1", PORT)).is_ok() {
        return Some(());
    }
    if !server.is_file() {
        log::warn!("vlm: no llama-server at {}", server.display());
        return None;
    }
    let mut cmd = Command::new(server);
    cmd.args([
        "-m",
        &model.to_string_lossy(),
        "--mmproj",
        &mmproj.to_string_lossy(),
        "-ngl",
        "99",
        "-c",
        "4096",
        "--host",
        "127.0.0.1",
        "--port",
        &PORT.to_string(),
    ])
    // The CUDA runtime DLLs live with the whisper build; the server refuses to
    // start (missing shared library) without them on PATH.
    .env("PATH", server_path(server))
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    // DETACHED_PROCESS: the server outlives a restart of the overlay, so the
    // second launch costs a request instead of a reload.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0000_0008);
    }
    cmd.spawn().ok()?;
    // 2.7 GB of weights: ~15 s before the port answers.
    for _ in 0..120 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if TcpStream::connect(("127.0.0.1", PORT)).is_ok() {
            return Some(());
        }
    }
    log::warn!("vlm: server did not come up");
    None
}

fn server_path(server: &std::path::Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = server.parent() {
        dirs.push(d.to_path_buf());
        // The CUDA runtime (cudart/cublas) ships separately from the backend
        // build, under backends/vendor; without it llama-server exits at once
        // with a missing-DLL error.
        if let Some(backends) = d.parent() {
            if let Ok(list) = std::fs::read_dir(backends.join("vendor")) {
                dirs.extend(list.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
    }
    dirs.push(PathBuf::from(r"E:\models\whisper-bin\Release"));
    if let Ok(p) = std::env::var("PATH") {
        dirs.push(PathBuf::from(p));
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// One POST to the local server; the body of the reply, or `None` on a
/// non-200 / dead socket. No chunked encoding: `Connection: close` and read to
/// EOF, which is all a localhost llama-server ever needs.
fn post(body: &str) -> Result<String, u16> {
    let mut s = TcpStream::connect(("127.0.0.1", PORT)).map_err(|_| 0u16)?;
    // A cold first request runs ~3 s; the timeout bounds the worst case.
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(120)));
    write!(s, "{}", request(body)).map_err(|_| 0u16)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|_| 0u16)?;
    let status = std::str::from_utf8(&raw[9..12.min(raw.len())])
        .ok()
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 200 {
        let head = &raw[..raw.len().min(120)];
        log::warn!(
            "vlm: status {status}: {}",
            String::from_utf8_lossy(head)
                .replace('\r', " ")
                .replace('\n', " ")
        );
        return Err(status);
    }
    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(0u16)? + 4;
    let json: serde_json::Value = serde_json::from_slice(&raw[head_end..]).map_err(|_| 0u16)?;
    json["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or(0u16)
}

/// The raw request bytes. HTTP needs CRLF line ends: the server reads headers
/// up to the first blank line, so a bare LF pair hands it a headerless request
/// that it answers with a 400 and the command silently never runs.
fn request(body: &str) -> String {
    format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    )
}

/// Standard base64, no padding games: the caller is a data URI.
fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The zero-shot instruction: one JSON object, no prose, from the vocab.
/// Commands act; general questions get a short spoken reply in `query`.
fn prompt_for(phrase: &str) -> String {
    format!(
        "The image is the user's current desktop screen. The user spoke the \
         phrase: \"{phrase}\". Decide what to do. If it asks for a computer \
         action, pick the one command from this list: {ACTIONS:?}. Use open_app \
         for any program by name, even one not listed here. Use action \"answer\" \
         for a general knowledge question, definition, explanation, calculation, \
         advice, greeting, or any question about the screen; put the reply in \
         query as one short, direct spoken sentence, plain text with no \
         markdown, at most 70 characters. Use the screen context when the \
         question is about it. Do not use \"answer\" when the app can perform the request itself. \
         Use \"none\" only for an empty or unintelligible fragment. Reply with \
         exactly one JSON object and nothing else: {{\"action\": <label>, \
         \"query\": <string or null>, \"confidence\": <number 0 to 1>}}. Fill \
         query like this for commands: volume_set takes just the number; \
         search_web and search_images take the words to look up; play_music takes \
         the song or artist; open_app takes the name of the program, as spoken; \
         open_settings takes the page they named; weather takes the day the \
         phrase names (today, tomorrow, day after tomorrow); type_text takes the \
         literal words to type into whatever is focused; every other command \
         label uses null. When the phrase asks for two things in a row (open \
         something, then type or search), put the second step as an object in a \
         \"then\" array. When the phrase names an app to work inside (\"in notepad \
         write hello\"), the app comes first: open_app, then the typing or search \
         as the second step."
    )
}

/// Pull the first balanced JSON object out of a chat reply and validate it.
fn parse_decision(text: &str) -> Option<Decision> {
    let start = text.find('{')?;
    let end = text[start..].find('}')? + start;
    let d: Decision = serde_json::from_str(&text[start..=end]).ok()?;
    (ACTIONS.contains(&d.action.as_str())).then_some(d)
}

/// A model reply -> decision. The schema asks for JSON, but a general question
/// can still come back as plain prose; accept that as an `answer` rather than
/// dropping a useful reply. Malformed/foreign JSON is still rejected so a bad
/// command cannot masquerade as something to say.
fn parse_reply(text: &str) -> Option<Decision> {
    if let Some(d) = parse_decision(text) {
        return Some(d);
    }
    let t = text.trim();
    if t.is_empty() || t.starts_with('{') || t.starts_with('[') || t.contains("\"action\"") {
        return None;
    }
    let mut clean = t.trim_matches(|c| c == '"' || c == ' ' || c == '\n' || c == '\r');
    for prefix in ["Answer:", "answer:"] {
        if let Some(rest) = clean.strip_prefix(prefix) {
            clean = rest.trim();
        }
    }
    if clean.is_empty() || clean.chars().count() > 600 {
        return None;
    }
    Some(Decision {
        action: "answer".into(),
        door: None,
        room: None,
        query: Some(clean.to_string()),
        confidence: 0.5,
        then: None,
    })
}

/// `ARC_VLM_DIR` (gguf + mmproj) else beside the exe else the dev copy;
/// the server likewise `ARC_VLM_SERVER` -> exe dir -> the CUDA build shipped
/// with LM Studio (the plain llama.cpp build here is CPU-only: 73 s/answer).
fn runtime_paths() -> Option<(PathBuf, PathBuf, PathBuf)> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("ARC_VLM_DIR") {
        dirs.push(d.into());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.join("models/qwen3.5-4b"));
        }
    }
    dirs.push("E:/models/Qwen3.5-4B".into());
    let dir = dirs.into_iter().find(|d| {
        d.join("Qwen3.5-4B-Q4_K_M.gguf").is_file() && d.join("mmproj-F16.gguf").is_file()
    })?;

    let mut servers: Vec<PathBuf> = Vec::new();
    if let Ok(c) = std::env::var("ARC_VLM_SERVER") {
        servers.push(c.into());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            servers.push(d.join("llama-server.exe"));
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let backends = PathBuf::from(home).join(".lmstudio/extensions/backends");
        if let Ok(list) = std::fs::read_dir(&backends) {
            let mut cuda: Vec<PathBuf> = list
                .flatten()
                .map(|e| e.path().join("llama-server.exe"))
                .filter(|p| p.is_file())
                .collect();
            // Highest runtime version first; any of them is new enough.
            cuda.sort();
            servers.extend(cuda.into_iter().rev());
        }
    }
    let server = servers.into_iter().find(|p| p.is_file())?;

    Some((
        server,
        dir.join("Qwen3.5-4B-Q4_K_M.gguf"),
        dir.join("mmproj-F16.gguf"),
    ))
}

/// BitBlt the primary monitor into `path` as an uncompressed 24bpp BMP —
/// stb_image reads it, and hand-rolling it beats a PNG encoder dependency.
fn capture_primary(path: &std::path::Path) -> bool {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        if sw <= 0 || sh <= 0 {
            return false;
        }
        // The vision tower fumbles a full 1440p grab ("failed to prepare
        // attention ubatches"), so the grab is halved down to a 1024 px long
        // edge; the model reads layout, not pixels.
        let scale = (1024.0 / sw.max(sh) as f32).min(1.0);
        let w = ((sw as f32) * scale).round().max(1.0) as i32;
        let h = ((sh as f32) * scale).round().max(1.0) as i32;
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let prev = SelectObject(mem, HGDIOBJ(bmp.0));
        let _ = SetStretchBltMode(mem, HALFTONE);
        let ok = StretchBlt(mem, 0, 0, w, h, Some(screen), 0, 0, sw, sh, SRCCOPY);
        if !ok.as_bool() {
            SelectObject(mem, prev);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return false;
        }
        // 24bpp rows are padded to 4 bytes; bottom-up like a classic BMP.
        let stride = (w * 3 + 3) & !3;
        let mut pixels = vec![0u8; (stride * h) as usize];
        let hdr = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = hdr;
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h.unsigned_abs(),
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, prev);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if lines == 0 {
            return false;
        }
        // BMP file header (14) + info header, then the raw rows.
        let data = pixels.len() as u32;
        let file_size = 14 + 40 + data;
        let mut file: Vec<u8> = Vec::with_capacity(file_size as usize);
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&file_size.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&hdr.biSize.to_le_bytes());
        file.extend_from_slice(&hdr.biWidth.to_le_bytes());
        file.extend_from_slice(&hdr.biHeight.to_le_bytes());
        file.extend_from_slice(&hdr.biPlanes.to_le_bytes());
        file.extend_from_slice(&hdr.biBitCount.to_le_bytes());
        file.extend_from_slice(&BI_RGB.0.to_le_bytes());
        file.extend_from_slice(&data.to_le_bytes());
        file.extend_from_slice(&2835u32.to_le_bytes()); // 72 DPI
        file.extend_from_slice(&2835u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&pixels);
        std::fs::write(path, file).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_is_json_shaped() {
        let p = prompt_for("open chrome");
        assert!(p.contains("open chrome"));
        assert!(p.contains("open_chrome"));
        assert!(p.contains("search_web"));
        assert!(p.contains("JSON"));
    }

    #[test]
    fn parse_extracts_object_from_prose() {
        let d = parse_decision(
            "Here you go:\n{\"action\": \"search_web\", \"query\": \"banana bread\", \"confidence\": 0.87}\n",
        )
        .expect("parse");
        assert_eq!(d.action, "search_web");
        assert_eq!(d.query.as_deref(), Some("banana bread"));
        assert!((d.confidence - 0.87).abs() < 1e-6);
    }

    #[test]
    fn parse_rejects_foreign_labels() {
        assert!(parse_decision("{\"action\": \"launch_missiles\"}").is_none());
        assert!(parse_decision("no json here").is_none());
    }

    #[test]
    fn json_answer_rides_in_query() {
        let d = parse_reply(
            "{\"action\": \"answer\", \"query\": \"Paris is the capital of France.\", \"confidence\": 0.98}",
        )
        .expect("answer decision");
        assert_eq!(d.action, "answer");
        assert_eq!(d.query.as_deref(), Some("Paris is the capital of France."));
        let _ = d.confidence;
    }

    #[test]
    fn plain_prose_answer_is_accepted_but_bad_json_is_not() {
        let d = parse_reply("Answer: Paris is the capital of France.").expect("prose answer");
        assert_eq!(d.action, "answer");
        assert_eq!(d.query.as_deref(), Some("Paris is the capital of France."));
        assert!(parse_reply("{\"action\": \"launch_missiles\"}").is_none());
        assert!(parse_reply("[not a decision]").is_none());
    }

    #[test]
    fn request_uses_crlf_and_matches_the_body_length() {
        let body = "{\"a\":\"\u{e9}\"}";
        let r = request(body);
        assert!(r.starts_with("POST /v1/chat/completions HTTP/1.1\r\nHost: "));
        let head = r.find("\r\n\r\n").expect("blank line ends the headers");
        assert_eq!(&r[head + 4..], body);
        assert!(r[..head].contains(&format!("Content-Length: {}", body.len())));
    }

    /// The cancel phrase must not eat the timer commands that merely begin
    /// with "cancel"/"kill" — those still decide as timer stops.
    #[test]
    fn cancel_phrase_leaves_timer_commands_to_the_model() {
        assert!(cancel_intent("never mind"));
        assert!(cancel_intent("forget it"));
        assert!(cancel_intent("stop listening"));
        assert!(cancel_intent("cancel that"));
        assert!(!cancel_intent("cancel the timer"));
        assert!(!cancel_intent("cancel timer for ten minutes"));
        assert!(!cancel_intent("kill the timer"));
    }

    #[test]
    fn bare_exit_cancels_but_exit_with_an_app_does_not() {
        assert!(cancel_intent("exit"));
        assert!(cancel_intent("please exit"));
        assert!(!cancel_intent("exit chrome"));
        assert!(!cancel_intent("close window"));
        assert!(!cancel_intent("close the app"));
    }

    /// The real thing: one screen grab + one phrase through the actual model.
    /// Ignored because it needs the 3.4 GB GGUF on disk and a minute of CPU —
    /// run with `cargo test vlm_zero_shot -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn vlm_zero_shot_json_from_screenshot() {
        let d = decide("open chrome and search banana").expect("vlm runtime + model");
        println!("decision: {d:?}");
        assert!(ACTIONS.contains(&d.action.as_str()));
        assert_ne!(
            d.action, "none",
            "spoken command must not read as no command"
        );
        assert!(d.confidence >= 0.0 && d.confidence <= 1.0);
    }

    fn act(p: &str) -> Option<(String, Option<String>)> {
        fast(p).map(|d| (d.action, d.query))
    }

    #[test]
    fn panel_phrases_resolve_without_the_model() {
        assert_eq!(act("brightness up"), Some(("brightness_up".into(), None)));
        assert_eq!(act("brighter"), Some(("brightness_up".into(), None)));
        assert_eq!(
            act("set brightness to 40"),
            Some(("brightness_set".into(), Some("40".into())))
        );
        assert_eq!(act("turn off wifi"), Some(("wifi_off".into(), None)));
        assert_eq!(
            act("toggle bluetooth"),
            Some(("bluetooth_toggle".into(), None))
        );
        assert_eq!(act("close window"), Some(("close_app".into(), None)));
        assert_eq!(act("paste"), Some(("paste".into(), None)));
        assert_eq!(
            act("switch to notepad"),
            Some(("focus_app".into(), Some("notepad".into())))
        );
        for label in [
            "brightness_up",
            "brightness_down",
            "wifi_on",
            "wifi_off",
            "wifi_toggle",
            "bluetooth_on",
            "bluetooth_off",
            "bluetooth_toggle",
            "close_app",
            "copy",
            "paste",
        ] {
            assert!(
                ACTIONS.contains(&label),
                "{label} missing from the question set"
            );
            assert!(
                !crate::services::actions::effects_for(label).is_empty(),
                "{label} has no effect"
            );
        }
        // The two query-carrying labels resolve through their own helpers.
        assert!(ACTIONS.contains(&"brightness_set"));
        assert!(crate::services::actions::brightness_effect("40").is_some());
        assert!(ACTIONS.contains(&"focus_app"));
        assert!(crate::services::actions::focus_effect("notepad").is_some());
    }

    #[test]
    fn app_phrases_never_reach_the_model() {
        assert_eq!(
            act("Open Discord"),
            Some(("open_app".into(), Some("discord".into())))
        );
        assert_eq!(act("launch steam").unwrap().0, "open_app");
        assert_eq!(
            act("open the telegram app").unwrap().1.unwrap(),
            "telegram app"
        );
    }

    #[test]
    fn app_then_type_is_parsed_without_the_model() {
        let d = fast("in notepad write hello").expect("parsed");
        assert_eq!(d.action, "open_app");
        assert_eq!(d.query.as_deref(), Some("notepad"));
        let then = d.then.expect("typing step");
        assert_eq!(then[0].action, "type_text");
        assert_eq!(then[0].query.as_deref(), Some("hello"));
        assert_eq!(
            fast("open notepad and type hi").unwrap().query.as_deref(),
            Some("notepad")
        );
        assert!(fast("open notepad").unwrap().then.is_none());
    }

    #[test]
    fn compound_and_long_phrases_still_go_to_the_model() {
        assert_eq!(act("open youtube and play lofi"), None);
        assert_eq!(act("what is this window on the left"), None);
    }

    #[test]
    fn media_and_system_verbs() {
        assert_eq!(act("louder").unwrap().0, "volume_up");
        assert_eq!(
            fast("volume 100").map(|d| (d.action, d.query)),
            Some(("volume_set".to_string(), Some("100".to_string())))
        );
        assert_eq!(
            fast("increase the volume to 40%").map(|d| (d.action, d.query)),
            Some(("volume_set".to_string(), Some("40".to_string())))
        );
        assert_eq!(
            fast("set volume 30").map(|d| (d.action, d.query)),
            Some(("volume_set".to_string(), Some("30".to_string())))
        );
        assert_eq!(act("mute").unwrap().0, "mute_toggle");
        assert_eq!(act("take a screenshot").unwrap().0, "screenshot");
        assert_eq!(
            act("search for rust closures"),
            Some(("search_web".into(), Some("rust closures".into())))
        );
    }

    #[test]
    fn decide_takes_the_fast_hit_without_a_runtime() {
        // A fast hit must not touch the gguf: this machine may not have it.
        let d = decide("open spotify").expect("fast hit");
        assert_eq!(d.action, "open_app");
    }

    #[test]
    fn every_status_phrase_resolves_to_its_own_action() {
        // The table is the only list: a row must be a known action and every
        // phrase must hit it without a screen grab or the model.
        for (action, phrases) in crate::services::answers::PHRASES {
            assert!(ACTIONS.contains(action), "{action} not in ACTIONS");
            for phrase in *phrases {
                assert_eq!(
                    fast(phrase).map(|d| d.action),
                    Some(action.to_string()),
                    "{phrase}"
                );
            }
        }
    }

    #[test]
    fn a_trailing_filler_word_still_hits_the_table() {
        // Spoken questions trail "today"/"now"/"like"; each must resolve in
        // the table instead of paying a screen grab and the model.
        for (phrase, action) in [
            ("what's the weather today", "weather"),
            ("what's the weather like today", "weather"),
            ("what time is it now", "check_time"),
            ("what's playing right now", "what_is_playing"),
            ("what's today", "check_date"),
        ] {
            assert_eq!(
                fast(phrase).map(|d| d.action),
                Some(action.to_string()),
                "{phrase}"
            );
        }
        // A named day travels in `query`, so the answer reads the right row.
        assert_eq!(
            fast("what's the weather tomorrow").map(|d| (d.action, d.query)),
            Some(("weather".to_string(), Some("tomorrow".to_string())))
        );
    }
}
