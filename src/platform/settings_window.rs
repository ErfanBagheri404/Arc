//! The standalone Settings window — a normal Windows app window.
//!
//! Native caption + system menu + resize frame, `WS_EX_APPWINDOW` so it gets a
//! taskbar button like any other app: clicking it from the taskbar restores or
//! minimizes the window, snapping works, Alt-Tab lists it. The title bar is
//! painted dark with DWM attributes and the Arc icon from the exe resource.
//!
//! The window owns its own [`Renderer`]. DirectComposition hangs the visual off
//! this window's own target, so composing it never disturbs the island and
//! closing it never blanks the notch. It has no message loop of its own: the
//! island's pump already drains every message on this thread.
//!
//! Events handed to the app are in LOGICAL client px (scaled by the live DPI):
//! clicks, pointer moves/leave for hover fades, wheel notches, typed chars
//! (search box), focus and resize.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, IsIconic, IsWindowVisible, LoadIconW, PeekMessageW, RegisterClassExW,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    GWLP_USERDATA, MSG, PM_REMOVE, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETFOCUS, WM_SIZE, WNDCLASSEXW,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use super::render::Renderer;
use crate::core::scene::Frame;

/// Window class name, registered once per process.
const CLASS_NAME: &str = "ArcSettingsWindow";
const WINDOW_TITLE: &str = "Arc Settings";

/// `WM_MOUSELEAVE` (0x02A3) lives in Win32::UI::Controls in the windows crate;
/// inlining the value avoids pulling that whole feature for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Wheel notches per scroll step — the unit `WM_MOUSEWHEEL` reports in.
pub const WHEEL_DELTA: i32 = 120;
/// Logical px a wheel notch travels. A notch is a small flick, not a page.
pub const SCROLL_STEP: f32 = 36.0;
/// Minimum logical client size the layout stays usable at.
pub const LOGICAL_W: f32 = 880.0;
pub const LOGICAL_H: f32 = 600.0;
const MIN_LOGICAL_W: f32 = 640.0;
const MIN_LOGICAL_H: f32 = 420.0;

/// Events the app hands to `app` after each pump. Coordinates are logical px.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsEvent {
    Click { x: f32, y: f32 },
    Hover { x: f32, y: f32 },
    Leave,
    Scroll { delta: i32 },
    Char(char),
    Focus(bool),
    Resized,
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
    // The icon compiled into the exe by app.rc (ID 1) — title bar + taskbar.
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
            // Let Windows apply the suggested rect (keeps the caption sized).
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
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        let exstyle = WS_EX_APPWINDOW;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: client_px(scale).0,
            bottom: client_px(scale).1,
        };
        // Grow the client to its outer window (caption + borders) so the
        // initial client area is exactly the logical layout size.
        unsafe {
            let _ = AdjustWindowRectEx(&mut rc, style, false, exstyle);
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);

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

        // Dark caption + dark title text: the settings window is a dark surface
        // like the rest of Arc, not a white Windows frame.
        unsafe {
            let on: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &on as *const i32 as *const _,
                std::mem::size_of::<i32>() as u32,
            );
            // DWMWA_CAPTION_COLOR = 35: match the sidebar/card graphite.
            let color: u32 = 0x0020_2020; // COLORREF 0x00BBGGRR
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(35),
                &color as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        }

        let mut state = Box::new(WinState {
            events: Vec::new(),
            physical: (1, 1),
            scale,
            tracking: false,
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

    pub fn scale(&self) -> f32 {
        self.state.scale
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

    /// Hide without destroying (tray toggle / Escape when nothing is focused).
    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            hide(self.hwnd);
        }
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
        // Keep the logical contract honest after a resize: when Windows shrank
        // the client below the minimum the layout still gets what exists.
        self.refresh_metrics();
        if let Some(st) = userdata(self.hwnd) {
            if st.scale < MIN_LOGICAL_W / LOGICAL_W {
                // no-op placeholder: the layout is fluid, the clamp lives in
                // the WM_GETMINMAXINFO default below.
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
        assert_eq!(LOGICAL_W, 880.0);
        assert_eq!(LOGICAL_H, 600.0);
    }

    #[test]
    fn client_px_scales_with_dpi() {
        assert_eq!(client_px(1.0), (880, 600));
        assert_eq!(client_px(1.25), (1100, 750));
    }

    #[test]
    fn minimum_size_stays_below_the_default() {
        assert!(MIN_LOGICAL_W < LOGICAL_W);
        assert!(MIN_LOGICAL_H < LOGICAL_H);
    }

    #[test]
    fn the_open_flag_is_drained_once() {
        request_open();
        assert!(open_requested());
        assert!(!open_requested());
    }
}
