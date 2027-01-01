//! Small dark result panels for the toolbar tools: a message box, the Text
//! Extractor output, and the Font Detector's ranked matches.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, SetForegroundWindow, IDC_HAND, WM_CREATE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::capture::Frame;
use super::fontmatch::Detection;
use super::win::{
    center_on_work_area, handle_set_cursor, repaint, rgb, round_window, run_window, Canvas,
    Handler, WindowOpts,
};
use crate::services::clipboard;

const ACCENT: u32 = 0x0002_9FFF;

fn bg() -> u32 {
    rgb(19, 20, 25)
}
fn card() -> u32 {
    rgb(29, 31, 39)
}
fn fg() -> u32 {
    rgb(238, 240, 246)
}
fn muted() -> u32 {
    rgb(142, 148, 162)
}
fn green() -> u32 {
    rgb(120, 212, 150)
}
fn red() -> u32 {
    rgb(255, 128, 120)
}

fn close_button(c: &Canvas, w: i32) {
    c.circle(w - 28, 28, 12, rgb(44, 47, 57), Some((rgb(78, 83, 98), 1)));
    c.glyph("x", w - 28, 28, 12, fg());
}

fn hit_close(x: i32, y: i32, w: i32) -> bool {
    x >= w - 46 && x <= w - 10 && y >= 10 && y <= 46
}

/// A compact modal message panel.
pub fn message(title: &str, body: &str) {
    const W: i32 = 480;
    const H: i32 = 224;
    let mut canvas: Option<Canvas> = None;
    let title = title.to_string();
    let body = body.to_string();
    let (x, y) = center_on_work_area(W, H);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            round_window(hwnd, W, H, 18);
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if canvas.is_none() {
                canvas = Canvas::new(W, H);
            }
            if let Some(c) = canvas.as_ref() {
                c.clear(bg());
                c.round_rect(0, 0, W, H, 18, bg(), Some((rgb(55, 60, 72), 1)));
                c.text_at(&title, 24, 20, 18, true, fg());
                close_button(c, W);
                c.text_wrap(&body, 24, 62, W - 48, 84, 13, muted());
                c.round_rect(W - 130, H - 54, 106, 36, 9, ACCENT, None);
                c.text_center("OK", W - 130, H - 54, 106, 36, 13, true, rgb(24, 20, 12));
                c.paint(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let k = wp.0 as u32;
            if k == VK_ESCAPE.0 as u32 || k == VK_RETURN.0 as u32 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if hit_close(x, y, W) || (x >= W - 130 && x <= W - 24 && y >= H - 54 && y <= H - 18) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_HAND),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    run_window(WindowOpts {
        class: "ArcToolResult",
        title: "Arc",
        x,
        y,
        w: W,
        h: H,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        handler,
    });
}

/// The Text Extractor result: recognized text, copied on open.
pub fn text_result(title: &str, text: &str) {
    const W: i32 = 620;
    const H: i32 = 440;
    let title = title.to_string();
    let text = text.to_string();
    let mut status_ok = true;
    let mut status = "Copied to clipboard".to_string();
    let mut canvas: Option<Canvas> = None;
    let (x, y) = center_on_work_area(W, H);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            round_window(hwnd, W, H, 18);
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if canvas.is_none() {
                canvas = Canvas::new(W, H);
            }
            if let Some(c) = canvas.as_ref() {
                c.clear(bg());
                c.round_rect(0, 0, W, H, 18, bg(), Some((rgb(55, 60, 72), 1)));
                c.text_at(&title, 24, 20, 18, true, fg());
                close_button(c, W);
                c.text_at(
                    &status,
                    24,
                    50,
                    12,
                    false,
                    if status_ok { green() } else { red() },
                );
                c.round_rect(24, 76, W - 48, 286, 12, card(), Some((rgb(52, 56, 68), 1)));
                if text.is_empty() {
                    c.text_at(
                        "No text was recognized in the selection.",
                        40,
                        94,
                        14,
                        false,
                        muted(),
                    );
                } else {
                    c.text_wrap(&text, 40, 92, W - 80, 256, 14, fg());
                }
                c.round_rect(
                    24,
                    380,
                    128,
                    36,
                    9,
                    rgb(44, 47, 57),
                    Some((rgb(76, 81, 95), 1)),
                );
                c.text_center("Copy again", 24, 380, 128, 36, 13, false, fg());
                c.text_at("Enter or Esc closes", W - 190, 392, 12, false, muted());
                c.paint(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let k = wp.0 as u32;
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            if k == VK_ESCAPE.0 as u32 || k == VK_RETURN.0 as u32 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if ctrl && k == 0x43 {
                status_ok = clipboard::copy_text(&text);
                status = if status_ok {
                    "Copied to clipboard".into()
                } else {
                    "Could not copy".into()
                };
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if hit_close(x, y, W) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if x >= 24 && x <= 152 && y >= 380 && y <= 416 {
                status_ok = clipboard::copy_text(&text);
                status = if status_ok {
                    "Copied to clipboard".into()
                } else {
                    "Could not copy".into()
                };
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_HAND),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    run_window(WindowOpts {
        class: "ArcToolResult",
        title: "Arc",
        x,
        y,
        w: W,
        h: H,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        handler,
    });
}

fn fit_image(frame: &Frame, max_w: i32, max_h: i32) -> (i32, i32) {
    if frame.w == 0 || frame.h == 0 {
        return (0, 0);
    }
    let sw = frame.w as f32;
    let sh = frame.h as f32;
    let scale = (max_w as f32 / sw).min(max_h as f32 / sh);
    (
        ((sw * scale).round() as i32).max(1),
        ((sh * scale).round() as i32).max(1),
    )
}

/// Font Detector results: sample preview + top matches with score bars.
pub fn font_result(det: &Detection, copied_best: bool) {
    const W: i32 = 660;
    const H: i32 = 520;
    let text = det.text.clone();
    let matches = det.matches.clone();
    let sample = det.sample.clone();
    let mut status = if copied_best {
        format!(
            "Best match copied  ·  {}",
            matches.first().map(|m| m.family.as_str()).unwrap_or("")
        )
    } else {
        "Click a row to copy its family name".to_string()
    };
    let mut status_ok = copied_best;
    let mut canvas: Option<Canvas> = None;
    let (x, y) = center_on_work_area(W, H);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            round_window(hwnd, W, H, 18);
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if canvas.is_none() {
                canvas = Canvas::new(W, H);
            }
            if let Some(c) = canvas.as_ref() {
                c.clear(bg());
                c.round_rect(0, 0, W, H, 18, bg(), Some((rgb(55, 60, 72), 1)));
                c.text_at("Font Detector", 24, 20, 18, true, fg());
                close_button(c, W);
                c.text_at(
                    &status,
                    24,
                    49,
                    12,
                    false,
                    if status_ok { green() } else { muted() },
                );
                let shown_text = if text.chars().count() > 76 {
                    text.chars().take(76).collect::<String>() + "…"
                } else {
                    text.clone()
                };
                c.text_at(&format!("“{}”", shown_text), 24, 78, 13, false, fg());
                // Sample strip.
                c.round_rect(24, 102, W - 48, 66, 10, card(), Some((rgb(52, 56, 68), 1)));
                let (dw, dh) = fit_image(&sample, W - 80, 46);
                let dx = 24 + (W - 48 - dw) / 2;
                let dy = 102 + (66 - dh) / 2;
                c.image(dx, dy, dw, dh, &sample.bgra, sample.w, sample.h);

                let row_h = 48;
                let row_gap = 8;
                for (i, m) in matches.iter().take(5).enumerate() {
                    let ry = 184 + i as i32 * (row_h + row_gap);
                    let active = i == 0;
                    c.round_rect(
                        24,
                        ry,
                        W - 48,
                        row_h,
                        11,
                        card(),
                        Some((
                            if active {
                                rgb(140, 112, 58)
                            } else {
                                rgb(52, 56, 68)
                            },
                            1,
                        )),
                    );
                    let rank_col = if active { ACCENT } else { muted() };
                    c.text_center(&format!("{}", i + 1), 34, ry, 24, row_h, 12, true, rank_col);
                    c.text_flags(
                        &m.family,
                        62,
                        ry + 4,
                        300,
                        22,
                        15,
                        true,
                        fg(),
                        DRAW_TEXT_FORMAT(
                            (windows::Win32::Graphics::Gdi::DT_LEFT.0
                                | windows::Win32::Graphics::Gdi::DT_VCENTER.0
                                | windows::Win32::Graphics::Gdi::DT_SINGLELINE.0
                                | windows::Win32::Graphics::Gdi::DT_NOPREFIX.0
                                | windows::Win32::Graphics::Gdi::DT_WORD_ELLIPSIS.0),
                        ),
                    );
                    c.text_at(
                        &format!("{}  ·  installed", m.style.label()),
                        62,
                        ry + 26,
                        11,
                        false,
                        muted(),
                    );
                    let pct = format!("{:.0}%", (m.score * 100.0).clamp(0.0, 100.0));
                    c.text_flags(
                        &pct,
                        W - 92,
                        ry,
                        52,
                        row_h,
                        12,
                        active,
                        if active { ACCENT } else { muted() },
                        DRAW_TEXT_FORMAT(
                            windows::Win32::Graphics::Gdi::DT_RIGHT.0
                                | windows::Win32::Graphics::Gdi::DT_VCENTER.0
                                | windows::Win32::Graphics::Gdi::DT_SINGLELINE.0,
                        ),
                    );
                    let bar_x = W - 228;
                    let bar_w = 124;
                    let bar_y = ry + row_h / 2 - 3;
                    c.round_rect(bar_x, bar_y, bar_w, 6, 3, rgb(52, 56, 68), None);
                    let fill = ((m.score.clamp(0.0, 1.0)) * bar_w as f32).round() as i32;
                    if fill > 1 {
                        c.round_rect(
                            bar_x,
                            bar_y,
                            fill,
                            6,
                            3,
                            if active { ACCENT } else { rgb(142, 148, 162) },
                            None,
                        );
                    }
                }
                c.text_at(
                    "Click a row to copy its family  ·  Esc closes",
                    24,
                    H - 28,
                    12,
                    false,
                    muted(),
                );
                c.paint(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wp.0 as u32 == VK_ESCAPE.0 as u32 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let px = (lp.0 & 0xFFFF) as i16 as i32;
            let py = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if hit_close(px, py, W) {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if (184..=184 + 5 * 56).contains(&py) {
                let idx = ((py - 184) / 56) as usize;
                if idx < matches.len().min(5) {
                    status_ok = clipboard::copy_text(&matches[idx].family);
                    status = if status_ok {
                        format!("Copied  ·  {}", matches[idx].family)
                    } else {
                        "Could not copy".into()
                    };
                    repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_HAND),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    run_window(WindowOpts {
        class: "ArcToolResult",
        title: "Font Detector — Arc",
        x,
        y,
        w: W,
        h: H,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        handler,
    });
}
