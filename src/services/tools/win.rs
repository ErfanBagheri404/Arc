//! Small GDI toolkit window host shared by the toolbar tools.
//!
//! Each tool runs on its own worker thread with its own top-level window and
//! message pump. Rendering is plain GDI into a 32-bit top-down memory DIB,
//! which keeps the tools independent of the Direct2D overlay's state.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    FillRgn, FrameRgn, GetTextExtentPoint32W, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, StretchDIBits, UpdateWindow, AC_SRC_ALPHA, AC_SRC_OVER,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_TOP,
    DT_VCENTER, DT_WORDBREAK, DT_WORD_ELLIPSIS, FW_BOLD, FW_NORMAL, HBRUSH, HDC, HFONT, HGDIOBJ,
    LOGFONTW, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, IDC_CROSS, IDC_HAND, MSG, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ERASEBKGND, WM_NCCREATE, WM_NCDESTROY, WM_SETCURSOR, WNDCLASSW,
};

pub type Handler = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

pub const TRANSPARENT_BG: u32 = 0x0001_0001;

#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lp.0 as *const CREATESTRUCTW);
        let handler = cs.lpCreateParams as *mut Handler;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, handler as isize);
        if !handler.is_null() {
            return (*handler)(hwnd, msg, wp, lp);
        }
        return LRESULT(1);
    }
    if msg == WM_NCDESTROY {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Handler;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let r = if p.is_null() {
            DefWindowProcW(hwnd, msg, wp, lp)
        } else {
            (*p)(hwnd, msg, wp, lp)
        };
        if !p.is_null() {
            drop(Box::from_raw(p));
        }
        return r;
    }
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Handler;
    let r = if p.is_null() {
        DefWindowProcW(hwnd, msg, wp, lp)
    } else {
        (*p)(hwnd, msg, wp, lp)
    };
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_DESTROY {
        PostQuitMessage(0);
    }
    r
}

fn register_class(class: &str) -> bool {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return false;
        };
        let class_w = wide(class);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH::default(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    }
}

pub fn set_cursor(cursor: PCWSTR) {
    unsafe {
        if let Ok(c) = LoadCursorW(None, cursor) {
            SetCursor(Some(c));
        }
    }
}

pub fn handle_set_cursor(lp: LPARAM, cursor: PCWSTR) -> LRESULT {
    if (lp.0 & 0xFFFF) as u32 == windows::Win32::UI::WindowsAndMessaging::HTCLIENT {
        set_cursor(cursor);
        return LRESULT(1);
    }
    LRESULT(0)
}

pub struct WindowOpts {
    pub class: &'static str,
    pub title: &'static str,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub style: WINDOW_STYLE,
    pub exstyle: WINDOW_EX_STYLE,
    pub handler: Handler,
}

/// Creates a window and runs its modal message loop until it is destroyed.
/// Blocks the calling thread.
pub fn run_window(opts: WindowOpts) -> Option<HWND> {
    register_class(opts.class);
    let class = wide(opts.class);
    let title = wide(opts.title);
    let handler = Box::into_raw(Box::new(opts.handler));
    let hwnd = unsafe {
        let module = GetModuleHandleW(None).ok()?;
        CreateWindowExW(
            opts.exstyle,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            opts.style,
            opts.x,
            opts.y,
            opts.w,
            opts.h,
            None,
            None,
            Some(module.into()),
            Some(handler as *const c_void),
        )
    };
    let hwnd = match hwnd {
        Ok(h) if !h.0.is_null() => h,
        _ => {
            unsafe {
                drop(Box::from_raw(handler));
            }
            return None;
        }
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Some(hwnd)
}

pub fn center_on_work_area(w: i32, h: i32) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut wa = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    let ww = (wa.right - wa.left).max(1);
    let wh = (wa.bottom - wa.top).max(1);
    (wa.left + (ww - w).max(0) / 2, wa.top + (wh - h).max(0) / 2)
}

pub fn adjust_for_client(
    w: i32,
    h: i32,
    style: WINDOW_STYLE,
    exstyle: WINDOW_EX_STYLE,
) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::AdjustWindowRectEx;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    unsafe {
        let _ = AdjustWindowRectEx(&mut rc, style, false, exstyle);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

pub fn dark_titlebar(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    unsafe {
        let on: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let color: u32 = 0x001C_1C1F; // COLORREF 0x00BBGGRR
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(35),
            &color as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

pub fn round_window(hwnd: HWND, w: i32, h: i32, radius: i32) {
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius);
        if !rgn.0.is_null() {
            SetWindowRgn(hwnd, Some(rgn), true);
        }
    }
}

pub fn move_window(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER);
    }
}

pub fn repaint(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn destroy(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

pub fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

/// A top-down 32-bit BGRA memory canvas.
pub struct Canvas {
    pub dc: HDC,
    pub w: i32,
    pub h: i32,
    bmp: windows::Win32::Graphics::Gdi::HBITMAP,
    old: HGDIOBJ,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() {
                return None;
            }
            let info = BITMAPINFO {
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
            let mut bits = std::ptr::null_mut();
            let bmp = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) if !b.0.is_null() => b,
                _ => {
                    let _ = DeleteDC(dc);
                    return None;
                }
            };
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            let c = Self { dc, w, h, bmp, old };
            c.clear(TRANSPARENT_BG);
            Some(c)
        }
    }

    pub fn clear(&self, color: u32) {
        self.fill_rect(0, 0, self.w, self.h, color);
    }

    pub fn fill_rect(&self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let rc = RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        unsafe {
            let brush = CreateSolidBrush(COLORREF(color));
            let _ = FillRect(self.dc, &rc, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }

    pub fn round_rect(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        fill: u32,
        stroke: Option<(u32, i32)>,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            let rgn = CreateRoundRectRgn(x, y, x + w + 1, y + h + 1, r.max(1), r.max(1));
            if rgn.0.is_null() {
                return;
            }
            let brush = CreateSolidBrush(COLORREF(fill));
            let _ = FillRgn(self.dc, rgn, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
            if let Some((c, width)) = stroke {
                let sb = CreateSolidBrush(COLORREF(c));
                let _ = FrameRgn(self.dc, rgn, sb, width.max(1), width.max(1));
                let _ = DeleteObject(HGDIOBJ(sb.0));
            }
            let _ = DeleteObject(HGDIOBJ(rgn.0));
        }
    }

    pub fn blend_rect(&self, x: i32, y: i32, w: i32, h: i32, color: u32, alpha: u8) {
        if w <= 0 || h <= 0 || alpha == 0 {
            return;
        }
        unsafe {
            let src = CreateCompatibleDC(Some(self.dc));
            if src.0.is_null() {
                return;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 1,
                    biHeight: -1,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(Some(src), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                if !bits.is_null() {
                    // COLORREF is R,G,B in the low 24 bits; DIB pixel is B,G,R,x.
                    let px = (color & 0xFF) << 16
                        | (color & 0xFF00)
                        | ((color >> 16) & 0xFF)
                        | 0xFF00_0000;
                    *(bits as *mut u32) = px;
                    let old = SelectObject(src, HGDIOBJ(bmp.0));
                    let bf = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: alpha,
                        AlphaFormat: 0,
                    };
                    let _ = AlphaBlend(self.dc, x, y, w, h, src, 0, 0, 1, 1, bf);
                    SelectObject(src, old);
                    let _ = DeleteObject(HGDIOBJ(bmp.0));
                }
            }
            let _ = DeleteDC(src);
        }
    }

    pub fn text_flags(
        &self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        px: i32,
        bold: bool,
        color: u32,
        mut flags: DRAW_TEXT_FORMAT,
    ) -> bool {
        let mut face = [0u16; 32];
        for (d, s) in face.iter_mut().take(31).zip("Segoe UI".encode_utf16()) {
            *d = s;
        }
        let lf = LOGFONTW {
            lfHeight: -px.max(1),
            lfWeight: if bold {
                FW_BOLD.0 as i32
            } else {
                FW_NORMAL.0 as i32
            },
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: ANTIALIASED_QUALITY,
            lfFaceName: face,
            ..Default::default()
        };
        unsafe {
            let font = CreateFontIndirectW(&lf);
            if font.0.is_null() {
                return false;
            }
            let old_font = SelectObject(self.dc, HGDIOBJ(font.0));
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, COLORREF(color));
            let mut wbuf: Vec<u16> = text.encode_utf16().collect();
            let mut rc = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            if flags.0 == 0 {
                flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_WORD_ELLIPSIS;
            }
            let ok = DrawTextW(self.dc, &mut wbuf, &mut rc, flags) > 0;
            SelectObject(self.dc, old_font);
            let _ = DeleteObject(HGDIOBJ(font.0));
            ok
        }
    }

    pub fn text(
        &self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        px: i32,
        bold: bool,
        color: u32,
    ) -> bool {
        self.text_flags(text, x, y, w, h, px, bold, color, DRAW_TEXT_FORMAT(0))
    }

    pub fn text_at(&self, text: &str, x: i32, y: i32, px: i32, bold: bool, color: u32) -> i32 {
        // Single-line label at the top-left of (x, y), height = px * 1.5.
        self.text_flags(
            text,
            x,
            y,
            4000,
            px + px / 2 + 2,
            px,
            bold,
            color,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        self.measure(text, px, bold).0
    }

    pub fn measure(&self, text: &str, px: i32, bold: bool) -> (i32, i32) {
        let mut face = [0u16; 32];
        for (d, s) in face.iter_mut().take(31).zip("Segoe UI".encode_utf16()) {
            *d = s;
        }
        let lf = LOGFONTW {
            lfHeight: -px.max(1),
            lfWeight: if bold {
                FW_BOLD.0 as i32
            } else {
                FW_NORMAL.0 as i32
            },
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: ANTIALIASED_QUALITY,
            lfFaceName: face,
            ..Default::default()
        };
        unsafe {
            let font = CreateFontIndirectW(&lf);
            if font.0.is_null() {
                return (0, px);
            }
            let old = SelectObject(self.dc, HGDIOBJ(font.0));
            let wbuf: Vec<u16> = text.encode_utf16().collect();
            let mut sz = windows::Win32::Foundation::SIZE::default();
            let _ = GetTextExtentPoint32W(self.dc, &wbuf, &mut sz);
            SelectObject(self.dc, old);
            let _ = DeleteObject(HGDIOBJ(font.0));
            (sz.cx, sz.cy)
        }
    }

    pub fn text_center(
        &self,
        text: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        px: i32,
        bold: bool,
        color: u32,
    ) {
        self.text_flags(
            text,
            x,
            y,
            w,
            h,
            px,
            bold,
            color,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }

    pub fn text_wrap(&self, text: &str, x: i32, y: i32, w: i32, h: i32, px: i32, color: u32) {
        self.text_flags(
            text,
            x,
            y,
            w,
            h,
            px,
            false,
            color,
            DT_LEFT | DT_TOP | DT_WORDBREAK | DT_NOPREFIX,
        );
    }

    pub fn line(&self, x1: i32, y1: i32, x2: i32, y2: i32, width: i32, color: u32) {
        use windows::Win32::Graphics::Gdi::{CreatePen, LineTo, MoveToEx, PS_SOLID};
        unsafe {
            let pen = CreatePen(PS_SOLID, width.max(1), COLORREF(color));
            if pen.0.is_null() {
                return;
            }
            let old = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = MoveToEx(self.dc, x1, y1, None);
            let _ = LineTo(self.dc, x2, y2);
            SelectObject(self.dc, old);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
    }

    pub fn polyline(&self, pts: &[(i32, i32)], width: i32, color: u32) {
        if pts.len() < 2 {
            return;
        }
        let mut wpts: Vec<windows::Win32::Foundation::POINT> = pts
            .iter()
            .map(|&(x, y)| windows::Win32::Foundation::POINT { x, y })
            .collect();
        unsafe {
            let pen = windows::Win32::Graphics::Gdi::CreatePen(
                windows::Win32::Graphics::Gdi::PS_SOLID,
                width.max(1),
                COLORREF(color),
            );
            if pen.0.is_null() {
                return;
            }
            let old = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = windows::Win32::Graphics::Gdi::Polyline(self.dc, &wpts);
            SelectObject(self.dc, old);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            wpts.clear();
        }
    }

    pub fn circle(&self, cx: i32, cy: i32, r: i32, fill: u32, stroke: Option<(u32, i32)>) {
        use windows::Win32::Graphics::Gdi::{CreateEllipticRgn, Ellipse, FrameRgn};
        unsafe {
            let brush = CreateSolidBrush(COLORREF(fill));
            let pen = windows::Win32::Graphics::Gdi::CreatePen(
                windows::Win32::Graphics::Gdi::PS_SOLID,
                stroke.map(|s| s.1).unwrap_or(1).max(1),
                COLORREF(stroke.map(|s| s.0).unwrap_or(fill)),
            );
            if brush.0.is_null() || pen.0.is_null() {
                return;
            }
            let oldb = SelectObject(self.dc, HGDIOBJ(brush.0));
            let oldp = SelectObject(self.dc, HGDIOBJ(pen.0));
            let _ = Ellipse(self.dc, cx - r, cy - r, cx + r + 1, cy + r + 1);
            SelectObject(self.dc, oldp);
            SelectObject(self.dc, oldb);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = DeleteObject(HGDIOBJ(brush.0));
            let _ = (CreateEllipticRgn, FrameRgn);
        }
    }

    /// Blits a BGRA top-down image into the canvas at (x, y) with size (w, h).
    pub fn image(&self, x: i32, y: i32, w: i32, h: i32, bgra: &[u8], sw: usize, sh: usize) {
        if w <= 0 || h <= 0 || sw == 0 || sh == 0 || bgra.len() < sw * sh * 4 {
            return;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: sw as i32,
                biHeight: -(sh as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let _ = StretchDIBits(
                self.dc,
                x,
                y,
                w,
                h,
                0,
                0,
                sw as i32,
                sh as i32,
                Some(bgra.as_ptr() as *const c_void),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
    }

    /// Draws a Lucide glyph outline (from `platform::glyphs`) centered at
    /// `(cx, cy)` in a `size` px box.
    pub fn glyph(&self, name: &str, cx: i32, cy: i32, size: i32, color: u32) {
        let Some(shapes) = crate::platform::glyphs::find(name) else {
            return;
        };
        let x0 = cx - size / 2;
        let y0 = cy - size / 2;
        let s = size.max(1) as f32;
        let width = ((s * crate::platform::glyphs::STROKE).round() as i32).max(1);
        let map = |p: &[f32; 2]| {
            (
                x0 + (p[0] * s).round() as i32,
                y0 + (p[1] * s).round() as i32,
            )
        };
        for shape in shapes {
            match shape {
                crate::platform::glyphs::Shape::Stroke(pts, closed) => {
                    let mut v: Vec<(i32, i32)> = pts.iter().map(map).collect();
                    if *closed && v.len() > 2 {
                        v.push(v[0]);
                    }
                    self.polyline(&v, width, color);
                }
                crate::platform::glyphs::Shape::Fill(pts) => {
                    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, Polygon};
                    let mut v: Vec<windows::Win32::Foundation::POINT> = pts
                        .iter()
                        .map(|p| {
                            let (x, y) = map(p);
                            windows::Win32::Foundation::POINT { x, y }
                        })
                        .collect();
                    unsafe {
                        let brush = CreateSolidBrush(COLORREF(color));
                        let old = SelectObject(self.dc, HGDIOBJ(brush.0));
                        let _ = Polygon(self.dc, &v);
                        SelectObject(self.dc, old);
                        let _ = DeleteObject(HGDIOBJ(brush.0));
                    }
                    v.clear();
                }
            }
        }
    }

    pub fn paint(&self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let _ = BitBlt(hdc, 0, 0, self.w, self.h, Some(self.dc), 0, 0, SRCCOPY);
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
            let _ = DeleteDC(self.dc);
        }
    }
}
