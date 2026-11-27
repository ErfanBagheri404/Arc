//! Shelf: pinned file shortcuts, dropped onto the island and persisted.
//!
//! A shelf item is a path. Pinning one persists its path in the shared
//! settings store; double-click opens it with `ShellExecuteW`. There is no
//! copy of the file and no reference to a window — the path is the whole
//! item, so a file the user moves breaks the pin, and that is the honest
//! behaviour for a shortcut.
//!
//! CUT: `IDropTarget` / OLE drag-drop. `WM_DROPFILES` from `DragAcceptFiles`
//! delivers the same paths with zero COM interfaces and no vtable boilerplate.
//! The trade is that it is legacy: no drag-out (an app cannot accept its own
//! drags either way here) and no rich formats. Neither is on the Phase 6
//! done-check, so the smaller code wins.
//!
//! CUT: `SHGetFileInfo` thumbnails for non-image files. Getting an icon out
//! of one means an HICON → PNG encode path that nothing else in Arc needs;
//! WIC already decodes image *bytes*, so images thumb from their own file and
//! everything else gets a glyph. Add the icon path when a pinned folder or
//! document needs to be recognizable at a glance.

use std::path::Path;

use crate::core::scene::ImageHandle;
use crate::services::settings;

/// Extensions WIC can decode. Anything else draws a glyph instead of a
/// thumbnail, which is the whole point of not calling `SHGetFileInfo`.
const IMAGE_EXT: [&str; 8] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff"];

/// One pinned item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: String,
    /// Image handle for the thumbnail, or [`ImageHandle::default`] when the
    /// file is not an image WIC can read.
    pub thumb: ImageHandle,
    /// The picture's width ÷ height, read from the file header, so the tile
    /// can draw it at its own ratio instead of stretching it into a square.
    /// 1.0 when the header is a format [`image_aspect`] does not read.
    pub aspect: f32,
}

impl Item {
    /// The file's own name, for the label under a thumbnail.
    pub fn label(&self) -> String {
        Path::new(&self.path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| self.path.clone())
    }

    /// True when the pinned file is still where it was.
    pub fn exists(&self) -> bool {
        Path::new(&self.path).exists()
    }
}

/// Does this path look like something WIC can decode?
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let lower = e.to_ascii_lowercase();
            IMAGE_EXT.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// Build one item: intern the file's bytes for a thumbnail when it is an
/// image, otherwise leave the handle null and draw a glyph.
pub fn item_for(path: &Path) -> Item {
    let bytes = if is_image(path) {
        std::fs::read(path).ok()
    } else {
        None
    };
    let thumb = bytes
        .as_deref()
        .map(crate::core::imagedb::intern)
        .unwrap_or_default();
    Item {
        path: path.to_string_lossy().to_string(),
        thumb,
        aspect: bytes.as_deref().map(image_aspect).unwrap_or(1.0),
    }
}

/// Width ÷ height from an image header. Reads BMP — which is what Arc's own
/// camera shots are — plus PNG, GIF and JPEG, the formats a dropped file is
/// likely to be. Anything else (WebP, TIFF, AVIF) draws square; add a branch
/// when a real shelf tile looks wrong.
fn image_aspect(b: &[u8]) -> f32 {
    fn ratio(w: u32, h: u32) -> f32 {
        if w == 0 || h == 0 {
            1.0
        } else {
            w as f32 / h as f32
        }
    }
    match b {
        // 'BM', then width/height as i32 at 18 and 22; height is signed.
        [b'B', b'M', ..] if b.len() >= 26 => {
            let w = i32::from_le_bytes([b[18], b[19], b[20], b[21]]);
            let h = i32::from_le_bytes([b[22], b[23], b[24], b[25]]);
            ratio(w.max(0) as u32, h.unsigned_abs())
        }
        // 8-byte PNG signature, then the IHDR chunk's width/height, big-endian.
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] if b.len() >= 24 => {
            let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            ratio(w, h)
        }
        // GIF's logical screen descriptor, little-endian.
        [b'G', b'I', b'F', b'8', _, ..] if b.len() >= 10 => ratio(
            u16::from_le_bytes([b[6], b[7]]) as u32,
            u16::from_le_bytes([b[8], b[9]]) as u32,
        ),
        // JPEG: walk the marker chain to a start-of-frame, which carries the
        // size; the scan data before it is all variable-length segments.
        [0xFF, 0xD8, ..] => {
            let mut i = 2;
            while i + 9 <= b.len() {
                if b[i] != 0xFF {
                    i += 1;
                    continue;
                }
                let marker = b[i + 1];
                if marker == 0xFF || marker == 0x00 {
                    i += 1;
                    continue;
                }
                if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                    let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                    return ratio(w, h);
                }
                let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
                if len < 2 {
                    break;
                }
                i += 2 + len;
            }
            1.0
        }
        _ => 1.0,
    }
}

/// Open a path with the user's default handler. Best effort: an exe missing
/// its App Paths hit fails quietly here instead of raising the OS error
/// dialog, which blocked the app thread until Windows killed the hang.
pub fn open(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    // `start` cannot tell us it missed, so the check has to happen here.
    if !path.exists() {
        log::warn!("shelf: no such file: {}", path.display());
        return false;
    }
    // ShellExecuteW wants null-terminated wide strings.
    let target: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    shell_open(&target)
}

/// Open a URI with the OS handler (`ms-settings:bluetooth`, the network
/// page): same one call and same NO-UI failure mode as [`open`]. The
/// OS's own settings UI is the right surface for a radio toggle Arc should
/// not own — the WinRT `Radio` API would be a whole second API for one
/// switch, and Windows already handles the pairing/permission cases.
pub fn open_uri(uri: &str) -> bool {
    let target: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
    shell_open(&target)
}

/// The single launch call for every "open" in Arc, and it deliberately does
/// not use ShellExecuteExW: Arc runs with Windhawk's engine injected, the shell
/// call pulls that whole hook chain into this thread, and a fault in it
/// fail-fasts the overlay mid-command. An `.exe` goes to CreateProcess;
/// everything else — shortcuts, `https:`, `ms-screenclip:` — is resolved by
/// `start` inside cmd.exe, which nothing hooks. Neither path raises a modal
/// error dialog on our thread, so a miss just logs and returns false.
fn shell_open(target: &[u16]) -> bool {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let name = String::from_utf16_lossy(&target[..target.len().saturating_sub(1)]);
    // Every launch goes through `start`, `.exe` included: CreateProcess with
    // DETACHED_PROCESS leaves packaged apps (Notepad) running windowless, so the
    // command "worked" and the window never appeared. `start` creates the
    // window and hands it the foreground, which is also what typing needs.
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "start", "", &name]);
        c
    };
    let ok = cmd
        // CREATE_NO_WINDOW alone: DETACHED_PROCESS also detaches the child from
        // the desktop's shell handoff, and `start` then silently launches nothing
        // for packaged apps (Notepad).
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok();
    if !ok {
        log::warn!("shelf: open failed: {name}");
    }
    ok
}

/// The pinned shelf, loaded from settings and persisted on every change.
pub struct Shelf {
    items: Vec<Item>,
}

impl Shelf {
    pub fn load() -> Self {
        let subs = settings::load();
        let items = subs
            .get("shelf")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(|p| item_for(Path::new(p)))
                    .collect()
            })
            .unwrap_or_default();
        Self { items }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Pin a path. Duplicate paths are ignored so a repeated drop of the same
    /// file cannot grow the shelf.
    pub fn pin(&mut self, path: &Path) -> bool {
        let s = path.to_string_lossy().to_string();
        if self.items.iter().any(|i| i.path == s) {
            return false;
        }
        self.items.push(item_for(path));
        self.save();
        true
    }

    /// Unpin by path.
    pub fn unpin(&mut self, path: &str) {
        self.items.retain(|i| i.path != path);
        self.save();
    }

    fn save(&self) {
        let paths: Vec<&str> = self.items.iter().map(|i| i.path.as_str()).collect();
        // Read-modify-write: the same file holds the clipboard history and the
        // calendar subscription list, so the load/save pair is load-then-save
        // rather than a whole-file constructor.
        let mut t = settings::load();
        t.insert(
            "shelf".into(),
            toml::Value::Array(paths.into_iter().map(|p| p.into()).collect()),
        );
        settings::save(&t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_extensions_are_recognised_case_insensitively() {
        assert!(is_image(Path::new("a/b.PNG")));
        assert!(is_image(Path::new("x.jpeg")));
        assert!(!is_image(Path::new("notes.txt")));
        assert!(!is_image(Path::new("noext")));
    }

    #[test]
    fn label_is_the_file_name_only() {
        let it = Item {
            path: r"C:\Users\x\Downloads\report.pdf".into(),
            thumb: ImageHandle::default(),
            aspect: 1.0,
        };
        assert_eq!(it.label(), "report.pdf");
    }

    #[test]
    fn a_missing_file_reports_gone() {
        let it = Item {
            path: r"Q:\definitely\not\here.zzz".into(),
            thumb: ImageHandle::default(),
            aspect: 1.0,
        };
        assert!(!it.exists());
    }

    #[test]
    fn a_picture_reports_the_ratio_its_header_declares() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes()); // IHDR chunk length
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1600u32.to_be_bytes());
        png.extend_from_slice(&900u32.to_be_bytes());
        assert!((image_aspect(&png) - 1600.0 / 900.0).abs() < 0.001);

        // Arc's own camera shots are 24-bit BMP, stored bottom-up (negative
        // height), so the height must be read as signed.
        let mut bmp = vec![0u8; 54];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&800i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-600i32).to_le_bytes());
        assert!((image_aspect(&bmp) - 800.0 / 600.0).abs() < 0.001);

        // Not an image, or a format with no branch: square, not a panic.
        assert_eq!(image_aspect(b"hello"), 1.0);
        assert_eq!(image_aspect(&[]), 1.0);
    }

    #[test]
    fn non_image_items_get_no_thumbnail() {
        let it = item_for(Path::new(r"Q:\nope.txt"));
        assert_eq!(it.thumb, ImageHandle::default());
    }

    #[test]
    fn opening_a_missing_file_fails_rather_than_panics() {
        assert!(!open(Path::new(r"Q:\no\such\file.zzz")));
    }
}
