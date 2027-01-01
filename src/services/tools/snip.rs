//! Freeze-screen region snipper used by Text Extractor, Font Detector and
//! Lens. The screenshot is taken before the overlay appears, so what is
//! selected is exactly what was on screen.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_ESCAPE, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetSystemMetrics, IDC_CROSS, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::capture::{capture_screen, virtual_screen, Frame, RectI};
use super::win::{
    destroy, handle_set_cursor, repaint, rgb, run_window, Canvas, Handler, WindowOpts,
};

pub struct Snip {
    pub frame: Frame,
    pub rect: RectI,
    pub single_line: bool,
}

struct State {
    start: Option<(i32, i32)>,
    current: (i32, i32),
    canvas: Option<Canvas>,
    done: Option<(RectI, bool)>,
}

fn local_rect(s: &State) -> RectI {
    match s.start {
        Some(a) => RectI::from_points(a, s.current),
        None => RectI {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
    }
}

fn paint(hwnd: HWND, s: &mut State, shot: &Frame, vs: RectI, hint: &str) {
    let (w, h) = (vs.w, vs.h);
    if s.canvas.is_none() {
        s.canvas = Canvas::new(w, h);
    }
    let Some(c) = s.canvas.as_ref() else {
        return;
    };
    c.image(0, 0, w, h, &shot.bgra, shot.w, shot.h);
    let sel = local_rect(s);
    let dim = rgb(0, 0, 0);
    if sel.w > 0 && sel.h > 0 {
        // Four dim rectangles around the hole, so the selection stays at
        // full brightness.
        c.blend_rect(0, 0, w, sel.y.max(0), dim, 120);
        c.blend_rect(0, sel.y + sel.h, w, (h - sel.y - sel.h).max(0), dim, 120);
        c.blend_rect(0, sel.y, sel.x.max(0), sel.h, dim, 120);
        c.blend_rect(
            sel.x + sel.w,
            sel.y,
            (w - sel.x - sel.w).max(0),
            sel.h,
            dim,
            120,
        );
        let accent = rgb(10, 132, 255);
        c.fill_rect(sel.x, sel.y, sel.w, 1, accent);
        c.fill_rect(sel.x, sel.y + sel.h - 1, sel.w, 1, accent);
        c.fill_rect(sel.x, sel.y, 1, sel.h, accent);
        c.fill_rect(sel.x + sel.w - 1, sel.y, 1, sel.h, accent);
        let label = format!("{} × {}", sel.w, sel.h);
        let (tw, th) = c.measure(&label, 12, false);
        let bx = (sel.x + sel.w / 2 - (tw + 20) / 2).clamp(0, w - tw - 20);
        let by = if sel.y > th + 28 {
            sel.y - th - 20
        } else {
            sel.y + 8
        };
        c.round_rect(
            bx,
            by,
            tw + 20,
            th + 12,
            7,
            rgb(24, 26, 32),
            Some((rgb(58, 62, 72), 1)),
        );
        c.text_center(
            &label,
            bx,
            by + 1,
            tw + 20,
            th + 12,
            12,
            false,
            rgb(235, 238, 245),
        );
    } else {
        c.blend_rect(0, 0, w, h, dim, 110);
    }

    let (hw, hh) = c.measure(hint, 13, false);
    let chip_w = hw + 28;
    let chip_h = hh + 16;
    let x = (w - chip_w) / 2;
    let y = 24;
    c.round_rect(
        x,
        y,
        chip_w,
        chip_h,
        10,
        rgb(18, 20, 25),
        Some((rgb(62, 66, 78), 1)),
    );
    c.text_center(hint, x, y, chip_w, chip_h, 13, false, rgb(236, 239, 246));
    c.paint(hwnd);
}

/// Shows the freeze-frame overlay and returns the chosen region, or `None`
/// when cancelled. `hint` is the pill shown at the top.
pub fn snip(hint: &str) -> Option<Snip> {
    let shot = capture_screen()?;
    let vs = virtual_screen();
    let result: Rc<RefCell<Option<(RectI, bool)>>> = Rc::new(RefCell::new(None));
    let result_out = result.clone();
    let shot = std::sync::Arc::new(shot);
    let paint_shot = shot.clone();
    let hint = hint.to_string();
    let mut state = State {
        start: None,
        current: (0, 0),
        canvas: None,
        done: None,
    };

    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_PAINT => {
            paint(hwnd, &mut state, &paint_shot, vs, &hint);
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_CROSS),
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            state.start = Some((x, y));
            state.current = (x, y);
            unsafe {
                SetCapture(hwnd);
            }
            repaint(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if state.start.is_some() {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                state.current = (x, y);
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = (
                (lp.0 & 0xFFFF) as i16 as i32,
                ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
            );
            state.current = (x, y);
            let local = local_rect(&state);
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            state.start = None;
            if local.w >= 4 && local.h >= 4 {
                unsafe {
                    ReleaseCapture();
                }
                let rect = RectI {
                    x: vs.x + local.x,
                    y: vs.y + local.y,
                    w: local.w,
                    h: local.h,
                };
                *result.borrow_mut() = Some((rect, shift));
                destroy(hwnd);
            } else {
                unsafe {
                    ReleaseCapture();
                }
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            destroy(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 as u32 == VK_ESCAPE.0 as u32 {
                destroy(hwnd);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });

    run_window(WindowOpts {
        class: "ArcSnipOverlay",
        title: "Arc snip",
        x: vs.x,
        y: vs.y,
        w: vs.w,
        h: vs.h,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        handler,
    })?;

    let (rect, single_line) = (*result_out.borrow())?;
    let frame = shot.crop(rect)?;
    Some(Snip {
        frame,
        rect,
        single_line,
    })
}

/// Fullscreen ink layer helper: topmost, layered, transparent by colour key.
pub fn screen_overlay_style() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        )
    }
}
