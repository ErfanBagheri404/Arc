//! Windows OCR (`Windows.Media.Ocr`) on a captured frame.
//!
//! The engine is the same one PowerToys Text Extractor uses. Small
//! selections are upscaled and padded before recognition, because the
//! engine is tuned for text larger than most UI fonts and drops glyphs that
//! touch the image edge.

use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use super::capture::Frame;

const UPSCALE_BELOW: u32 = 1200;
const MAX_UPSCALE: u32 = 3;
const PADDING: u32 = 24;

#[derive(Clone, Debug, Default)]
pub struct OcrWord {
    pub text: String,
    pub line: usize,
    /// `(x, y, width, height)` in the source frame's pixels.
    pub rect: (f32, f32, f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct OcrText {
    pub lines: Vec<String>,
    pub words: Vec<OcrWord>,
    pub language: String,
}

impl OcrText {
    pub fn joined(&self, single_line: bool) -> String {
        self.lines.join(if single_line { " " } else { "\r\n" })
    }

    pub fn plain(&self) -> String {
        self.lines.join("\n")
    }
}

struct Prepared {
    w: u32,
    h: u32,
    bgra: Vec<u8>,
    pad: u32,
    sx: f32,
    sy: f32,
}

fn upscale_factor(w: u32, h: u32, max: u32) -> u32 {
    let long = w.max(h).max(1);
    if long >= UPSCALE_BELOW {
        return 1;
    }
    let want = UPSCALE_BELOW.div_ceil(long).clamp(1, MAX_UPSCALE);
    let fits = (max.saturating_sub(2 * PADDING) / long).max(1);
    want.min(fits)
}

fn padding(max: u32) -> u32 {
    PADDING.min(max.saturating_sub(1) / 2)
}

fn border_color(img: &image::RgbImage) -> [u8; 3] {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return [255, 255, 255];
    }
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    let mut add = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        for (s, c) in sum.iter_mut().zip(p) {
            *s += u64::from(c);
        }
        n += 1;
    };
    for x in 0..w {
        add(x, 0);
        if h > 1 {
            add(x, h - 1);
        }
    }
    for y in 1..h.saturating_sub(1) {
        add(0, y);
        if w > 1 {
            add(w - 1, y);
        }
    }
    let avg = |i: usize| (sum[i] / n.max(1)) as u8;
    [avg(0), avg(1), avg(2)]
}

fn prepare(frame: &Frame, max: u32) -> Option<Prepared> {
    if max == 0 || frame.w == 0 || frame.h == 0 || frame.bgra.len() != frame.w * frame.h * 4 {
        return None;
    }
    let factor = upscale_factor(frame.w as u32, frame.h as u32, max);
    let pad = padding(max);
    let rgb = image::RgbImage::from_raw(frame.w as u32, frame.h as u32, frame.to_rgb())?;
    let mut img = image::DynamicImage::ImageRgb8(rgb);
    let room = max.saturating_sub(2 * pad).max(1);
    if factor > 1 {
        img = img.resize_exact(
            frame.w as u32 * factor,
            frame.h as u32 * factor,
            image::imageops::FilterType::Triangle,
        );
    } else if img.width().max(img.height()) > room {
        img = img.resize(room, room, image::imageops::FilterType::Triangle);
    }
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let fill = border_color(&rgb);
    let (pw, ph) = (w + 2 * pad, h + 2 * pad);
    let mut bgra = vec![0u8; (pw * ph * 4) as usize];
    for (x, y, p) in rgb.enumerate_pixels() {
        let i = (((y + pad) * pw + x + pad) * 4) as usize;
        bgra[i] = p[2];
        bgra[i + 1] = p[1];
        bgra[i + 2] = p[0];
        bgra[i + 3] = 255;
    }
    for y in 0..ph {
        for x in 0..pw {
            if x >= pad && x < w + pad && y >= pad && y < h + pad {
                continue;
            }
            let i = ((y * pw + x) * 4) as usize;
            bgra[i] = fill[2];
            bgra[i + 1] = fill[1];
            bgra[i + 2] = fill[0];
            bgra[i + 3] = 255;
        }
    }
    Some(Prepared {
        w: pw,
        h: ph,
        bgra,
        pad,
        sx: (pw - 2 * pad) as f32 / frame.w.max(1) as f32,
        sy: (ph - 2 * pad) as f32 / frame.h.max(1) as f32,
    })
}

/// Reads the text in `frame` with the user's first available OCR language.
pub fn recognize(frame: &Frame) -> Option<OcrText> {
    unsafe {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok()?;
        let tag = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string())
            .unwrap_or_default();
        let max = OcrEngine::MaxImageDimension().unwrap_or(10_000);
        let prepared = prepare(frame, max)?;
        let writer = DataWriter::new().ok()?;
        writer.WriteBytes(&prepared.bgra).ok()?;
        let buffer = writer.DetachBuffer().ok()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            prepared.w as i32,
            prepared.h as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .ok()?;
        let result = engine.RecognizeAsync(&bitmap).ok()?.join().ok()?;

        let pad = prepared.pad as f32;
        let mut lines = Vec::new();
        let mut words = Vec::new();
        for line in result.Lines().ok()? {
            let text = line.Text().ok()?.to_string();
            if text.trim().is_empty() {
                continue;
            }
            for word in line.Words().ok()? {
                let r = word.BoundingRect().ok()?;
                words.push(OcrWord {
                    text: word.Text().ok()?.to_string(),
                    line: lines.len(),
                    rect: (
                        (r.X - pad) / prepared.sx,
                        (r.Y - pad) / prepared.sy,
                        r.Width / prepared.sx,
                        r.Height / prepared.sy,
                    ),
                });
            }
            lines.push(text);
        }
        Some(OcrText {
            lines,
            words,
            language: tag,
        })
    }
}

/// Installed OCR languages, as BCP-47 tags.
pub fn languages() -> Vec<String> {
    unsafe {
        OcrEngine::AvailableRecognizerLanguages()
            .map(|list| {
                list.into_iter()
                    .filter_map(|l| l.LanguageTag().ok().map(|t| t.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[allow(dead_code)]
fn _keep(_: Language, _: HSTRING) {}
