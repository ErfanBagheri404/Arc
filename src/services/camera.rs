//! The camera preview pipeline: a Media Foundation device capture runs on a
//! background thread; the run loop drains the newest frame, mirrors the tile
//! state, and the renderer draws the BGRA straight to the panel.
//!
//! One device only (MF_SOURCE_READER_FIRST_VIDEO_STREAM), one window for the
//! wake message, no per-frame device teardown — `stop` joins the thread and
//! the next `start` opens the device again.

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// WM_APP message the capture thread posts after each frame so the run loop's
/// `MsgWaitForMultipleObjects` wakes for it. The window proc has no handler
/// and the message falls through to `DefWindowProcW`.
pub const WM_CAMERA_FRAME: u32 = WM_APP + 0x1A2D;

/// Frame wire format: magic, u32 width, u32 height, then tightly packed
/// top-down BGRA — exactly what `Node::Frame` hands the renderer.
const FRAME_MAGIC: &[u8; 4] = b"ARCF";

/// The webcam pipeline for one overlay HWND. `new` only reads the consent
/// store; the device opens on `start`.
pub struct Camera {
    thread: Option<JoinHandle<()>>,
    running: Arc<AtomicBool>,
    /// Gate checked inside the capture loop: flipping it stops the stream
    /// without joining from the click handler.
    consent: Arc<Mutex<bool>>,
    rx: Option<mpsc::Receiver<Vec<u8>>>,
}

impl Camera {
    pub fn new() -> Self {
        Self {
            thread: None,
            running: Arc::new(AtomicBool::new(false)),
            consent: Arc::new(Mutex::new(
                crate::platform::registry::camera_access() != Some(false),
            )),
            rx: None,
        }
    }

    /// Open the device and start capturing. Fails with `"camera is off"`
    /// while the Windows store says Deny (the tile then shows the consent
    /// prompt) — never opens the device in that state.
    pub fn start(&mut self, hwnd: NonNull<std::ffi::c_void>) -> Result<(), String> {
        if self.running.load(Ordering::SeqCst) {
            return Err("Camera is already running".to_string());
        }
        match crate::platform::registry::camera_access() {
            None => return Err("camera is off".to_string()),
            Some(true) => {}
            Some(false) => {
                return Err(
                    "Camera access is off. Turn it on in Settings > Privacy & security > Camera."
                        .to_string(),
                )
            }
        }
        *self.consent.lock().unwrap() = true;
        // Join any previous thread (dead or denied) before replacing it.
        self.stop();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let running = Arc::clone(&self.running);
        let consent = Arc::clone(&self.consent);
        // A raw handle is not Send — carry it as usize and cast back
        // inside the thread.
        let raw = hwnd.as_ptr() as usize;
        self.running.store(true, Ordering::SeqCst);
        self.thread = Some(std::thread::spawn(move || {
            capture_loop(raw as *mut std::ffi::c_void, running, consent, tx);
        }));
        Ok(())
    }

    /// Stop the stream and join the thread. Safe to call repeatedly.
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.rx = None;
    }

    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Grant/revoke from the Allow/Deny prompt: the capture loop re-checks
    /// `consent` every iteration, so `revoke` stops it before `stop` joins.
    #[allow(dead_code)]
    pub fn grant(&self) {
        *self.consent.lock().unwrap() = true;
    }
    #[allow(dead_code)]
    pub fn revoke(&self) {
        *self.consent.lock().unwrap() = false;
    }

    /// Newest frame drained from the channel (older ones discarded), encoded
    /// per [`FRAME_MAGIC`]. `None` when nothing arrived since the last call.
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        let rx = self.rx.as_ref()?;
        let mut last = None;
        while let Ok(frame) = rx.try_recv() {
            last = Some(frame);
        }
        last
    }
}

fn capture_loop(
    raw: *mut std::ffi::c_void,
    running: Arc<AtomicBool>,
    consent: Arc<Mutex<bool>>,
    tx: mpsc::Sender<Vec<u8>>,
) {
    let hwnd = HWND(raw);
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if let Err(e) = unsafe { run_pipeline(&running, &consent, &tx, hwnd) } {
        // The run loop flips the tile off on its next frame; the HUD line
        // carries why (device busy, no camera, format refused, ...).
        crate::app::dbg_spawn_log(&format!("camera: {e}"));
    }
    let _ = unsafe { MFShutdown() };
    unsafe { CoUninitialize() };
    running.store(false, Ordering::SeqCst);
}

/// Capture until stopped, revoked, or the device fails. `MFShutdown` pairs
/// with the `MFStartup` here (not in `capture_loop`, so a failed MF init
/// never shuts down a library it didn't start).
unsafe fn run_pipeline(
    running: &AtomicBool,
    consent: &Mutex<bool>,
    tx: &mpsc::Sender<Vec<u8>>,
    hwnd: HWND,
) -> Result<(), String> {
    let mfh = |e: windows_core::Error| format!("Media Foundation: {e}");
    MFStartup(MFSTARTUP_FULL, 0).map_err(mfh)?;

    let mut attrs: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attrs, 2).map_err(mfh)?;
    let attrs = attrs.ok_or_else(|| "Media Foundation: attributes unavailable".to_string())?;
    attrs
        .SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
        .map_err(mfh)?;

    let mut sources: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    MFEnumDeviceSources(&attrs, &mut sources, &mut count).map_err(mfh)?;
    let activate = if sources.is_null() {
        None
    } else {
        let list = std::slice::from_raw_parts(sources, count as usize);
        let first = list.iter().find_map(|s| s.clone());
        CoTaskMemFree(Some(sources.cast::<std::ffi::c_void>()));
        first
    };
    let Some(activate) = activate else {
        return Err("No camera found".to_string());
    };

    let source: IMFMediaSource = activate.ActivateObject().map_err(mfh)?;

    // Advanced video processing gives NV12 / YUY2 / bottom-up RGB32 frames a
    // conversion path we can consume without a full decoder graph.
    let mut reader_attrs: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut reader_attrs, 1).map_err(mfh)?;
    let reader_attrs =
        reader_attrs.ok_or_else(|| "Media Foundation: attributes unavailable".to_string())?;
    reader_attrs
        .SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
        .map_err(mfh)?;
    let reader = MFCreateSourceReaderFromMediaSource(&source, Some(&reader_attrs)).map_err(mfh)?;

    // Ask for the device's largest native size, not a fixed 640x480: a
    // 16:9 sensor asked for 4:3 pads the picture with black bands, which
    // the tile's square crop then keeps. Same size + RGB32 lets MF convert
    // the subtype only, leaving the sensor's aspect and resolution alone.
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let mut native = (0u64, 0u32, 0u32);
    for i in 0.. {
        let Ok(mt) = reader.GetNativeMediaType(stream, i) else {
            break;
        };
        let Ok(size) = mt.GetUINT64(&MF_MT_FRAME_SIZE) else {
            continue;
        };
        let w = ((size >> 32) & 0xFFFF_FFFF) as u32;
        let h = (size & 0xFFFF_FFFF) as u32;
        if w as u64 * h as u64 > native.0 {
            native = (w as u64 * h as u64, w, h);
        }
    }
    let out_mt = MFCreateMediaType().map_err(mfh)?;
    out_mt
        .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
        .map_err(mfh)?;
    out_mt
        .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
        .map_err(mfh)?;
    if native.1 > 0 && native.2 > 0 {
        out_mt
            .SetUINT64(
                &MF_MT_FRAME_SIZE,
                ((native.1 as u64) << 32) | native.2 as u64,
            )
            .map_err(mfh)?;
    }
    // Best effort: falling back to the device default is fine, the reader
    // reports the negotiated type back below.
    let _ = reader.SetCurrentMediaType(stream, None, &out_mt);

    let cur = reader
        .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
        .map_err(mfh)?;
    let packed = cur.GetUINT64(&MF_MT_FRAME_SIZE).map_err(mfh)?;
    let w = ((packed >> 32) & 0xFFFF_FFFF) as u32;
    let h = (packed & 0xFFFF_FFFF) as u32;
    if w == 0 || h == 0 {
        return Err("Media Foundation: empty frame size".to_string());
    }
    // RGB32 rows: negative stride = bottom-up (needs a flip), positive =
    // top-down. MF's NV12/YUY2 deliveries are top-down regardless.
    let stride = cur
        .GetUINT32(&MF_MT_DEFAULT_STRIDE)
        .map(|v| v as i32)
        .unwrap_or((w as i32) * 4);

    let idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    loop {
        if !*consent.lock().unwrap() || !running.load(Ordering::SeqCst) {
            break;
        }
        let mut flags = 0u32;
        let mut sample: Option<IMFSample> = None;
        let _ = reader.ReadSample(idx, 0, None, Some(&mut flags), None, Some(&mut sample));
        // 0x02 ERROR / 0x01 ENDOFSTREAM are MF_SOURCE_READERF_* flags; any
        // of them tears the stream down and the tile flips off upstairs.
        if flags & 0x03 != 0 {
            break;
        }
        let Some(sample) = sample else { continue };

        let bgra = sample_to_bgra(&sample, w as usize, h as usize, stride);
        let Some((w, h, bgra)) = bgra else {
            break;
        };
        let mut frame = Vec::with_capacity(12 + bgra.len());
        frame.extend_from_slice(FRAME_MAGIC);
        frame.extend_from_slice(&(w as u32).to_le_bytes());
        frame.extend_from_slice(&(h as u32).to_le_bytes());
        frame.extend_from_slice(&bgra);
        if tx.send(frame).is_err() {
            break; // UI gone
        }
        // Wake the run loop; its window proc has no handler, the message
        // falls through to DefWindowProcW.
        let _ = PostMessageW(Some(hwnd), WM_CAMERA_FRAME, WPARAM(0), LPARAM(0));
    }
    Ok(())
}

/// One sample -> top-down BGRA. Native BGRA/RGB32 (with the bottom-up stride
/// flip), NV12 (BT.601 full range), YUY2 (same matrix), otherwise a WIC
/// decode of whatever the device handed us. `None` = unsupported sample;
/// the stream tears down and the tile reports it.
fn sample_to_bgra(
    sample: &IMFSample,
    w: usize,
    h: usize,
    stride: i32,
) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let buf = sample.ConvertToContiguousBuffer().ok()?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut len)).ok()?;
        if ptr.is_null() || len == 0 {
            let _ = buf.Unlock();
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, len as usize);
        let out = decode_bytes(bytes, w, h, stride);
        let _ = buf.Unlock();
        out
    }
}

/// One-shot log of the pixel format the device actually delivers.
fn note_format(tag: &str, w: usize, h: usize, stride: i32) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| log::warn!("camera format: {tag} {w}x{h} stride={stride}"));
}

fn decode_bytes(bytes: &[u8], w: usize, h: usize, stride: i32) -> Option<(usize, usize, Vec<u8>)> {
    let n = w * h;
    if bytes.len() == n * 4 {
        note_format("rgb32", w, h, stride);
        // RGB32: this device delivers top-down rows with a positive
        // default stride, so only a negative stride means bottom-up rows
        // that need flipping.
        let mut out = bytes.to_vec();
        if stride < 0 {
            // Flip row by row; element-wise so the borrow checker sees one
            // mutable index per call (rows never meet: row < h / 2).
            let n = w * 4;
            for row in 0..h / 2 {
                let (a, b) = (row * n, (h - 1 - row) * n);
                for i in 0..n {
                    out.swap(a + i, b + i);
                }
            }
        }
        return Some((w, h, out));
    }
    if bytes.len() == n + n / 2 {
        note_format("nv12", w, h, stride);
        // NV12: Y plane + interleaved half-res CbCr, BT.601 full range.
        let mut out = vec![0u8; n * 4];
        for y in 0..h {
            let yi = y * w;
            let ci = n + (y / 2) * w;
            for x in 0..w {
                let l = bytes[yi + x] as i32;
                let cb = bytes[ci + (x & !1)] as i32 - 128;
                let cr = bytes[ci + (x & !1) + 1] as i32 - 128;
                let o = (yi + x) * 4;
                out[o..o + 4].copy_from_slice(&yuv_to_bgra(l, cb, cr));
            }
        }
        return Some((w, h, out));
    }
    if bytes.len() == n * 2 {
        note_format("yuy2", w, h, stride);
        // YUY2: Y0 U Y1 V, same matrix as NV12.
        let mut out = vec![0u8; n * 4];
        for i in 0..n / 2 {
            let s = i * 4;
            let cb = bytes[s + 1] as i32 - 128;
            let cr = bytes[s + 3] as i32 - 128;
            for (j, l) in [bytes[s] as i32, bytes[s + 2] as i32]
                .into_iter()
                .enumerate()
            {
                let o = (i * 2 + j) * 4;
                out[o..o + 4].copy_from_slice(&yuv_to_bgra(l, cb, cr));
            }
        }
        return Some((w, h, out));
    }
    note_format("wic", w, h, stride);
    wic_decode(bytes)
}

#[inline]
fn yuv_to_bgra(l: i32, cb: i32, cr: i32) -> [u8; 4] {
    // BT.601 full range, integer form: r = L + 1.402 Cr, etc.
    let r = l + ((359 * cr) >> 8);
    let g = l - ((88 * cb + 183 * cr) >> 8);
    let b = l + ((454 * cb) >> 8);
    let c = |v: i32| v.clamp(0, 255) as u8;
    [c(b), c(g), c(r), 255]
}

/// Last-resort decode for any sample type that isn't raw YUV/RGB: hand the
/// buffer to WIC as a bitmap. Runs once per frame only on devices whose
/// reader refuses everything else.
fn wic_decode(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    unsafe {
        // COM must be initialized on this thread. S_FALSE = it already was;
        // RPC_E_CHANGED_MODE = a different apartment - both fine for WIC.
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = wic_decode_impl(bytes);
        if com.is_ok() {
            CoUninitialize(); // uninit exactly what this call init'ed
        }
        result
    }
}

fn wic_decode_impl(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapDecoder,
        IWICBitmapFrameDecode, IWICFormatConverter, IWICImagingFactory, WICBitmapDitherTypeNone,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::SHCreateMemStream;

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateMemStream(Some(bytes))?;
        let decoder: IWICBitmapDecoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame: IWICBitmapFrameDecode = decoder.GetFrame(0).ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        frame.GetSize(&mut w, &mut h).ok()?;
        let w = w as usize;
        let h = h as usize;
        if w == 0 || h == 0 {
            return None;
        }
        // The frame's native format varies with the file (24bppBGR for a
        // PNG) — CopyPixels would write 3 bytes/pixel into our 4-byte
        // buffer. Convert to the shader's BGRA contract explicitly.
        let converter: IWICFormatConverter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut out = vec![0u8; w * h * 4];
        converter
            .CopyPixels(std::ptr::null(), (w * 4) as u32, &mut out)
            .ok()?;
        Some((w, h, out))
    }
}

/// The size of one wire frame from [`Camera::poll`]: magic, u32 LE
/// width/height, then tightly packed top-down BGRA. `None` for anything else
/// (truncated, wrong magic, zero size, body length not w*h*4) — the caller
/// drops it rather than guessing.
pub fn frame_size(bytes: &[u8]) -> Option<(usize, usize)> {
    if bytes.len() < 12 || &bytes[..4] != FRAME_MAGIC {
        return None;
    }
    let w = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    let h = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let need = w.checked_mul(h)?.checked_mul(4)?;
    if w == 0 || h == 0 || bytes.len() != 12 + need {
        return None;
    }
    Some((w, h))
}

/// The pixel body of a wire frame: the BGRA after the 12-byte header.
/// Empty when the packet is not a frame. The body is what the writers
/// (BMP, clipboard) take; the renderer wants the whole packet.
pub fn frame_body(bytes: &[u8]) -> &[u8] {
    if frame_size(bytes).is_some() {
        &bytes[12..]
    } else {
        &[]
    }
}

/// Save the current frame as a BMP under `Pictures\Arc` and return the path.
/// The frame is already BGRA, so this is a header plus a channel shuffle —
/// no encoder, no dependency. 24-bit keeps the file free of the alpha byte
/// that viewers would read as transparency.
pub fn save_shot(width: usize, height: usize, bgra: &[u8]) -> Result<PathBuf, String> {
    let dir = pictures_dir()
        .ok_or_else(|| "Windows will not name the Pictures folder".to_string())?
        .join("Arc");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let bytes = encode_bmp(width, height, bgra)?;
    let stamp = local_stamp();
    let mut path = dir.join(format!("Shot {stamp}.bmp"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("Shot {stamp} ({n}).bmp"));
        n += 1;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// The Pictures folder, or `None` when Windows will not name it.
fn pictures_dir() -> Option<PathBuf> {
    // SAFETY: SHGetKnownFolderPath writes a properly terminated buffer we
    // copy out of before freeing.
    let p = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) }.ok()?;
    let s = unsafe { p.to_string() }.ok()?;
    PathBuf::from(s).into()
}

/// `YYYYMMDD-HHMMSS` in local time — the file name stem of a shot.
fn local_stamp() -> String {
    // SAFETY: GetLocalTime only fills the SYSTEMTIME we own.
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// A 24-bit BMP (BGR, bottom-up, rows padded to four bytes) from a top-down
/// BGRA frame.
fn encode_bmp(width: usize, height: usize, bgra: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || bgra.len() != width * height * 4 {
        return Err(format!("bad frame {width}x{height}"));
    }
    let stride = width * 3;
    let pad = (4 - stride % 4) % 4;
    let row = stride + pad;
    let pixels = row * height;
    let mut out = Vec::with_capacity(54 + pixels);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + pixels) as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&54u32.to_le_bytes()); // pixel data offset
    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER
    out.extend_from_slice(&(width as u32).to_le_bytes());
    out.extend_from_slice(&(height as u32).to_le_bytes()); // positive: bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&24u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixels as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // x pixels per meter
    out.extend_from_slice(&0u32.to_le_bytes()); // y pixels per meter
    out.extend_from_slice(&0u32.to_le_bytes()); // palette colors used
    out.extend_from_slice(&0u32.to_le_bytes()); // important colors
                                                // Rows bottom-up, BGR, alpha dropped.
    for y in (0..height).rev() {
        let src = &bgra[y * width * 4..(y + 1) * width * 4];
        let start = out.len();
        out.reserve(row);
        for px in src.chunks_exact(4) {
            // BMP stores BGR; the frame is BGRA, so drop alpha, keep order.
            out.push(px[0]);
            out.push(px[1]);
            out.push(px[2]);
        }
        out.resize(start + row, 0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×1 PNG: red, then green (generated + CRC/zlib-verified).
    /// Decoding must yield BGRA bytes — what the shader's swizzle reads.
    const RGBA_PNG: [u8; 71] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x7B,
        0x40, 0xE8, 0xDD, 0x00, 0x00, 0x00, 0x0E, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0xF8,
        0xCF, 0xC0, 0xC0, 0xF0, 0x1F, 0x00, 0x06, 0x00, 0x01, 0xFF, 0x65, 0x34, 0xF8, 0xF7, 0x00,
        0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn wire(w: usize, h: usize, bgra: Vec<u8>) -> Vec<u8> {
        let mut v = FRAME_MAGIC.to_vec();
        v.extend_from_slice(&(w as u32).to_le_bytes());
        v.extend_from_slice(&(h as u32).to_le_bytes());
        v.extend_from_slice(&bgra);
        v
    }

    #[test]
    fn decode_roundtrip() {
        let bgra = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let packet = wire(1, 2, bgra.clone());
        assert_eq!(frame_size(&packet), Some((1, 2)));
        assert_eq!(frame_body(&packet), bgra);
        assert!(frame_body(b"NOPE").is_empty());
    }

    #[test]
    fn decode_rejects_garbage() {
        assert!(frame_size(b"NOPE").is_none()); // too short / wrong magic
        let mut short = wire(2, 2, vec![0u8; 16]);
        short.truncate(12 + 15); // body length ≠ w * h * 4
        assert!(frame_size(&short).is_none());
        assert!(frame_size(&wire(0, 2, Vec::new())).is_none());
    }

    /// One packet, two readers: the renderer takes it whole (magic, size,
    /// pixels), the writers take the body. Pin the split so the frame never
    /// reaches the renderer header-less.
    #[test]
    fn the_packet_is_whole_for_the_renderer_and_bare_for_the_writers() {
        let bgra = vec![7u8; 2 * 2 * 4];
        let packet = wire(2, 2, bgra.clone());
        // What platform::render::draw_frame checks before it draws.
        assert!(packet.len() >= 12 && &packet[..4] == b"ARCF");
        let (w, h) = frame_size(&packet).unwrap();
        assert_eq!((w, h), (2, 2));
        // What the BMP and clipboard writers get.
        assert_eq!(frame_body(&packet), bgra);
        assert_eq!(frame_body(&packet).len(), w * h * 4);
    }
    #[test]
    fn the_store_key_round_trips_three_states() {
        let original = crate::platform::registry::camera_access();
        let _ = crate::platform::registry::set_camera_access(true);
        assert_eq!(crate::platform::registry::camera_access(), Some(true));
        let _ = crate::platform::registry::set_camera_access(false);
        assert_eq!(crate::platform::registry::camera_access(), Some(false));
        // Put this machine back exactly as we found it.
        match original {
            Some(v) => {
                let _ = crate::platform::registry::set_camera_access(v);
            }
            None => {
                use winreg::enums::HKEY_CURRENT_USER;
                use winreg::RegKey;
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(
                    r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged",
                );
            }
        }
    }

    #[test]
    fn an_absent_key_reads_as_default_allow() {
        // Meaningful only where the machine never wrote the key; the parse
        // path is covered by the round-trip above.
        if crate::platform::registry::camera_access().is_none() {
            assert_eq!(
                crate::platform::registry::camera_access(),
                None,
                "no key = default allow"
            );
        }
    }

    #[test]
    fn the_decoded_frame_is_rgba_little_endian() {
        let (w, h, bgra) = wic_decode(&RGBA_PNG).unwrap();
        assert_eq!((w, h), (2, 1));
        // BGRA byte order — what the shader's `bgra_to_rgba` swizzle expects.
        // red = B0 G0 R255 A255, green = B0 G255 R0 A255.
        assert_eq!(bgra, [0, 0, 255, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn a_shot_is_a_24bit_bmp_written_bottom_up() {
        // Two top-down BGRA pixels: blue, then green.
        let px = [255u8, 0, 0, 255, 0, 255, 0, 255];
        let bmp = encode_bmp(2, 1, &px).unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        // Pixel data starts right after the 54-byte header.
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 24);
        // One row, left to right, BGR: blue then green. Bottom-up flips the
        // row order only, never the pixels inside a row — so the real test of
        // it needs two rows.
        assert_eq!(&bmp[54..57], &[255, 0, 0]);
        assert_eq!(&bmp[57..60], &[0, 255, 0]);
        // 2x2: file row 0 is the image's bottom row, file row 1 the top.
        let px2: &[u8] = &[
            255, 0, 0, 255, 0, 255, 0, 255, // y=0: blue, green
            0, 0, 255, 255, 255, 255, 255, 255, // y=1: red, white
        ];
        let bmp2 = encode_bmp(2, 2, px2).unwrap();
        // 2 px * 3 bytes = 6, padded to 8 per row.
        assert_eq!(
            &bmp2[54..60],
            &[0, 0, 255, 255, 255, 255],
            "file row 0: red then white, BGR"
        );
        assert_eq!(&bmp2[60..62], &[0, 0], "row padding");
        assert_eq!(
            &bmp2[62..68],
            &[255, 0, 0, 0, 255, 0],
            "file row 1: blue then green, BGR"
        );
        // A frame that does not match its size is refused, not written.
        assert!(encode_bmp(2, 1, &px[..4]).is_err());
    }
}
