//! Quick Launch: a small dock of apps, folders, files and links. Click to
//! open, right-click (or edit mode) to remove, paste or browse a new target.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LRESULT};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, SetForegroundWindow, IDC_ARROW, SW_SHOWNORMAL, WM_CHAR,
    WM_CREATE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN,
    WM_SETCURSOR, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use super::win::{
    center_on_work_area, handle_set_cursor, repaint, rgb, round_window, run_window, wide, Canvas,
    Handler, WindowOpts,
};
use crate::services::{clipboard, settings};

const W: i32 = 720;
const H: i32 = 430;
const CARD: i32 = 96;
const GAP: i32 = 10;
const COL_X: i32 = 47;
const ROW1: i32 = 72;
const ROW2: i32 = 178;
const FIELD_Y: i32 = 292;
const FIELD_H: i32 = 40;
const ACCENT: u32 = 0x00FF_9F0A;

#[derive(Clone)]
struct Item {
    name: String,
    target: String,
}

struct State {
    items: Vec<Item>,
    draft: String,
    editing: bool,
    drag: Option<usize>,
    status: String,
    canvas: Option<Canvas>,
}

fn defaults() -> Vec<Item> {
    [
        ("Explorer", "explorer.exe"),
        ("Terminal", "wt.exe"),
        ("Settings", "ms-settings:"),
        ("Calculator", "calc.exe"),
        ("Notepad", "notepad.exe"),
        ("Microsoft Edge", "msedge.exe"),
    ]
    .iter()
    .map(|(name, target)| Item {
        name: name.to_string(),
        target: target.to_string(),
    })
    .collect()
}

fn items_path() -> std::path::PathBuf {
    settings::app_dir().join("quick-launch.tsv")
}

fn load_items() -> Vec<Item> {
    let Ok(raw) = std::fs::read_to_string(items_path()) else {
        return defaults();
    };
    let items: Vec<Item> = raw
        .lines()
        .filter_map(|line| {
            let (name, target) = line.split_once('\t')?;
            (!name.trim().is_empty() && !target.trim().is_empty()).then(|| Item {
                name: name.trim().to_string(),
                target: target.trim().to_string(),
            })
        })
        .collect();
    if items.is_empty() {
        defaults()
    } else {
        items
    }
}

fn save_items(items: &[Item]) {
    let text: String = items
        .iter()
        .map(|i| format!("{}\t{}\n", i.name, i.target))
        .collect();
    let path = items_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, text);
}

fn name_for(target: &str) -> String {
    let t = target.trim();
    let lower = t.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        let rest = t.split("://").nth(1).unwrap_or(t);
        let host = rest.split('/').next().unwrap_or(rest);
        return host.trim_start_matches("www.").to_string();
    }
    if lower.starts_with("ms-settings:") {
        return "Settings".into();
    }
    let path = std::path::Path::new(t);
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
        if !stem.is_empty() {
            return stem.to_string();
        }
    }
    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
        if !name.is_empty() {
            return name.to_string();
        }
    }
    t.split_whitespace().next().unwrap_or("Item").to_string()
}

fn color_for(i: usize) -> u32 {
    const PALETTE: [u32; 6] = [
        0x00FF_9F0A,
        0x00D6_4AFF,
        0x005A_9DFF,
        0x0058_D66B,
        0x00FF_6B6B,
        0x00FFD60A,
    ];
    PALETTE[i % PALETTE.len()]
}

fn item_at(x: i32, y: i32, count: usize) -> Option<usize> {
    for i in 0..count.min(12) {
        let row = i / 6;
        let col = i % 6;
        let ix = COL_X + col as i32 * (CARD + GAP);
        let iy = if row == 0 { ROW1 } else { ROW2 };
        if (ix..ix + CARD).contains(&x) && (iy..iy + CARD).contains(&y) {
            return Some(i);
        }
    }
    None
}

fn pick_files(title: &str) -> Vec<std::path::PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 32768];
        let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
        let title_w = wide(title);
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrTitle: PCWSTR(title_w.as_ptr()),
            Flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        if !GetOpenFileNameW(&mut ofn).as_bool() {
            let _ = CommDlgExtendedError();
            return Vec::new();
        }
        let first_end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let first = String::from_utf16_lossy(&buf[..first_end]);
        if buf.get(first_end + 1).copied().unwrap_or(0) == 0 {
            return vec![std::path::PathBuf::from(first)];
        }
        let dir = std::path::PathBuf::from(first);
        let mut out = Vec::new();
        let mut i = first_end + 1;
        while i < buf.len() && buf[i] != 0 {
            let end = buf[i..].iter().position(|&c| c == 0).unwrap_or(0) + i;
            let name = String::from_utf16_lossy(&buf[i..end]);
            out.push(dir.join(name));
            i = end + 1;
        }
        out
    }
}

fn add_target(s: &mut State, target: &str) {
    let t = target.trim();
    if t.is_empty() {
        return;
    }
    if t.starts_with("www.") {
        s.items.push(Item {
            name: name_for(&format!("https://{t}")),
            target: format!("https://{t}"),
        });
    } else {
        s.items.push(Item {
            name: name_for(t),
            target: t.to_string(),
        });
    }
    save_items(&s.items);
    s.status = "Added.".into();
}

fn browse(s: &mut State) {
    let picked = pick_files("Add to Quick Launch");
    for p in picked {
        add_target(s, &p.display().to_string());
    }
}

fn paint(hwnd: HWND, s: &mut State) {
    if s.canvas.is_none() {
        s.canvas = Canvas::new(W, H);
    }
    let Some(c) = s.canvas.as_ref() else {
        return;
    };
    let bg = rgb(19, 20, 25);
    let card = rgb(31, 33, 41);
    let fg = rgb(238, 240, 246);
    let muted = rgb(142, 148, 162);
    let faint = rgb(106, 112, 127);
    c.clear(bg);
    c.round_rect(0, 0, W, H, 20, bg, Some((rgb(56, 60, 72), 1)));
    c.text_at("Quick Launch", 24, 16, 20, true, fg);
    c.text_at(
        "Click to open  ·  browse or paste to add  ·  right-click removes  ·  Esc closes",
        24,
        44,
        11,
        false,
        muted,
    );

    // Edit toggle (pencil) and close button.
    c.round_rect(
        W - 88,
        18,
        34,
        28,
        8,
        if s.editing { rgb(72, 58, 26) } else { card },
        Some((if s.editing { ACCENT } else { rgb(58, 61, 73) }, 1)),
    );
    c.glyph(
        "pencil",
        W - 71,
        32,
        15,
        if s.editing { ACCENT } else { muted },
    );
    c.circle(W - 28, 32, 13, rgb(44, 47, 57), Some((rgb(78, 83, 98), 1)));
    c.text_center("×", W - 41, 18, 26, 28, 15, false, fg);

    let count = s.items.len();
    for (i, item) in s.items.iter().take(12).enumerate() {
        let row = i / 6;
        let col = i % 6;
        let x = COL_X + col as i32 * (CARD + GAP);
        let y = if row == 0 { ROW1 } else { ROW2 };
        let dragging = s.drag == Some(i);
        c.round_rect(
            x,
            y,
            CARD,
            CARD,
            12,
            if dragging { rgb(44, 45, 48) } else { card },
            Some((
                if dragging { ACCENT } else { rgb(53, 57, 69) },
                if dragging { 2 } else { 1 },
            )),
        );
        let accent = color_for(i);
        c.circle(x + CARD / 2, y + 35, 19, accent, None);
        let initial = item
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        c.text_center(
            &initial,
            x + CARD / 2 - 19,
            y + 16,
            38,
            38,
            17,
            true,
            rgb(24, 20, 12),
        );
        use windows::Win32::Graphics::Gdi::{
            DRAW_TEXT_FORMAT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_WORD_ELLIPSIS,
        };
        let shown = if item.name.chars().count() > 14 {
            item.name.chars().take(13).collect::<String>() + "…"
        } else {
            item.name.clone()
        };
        c.text_flags(
            &shown,
            x + 6,
            y + 64,
            CARD - 12,
            22,
            11,
            false,
            fg,
            DRAW_TEXT_FORMAT(DT_CENTER.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0 | DT_WORD_ELLIPSIS.0),
        );
        if s.editing {
            c.circle(
                x + CARD - 13,
                y + 13,
                10,
                rgb(170, 58, 58),
                Some((rgb(230, 110, 110), 1)),
            );
            c.text_center(
                "×",
                x + CARD - 22,
                y + 4,
                18,
                18,
                12,
                true,
                rgb(255, 240, 240),
            );
        }
    }

    let field = rgb(28, 30, 37);
    let add_w = 78;
    let edit_w = 86;
    let browse_w = 94;
    let add_x = W - COL_X - add_w;
    let edit_x = add_x - 8 - edit_w;
    let browse_x = edit_x - 8 - browse_w;
    let input_w = browse_x - 8 - COL_X;
    c.round_rect(
        COL_X,
        FIELD_Y,
        input_w,
        FIELD_H,
        10,
        field,
        Some((rgb(62, 67, 81), 1)),
    );
    if s.draft.is_empty() {
        c.text_at(
            "Paste a path, a website or ms-settings: link",
            COL_X + 14,
            FIELD_Y + 12,
            12,
            false,
            faint,
        );
    } else {
        let shown = if s.draft.chars().count() > 48 {
            s.draft.chars().take(47).collect::<String>() + "…"
        } else {
            s.draft.clone()
        };
        c.text_at(&shown, COL_X + 14, FIELD_Y + 11, 13, false, fg);
    }
    c.round_rect(
        browse_x,
        FIELD_Y,
        browse_w,
        FIELD_H,
        10,
        card,
        Some((rgb(68, 72, 86), 1)),
    );
    c.text_center(
        "Browse", browse_x, FIELD_Y, browse_w, FIELD_H, 12, false, fg,
    );
    c.round_rect(
        edit_x,
        FIELD_Y,
        edit_w,
        FIELD_H,
        10,
        if s.editing { rgb(72, 58, 26) } else { card },
        Some((if s.editing { ACCENT } else { rgb(68, 72, 86) }, 1)),
    );
    c.text_center(
        if s.editing { "Done" } else { "Edit" },
        edit_x,
        FIELD_Y,
        edit_w,
        FIELD_H,
        12,
        s.editing,
        if s.editing { ACCENT } else { fg },
    );
    c.round_rect(
        add_x,
        FIELD_Y,
        add_w,
        FIELD_H,
        10,
        rgb(44, 47, 57),
        Some((rgb(68, 72, 86), 1)),
    );
    c.text_center("Add", add_x, FIELD_Y, add_w, FIELD_H, 12, false, fg);

    let hint = if s.editing {
        "Edit mode: drag cards to reorder, or click × to remove."
    } else {
        "Browse picks files; paste a folder path or URL and press Enter."
    };
    let line = if s.status.is_empty() { hint } else { &s.status };
    c.text_at(
        line,
        COL_X,
        FIELD_Y + FIELD_H + 14,
        11,
        false,
        if s.status.is_empty() {
            muted
        } else {
            rgb(120, 210, 150)
        },
    );
    if count > 12 {
        c.text_at(
            "Showing the first 12 items.",
            COL_X,
            FIELD_Y + FIELD_H + 32,
            10,
            false,
            faint,
        );
    }
    c.paint(hwnd);
}

fn launch(target: &str) {
    let target = if target.to_lowercase().starts_with("www.") {
        format!("https://{target}")
    } else {
        target.to_string()
    };
    let op = wide("open");
    let file = wide(&target);
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(file.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Opens the Quick Launch dock.
pub fn open() {
    let items = load_items();
    let mut state = State {
        items,
        draft: String::new(),
        editing: false,
        drag: None,
        status: String::new(),
        canvas: None,
    };
    let (x, y) = center_on_work_area(W, H);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            round_window(hwnd, W, H, 20);
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd, &mut state);
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wp.0 as u32).unwrap_or('\0');
            if ch == '\u{8}' {
                state.draft.pop();
            } else if !ch.is_control() && ch != '\r' && ch != '\n' {
                state.draft.push(ch);
            }
            state.status.clear();
            repaint(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wp.0 as u32;
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            if key == VK_ESCAPE.0 as u32 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if key == 0x0D {
                let target = state.draft.trim().to_string();
                if !target.is_empty() {
                    add_target(&mut state, &target);
                    state.draft.clear();
                    repaint(hwnd);
                }
            } else if key == 0x56 && ctrl {
                if let Some(t) = clipboard::paste() {
                    state.draft.push_str(t.trim());
                    state.status.clear();
                    repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if x >= W - 44 && x <= W - 12 && y >= 12 && y <= 48 {
                unsafe {
                    DestroyWindow(hwnd);
                }
            } else if x >= W - 92 && x < W - 54 && y >= 14 && y < 50 {
                state.editing = !state.editing;
                state.status.clear();
                repaint(hwnd);
            } else if let Some(i) = item_at(x, y, state.items.len()) {
                if state.editing {
                    // The badge sits in the card's top-right corner.
                    let row = i / 6;
                    let col = i % 6;
                    let ix = COL_X + col as i32 * (CARD + GAP);
                    let iy = if row == 0 { ROW1 } else { ROW2 };
                    if x >= ix + CARD - 26 && y <= iy + 28 {
                        state.items.remove(i);
                        state.drag = None;
                        save_items(&state.items);
                        state.status = "Removed.".into();
                        repaint(hwnd);
                    } else {
                        state.drag = Some(i);
                        state.status.clear();
                        unsafe {
                            let _ = SetCapture(hwnd);
                        }
                        repaint(hwnd);
                    }
                } else {
                    let target = state.items[i].target.clone();
                    unsafe {
                        DestroyWindow(hwnd);
                    }
                    launch(&target);
                }
            } else {
                let add_w = 78;
                let edit_w = 86;
                let browse_w = 94;
                let add_x = W - COL_X - add_w;
                let edit_x = add_x - 8 - edit_w;
                let browse_x = edit_x - 8 - browse_w;
                if y >= FIELD_Y && y < FIELD_Y + FIELD_H {
                    if x >= add_x && x < add_x + add_w {
                        let target = state.draft.trim().to_string();
                        if !target.is_empty() {
                            add_target(&mut state, &target);
                            state.draft.clear();
                            repaint(hwnd);
                        }
                    } else if x >= browse_x && x < browse_x + browse_w {
                        state.status.clear();
                        browse(&mut state);
                        repaint(hwnd);
                    } else if x >= edit_x && x < edit_x + edit_w {
                        state.editing = !state.editing;
                        state.status.clear();
                        repaint(hwnd);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(from) = state.drag {
                let x = (lp.0 & 0xFFFF) as i16 as i32;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(to) = item_at(x, y, state.items.len()) {
                    if to != from && from < state.items.len() && to < state.items.len() {
                        let item = state.items.remove(from);
                        state.items.insert(to, item);
                        state.drag = Some(to);
                        save_items(&state.items);
                        repaint(hwnd);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.drag.take().is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
                save_items(&state.items);
                state.status = "Reordered.".into();
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(i) = item_at(x, y, state.items.len()) {
                state.items.remove(i);
                save_items(&state.items);
                state.status = "Removed.".into();
                repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_ARROW),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    let _hwnd = run_window(WindowOpts {
        class: "ArcQuickLaunch",
        title: "Quick Launch",
        x,
        y,
        w: W,
        h: H,
        style: WS_POPUP | WS_VISIBLE,
        exstyle: WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        handler,
    });
}
