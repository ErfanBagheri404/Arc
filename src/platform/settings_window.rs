//! The standalone Settings window — a standard Windows app window.
//!
//! Uses the regular native caption bar (`WS_OVERLAPPEDWINDOW`): Windows draws
//! the app icon, title and the minimise / maximise / close buttons, handles
//! title-bar dragging, Aero Snap, edge resizing and rounded corners, and the
//! DirectComposition visual covers only the client area (the macOS-style
//! sidebar and settings content live there).
//!
//! The window owns its own [`Renderer`]. DirectComposition hangs the visual off
//! this window's own target, so composing it never disturbs the island and
//! closing it never blanks the notch. It has no message loop of its own: the
//! island's pump already drains every message on this thread.
//!
//! Events handed to the app are in LOGICAL client px (scaled by the live DPI):
//! clicks, pointer moves/leave for hover fades, wheel notches, typed chars
//! (search box), focus, app-theme changes and resize.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE,
};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetWindowLongPtrW, IsIconic,
    IsWindowVisible, LoadIconW, PeekMessageW, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA,
    ICON_SMALL, MINMAXINFO, MSG, PM_REMOVE, SW_HIDE, SW_RESTORE, SW_SHOW, WM_CHAR, WM_CLOSE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETFOCUS, WM_SETICON, WM_SIZE, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use super::render::Renderer;
use crate::core::scene::Frame;

/// Window class name, registered once per process.
const CLASS_NAME: &str = "ArcSettingsWindow";
const WINDOW_TITLE: &str = "Arc Settings";

/// `WM_MOUSELEAVE` (0x02A3) lives in Win32::UI::Controls in the windows crate;
/// inlining the value avoids pulling that whole feature for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// `DWMWA_WINDOW_CORNER_PREFERENCE` = 33.
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWCP_ROUND: i32 = 2;

/// Wheel notches per scroll step — the unit `WM_MOUSEWHEEL` reports in.
pub const WHEEL_DELTA: i32 = 120;
/// Logical px a wheel notch travels. A notch is a small flick, not a page.
pub const SCROLL_STEP: f32 = 36.0;
/// Default logical client size; the window resizes and the layout is fluid.
pub const LOGICAL_W: f32 = 1000.0;
pub const LOGICAL_H: f32 = 700.0;
/// Smallest usable logical size (resize stops here).
pub const MIN_LOGICAL_W: f32 = 760.0;
pub const MIN_LOGICAL_H: f32 = 560.0;

/// Events the app hands to `app` after each pump. Coordinates are logical px.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsEvent {
    Click {
        x: f32,
        y: f32,
    },
    Hover {
        x: f32,
        y: f32,
    },
    Leave,
    Scroll {
        delta: i32,
    },
    Char(char),
    /// Window activation: true = gained focus, false = lost focus.
    Focus(bool),
    Resized,
    /// Windows app theme changed while the window is open: true = light.
    Theme(bool),
    /// The window was closed. Hidden, not destroyed.
    Closed,
}

struct WinState {
    events: Vec<SettingsEvent>,
    /// Client size in physical px, refreshed on every WM_SIZE.
    physical: (u32, u32),
    /// DPI scale, so input coords can be mapped back to logical px.
    scale: f32,
    /// True while a WM_MOUSELEAVE is armed.
    tracking: bool,
    /// Last observed Windows app theme (true = light).
    light: bool,
    /// When the theme registry key was last sampled.
    theme_checked: Instant,
}

static REGISTERED: AtomicBool = AtomicBool::new(false);
static REQUEST: Mutex<bool> = Mutex::new(false);

pub fn request_open() {
    if let Ok(mut guard) = REQUEST.lock() {
        *guard = true;
    }
}

pub fn open_requested() -> bool {
    match REQUEST.lock() {
        Ok(mut guard) => std::mem::replace(&mut *guard, false),
        Err(_) => false,
    }
}

/// Read the Windows app theme (`AppsUseLightTheme`): true = light.
/// Missing key/value (fresh install, older Windows) reads as dark, matching
/// the default Windows 11 look.
pub fn system_theme_light() -> bool {
    // Dev/test override so screenshots of both themes don't need the user's
    // Windows theme touched; the real app always follows the registry value.
    if let Ok(v) = std::env::var("ARC_THEME") {
        match v.trim().to_ascii_lowercase().as_str() {
            "light" => return true,
            "dark" => return false,
            _ => {}
        }
    }
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;
    const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(PERSONALIZE, KEY_READ)
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v != 0)
        .unwrap_or(false)
}

/// A Win32 `COLORREF` (`0x00BBGGRR`) from sRGB components.
const fn colorref(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// Native caption (background, title text) and frame colours matched to the
/// Settings sheet palette — the caption merges with the sidebar.
fn caption_colors(light: bool) -> (u32, u32, u32) {
    if light {
        // sidebar rgb(231,231,238) · ink rgb(29,29,31) · outer rgb(207,208,216)
        (
            colorref(231, 231, 238),
            colorref(29, 29, 31),
            colorref(207, 208, 216),
        )
    } else {
        // sidebar rgb(42,43,48) · ink rgb(245,245,247) · outer rgb(12,12,16)
        (
            colorref(42, 43, 48),
            colorref(245, 245, 247),
            colorref(12, 12, 16),
        )
    }
}

/// Icon resource drawn in the native caption: Arc's white glyph in dark mode
/// and the ink glyph (ID 2) in light mode so it stays visible on the light
/// caption.
fn caption_icon_id(light: bool) -> usize {
    if light {
        2
    } else {
        1
    }
}

/// Swap the native caption's small icon to the glyph that contrasts with the
/// current caption colour.
fn set_caption_icon(hwnd: HWND, light: bool) {
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        return;
    };
    let id = caption_icon_id(light);
    // LoadIconW hands back a shared icon sized from the system small-icon
    // metric — no DestroyIcon needed, same loader as the class icons.
    if let Ok(icon) = unsafe { LoadIconW(Some(HINSTANCE::from(module)), PCWSTR(id as *const u16)) }
    {
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
        }
    }
}

/// Tell DWM to use the dark/light native frame, palette-matched caption/frame
/// colours and rounded Win11 corners.
fn apply_theme_attrs(hwnd: HWND, light: bool) {
    let (caption, text, border) = caption_colors(light);
    unsafe {
        let dark: i32 = i32::from(!light);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        // Windows 11 22000+ honours custom caption, title-text and border
        // colours; older builds reject these and keep the immersive frame.
        for (attr, value) in [
            (DWMWA_CAPTION_COLOR, caption),
            (DWMWA_TEXT_COLOR, text),
            (DWMWA_BORDER_COLOR, border),
        ] {
            let _ = DwmSetWindowAttribute(
                hwnd,
                attr,
                &value as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        }
        let pref: i32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
            &pref as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        set_caption_icon(hwnd, light);
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn register_class() -> bool {
    if REGISTERED.load(Ordering::Acquire) {
        return true;
    }
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        log::error!("arc: GetModuleHandleW failed; settings window unavailable");
        return false;
    };
    let instance = HINSTANCE::from(module);
    // The icon compiled into the exe by app.rc (ID 1) — taskbar + Alt-Tab.
    let icon = unsafe { LoadIconW(Some(instance), PCWSTR(1usize as *const u16)) }.ok();
    let class_name = wide(CLASS_NAME);
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hIcon: icon.unwrap_or_default(),
        hCursor: Default::default(),
        // No brush: the DirectComposition visual paints the whole client area.
        hbrBackground: HBRUSH(std::ptr::null_mut()),
        lpszMenuName: Default::default(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hInstance: instance,
        hIconSm: icon.unwrap_or_default(),
    };
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        log::error!("arc: RegisterClassExW failed for {CLASS_NAME}");
        return false;
    }
    REGISTERED.store(true, Ordering::Release);
    true
}

fn userdata(hwnd: HWND) -> Option<&'static mut WinState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WinState;
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &mut *ptr })
    }
}

fn push_event(hwnd: HWND, event: SettingsEvent) {
    if let Some(state) = userdata(hwnd) {
        state.events.push(event);
    }
}

fn point_xy(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 as u16 as i16) as i32,
        ((lparam.0 >> 16) as u16 as i16) as i32,
    )
}

/// Logical client point for a mouse-message LPARAM (client-space physical px).
fn logical_point(hwnd: HWND, lparam: LPARAM) -> Option<(f32, f32)> {
    let s = userdata(hwnd)?.scale.max(0.01);
    let (x, y) = point_xy(lparam);
    Some((x as f32 / s, y as f32 / s))
}

fn hide(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_GETMINMAXINFO => {
            if lparam.0 != 0 {
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                if let Some(state) = userdata(hwnd) {
                    let s = state.scale.max(0.5);
                    let (mw, mh) = outer_px(MIN_LOGICAL_W * s, MIN_LOGICAL_H * s, s);
                    mmi.ptMinTrackSize.x = mw;
                    mmi.ptMinTrackSize.y = mh;
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some((x, y)) = logical_point(hwnd, lparam) {
                push_event(hwnd, SettingsEvent::Click { x, y });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some((x, y)) = logical_point(hwnd, lparam) {
                push_event(hwnd, SettingsEvent::Hover { x, y });
            }
            if let Some(state) = userdata(hwnd) {
                if !state.tracking {
                    state.tracking = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(state) = userdata(hwnd) {
                state.tracking = false;
            }
            push_event(hwnd, SettingsEvent::Leave);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            push_event(
                hwnd,
                SettingsEvent::Scroll {
                    delta: ((wparam.0 >> 16) as i16) as i32,
                },
            );
            LRESULT(0)
        }
        // WM_CHAR covers printable chars, Backspace (8), Enter (13), Esc (27).
        WM_CHAR => {
            if let Some(c) = char::from_u32(wparam.0 as u32) {
                push_event(hwnd, SettingsEvent::Char(c));
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            push_event(hwnd, SettingsEvent::Focus(true));
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            push_event(hwnd, SettingsEvent::Focus(false));
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(state) = userdata(hwnd) {
                state.physical = (
                    (lparam.0 & 0xFFFF) as u32,
                    ((lparam.0 >> 16) & 0xFFFF) as u32,
                );
            }
            push_event(hwnd, SettingsEvent::Resized);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(state) = userdata(hwnd) {
                state.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
            }
            // Let Windows apply the suggested rect.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            push_event(hwnd, SettingsEvent::Closed);
            hide(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The tray's "Settings…" answer: a real app window with a taskbar button.
pub struct SettingsWindow {
    hwnd: HWND,
    state: Box<WinState>,
    renderer: Renderer,
}

/// Client size in physical px for a DPI scale.
fn client_px(scale: f32) -> (i32, i32) {
    (
        (LOGICAL_W * scale).round().max(1.0) as i32,
        (LOGICAL_H * scale).round().max(1.0) as i32,
    )
}

/// Outer window size that gives a `cw` x `ch` physical client area once the
/// native Windows caption bar and resize borders are added.
fn outer_px(cw: f32, ch: f32, scale: f32) -> (i32, i32) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: cw.round().max(1.0) as i32,
        bottom: ch.round().max(1.0) as i32,
    };
    let dpi = (scale * 96.0).round().max(96.0) as u32;
    unsafe {
        let _ = AdjustWindowRectExForDpi(
            &mut r,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            false,
            WS_EX_APPWINDOW,
            dpi,
        );
    }
    ((r.right - r.left).max(1), (r.bottom - r.top).max(1))
}

impl SettingsWindow {
    pub fn open() -> Option<Self> {
        if !register_class() {
            return None;
        }
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
        let instance = HINSTANCE::from(module);
        let class = wide(CLASS_NAME);
        let title = wide(WINDOW_TITLE);
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        // Regular Windows app window: native caption bar with minimise /
        // maximise / close, resize borders, Aero Snap and the taskbar button.
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        let exstyle = WS_EX_APPWINDOW;
        let (cw, ch) = client_px(scale);
        let (w, h) = outer_px(cw as f32, ch as f32, scale);

        let created = unsafe {
            CreateWindowExW(
                exstyle,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let hwnd = match created {
            Ok(h) if !h.0.is_null() => h,
            Ok(_) => {
                log::error!("arc: CreateWindowExW returned a null settings HWND");
                return None;
            }
            Err(err) => {
                log::error!("arc: CreateWindowExW failed for the settings window: {err:?}");
                return None;
            }
        };

        let light = system_theme_light();
        apply_theme_attrs(hwnd, light);

        let mut state = Box::new(WinState {
            events: Vec::new(),
            physical: (cw.max(1) as u32, ch.max(1) as u32),
            scale,
            tracking: false,
            light,
            theme_checked: Instant::now(),
        });
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *state as *mut WinState) as isize) };

        let renderer = Renderer::new(NonNull::new(hwnd.0)?)?;

        let mut window = Self {
            hwnd,
            state,
            renderer,
        };
        window.refresh_metrics();
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        Some(window)
    }

    /// Re-read the client size and DPI from the live window.
    fn refresh_metrics(&mut self) {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        self.state.scale = scale;
        let mut r = RECT::default();
        if unsafe { GetClientRect(self.hwnd, &mut r) }.is_ok() {
            let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
            self.state.physical = (w as u32, h as u32);
        } else {
            let (w, h) = client_px(scale);
            self.state.physical = (w.max(1) as u32, h.max(1) as u32);
        }
    }

    /// Client size in logical px — what `ui::settings` lays out against.
    pub fn logical_size(&self) -> (f32, f32) {
        let s = self.state.scale.max(0.01);
        (
            self.state.physical.0 as f32 / s,
            self.state.physical.1 as f32 / s,
        )
    }

    pub fn take_events(&mut self) -> Vec<SettingsEvent> {
        std::mem::take(&mut self.state.events)
    }

    /// Resize the backing chain to the live client area, then present `frame`.
    pub fn present(&mut self, frame: &Frame) {
        let (w, h) = self.state.physical;
        self.renderer.resize(w.max(1), h.max(1));
        let scale = self.state.scale;
        self.renderer.present(frame, scale, 0.0, 0.0, 0.0, true);
    }

    /// Bring a hidden or minimized window back to the foreground.
    pub fn show(&mut self) {
        self.refresh_metrics();
        unsafe {
            let cmd = if IsIconic(self.hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(self.hwnd, cmd);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Hide the window (close button / WM_CLOSE). The window object and its
    /// renderer stay alive, so reopening is instant.
    pub fn hide(&mut self) {
        hide(self.hwnd);
    }

    pub fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    /// Drain this window's own message queue before the island's pump runs.
    pub fn pump(&mut self) {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_DESTROY {
                break;
            }
            unsafe {
                let _ = DispatchMessageW(&msg);
            }
        }
        // Keep the client size fresh after a resize.
        self.refresh_metrics();
        // Follow Windows' light/dark app setting live while visible. The
        // registry is sampled about once a second, only with the window open.
        if self.visible() && self.state.theme_checked.elapsed() >= Duration::from_millis(1200) {
            self.state.theme_checked = Instant::now();
            let light = system_theme_light();
            if light != self.state.light {
                self.state.light = light;
                apply_theme_attrs(self.hwnd, light);
                self.state.events.push(SettingsEvent::Theme(light));
            }
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_size_is_the_layout_contract() {
        assert_eq!(LOGICAL_W, 1000.0);
        assert_eq!(LOGICAL_H, 700.0);
        assert!(MIN_LOGICAL_W <= LOGICAL_W && MIN_LOGICAL_H <= LOGICAL_H);
    }

    #[test]
    fn client_px_scales_with_dpi() {
        assert_eq!(client_px(1.0), (1000, 700));
        assert_eq!(client_px(1.25), (1250, 875));
    }

    #[test]
    fn native_caption_adds_to_the_outer_window_size() {
        let (cw, ch) = client_px(1.0);
        let (ow, oh) = outer_px(cw as f32, ch as f32, 1.0);
        assert!(ow > cw, "outer width includes the native frame");
        assert!(oh > ch, "outer height includes the native caption");
    }

    #[test]
    fn native_caption_colours_match_the_settings_palette() {
        let rgb = |c: u32| {
            (
                (c & 0xff) as u8,
                ((c >> 8) & 0xff) as u8,
                ((c >> 16) & 0xff) as u8,
            )
        };
        let (cap, text, border) = caption_colors(true);
        assert_eq!(rgb(cap), (231, 231, 238), "light caption = sidebar");
        assert_eq!(rgb(text), (29, 29, 31), "light title text = ink");
        assert_eq!(rgb(border), (207, 208, 216), "light border = outer");
        let (cap, text, border) = caption_colors(false);
        assert_eq!(rgb(cap), (42, 43, 48), "dark caption = sidebar");
        assert_eq!(rgb(text), (245, 245, 247), "dark title text = ink");
        assert_eq!(rgb(border), (12, 12, 16), "dark border = outer");
    }

    #[test]
    fn light_mode_caption_uses_the_ink_glyph_icon() {
        assert_eq!(
            caption_icon_id(false),
            1,
            "dark caption keeps the white glyph"
        );
        assert_eq!(caption_icon_id(true), 2, "light caption uses the ink glyph");
    }

    #[test]
    fn the_open_flag_is_drained_once() {
        request_open();
        assert!(open_requested());
        assert!(!open_requested());
    }
}
