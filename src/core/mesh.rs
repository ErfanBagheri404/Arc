//! Pre-rendered palette mesh texture for the Media tab background.
//!
//! Built once per track (~1 ms at 96×96): soft gaussian orbs from the cover
//! palette, a dark translucent scrim/vignette and a whisper of dither grain.
//! Per frame the scene only moves/fades this cached bitmap — no per-frame
//! blur, no shader, no gradient mesh evaluation in the renderer.

use super::geom::Rgba;
use super::palette::Palette;
use super::scene::ImageHandle;

/// Side length of the mesh texture in pixels.
pub const SIZE: u32 = 96;

/// Composite `over` (straight alpha) over `under` (straight alpha), returning
/// straight-alpha RGBA.
fn over(under: Rgba, over: Rgba) -> Rgba {
    let sa = over.a.clamp(0.0, 1.0);
    let ua = under.a.clamp(0.0, 1.0);
    let na = sa + ua * (1.0 - sa);
    if na <= 1e-6 {
        return Rgba::rgba(0.0, 0.0, 0.0, 0.0);
    }
    let mix = |s: f32, u: f32| (s * sa + u * ua * (1.0 - sa)) / na;
    Rgba::rgba(mix(over.r, under.r), mix(over.g, under.g), mix(over.b, under.b), na)
}

/// Cheap deterministic hash → 0..1, used only to dither the soft gradients.
fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Render the mesh as straight-alpha RGBA pixels (`size * size * 4` bytes).
#[must_use]
pub fn rgba(palette: &Palette, size: u32) -> Vec<u8> {
    let n = size.max(8);
    let mut out = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let u = (x as f32 + 0.5) / n as f32;
            let v = (y as f32 + 0.5) / n as f32;
            // Translucent dark base so the body (and Liquid Glass) stays part of
            // the look instead of being covered by an opaque slab.
            let mut col = Rgba::rgba(0.035, 0.040, 0.055, 0.30);
            let count = palette.swatches.len().max(1);
            for (i, sw) in palette.swatches.iter().enumerate() {
                let sigma = 0.24 + 0.06 * (i % 3) as f32;
                let dx = u - sw.x.clamp(0.05, 0.95);
                let dy = v - sw.y.clamp(0.05, 0.95);
                let g = (-(dx * dx + dy * dy) / (2.0 * sigma * sigma)).exp();
                let sat = sw.color.to_hsv().1;
                let peak = 0.46 + 0.22 * sat + 0.06 * (i as f32 / count as f32);
                let sa = (g * peak).clamp(0.0, 0.88);
                if sa > 0.002 {
                    // Keep orb luminance modest: lyrics sit directly on top.
                    let orb = Rgba::rgba(
                        sw.color.r * 0.82,
                        sw.color.g * 0.82,
                        sw.color.b * 0.82,
                        sa,
                    );
                    col = over(col, orb);
                }
            }
            // Vignette: deeper black toward the frame edges keeps lyrics legible.
            let ex = (u - 0.5) * 2.0;
            let ey = (v - 0.5) * 2.0;
            let r = (ex * ex + ey * ey).sqrt().min(1.0);
            let va = 0.05 + 0.22 * r.powf(1.5);
            col = over(col, Rgba::rgba(0.0, 0.0, 0.0, va));
            // Grain: ±0.6 % RGB dither, alpha untouched, to hide 96px banding.
            let grain = (hash(x, y) - 0.5) * 0.012;
            col = Rgba::rgba(
                (col.r + grain).clamp(0.0, 1.0),
                (col.g + grain).clamp(0.0, 1.0),
                (col.b + grain).clamp(0.0, 1.0),
                col.a,
            );
            let idx = ((y * n + x) * 4) as usize;
            out[idx] = (col.r * 255.0).round() as u8;
            out[idx + 1] = (col.g * 255.0).round() as u8;
            out[idx + 2] = (col.b * 255.0).round() as u8;
            out[idx + 3] = (col.a * 255.0).round() as u8;
        }
    }
    out
}

/// Encode the mesh as a PNG (what `imagedb::intern` expects).
#[must_use]
pub fn png(palette: &Palette) -> Vec<u8> {
    let pixels = rgba(palette, SIZE);
    let img = image::RgbaImage::from_raw(SIZE, SIZE, pixels).expect("mesh pixel count matches size");
    let mut bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding an in-memory PNG cannot fail");
    bytes
}

/// Render + intern the mesh texture, returning the handle the scene draws.
#[must_use]
pub fn intern(palette: &Palette) -> ImageHandle {
    crate::core::imagedb::intern(&png(palette))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::palette::from_accent;

    #[test]
    fn mesh_is_96px_rgba_and_deterministic() {
        let p = from_accent(Rgba::rgb(0.9, 0.2, 0.3));
        let a = rgba(&p, SIZE);
        let b = rgba(&p, SIZE);
        assert_eq!(a.len(), (SIZE * SIZE * 4) as usize);
        assert_eq!(a, b);
    }

    #[test]
    fn mesh_stays_translucent_and_dark_enough_for_text() {
        let p = from_accent(Rgba::rgb(0.7, 0.8, 0.2));
        let px = rgba(&p, SIZE);
        let mut max_a = 0u8;
        let mut max_lum = 0.0f32;
        for c in px.chunks(4) {
            max_a = max_a.max(c[3]);
            let lum = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
            max_lum = max_lum.max(lum / 255.0);
        }
        assert!(max_a > 30, "mesh must paint something");
        assert!(max_a < 240, "mesh must let the body/glass show through: {max_a}");
        assert!(max_lum < 0.72, "orbs must stay dark enough for white text: {max_lum}");
    }

    #[test]
    fn mesh_png_round_trips_at_96px() {
        let p = from_accent(Rgba::rgb(0.2, 0.5, 0.9));
        let bytes = png(&p);
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let img = image::load_from_memory(&bytes).expect("mesh PNG decodes");
        assert_eq!((img.width(), img.height()), (SIZE, SIZE));
    }

    #[test]
    fn intern_returns_a_nonzero_handle_whose_bytes_decode() {
        let p = from_accent(Rgba::rgb(0.4, 0.6, 0.8));
        let h = intern(&p);
        assert_ne!(h.0, 0);
        let bytes = crate::core::imagedb::bytes(h).expect("interned mesh bytes exist");
        assert!(image::load_from_memory(&bytes).is_ok());
    }
}
