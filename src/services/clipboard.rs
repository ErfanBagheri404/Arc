//! Clipboard history: text entries, newest first, capped and persisted.
//!
//! Capture is a *poll* of `GetClipboardSequenceNumber`, woken by
//! `AddClipboardFormatListener` rather than driven by it: `WM_CLIPBOARDUPDATE`
//! only pokes the worker (`wake()`), which then reads the sequence counter and,
//! when it moved, the text. No clipboard read ever happens on the UI thread —
//! the clipboard is a single shared lock, and opening it there could stall the
//! render loop behind another app's large paste. The 400 ms sleep stays as the
//! fallback cadence; a message just cuts it short.
//!
//! Images are listed by label (`Image 1920 × 1080`). Their `CF_DIB` copy is
//! decoded into a small JPEG preview beside the history file, so the detail
//! window can show a local thumbnail without keeping the full bitmap. Restore
//! is still text-only; the preview is display data, not a re-copyable image.
//!
//! CUT: `CF_HDROP` file entries — shell PIDL parsing, and a file copy is not
//! the text-plus-image surface this tab promises.
//!
//! CUT: `rusqlite` persistence from the plan. A JSON file written on change is
//! a few dozen lines and one fewer native dependency; the cap keeps it bounded.
//!
//! Privacy gate: capture is OFF until the user opts in, so nothing is ever
//! recorded without consent. Turning it back off clears the file.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How many entries are kept. Oldest fall off the end.
pub const MAX_ENTRIES: usize = 50;
/// Longest single entry kept, in bytes of UTF-16 text. Past this an entry is
/// dropped rather than stored: a pasted 10 MB log is not history worth keeping.
pub const MAX_BYTES: usize = 256 * 1024;
/// Poll cadence. A copy is followed within 400 ms; a slower poll would make the
/// panel look like it missed entries.
const POLL: Duration = Duration::from_millis(400);

/// `CF_UNICODETEXT`, not re-exported from `DataExchange` at windows 0.62.
const CF_UNICODETEXT: u32 = 13;
/// `CF_DIB` / `CF_BITMAP`: the two shapes a screenshot lands in.
const CF_DIB: u32 = 8;
const CF_BITMAP: u32 = 2;
/// Leading-cell kind for an image entry. Persisted, so `is_image` needs no
/// extra field and old files (kind `e`) still load.
pub const IMAGE_KIND: char = 'I';
/// `CF_DIB` / `CF_BITMAP`: the two shapes a screenshot lands in.
/// Leading-cell kind for an image entry. Persisted, so `is_image` needs no
/// extra field and old files (kind `e`) still load.

/// Live history handles, published by [`Clipboard::start`] so a tool worker
/// can record a user-triggered copy without waiting for the sequence poller.
struct Recorder {
    entries: Arc<Mutex<Vec<Entry>>>,
    enabled: Arc<Mutex<bool>>,
}

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// One captured clipboard entry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub text: String,
    /// Seconds since the Unix epoch, stored as an integer so the file is
    /// portable and does not depend on a timestamp type's format.
    pub at: u64,
    /// Single-character preview for the panel's leading cell.
    pub kind: char,
    /// Full path of the executable that owned the foreground window when this
    /// copy arrived. Empty for entries recorded before attribution existed or
    /// when the foreground process could not be queried.
    #[serde(default)]
    pub source: String,
}

impl Entry {
    /// An image entry holds a label, not pixels: it is listed and never
    /// restored.
    pub fn is_image(&self) -> bool {
        self.kind == IMAGE_KIND
    }

    /// A one-line preview: control characters and newlines collapsed, then
    /// truncated so the panel never has to wrap.
    pub fn preview(&self, max_chars: usize) -> String {
        preview(&self.text, max_chars)
    }
}

/// Decode the clipboard's `CF_DIB` payload into a screenshot [`Frame`], then
/// reuse the screenshot pipeline's JPEG preview encoder for the history row.
/// Returns the row label and an optional small preview; a mystery or
/// unsupported DIB still produces the label so the copy is never dropped.
fn image_snapshot() -> Option<(String, Option<Vec<u8>>)> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    fn available(fmt: u32) -> bool {
        unsafe { IsClipboardFormatAvailable(fmt).is_ok() }
    }
    if !available(CF_DIB) && !available(CF_BITMAP) {
        return None;
    }
    if !available(CF_DIB) {
        return Some(("Image copied".to_string(), None));
    }
    // SAFETY: every exit closes the clipboard; the handle stays owned by the
    // clipboard, so it is locked for reading only and never freed here.
    unsafe {
        OpenClipboard(None).ok()?;
        let out = (|| {
            let handle = GetClipboardData(CF_DIB).ok()?;
            let lock = GlobalLock(HGLOBAL(handle.0));
            if lock.is_null() {
                return None;
            }
            let len = GlobalSize(HGLOBAL(handle.0));
            let dib = if len >= 40 && len <= 128 * 1024 * 1024 {
                Some(std::slice::from_raw_parts(lock as *const u8, len).to_vec())
            } else {
                None
            };
            let p = lock as *const u8;
            let w = (*(p.add(4) as *const i32)).unsigned_abs();
            let h = (*(p.add(8) as *const i32)).unsigned_abs();
            let _ = GlobalUnlock(HGLOBAL(handle.0));
            let label = image_label_for(w, h);
            let preview = dib
                .and_then(|b| dib_to_frame(&b))
                .and_then(|f| f.encode_jpeg(640, 88));
            Some((label, preview))
        })();
        let _ = CloseClipboard();
        out
    }
}

/// Turn a packed DIB (BITMAPINFOHEADER + optional palette + pixels) into the
/// same top-down BGRA [`Frame`] the screen-capture path produces. Supports
/// uncompressed 24/32-bit DIBs and the 32-bit BI_BITFIELDS DIB that GDI+ /
/// .NET clipboard images use (masks either in a V4/V5 header or directly
/// after a 40-byte header); other layouts simply return `None` (label only).
fn dib_to_frame(dib: &[u8]) -> Option<crate::services::tools::capture::Frame> {
    if dib.len() < 40 {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([dib[o], dib[o + 1], dib[o + 2], dib[o + 3]]);
    let i32_at = |o: usize| i32::from_le_bytes([dib[o], dib[o + 1], dib[o + 2], dib[o + 3]]);
    let header = u32_at(0) as usize;
    let w = i32_at(4);
    let h = i32_at(8);
    let bpp = u16::from_le_bytes([dib[14], dib[15]]);
    let compression = u32_at(16);
    if header < 40 || header > dib.len() || w <= 0 || h == 0 {
        return None;
    }
    let rows = h.unsigned_abs() as usize;
    if (w as usize) > 8192 || rows > 8192 || (w as usize).saturating_mul(rows) > 32_000_000 {
        return None;
    }
    let bitfields = compression == 3 || compression == 6;
    if !(compression == 0 || bitfields) || (bpp != 24 && bpp != 32) {
        return None;
    }
    let clr_used = u32_at(32) as usize;
    let palette = if bpp <= 8 {
        clr_used.max(1usize << bpp)
    } else {
        clr_used
    };
    // With a 40-byte BITMAPINFOHEADER and BI_BITFIELDS, the channel masks
    // sit between the header and the pixels (12 bytes for BI_BITFIELDS,
    // 16 for BI_ALPHABITFIELDS); V4/V5 headers embed them at offset 40.
    let masks_in_header = header >= 52;
    let masks_extra = if bitfields && !masks_in_header {
        if compression == 6 {
            16
        } else {
            12
        }
    } else {
        0
    };
    let offset = header
        .checked_add(masks_extra)?
        .checked_add(palette.checked_mul(4)?)?;
    let stride = ((w as usize * bpp as usize + 31) / 32) * 4;
    let end = offset.checked_add(stride.checked_mul(rows)?)?;
    if end > dib.len() {
        return None;
    }
    let (rmask, gmask, bmask) = if bitfields {
        let mbase = if masks_in_header { 40 } else { header };
        if mbase + 12 > dib.len() {
            return None;
        }
        (u32_at(mbase), u32_at(mbase + 4), u32_at(mbase + 8))
    } else if bpp == 32 {
        (0x00ff_0000, 0x0000_ff00, 0x0000_00ff)
    } else {
        (0, 0, 0)
    };
    if bitfields && (rmask == 0 || gmask == 0 || bmask == 0) {
        return None;
    }
    let channel = |px: u32, mask: u32| -> u8 {
        let shift = mask.trailing_zeros();
        let max = (mask >> shift) as u64;
        if max == 0 {
            return 0;
        }
        let v = ((px & mask) >> shift) as u64;
        ((v * 255 + max / 2) / max) as u8
    };
    let mut bgra = Vec::with_capacity((w as usize) * rows * 4);
    for y in 0..rows {
        let src_y = if h > 0 { rows - 1 - y } else { y };
        let row = &dib[offset + src_y * stride..offset + src_y * stride + stride];
        if bitfields {
            if bpp == 32 {
                for px in row[..w as usize * 4].chunks_exact(4) {
                    let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                    bgra.extend_from_slice(&[
                        channel(v, bmask),
                        channel(v, gmask),
                        channel(v, rmask),
                        255,
                    ]);
                }
            } else {
                for px in row[..w as usize * 3].chunks_exact(3) {
                    let v = px[0] as u32 | (px[1] as u32) << 8 | (px[2] as u32) << 16;
                    bgra.extend_from_slice(&[
                        channel(v, bmask),
                        channel(v, gmask),
                        channel(v, rmask),
                        255,
                    ]);
                }
            }
        } else if bpp == 32 {
            for px in row[..w as usize * 4].chunks_exact(4) {
                bgra.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        } else {
            for px in row[..w as usize * 3].chunks_exact(3) {
                bgra.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
    }
    Some(crate::services::tools::capture::Frame {
        x: 0,
        y: 0,
        w: w as usize,
        h: rows,
        bgra,
    })
}

/// Directory holding clipboard preview thumbnails. Files are named by the
/// entry timestamp and cleaned up with the history they belong to.
fn preview_dir() -> std::path::PathBuf {
    super::settings::app_dir().join("clip_previews")
}

fn preview_path(at: u64) -> std::path::PathBuf {
    preview_dir().join(format!("{at}.jpg"))
}

fn save_preview(at: u64, jpeg: &[u8]) -> bool {
    let dir = preview_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let ok = std::fs::write(preview_path(at), jpeg).is_ok();
    if ok {
        // Drop a cached miss from an earlier lookup so the next paint resolves
        // the freshly written file.
        if let Ok(mut cache) = preview_cache().lock() {
            cache.remove(&at);
        }
    }
    ok
}

/// Drop a preview when its history entry is removed.
fn delete_preview(at: u64) {
    let _ = std::fs::remove_file(preview_path(at));
    if let Ok(mut cache) = preview_cache().lock() {
        cache.remove(&at);
    }
}

/// Forget every preview (clear history / consent off).
fn clear_previews() {
    let _ = std::fs::remove_dir_all(preview_dir());
    if let Ok(mut cache) = preview_cache().lock() {
        cache.clear();
    }
}

/// Keep only preview files whose entry timestamp is still in the history.
fn retain_previews(entries: &[Entry]) {
    let Ok(dir) = std::fs::read_dir(preview_dir()) else {
        return;
    };
    let keep: std::collections::HashSet<String> = entries
        .iter()
        .filter(|e| e.is_image())
        .map(|e| format!("{}.jpg", e.at))
        .collect();
    for item in dir.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        if !keep.contains(&name) {
            let _ = std::fs::remove_file(item.path());
        }
    }
    if let Ok(mut cache) = preview_cache().lock() {
        cache.retain(|at, _| entries.iter().any(|e| e.at == *at && e.is_image()));
    }
}

/// Handle for an image entry's saved preview, if one exists. The bytes are
/// interned once and cached so paint frames do not re-read or re-hash the file;
/// missing previews are cached as a zero sentinel so old entries without one
/// do not hit the filesystem every paint.
pub fn preview_handle(at: u64) -> Option<u64> {
    if let Ok(cache) = preview_cache().lock() {
        if let Some(&h) = cache.get(&at) {
            return if h == 0 { None } else { Some(h) };
        }
    }
    let bytes = match std::fs::read(preview_path(at)) {
        Ok(bytes) => bytes,
        Err(_) => {
            if let Ok(mut cache) = preview_cache().lock() {
                cache.insert(at, 0);
            }
            return None;
        }
    };
    let handle = crate::core::imagedb::intern(&bytes);
    if handle.0 == 0 {
        if let Ok(mut cache) = preview_cache().lock() {
            cache.insert(at, 0);
        }
        return None;
    }
    if let Ok(mut cache) = preview_cache().lock() {
        cache.insert(at, handle.0);
    }
    Some(handle.0)
}

static PREVIEW_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
    std::sync::OnceLock::new();

fn preview_cache() -> &'static std::sync::Mutex<std::collections::HashMap<u64, u64>> {
    PREVIEW_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Label for a non-text clipboard: `Image 1920 × 1080`, or `Image copied`
/// when only `CF_BITMAP` is on offer (it carries no header). `None` when the
/// clipboard holds text, or nothing recognisable.
/// The name an image copy wears in the history row and in the copied HUD.
fn image_label_for(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        "Image copied".to_string()
    } else {
        format!("Image {w} × {h}")
    }
}

/// The name an image copy wears in the history row and in the copied HUD.

pub fn image_label() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::GlobalLock;

    fn available(fmt: u32) -> bool {
        unsafe { IsClipboardFormatAvailable(fmt).is_ok() }
    }
    if !available(CF_DIB) && !available(CF_BITMAP) {
        return None;
    }
    if !available(CF_DIB) {
        return Some("Image copied".to_string());
    }
    // SAFETY: every exit closes the clipboard; the handle stays owned by the
    // clipboard, so it is locked for reading only and never freed here.
    unsafe {
        OpenClipboard(None).ok()?;
        let label = (|| {
            let handle = GetClipboardData(CF_DIB).ok()?;
            let lock = GlobalLock(HGLOBAL(handle.0));
            if lock.is_null() {
                return None;
            }
            // BITMAPINFOHEADER: biWidth at offset 4, biHeight at offset 8.
            let p = lock as *const u8;
            let w = (*(p.add(4) as *const i32)).unsigned_abs();
            let h = (*(p.add(8) as *const i32)).unsigned_abs();
            Some(image_label_for(w, h))
        })();
        let _ = CloseClipboard();
        label
    }
}

/// Label for a non-text clipboard: `Image 1920 × 1080`, or `Image copied`
/// when only `CF_BITMAP` is on offer (it carries no header). `None` when the
/// clipboard holds text, or nothing recognisable.
/// The name an image copy wears in the history row and in the copied HUD.

/// A one-line preview: control characters and newlines collapsed, then
/// truncated so the panel never has to wrap. Free fn so one-off reads (the
/// copied-HUD head with consent off) share the exact same shape.
pub fn preview(text: &str, max_chars: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    let out = out.trim();
    if out.chars().count() <= max_chars {
        return out.to_string();
    }
    // Silent cut: no "…" — nothing in the app is ever ellipsized.
    out.chars().take(max_chars).collect()
}

/// Whether the user has consented to clipboard capture, and where history lives.
///
/// Both live in one small JSON file next to the log. Consent defaults to
/// **false**: a fresh install records nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Store {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    entries: Vec<Entry>,
}

impl From<toml::Table> for Store {
    fn from(t: toml::Table) -> Self {
        let enabled = super::settings::get_bool(&t, "clip_enabled", false);
        let entries = match t.get("entries").and_then(|v| v.as_array()) {
            Some(list) => list
                .iter()
                .filter_map(|v| {
                    let e = v.as_table()?;
                    Some(Entry {
                        text: e.get("text")?.as_str()?.to_string(),
                        at: e.get("at")?.as_integer()? as u64,
                        kind: e
                            .get("kind")
                            .and_then(|k| k.as_str())
                            .and_then(|k| k.chars().next())
                            .unwrap_or('e'),
                        source: e
                            .get("source")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect(),
            None => Vec::new(),
        };
        Self { enabled, entries }
    }
}

/// The clipboard service: owns the file, the worker thread, and the snapshot.
pub struct Clipboard {
    shared: Arc<Mutex<Vec<Entry>>>,
    /// Shared with the worker: flipping consent off must stop capture at once,
    /// not at the next restart.
    enabled: Arc<Mutex<bool>>,
    /// How many clipboard changes the worker has seen, consent or no consent.
    /// The copied HUD is the feedback for an explicit copy, not a history row,
    /// so it must fire even when capture is off.
    copies: Arc<AtomicU64>,
    /// (generation, condvar): `wake()` bumps the generation and notifies, the
    /// worker sleeps on the condvar instead of a blind sleep, so a copy is
    /// picked up in ~0 ms instead of at the next 400 ms tick.
    wake: Arc<(Mutex<u32>, Condvar)>,
}

impl Clipboard {
    /// Load history and start the worker. Consent is read from disk; when it is
    /// off, any stored entries are dropped and the file is rewritten empty, so
    /// disabling really forgets.
    pub fn start() -> Self {
        let mut store = load();
        if !store.enabled {
            if !store.entries.is_empty() {
                store.entries.clear();
                let _ = save(&store);
            }
            clear_previews();
        }
        let entries = store.entries;
        let enabled = store.enabled;
        // Warm the icon cache for persisted sources right away: extraction is
        // asynchronous, so cards painted before the worker finishes simply
        // use the generic glyph until the wake redraw picks up the icon.
        let sources: Vec<String> = {
            let mut seen = std::collections::HashSet::new();
            entries
                .iter()
                .filter(|e| !e.source.is_empty() && seen.insert(e.source.clone()))
                .map(|e| e.source.clone())
                .collect()
        };

        let shared = Arc::new(Mutex::new(entries));
        let flag = Arc::new(Mutex::new(enabled));
        let copies = Arc::new(AtomicU64::new(0));
        if let Ok(mut slot) = RECORDER.lock() {
            *slot = Some(Recorder {
                entries: shared.clone(),
                enabled: flag.clone(),
            });
        }

        let worker_entries = shared.clone();
        let worker_flag = flag.clone();
        let worker_copies = copies.clone();
        let wake: Arc<(Mutex<u32>, Condvar)> = Arc::default();
        let worker_wake = wake.clone();
        std::thread::Builder::new()
            .name("arc-clipboard".into())
            .spawn(move || run(worker_entries, worker_flag, worker_copies, worker_wake))
            .ok();
        for source in sources {
            let _ = app_icon(&source);
        }

        Self {
            shared,
            enabled: flag,
            copies,
            wake,
        }
    }

    /// Newest first.
    pub fn snapshot(&self) -> Vec<Entry> {
        self.shared.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// Break the worker's sleep immediately. Called from the app loop on
    /// `WM_CLIPBOARDUPDATE`, so the sequence counter is re-read this frame and
    /// the 400 ms sleep is only the fallback when no message arrives.
    pub fn wake(&self) {
        let (lock, cv) = &*self.wake;
        if let Ok(mut gen) = lock.lock() {
            *gen = gen.wrapping_add(1);
            cv.notify_all();
        }
    }

    /// How many clipboard changes have happened since start.
    pub fn copy_count(&self) -> u64 {
        self.copies.load(Ordering::Relaxed)
    }

    /// Is capture on?
    pub fn enabled(&self) -> bool {
        self.enabled.lock().map(|b| *b).unwrap_or(false)
    }

    /// Turn capture on or off. Turning it off clears the history and the file —
    /// the switch has to be a real opt-out, not a pause.
    pub fn set_enabled(&self, on: bool) {
        if let Ok(mut b) = self.enabled.lock() {
            *b = on;
        }
        // Turning it off forgets; turning it on starts from empty. Either way
        // the file is rewritten, so consent and history never disagree.
        if let Ok(mut e) = self.shared.lock() {
            e.clear();
        }
        clear_previews();
        let _ = save(&Store {
            enabled: on,
            entries: Vec::new(),
        });
    }

    /// Drop every entry but keep consent — the panel's "Clear all" button.
    #[allow(dead_code)] // ponytail: the panel's Clear-all button is not wired yet.
    pub fn clear(&self) {
        if let Ok(mut e) = self.shared.lock() {
            e.clear();
        }
        clear_previews();
        let _ = save(&Store {
            enabled: self.enabled(),
            entries: Vec::new(),
        });
    }

    /// Drop one entry from the history and persist.
    pub fn remove(&self, index: usize) {
        let mut removed: Option<u64> = None;
        if let Ok(mut e) = self.shared.lock() {
            if index < e.len() {
                removed = Some(e.remove(index).at);
            }
            let _ = save(&Store {
                enabled: self.enabled(),
                entries: e.clone(),
            });
        }
        if let Some(at) = removed {
            delete_preview(at);
        }
    }

    /// Rewrite the text of the entry with timestamp `at` and persist. Used by
    /// the colour detail window's inline hex editor; the system clipboard is
    /// left alone. Returns whether an entry was found and updated.
    pub fn update_text(&self, at: u64, text: &str) -> bool {
        let mut updated = false;
        if let Ok(mut e) = self.shared.lock() {
            if let Some(entry) = e.iter_mut().find(|x| x.at == at && !x.is_image()) {
                entry.text = text.to_string();
                updated = true;
            }
            if updated {
                let _ = save(&Store {
                    enabled: self.enabled(),
                    entries: e.clone(),
                });
            }
        }
        updated
    }

    /// Put `entry`'s text back on the clipboard.
    pub fn restore(text: &str) -> bool {
        set_text(text)
    }
}

/// Block until `wake()` bumps the generation or `deadline` passes; returns the
/// generation seen. Split out so the sleep-and-wake contract is testable
/// without a real clipboard or app loop.
fn wait_until_woken(wake: &(Mutex<u32>, Condvar), seen_gen: u32, deadline: Instant) -> u32 {
    let (lock, cv) = wake;
    if let Ok(mut gen) = lock.lock() {
        while *gen == seen_gen && Instant::now() < deadline {
            gen = match cv.wait_timeout(gen, deadline - Instant::now()) {
                Ok((g, _)) => g,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        *gen
    } else {
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        seen_gen
    }
}

fn run(
    entries: Arc<Mutex<Vec<Entry>>>,
    enabled: Arc<Mutex<bool>>,
    copies: Arc<AtomicU64>,
    wake: Arc<(Mutex<u32>, Condvar)>,
) {
    crate::app::dbg_spawn_log("clipboard.rs");
    let mut last_seq = 0u32;
    let mut primed = false;
    let mut seen_gen = 0u32;
    loop {
        seen_gen = wait_until_woken(&wake, seen_gen, Instant::now() + POLL);
        let seq = sequence();
        if seq == 0 {
            continue;
        }
        // A moved sequence number is the user's copy, consent or not: the
        // copied HUD is feedback for the click itself, not a history row, and
        // re-copying the same text still bounces the pill. The first tick only
        // primes — whatever was on the clipboard before Arc started is not
        // this app's copy.
        let changed = primed && seq != last_seq;
        if changed {
            copies.fetch_add(1, Ordering::Relaxed);
        }
        last_seq = seq;
        primed = true;
        // Consent off: keep tracking the counter so turning it on does not
        // immediately re-capture whatever happened while it was off.
        if !enabled.lock().map(|b| *b).unwrap_or(false) {
            continue;
        }
        if !changed {
            continue;
        }
        // Another process can hold the clipboard open; skip this tick rather
        // than blocking the worker on a global lock.
        // Text first; anything else that is an image becomes a label entry so
        // a screenshot copy still shows up instead of vanishing.
        let (text, kind, preview) = match read_text() {
            Some(t) => {
                let kind = kind_of(t.trim());
                (t, kind, None)
            }
            None => match image_snapshot() {
                Some((label, preview)) => (label, IMAGE_KIND, preview),
                None => continue,
            },
        };
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_BYTES {
            continue;
        }
        // Image entries own a preview file named by `at`; bump the timestamp
        // on a same-second collision so two screenshots never overwrite each
        // other's thumbnail.
        let mut at = unix_now();
        if kind == IMAGE_KIND && preview.is_some() {
            while preview_path(at).exists() {
                at = at.saturating_add(1);
            }
        }
        let entry = Entry {
            text: text.to_string(),
            at,
            kind,
            source: foreground_source(),
        };
        let source = entry.source.clone();
        let mut store_entries = match entries.lock() {
            Ok(e) => e,
            Err(_) => return,
        };
        // Copying the same text twice is not history. Images compare their
        // previews, so two screenshots of the same size are not mistaken for
        // duplicates just because their label matches.
        let duplicate = store_entries.first().is_some_and(|first| {
            if first.text != entry.text {
                return false;
            }
            if kind == IMAGE_KIND {
                match (&preview, preview_path(first.at).exists()) {
                    (Some(new), true) => std::fs::read(preview_path(first.at))
                        .map(|old| old == *new)
                        .unwrap_or(false),
                    (None, false) => true,
                    _ => false,
                }
            } else {
                true
            }
        });
        if duplicate {
            continue;
        }
        if let Some(bytes) = preview.as_deref() {
            let _ = save_preview(entry.at, bytes);
        }
        store_entries.insert(0, entry);
        store_entries.truncate(MAX_ENTRIES);
        let snapshot = store_entries.clone();
        drop(store_entries);
        retain_previews(&snapshot);
        let _ = save(&Store {
            enabled: true,
            entries: snapshot,
        });
        // Pull the shell icon off the UI thread while the program is still
        // fresh in the shell's icon cache; the next paint finds it cached.
        let _ = app_icon(&source);
    }
}

/// Which cell the panel shows: a letter for text, a digit for a number, a dot for
/// a single glyph. Purely a colour hint for the leading cell.
fn kind_of(text: &str) -> char {
    match text.chars().next() {
        Some(c) if c.is_ascii_digit() => '0',
        Some(c) if c.is_alphabetic() => 'A',
        _ => '.',
    }
}

/// `GetClipboardSequenceNumber`: 0 on failure.
fn sequence() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Read `CF_UNICODETEXT`, or `None` for any other format (an image, a file
/// drop) or a clipboard another process is holding.
/// Read the clipboard's text right now, ignoring capture consent.
///
/// Consent governs *history*, not reading: a click that consumes the clipboard
/// is an explicit user action, so it needs no opt-in.
pub fn paste() -> Option<String> {
    read_text()
}

fn read_text() -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};

    // SAFETY: every early exit closes the clipboard. The handle from
    // `GetClipboardData` is owned by the clipboard, not by us.
    unsafe {
        OpenClipboard(None).ok()?;
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let lock = windows::Win32::System::Memory::GlobalLock(
                windows::Win32::Foundation::HGLOBAL(handle.0),
            );
            if lock.is_null() {
                return None;
            }
            // Cap the scan: a hostile or corrupt clipboard can be arbitrarily
            // long, and we would rather truncate than allocate without bound.
            let scan = MAX_BYTES.min(1024 * 1024);
            let mut len = 0usize;
            while len < scan {
                let ch = *(lock as *const u16).add(len);
                if ch == 0 {
                    break;
                }
                len += 1;
            }
            let slice = std::slice::from_raw_parts(lock as *const u16, len);
            Some(String::from_utf16_lossy(slice))
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Copy text for a tool action and record it in history right away.
///
/// The clipboard poller would normally pick this up, but tool workers run
/// outside the UI thread; recording here makes the copy show up in the
/// Clipboard tab without waiting for a tick (and without depending on it).
/// History consent is still respected: with capture off nothing is stored.
pub fn copy_text(text: &str) -> bool {
    let ok = set_text(text);
    if ok {
        record_text(text);
    }
    ok
}

/// Record `text` at the top of the live history if capture is enabled.
///
/// Does not touch the system clipboard. Returns whether capture is on and the
/// entry is (or already was) the newest row.
pub fn record_text(text: &str) -> bool {
    let (entries, enabled) = match RECORDER.lock() {
        Ok(slot) => match slot.as_ref() {
            Some(r) => (r.entries.clone(), r.enabled.clone()),
            None => return false,
        },
        Err(_) => return false,
    };
    let on = enabled.lock().map(|b| *b).unwrap_or(false);
    if !on {
        return false;
    }
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_BYTES {
        return false;
    }
    let entry = Entry {
        text: text.to_string(),
        at: unix_now(),
        kind: kind_of(text),
        source: foreground_source(),
    };
    let source = entry.source.clone();
    let mut store_entries = match entries.lock() {
        Ok(e) => e,
        Err(_) => return false,
    };
    // Same dedupe as the poller: copying the newest item again is not a row.
    if store_entries.first().map(|e| e.text.as_str()) == Some(text) {
        return true;
    }
    store_entries.insert(0, entry);
    store_entries.truncate(MAX_ENTRIES);
    let snapshot = store_entries.clone();
    drop(store_entries);
    let _ = save(&Store {
        enabled: true,
        entries: snapshot,
    });
    let _ = app_icon(&source);
    true
}

/// Write text to the clipboard as `CF_UNICODETEXT`. The buffer is allocated
/// moveable and handed to the clipboard, which owns it after a successful
/// `SetClipboardData`.
pub fn set_text(text: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;

    // SAFETY: the allocation is moveable memory of exactly `bytes`; on success
    // the clipboard takes ownership, on failure we free it here.
    unsafe {
        let mem = match GlobalAlloc(GMEM_MOVEABLE, bytes) {
            Ok(m) => m,
            Err(_) => return false,
        };
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalUnlock(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(mem);

        if OpenClipboard(None).is_err() {
            // Ownership never transferred, so free it ourselves.
            let _ = GlobalFree(Some(mem));
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        ok
    }
}

/// Seconds since the Unix epoch, from `GetSystemTimeAsFileTime`. The clipboard
/// service only needs it for ordering, so a coarse clock is fine.
fn unix_now() -> u64 {
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    // FILETIME is 100 ns ticks since 1601; the Unix epoch is 369 years earlier.
    let ticks = (ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64;
    ticks / 10_000_000
}

/// Full path of the executable owning the foreground window, or empty when
/// Windows will not say (no foreground window, access denied, protected
/// process). Called off the UI thread on each clipboard change.
pub fn foreground_source() -> String {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return String::new();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok || len == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

/// Executable paths whose app icon has already been resolved. The value is
/// the interned image handle (0 = the file had no icon); keeping failures
/// cached stops every repaint from re-querying a path that will never resolve.
fn icon_cache() -> &'static Mutex<std::collections::HashMap<String, u64>> {
    static CACHE: std::sync::OnceLock<Mutex<std::collections::HashMap<String, u64>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Paths with an icon extraction already in flight on a worker thread.
fn icon_loading() -> &'static Mutex<std::collections::HashSet<String>> {
    static LOADING: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    LOADING.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Interned handle of the app icon for `source`. The first call starts a
/// short-lived worker to extract the executable's icon and returns `None`;
/// once it finishes the handle is cached and the overlay is woken to repaint.
/// UI paint code must never touch icon extraction or WIC directly.
pub fn app_icon(source: &str) -> Option<u64> {
    if source.is_empty() {
        return None;
    }
    if let Ok(cache) = icon_cache().lock() {
        if let Some(&handle) = cache.get(source) {
            return (handle != 0).then_some(handle);
        }
    }
    {
        let Ok(mut loading) = icon_loading().lock() else {
            return None;
        };
        if !loading.insert(source.to_string()) {
            return None;
        }
    }
    let owned = source.to_string();
    let spawned = std::thread::Builder::new()
        .name("arc-app-icon".to_string())
        .spawn(move || {
            let handle = crate::platform::appicon::png_bytes(&owned)
                .map(|png| crate::core::imagedb::intern(&png).0)
                .unwrap_or(0);
            if let Ok(mut cache) = icon_cache().lock() {
                cache.insert(owned.clone(), handle);
            }
            if let Ok(mut loading) = icon_loading().lock() {
                loading.remove(&owned);
            }
            crate::platform::window::wake();
        });
    if spawned.is_err() {
        if let Ok(mut loading) = icon_loading().lock() {
            loading.remove(source);
        }
    }
    None
}

/// Friendly program name for `source`'s executable, for the preview header.
/// Known apps get their real marketing name; everything else gets its file
/// stem with spaces inserted before interior capitals ("Code" stays "Code",
/// "WindowsTerminal" becomes "Windows Terminal").
pub fn source_label(source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let file = source.rsplit(['\\', '/']).next().unwrap_or(source);
    let stem = if file.len() > 4 && file[file.len() - 4..].eq_ignore_ascii_case(".exe") {
        &file[..file.len() - 4]
    } else {
        file
    };
    let known = match stem.to_ascii_lowercase().as_str() {
        "chrome" => Some("Google Chrome"),
        "msedge" => Some("Microsoft Edge"),
        "firefox" => Some("Firefox"),
        "brave" => Some("Brave"),
        "opera" => Some("Opera"),
        "code" => Some("Visual Studio Code"),
        "cursor" => Some("Cursor"),
        "explorer" => Some("File Explorer"),
        "notepad" => Some("Notepad"),
        "windowsterminal" => Some("Windows Terminal"),
        "powershell" | "pwsh" => Some("PowerShell"),
        "cmd" => Some("Command Prompt"),
        "telegram" => Some("Telegram"),
        "discord" => Some("Discord"),
        "whatsapp" => Some("WhatsApp"),
        "slack" => Some("Slack"),
        "spotify" => Some("Spotify"),
        "steam" => Some("Steam"),
        "obs64" => Some("OBS Studio"),
        "winword" => Some("Microsoft Word"),
        "excel" => Some("Microsoft Excel"),
        "powerpnt" => Some("Microsoft PowerPoint"),
        "acrobat" | "acrord32" => Some("Adobe Acrobat"),
        "photoshop" => Some("Adobe Photoshop"),
        "figma" => Some("Figma"),
        _ => None,
    };
    if let Some(name) = known {
        return name.to_string();
    }
    let mut out = String::new();
    for (i, c) in stem.chars().enumerate() {
        if i > 0 && c.is_uppercase() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn load() -> Store {
    super::settings::load().into()
}

/// `Store` → settings table. Round-trips through `Store::from`, so a restart
/// sees the same consent and history.
fn to_table(store: &Store) -> toml::Table {
    let mut t = super::settings::load();
    super::settings::set_bool(&mut t, "clip_enabled", store.enabled);
    let list = store
        .entries
        .iter()
        .map(|e| {
            let mut row = toml::Table::new();
            row.insert("text".into(), toml::Value::String(e.text.clone()));
            row.insert("at".into(), toml::Value::Integer(e.at as i64));
            row.insert("kind".into(), toml::Value::String(e.kind.to_string()));
            if !e.source.is_empty() {
                row.insert("source".into(), toml::Value::String(e.source.clone()));
            }
            toml::Value::Table(row)
        })
        .collect();
    t.insert("entries".into(), toml::Value::Array(list));
    t
}

fn save(store: &Store) -> std::io::Result<()> {
    super::settings::save(&to_table(store));
    Ok(())
}

/// Copy a frame the way every Windows app expects an image: a `CF_DIB`
/// payload — a `BITMAPINFOHEADER` (40 bytes), four zero `RGBQUAD` palette
/// entries for BI_RGB, then the pixels top-down in the bytes
/// `camera::frame_body` already produces (B, G, R, A; blitters read
/// B, G, R and ignore the fourth). The same shape a screenshot lands in,
/// so it pastes into documents and chats like one.
pub fn set_bgra(width: usize, height: usize, bgra: &[u8]) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    if width == 0
        || height == 0
        || width > u32::MAX as usize
        || height > u32::MAX as usize
        || bgra.len() != width.saturating_mul(height).saturating_mul(4)
    {
        return false;
    }
    let payload = dib_payload(width, height, bgra);
    if payload.len() > u32::MAX as usize {
        return false;
    }

    // The same moveable-buffer dance as `set_text`: on success the
    // clipboard owns the memory, on any failure we free it here.
    unsafe {
        let mem = match GlobalAlloc(GMEM_MOVEABLE, payload.len()) {
            Ok(m) => m,
            Err(_) => return false,
        };
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalUnlock(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(payload.as_ptr(), ptr as *mut u8, payload.len());
        let _ = GlobalUnlock(mem);

        if OpenClipboard(None).is_err() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_DIB, Some(HANDLE(mem.0))).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
        ok
    }
}

/// The `CF_DIB` bytes for one frame: header, BI_RGB palette, pixels.
fn dib_payload(width: usize, height: usize, bgra: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(56 + bgra.len());
    payload.extend_from_slice(&40u32.to_le_bytes()); // header size
    payload.extend_from_slice(&(width as u32).to_le_bytes()); // width
    payload.extend_from_slice(&(height as u32).to_le_bytes()); // height, top-down
    payload.extend_from_slice(&1u16.to_le_bytes()); // planes
    payload.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    payload.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB, no compression
    payload.extend_from_slice(&(bgra.len() as u32).to_le_bytes()); // image size
    payload.extend_from_slice(&0u32.to_le_bytes()); // x pixels per metre
    payload.extend_from_slice(&0u32.to_le_bytes()); // y pixels per metre
    payload.extend_from_slice(&0u32.to_le_bytes()); // palette colours used
    payload.extend_from_slice(&0u32.to_le_bytes()); // important colours
    payload.extend_from_slice(&[0u8; 16]); // four RGBQUADs, all zero
    payload.extend_from_slice(bgra);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> Entry {
        Entry {
            text: text.to_string(),
            at: 0,
            kind: kind_of(text),
            source: String::new(),
        }
    }

    #[test]
    fn a_preview_collapses_whitespace_and_cuts_silently() {
        let p = entry("hello\n\n  world   again").preview(20);
        assert_eq!(p, "hello world again");
        let long = entry(&"x".repeat(50)).preview(10);
        assert_eq!(long.chars().count(), 10);
        assert!(!long.contains('…'), "no ellipsis ever");
    }

    #[test]
    fn source_label_prefers_real_app_names_and_splits_generic_stems() {
        assert_eq!(source_label("C:\\Apps\\Telegram.exe"), "Telegram");
        assert_eq!(source_label("C:\\x\\code.EXE"), "Visual Studio Code");
        assert_eq!(source_label("C:\\x\\MyCoolTool.exe"), "My Cool Tool");
        assert_eq!(source_label("C:\\x\\Code.exe"), "Visual Studio Code");
        assert_eq!(source_label(""), "");
    }

    #[test]
    fn a_short_preview_is_returned_verbatim() {
        assert_eq!(entry("arc").preview(20), "arc");
    }

    #[test]
    fn kind_hints_at_a_digit_a_letter_or_something_else() {
        assert_eq!(kind_of("42 things"), '0');
        assert_eq!(kind_of("hello"), 'A');
        assert_eq!(kind_of("#tag"), '.');
    }

    #[test]
    fn the_history_is_capped_at_max_entries() {
        let mut e: Vec<Entry> = (0..MAX_ENTRIES + 10)
            .map(|i| entry(&i.to_string()))
            .collect();
        e.truncate(MAX_ENTRIES);
        assert_eq!(e.len(), MAX_ENTRIES);
        assert_eq!(e[0].text, "0");
    }

    #[test]
    fn history_and_consent_survive_a_reload_from_the_settings_file() {
        let store = Store {
            enabled: true,
            entries: vec![
                Entry {
                    at: 7,
                    ..entry("newest")
                },
                Entry {
                    at: 3,
                    ..entry("older")
                },
            ],
        };
        let reloaded = Store::from(to_table(&store));
        assert!(reloaded.enabled);
        let texts: Vec<&str> = reloaded.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["newest", "older"]);
        assert_eq!(reloaded.entries[0].at, 7);
        assert_eq!(reloaded.entries[1].at, 3);

        let with_source = Store {
            enabled: true,
            entries: vec![Entry {
                at: 9,
                source: "C:\\Apps\\Telegram.exe".into(),
                ..entry("attributed")
            }],
        };
        let back = Store::from(to_table(&with_source));
        assert_eq!(back.entries[0].source, "C:\\Apps\\Telegram.exe");
        assert_eq!(back.entries[0].text, "attributed");

        let off = Store::from(to_table(&Store {
            enabled: false,
            entries: Vec::new(),
        }));
        assert!(!off.enabled && off.entries.is_empty());
    }

    #[test]
    fn a_wake_cuts_the_sleep_short_and_a_quiet_wait_returns_at_the_deadline() {
        let wake: Arc<(Mutex<u32>, Condvar)> = Arc::default();
        let w = wake.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let (lock, cv) = &*w;
            let mut gen = lock.lock().unwrap();
            *gen += 1;
            cv.notify_all();
        });
        let t0 = Instant::now();
        let gen = wait_until_woken(&wake, 0, t0 + Duration::from_secs(2));
        assert_eq!(gen, 1);
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "wake must not wait for the deadline"
        );

        let t0 = Instant::now();
        let gen = wait_until_woken(&wake, 1, t0 + Duration::from_millis(30));
        assert_eq!(gen, 1);
        assert!(t0.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn consent_defaults_to_off_so_a_fresh_install_records_nothing() {
        // `Store::default` is what a missing file parses to.
        assert!(!Store::default().enabled);
        assert!(Store::default().entries.is_empty());
    }

    #[test]
    fn dib_payload_is_header_palette_and_pixels_in_order() {
        let pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        let p = super::dib_payload(2, 1, &pixels);
        // 40-byte BITMAPINFOHEADER (its size field is part of the 40), then
        // the 16-byte palette, then the pixels.
        assert_eq!(p.len(), 64);
        assert_eq!(&p[0..4], &40u32.to_le_bytes(), "BITMAPINFOHEADER size");
        assert_eq!(&p[4..8], &2u32.to_le_bytes(), "width");
        assert_eq!(&p[8..12], &1u32.to_le_bytes(), "height, top-down");
        assert_eq!(&p[12..14], &1u16.to_le_bytes(), "one plane");
        assert_eq!(&p[14..16], &32u16.to_le_bytes(), "32 bpp");
        assert_eq!(&p[16..20], &[0, 0, 0, 0], "BI_RGB, no compression");
        assert_eq!(&p[20..24], &8u32.to_le_bytes(), "image size");
        assert_eq!(&p[40..56], &[0u8; 16], "four zero palette entries");
        assert_eq!(&p[56..64], &pixels, "pixels follow untouched");
    }

    #[test]
    fn a_frame_whose_length_disagrees_with_its_size_is_refused() {
        assert!(!super::set_bgra(2, 1, &[0u8; 7]));
        assert!(!super::set_bgra(0, 0, &[]));
        assert!(!super::set_bgra(usize::MAX, 1, &[]));
    }

    #[test]
    fn an_image_copy_is_named_by_its_size() {
        // The copied HUD falls back to this label when consent is off, so it
        // must never come back empty.
        assert_eq!(image_label_for(640, 360), "Image 640 × 360");
        assert_eq!(image_label_for(0, 0), "Image copied");
    }

    #[test]
    fn dib_to_frame_reads_bottom_up_bgra_and_top_down_24bit() {
        let mut d = vec![0u8; 40 + 16];
        d[0..4].copy_from_slice(&40u32.to_le_bytes());
        d[4..8].copy_from_slice(&2i32.to_le_bytes());
        d[8..12].copy_from_slice(&2i32.to_le_bytes());
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&32u16.to_le_bytes());
        // bottom-up rows: bottom (red, green), top (blue, white)
        d[40..48].copy_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0]);
        d[48..56].copy_from_slice(&[255, 0, 0, 0, 255, 255, 255, 0]);
        let f = super::dib_to_frame(&d).expect("32-bit DIB decodes");
        assert_eq!((f.w, f.h), (2, 2));
        assert_eq!(&f.bgra[0..4], &[255, 0, 0, 255]);
        assert_eq!(&f.bgra[8..12], &[0, 0, 255, 255]);

        // top-down 24-bit 2x1, stride padded from 6 to 8 bytes
        let mut d = vec![0u8; 40 + 8];
        d[0..4].copy_from_slice(&40u32.to_le_bytes());
        d[4..8].copy_from_slice(&2i32.to_le_bytes());
        d[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&24u16.to_le_bytes());
        d[40..46].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let f = super::dib_to_frame(&d).expect("24-bit DIB decodes");
        assert_eq!((f.w, f.h), (2, 1));
        assert_eq!(&f.bgra[0..4], &[1, 2, 3, 255]);
        assert_eq!(&f.bgra[4..8], &[4, 5, 6, 255]);
    }

    #[test]
    fn dib_to_frame_reads_bitfields_masks_after_a_40_byte_header() {
        // The shape GDI+/.NET places on the clipboard: 32 bpp, BI_BITFIELDS,
        // RGB masks packed between the 40-byte header and the pixels.
        let mut d = vec![0u8; 40 + 12 + 8];
        d[0..4].copy_from_slice(&40u32.to_le_bytes());
        d[4..8].copy_from_slice(&2i32.to_le_bytes());
        d[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&32u16.to_le_bytes());
        d[16..20].copy_from_slice(&3u32.to_le_bytes());
        d[40..44].copy_from_slice(&0x00ff_0000u32.to_le_bytes());
        d[44..48].copy_from_slice(&0x0000_ff00u32.to_le_bytes());
        d[48..52].copy_from_slice(&0x0000_00ffu32.to_le_bytes());
        d[52..60].copy_from_slice(&[0x50, 0x8c, 0x14, 0xff, 0x00, 0x00, 0xff, 0x00]);
        let f = super::dib_to_frame(&d).expect("BI_BITFIELDS DIB decodes");
        assert_eq!((f.w, f.h), (2, 1));
        assert_eq!(&f.bgra[0..4], &[0x50, 0x8c, 0x14, 255]);
        assert_eq!(&f.bgra[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn saved_image_previews_are_interned_and_removed() {
        let at = 9_876_543_210u64;
        let frame = crate::services::tools::capture::Frame {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
            bgra: vec![200; 4 * 2 * 4],
        };
        let jpeg = frame.encode_jpeg(640, 88).expect("frame encodes");
        assert!(super::save_preview(at, &jpeg));
        let handle = super::preview_handle(at).expect("preview is readable");
        assert!(crate::core::imagedb::bytes(crate::core::scene::ImageHandle(handle)).is_some());
        super::delete_preview(at);
        assert!(super::preview_handle(at).is_none());
    }
}
