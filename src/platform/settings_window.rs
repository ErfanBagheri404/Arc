//! The standalone Settings window — a frameless, macOS-style app window.
//!
//! No native caption: `WS_POPUP` + `WS_THICKFRAME` (keeps Aero Snap, resizing
//! and the taskbar button via `WS_EX_APPWINDOW`), with `WM_NCCALCSIZE`
//! answering 0 so the DirectComposition visual covers the whole window.
//! `WM_NCHITTEST` hands the window back its chrome: resize borders on the
//! edges, drag-to-move on the traffic-light strip and the pane header, and a
//! plain client elsewhere — so the traffic lights, search field and rows stay
//! clickable. Maximized, the default frame handling runs so the client fills
//! the work area exactly (no white/black overscan on fullscreen).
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
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{ScreenToClient, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetWindowLongPtrW, IsIconic,
    IsWindowVisible, IsZoomed, LoadIconW, PeekMessageW, RegisterClassExW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA,
    MINMAXINFO, MSG, PM_REMOVE, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CHAR,
    WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_SETFOCUS, WM_SIZE,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
    WS_THICKFRAME, WS_VISIBLE,
};

use super::render::Renderer;
use crate::core::scene::Frame;
use crate::ui::settings::NcZone;

/// Window class name, registered once per process.
const CLASS_NAME: &str = "ArcSettingsWindow";
const WINDOW_TITLE: &str = "Arc Settings";

/// `WM_MOUSELEAVE` (0x02A3) lives in Win32::UI::Controls in the windows crate;
/// inlining the value avoids pulling that whole feature for one constant.
const WM_MOUSELEAVE: u32 = 0x02A3;

// Hit-test codes returned from `WM_NCHITTEST` (winuser.h), as plain isize so
// they don't depend on how the bindings wrap the HT enum.
const HTCLIENT: isize = 1;
const HTCAPTION: isize = 2;
const HTLEFT: isize = 10;
const HTRIGHT: isize = 11;
const HTTOP: isize = 12;
const HTTOPLEFT: isize = 13;
const HTTOPRIGHT: isize = 14;
const HTBOTTOM: isize = 15;
const HTBOTTOMLEFT: isize = 16;
const HTBOTTOMRIGHT: isize = 17;

/// `DWMWA_WINDOW_CORNER_PREFERENCE` = 33, `DWMWA_BORDER_COLOR` = 34.
const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
const DWMWA_BORDER_COLOR: i32 = 34;
const DWMWCP_ROUND: i32 = 2;
/// `DWMWA_COLOR_NONE`: suppress the default 1px DWM border.
const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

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

/// Tell DWM how to treat the frameless window: rounded corners on Win11,
/// no default border, dark-mode frame hints for the shadow.
fn apply_theme_attrs(hwnd: HWND, light: bool) {
    unsafe {
        let dark: i32 = i32::from(!light);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let pref: i32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_WINDOW_CORNER_PREFERENCE),
            &pref as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let border: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(DWMWA_BORDER_COLOR),
            &border as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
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
        // Frameless client: restored, the whole window rect is client area.
        // Maximized, leave the default handling alone so the client fills the
        // monitor/work area exactly and DWM owns the (offscreen) frame.
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && !unsafe { IsZoomed(hwnd).as_bool() } {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        // Custom chrome hit-testing: resize edges, drag strips, live client.
        WM_NCHITTEST => {
            let (sx, sy) = point_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let Some(state) = userdata(hwnd) else {
                return LRESULT(HTCLIENT);
            };
            let scale = state.scale.max(0.01);
            let fw = state.physical.0 as f32 / scale;
            let fh = state.physical.1 as f32 / scale;
            let lx = pt.x as f32 / scale;
            let ly = pt.y as f32 / scale;
            let maximized = unsafe { IsZoomed(hwnd).as_bool() };
            let code = match crate::ui::settings::nc_hit(fw, fh, lx, ly, maximized) {
                NcZone::Client => HTCLIENT,
                NcZone::Caption => HTCAPTION,
                NcZone::Left => HTLEFT,
                NcZone::Right => HTRIGHT,
                NcZone::Top => HTTOP,
                NcZone::Bottom => HTBOTTOM,
                NcZone::TopLeft => HTTOPLEFT,
                NcZone::TopRight => HTTOPRIGHT,
                NcZone::BottomLeft => HTBOTTOMLEFT,
                NcZone::BottomRight => HTBOTTOMRIGHT,
            };
            LRESULT(code)
        }
        WM_GETMINMAXINFO => {
            if lparam.0 != 0 {
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                if let Some(state) = userdata(hwnd) {
                    let s = state.scale.max(0.5);
                    mmi.ptMinTrackSize.x = (MIN_LOGICAL_W * s).round() as i32;
                    mmi.ptMinTrackSize.y = (MIN_LOGICAL_H * s).round() as i32;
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
        // Frameless, resizable, snappable: no caption (drawn by us), thick
        // frame kept for resize/snap behaviour, app window so it gets a
        // taskbar button and Alt-Tab entry.
        let style =
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU | WS_VISIBLE;
        let exstyle = WS_EX_APPWINDOW;
        let (w, h) = client_px(scale);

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
            physical: (w.max(1) as u32, h.max(1) as u32),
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

    /// Hide the window (red traffic light / close). The window object and its
    /// renderer stay alive, so reopening is instant.
    pub fn hide(&mut self) {
        hide(self.hwnd);
    }

    /// Minimize to the taskbar (yellow traffic light).
    pub fn minimize(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }

    /// Maximize or restore (green traffic light / double-click on the chrome).
    pub fn toggle_maximize(&mut self) {
        unsafe {
            let cmd = if IsZoomed(self.hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_MAXIMIZE
            };
            let _ = ShowWindow(self.hwnd, cmd);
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
    fn the_open_flag_is_drained_once() {
        request_open();
        assert!(open_requested());
        assert!(!open_requested());
    }
}
