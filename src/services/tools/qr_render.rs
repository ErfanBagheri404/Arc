//! QR code: turns a link (or any text) into a branded QR code.
//!
//! Paste a link and the code draws itself as you type. Pick how its modules
//! look (dots, liquid blobs, round lines, rounded or square), how the three
//! corner eyes look, a color or gradient and a background, put your logo
//! in the middle and a label under it. Copy it as an image, save it as PNG
//! or SVG, or drag the preview straight into another app.
//!
//! The preview is the exported image itself, rendered at screen resolution
//! by the same anti-aliased rasterizer, so what you see is what you get.
//! Codes use error correction Medium, or High when a logo covers the middle
//! (High survives 30% of the code missing). Ctrl+Alt+Q makes a code from
//! the clipboard.

use image::RgbaImage;
use qrcodegen::QrCode;

/// Quiet zone around the code, in modules.
pub const QUIET: f32 = 3.0;
/// Share of the code's width the logo plate covers.
pub const LOGO_SHARE: f32 = 0.24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Dots,
    Liquid,
    Lines,
    Rounded,
    Square,
}

pub const BODIES: [(Body, &str); 5] = [
    (Body::Dots, "Dots"),
    (Body::Liquid, "Liquid"),
    (Body::Lines, "Lines"),
    (Body::Rounded, "Rounded"),
    (Body::Square, "Square"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eyes {
    Round,
    Circle,
    Leaf,
    Square,
}

pub const EYES: [(Eyes, &str); 4] = [
    (Eyes::Round, "Round"),
    (Eyes::Circle, "Circle"),
    (Eyes::Leaf, "Leaf"),
    (Eyes::Square, "Square"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    White,
    Cream,
    Night,
    Clear,
}

pub const BACKGROUNDS: [(Background, &str); 4] = [
    (Background::White, "White"),
    (Background::Cream, "Cream"),
    (Background::Night, "Night"),
    (Background::Clear, "Clear"),
];

impl Background {
    pub fn rgb(self) -> Option<[u8; 3]> {
        match self {
            Background::White => Some([255, 255, 255]),
            Background::Cream => Some([255, 248, 236]),
            Background::Night => Some([17, 19, 24]),
            Background::Clear => None,
        }
    }
}

/// Gradient stops; equal stops are a solid color. The accent palette is
/// filled in from the theme.
pub const PALETTES: [(&str, [u8; 3], [u8; 3]); 6] = [
    ("Ink", [17, 17, 20], [17, 17, 20]),
    ("Accent", [0, 0, 0], [0, 0, 0]),
    ("Violet", [124, 58, 237], [219, 39, 119]),
    ("Ocean", [6, 182, 212], [37, 99, 235]),
    ("Forest", [16, 185, 129], [6, 95, 70]),
    ("Sunset", [245, 158, 11], [225, 29, 72]),
];
const ACCENT: usize = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub body: Body,
    pub eyes: Eyes,
    pub palette: usize,
    pub background: Background,
    pub label: String,
    pub accent: [u8; 3],
}

impl Default for Style {
    fn default() -> Self {
        Self {
            body: Body::Liquid,
            eyes: Eyes::Round,
            palette: 2,
            background: Background::White,
            label: String::new(),
            accent: [124, 92, 255],
        }
    }
}

impl Style {
    /// Gradient stops for the code on this background.
    pub fn colors(&self) -> ([u8; 3], [u8; 3]) {
        let (_, a, b) = PALETTES[self.palette.min(PALETTES.len() - 1)];
        if self.palette == ACCENT {
            return (
                self.accent,
                [
                    (self.accent[0] as f32 * 0.65).round() as u8,
                    (self.accent[1] as f32 * 0.65).round() as u8,
                    (self.accent[2] as f32 * 0.65).round() as u8,
                ],
            );
        }
        if self.palette == 0 && self.background == Background::Night {
            return ([244, 244, 246], [244, 244, 246]);
        }
        (a, b)
    }

    /// The label is drawn only on an opaque background.
    pub fn label(&self) -> Option<&str> {
        let l = self.label.trim();
        (!l.is_empty() && self.background != Background::Clear).then_some(l)
    }
}

// ------------------------------------------------------------- geometry

/// A shape in module units, origin at the code's top-left module.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape2 {
    /// Rounded rectangle; corner radii top-left, top-right, bottom-right,
    /// bottom-left.
    Rect {
        min: [f32; 2],
        max: [f32; 2],
        r: [f32; 4],
    },
    Circle {
        c: [f32; 2],
        r: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Prim {
    shape: Shape2,
    /// Cuts out of what is drawn before it (the eye rings).
    hole: bool,
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32, r: [f32; 4]) -> Shape2 {
    Shape2::Rect {
        min: [x0, y0],
        max: [x1, y1],
        r,
    }
}

impl Shape2 {
    fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        match *self {
            Shape2::Rect { min, max, .. } => (min, max),
            Shape2::Circle { c, r } => ([c[0] - r, c[1] - r], [c[0] + r, c[1] + r]),
        }
    }

    /// Signed distance from `p` (negative inside).
    fn distance(&self, p: [f32; 2]) -> f32 {
        match *self {
            Shape2::Circle { c, r } => ((p[0] - c[0]).hypot(p[1] - c[1])) - r,
            Shape2::Rect { min, max, r } => {
                let hx = (max[0] - min[0]) * 0.5;
                let hy = (max[1] - min[1]) * 0.5;
                let qx = p[0] - (min[0] + hx);
                let qy = p[1] - (min[1] + hy);
                let rr = match (qx >= 0.0, qy >= 0.0) {
                    (false, false) => r[0],
                    (true, false) => r[1],
                    (true, true) => r[2],
                    (false, true) => r[3],
                }
                .min(hx)
                .min(hy);
                let dx = qx.abs() - hx + rr;
                let dy = qy.abs() - hy + rr;
                let outside = dx.max(0.0).hypot(dy.max(0.0));
                outside + dx.max(dy).min(0.0) - rr
            }
        }
    }
}

/// Where the three finder patterns ("eyes") sit, top-left corners.
fn eye_origins(n: i32) -> [(i32, i32); 3] {
    [(0, 0), (n - 7, 0), (0, n - 7)]
}

fn in_eye(n: i32, x: i32, y: i32) -> bool {
    eye_origins(n)
        .iter()
        .any(|&(ex, ey)| x >= ex && x < ex + 7 && y >= ey && y < ey + 7)
}

/// The logo plate, in module units (min, side).
fn plate(n: i32) -> ([f32; 2], f32) {
    let side = (n as f32 * LOGO_SHARE).round() + 1.0;
    let c = n as f32 * 0.5;
    ([c - side * 0.5, c - side * 0.5], side)
}

/// The code as shapes. `logo` clears the modules under the plate.
fn shapes(qr: &QrCode, body: Body, eyes: Eyes, logo: bool) -> Vec<Prim> {
    let n = qr.size();
    let (pmin, side) = plate(n);
    let cleared = |x: i32, y: i32| {
        logo && (x as f32 + 1.0) > pmin[0]
            && (x as f32) < pmin[0] + side
            && (y as f32 + 1.0) > pmin[1]
            && (y as f32) < pmin[1] + side
    };
    let dark = |x: i32, y: i32| {
        x >= 0
            && y >= 0
            && x < n
            && y < n
            && qr.get_module(x, y)
            && !in_eye(n, x, y)
            && !cleared(x, y)
    };
    let mut out = Vec::new();
    let mut push = |shape: Shape2| out.push(Prim { shape, hole: false });
    for y in 0..n {
        for x in 0..n {
            if !dark(x, y) {
                continue;
            }
            let (fx, fy) = (x as f32, y as f32);
            match body {
                Body::Dots => push(Shape2::Circle {
                    c: [fx + 0.5, fy + 0.5],
                    r: 0.43,
                }),
                Body::Liquid => {
                    let free = |dx: i32, dy: i32| !dark(x + dx, y) && !dark(x, y + dy);
                    let r = |dx, dy| if free(dx, dy) { 0.5 } else { 0.0 };
                    push(rect(
                        fx,
                        fy,
                        fx + 1.0,
                        fy + 1.0,
                        [r(-1, -1), r(1, -1), r(1, 1), r(-1, 1)],
                    ));
                }
                Body::Lines => {
                    // One capsule per vertical run, started at its top.
                    if dark(x, y - 1) {
                        continue;
                    }
                    let mut end = y;
                    while dark(x, end + 1) {
                        end += 1;
                    }
                    push(rect(
                        fx + 0.14,
                        fy + 0.07,
                        fx + 0.86,
                        end as f32 + 0.93,
                        [0.36; 4],
                    ));
                }
                Body::Rounded => push(rect(fx + 0.06, fy + 0.06, fx + 0.94, fy + 0.94, [0.3; 4])),
                Body::Square => push(rect(fx, fy, fx + 1.0, fy + 1.0, [0.0; 4])),
            }
        }
    }
    for (ex, ey) in eye_origins(n) {
        let (x, y) = (ex as f32, ey as f32);
        let ring = |inset: f32, r: [f32; 4]| {
            rect(x + inset, y + inset, x + 7.0 - inset, y + 7.0 - inset, r)
        };
        let (outer, hole, pupil) = match eyes {
            Eyes::Round => (
                ring(0.0, [2.4; 4]),
                ring(1.0, [1.6; 4]),
                ring(2.0, [1.0; 4]),
            ),
            Eyes::Leaf => (
                ring(0.0, [3.0, 0.4, 3.0, 0.4]),
                ring(1.0, [2.1, 0.25, 2.1, 0.25]),
                ring(2.0, [1.3, 0.15, 1.3, 0.15]),
            ),
            Eyes::Square => (
                ring(0.0, [0.0; 4]),
                ring(1.0, [0.0; 4]),
                ring(2.0, [0.0; 4]),
            ),
            Eyes::Circle => {
                let c = [x + 3.5, y + 3.5];
                (
                    Shape2::Circle { c, r: 3.5 },
                    Shape2::Circle { c, r: 2.5 },
                    Shape2::Circle { c, r: 1.5 },
                )
            }
        };
        out.push(Prim {
            shape: outer,
            hole: false,
        });
        out.push(Prim {
            shape: hole,
            hole: true,
        });
        out.push(Prim {
            shape: pupil,
            hole: false,
        });
    }
    out
}

// ------------------------------------------------------------- rendering

/// Straight-alpha RGBA pixels.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Image layout for a code of `n` modules drawn `size` pixels wide.
struct Layout {
    /// Pixels per module.
    scale: f32,
    /// Top-left of the first module.
    origin: [f32; 2],
    height: u32,
    /// Label baseline band: center y and text size.
    label: Option<(f32, f32)>,
}

fn layout(n: i32, size: u32, style: &Style) -> Layout {
    let scale = size as f32 / (n as f32 + 2.0 * QUIET);
    let origin = [QUIET * scale, QUIET * scale];
    let band = size as f32 * 0.11;
    let (height, label) = match style.label() {
        Some(_) => (
            (size as f32 + band).round() as u32,
            Some((
                size as f32 - QUIET * scale * 0.2 + band * 0.5,
                size as f32 * 0.058,
            )),
        ),
        None => (size, None),
    };
    Layout {
        scale,
        origin,
        height,
        label,
    }
}

/// Coverage of the shapes, one value per pixel.
fn coverage(prims: &[Prim], lay: &Layout, width: u32, height: u32) -> Vec<f32> {
    let (w, h) = (width as i32, height as i32);
    let mut mask = vec![0.0f32; (width * height) as usize];
    let s = lay.scale;
    for prim in prims {
        let (min, max) = prim.shape.bounds();
        let x0 = ((lay.origin[0] + min[0] * s).floor() as i32 - 1).max(0);
        let y0 = ((lay.origin[1] + min[1] * s).floor() as i32 - 1).max(0);
        let x1 = ((lay.origin[0] + max[0] * s).ceil() as i32 + 1).min(w);
        let y1 = ((lay.origin[1] + max[1] * s).ceil() as i32 + 1).min(h);
        for py in y0..y1 {
            let my = (py as f32 + 0.5 - lay.origin[1]) / s;
            for px in x0..x1 {
                let mx = (px as f32 + 0.5 - lay.origin[0]) / s;
                let d = prim.shape.distance([mx, my]) * s;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let m = &mut mask[(py * w + px) as usize];
                // Shapes tile without overlapping, so coverage adds up
                // exactly along shared edges (no seams).
                *m = if prim.hole {
                    *m * (1.0 - cov)
                } else {
                    (*m + cov).min(1.0)
                };
            }
        }
    }
    mask
}

fn lerp3(a: [u8; 3], b: [u8; 3], t: f32) -> [f32; 3] {
    let l = |x: u8, y: u8| x as f32 + (y as f32 - x as f32) * t;
    [l(a[0], b[0]), l(a[1], b[1]), l(a[2], b[2])]
}

pub fn render(qr: &QrCode, style: &Style, logo: Option<&RgbaImage>, size: u32) -> Image {
    let n = qr.size();
    let lay = layout(n, size, style);
    let (width, height) = (size, lay.height);
    let prims = shapes(qr, style.body, style.eyes, logo.is_some());
    let mask = coverage(&prims, &lay, width, height);
    let (ca, cb) = style.colors();
    let bg = style.background.rgb();
    let span = n as f32 * lay.scale * 2.0;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) as usize;
            let m = mask[i];
            let t = ((x as f32 - lay.origin[0]) + (y as f32 - lay.origin[1])) / span;
            let fg = lerp3(ca, cb, t.clamp(0.0, 1.0));
            let px = &mut rgba[i * 4..i * 4 + 4];
            match bg {
                Some(b) => {
                    for k in 0..3 {
                        px[k] = (b[k] as f32 * (1.0 - m) + fg[k] * m).round() as u8;
                    }
                    px[3] = 255;
                }
                None => {
                    for k in 0..3 {
                        px[k] = fg[k].round() as u8;
                    }
                    px[3] = (m * 255.0).round() as u8;
                }
            }
        }
    }
    let mut img = Image {
        width,
        height,
        rgba,
    };
    if let Some(logo) = logo {
        draw_logo(&mut img, &lay, n, bg.unwrap_or([255, 255, 255]), logo);
    }
    img
}

/// The plate in the middle and the logo fitted on it.
fn draw_logo(img: &mut Image, lay: &Layout, n: i32, plate_rgb: [u8; 3], logo: &RgbaImage) {
    let (pmin, side) = plate(n);
    let s = lay.scale;
    let shape = rect(
        pmin[0] + 0.15,
        pmin[1] + 0.15,
        pmin[0] + side - 0.15,
        pmin[1] + side - 0.15,
        [side * 0.24; 4],
    );
    let (w, h) = (img.width as i32, img.height as i32);
    let x0 = (lay.origin[0] + pmin[0] * s).floor() as i32 - 1;
    let y0 = (lay.origin[1] + pmin[1] * s).floor() as i32 - 1;
    let x1 = (lay.origin[0] + (pmin[0] + side) * s).ceil() as i32 + 1;
    let y1 = (lay.origin[1] + (pmin[1] + side) * s).ceil() as i32 + 1;
    for py in y0.max(0)..y1.min(h) {
        for px in x0.max(0)..x1.min(w) {
            let p = [
                (px as f32 + 0.5 - lay.origin[0]) / s,
                (py as f32 + 0.5 - lay.origin[1]) / s,
            ];
            let cov = (0.5 - shape.distance(p) * s).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(img, px as u32, py as u32, plate_rgb, cov);
            }
        }
    }
    // The logo, fitted inside the plate with a margin.
    let inner = (side - 1.4) * s;
    let (lw, lh) = (logo.width() as f32, logo.height() as f32);
    let k = inner / lw.max(lh);
    let (tw, th) = (
        (lw * k).round().max(1.0) as u32,
        (lh * k).round().max(1.0) as u32,
    );
    let scaled = image::imageops::resize(logo, tw, th, image::imageops::FilterType::CatmullRom);
    let cx = lay.origin[0] + (pmin[0] + side * 0.5) * s;
    let cy = lay.origin[1] + (pmin[1] + side * 0.5) * s;
    let ox = (cx - tw as f32 * 0.5).round() as i32;
    let oy = (cy - th as f32 * 0.5).round() as i32;
    for (x, y, p) in scaled.enumerate_pixels() {
        let (px, py) = (ox + x as i32, oy + y as i32);
        if px < 0 || py < 0 || px >= w || py >= h || p[3] == 0 {
            continue;
        }
        blend_px(
            img,
            px as u32,
            py as u32,
            [p[0], p[1], p[2]],
            p[3] as f32 / 255.0,
        );
    }
}

fn blend_px(img: &mut Image, x: u32, y: u32, rgb: [u8; 3], a: f32) {
    let i = ((y * img.width + x) * 4) as usize;
    let px = &mut img.rgba[i..i + 4];
    let da = px[3] as f32 / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0 {
        return;
    }
    for k in 0..3 {
        px[k] = ((rgb[k] as f32 * a + px[k] as f32 * da * (1.0 - a)) / oa).round() as u8;
    }
    px[3] = (oa * 255.0).round() as u8;
}

// ------------------------------------------------------------- export

fn svg_shape(s: &Shape2, k: f32, o: [f32; 2], d: &mut String) {
    use std::fmt::Write;
    let f = |v: f32| (v * 100.0).round() / 100.0;
    match *s {
        Shape2::Circle { c, r } => {
            let (cx, cy, r) = (o[0] + c[0] * k, o[1] + c[1] * k, r * k);
            let _ = write!(
                d,
                "M{} {}a{} {} 0 1 0 {} 0a{} {} 0 1 0 {} 0Z",
                f(cx - r),
                f(cy),
                f(r),
                f(r),
                f(2.0 * r),
                f(r),
                f(r),
                f(-2.0 * r)
            );
        }
        Shape2::Rect { min, max, r } => {
            let (x0, y0) = (o[0] + min[0] * k, o[1] + min[1] * k);
            let (x1, y1) = (o[0] + max[0] * k, o[1] + max[1] * k);
            let lim = (x1 - x0).min(y1 - y0) * 0.5;
            let [tl, tr, br, bl] = r.map(|v| (v * k).min(lim));
            let arc = |d: &mut String, r: f32, x: f32, y: f32| {
                if r > 0.0 {
                    let _ = write!(d, "A{} {} 0 0 1 {} {}", f(r), f(r), f(x), f(y));
                }
            };
            let _ = write!(d, "M{} {}H{}", f(x0 + tl), f(y0), f(x1 - tr));
            arc(d, tr, x1, y0 + tr);
            let _ = write!(d, "V{}", f(y1 - br));
            arc(d, br, x1 - br, y1);
            let _ = write!(d, "H{}", f(x0 + bl));
            arc(d, bl, x0, y1 - bl);
            let _ = write!(d, "V{}", f(y0 + tl));
            arc(d, tl, x0 + tl, y0);
            d.push('Z');
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

pub fn svg(qr: &QrCode, style: &Style, logo: Option<&RgbaImage>, size: u32) -> String {
    use std::fmt::Write;
    let n = qr.size();
    let lay = layout(n, size, style);
    let (k, o) = (lay.scale, lay.origin);
    let (ca, cb) = style.colors();
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {h}" width="{size}" height="{h}">"#,
        h = lay.height
    );
    let q = n as f32 * k;
    let _ = write!(
        s,
        r#"<defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x1="{}" y1="{}" x2="{}" y2="{}"><stop offset="0" stop-color="{}"/><stop offset="1" stop-color="{}"/></linearGradient></defs>"#,
        o[0],
        o[1],
        o[0] + q,
        o[1] + q,
        hex(ca),
        hex(cb)
    );
    if let Some(bg) = style.background.rgb() {
        let _ = write!(
            s,
            r#"<rect width="{size}" height="{}" fill="{}"/>"#,
            lay.height,
            hex(bg)
        );
    }
    let mut d = String::new();
    for p in shapes(qr, style.body, style.eyes, logo.is_some()) {
        svg_shape(&p.shape, k, o, &mut d);
    }
    let _ = write!(s, r#"<path fill="url(#g)" fill-rule="evenodd" d="{d}"/>"#);
    if let Some(logo) = logo {
        let (pmin, side) = plate(n);
        let mut pd = String::new();
        svg_shape(
            &rect(
                pmin[0] + 0.15,
                pmin[1] + 0.15,
                pmin[0] + side - 0.15,
                pmin[1] + side - 0.15,
                [side * 0.24; 4],
            ),
            k,
            o,
            &mut pd,
        );
        let plate_rgb = style.background.rgb().unwrap_or([255, 255, 255]);
        let _ = write!(s, r#"<path fill="{}" d="{pd}"/>"#, hex(plate_rgb));
        let mut png = std::io::Cursor::new(Vec::new());
        if logo.write_to(&mut png, image::ImageFormat::Png).is_ok() {
            let inner = (side - 1.4) * k;
            let x = o[0] + (pmin[0] + side * 0.5) * k - inner * 0.5;
            let y = o[1] + (pmin[1] + side * 0.5) * k - inner * 0.5;
            let _ = write!(
                s,
                r#"<image x="{x}" y="{y}" width="{inner}" height="{inner}" preserveAspectRatio="xMidYMid meet" href="data:image/png;base64,{}"/>"#,
                base64(&png.into_inner())
            );
        }
    }
    if let (Some(text), Some((cy, px))) = (style.label(), lay.label) {
        let _ = write!(
            s,
            r#"<text x="{}" y="{cy}" text-anchor="middle" dominant-baseline="central" font-family="Segoe UI, Helvetica, Arial, sans-serif" font-weight="600" font-size="{px}" fill="{}">{}</text>"#,
            size as f32 * 0.5,
            hex(ca),
            xml_escape(text)
        );
    }
    s.push_str("</svg>");
    s
}

/// A short file-name-safe name for the text, e.g. `github.com`.
pub fn slug(text: &str) -> String {
    let t = text.trim();
    let t = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let t = t.strip_prefix("www.").unwrap_or(t);
    let head = t.split(['/', '?', '#']).next().unwrap_or("");
    let s: String = head
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(40)
        .collect();
    if s.is_empty() {
        "qr".into()
    } else {
        s
    }
}

/// Loads a logo image, shrinking very large ones to keep rendering quick.
pub fn load_logo(path: &std::path::Path) -> Result<RgbaImage, String> {
    let img = image::open(path).map_err(|_| "Use a PNG, JPG or BMP logo".to_owned())?;
    let img = if img.width().max(img.height()) > 600 {
        img.resize(600, 600, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    Ok(img.to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcodegen::QrCodeEcc;

    #[test]
    fn every_style_and_palette_renders() {
        let qr = QrCode::encode_text("https://example.com/arc", QrCodeEcc::Medium).unwrap();
        for (body, _) in BODIES {
            for (eyes, _) in EYES {
                for (palette, _) in PALETTES.iter().enumerate() {
                    let style = Style {
                        body,
                        eyes,
                        palette,
                        ..Style::default()
                    };
                    let img = render(&qr, &style, None, 160);
                    assert!(img.width >= 160 && img.height >= 160);
                    assert_eq!(img.rgba.len() as u32, img.width * img.height * 4);
                    assert!(img.rgba.chunks_exact(4).any(|p| p[3] > 0));
                }
            }
        }
    }

    #[test]
    fn every_background_renders_and_svg_has_content() {
        let qr = QrCode::encode_text("Arc QR", QrCodeEcc::High).unwrap();
        for (bg, _) in BACKGROUNDS {
            let style = Style {
                background: bg,
                ..Style::default()
            };
            let img = render(&qr, &style, None, 200);
            assert_eq!(img.rgba.len() as u32, img.width * img.height * 4);
            let text = svg(&qr, &style, None, 400);
            assert!(text.starts_with("<svg") && text.ends_with("</svg>"));
            assert!(text.len() > 500);
        }
    }

    #[test]
    fn label_adds_a_band() {
        let qr = QrCode::encode_text("Arc", QrCodeEcc::Medium).unwrap();
        let plain = Style::default();
        let labelled = Style {
            label: "Scan me".into(),
            ..Style::default()
        };
        assert!(labelled.label().is_some());
        let a = render(&qr, &plain, None, 200);
        let b = render(&qr, &labelled, None, 200);
        assert!(b.height > a.height);
    }
}
