//! QR code studio: type or paste text and a branded code draws itself.
//! Style, corners (eyes), colour, background, logo and label are all live;
//! copy the image or save a 1200 px PNG / vector SVG.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use image::RgbaImage;
use qrcodegen::{QrCode, QrCodeEcc};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE};
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, SetForegroundWindow, IDC_ARROW, WM_CHAR, WM_CREATE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOPMOST,
    WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

use super::qr_render::{self, Background, Style};
use super::win::{
    adjust_for_client, center_on_work_area, dark_titlebar, handle_set_cursor, repaint, rgb,
    run_window, wide, Canvas, Handler, WindowOpts,
};
use crate::services::{clipboard, settings};

const W: i32 = 920;
const H: i32 = 620;
const ACCENT: u32 = 0x00FF_9F0A;
const LEFT: i32 = 28;
const LEFT_W: i32 = 430;
const RIGHT: i32 = 490;
const RIGHT_W: i32 = 402;
const CARD_Y: i32 = 88;
const CARD_H: i32 = 492;
const TEXT_Y: i32 = 88;
const FIELD_H: i32 = 40;
const STYLE_Y: i32 = 166;
const EYES_Y: i32 = 234;
const COLOR_Y: i32 = 302;
const BG_Y: i32 = 370;
const LOGO_Y: i32 = 438;
const BUTTON_Y: i32 = 512;
const BUTTON_H: i32 = 38;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Text,
    Label,
}

struct State {
    text: String,
    style: Style,
    logo_path: Option<PathBuf>,
    logo: Option<RgbaImage>,
    focus: Focus,
    status: String,
    canvas: Option<Canvas>,
}

fn settings_file() -> PathBuf {
    settings::app_dir().join("qr.txt")
}

fn unescape(s: &str) -> String {
    s.replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\\\", "\\")
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

impl State {
    fn load() -> Self {
        let mut s = Self {
            text: String::new(),
            style: Style::default(),
            logo_path: None,
            logo: None,
            focus: Focus::Text,
            status: String::new(),
            canvas: None,
        };
        let Ok(raw) = std::fs::read_to_string(settings_file()) else {
            return s;
        };
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('\t') else {
                continue;
            };
            let v = unescape(v);
            match k {
                "text" => s.text = v,
                "label" => s.style.label = v,
                "body" => {
                    if let Some((b, _)) = qr_render::BODIES.iter().find(|(_, n)| *n == v) {
                        s.style.body = *b;
                    }
                }
                "eyes" => {
                    if let Some((e, _)) = qr_render::EYES.iter().find(|(_, n)| *n == v) {
                        s.style.eyes = *e;
                    }
                }
                "background" => {
                    if let Some((b, _)) = qr_render::BACKGROUNDS.iter().find(|(_, n)| *n == v) {
                        s.style.background = *b;
                    }
                }
                "palette" => {
                    if let Some(i) = qr_render::PALETTES.iter().position(|(n, ..)| *n == v) {
                        s.style.palette = i;
                    }
                }
                "logo" if !v.is_empty() => s.set_logo(PathBuf::from(v)),
                _ => {}
            }
        }
        s
    }

    fn save(&self) {
        let body = qr_render::BODIES
            .iter()
            .find(|(b, _)| *b == self.style.body)
            .map_or("", |b| b.1);
        let eyes = qr_render::EYES
            .iter()
            .find(|(e, _)| *e == self.style.eyes)
            .map_or("", |e| e.1);
        let bg = qr_render::BACKGROUNDS
            .iter()
            .find(|(b, _)| *b == self.style.background)
            .map_or("", |b| b.1);
        let logo = self
            .logo_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let rows = [
            ("text", self.text.clone()),
            ("label", self.style.label.clone()),
            ("body", body.to_owned()),
            ("eyes", eyes.to_owned()),
            ("background", bg.to_owned()),
            (
                "palette",
                qr_render::PALETTES
                    .get(self.style.palette)
                    .map_or("", |p| p.0)
                    .to_owned(),
            ),
            ("logo", logo),
        ];
        let text: String = rows
            .iter()
            .map(|(k, v)| format!("{k}\t{}\n", escape(v)))
            .collect();
        let path = settings_file();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }

    fn set_logo(&mut self, path: PathBuf) {
        match qr_render::load_logo(&path) {
            Ok(img) => {
                self.logo = Some(img);
                self.logo_path = Some(path);
                self.status = "Logo added.".into();
            }
            Err(e) => self.status = e,
        }
    }

    fn qr(&self) -> Result<QrCode, String> {
        if self.text.trim().is_empty() {
            return Err("Paste a link or type some text to begin.".into());
        }
        let ecc = if self.logo.is_some() {
            QrCodeEcc::High
        } else {
            QrCodeEcc::Medium
        };
        QrCode::encode_text(&self.text, ecc).map_err(|_| "Too much text for one code.".into())
    }

    fn code_pixels(&self, size: u32) -> Result<(u32, u32, Vec<u8>), String> {
        let qr = self.qr()?;
        let mut img = super::qr_render::render(&qr, &self.style, self.logo.as_ref(), size);
        paint_label(&mut img, &self.style, size);
        Ok((img.width, img.height, img.rgba))
    }
}

/// Draws the style label straight into the RGBA image with GDI.
fn paint_label(img: &mut super::qr_render::Image, style: &Style, size: u32) {
    let Some(text) = style.label() else {
        return;
    };
    let band = size as f32 * 0.11;
    let cy = (size as f32 + band * 0.5).round() as i32;
    let px = ((size as f32 * 0.058).round() as i32).max(10);
    let Some(mask) = render_mask(text, px, 600) else {
        return;
    };
    let (mw, mh, alpha) = mask;
    let x0 = (img.width as i32 - mw) / 2;
    let y0 = cy - mh / 2;
    let color = style.colors().0;
    for y in 0..mh {
        for x in 0..mw {
            let a = alpha[(y * mw + x) as usize] as f32 / 255.0;
            if a <= 0.0 {
                continue;
            }
            let px_x = x0 + x;
            let px_y = y0 + y;
            if px_x < 0 || px_y < 0 || px_x >= img.width as i32 || px_y >= img.height as i32 {
                continue;
            }
            let i = ((px_y as u32 * img.width + px_x as u32) * 4) as usize;
            for k in 0..3 {
                img.rgba[i + k] =
                    (color[k] as f32 * a + img.rgba[i + k] as f32 * (1.0 - a)).round() as u8;
            }
            img.rgba[i + 3] = 255;
        }
    }
}

/// Renders a single line of text to a coverage mask (width, height, alpha).
fn render_mask(text: &str, px: i32, weight: u32) -> Option<(i32, i32, Vec<u8>)> {
    if px <= 0 {
        return None;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.0.is_null() {
            return None;
        }
        let w = px * text.chars().count().max(1) as i32 * 2 + 64;
        let h = px * 2 + 16;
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
            Ok(b) => b,
            Err(_) => {
                let _ = DeleteDC(dc);
                return None;
            }
        };
        let old = SelectObject(dc, HGDIOBJ(bmp.0));
        let font_width = wide("Segoe UI");
        let font = CreateFontW(
            -px,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH.0 as u32 | FF_DONTCARE.0 as u32,
            PCWSTR(font_width.as_ptr()),
        );
        let old_font = SelectObject(dc, HGDIOBJ(font.0));
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let wt = wide(text);
        let mut wt = wt;
        let n = wt.len().saturating_sub(1);
        let _ = DrawTextW(
            dc,
            &mut wt[..n],
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0;
        let mut max_y = 0;
        let mut alpha = vec![0u8; (w * h) as usize];
        if !bits.is_null() {
            let slice = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let a = slice[i].max(slice[i + 1]).max(slice[i + 2]);
                    alpha[(y * w + x) as usize] = a;
                    if a > 8 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
        }
        SelectObject(dc, old_font);
        let _ = DeleteObject(HGDIOBJ(font.0));
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(dc);
        if max_x <= min_x || max_y <= min_y {
            return Some((0, 0, Vec::new()));
        }
        let cw = max_x - min_x + 1;
        let ch = max_y - min_y + 1;
        let mut out = vec![0u8; (cw * ch) as usize];
        for y in 0..ch {
            for x in 0..cw {
                out[(y * cw + x) as usize] = alpha[((min_y + y) * w + min_x + x) as usize];
            }
        }
        Some((cw, ch, out))
    }
}

fn bgra_from_rgba(img: &[u8], opaque: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.len());
    for p in img.chunks_exact(4) {
        let a = p[3] as f32 / 255.0;
        let c = |v: u8| {
            if opaque {
                (v as f32 * a + 255.0 * (1.0 - a)).round() as u8
            } else {
                v
            }
        };
        out.extend_from_slice(&[c(p[2]), c(p[1]), c(p[0]), if opaque { 255 } else { p[3] }]);
    }
    out
}

fn pictures_dir() -> PathBuf {
    unsafe {
        SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|p| p.to_string().ok())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }
}

fn stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn copy_image(s: &mut State) {
    match s.code_pixels(1200) {
        Ok((w, h, rgba)) => {
            let bgra = bgra_from_rgba(&rgba, true);
            s.status = if clipboard::set_bgra(w as usize, h as usize, &bgra) {
                "Copied. Paste it anywhere.".into()
            } else {
                "Could not copy.".into()
            };
        }
        Err(e) => s.status = e,
    }
}

fn save_image(s: &mut State, svg_out: bool) {
    let dir = pictures_dir().join("QR codes");
    let ext = if svg_out { "svg" } else { "png" };
    let path = dir.join(format!("{} {}.{ext}", qr_render::slug(&s.text), stamp()));
    let res: Result<(), String> = (|| {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if svg_out {
            let qr = s.qr()?;
            let text = qr_render::svg(&qr, &s.style, s.logo.as_ref(), 1200);
            std::fs::write(&path, text).map_err(|e| e.to_string())
        } else {
            let (w, h, rgba) = s.code_pixels(1200)?;
            let img = RgbaImage::from_raw(w, h, rgba).ok_or("Bad image.")?;
            img.save(&path).map_err(|e| e.to_string())
        }
    })();
    s.status = match res {
        Ok(()) => format!("Saved {}", path.display()),
        Err(e) => format!("Could not save: {e}"),
    };
}

fn pick_file(title: &str) -> Option<PathBuf> {
    unsafe {
        let mut buf = vec![0u16; 1024];
        let filter_w: Vec<u16> = "Logo images\0*.png;*.jpg;*.jpeg;*.bmp\0All files\0*.*\0\0"
            .encode_utf16()
            .collect();
        let title_w = wide(title);
        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFile: PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            lpstrFilter: PCWSTR(filter_w.as_ptr()),
            lpstrTitle: PCWSTR(title_w.as_ptr()),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
        } else {
            let _ = CommDlgExtendedError();
            None
        }
    }
}

fn chip_rects(n: usize, y: i32, gap: i32) -> Vec<(i32, i32, i32, i32)> {
    let cw = (RIGHT_W - gap * (n as i32 - 1)) / n as i32;
    (0..n as i32)
        .map(|i| (RIGHT + i * (cw + gap), y, cw, 28))
        .collect()
}

fn paint(hwnd: HWND, s: &mut State) {
    if s.canvas.is_none() {
        s.canvas = Canvas::new(W, H);
    }
    let Some(c) = s.canvas.as_ref() else {
        return;
    };
    let bg = rgb(20, 21, 27);
    let card = rgb(30, 32, 40);
    let field = rgb(26, 28, 36);
    let fg = rgb(238, 240, 246);
    let muted = rgb(148, 154, 168);
    let faint = rgb(105, 111, 126);
    c.clear(bg);

    c.text_at("QR code", 28, 20, 22, true, fg);
    c.text_at(
        "Type or paste a link or any text. Pick a style, colour and corners; add a logo or label.",
        28,
        52,
        12,
        false,
        muted,
    );

    // Preview card.
    c.round_rect(
        LEFT,
        CARD_Y,
        LEFT_W,
        CARD_H,
        16,
        card,
        Some((rgb(55, 59, 72), 1)),
    );
    match s.code_pixels(352) {
        Ok((iw, ih, rgba)) => {
            let bgra = bgra_from_rgba(&rgba, true);
            let x = LEFT + (LEFT_W - iw as i32) / 2;
            let y = CARD_Y + (CARD_H - ih as i32) / 2;
            c.image(x, y, iw as i32, ih as i32, &bgra, iw as usize, ih as usize);
        }
        Err(e) => {
            c.text_center(
                "QR",
                LEFT,
                CARD_Y + CARD_H / 2 - 38,
                LEFT_W,
                40,
                32,
                true,
                faint,
            );
            c.text_center(
                &e,
                LEFT + 20,
                CARD_Y + CARD_H / 2 + 10,
                LEFT_W - 40,
                44,
                13,
                false,
                muted,
            );
        }
    }
    c.text_at(
        &format!("{} characters", s.text.chars().count()),
        LEFT + 16,
        CARD_Y + CARD_H - 26,
        11,
        false,
        faint,
    );

    // Text field.
    let focused_field = s.focus == Focus::Text;
    c.round_rect(
        RIGHT,
        TEXT_Y,
        RIGHT_W,
        FIELD_H,
        10,
        field,
        Some((
            if focused_field {
                ACCENT
            } else {
                rgb(62, 67, 81)
            },
            1,
        )),
    );
    if s.text.is_empty() {
        c.text_at(
            "Paste a link or type any text",
            RIGHT + 14,
            TEXT_Y + 12,
            13,
            false,
            faint,
        );
    } else {
        let shown = if s.text.chars().count() > 46 {
            s.text.chars().take(46).collect::<String>() + "…"
        } else {
            s.text.replace('\n', " ")
        };
        c.text_at(&shown, RIGHT + 14, TEXT_Y + 11, 13, false, fg);
    }
    c.glyph(
        "clipboard",
        RIGHT + RIGHT_W - 20,
        TEXT_Y + FIELD_H / 2,
        17,
        muted,
    );

    // Style chips.
    c.text_at("STYLE", RIGHT, STYLE_Y - 16, 10, true, muted);
    for (i, (b, name)) in qr_render::BODIES.iter().enumerate() {
        let r = chip_rects(qr_render::BODIES.len(), STYLE_Y, 6)[i];
        let sel = s.style.body == *b;
        c.round_rect(
            r.0,
            r.1,
            r.2,
            r.3,
            8,
            if sel { ACCENT } else { card },
            Some((if sel { ACCENT } else { rgb(58, 63, 77) }, 1)),
        );
        c.text_center(
            name,
            r.0,
            r.1,
            r.2,
            r.3,
            12,
            sel,
            if sel { rgb(20, 16, 8) } else { muted },
        );
    }
    // Corners (eyes).
    c.text_at("CORNERS", RIGHT, EYES_Y - 16, 10, true, muted);
    for (i, (e, name)) in qr_render::EYES.iter().enumerate() {
        let r = chip_rects(qr_render::EYES.len(), EYES_Y, 6)[i];
        let sel = s.style.eyes == *e;
        c.round_rect(
            r.0,
            r.1,
            r.2,
            r.3,
            8,
            if sel { ACCENT } else { card },
            Some((if sel { ACCENT } else { rgb(58, 63, 77) }, 1)),
        );
        c.text_center(
            name,
            r.0,
            r.1,
            r.2,
            r.3,
            12,
            sel,
            if sel { rgb(20, 16, 8) } else { muted },
        );
    }
    // Colour swatches.
    c.text_at("COLOR", RIGHT, COLOR_Y - 16, 10, true, muted);
    for (i, _) in qr_render::PALETTES.iter().enumerate() {
        let cx = RIGHT
            + (RIGHT_W / qr_render::PALETTES.len() as i32) * i as i32
            + RIGHT_W / qr_render::PALETTES.len() as i32 / 2;
        let cy = COLOR_Y + 14;
        let mut st = s.style.clone();
        st.palette = i;
        let (a, b) = st.colors();
        let col = rgb(a[0], a[1], a[2]);
        let rim = if s.style.palette == i {
            fg
        } else {
            rgb(b[0] / 2, b[1] / 2, b[2] / 2)
        };
        c.circle(
            cx,
            cy,
            if s.style.palette == i { 13 } else { 11 },
            col,
            Some((rim, if s.style.palette == i { 2 } else { 1 })),
        );
        if (a[0] as u32 + a[1] as u32 + a[2] as u32) < 120 {
            c.circle(cx + 5, cy - 5, 3, rgb(255, 255, 255), None);
        }
    }
    // Background chips.
    c.text_at("BACKGROUND", RIGHT, BG_Y - 16, 10, true, muted);
    for (i, (b, name)) in qr_render::BACKGROUNDS.iter().enumerate() {
        let r = chip_rects(qr_render::BACKGROUNDS.len(), BG_Y, 6)[i];
        let sel = s.style.background == *b;
        c.round_rect(
            r.0,
            r.1,
            r.2,
            r.3,
            8,
            if sel { ACCENT } else { card },
            Some((if sel { ACCENT } else { rgb(58, 63, 77) }, 1)),
        );
        c.text_center(
            name,
            r.0,
            r.1,
            r.2,
            r.3,
            12,
            sel,
            if sel { rgb(20, 16, 8) } else { muted },
        );
    }
    // Logo & label.
    c.text_at("LOGO AND LABEL", RIGHT, LOGO_Y - 16, 10, true, muted);
    let add_r = (RIGHT, LOGO_Y, 104, 36);
    c.round_rect(
        add_r.0,
        add_r.1,
        add_r.2,
        add_r.3,
        9,
        card,
        Some((rgb(68, 73, 88), 1)),
    );
    c.text_center(
        if s.logo.is_some() {
            "Change logo"
        } else {
            "Add logo"
        },
        add_r.0,
        add_r.1,
        add_r.2,
        add_r.3,
        12,
        false,
        fg,
    );
    let rm_r = (RIGHT + 112, LOGO_Y, 80, 36);
    c.round_rect(
        rm_r.0,
        rm_r.1,
        rm_r.2,
        rm_r.3,
        9,
        card,
        Some((rgb(50, 54, 67), 1)),
    );
    c.text_center(
        "Remove",
        rm_r.0,
        rm_r.1,
        rm_r.2,
        rm_r.3,
        12,
        false,
        if s.logo.is_some() { muted } else { faint },
    );
    let lr = (RIGHT + 200, LOGO_Y, RIGHT_W - 200, 36);
    let clear = s.style.background == Background::Clear;
    c.round_rect(
        lr.0,
        lr.1,
        lr.2,
        lr.3,
        9,
        field,
        Some((
            if s.focus == Focus::Label && !clear {
                ACCENT
            } else {
                rgb(58, 63, 77)
            },
            1,
        )),
    );
    if clear {
        c.text_at(
            "Labels need a background",
            lr.0 + 10,
            lr.1 + 11,
            11,
            false,
            faint,
        );
    } else if s.style.label.is_empty() {
        c.text_at(
            "Label, e.g. Scan to visit",
            lr.0 + 10,
            lr.1 + 11,
            11,
            false,
            faint,
        );
    } else {
        c.text_at(&s.style.label, lr.0 + 10, lr.1 + 10, 12, false, fg);
    }

    // Info line.
    let info = if !s.status.is_empty() {
        (s.status.clone(), rgb(120, 210, 150))
    } else {
        match s.qr() {
            Ok(qr) => (
                format!(
                    "Version {} · {}×{} modules · error correction {}",
                    qr.version().value(),
                    qr.size(),
                    qr.size(),
                    match qr.error_correction_level() {
                        QrCodeEcc::Low => "L",
                        QrCodeEcc::Medium => "M",
                        QrCodeEcc::Quartile => "Q",
                        QrCodeEcc::High => "H",
                    }
                ),
                faint,
            ),
            Err(e) => (e, faint),
        }
    };
    let shown_info = if info.0.chars().count() > 68 {
        info.0.chars().take(68).collect::<String>() + "…"
    } else {
        info.0
    };
    c.text_at(&shown_info, RIGHT + 2, BUTTON_Y - 24, 11, false, info.1);

    // Export buttons.
    let bw = (RIGHT_W - 16) / 3;
    let ready = s.qr().is_ok();
    let buttons = [("Copy", true), ("PNG", false), ("SVG", false)];
    for (i, (label, primary)) in buttons.iter().enumerate() {
        let r = (RIGHT + i as i32 * (bw + 8), BUTTON_Y, bw, BUTTON_H);
        let fill = if *primary { ACCENT } else { card };
        c.round_rect(
            r.0,
            r.1,
            r.2,
            r.3,
            10,
            fill,
            Some((if *primary { ACCENT } else { rgb(68, 73, 88) }, 1)),
        );
        let color = if !ready {
            faint
        } else if *primary {
            rgb(20, 16, 8)
        } else {
            fg
        };
        c.text_center(label, r.0, r.1, r.2, r.3, 13, *primary, color);
    }
    c.text_at(
        "Esc close · Ctrl+V paste · Click a swatch or chip",
        28,
        592,
        11,
        false,
        faint,
    );
    c.paint(hwnd);
}

fn pick_logo(s: &mut State) {
    if let Some(path) = pick_file("Choose a logo (PNG, JPG or BMP)") {
        s.set_logo(path);
        s.save();
    }
}

/// Opens the QR code studio.
pub fn open() {
    let mut state = State::load();
    if state.text.is_empty() {
        if let Some(t) = clipboard::paste() {
            let t = t.trim().to_string();
            if t.chars().count() < 600 {
                state.text = t;
            }
        }
    }
    let (cw, ch) = adjust_for_client(
        W,
        H,
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
        WS_EX_APPWINDOW | WS_EX_TOPMOST,
    );
    let (x, y) = center_on_work_area(cw, ch);
    let handler: Handler = Box::new(move |hwnd, msg, wp, lp| match msg {
        WM_CREATE => {
            dark_titlebar(hwnd);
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
            let clear_bg = state.style.background == Background::Clear;
            let field = match state.focus {
                Focus::Text => &mut state.text,
                Focus::Label => {
                    if clear_bg {
                        repaint(hwnd);
                        return LRESULT(0);
                    }
                    &mut state.style.label
                }
            };
            if ch == '\r' || ch == '\n' {
                if state.focus == Focus::Text {
                    field.push('\n');
                }
            } else if ch == '\u{8}' {
                field.pop();
            } else if !ch.is_control() {
                if field.chars().count() < 1200 {
                    field.push(ch);
                }
                state.status.clear();
            }
            state.save();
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
            } else if key == 0x56 && ctrl {
                if let Some(t) = clipboard::paste() {
                    match state.focus {
                        Focus::Text => {
                            if state.text.chars().count() + t.chars().count() < 1200 {
                                state.text.push_str(t.trim());
                            }
                        }
                        Focus::Label => {
                            if state.style.background != Background::Clear {
                                state.style.label.push_str(t.trim());
                            }
                        }
                    }
                    state.status.clear();
                    state.save();
                    repaint(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let inside =
                |r: (i32, i32, i32, i32)| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
            if inside((RIGHT, TEXT_Y, RIGHT_W - 36, FIELD_H)) {
                state.focus = Focus::Text;
            } else if inside((RIGHT + RIGHT_W - 36, TEXT_Y, 36, FIELD_H)) {
                if let Some(t) = clipboard::paste() {
                    state.text = t.trim().to_string();
                    state.status.clear();
                    state.save();
                }
            } else if inside((RIGHT + 200, LOGO_Y, RIGHT_W - 200, 36))
                && state.style.background != Background::Clear
            {
                state.focus = Focus::Label;
            } else if inside((RIGHT, LOGO_Y, 104, 36)) {
                pick_logo(&mut state);
            } else if inside((RIGHT + 112, LOGO_Y, 80, 36)) {
                if state.logo.is_some() {
                    state.logo = None;
                    state.logo_path = None;
                    state.status = "Logo removed.".into();
                    state.save();
                }
            } else {
                let mut hit = false;
                for (i, (b, _)) in qr_render::BODIES.iter().enumerate() {
                    if inside(chip_rects(qr_render::BODIES.len(), STYLE_Y, 6)[i]) {
                        state.style.body = *b;
                        hit = true;
                    }
                }
                for (i, (e, _)) in qr_render::EYES.iter().enumerate() {
                    if inside(chip_rects(qr_render::EYES.len(), EYES_Y, 6)[i]) {
                        state.style.eyes = *e;
                        hit = true;
                    }
                }
                for i in 0..qr_render::PALETTES.len() {
                    let step = RIGHT_W / qr_render::PALETTES.len() as i32;
                    if inside((RIGHT + step * i as i32, COLOR_Y - 4, step, 36)) {
                        state.style.palette = i;
                        hit = true;
                    }
                }
                for (i, (b, _)) in qr_render::BACKGROUNDS.iter().enumerate() {
                    if inside(chip_rects(qr_render::BACKGROUNDS.len(), BG_Y, 6)[i]) {
                        state.style.background = *b;
                        hit = true;
                    }
                }
                if hit {
                    state.status.clear();
                    state.save();
                } else {
                    let bw = (RIGHT_W - 16) / 3;
                    if inside((RIGHT, BUTTON_Y, bw, BUTTON_H)) {
                        copy_image(&mut state);
                    } else if inside((RIGHT + bw + 8, BUTTON_Y, bw, BUTTON_H)) {
                        if state.qr().is_ok() {
                            save_image(&mut state, false);
                        }
                    } else if inside((RIGHT + 2 * (bw + 8), BUTTON_Y, bw, BUTTON_H)) {
                        if state.qr().is_ok() {
                            save_image(&mut state, true);
                        }
                    }
                }
            }
            repaint(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => handle_set_cursor(lp, IDC_ARROW),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    });
    run_window(WindowOpts {
        class: "ArcQrCode",
        title: "QR code — Arc",
        x,
        y,
        w: cw,
        h: ch,
        style: WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
        exstyle: WS_EX_APPWINDOW | WS_EX_TOPMOST,
        handler,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_and_label_paint_ink_into_the_image() {
        let (w, h, mask) = render_mask("Scan me", 24, 600).expect("mask");
        assert!(w > 10 && h > 10);
        assert!(mask.iter().any(|&a| a > 200));
        let mut img = super::super::qr_render::Image {
            width: 320,
            height: 340,
            rgba: vec![255; 320 * 340 * 4],
        };
        let style = Style {
            label: "Scan me".into(),
            ..Style::default()
        };
        paint_label(&mut img, &style, 300);
        assert!(img
            .rgba
            .chunks_exact(4)
            .any(|p| p[0] < 240 || p[1] < 240 || p[2] < 240));
    }
}
