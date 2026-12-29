//! Screen capture shared by the snip-based tools.
//!
//! `GetDC(NULL)` + a top-down 32-bit DIB is the whole story: no hooks, no
//! DirectX interop, and the pixels line up with the physical virtual-screen
//! coordinates the overlays use.

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BITMAPINFOHEADER as _BIH, BI_RGB,
    CAPTUREBLT, DIB_RGB_COLORS, HGDIOBJ, ROP_CODE, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn from_points(a: (i32, i32), b: (i32, i32)) -> Self {
        let x = a.0.min(b.0);
        let y = a.1.min(b.1);
        Self {
            x,
            y,
            w: (a.0 - b.0).abs(),
            h: (a.1 - b.1).abs(),
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn intersect(&self, other: &Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = (self.x + self.w).min(other.x + other.w);
        let b = (self.y + self.h).min(other.y + other.h);
        Self {
            x,
            y,
            w: (r - x).max(0),
            h: (b - y).max(0),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    /// Top-down BGRA, alpha forced to 255.
    pub bgra: Vec<u8>,
}

pub fn virtual_screen() -> RectI {
    unsafe {
        RectI {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

/// BitBlt the whole virtual desktop into a BGRA frame.
pub fn capture_screen() -> Option<Frame> {
    let vs = virtual_screen();
    let (w, h) = (vs.w, vs.h);
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        if mem.0.is_null() {
            ReleaseDC(None, screen);
            return None;
        }
        let bmp = CreateCompatibleBitmap(screen, w, h);
        if bmp.0.is_null() {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return None;
        }
        let old = SelectObject(mem, HGDIOBJ(bmp.0));
        let ok = BitBlt(
            mem,
            0,
            0,
            w,
            h,
            Some(screen),
            vs.x,
            vs.y,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        )
        .is_ok();
        if !ok {
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if lines == 0 {
            return None;
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Some(Frame {
            x: vs.x,
            y: vs.y,
            w: w as usize,
            h: h as usize,
            bgra,
        })
    }
}

impl Frame {
    /// Crop to a rectangle in *virtual screen* coordinates.
    pub fn crop(&self, rect: RectI) -> Option<Self> {
        let lx = rect.x - self.x;
        let ly = rect.y - self.y;
        let rw = rect.w.min(self.w as i32 - lx).max(0) as usize;
        let rh = rect.h.min(self.h as i32 - ly).max(0) as usize;
        if rw == 0 || rh == 0 || lx < 0 || ly < 0 {
            return None;
        }
        let mut out = Vec::with_capacity(rw * rh * 4);
        for row in 0..rh {
            let start = ((ly as usize + row) * self.w + lx as usize) * 4;
            out.extend_from_slice(&self.bgra[start..start + rw * 4]);
        }
        Some(Self {
            x: rect.x,
            y: rect.y,
            w: rw,
            h: rh,
            bgra: out,
        })
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bgra.len());
        for px in self.bgra.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        out
    }

    pub fn to_rgb(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h * 3);
        for px in self.bgra.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        out
    }

    pub fn to_rgba_image(&self) -> Option<image::RgbaImage> {
        image::RgbaImage::from_raw(self.w as u32, self.h as u32, self.to_rgba())
    }

    pub fn save_png(&self, path: &Path) -> bool {
        let Some(img) = self.to_rgba_image() else {
            return false;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        img.save(path).is_ok()
    }

    pub fn encode_jpeg(&self, max_edge: u32, quality: u8) -> Option<Vec<u8>> {
        use image::codecs::jpeg::JpegEncoder;
        use image::imageops::FilterType;
        let rgb = image::RgbImage::from_raw(self.w as u32, self.h as u32, self.to_rgb())?;
        let img = if self.w.max(self.h) as u32 > max_edge {
            image::DynamicImage::ImageRgb8(rgb).resize(max_edge, max_edge, FilterType::Triangle)
        } else {
            image::DynamicImage::ImageRgb8(rgb)
        };
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&img)
            .ok()?;
        Some(out)
    }
}

/// Hide the overlay briefly, grab the desktop under it, show it again.
pub fn capture_behind(hwnd: HWND) -> Option<Frame> {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOW};
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        std::thread::sleep(std::time::Duration::from_millis(40));
        let frame = capture_screen();
        let _ = ShowWindow(hwnd, SW_SHOW);
        frame
    }
}

/// Screen-capture rectangle to BGRA copy, for the clipboard.
pub fn copy_frame_to_clipboard(frame: &Frame) -> bool {
    crate::services::clipboard::set_bgra(frame.w, frame.h, &frame.bgra)
}

#[allow(dead_code)]
fn _keep_imports(_: *const c_void, _: _BIH) {}
