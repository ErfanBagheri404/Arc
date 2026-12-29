//! Draw on screen: a transparent ink layer over every monitor with a small
//! floating toolbar. Pen, highlighter and eraser in five colours, undo,
//! clear, Ctrl+C to copy the annotated screen, Ctrl+S to save it as PNG.

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetCursorPos, KillTimer, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, IDC_ARROW, IDC_CROSS, LWA_COLORKEY, WM_CREATE,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::capture::{capture_behind, virtual_screen, Frame, RectI};
use super::win::{
    handle_set_cursor, repaint, rgb, run_window, set_cursor, Canvas, Handler, WindowOpts,
    TRANSPARENT_BG,
};
use crate::services::clipboard;

const TB_W: i32 = 404;
const TB_H: i32 = 48;
const PEN_W: i32 = 4;
const HIGH_W: i32 = 18;
const ERASE_R: i32 = 14;

fn palette() -> [u32; 5] {
    [
        rgb(255, 69, 58),
        rgb(255, 214, 10),
        rgb(48, 209, 88),
        rgb(10, 132, 255),
        rgb(255, 255, 255),
    ]
}

const TOOL_CENTERS: [i32; 3] = [42, 78, 114];
const COLOR_CENTERS: [i32; 5] = [158, 182, 206, 230, 254];
const UNDO_X: i32 = 290;
const CLEAR_X: i32 = 326;
const CLOSE_X: i32 = 376;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Pen,
    Highlighter,
    Eraser,
}

impl Tool {
    fn width(self) -> i32 {
        match self {
            Tool::Pen => PEN_W,
            Tool::Highlighter => HIGH_W,
            Tool::Eraser => ERASE_R * 2,
        }
    }
    fn alpha(self) -> u8 {
        if self == Tool::Highlighter {
            105
        } else {
            255
        }
    }
}

#[derive(Clone)]
struct Stroke {
    tool: Tool,
    color: usize,
    pts: Vec<(i32, i32)>,
}

struct State {
    w: i32,
    h: i32,
    vs: RectI,
    strokes: Vec<Stroke>,
    history: Vec<Vec<Stroke>>,
    tool: Tool,
    color: usize,
    current: Option<Stroke>,
    eraser_path: Option<Vec<(i32, i32)>>,
    toolbar: (i32, i32),
    drag_toolbar: Option<(i32, i32)>,
    status: String,
    canvas: Option<Canvas>,
}

fn snapshot(s: &mut State) {
    s.history.push(s.strokes.clone());
    if s.history.len() > 60 {
        s.history.remove(0);
    }
}

fn undo(s: &mut State) -> bool {
    if let Some(prev) = s.history.pop() {
        s.strokes = prev;
        s.status = "Undone".into();
        true
    } else {
        false
    }
}

fn in_toolbar(s: &State, x: i32, y: i32) -> bool {
    x >= s.toolbar.0 && x < s.toolbar.0 + TB_W && y >= s.toolbar.1 && y < s.toolbar.1 + TB_H
}

fn erase_pass(strokes: &mut Vec<Stroke>, path: &[(i32, i32)]) {
    let threshold = ERASE_R + PEN_W;
    let mut out: Vec<Stroke> = Vec::with_capacity(strokes.len());
    for stroke in strokes.drain(..) {
        let mut cur: Vec<(i32, i32)> = Vec::new();
        for &p in &stroke.pts {
            let hit = path.iter().any(|&q| {
                let dx = p.0 - q.0;
                let dy = p.1 - q.1;
                dx * dx + dy * dy <= threshold * threshold
            });
            if hit {
                if !cur.is_empty() {
                    out.push(Stroke {
                        tool: stroke.tool,
                        color: stroke.color,
                        pts: std::mem::take(&mut cur),
                    });
                }
            } else {
                cur.push(p);
            }
        }
        if !cur.is_empty() {
            out.push(Stroke {
                tool: stroke.tool,
                color: stroke.color,
                pts: cur,
            });
        }
    }
    *strokes = out;
}

fn paint(hwnd: HWND, s: &mut State) {
    if s.canvas.is_none() {
        s.canvas = Canvas::new(s.w, s.h);
    }
    let Some(c) = s.canvas.as_ref() else {
        return;
    };
    c.clear(TRANSPARENT_BG);
    let colors = palette();
    for st in &s.strokes {
        let col = colors[st.color % colors.len()];
        let w = st.tool.width();
        if st.pts.len() == 1 {
            c.circle(st.pts[0].0, st.pts[0].1, (w / 2).max(1), col, None);
        } else {
            c.polyline(&st.pts, w, col);
        }
    }
    if let Some(cur) = &s.current {
        let col = colors[cur.color % colors.len()];
        let w = cur.tool.width();
        if cur.pts.len() == 1 {
            c.circle(cur.pts[0].0, cur.pts[0].1, (w / 2).max(1), col, None);
        } else {
            c.polyline(&cur.pts, w, col);
        }
    }
    if let Some(path) = &s.eraser_path {
        if let Some(&(x, y)) = path.last() {
            c.circle(
                x,
                y,
                ERASE_R,
                rgb(245, 246, 250),
                Some((rgb(20, 22, 28), 2)),
            );
        }
    }

    let (tx, ty) = s.toolbar;
    let fg = rgb(238, 240, 246);
    let muted = rgb(142, 148, 162);
    let active = rgb(52, 56, 68);
    c.round_rect(
        tx,
        ty,
        TB_W,
        TB_H,
        14,
        rgb(24, 26, 33),
        Some((rgb(68, 73, 88), 1)),
    );
    // grip dots
    for dx in [9, 15] {
        for dy in [17, 24, 31] {
            c.circle(tx + dx, ty + dy, 1, muted, None);
        }
    }
    // separators
    for sx in [132, 274, 350] {
        c.fill_rect(tx + sx, ty + 13, 1, TB_H - 26, rgb(54, 58, 70));
    }
    // tools
    let tool_idx = match s.tool {
        Tool::Pen => 0,
        Tool::Highlighter => 1,
        Tool::Eraser => 2,
    };
    for (i, cx) in TOOL_CENTERS.iter().enumerate() {
        let cx = tx + cx;
        let cy = ty + TB_H / 2;
        if i == tool_idx {
            c.round_rect(
                cx - 17,
                cy - 17,
                34,
                34,
                9,
                active,
                Some((rgb(78, 84, 100), 1)),
            );
        }
        let col = if i == tool_idx { fg } else { muted };
        match i {
            0 => {
                c.polyline(&[(cx - 6, cy + 6), (cx + 6, cy - 6)], 2, col);
                c.polyline(
                    &[
                        (cx - 8, cy + 8),
                        (cx - 4, cy + 8),
                        (cx - 8, cy + 5),
                        (cx - 8, cy + 8),
                    ],
                    2,
                    col,
                );
            }
            1 => {
                c.polyline(&[(cx - 7, cy + 7), (cx + 4, cy - 4)], 5, col);
                c.polyline(
                    &[
                        (cx + 2, cy - 6),
                        (cx + 6, cy - 2),
                        (cx + 8, cy - 5),
                        (cx + 4, cy - 8),
                        (cx + 2, cy - 6),
                    ],
                    2,
                    col,
                );
            }
            _ => {
                c.polyline(
                    &[
                        (cx - 8, cy + 1),
                        (cx - 1, cy - 7),
                        (cx + 8, cy + 1),
                        (cx + 2, cy + 7),
                        (cx - 8, cy + 1),
                    ],
                    2,
                    col,
                );
                c.polyline(&[(cx - 5, cy + 4), (cx + 3, cy - 3)], 2, col);
            }
        }
    }
    // colours
    for (i, cx) in COLOR_CENTERS.iter().enumerate() {
        let cx = tx + cx;
        let cy = ty + TB_H / 2;
        let col = colors[i];
        c.circle(cx, cy, 8, col, None);
        if i == s.color {
            c.circle(cx, cy, 11, rgb(24, 26, 33), Some((rgb(238, 240, 246), 2)));
            c.circle(cx, cy, 8, col, None);
        }
    }
    // undo / clear / close
    c.glyph(
        "reset",
        tx + UNDO_X,
        ty + TB_H / 2,
        18,
        if s.history.is_empty() {
            rgb(80, 86, 100)
        } else {
            fg
        },
    );
    c.glyph(
        "trash",
        tx + CLEAR_X,
        ty + TB_H / 2,
        18,
        if s.strokes.is_empty() {
            rgb(80, 86, 100)
        } else {
            fg
        },
    );
    c.glyph("x", tx + CLOSE_X, ty + TB_H / 2, 18, fg);

    // hint chip
    let hint = "Esc close  ·  Ctrl+Z undo  ·  Ctrl+C copy  ·  Ctrl+S save";
    let (hw, hh) = c.measure(hint, 11, false);
    let chip_w = hw + 24;
    let chip_h = hh + 12;
    let cx = (tx + TB_W / 2 - chip_w / 2).clamp(4, s.w - chip_w - 4);
    let cy = if ty + TB_H + 8 + chip_h < s.h {
        ty + TB_H + 8
    } else {
        (ty - chip_h - 8).max(4)
    };
    c.round_rect(
        cx,
        cy,
        chip_w,
        chip_h,
        9,
        rgb(22, 24, 30),
        Some((rgb(58, 63, 76), 1)),
    );
    c.text_center(hint, cx, cy, chip_w, chip_h, 11, false, rgb(214, 219, 231));

    if !s.status.is_empty() {
        let (sw, sh) = c.measure(&s.status, 12, false);
        let bw = sw + 26;
        let bh = sh + 14;
        let bx = (s.w - bw) / 2;
        let by = 22;
        c.round_rect(
            bx,
            by,
            bw,
            bh,
            9,
            rgb(24, 26, 33),
            Some((rgb(68, 74, 90), 1)),
        );
        c.text_center(&s.status, bx, by, bw, bh, 12, false, rgb(120, 220, 160));
    }
    c.paint(hwnd);
}

fn blend_px(frame: &mut Frame, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if x < 0 || y < 0 || x >= frame.w as i32 || y >= frame.h as i32 || a == 0 {
        return;
    }
    let i = ((y as usize) * frame.w + x as usize) * 4;
    let af = a as u32;
    let ia = 255 - af;
    frame.bgra[i] = ((b as u32 * af + frame.bgra[i] as u32 * ia) / 255) as u8;
    frame.bgra[i + 1] = ((g as u32 * af + frame.bgra[i + 1] as u32 * ia) / 255) as u8;
    frame.bgra[i + 2] = ((r as u32 * af + frame.bgra[i + 2] as u32 * ia) / 255) as u8;
    frame.bgra[i + 3] = 255;
}

fn stamp(frame: &mut Frame, cx: f32, cy: f32, radius: f32, col: u32, alpha: u8) {
    let r = (col & 0xFF) as u8;
    let g = ((col >> 8) & 0xFF) as u8;
    let b = ((col >> 16) & 0xFF) as u8;
    let rr = radius.max(1.0);
    let x0 = (cx - rr).floor() as i32;
    let x1 = (cx + rr).ceil() as i32;
    let y0 = (cy - rr).floor() as i32;
    let y1 = (cy + rr).ceil() as i32;
    let r2 = rr * rr;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= r2 {
                blend_px(frame, x, y, r, g, b, alpha);
            }
        }
    }
}

fn rasterize(frame: &mut Frame, strokes: &[Stroke]) {
    let colors = palette();
    for st in strokes {
        let col = colors[st.color % colors.len()];
        let radius = (st.tool.width() as f32) / 2.0;
        let alpha = st.tool.alpha();
        if st.pts.is_empty() {
            continue;
        }
        if st.pts.len() == 1 {
            stamp(
                frame,
                st.pts[0].0 as f32,
                st.pts[0].1 as f32,
                radius,
                col,
                alpha,
            );
            continue;
        }
        let step = (radius * 0.35).max(0.7);
        for seg in st.pts.windows(2) {
            let (x0, y0) = (seg[0].0 as f32, seg[0].1 as f32);
            let (x1, y1) = (seg[1].0 as f32, seg[1].1 as f32);
            let dist = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
            let n = (dist / step).ceil().max(1.0) as i32;
            for i in 0..=n {
                let t = i as f32 / n as f32;
                stamp(
                    frame,
                    x0 + (x1 - x0) * t,
                    y0 + (y1 - y0) * t,
                    radius,
                    col,
                    alpha,
                );
            }
        }
    }
}

fn annotated_screen(hwnd: HWND, s: &State) -> Option<Frame> {
    let mut frame = capture_behind(hwnd)?;
    rasterize(&mut frame, &s.strokes);
    Some(frame)
}

fn copy_annotated(hwnd: HWND, s: &mut State) {
    match annotated_screen(hwnd, s) {
        Some(frame) => {
            s.status = if clipboard::set_bgra(frame.w, frame.h, &frame.bgra) {
                "Copied annotated screen".into()
            } else {
                "Could not copy".into()
            };
        }
        None => s.status = "Could not capture the screen".into(),
    }
    repaint(hwnd);
}

fn save_annotated(hwnd: HWND, s: &mut State) {
    match annotated_screen(hwnd, s) {
        Some(frame) => {
            let stamp_t = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default();
            let dir = pictures_dir().join("Arc Draw");
            let path = dir.join(format!("draw-{stamp_t}.png"));
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            s.status = if frame.save_png(&path) {
                "Saved to Pictures\\Arc Draw".into()
            } else {
                "Could not save the PNG".into()
            };
        }
        None => s.status = "Could not capture the screen".into(),
    }
    repaint(hwnd);
}

fn pictures_dir() -> std::path::PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|p| p.to_string().ok())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }
}

fn toolbar_start(vs: RectI) -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let w = mi.rcWork.right - mi.rcWork.left;
            let x = mi.rcWork.left - vs.x + (w - TB_W) / 2;
            let y = mi.rcWork.bottom - vs.y - TB_H - 66;
            (x, y)
        } else {
            ((vs.w - TB_W) / 2, vs.h - TB_H - 66)
        };
        (work.0.max(4), work.1.max(4))
    }
}

fn mouse_xy(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xFFFF) as i16 as i32,
        ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    )
}

/// Opens the draw layer on the desktop.
pub fn open() {
    let vs = virtual_screen();
    let (tx, ty) = toolbar_start(vs);
    let mut s = State {
        w: vs.w,
        h: vs.h,
        vs,
        strokes: Vec::new(),
        history: Vec::new(),
        tool: Tool::Pen,
        color: 0,
        current: None,
        eraser_path: None,
        toolbar: (tx, ty),
        drag_toolbar: None,
        status: String::new(),
        canvas: None,
    };
    let (vx, vy, vw, vh) = (s.vs.x, s.vs.y, s.w, s.h);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(TRANSPARENT_BG), 0, LWA_COLORKEY);
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd, &mut s);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_xy(lp);
            if in_toolbar(&s, x, y) {
                let rx = x - s.toolbar.0;
                let ry = y - s.toolbar.1;
                if rx < 24 {
                    s.drag_toolbar = Some((rx, ry));
                    unsafe {
                        SetCapture(hwnd);
                    }
                } else if rx >= CLOSE_X - 17 && rx <= CLOSE_X + 17 {
                    unsafe {
                        DestroyWindow(hwnd);
                    }
                } else if let Some(i) = TOOL_CENTERS.iter().position(|c| (rx - c).abs() <= 17) {
                    s.tool = [Tool::Pen, Tool::Highlighter, Tool::Eraser][i];
                    repaint(hwnd);
                } else if let Some(i) = COLOR_CENTERS.iter().position(|c| (rx - c).abs() <= 11) {
                    s.color = i;
                    repaint(hwnd);
                } else if (rx - UNDO_X).abs() <= 17 {
                    undo(&mut s);
                    repaint(hwnd);
                } else if (rx - CLEAR_X).abs() <= 17 {
                    if !s.strokes.is_empty() {
                        snapshot(&mut s);
                        s.strokes.clear();
                        s.status = "Cleared".into();
                    }
                    repaint(hwnd);
                }
                return LRESULT(0);
            }
            snapshot(&mut s);
            if s.tool == Tool::Eraser {
                s.eraser_path = Some(vec![(x, y)]);
            } else {
                s.current = Some(Stroke {
                    tool: s.tool,
                    color: s.color,
                    pts: vec![(x, y)],
                });
            }
            unsafe {
                SetCapture(hwnd);
            }
            repaint(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse_xy(lp);
            if let Some((gx, gy)) = s.drag_toolbar {
                let nx = (x - gx).clamp(4, (s.w - TB_W - 4).max(4));
                let ny = (y - gy).clamp(4, (s.h - TB_H - 4).max(4));
                if s.toolbar != (nx, ny) {
                    s.toolbar = (nx, ny);
                    repaint(hwnd);
                }
            } else if let Some(cur) = s.current.as_mut() {
                if cur.pts.last() != Some(&(x, y)) {
                    cur.pts.push((x, y));
                    repaint(hwnd);
                }
            } else if let Some(path) = s.eraser_path.as_mut() {
                if path.last() != Some(&(x, y)) {
                    path.push((x, y));
                    erase_pass(&mut s.strokes, path);
                    repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if s.drag_toolbar.take().is_some() {
                unsafe {
                    ReleaseCapture();
                }
            } else if let Some(mut cur) = s.current.take() {
                let (x, y) = mouse_xy(lp);
                if cur.pts.last() != Some(&(x, y)) {
                    cur.pts.push((x, y));
                }
                s.strokes.push(cur);
                unsafe {
                    ReleaseCapture();
                }
                repaint(hwnd);
            } else if let Some(path) = s.eraser_path.take() {
                erase_pass(&mut s.strokes, &path);
                unsafe {
                    ReleaseCapture();
                }
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wp.0 as u32;
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            if key == VK_ESCAPE.0 as u32 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if ctrl && key == 0x5A {
                if undo(&mut s) {
                    unsafe {
                        let _ = SetTimer(Some(hwnd), 1, 1800, None);
                    }
                }
                repaint(hwnd);
            } else if ctrl && key == 0x43 {
                copy_annotated(hwnd, &mut s);
                unsafe {
                    let _ = SetTimer(Some(hwnd), 1, 1800, None);
                }
            } else if ctrl && key == 0x53 {
                save_annotated(hwnd, &mut s);
                unsafe {
                    let _ = SetTimer(Some(hwnd), 1, 1800, None);
                }
            } else if key == 0x50 {
                s.tool = Tool::Pen;
                repaint(hwnd);
            } else if key == 0x48 {
                s.tool = Tool::Highlighter;
                repaint(hwnd);
            } else if key == 0x45 {
                s.tool = Tool::Eraser;
                repaint(hwnd);
            } else if (0x31..=0x35).contains(&key) {
                s.color = (key - 0x31) as usize;
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == 1 {
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                }
                s.status.clear();
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // Crosshair off the toolbar, regular arrow over its buttons.
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let lx = pt.x - s.vs.x;
            let ly = pt.y - s.vs.y;
            if in_toolbar(&s, lx, ly) {
                set_cursor(IDC_ARROW);
                LRESULT(1)
            } else {
                handle_set_cursor(lp, IDC_CROSS)
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    run_window(WindowOpts {
        class: "ArcDrawOverlay",
        title: "Arc Draw",
        x: vx,
        y: vy,
        w: vw,
        h: vh,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        handler,
    });
}
