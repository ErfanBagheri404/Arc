//! Which installed font does a selection look like?
//!
//! There is no font recognizer in Windows, so this does it the plain way:
//! the selection becomes an ink map, the line with the most ink is OCR'd,
//! and that text is drawn in every installed family and compared by
//! normalized cross-correlation. A web font that is not installed comes
//! back as its closest installed look-alike.

use windows::Win32::Foundation::{COLORREF, LPARAM, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontIndirectW, DeleteDC, DeleteObject, DrawTextW,
    EnumFontFamiliesExW, GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET, DIB_RGB_COLORS,
    DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, FW_BOLD, FW_NORMAL, LOGFONTW, SYMBOL_CHARSET,
    TEXTMETRICW, TRANSPARENT,
};

use super::capture::{Frame, RectI};
use super::ocr;

const NORM_H: u32 = 40;
const MAX_NORM_W: u32 = 900;
const INK: f32 = 0.35;
const RENDER_PX: i32 = 64;
const MAX_CHARS: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
}

impl FontStyle {
    pub fn label(self) -> &'static str {
        match self {
            FontStyle::Regular => "Regular",
            FontStyle::Bold => "Bold",
            FontStyle::Italic => "Italic",
        }
    }
}

#[derive(Clone, Debug)]
pub struct FontMatch {
    pub family: String,
    pub style: FontStyle,
    pub score: f32,
}

#[derive(Clone, Debug)]
pub struct Detection {
    pub text: String,
    pub matches: Vec<FontMatch>,
    pub sample: Frame,
}

fn ink_map(frame: &Frame) -> Option<Vec<f32>> {
    let (w, h) = (frame.w, frame.h);
    if w < 4 || h < 4 || frame.bgra.len() != w * h * 4 {
        return None;
    }
    let lum = |p: &[u8]| 0.299 * p[2] as f32 + 0.587 * p[1] as f32 + 0.114 * p[0] as f32;
    let mut border = Vec::with_capacity(2 * (w + h));
    for x in 0..w {
        border.push(lum(&frame.bgra[x * 4..x * 4 + 4]));
        border.push(lum(
            &frame.bgra[((h - 1) * w + x) * 4..((h - 1) * w + x) * 4 + 4]
        ));
    }
    for y in 1..h - 1 {
        border.push(lum(&frame.bgra[(y * w) * 4..(y * w) * 4 + 4]));
        border.push(lum(
            &frame.bgra[(y * w + w - 1) * 4..(y * w + w - 1) * 4 + 4]
        ));
    }
    border.sort_by(f32::total_cmp);
    let bg = border[border.len() / 2];
    let mut ink: Vec<f32> = frame
        .bgra
        .chunks_exact(4)
        .map(|p| (lum(p) - bg).abs())
        .collect();
    let max = ink.iter().copied().fold(0.0, f32::max);
    if max < 40.0 {
        return None;
    }
    for v in &mut ink {
        *v = (*v / max).clamp(0.0, 1.0);
    }
    Some(ink)
}

fn line_bands(ink: &[f32], w: usize, h: usize) -> Vec<(usize, usize)> {
    if w == 0 || h == 0 || ink.len() < w * h {
        return Vec::new();
    }
    let inked: Vec<bool> = (0..h)
        .map(|y| ink[y * w..(y + 1) * w].iter().any(|&v| v > INK))
        .collect();
    let mut bands: Vec<(usize, usize)> = Vec::new();
    let mut y = 0;
    while y < h {
        if !inked[y] {
            y += 1;
            continue;
        }
        let top = y;
        while y < h && inked[y] {
            y += 1;
        }
        match bands.last_mut() {
            Some(last) if top - last.1 <= 2 => last.1 = y,
            _ => bands.push((top, y)),
        }
    }
    bands
}

fn ink_bbox(ink: &[f32], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    if w == 0 || h == 0 || ink.len() < w * h {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if ink[y * w + x] > INK {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

fn to_gray(
    ink: &[f32],
    w: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) -> image::GrayImage {
    image::GrayImage::from_fn((x1 - x0) as u32, (y1 - y0) as u32, |x, y| {
        let v = ink[(y0 + y as usize) * w + x0 + x as usize];
        image::Luma([(v * 255.0).round() as u8])
    })
}

fn normalize(img: &image::GrayImage, width: u32) -> image::GrayImage {
    let width = width.max(1);
    if img.width() == 0 || img.height() == 0 {
        return image::GrayImage::new(width, NORM_H);
    }
    image::imageops::resize(img, width, NORM_H, image::imageops::FilterType::Triangle)
}

fn correlation(a: &image::GrayImage, b: &image::GrayImage) -> f32 {
    if a.dimensions() != b.dimensions() {
        return 0.0;
    }
    let n = a.as_raw().len();
    if n == 0 {
        return 0.0;
    }
    let (a, b) = (&a.as_raw()[..n], &b.as_raw()[..n]);
    let mean = |s: &[u8]| s.iter().map(|&v| f64::from(v)).sum::<f64>() / n as f64;
    let (ma, mb) = (mean(a), mean(b));
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (&x, &y) in a.iter().zip(b) {
        let (dx, dy) = (f64::from(x) - ma, f64::from(y) - mb);
        cov += dx * dy;
        va += dx * dx;
        vb += dy * dy;
    }
    if va <= 0.0 || vb <= 0.0 {
        return 0.0;
    }
    (cov / (va * vb).sqrt()) as f32
}

/// Installed font families that can draw text.
pub fn families() -> Vec<String> {
    unsafe extern "system" fn collect(
        lf: *const LOGFONTW,
        _tm: *const TEXTMETRICW,
        _kind: u32,
        out: LPARAM,
    ) -> i32 {
        unsafe {
            let lf = &*lf;
            let names = &mut *(out.0 as *mut Vec<String>);
            if lf.lfCharSet != SYMBOL_CHARSET {
                let len = lf.lfFaceName.iter().position(|&c| c == 0).unwrap_or(32);
                let name = String::from_utf16_lossy(&lf.lfFaceName[..len]);
                if !name.is_empty() && !name.starts_with('@') {
                    names.push(name);
                }
            }
        }
        1
    }
    let mut names: Vec<String> = Vec::new();
    let lf = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    unsafe {
        let dc = CreateCompatibleDC(None);
        EnumFontFamiliesExW(
            dc,
            &lf,
            Some(collect),
            LPARAM(&mut names as *mut Vec<String> as isize),
            0,
        );
        let _ = DeleteDC(dc);
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

fn render(text: &[u16], family: &str, style: FontStyle) -> Option<image::GrayImage> {
    let mut face = [0u16; 32];
    for (d, s) in face.iter_mut().take(31).zip(family.encode_utf16()) {
        *d = s;
    }
    let lf = LOGFONTW {
        lfHeight: -RENDER_PX,
        lfWeight: if style == FontStyle::Bold {
            FW_BOLD.0 as i32
        } else {
            FW_NORMAL.0 as i32
        },
        lfItalic: u8::from(style == FontStyle::Italic),
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: ANTIALIASED_QUALITY,
        lfFaceName: face,
        ..Default::default()
    };
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.0.is_null() {
            return None;
        }
        let font = CreateFontIndirectW(&lf);
        if font.0.is_null() {
            let _ = DeleteDC(dc);
            return None;
        }
        let old_font = SelectObject(dc, font.into());
        let mut extent = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, text, &mut extent);
        let margin = RENDER_PX / 2;
        let (bw, bh) = (extent.cx + 2 * margin, extent.cy + 2 * margin);
        if extent.cx <= 0 || bw > 8000 || bh <= 0 {
            SelectObject(dc, old_font);
            let _ = DeleteObject(font.into());
            let _ = DeleteDC(dc);
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bw,
                biHeight: -bh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) if !bits.is_null() => b,
            _ => {
                SelectObject(dc, old_font);
                let _ = DeleteObject(font.into());
                let _ = DeleteDC(dc);
                return None;
            }
        };
        let old_bitmap = SelectObject(dc, bitmap.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut rect = RECT {
            left: margin,
            top: margin,
            right: bw - margin,
            bottom: bh - margin,
        };
        let mut copy = text.to_vec();
        DrawTextW(
            dc,
            &mut copy,
            &mut rect,
            DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
        );
        let buf = std::slice::from_raw_parts(bits.cast::<u32>(), (bw * bh) as usize);
        let ink: Vec<f32> = buf
            .iter()
            .map(|&p| ((p >> 8) & 0xFF) as f32 / 255.0)
            .collect();
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(bitmap.into());
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        let (w, h) = (bw as usize, bh as usize);
        let bbox = ink_bbox(&ink, w, h)?;
        Some(to_gray(&ink, w, bbox))
    }
}

/// Finds the installed fonts that look most like the text in `frame`.
pub fn detect(frame: &Frame, top: usize) -> Result<Detection, String> {
    let ink = ink_map(frame).ok_or("No text in the selection.")?;
    let (w, h) = (frame.w, frame.h);

    let (top_y, bottom_y) = line_bands(&ink, w, h)
        .into_iter()
        .max_by(|a, b| {
            let mass = |(t, b): (usize, usize)| ink[t * w..b * w].iter().sum::<f32>();
            mass(*a).total_cmp(&mass(*b))
        })
        .ok_or("No text in the selection.")?;
    let band = &ink[top_y * w..bottom_y * w];
    let (x0, y0, x1, y1) =
        ink_bbox(band, w, bottom_y - top_y).ok_or("No text in the selection.")?;
    if y1 - y0 < 6 {
        return Err("Text is too small to compare.".into());
    }
    let line_box = (x0, top_y + y0, x1, top_y + y1);

    let pad = (y1 - y0) / 2;
    let sx0 = x0.saturating_sub(pad);
    let sx1 = (x1 + pad).min(w);
    let sy0 = (top_y + y0).saturating_sub(pad);
    let sy1 = (top_y + y1 + pad).min(h);
    let rect = RectI {
        x: frame.x + sx0 as i32,
        y: frame.y + sy0 as i32,
        w: (sx1 - sx0) as i32,
        h: (sy1 - sy0) as i32,
    };
    let sample = frame.crop(rect).ok_or("No text in the selection.")?;

    let mut read = ocr::recognize(&sample).unwrap_or_default();
    if read.lines.iter().all(|l| l.trim().is_empty()) {
        if let Some(whole) = ocr::recognize(frame) {
            read = whole;
        }
    }
    let text = read
        .lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .max_by_key(|l| l.trim().chars().count())
        .map(|l| l.trim().to_owned())
        .ok_or("Could not read the text in the selection.")?;

    let line = to_gray(&ink, w, line_box);
    let aspect = line.width() as f32 / line.height().max(1) as f32;
    let norm_w = ((aspect * NORM_H as f32).round() as u32).clamp(8, MAX_NORM_W);
    let target = normalize(&line, norm_w);
    let chars: Vec<char> = text.chars().collect();
    let used: String = if chars.len() > MAX_CHARS {
        chars[..MAX_CHARS]
            .iter()
            .collect::<String>()
            .trim_end()
            .to_owned()
    } else {
        text.clone()
    };
    let wide: Vec<u16> = used.encode_utf16().collect();
    let fams = families();
    let styles = [FontStyle::Regular, FontStyle::Bold, FontStyle::Italic];
    let jobs: Vec<(&str, FontStyle)> = fams
        .iter()
        .flat_map(|f| styles.iter().map(move |&s| (f.as_str(), s)))
        .collect();
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let chunk = jobs.len().div_ceil(threads).max(1);
    let scored: Vec<FontMatch> = std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .chunks(chunk)
            .map(|part| {
                let (wide, target) = (&wide, &target);
                s.spawn(move || {
                    part.iter()
                        .filter_map(|&(family, style)| {
                            let img = render(wide, family, style)?;
                            let a = img.width() as f32 / img.height() as f32;
                            let fit = (a.min(aspect) / a.max(aspect)).powi(2);
                            let corr = correlation(&normalize(&img, target.width()), target);
                            Some(FontMatch {
                                family: family.to_owned(),
                                style,
                                score: (corr.max(0.0) * fit).clamp(0.0, 1.0),
                            })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    let mut best: Vec<FontMatch> = Vec::new();
    let mut sorted = scored;
    sorted.sort_by(|a, b| b.score.total_cmp(&a.score));
    for m in sorted {
        if !best
            .iter()
            .any(|k| k.family.eq_ignore_ascii_case(&m.family))
        {
            best.push(m);
        }
    }
    if best.is_empty() {
        return Err("No installed font could draw this text.".into());
    }
    best.truncate(top);
    Ok(Detection {
        text,
        matches: best,
        sample,
    })
}
