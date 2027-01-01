//! The icon of an executable, encoded as PNG bytes.
//!
//! Clipboard entries remember which program owned the foreground window when
//! the copy landed. The history cards show that program's icon in their footer;
//! `ExtractIconExW` reads the executable's icon resource directly and WIC turns
//! the `HICON` into pixels we can encode as a normal PNG and intern in
//! [`crate::core::imagedb`]. No shell icon cache or activation context is
//! involved, and callers run this from a short-lived worker thread.

use windows::core::{Interface, PCWSTR};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource, IWICFormatConverter,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

/// PNG bytes for the 32 px executable icon of `path`, or `None` when the file
/// has no icon resource (a vanished path, a non-executable, WIC unavailable).
///
/// COM is initialised on this thread if needed; the caller's apartment model is
/// respected (`RPC_E_CHANGED_MODE` from an already-initialised thread is fine).
pub fn png_bytes(path: &str) -> Option<Vec<u8>> {
    if path.is_empty() {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut icon = HICON::default();
    // Read the executable's first icon resource directly instead of asking the
    // shell icon cache (`SHGetFileInfoW`). The shell path can re-enter COM and
    // the activation-context machinery, which has crashed under our render
    // thread; `ExtractIconExW` only touches the file's resources and is safe
    // from a short-lived worker thread.
    let count = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut icon), None, 1) };
    if count == 0 || icon.is_invalid() {
        return None;
    }
    let png = unsafe { icon_to_png(icon) };
    // SAFETY: ExtractIconExW handed us an icon the caller owns.
    let _ = unsafe { DestroyIcon(icon) };
    png
}

unsafe fn icon_to_png(hicon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Vec<u8>> {
    // WIC needs COM on this thread. S_FALSE (already initialised) is Ok too.
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let factory: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let bitmap = factory.CreateBitmapFromHICON(hicon).ok()?;
    let source: IWICBitmapSource = bitmap.cast().ok()?;
    let converter: IWICFormatConverter = factory.CreateFormatConverter().ok()?;
    // Straight (non-premultiplied) BGRA. PNG stores straight alpha, and the
    // renderer's WIC decoder premultiplies on load — handing it premultiplied
    // bytes here would darken every antialiased edge twice.
    converter
        .Initialize(
            &source,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
    let mut w = 0u32;
    let mut h = 0u32;
    converter.GetSize(&mut w, &mut h).ok()?;
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    converter
        .CopyPixels(std::ptr::null(), w * 4, &mut bgra)
        .ok()?;

    // Old 16-colour icons carry no alpha channel; WIC leaves alpha at 0 and
    // they would vanish. Treat an all-zero alpha plane as fully opaque.
    if bgra.chunks_exact(4).all(|p| p[3] == 0) {
        for p in bgra.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
    let mut rgba = Vec::with_capacity(bgra.len());
    for p in bgra.chunks_exact(4) {
        rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_executable_yields_a_decodable_png_icon() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let exe = format!("{windir}\\System32\\cmd.exe");
        let png = png_bytes(&exe).expect("shell has an icon for cmd.exe");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        let img = image::load_from_memory(&png).expect("valid PNG").to_rgba8();
        assert!(img.width() >= 16 && img.height() >= 16);
        let raw = img.into_raw();
        assert!(
            raw.chunks_exact(4).any(|p| p[3] > 0),
            "icon has visible pixels"
        );
    }

    #[test]
    fn a_missing_path_has_no_icon() {
        assert!(png_bytes("").is_none());
        let _ = png_bytes("C:\\definitely\\not\\a\\real\\app_12345.exe");
    }
}
