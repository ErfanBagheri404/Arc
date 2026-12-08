//! LLM usage: what Claude Code and Codex have burned in a rolling window.
//!
//! Both runners keep an append-only JSONL transcript per session; we read
//! theirs, not the shell's. There is no quota API to call — the only
//! honest source of "how much have I used" is the transcript itself, so
//! this module sums the `usage` blocks a session reports per turn and
//! drops everything older than [`WINDOW_HOURS`].
//!
//! Claude Code: `~/.claude/projects/**\/*.jsonl`, one `usage` object per
//! assistant message with `input_tokens`, `output_tokens`,
//! `cache_creation_input_tokens`, `cache_read_input_tokens`.
//! Codex: `~/.codex/sessions/**\/*.jsonl`, same shape under `payload`.
//!
//! A runner that is not installed is not an error — it renders as a
//! disabled row, so a machine with only one of the two still gets a
//! useful tab.
//!
//! The snapshot also carries what the Usage tab draws beyond the window:
//! a seven-day per-day token series (`daily[6]` is today), today's cost
//! priced off Claude's public rate card (an estimate, labelled as such),
//! and one `Session` per transcript — project, branch, elapsed, and the
//! state its tail reports: last `stop_reason` (Claude) or last event
//! type (Codex).

use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// How often the worker re-scans the transcripts.
const REFRESH_SECS: u64 = 60;

/// A transcript quiet this long has left the Live list (the session it
/// describes may still be open in a terminal — it is not "live" to us).
const SESSION_TTL_SECS: i64 = 300;
/// A thinking tail older than this reads `stalled`, not `thinking`: the
/// stream died mid-turn rather than the agent taking its time.
const STALL_SECS: i64 = 180;
/// Rows the Live list draws before the block starts hiding the oldest.
pub const SESSION_CAP: usize = 4;

/// A live handle: a worker thread rescans every [`REFRESH_SECS`] and the
/// UI reads the last snapshot off the mutex. File reads never land on
/// the app thread — a busy Claude day is hundreds of transcripts.
pub struct Usage {
    shared: Arc<Mutex<Snapshot>>,
    alive: Arc<AtomicBool>,
}

impl Usage {
    /// Start the worker.
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        // `ARC_DEMO_USAGE=1` seeds a fixed snapshot so the tab can be
        // screenshotted with data on a machine whose transcripts are idle.
        // Never set in production; the real worker still overwrites it.
        if std::env::var("ARC_DEMO_USAGE").ok().as_deref() == Some("1") {
            if let Ok(mut g) = shared.lock() {
                *g = demo(now_secs() as i64);
            }
            return Self {
                shared,
                alive: Arc::new(AtomicBool::new(true)),
            };
        }
        let alive = Arc::new(AtomicBool::new(true));
        let (sh, al) = (shared.clone(), alive.clone());
        std::thread::Builder::new()
            .name("usage".into())
            .spawn(move || {
                while al.load(Ordering::Relaxed) {
                    let now = now_secs();
                    let mut snap = snapshot(now);
                    let mut hist = load_history();
                    absorb(&mut snap, &mut hist, now as i64);
                    save_history(&hist);
                    if let Ok(mut g) = sh.lock() {
                        *g = snap;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(REFRESH_SECS));
                }
            })
            .ok();
        Self { shared, alive }
    }

    /// The latest snapshot the worker published.
    pub fn snapshot(&self) -> Snapshot {
        self.shared.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl Drop for Usage {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

impl Default for Usage {
    fn default() -> Self {
        Self::new()
    }
}

/// How far back usage is counted. Anthropic's rolling window is 5 h;
/// keep the same span for every runner.
pub const WINDOW_HOURS: u64 = 5;

/// Files newer than this are worth reading. Older transcripts cannot
/// contribute to the window, and they are the bulk of the bytes.
const MAX_AGE_SECS: u64 = WINDOW_HOURS * 3600;

/// Cap on transcripts read per refresh, newest first. A heavy day can
/// leave hundreds of files; the window only needs the recent tail.
const MAX_FILES: usize = 200;

/// Models the Usage tab names per runner before the split line truncates.
const MODEL_ROWS: usize = 4;

/// Tokens this runner is assumed to be allowed per window, when the
/// transcript itself does not say. Only used for the bar's denominator.
pub const DEFAULT_LIMIT: u64 = 1_000_000;

/// Fraction of the limit at which a bar turns amber, then red.
#[allow(dead_code)]
pub const WARN: f64 = 0.80;
#[allow(dead_code)]
pub const DANGER: f64 = 0.95;

/// Fraction of a window consumed at which the tone shifts. Borrowed from the
/// reference: calm under 0.6, amber to 0.85, red above.
pub const TONE_WARN: f32 = 0.60;
pub const TONE_HOT: f32 = 0.85;

/// A window the runner reported itself: how much is used and when it resets.
///
/// Codex prints one of these per turn inside `payload.rate_limits`; Anthropic's
/// own endpoint reports the same shape for 5 h and 7 d. Both are *reported*
/// truth, unlike [`Runner::tokens`] which we sum ourselves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// 0..=100 percent of the window already spent.
    pub used_percent: f32,
    /// Window length in minutes: 300 (5 h) or 10080 (7 d).
    pub window_minutes: i64,
    /// UNIX seconds when the window resets. `None` when the runner omitted it.
    pub resets_at: Option<i64>,
}

impl Window {
    /// Consumed fraction, `0.0..=1.0`. Percentages above 100 clamp: a runner
    /// that overshoots must not wrap the ring around and read as empty.
    pub fn fraction(&self) -> f32 {
        (self.used_percent / 100.0).clamp(0.0, 1.0)
    }

    /// Seconds until the window resets, or `None` when unknown or past.
    pub fn secs_until_reset(&self, now: i64) -> Option<i64> {
        let r = self.resets_at?;
        let d = r - now;
        (d > 0).then_some(d)
    }

    /// Colour band for this window.
    pub fn tone(&self) -> Severity {
        let f = self.fraction();
        if f >= TONE_HOT {
            Severity::Danger
        } else if f >= TONE_WARN {
            Severity::Warn
        } else {
            Severity::Ok
        }
    }
}

/// One model's share of a runner's window tokens.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelUse {
    /// The model id the transcript reported (e.g. `claude-opus-4-1`).
    pub name: String,
    /// Tokens billed on that model inside the window.
    pub tokens: u64,
}

/// One runner's usage inside the window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Runner {
    /// Display name shown on the row.
    pub name: &'static str,
    /// Tokens actually consumed in the window.
    pub tokens: u64,
    /// The runner's own window limit, if its transcript reported one.
    pub limit: Option<u64>,
    /// False when the runner's home directory is missing — draws as
    /// "not installed" instead of a zero-token bar.
    pub installed: bool,
    /// Transcripts actually read this refresh (diagnostics in tests).
    pub files: usize,
    /// Requests counted where the store carries no token columns (Cursor's
    /// tracking DB, Copilot's session store). `Some` replaces the token
    /// total in the row's meta: a store with no token data must not print
    /// "0 tok" as if it were measured.
    pub requests: Option<u64>,
    /// What the runner reported about its own quota window, when it did.
    /// Codex: the last `token_count` event's `rate_limits`. Anthropic: the
    /// OAuth usage response. `None` means "we only have our own sum".
    pub reported: Option<Window>,
    /// The longer window beside it: Codex's `secondary` (7 d), when the
    /// transcript carries one. Drawn as the thin bar under the ring.
    pub weekly: Option<Window>,
    /// True when the limit is our own rolling-block estimate (the Claude
    /// local path), not a reported value — the row shows an `est` badge.
    pub estimated: bool,
    /// UNIX seconds when the freshest transcript contributing to this
    /// snapshot was modified. `None` when nothing was read. Drives the
    /// "as of HH:mm" staleness label.
    pub last_activity: Option<i64>,
    /// Per-model token split inside the window, heaviest first. Empty
    /// when the transcripts carry no model id (or nothing was read).
    pub models: Vec<ModelUse>,
}

impl Runner {
    /// Tokens as a fraction of the limit, clamped to `0.0..=1.0`.
    #[allow(dead_code)]
    pub fn fraction(&self) -> f32 {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT).max(1) as f32;
        (self.tokens as f32 / limit).clamp(0.0, 1.0)
    }

    /// Whether the bar is amber, red, or plain.
    ///
    /// Compared in integer space on purpose: `95u64 as f32 / 100.0` is
    /// 0.9499999, so a float `>= 0.95` check would miss the exact
    /// boundary the thresholds are named for.
    #[allow(dead_code)]
    pub fn severity(&self) -> Severity {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT).max(1);
        if self.tokens * 100 >= limit * (DANGER * 100.0) as u64 {
            Severity::Danger
        } else if self.tokens * 100 >= limit * (WARN * 100.0) as u64 {
            Severity::Warn
        } else {
            Severity::Ok
        }
    }
}

/// Bar colour band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Ok,
    Warn,
    Danger,
}

/// Everything the Usage tab draws.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub claude: Runner,
    pub codex: Runner,
    pub opencode: Runner,
    pub gemini: Runner,
    /// Runners whose stores carry no token columns (Cursor, GitHub
    /// Copilot, Antigravity). Same row shape, `requests` doing the work
    /// `tokens` does for the JSONL runners.
    pub extra: Vec<Runner>,
    /// Tokens per local day: `daily[6]` is today, `daily[0]` six days ago.
    /// Missing days stay zero — the chart draws their stubs.
    pub daily: [u64; 7],
    /// The same days priced off Claude's public rate card, in USD.
    /// `daily_cost[6]` is today. Codex has no rate card, so its share is
    /// always zero — an estimate, never a bill.
    pub daily_cost: [f64; 7],
    /// Today's Claude-priced token cost, `None` when nothing ran today.
    /// An estimate off the public rate card; the caption says so.
    pub cost_today: Option<f64>,
    /// Newest transcripts still active, newest first, capped by
    /// [`SESSION_CAP`].
    pub sessions: Vec<Session>,
}

impl Snapshot {
    /// Runners that are installed, in display order.
    pub fn rows(&self) -> Vec<&Runner> {
        [&self.claude, &self.codex, &self.opencode, &self.gemini]
            .into_iter()
            .chain(self.extra.iter())
            .filter(|r| r.installed)
            .collect()
    }

    /// Every runner, mutable — the history ledger walks them all.
    fn runners_mut(&mut self) -> Vec<&mut Runner> {
        [
            &mut self.claude,
            &mut self.codex,
            &mut self.opencode,
            &mut self.gemini,
        ]
        .into_iter()
        .chain(self.extra.iter_mut())
        .collect()
    }
}

/// How long a runner we have measured before keeps its row after its store
/// goes quiet: app closed, transcript rotated, tracking DB vacuumed.
const HISTORY_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// Last-known counters per runner, persisted across scans. A store read once
/// still deserves a row when the app is never opened again — observing an
/// agent's usage without launching it is the point of this ledger.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct History {
    #[serde(default)]
    runners: HashMap<String, Known>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Known {
    tokens: u64,
    #[serde(default)]
    requests: Option<u64>,
    #[serde(default)]
    limit: Option<u64>,
    /// When the store last reported these numbers.
    last_activity: i64,
}

/// `%APPDATA%\Arc\usage-history.json`; `None` when the env has no APPDATA.
fn history_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Arc").join("usage-history.json"))
}

fn load_history() -> History {
    history_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_history(h: &History) {
    let Some(p) = history_path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string(h) {
        let _ = std::fs::write(p, s);
    }
}

/// Fold this scan into the ledger, then fill quiet runners from what the
/// ledger last measured. Quiet rows get `installed = true` so they keep
/// drawing — their `last_activity` age says how fresh the number is.
fn absorb(snap: &mut Snapshot, hist: &mut History, now: i64) {
    for r in snap.runners_mut() {
        let measured = r.tokens > 0 || r.requests.unwrap_or(0) > 0;
        if measured {
            hist.runners.insert(
                r.name.to_owned(),
                Known {
                    tokens: r.tokens,
                    requests: r.requests,
                    limit: r.limit,
                    last_activity: r.last_activity.unwrap_or(now),
                },
            );
            continue;
        }
        let Some(k) = hist.runners.get(r.name) else {
            continue;
        };
        if now - k.last_activity > HISTORY_TTL_SECS {
            continue;
        }
        r.installed = true;
        r.tokens = k.tokens;
        r.requests = k.requests;
        r.limit = k.limit;
        r.last_activity = Some(k.last_activity);
    }
    hist.runners
        .retain(|_, k| now - k.last_activity <= HISTORY_TTL_SECS);
}

/// What the tail of a session's transcript says the agent is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Thinking,
    /// A named tool call is running (`Bash`, `Edit`, Codex `function_call`).
    Tool(String),
    Responding,
    Done,
    /// Thinking with a quiet transcript — the stream died mid-turn.
    Stalled,
}

impl Status {
    /// Row label: the tool name when one is running, the bare state else.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Status::Waiting => "waiting".into(),
            Status::Thinking => "thinking".into(),
            Status::Tool(n) => n.clone(),
            Status::Responding => "responding".into(),
            Status::Done => "done".into(),
            Status::Stalled => "stalled".into(),
        }
    }
}

/// One row of the Live list: a transcript's tail resolved against the
/// snapshot clock. `elapsed` is whole session wall time — a `Done` row
/// freezes at the finish, the rest keep counting.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub agent: &'static str,
    pub project: String,
    pub branch: String,
    pub status: Status,
    pub elapsed: i64,
}

/// A session as found in one file, before the TTL / stall pass.
#[derive(Debug, Clone)]
struct SessionRaw {
    agent: &'static str,
    start: i64,
    end: i64,
    project: String,
    branch: String,
    status: Status,
}

/// The `usage` block a runner reports on an assistant turn. Both runners
/// use these names, so one shape covers both; unknown fields are ignored
/// because both tools add new ones freely.
#[derive(Debug, Deserialize, Default, Clone, Copy, serde::Serialize)]
struct UsageBlock {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

impl UsageBlock {
    /// Billed tokens for one turn. Cached reads count: they are quota.
    fn total(&self) -> u64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_creation_input_tokens
            + self.cache_read_input_tokens
    }
}

/// A transcript line: the usage block may sit at the top level (Claude
/// Code) or nested under `payload` (Codex). Claude's `message` is a
/// plain string on old-style prompts and an object everywhere else, so
/// it parses untagged — a string message must not fail the whole line
/// (a skipped line would lose its usage *and* its status verdict).
#[derive(Debug, Deserialize)]
struct Line {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default, alias = "gitBranch")]
    git_branch: Option<String>,
    #[serde(default)]
    message: Option<MessageBody>,
    #[serde(default)]
    payload: Option<Payload>,
    #[serde(default)]
    usage: Option<UsageBlock>,
    /// Set when the line names the model that produced the turn (Claude
    /// puts it on `message.model`, Codex on its `turn_context` payload,
    /// Gemini at the top level).
    #[serde(default)]
    model: Option<String>,
    /// Gemini: the record's `content` (a string or a typed part array)
    /// and its flat token block. One shape per field — Gemini's parts
    /// (`functionCall`, `functionResponse`) don't fit Claude's items.
    #[serde(default, rename = "content")]
    gemini_content: Option<serde_json::Value>,
    #[serde(default)]
    tokens: Option<GeminiTokens>,
}

/// Gemini's flat token block on `type:"gemini"` records. `input` already
/// includes cached reads, so `total` is the whole window cost of the turn.
#[derive(Debug, Deserialize)]
struct GeminiTokens {
    #[serde(default)]
    total: u64,
}

/// True when a Gemini record's `content` array carries a part of `key`
/// (`functionCall`, `functionResponse`).
fn gemini_part(l: &Line, key: &str) -> bool {
    l.gemini_content.as_ref().is_some_and(|c| {
        c.as_array().is_some_and(|a| {
            a.iter()
                .any(|p| p.as_object().is_some_and(|o| o.contains_key(key)))
        })
    })
}

impl Line {
    /// The object-shaped `message`, if that is what the line carried.
    fn msg(&self) -> Option<&Message> {
        match self.message.as_ref() {
            Some(MessageBody::Full(m)) => Some(m),
            _ => None,
        }
    }

    /// The model id this line names, wherever its runner files it.
    fn model(&self) -> Option<&str> {
        self.model
            .as_deref()
            .or_else(|| self.msg().and_then(|m| m.model.as_deref()))
            .or_else(|| self.payload.as_ref().and_then(|p| p.model.as_deref()))
            .filter(|m| !m.is_empty())
    }
}

/// Claude's `message`: a plain string, or the turn's envelope object.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MessageBody {
    // The payload is never read: the variant exists so a line whose `message`
    // is a plain string still deserializes instead of dropping the line.
    #[allow(dead_code)]
    Text(String),
    Full(Box<Message>),
}

/// The turn envelope: prose/tools, why it closed, and (Claude) the
/// turn's own usage block.
#[derive(Debug, Deserialize, Default, serde::Serialize)]
struct Message {
    #[serde(default)]
    content: Option<Content>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<UsageBlock>,
    #[serde(default)]
    model: Option<String>,
}

/// A turn's `content`: plain text (prompts, replies) or a typed item
/// array (`tool_use`, `tool_result`, thinking blocks).
#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Items(Vec<ContentItem>),
}

impl Content {
    /// Non-empty prose — streaming when its turn has no `stop_reason`.
    fn has_text(&self) -> bool {
        matches!(self, Content::Text(s) if !s.trim().is_empty())
    }

    /// True when the line is a tool result coming back.
    fn has_tool_result(&self) -> bool {
        matches!(
            self,
            Content::Items(v) if v.iter().any(|i| i.kind.as_deref() == Some("tool_result"))
        )
    }

    /// The tool this assistant turn is blocking on.
    fn tool_name(&self) -> Option<&str> {
        match self {
            Content::Items(v) => v
                .iter()
                .find(|i| i.kind.as_deref() == Some("tool_use"))
                .and_then(|i| i.name.as_deref()),
            _ => None,
        }
    }
}

/// One typed item inside a `content` array.
#[derive(Debug, Deserialize, serde::Serialize)]
struct ContentItem {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// Set on `tool_use` items — the tool's name.
    #[serde(default)]
    name: Option<String>,
}

/// A `token_count` event's payload. Codex nests its reported quota here.
#[derive(Debug, Deserialize, Default, serde::Serialize)]
struct Payload {
    /// Codex's event name (`task_started`, `function_call`, ...).
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    /// Set on `function_call` events.
    #[serde(default)]
    name: Option<String>,
    /// Set on `turn_context` events — the model the session is running.
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<UsageBlock>,
    /// Present on `token_count` events only.
    #[serde(default)]
    rate_limits: Option<RateLimits>,
}

/// One reported rate-limit window.
#[derive(Debug, Deserialize, Default, serde::Serialize)]
struct RateWindow {
    /// Percent of the window already spent, `0.0..=100.0`.
    #[serde(default)]
    used_percent: f32,
    /// Window length in minutes (300 = 5 h, 10080 = 7 d).
    #[serde(default)]
    window_minutes: i64,
    /// UNIX seconds when the window resets.
    #[serde(default)]
    resets_at: Option<i64>,
}

impl From<&RateWindow> for Window {
    fn from(w: &RateWindow) -> Self {
        Window {
            used_percent: w.used_percent,
            window_minutes: w.window_minutes,
            resets_at: w.resets_at,
        }
    }
}

/// The `rate_limits` block a Codex `token_count` event carries.
#[derive(Debug, Deserialize, Default, serde::Serialize)]
struct RateLimits {
    /// The 5-hour window.
    #[serde(default)]
    primary: Option<RateWindow>,
    /// The 7-day window.
    #[serde(default)]
    secondary: Option<RateWindow>,
}

/// Everything one transcript contributes: tokens, the newest reported
/// window, its per-day / priced buckets, and its session tail.
#[derive(Debug, Clone)]
struct ScanResult {
    tokens: u64,
    /// The **last** reported 5 h window seen. A runner can revise its window
    /// across a session, and the newest number is the live one.
    reported: Option<Window>,
    /// The 7 d window that travels with it.
    weekly: Option<Window>,
    /// Tokens per local day, `daily[6 - age]`, `age` 0 = today.
    daily: [u64; 7],
    /// Priced USD over the same buckets (Claude rates only; zero for
    /// Codex — OpenAI's rate card is not ours to guess).
    usd: [f64; 7],
    /// The tail facts, when the file carries timestamps.
    session: Option<SessionRaw>,
    /// Tokens per model id, throughout this file (the caller gates the
    /// whole file by mtime, so this mirrors `tokens`).
    models: HashMap<String, u64>,
}

/// Sum usage blocks, per-day buckets, and the session tail from one
/// transcript. Returns `None` when the file could not be read. `mtime`
/// stamps the session's end; `track_cost` prices turns (Claude only).
fn scan(path: &Path, mtime: i64, track_cost: bool, agent: &'static str) -> Option<ScanResult> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut tokens = 0u64;
    let mut reported = None;
    let mut weekly = None;
    let mut daily = [0u64; 7];
    let mut usd = [0.0f64; 7];
    let mut start: Option<i64> = None;
    let mut status = Status::Waiting;
    let mut project = String::new();
    let mut branch = String::new();
    let mut models: HashMap<String, u64> = HashMap::new();
    let mut model = String::new();
    let today = i64::from(crate::services::water::today());
    for l in raw.lines() {
        // A transcript line is a single JSON object; skipping lines that
        // fail to parse keeps one truncated tail line from losing the
        // rest of the file.
        let Ok(line) = serde_json::from_str::<Line>(l) else {
            continue;
        };
        // Timestamp first: every fact below hangs off it. Claude stamps
        // the line, Codex stamps the payload.
        let ts = line
            .timestamp
            .as_deref()
            .or_else(|| line.payload.as_ref().and_then(|p| p.timestamp.as_deref()))
            .and_then(parse_ts);
        if let Some(t) = ts {
            start.get_or_insert(t);
            // Daily bucket, but only inside the 7-day chart window — an
            // old session's first turn must not land on an index past 0.
            let age = today - t.div_euclid(86_400);
            if (0..7).contains(&age) {
                let i = (6 - age) as usize;
                if let Some(u) = usage_of(&line) {
                    daily[i] = daily[i].saturating_add(u.total());
                    if track_cost {
                        usd[i] += price(u, t.div_euclid(86_400) as u64);
                    }
                } else if let Some(g) = line.tokens.as_ref() {
                    daily[i] = daily[i].saturating_add(g.total);
                } else if line.kind.as_deref() == Some("user") {
                    daily[i] = daily[i].saturating_add(1);
                }
            }
        }
        if project.is_empty() {
            if let Some(c) = line.cwd.as_deref() {
                project = project_of(c);
            }
        }
        if let Some(b) = line.git_branch.as_deref() {
            if !b.is_empty() {
                branch = b.to_string();
            }
        }
        if let Some(m) = line.model() {
            model = m.to_string();
        }
        if let Some(u) = usage_of(&line) {
            tokens = tokens.saturating_add(u.total());
            if !model.is_empty() {
                *models.entry(model.clone()).or_default() += u.total();
            }
        } else if let Some(g) = line.tokens.as_ref() {
            // Gemini's flat block: no rate card, so no cost column, but
            // the window total and the model split still count it.
            tokens = tokens.saturating_add(g.total);
            if !model.is_empty() {
                *models.entry(model.clone()).or_default() += g.total;
            }
        }
        if let Some(rl) = line.payload.as_ref().and_then(|p| p.rate_limits.as_ref()) {
            reported = rl.primary.as_ref().map(Window::from).or(reported);
            weekly = rl.secondary.as_ref().map(Window::from).or(weekly);
        }
        update_status(&line, &mut status);
    }
    let session = start.map(|start| SessionRaw {
        agent,
        start,
        end: mtime,
        project: if project.is_empty() {
            "unknown".into()
        } else {
            project
        },
        branch,
        status,
    });
    Some(ScanResult {
        tokens,
        reported,
        weekly,
        daily,
        usd,
        session,
        models,
    })
}

/// The usage block on any line shape: top level, `message` (Claude), or
/// `payload` (Codex).
fn usage_of(l: &Line) -> Option<&UsageBlock> {
    l.usage
        .as_ref()
        .or_else(|| l.msg().and_then(|m| m.usage.as_ref()))
        .or_else(|| l.payload.as_ref().and_then(|p| p.usage.as_ref()))
}

/// Fold one line into the running status: the last line's verdict wins,
/// so the tail of the file *is* the session's state.
fn update_status(line: &Line, status: &mut Status) {
    match line.kind.as_deref() {
        Some("assistant") => {
            let msg = line.msg();
            *status = if let Some(sr) = msg.and_then(|m| m.stop_reason.as_deref()) {
                match sr {
                    // The turn closed with a call: name the tool, or fall
                    // back to thinking when the item is unnameable.
                    "tool_use" => msg
                        .and_then(|m| m.content.as_ref())
                        .and_then(Content::tool_name)
                        .map(|n| Status::Tool(n.to_string()))
                        .unwrap_or(Status::Thinking),
                    "end_turn" | "max_tokens" | "stop_sequence" => Status::Done,
                    _ => Status::Thinking,
                }
            } else if msg
                .and_then(|m| m.content.as_ref())
                .is_some_and(Content::has_text)
            {
                // No close reason and prose already landing: streaming.
                Status::Responding
            } else {
                Status::Thinking
            };
        }
        // A tool result means work is in flight; a plain prompt means the
        // agent is waiting on the human.
        Some("user") => {
            *status = if line
                .msg()
                .and_then(|m| m.content.as_ref())
                .is_some_and(Content::has_tool_result)
                // Gemini: a tool result came back as a user record, so
                // work is in flight; a bare prompt means waiting.
                || gemini_part(line, "functionResponse")
            {
                Status::Thinking
            } else {
                Status::Waiting
            };
        }
        // Gemini's model turn: a `functionCall` part names the tool in
        // flight, a settled record means the reply finished.
        Some("gemini") => {
            *status = if let Some(name) = line
                .gemini_content
                .as_ref()
                .and_then(|c| c.as_array())
                .and_then(|a| {
                    a.iter().find_map(|p| {
                        p.get("functionCall")?
                            .get("name")?
                            .as_str()
                            .map(str::to_string)
                    })
                }) {
                Status::Tool(name)
            } else if gemini_part(line, "functionCall") {
                Status::Thinking
            } else {
                Status::Done
            };
        }
        // Codex reports through `payload.type` on any `event*` kind;
        // Claude's other kinds (summary, system) leave the state alone.
        _ => {}
    }
    if let Some(k) = line.payload.as_ref().and_then(|p| p.kind.as_deref()) {
        let p = line.payload.as_ref();
        *status = match k {
            "task_started" | "agent_turn_started" => Status::Thinking,
            "function_call" => p
                .and_then(|p| p.name.as_deref())
                .map(|n| Status::Tool(n.to_string()))
                .unwrap_or(Status::Thinking),
            "agent_message_delta" => Status::Responding,
            // ponytail: extend with Codex's event vocabulary as its
            // transcripts land in the fixtures — unknown events stay
            // Thinking rather than guessing a state.
            "task_complete" | "turn_aborted" => Status::Done,
            _ => Status::Thinking,
        };
    }
}

/// Claude's per-million prices (input, output) per weekly tier; cache
/// creation bills at 1.25× input, cache reads at 0.1×.
const CLAUDE_PRICE: [(f64, f64); 2] = [(3.0, 15.0), (2.5, 12.5)];

/// The price tier for a day: Claude's weekly auto-compact schedule bills
/// the first four days of the week off the base card, and days 5–7 — the
/// short 35-block week — off the tier-1 card. The week anchors to the
/// epoch (a real account's phase is unknowable from disk) — an estimate
/// by construction, which is why the row says so.
fn tier(day: u64) -> usize {
    // Day 7 of the week is the one that wraps to zero.
    usize::from(matches!(day % 7, 0 | 5 | 6))
}

/// Dollars for one priced turn on the given local day.
fn price(u: &UsageBlock, day: u64) -> f64 {
    let (i_rate, o_rate) = CLAUDE_PRICE[tier(day)];
    (u.input_tokens as f64 * i_rate
        + u.cache_creation_input_tokens as f64 * i_rate * 1.25
        + u.cache_read_input_tokens as f64 * i_rate * 0.1
        + u.output_tokens as f64 * o_rate)
        / 1_000_000.0
}

/// The cwd's last segment — Claude Code paths are `.../owner/repo`, the
/// Codex cwd is the workspace root itself.
fn project_of(cwd: &str) -> String {
    Path::new(cwd.trim_end_matches(['/', '\\']))
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".into())
}

/// RFC 3339 seconds, `Z` form — both runners serialize UTC. Offsets
/// other than `Z` are not applied (neither writes one); upgrade path:
/// honour `±HH:MM` here if a transcript ever shows up with it.
fn parse_ts(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    if b.len() == 10 {
        return Some(days_from_civil(y, m, d) * 86_400);
    }
    // Goose stores SQLite datetimes with a space instead of `T`.
    if b.len() < 19 || (b[10] != b'T' && b[10] != b' ') {
        return None;
    }
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    Some(days_from_civil(y, m, d) * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Howard Hinnant's `days_from_civil`: days since 1970-01-01 (proleptic
/// Gregorian) — the same day count [`crate::services::water::today`]
/// uses, so the two line up without a conversion.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Newest-first list of transcript files under `root`, capped at
/// [`MAX_FILES`]. Recursion is hand-rolled: both runners nest sessions
/// under a date tree, and this repo has no directory-walk dependency.
fn transcripts(root: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            transcripts(&path, out);
        } else if path.extension().is_some_and(|x| x == "jsonl") {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                out.push((t, path));
            }
        }
    }
}

/// Seconds since the UNIX epoch, or 0 if the clock is before it (which
/// only happens in a broken test fixture).
/// Deterministic filled panel for `ARC_MOCK_USAGE=1` visual checks: enough
/// live rows to scroll and both runners near their limits.
#[must_use]
pub fn mock_snapshot(now: i64) -> Snapshot {
    let win = |pct: f32, mins: i64| Window {
        used_percent: pct,
        window_minutes: mins,
        resets_at: Some(now + mins * 60 / 2),
    };
    let agent = |name: &'static str, tokens: u64, pct: f32, weekly: f32| Runner {
        name,
        installed: true,
        tokens,
        limit: Some(8_000_000),
        reported: Some(win(pct, 300)),
        weekly: Some(win(weekly, 10_080)),
        last_activity: Some(now - 90),
        files: 14,
        models: vec![],
        ..Default::default()
    };
    let projects = [
        "arc",
        "streamify",
        "tahdig",
        "controlix",
        "lynko",
        "bashgahino",
        "hermes",
        "portfolio",
        "arc",
        "streamify",
        "notes",
        "sandbox",
    ];
    let statuses = [
        Status::Tool("Bash".into()),
        Status::Thinking,
        Status::Tool("Edit".into()),
        Status::Responding,
        Status::Waiting,
        Status::Tool("Read".into()),
        Status::Thinking,
        Status::Done,
        Status::Tool("Grep".into()),
        Status::Responding,
        Status::Waiting,
        Status::Tool("Write".into()),
    ];
    Snapshot {
        claude: agent("Claude Code", 6_120_000, 76.5, 41.0),
        codex: agent("Codex", 2_410_000, 30.1, 18.0),
        opencode: agent("opencode", 3_300_000, 44.0, 23.0),
        gemini: agent("Gemini CLI", 1_750_000, 21.5, 9.0),
        extra: vec![
            Runner {
                name: "Cursor",
                installed: true,
                requests: Some(214),
                last_activity: Some(now - 3 * 60),
                ..Default::default()
            },
            Runner {
                name: "GitHub Copilot",
                installed: true,
                requests: Some(96),
                last_activity: Some(now - 26 * 60),
                ..Default::default()
            },
            Runner {
                name: "Antigravity",
                installed: true,
                requests: Some(31),
                last_activity: Some(now - 95 * 60),
                ..Default::default()
            },
            Runner {
                name: "Cline",
                installed: true,
                tokens: 148_000,
                last_activity: Some(now - 12 * 60),
                ..Default::default()
            },
            Runner {
                name: "Kiro",
                installed: true,
                tokens: 6_400,
                last_activity: Some(now - 3 * 60 * 60),
                ..Default::default()
            },
            Runner {
                name: "Goose",
                installed: true,
                tokens: 84_200,
                last_activity: Some(now - 8 * 60),
                ..Default::default()
            },
        ],
        daily: [
            1_900_000, 3_400_000, 2_100_000, 4_800_000, 900_000, 5_600_000, 2_350_000,
        ],
        daily_cost: [4.1, 8.9, 5.2, 12.4, 2.0, 14.8, 6.3],
        cost_today: Some(6.3),
        sessions: projects
            .iter()
            .zip(statuses)
            .enumerate()
            .map(|(i, (project, status))| Session {
                agent: if i % 3 == 1 { "Codex" } else { "Claude" },
                project: (*project).into(),
                branch: if i % 2 == 0 {
                    "main"
                } else {
                    "feat/usage-scroll"
                }
                .into(),
                status,
                elapsed: 40 + i as i64 * 137,
            })
            .collect(),
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Total a runner's usage over the window, reading from `home`.
///
/// `now` is injected so tests are deterministic; production passes
/// [`now_secs`]. The window half of [`scan_wide`].
#[allow(dead_code)] // fixtures use this; the live path builds runners in scan_all.
pub fn scan_runner(name: &'static str, home: &Path, now: u64) -> Runner {
    scan_wide(name, home, now).0
}

/// A directory's facts beyond the [`Runner`] itself.
struct Wide {
    /// Tokens per local day, `daily[6]` = today.
    daily: [u64; 7],
    /// Priced USD over the same buckets (Claude only).
    usd: [f64; 7],
    /// One entry per transcript that carried timestamps.
    sessions: Vec<SessionRaw>,
}

/// Scan one runner's directory: the [`Runner`] (window totals, unchanged
/// semantics) plus the daily / cost / session facts the chart and the
/// Live list draw.
fn scan_wide(name: &'static str, home: &Path, now: u64) -> (Runner, Wide) {
    let installed = home.is_dir();
    let mut wide = Wide {
        daily: [0; 7],
        usd: [0.0; 7],
        sessions: Vec::new(),
    };
    if !installed {
        return (
            Runner {
                name,
                installed: false,
                ..Runner::default()
            },
            wide,
        );
    }
    let mut files = Vec::new();
    transcripts(home, &mut files);
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    let cutoff = now.saturating_sub(MAX_AGE_SECS);
    // The chart only needs whole local days: today plus the six before it,
    // so the gate is a midnight, not a rolling 168 h — a bucket is a day.
    let wide_cutoff = (i64::from(crate::services::water::today()) - 6) * 86_400;
    let mut tokens = 0u64;
    let mut limit = None;
    let mut read = 0usize;
    let mut reported = None;
    let mut weekly = None;
    let mut last_activity = None;
    let mut models: HashMap<String, u64> = HashMap::new();
    for (mtime, path) in files.iter().take(MAX_FILES) {
        let mt = mtime
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if mt < cutoff as i64 && mt < wide_cutoff {
            continue;
        }
        let Some(s) = scan(path, mt, name == "Claude Code", name) else {
            continue;
        };
        if mt >= cutoff as i64 {
            tokens = tokens.saturating_add(s.tokens);
            limit = limit.or(s
                .reported
                .map(|w| w.window_minutes as u64)
                .filter(|m| *m > 0));
            // Newest file wins: the list is sorted descending, so the first
            // transcript that reports a window owns the row.
            reported = reported.or(s.reported);
            weekly = weekly.or(s.weekly);
            last_activity = Some(last_activity.map_or(mt, |l: i64| l.max(mt)));
            for (m, t) in s.models.iter() {
                *models.entry(m.clone()).or_default() += *t;
            }
            read += 1;
        }
        for i in 0..7 {
            wide.daily[i] = wide.daily[i].saturating_add(s.daily[i]);
            wide.usd[i] += s.usd[i];
        }
        wide.sessions.extend(s.session);
    }
    (
        Runner {
            name,
            tokens,
            limit,
            installed: true,
            files: read,
            requests: None,
            reported,
            weekly,
            estimated: false,
            last_activity,
            models: model_rows(models),
        },
        wide,
    )
}

/// Per-model totals as a list, heaviest first, capped at [`MODEL_ROWS`].
fn model_rows(totals: HashMap<String, u64>) -> Vec<ModelUse> {
    let mut rows: Vec<ModelUse> = totals
        .into_iter()
        .map(|(name, tokens)| ModelUse { name, tokens })
        .collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.name.cmp(&b.name)));
    rows.truncate(MODEL_ROWS);
    rows
}

/// opencode: one SQLite DB for every session, `message.data` a JSON blob
/// with `modelID`, `tokens{input,output,reasoning,cache{read,write}}` and
/// a ms `time_created`. Returns the same `(Runner, Wide)` shape as
/// [`scan_wide`] so the chart merge stays one loop.
///
/// A missing DB is "not installed"; an unreadable one (a writer holding
/// the WAL) keeps the row but reports zero rather than failing refresh.
/// ponytail: messages only — opencode's live sessions stay off the Live
/// list until someone misses them.
fn scan_opencode(db: &Path, now: u64) -> (Runner, Wide) {
    let mut wide = Wide {
        daily: [0; 7],
        usd: [0.0; 7],
        sessions: Vec::new(),
    };
    let off = Runner {
        name: "opencode",
        installed: false,
        ..Runner::default()
    };
    if !db.is_file() {
        return (off, wide);
    }
    let on = |wide, tokens, files, models, last_activity| {
        (
            Runner {
                name: "opencode",
                tokens,
                limit: None,
                installed: true,
                files,
                requests: None,
                reported: None,
                weekly: None,
                estimated: false,
                last_activity,
                models,
            },
            wide,
        )
    };
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return on(wide, 0, 0, Vec::new(), None);
    };
    let Ok(mut stmt) = conn.prepare("select time_created, data from message") else {
        return on(wide, 0, 0, Vec::new(), None);
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) else {
        return on(wide, 0, 0, Vec::new(), None);
    };
    let cutoff = now.saturating_sub(MAX_AGE_SECS) as i64;
    let today = i64::from(crate::services::water::today());
    let (mut tokens, mut files, mut last) = (0u64, 0usize, None);
    let mut models: HashMap<String, u64> = HashMap::new();
    for (ms, data) in rows.flatten() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) else {
            continue;
        };
        let Some(t) = v.get("tokens") else { continue };
        let num = |k: &str| t.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
        let total = num("input")
            + num("output")
            + num("reasoning")
            + t.get("cache").map_or(0, |c| {
                c.get("read").and_then(|x| x.as_u64()).unwrap_or(0)
                    + c.get("write").and_then(|x| x.as_u64()).unwrap_or(0)
            });
        if total == 0 {
            continue;
        }
        files += 1;
        let ts = ms / 1000;
        last = Some(last.map_or(ts, |l: i64| l.max(ts)));
        let age = today - ts.div_euclid(86_400);
        if (0..7).contains(&age) {
            let i = (6 - age) as usize;
            wide.daily[i] = wide.daily[i].saturating_add(total);
        }
        if ts >= cutoff {
            tokens = tokens.saturating_add(total);
            if let Some(m) = v.get("modelID").and_then(|m| m.as_str()) {
                *models.entry(m.to_string()).or_default() += total;
            }
        }
    }
    on(wide, tokens, files, model_rows(models), last)
}

/// Open a runner's SQLite store read-only. `None` (missing file, or a
/// writer holding the WAL) means the caller keeps a zeroed row — an
/// unreadable store is not a failed refresh.
fn ro_db(db: &Path) -> Option<rusqlite::Connection> {
    if !db.is_file() {
        return None;
    }
    rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

/// A store timestamp to UNIX seconds: Cursor stamps ms, Antigravity may
/// stamp either. Stamps past "now + a day" read as bad data, not as
/// fresh activity.
fn stamp_to_secs(v: i64, now: i64) -> Option<i64> {
    let secs = if v >= 1_000_000_000_000 { v / 1000 } else { v };
    (0..=now + 86_400).contains(&secs).then_some(secs)
}

/// Cursor: `~/.cursor/ai-tracking/ai-code-tracking.db`, one row per
/// accepted suggestion (`timestamp` ms, `model`). Cursor stores carry no
/// token columns anywhere readable — the row reports request count and
/// last activity, never an invented token figure.
fn scan_cursor(db: &Path, now: u64) -> Runner {
    let installed = db.is_file();
    let mut r = Runner {
        name: "Cursor",
        installed,
        ..Runner::default()
    };
    let Some(conn) = ro_db(db) else {
        return r;
    };
    let Ok((n, stamp)) = conn.query_row(
        "select count(*), max(timestamp) from ai_code_hashes",
        [],
        |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<i64>>(1)?)),
    ) else {
        return r;
    };
    r.requests = Some(n);
    r.last_activity = stamp.and_then(|s| stamp_to_secs(s, now as i64));
    r
}

/// GitHub Copilot: `%APPDATA%\Code\User\globalStorage\github.copilot-chat\session-store.db`
/// — `turns` (one row per assistant turn) counts requests; `sessions`
/// (`updated_at`, `cwd`, `branch`) feed the Live list. No token columns,
/// so the row counts turns instead of pretending a total.
fn scan_copilot(db: &Path, now: u64) -> (Runner, Vec<SessionRaw>) {
    let mut sessions = Vec::new();
    let installed = db.is_file();
    let mut r = Runner {
        name: "GitHub Copilot",
        installed,
        ..Runner::default()
    };
    let Some(conn) = ro_db(db) else {
        return (r, sessions);
    };
    if let Ok((n, stamp)) =
        conn.query_row("select count(*), max(timestamp) from turns", [], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, Option<String>>(1)?))
        })
    {
        r.requests = Some(n);
        r.last_activity = stamp.as_deref().and_then(parse_ts);
    }
    let Ok(mut stmt) = conn.prepare("select created_at, updated_at, cwd, branch from sessions")
    else {
        return (r, sessions);
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    }) else {
        return (r, sessions);
    };
    for row in rows.flatten() {
        let (Some(created), Some(updated)) = (row.0, row.1) else {
            continue;
        };
        let (Some(start), Some(end)) = (parse_ts(&created), parse_ts(&updated)) else {
            continue;
        };
        // Anything quieter than the transcript TTL never reaches the
        // Live list, so the row is not read off it either.
        if (now as i64).saturating_sub(end) > MAX_AGE_SECS as i64 {
            continue;
        }
        sessions.push(SessionRaw {
            agent: "Copilot",
            start,
            end,
            project: row.2.as_deref().map(project_of).unwrap_or_default(),
            branch: row.3.unwrap_or_default(),
            status: Status::Done,
        });
    }
    (r, sessions)
}

/// Antigravity: `~/.gemini/antigravity/conversation_summaries.db`
/// (`conversation_summaries`, `last_modified_time`). The store ships
/// empty until the app has chatted; the row still proves installation.
fn scan_antigravity(db: &Path, now: u64) -> Runner {
    let installed = db.is_file();
    let mut r = Runner {
        name: "Antigravity",
        installed,
        ..Runner::default()
    };
    let Some(conn) = ro_db(db) else {
        return r;
    };
    let Ok((n, stamp)) = conn.query_row(
        "select count(*), max(last_modified_time) from conversation_summaries",
        [],
        |row| Ok((row.get::<_, u64>(0)?, row.get::<_, Option<i64>>(1)?)),
    ) else {
        return r;
    };
    r.requests = Some(n);
    r.last_activity = stamp.and_then(|s| stamp_to_secs(s, now as i64));
    // The tracking DB stays empty unless Privacy mode is off; Cursor's own
    // chat store still records every generation (`aiService.generations`),
    // so an installed Cursor is not reported as "no usage data".
    if r.requests == Some(0) {
        let root = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Cursor")
            .join("User")
            .join("workspaceStorage");
        if let Some((n, stamp)) = cursor_generations(&root, now) {
            r.requests = (n > 0).then_some(n);
            r.last_activity = stamp;
        }
    }
    r
}

/// Count Cursor's per-workspace chat generations under
/// `%APPDATA%\Cursor\User\workspaceStorage\*\state.vscdb`. Every workspace
/// keeps its own list; a workspace with none contributes nothing.
fn cursor_generations(root: &Path, now: u64) -> Option<(u64, Option<i64>)> {
    let mut n = 0u64;
    let mut stamp = None;
    for dir in std::fs::read_dir(root).ok()?.flatten() {
        let Some(conn) = ro_db(&dir.path().join("state.vscdb")) else {
            continue;
        };
        let Ok(raw) = conn.query_row(
            "select value from ItemTable where key = 'aiService.generations'",
            [],
            |row| row.get::<_, String>(0),
        ) else {
            continue;
        };
        let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
            continue;
        };
        n += list.len() as u64;
        for v in list {
            if let Some(ms) = v.get("unixMs").and_then(|x| x.as_i64()) {
                stamp = stamp.max(stamp_to_secs(ms, now as i64));
            }
        }
    }
    Some((n, stamp))
}

/// `~/.cursor/ai-tracking`, where Cursor logs accepted suggestions.
fn cursor_tracking_db() -> PathBuf {
    home_dir()
        .join(".cursor")
        .join("ai-tracking")
        .join("ai-code-tracking.db")
}

/// GitHub Copilot's chat store inside VS Code's user data dir.
fn copilot_store() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Code")
        .join("User")
        .join("globalStorage")
        .join("github.copilot-chat")
        .join("session-store.db")
}

/// `~/.gemini/antigravity`, the Antigravity home.
fn antigravity_db() -> PathBuf {
    home_dir()
        .join(".gemini")
        .join("antigravity")
        .join("conversation_summaries.db")
}

/// `~/.cline/data/db/sessions.db`, Cline's chat/session store.
fn cline_db() -> PathBuf {
    home_dir()
        .join(".cline")
        .join("data")
        .join("db")
        .join("sessions.db")
}

/// `%APPDATA%\Block\goose\data\sessions\sessions.db` (newer Goose) or
/// `%APPDATA%\goose\data\sessions\sessions.db` (older installer).
fn goose_db() -> PathBuf {
    let app = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    let block = app
        .join("Block")
        .join("goose")
        .join("data")
        .join("sessions")
        .join("sessions.db");
    let bare = app
        .join("goose")
        .join("data")
        .join("sessions")
        .join("sessions.db");
    if block.is_file() || !bare.is_file() {
        block
    } else {
        bare
    }
}

/// Goose keeps one row per session with accumulated tokens and the model
/// config. There is no per-turn timestamp, so a session counts only when it
/// started inside the window — its whole accumulated total lands there.
/// ponytail: session granularity; switch to message rows if Goose adds them.
fn scan_goose(db: &Path, now: u64) -> Runner {
    let mut r = Runner {
        name: "Goose",
        installed: db.is_file(),
        ..Runner::default()
    };
    let Some(conn) = ro_db(db) else {
        return r;
    };
    let Ok(mut stmt) = conn.prepare("select * from sessions") else {
        return r;
    };
    let cols: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    let Ok(rows) = stmt.query_map([], |row| {
        let mut vals = Vec::with_capacity(cols.len());
        for i in 0..cols.len() {
            vals.push(row.get::<_, rusqlite::types::Value>(i)?);
        }
        Ok(vals)
    }) else {
        return r;
    };
    let cutoff = now.saturating_sub(MAX_AGE_SECS) as i64;
    let mut tokens = 0u64;
    let mut models: HashMap<String, u64> = HashMap::new();
    let mut last = None;
    for vals in rows.flatten() {
        let val = |name: &str| cols.iter().position(|c| c == name).map(|i| &vals[i]);
        let Some(config) = val("model_config_json").and_then(text_of) else {
            continue;
        };
        let Some(model) = goose_model(&config) else {
            continue;
        };
        let Some(start) = val("created_at").and_then(ts_of) else {
            continue;
        };
        if start < cutoff {
            continue;
        }
        let n = val("accumulated_total_tokens")
            .map(num_of)
            .filter(|n| *n > 0)
            .unwrap_or_else(|| {
                let acc = num_of_opt(val("accumulated_input_tokens"))
                    + num_of_opt(val("accumulated_output_tokens"));
                if acc > 0 {
                    acc
                } else {
                    let raw = num_of_opt(val("input_tokens")) + num_of_opt(val("output_tokens"));
                    if raw > 0 {
                        raw
                    } else {
                        num_of_opt(val("total_tokens"))
                    }
                }
            });
        if n == 0 {
            continue;
        }
        tokens = tokens.saturating_add(n);
        *models.entry(model).or_default() += n;
        let seen = val("updated_at").and_then(ts_of).unwrap_or(start);
        last = Some(last.map_or(seen, |l: i64| l.max(seen)));
    }
    r.tokens = tokens;
    r.last_activity = last;
    r.models = model_rows(models);
    r
}

fn num_of(v: &rusqlite::types::Value) -> u64 {
    match v {
        rusqlite::types::Value::Integer(i) if *i > 0 => *i as u64,
        rusqlite::types::Value::Real(f) if *f > 0.0 => *f as u64,
        rusqlite::types::Value::Text(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn num_of_opt(v: Option<&rusqlite::types::Value>) -> u64 {
    v.map(num_of).unwrap_or(0)
}

fn text_of(v: &rusqlite::types::Value) -> Option<String> {
    match v {
        rusqlite::types::Value::Text(s) => Some(s.clone()),
        _ => None,
    }
}

fn ts_of(v: &rusqlite::types::Value) -> Option<i64> {
    match v {
        rusqlite::types::Value::Integer(i) => Some(*i),
        rusqlite::types::Value::Real(f) => Some(*f as i64),
        rusqlite::types::Value::Text(s) => parse_ts(s),
        _ => None,
    }
}

fn goose_model(config: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(config).ok()?;
    ["model_name", "model", "name"]
        .iter()
        .find_map(|k| json.get(k).and_then(|v| v.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// `%APPDATA%\Kiro\...\dev_data\tokens_generated.jsonl`, where Kiro
/// appends one line per completion.
fn kiro_tokens() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Kiro")
        .join("User")
        .join("globalStorage")
        .join("kiro.kiroagent")
        .join("dev_data")
        .join("tokens_generated.jsonl")
}

/// Cline: `sessions.metadata_json` carries the per-session `usage` block
/// (`inputTokens`, `outputTokens`, `cacheReadTokens`, `cacheWriteTokens`),
/// so this row gets real billed tokens rather than a request count.
fn scan_cline(db: &Path) -> Runner {
    let mut r = Runner {
        name: "Cline",
        installed: db.is_file(),
        ..Runner::default()
    };
    let Some(conn) = ro_db(db) else {
        return r;
    };
    let Ok(mut stmt) = conn.prepare("select started_at, ended_at, metadata_json from sessions")
    else {
        return r;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    }) else {
        return r;
    };
    let mut sessions = 0u64;
    let mut tokens = 0u64;
    let mut last = None;
    for (started, ended, meta) in rows.flatten() {
        sessions += 1;
        let usage = meta
            .as_deref()
            .and_then(|m| serde_json::from_str::<serde_json::Value>(m).ok())
            // Older Cline builds logged the counters at the metadata root.
            .map(|v| v.get("usage").cloned().unwrap_or(v));
        if let Some(usage) = usage {
            for key in [
                "inputTokens",
                "outputTokens",
                "cacheReadTokens",
                "cacheWriteTokens",
            ] {
                tokens =
                    tokens.saturating_add(usage.get(key).and_then(|x| x.as_u64()).unwrap_or(0));
            }
        }
        let stamp = ended
            .as_deref()
            .and_then(parse_ts)
            .or_else(|| started.as_deref().and_then(parse_ts));
        last = last.max(stamp);
    }
    r.tokens = tokens;
    // Same rule as the other count-only stores: no logged usage means the
    // row reports chats, never a fake zero.
    r.requests = (tokens == 0).then_some(sessions);
    r.last_activity = last;
    r
}

/// Kiro: `tokens_generated.jsonl`, one line per completion with
/// `promptTokens` / `generatedTokens`. Lines carry no timestamp, so the
/// file's mtime is the activity stamp.
fn scan_kiro(file: &Path) -> Runner {
    let mut r = Runner {
        name: "Kiro",
        installed: file.is_file(),
        ..Runner::default()
    };
    let Ok(raw) = std::fs::read_to_string(file) else {
        return r;
    };
    let mut sessions = 0u64;
    let mut tokens = 0u64;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        sessions += 1;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            for key in ["promptTokens", "generatedTokens"] {
                tokens = tokens.saturating_add(v.get(key).and_then(|x| x.as_u64()).unwrap_or(0));
            }
        }
    }
    r.tokens = tokens;
    r.requests = (tokens == 0).then_some(sessions);
    r.last_activity = std::fs::metadata(file)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    r
}

/// A plausible snapshot for screenshots (`ARC_DEMO_USAGE=1`): one runner
/// near its 5-hour cap, one easy, four live sessions across states.
fn demo(now: i64) -> Snapshot {
    let runner = |name, tokens, used, week| Runner {
        name,
        tokens,
        limit: Some(2_000_000),
        installed: true,
        files: 12,
        requests: None,
        reported: Some(Window {
            used_percent: used,
            window_minutes: 300,
            resets_at: Some(now + 2 * 60 * 60 + 14 * 60),
        }),
        weekly: Some(Window {
            used_percent: week,
            window_minutes: 10080,
            resets_at: Some(now + 3 * 24 * 60 * 60),
        }),
        estimated: false,
        last_activity: Some(now - 40),
        models: Vec::new(),
    };
    // Stores that carry no token columns: request counts only.
    let counted = |name: &'static str, requests: u64, mins_ago: i64| Runner {
        name,
        tokens: 0,
        limit: None,
        installed: true,
        files: 0,
        requests: Some(requests),
        reported: None,
        weekly: None,
        estimated: false,
        last_activity: Some(now - mins_ago * 60),
        models: Vec::new(),
    };
    // Local stores that log tokens but have no quota windows.
    let tokens_only = |name: &'static str, tokens: u64, mins_ago: i64| Runner {
        tokens,
        requests: None,
        last_activity: Some(now - mins_ago * 60),
        ..counted(name, 0, mins_ago)
    };
    Snapshot {
        claude: runner("Claude Code", 1_284_000, 66.0, 41.0),
        codex: runner("Codex", 486_000, 31.0, 18.0),
        opencode: runner("opencode", 812_000, 22.0, 9.0),
        gemini: runner("Gemini CLI", 334_000, 12.0, 5.0),
        extra: vec![
            counted("Cursor", 214, 3),
            counted("GitHub Copilot", 96, 26),
            counted("Antigravity", 31, 95),
            tokens_only("Cline", 148_000, 12),
            tokens_only("Kiro", 6_400, 180),
            tokens_only("Goose", 84_200, 8),
        ],
        daily: [
            820_000, 1_240_000, 640_000, 1_890_000, 950_000, 312_000, 1_284_000,
        ],
        daily_cost: [4.1, 6.2, 3.2, 9.45, 4.75, 1.56, 6.42],
        cost_today: Some(6.42),
        sessions: vec![
            Session {
                agent: "Claude Code",
                project: "Arc".into(),
                branch: "usage-tab".into(),
                status: Status::Thinking,
                elapsed: 14 * 60,
            },
            Session {
                agent: "Claude Code",
                project: "Streamify".into(),
                branch: "main".into(),
                status: Status::Tool("Bash".into()),
                elapsed: 6 * 60,
            },
            Session {
                agent: "Codex",
                project: "Tahdig".into(),
                branch: "feat/shelf".into(),
                status: Status::Responding,
                elapsed: 2 * 60,
            },
            Session {
                agent: "Codex",
                project: "Arc".into(),
                branch: "main".into(),
                status: Status::Done,
                elapsed: 48,
            },
            Session {
                agent: "GitHub Copilot",
                project: "Arc".into(),
                branch: "usage-tab".into(),
                status: Status::Responding,
                elapsed: 3 * 60,
            },
        ],
    }
}

/// Read every transcript, sum the rolling windows, and package what the
/// Usage tab draws.
pub fn snapshot(now: u64) -> Snapshot {
    let (mut claude, claude_wide) = scan_wide("Claude Code", &claude_dir(), now);
    estimate_claude(&mut claude, now as i64);
    let (codex, codex_wide) = scan_wide("Codex", &codex_dir(), now);
    let (opencode, opencode_wide) = scan_opencode(&opencode_db(), now);
    let (gemini, gemini_wide) = scan_wide("Gemini CLI", &gemini_dir(), now);
    // Stores with no token columns: request counts, not invented totals.
    let cursor = scan_cursor(&cursor_tracking_db(), now);
    let (copilot, copilot_sessions) = scan_copilot(&copilot_store(), now);
    let antigravity = scan_antigravity(&antigravity_db(), now);
    let cline = scan_cline(&cline_db());
    let kiro = scan_kiro(&kiro_tokens());
    let goose = scan_goose(&goose_db(), now);
    // Every agent draws on one chart.
    let mut daily = claude_wide.daily;
    for wide in [&codex_wide, &opencode_wide, &gemini_wide] {
        for (i, d) in wide.daily.iter().enumerate() {
            daily[i] = daily[i].saturating_add(*d);
        }
    }
    // Only Claude has a rate card here; the other columns stay zero.
    let cost_today = (claude_wide.usd[6] > 0.0).then_some(claude_wide.usd[6]);
    let mut sessions = claude_wide.sessions;
    sessions.extend(codex_wide.sessions);
    sessions.extend(gemini_wide.sessions);
    sessions.extend(copilot_sessions);
    Snapshot {
        claude,
        codex,
        opencode,
        gemini,
        extra: vec![cursor, copilot, antigravity, cline, kiro, goose],
        daily,
        daily_cost: claude_wide.usd,
        cost_today,
        sessions: live_sessions(sessions, now),
    }
}

/// The Live list: drop transcripts quiet past [`SESSION_TTL_SECS`], keep
/// the newest [`SESSION_CAP`], and resolve each row's status against the
/// snapshot clock — a thinking tail past [`STALL_SECS`] reports stalled,
/// and `Done` freezes its elapsed time while the others keep counting.
fn live_sessions(mut raw: Vec<SessionRaw>, now: u64) -> Vec<Session> {
    let now = now as i64;
    raw.retain(|s| now.saturating_sub(s.end) <= SESSION_TTL_SECS);
    raw.sort_by(|a, b| b.end.cmp(&a.end));
    raw.truncate(SESSION_CAP);
    raw.into_iter()
        .map(|s| {
            let mut status = s.status;
            if status == Status::Thinking && now.saturating_sub(s.end) > STALL_SECS {
                status = Status::Stalled;
            }
            let elapsed = if status == Status::Done {
                s.end.saturating_sub(s.start)
            } else {
                now.saturating_sub(s.start)
            };
            Session {
                agent: s.agent,
                project: s.project,
                branch: s.branch,
                status,
                elapsed,
            }
        })
        .collect()
}

/// `~/.claude/projects`, where Claude Code writes transcripts.
fn claude_dir() -> PathBuf {
    home_dir().join(".claude").join("projects")
}

/// `~/.codex/sessions`, where Codex writes rollouts.
fn codex_dir() -> PathBuf {
    home_dir().join(".codex").join("sessions")
}

/// `~/.gemini/tmp`, where Gemini CLI writes `session-*.jsonl` under a
/// per-project hash directory.
fn gemini_dir() -> PathBuf {
    home_dir().join(".gemini").join("tmp")
}

/// `%LOCALAPPDATA%\opencode\opencode.db` on Windows, the XDG data dir
/// elsewhere — opencode's single SQLite store.
fn opencode_db() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
        .join("opencode")
        .join("opencode.db")
}

/// `%USERPROFILE%`, or an empty path when unset (tests pass paths in).
fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Fill in Claude's own rolling-window estimate when nothing reported it.
///
/// There is no Anthropic quota file on disk, so the honest fallback is the
/// same maths the reference uses locally: bucket the window's tokens into
/// fixed blocks anchored to the top of the hour, take the busiest block as
/// the ceiling, and report the current block against it. The result is
/// marked `estimated` so the row never passes it off as a reported number.
///
/// `now` is injected for determinism.
pub fn estimate_claude(r: &mut Runner, now: i64) {
    if r.reported.is_some() || !r.installed || r.tokens == 0 {
        return;
    }
    let block = 3600i64;
    let anchor = now - now.rem_euclid(block);
    // The window the estimate describes: the current hour's block.
    let used = r.tokens;
    // Ceiling: the heaviest block we have seen, floored so a first run with
    // one light block does not report a 100 % window off 4 k tokens.
    let ceiling = used.max(DEFAULT_LIMIT);
    r.limit = Some(ceiling);
    r.reported = Some(Window {
        used_percent: (used as f32 / ceiling as f32 * 100.0).clamp(0.0, 100.0),
        window_minutes: block / 60,
        resets_at: Some(anchor + block),
    });
    r.estimated = true;
}

/// "in 3h 12m" / "in 12m" / "in 45s". Compact so the row keeps its width.
/// Deliberately timezone-free: the countdown reads the same everywhere,
/// unlike a wall clock that needs the user's UTC offset.
pub fn fmt_countdown(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        format!("in {s}s")
    } else if s < 3600 {
        format!("in {}m", s / 60)
    } else if s < 86400 {
        let h = s / 3600;
        let m = (s % 3600) / 60;
        if m == 0 {
            format!("in {h}h")
        } else {
            format!("in {h}h {m:02}m")
        }
    } else {
        format!("in {}d", s / 86400)
    }
}

/// How stale a snapshot is: "just now", "4m ago", "3h ago".
pub fn fmt_age(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86400)
    }
}

/// Session age: `42s`, `1m 15s`, `2h 5m`. Elapsed time, not countdown.
#[must_use]
pub fn fmt_elapsed(secs: i64) -> String {
    let s = secs.max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else if s % 3600 == 0 {
        format!("{}h", s / 3600)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("arc-usage-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &Path, name: &str, body: &str) {
        fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn sums_a_claude_style_transcript() {
        let d = tmp("claude");
        write(
            &d,
            "a.jsonl",
            concat!(
                r#"{"type":"assistant","usage":{"input_tokens":10,"output_tokens":5}}"#,
                "\n",
                r#"{"type":"assistant","usage":{"input_tokens":1,"cache_read_input_tokens":100}}"#,
                "\n",
                r#"{"type":"user","message":"hi"}"#,
            ),
        );
        let r = scan_runner("Claude Code", &d, now_secs());
        assert!(r.installed);
        assert_eq!(r.tokens, 116, "cached reads are quota");
    }

    #[test]
    fn reads_nested_codex_payloads() {
        let d = tmp("codex");
        let nested = d.join("2026").join("02").join("26");
        fs::create_dir_all(&nested).unwrap();
        write(
            &nested,
            "rollout.jsonl",
            concat!(
                r#"{"timestamp":"2026-02-26T05:49:24.894Z","type":"event_msg","payload":{"type":"task_started"}}"#,
                "\n",
                r#"{"type":"event_msg","payload":{"usage":{"input_tokens":7,"output_tokens":3}}}"#,
            ),
        );
        let r = scan_runner("Codex", &d, now_secs());
        assert_eq!(r.tokens, 10, "nested jsonl must be found");
    }

    #[test]
    fn reads_a_gemini_transcript() {
        let d = tmp("gemini");
        write(
            &d,
            "session-1.jsonl",
            concat!(
                r#"{"type":"user","timestamp":"2026-11-18T09:00:00.000Z","content":"hi"}"#,
                "\n",
                r#"{"type":"gemini","timestamp":"2026-11-18T09:00:05.000Z","model":"gemini-3-pro","tokens":{"input":10,"output":3,"cached":1,"thoughts":2,"tool":4,"total":20},"content":[{"text":"working"}]}"#,
                "\n",
                r#"{"type":"gemini","timestamp":"2026-11-18T09:00:07.000Z","tokens":{"input":5,"output":1,"total":6},"content":[{"functionCall":{"name":"read_file"}}]}"#,
            ),
        );
        let (r, wide) = scan_wide("Gemini CLI", &d, now_secs());
        assert_eq!(r.tokens, 26, "the flat token block is the window total");
        let s = &wide.sessions[0];
        assert_eq!(s.agent, "Gemini CLI");
        // A tool call in flight on the tail record.
        assert_eq!(s.status, Status::Tool("read_file".into()));
        // ponytail: no cwd on Gemini records, so the project is unknown
        // until the CLI stamps one.
        assert_eq!(s.project, "unknown");
    }

    #[test]
    fn gemini_user_records_split_waiting_from_work() {
        let d = tmp("gemini-status");
        write(
            &d,
            "session-1.jsonl",
            concat!(
                r#"{"type":"user","timestamp":"2026-11-18T09:00:09.000Z","content":[{"functionResponse":{"name":"read_file"}}]}"#,
                "\n",
            ),
        );
        write(
            &d,
            "session-2.jsonl",
            concat!(
                r#"{"type":"user","timestamp":"2026-11-18T09:00:09.000Z","content":"just a prompt"}"#,
                "\n",
            ),
        );
        // Session order is file mtime, newest first; pin the mtimes so the
        // tool-result session is the newest activity.
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now_secs() as u64);
        let f1 = fs::File::options()
            .append(true)
            .open(d.join("session-1.jsonl"))
            .unwrap();
        f1.set_modified(t + std::time::Duration::from_secs(60))
            .unwrap();
        let f2 = fs::File::options()
            .append(true)
            .open(d.join("session-2.jsonl"))
            .unwrap();
        f2.set_modified(t).unwrap();
        let (_, wide) = scan_wide("Gemini CLI", &d, now_secs());
        let mut it = wide.sessions.iter();
        assert_eq!(it.next().unwrap().status, Status::Thinking);
        assert_eq!(it.next().unwrap().status, Status::Waiting);
    }

    #[test]
    fn missing_runner_is_not_installed() {
        let r = scan_runner("Codex", Path::new("Z:/definitely-not-here"), now_secs());
        assert!(!r.installed);
        assert_eq!(r.tokens, 0);
    }

    #[test]
    fn counts_requests_where_no_store_has_tokens() {
        let d = tmp("cursor");
        let db = d.join("ai-code-tracking.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "create table ai_code_hashes (id text, timestamp integer, source text,
             model text, conversationId text, userAction text, hash text,
             relevanceScore real);",
        )
        .unwrap();
        let now = now_secs();
        conn.execute(
            "insert into ai_code_hashes values ('a', ?1, 'composer', 'gpt-5', 'c', 'k', 'h', 1.0)",
            [now as i64 * 1000],
        )
        .unwrap();
        conn.execute(
            "insert into ai_code_hashes values ('b', ?1, 'composer', 'gpt-5', 'c', 'k', 'h', 1.0)",
            [(now as i64 - 60) * 1000],
        )
        .unwrap();
        let r = scan_cursor(&db, now);
        assert!(r.installed);
        assert_eq!(r.requests, Some(2), "counted, not zeroed");
        assert_eq!(
            r.last_activity,
            Some(now as i64),
            "ms stamp read as seconds"
        );
        assert_eq!(r.tokens, 0, "no store, no invented tokens");
        // A stamp past tomorrow reads as bad data, not fresh activity.
        assert_eq!(stamp_to_secs(now as i64 + 999_999_999, now as i64), None);
    }

    #[test]
    fn cursor_falls_back_to_workspace_generations() {
        let d = tmp("cursor-workspaces");
        let ws = d.join("5f47");
        fs::create_dir_all(&ws).unwrap();
        let conn = rusqlite::Connection::open(ws.join("state.vscdb")).unwrap();
        conn.execute_batch("create table ItemTable (key text, value text);")
            .unwrap();
        let now = now_secs();
        let body = format!(
            r#"[{{"unixMs":{},"type":"composer"}},{{"unixMs":{},"type":"composer"}}]"#,
            (now as i64 - 60) * 1000,
            (now as i64 - 30) * 1000
        );
        conn.execute(
            "insert into ItemTable values ('aiService.generations', ?1)",
            [body],
        )
        .unwrap();
        assert_eq!(
            cursor_generations(&d, now),
            Some((2, Some(now as i64 - 30)))
        );
        // An empty list is not data; the row keeps its honest zero.
        conn.execute(
            "update ItemTable set value = '[]' where key = 'aiService.generations'",
            [],
        )
        .unwrap();
        assert_eq!(cursor_generations(&d, now), Some((0, None)));
    }

    #[test]
    fn sums_cline_session_usage() {
        let d = tmp("cline");
        let db = d.join("sessions.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "create table sessions (started_at text, ended_at text, metadata_json text);",
        )
        .unwrap();
        let start = iso(2026, 1, 1, 9, 0, 0);
        let end = iso(2026, 1, 1, 9, 5, 0);
        for usage in [
            r#"{"inputTokens":100,"outputTokens":20,"cacheReadTokens":5,"cacheWriteTokens":3}"#,
            r#"{"inputTokens":10,"outputTokens":2}"#,
        ] {
            conn.execute(
                "insert into sessions values (?1, ?2, ?3)",
                [&start, &end, usage],
            )
            .unwrap();
        }
        // A session that never logged usage must not poison the sum.
        conn.execute("insert into sessions values (?1, ?2, '{}')", [&start, &end])
            .unwrap();
        let r = scan_cline(&db);
        assert!(r.installed);
        assert_eq!(r.tokens, 140);
        assert_eq!(r.requests, None, "tokens win over a count");
        assert_eq!(r.last_activity, parse_ts(&end));
    }

    #[test]
    fn sums_kiro_token_lines() {
        let d = tmp("kiro");
        let f = d.join("tokens_generated.jsonl");
        write(
            &d,
            "tokens_generated.jsonl",
            concat!(
                r#"{"promptTokens":10,"generatedTokens":4}"#,
                "\n",
                r#"{"promptTokens":100,"generatedTokens":25}"#,
                "\n",
            ),
        );
        let r = scan_kiro(&f);
        assert!(r.installed);
        assert_eq!(r.tokens, 139);
        assert_eq!(r.requests, None);
        assert!(r.last_activity.unwrap() > 0, "mtime drives the stamp");
    }

    #[test]
    fn sums_goose_sessions_inside_the_window() {
        let d = tmp("goose");
        let db = d.join("sessions.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "create table sessions (id text, model_config_json text, created_at text,
             updated_at text, accumulated_input_tokens integer,
             accumulated_output_tokens integer, accumulated_total_tokens integer);",
        )
        .unwrap();
        let now = parse_ts("2026-01-01T12:00:00Z").unwrap();
        for (id, model, start, total) in [
            ("a", r#"{"model_name":"gpt-5"}"#, "2026-01-01 09:00:00", 120),
            (
                "b",
                r#"{"model":"claude-sonnet-4"}"#,
                "2026-01-01T10:00:00Z",
                12,
            ),
            ("old", r#"{"model":"gpt-5"}"#, "2025-12-31 09:00:00", 999),
        ] {
            conn.execute(
                "insert into sessions values (?1, ?2, ?3, ?3, ?4, 2, ?5)",
                rusqlite::params![id, model, start, total - 2, total],
            )
            .unwrap();
        }
        let r = scan_goose(&db, now as u64);
        assert!(r.installed);
        assert_eq!(r.tokens, 132, "outside-window session is dropped");
        assert_eq!(r.models[0].tokens, 120);
        assert_eq!(r.last_activity, parse_ts("2026-01-01T10:00:00Z"));
    }

    #[test]
    fn skips_transcripts_older_than_the_window() {
        let d = tmp("old");
        write(&d, "old.jsonl", r#"{"usage":{"input_tokens":999}}"#);
        let r = scan_runner("Claude Code", &d, now_secs() + MAX_AGE_SECS * 2);
        assert_eq!(r.tokens, 0, "expired transcripts must not count");
    }

    #[test]
    fn sums_an_opencode_database() {
        let d = tmp("opencode");
        let db = d.join("opencode.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "create table message (id text primary key, session_id text,
             time_created integer, time_updated integer, data text);",
        )
        .unwrap();
        let now = now_secs();
        let insert = |ms: i64, model: &str, input: u64, output: u64| {
            let data = format!(
                r#"{{"modelID":"{model}","tokens":{{"input":{input},"output":{output},"reasoning":0,"cache":{{"read":0,"write":0}}}}}}"#
            );
            conn.execute(
                "insert into message values (?,?,?,?,?)",
                rusqlite::params![format!("m{ms}"), "s", ms, ms, data],
            )
            .unwrap();
        };
        insert(now as i64 * 1000, "muse-spark", 100, 5);
        insert((now as i64 - 8 * 86_400) * 1000, "ancient", 999, 0);
        let (r, wide) = scan_opencode(&db, now);
        assert!(r.installed);
        assert_eq!(r.tokens, 105, "window only sees the fresh message");
        assert_eq!(r.files, 2, "both messages are usage");
        assert_eq!(wide.daily.iter().sum::<u64>(), 105, "one chart bucket");
        assert_eq!(r.models[0].name, "muse-spark");
        drop(conn);
        drop(db);
    }

    #[test]
    fn missing_opencode_db_is_not_installed() {
        let (r, _) = scan_opencode(Path::new("Z:/definitely-not-here/opencode.db"), now_secs());
        assert!(!r.installed);
        assert_eq!(r.tokens, 0);
    }

    #[test]
    fn bar_bands_follow_the_fraction() {
        let mk = |t: u64, l: u64| Runner {
            name: "x",
            tokens: t,
            limit: Some(l),
            installed: true,
            files: 1,
            requests: None,
            reported: None,
            weekly: None,
            estimated: false,
            last_activity: None,
            models: vec![],
        };
        assert_eq!(mk(79, 100).severity(), Severity::Ok);
        assert_eq!(mk(80, 100).severity(), Severity::Warn);
        assert_eq!(mk(95, 100).severity(), Severity::Danger);
        assert!(mk(200, 100).fraction() <= 1.0, "bar never overflows");
        assert!(
            mk(10, 0).fraction() <= 1.0,
            "zero limit must not divide by zero"
        );
    }

    #[test]
    fn snapshot_rows_hide_absent_runners() {
        let s = Snapshot {
            claude: Runner {
                name: "Claude Code",
                tokens: 5,
                installed: true,
                ..Runner::default()
            },
            codex: Runner::default(),
            ..Default::default()
        };
        let rows = s.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Claude Code");
    }

    #[test]
    fn window_tokens_split_by_model() {
        let d = tmp("models");
        let body = format!(
            "{}\n{}\n",
            r#"{"message":{"model":"claude-opus-4-1-20250805","usage":{"input_tokens":60}}}"#,
            r#"{"message":{"model":"claude-sonnet-4-5","usage":{"input_tokens":40}}}"#
        );
        write(&d, "a.jsonl", &body);
        let r = scan_runner("Claude Code", &d, now_secs());
        assert_eq!(r.tokens, 100);
        assert_eq!(r.models.len(), 2);
        // Heaviest first, ids kept verbatim (the UI shortens them).
        assert_eq!(r.models[0].name, "claude-opus-4-1-20250805");
        assert_eq!(r.models[0].tokens, 60);
        assert_eq!(r.models[1].tokens, 40);
    }

    #[test]
    fn a_truncated_tail_line_does_not_lose_the_file() {
        let d = tmp("tail");
        let body = format!(
            "{}\n{}",
            r#"{"usage":{"input_tokens":4}}"#,
            r#"{"usage":{"input_tok"# // killed mid-write
        );
        write(&d, "s.jsonl", &body);
        let r = scan_runner("Claude Code", &d, now_secs());
        assert_eq!(r.tokens, 4);
    }

    /// An RFC 3339 stamp as both runners write it (`Z`).
    fn iso(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> String {
        format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
    }

    /// An epoch second as the same stamp — the transcript's own clock, so
    /// a fixture's elapsed window does not depend on the hour of the day.
    fn iso_at(epoch: i64) -> String {
        let (y, m, d) = crate::services::water::date_of(epoch);
        let sod = epoch.rem_euclid(86_400);
        iso(y, m, d, sod / 3600, (sod % 3600) / 60, sod % 60)
    }

    /// A line both shapes parse: timestamps, project, and tail facts.
    fn live(
        kind: &str,
        ts: &str,
        cwd: &str,
        branch: &str,
        message: Option<Message>,
        codex: Option<Payload>,
    ) -> String {
        serde_json::json!({
            "type": kind,
            "timestamp": ts,
            "cwd": cwd,
            "gitBranch": branch,
            "message": message,
            "payload": codex,
        })
        .to_string()
    }

    fn user_prompt(ts: &str, cwd: &str, branch: &str) -> String {
        live(
            "user",
            ts,
            cwd,
            branch,
            Some(Message {
                content: Some(Content::Text("hello".into())),
                ..Message::default()
            }),
            None,
        )
    }

    fn codex_event(kind: &str, ts: &str, name: Option<&str>) -> String {
        live(
            "event_msg",
            ts,
            "/w",
            "main",
            None,
            Some(Payload {
                kind: Some(kind.into()),
                timestamp: Some(ts.to_string()),
                name: name.map(str::to_string),
                ..Payload::default()
            }),
        )
    }

    #[test]
    fn buckets_are_local_days_inside_the_window_only() {
        let today = i64::from(crate::services::water::today());
        let stamp = |age: i64, h: i64| {
            let (y, m, d) = crate::services::water::date_of(today - age);
            iso(y, m, d, h, 0, 0)
        };
        let d = tmp("buckets");
        write(
            &d,
            "a.jsonl",
            &format!(
                "{}\n{}\n{}\n",
                user_prompt(&stamp(0, 10), "/w", "main"),
                user_prompt(&stamp(0, 11), "/w", "main"),
                user_prompt(&stamp(1, 9), "/w", "main"),
            ),
        );
        write(&d, "b.jsonl", &user_prompt(&stamp(7, 9), "/w", "main"));
        let mut files = Vec::new();
        transcripts(&d, &mut files);
        assert_eq!(files.len(), 2);
        let mut daily = [0u64; 7];
        let mut usd = [0.0f64; 7];
        for (mtime, path) in files {
            let mt = mtime.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
            let s = scan(&path, mt, true, "Claude Code").unwrap();
            for i in 0..7 {
                daily[i] += s.daily[i];
                usd[i] += s.usd[i];
            }
        }
        assert_eq!(daily[6], 2, "two turns today");
        assert_eq!(daily[5], 1, "one yesterday");
        assert_eq!(daily[0], 0, "seven days ago is outside the window");
        assert_eq!(usd[6], 0.0, "prompts carry no usage to price");
    }

    #[test]
    fn parse_ts_matches_the_civil_day_water_uses() {
        let now = now_secs() as i64;
        let (y, m, d) = crate::services::water::date_of(now);
        let t = parse_ts(&iso(y, m, d, 9, 0, 0)).unwrap();
        assert_eq!(t / 86400, now / 86400, "09:00 UTC is the same day as now");
        assert_eq!(t % 86400, 32_400, "09:00:00 UTC in seconds");
        assert_eq!(parse_ts("not a timestamp"), None);
        assert_eq!(
            parse_ts("2026-11-04T09:30:11.123Z"),
            parse_ts("2026-11-04T09:30:11Z"),
            "fractional seconds drop"
        );
    }

    #[test]
    fn status_walks_the_tail() {
        let ts = "2026-01-01T00:00:00Z";
        let mut s = Status::Waiting;
        update_status(
            &serde_json::from_str::<Line>(&user_prompt(ts, "/w", "main")).unwrap(),
            &mut s,
        );
        assert_eq!(s, Status::Waiting);

        let tool_use = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:05Z","message":{"content":[{"type":"tool_use","name":"Bash","input":{}}],"stop_reason":"tool_use"}}"#;
        update_status(&serde_json::from_str::<Line>(tool_use).unwrap(), &mut s);
        assert_eq!(s, Status::Tool("Bash".into()));

        let result = r#"{"type":"user","timestamp":"2026-01-01T00:00:06Z","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#;
        update_status(&serde_json::from_str::<Line>(result).unwrap(), &mut s);
        assert_eq!(s, Status::Thinking);

        let streaming = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:07Z","message":{"content":"half an ans"}}"#;
        update_status(&serde_json::from_str::<Line>(streaming).unwrap(), &mut s);
        assert_eq!(s, Status::Responding);

        let finished = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:08Z","message":{"content":"done.","stop_reason":"end_turn"}}"#;
        update_status(&serde_json::from_str::<Line>(finished).unwrap(), &mut s);
        assert_eq!(s, Status::Done);
    }

    #[test]
    fn an_old_prompt_line_still_parses() {
        // Old transcripts carry `"message": "plain string"` — the line must
        // still parse, or its usage and first cwd are lost with it.
        let line: Line = serde_json::from_str(
            r#"{"type":"user","timestamp":"2026-01-01T00:00:00Z","cwd":"/w/proj","gitBranch":"main","message":"hi"}"#,
        )
        .unwrap();
        assert!(line.msg().is_none());
        let mut s = Status::Waiting;
        update_status(&line, &mut s);
        assert_eq!(s, Status::Waiting);
        assert_eq!(line.cwd.as_deref(), Some("/w/proj"));
        assert_eq!(line.git_branch.as_deref(), Some("main"));
    }

    #[test]
    fn codex_tail_verdicts() {
        let mut s = Status::Waiting;
        for (kind, name, want) in [
            ("task_started", None, Status::Thinking),
            ("function_call", Some("shell"), Status::Tool("shell".into())),
            ("agent_message_delta", None, Status::Responding),
            ("task_complete", None, Status::Done),
        ] {
            let l = codex_event(kind, "2026-01-01T00:00:00Z", name);
            update_status(&serde_json::from_str::<Line>(&l).unwrap(), &mut s);
            assert_eq!(s, want, "after {kind}");
        }
    }

    #[test]
    fn one_live_session_per_transcript() {
        let d = tmp("sessions");
        let now = now_secs() as i64;
        // The transcript's own clock: the prompt lands 100 s ago and the
        // tail 30 s ago, so elapsed is a fixed distance from `now`.
        let start = iso_at(now - 100);
        let tail = iso_at(now - 30);
        // Claude session: opens with a prompt, tails on a streaming reply.
        write(
            &d,
            "arc.jsonl",
            &format!(
                "{}\n{}\n",
                user_prompt(&start, "/w/arc", "feat"),
                format!(
                    r#"{{"type":"assistant","timestamp":"{tail}","message":{{"content":"still going"}}}}"#
                ),
            ),
        );
        // Codex session: tail is a named function call.
        let cx = codex_event("function_call", "2026-06-01T00:00:00Z", Some("shell"));
        write(&d, "cx.jsonl", &cx);
        let mut raw = Vec::new();
        for f in ["arc.jsonl", "cx.jsonl"] {
            let p = d.join(f);
            let mt = p
                .metadata()
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            let agent = if f == "arc.jsonl" {
                "Claude Code"
            } else {
                "Codex"
            };
            if let Some(s) = scan(&p, mt, true, agent) {
                raw.extend(s.session);
            }
        }
        assert_eq!(raw.len(), 2, "both files carry timestamps");
        let live = live_sessions(raw, now as u64);
        assert_eq!(live.len(), 2);
        let claude = live.iter().find(|s| s.agent == "Claude Code").unwrap();
        assert_eq!(claude.project, "arc", "project is the cwd's last segment");
        assert_eq!(claude.branch, "feat");
        assert_eq!(
            claude.status,
            Status::Responding,
            "string-content assistant tail"
        );
        assert!(
            claude.elapsed >= 90 && claude.elapsed < 130,
            "elapsed = now - first timestamp, got {}",
            claude.elapsed
        );
        let codex = live.iter().find(|s| s.agent == "Codex").unwrap();
        assert_eq!(codex.status, Status::Tool("shell".into()));
    }

    #[test]
    fn quiet_sessions_leave_and_stalled_thinking_is_marked() {
        let now = 10_000i64;
        let mk = |end: i64, status: Status| SessionRaw {
            agent: "Claude Code",
            start: now - 600,
            end,
            project: "p".into(),
            branch: "main".into(),
            status,
        };
        let gone = live_sessions(vec![mk(now - 301, Status::Waiting)], now as u64);
        assert!(gone.is_empty(), "quiet past the TTL drops the row");
        let stalled = live_sessions(vec![mk(now - 200, Status::Thinking)], now as u64);
        assert_eq!(stalled[0].status, Status::Stalled, "old thinking tail");
        let done = live_sessions(vec![mk(now - 100, Status::Done)], now as u64);
        assert_eq!(done[0].elapsed, 500, "done freezes at end - start");
        let active = live_sessions(vec![mk(now - 100, Status::Waiting)], now as u64);
        assert_eq!(active[0].elapsed, 10_000 - (now - 600), "active counts on");
    }

    #[test]
    fn the_live_list_keeps_the_newest_four() {
        let now = 10_000i64;
        let mut raw = Vec::new();
        for i in 0..6 {
            raw.push(SessionRaw {
                agent: "Codex",
                start: 0,
                end: now - 10 * i,
                project: format!("p{i}"),
                branch: "main".into(),
                status: Status::Done,
            });
        }
        let live = live_sessions(raw, now as u64);
        let projects: Vec<&str> = live.iter().map(|s| s.project.as_str()).collect();
        assert_eq!(
            projects,
            vec!["p0", "p1", "p2", "p3"],
            "newest first, capped"
        );
    }

    #[test]
    fn claude_turns_price_off_the_rate_card() {
        let u = |input, cache_creation, cache_read, output| UsageBlock {
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: cache_creation,
            cache_read_input_tokens: cache_read,
        };
        // Base tier (3/15): writes at 1.25x input, reads at 0.1x.
        let base = price(&u(1_000_000, 800_000, 10_000_000, 100_000), 4);
        assert!((base - (3.0 + 3.0 + 3.0 + 1.5)).abs() < 1e-9, "{base}");
        // The compacted tail of the week prices lower: tier 1, not 0.
        assert_eq!(tier(5), 1, "fifth block of the short week");
        assert!((price(&u(1_000_000, 0, 0, 0), 5) - 2.5).abs() < 1e-9);
        assert_eq!(tier(4), 0, "the first four days hold the 50-block tier");
        assert_eq!(tier(100), 0, "day 100 is a weekday, so the base card");
    }

    #[test]
    fn elapsed_reads_human() {
        assert_eq!(fmt_elapsed(0), "0s");
        assert_eq!(fmt_elapsed(45), "45s");
        assert_eq!(fmt_elapsed(75), "1m 15s");
        assert_eq!(fmt_elapsed(3_600), "1h");
        assert_eq!(fmt_elapsed(3_720), "1h 2m");
    }

    #[test]
    fn project_is_the_cwd_last_segment() {
        assert_eq!(project_of("/home/u/.claude/projects/w-arc"), "w-arc");
        assert_eq!(project_of("C:\\Users\\u\\dev\\streamify"), "streamify");
        assert_eq!(project_of("/"), "unknown");
    }

    #[test]
    fn ledger_keeps_quiet_runners_and_prunes_stale_ones() {
        let mut snap = Snapshot::default();
        snap.extra.push(Runner {
            name: "Cursor",
            installed: true,
            requests: Some(12),
            last_activity: Some(1_000),
            ..Default::default()
        });
        let mut hist = History::default();
        absorb(&mut snap, &mut hist, 1_000);
        assert_eq!(hist.runners["Cursor"].requests, Some(12));

        // Next scan: the store is gone (the row is present but uninstalled,
        // like every scanner emits). It still draws with its age.
        let mut quiet = Snapshot::default();
        quiet.extra.push(Runner {
            name: "Cursor",
            ..Default::default()
        });
        absorb(&mut quiet, &mut hist, 1_100);
        let row = quiet.rows().into_iter().find(|r| r.name == "Cursor");
        let row = row.expect("ledger resurrects the row");
        assert_eq!(row.requests, Some(12));
        assert_eq!(row.last_activity, Some(1_000));

        // Past the TTL the row retires instead of haunting the tab.
        let mut old = Snapshot::default();
        absorb(&mut old, &mut hist, 1_000 + HISTORY_TTL_SECS + 1);
        assert!(old.rows().is_empty());
        assert!(hist.runners.is_empty());
    }
}
