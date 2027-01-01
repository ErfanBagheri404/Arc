//! Lens search: drag over anything on screen and search it with Google Lens
//! in the default browser.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::capture::Frame;
use super::result;
use super::snip::{self, Snip};
use crate::services::shelf;

const HINT: &str = "Drag over what you want to search  ·  Esc to cancel";
const UPLOAD_URL: &str = "https://lens.google.com/v3/upload";
const MAX_EDGE: u32 = 1600;
const QUALITY: u8 = 90;
const KEEP_PAGE: Duration = Duration::from_secs(60);
const PAGE_PREFIX: &str = "arc-lens-";

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn page(jpeg: &[u8], stamp: u128) -> String {
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="referrer" content="no-referrer"><title>Google Lens</title>
<style>html{{color-scheme:light dark}}body{{margin:0;height:100vh;display:grid;place-items:center;font:15px "Segoe UI",system-ui,sans-serif;opacity:.7}}</style>
</head><body><p>Opening Google Lens&hellip;</p>
<form id="f" method="POST" enctype="multipart/form-data" action="{UPLOAD_URL}?ep=ccm&amp;s=&amp;st={stamp}">
<input type="file" name="encoded_image" id="i" hidden></form>
<script>
const b = atob("{data}");
const u = new Uint8Array(b.length);
for (let k = 0; k < b.length; k++) u[k] = b.charCodeAt(k);
const t = new DataTransfer();
t.items.add(new File([u], "image.jpg", {{ type: "image/jpeg" }}));
document.getElementById("i").files = t.files;
document.getElementById("f").submit();
</script></body></html>
"#,
        data = base64(jpeg),
    )
}

fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > KEEP_PAGE));
        if name.to_string_lossy().starts_with(PAGE_PREFIX) && old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn search(frame: &Frame) -> Result<PathBuf, String> {
    let jpeg = frame
        .encode_jpeg(MAX_EDGE, QUALITY)
        .ok_or("Could not encode the selection.")?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let dir = std::env::temp_dir();
    sweep(&dir);
    let path = dir.join(format!("{PAGE_PREFIX}{stamp}.html"));
    std::fs::write(&path, page(&jpeg, stamp)).map_err(|e| format!("Writing Lens page: {e}"))?;
    if !shelf::open(&path) {
        let _ = std::fs::remove_file(&path);
        return Err("Could not open the default browser.".into());
    }
    let cleanup = path.clone();
    let _ = std::thread::Builder::new()
        .name("arc-lens-cleanup".into())
        .spawn(move || {
            std::thread::sleep(KEEP_PAGE);
            let _ = std::fs::remove_file(cleanup);
        });
    Ok(path)
}

/// Drag over a region and hand it to Google Lens in the browser.
pub fn run() {
    let Some(Snip { frame, .. }) = snip::snip(HINT) else {
        return;
    };
    if let Err(e) = search(&frame) {
        result::message("Lens search", &e);
    }
}
