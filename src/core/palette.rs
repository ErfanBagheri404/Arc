//! Album-cover palette extraction for the Media mesh background.
//!
//! Pure, no I/O: takes RGBA pixels (same layout as `color::extract_accent`),
//! buckets them coarsely, and picks five swatches — vibrant, muted, dark,
//! light and a dominant echo — with the average cover position of each so the
//! mesh orbs sit where their colours actually live.

use super::geom::Rgba;

/// One palette colour plus where it sits on the cover (`0..1` on both axes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swatch {
    pub color: Rgba,
    pub x: f32,
    pub y: f32,
}

/// Fixed-size swatch list: vibrant, muted, dark, light, dominant echo.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub swatches: [Swatch; 5],
}

#[derive(Clone, Copy, Default)]
struct Bin {
    count: u32,
    r: f32,
    g: f32,
    b: f32,
    x: f32,
    y: f32,
}

impl Bin {
    fn color(&self) -> Rgba {
        let n = self.count.max(1) as f32;
        Rgba::rgb(self.r / n, self.g / n, self.b / n)
    }

    fn pos(&self) -> (f32, f32) {
        let n = self.count.max(1) as f32;
        (self.x / n, self.y / n)
    }
}

/// Extract a five-swatch palette from RGBA pixels.
#[must_use]
pub fn extract(pixels: &[u8], width: u32, height: u32) -> Palette {
    if pixels.is_empty() || width == 0 || height == 0 {
        return from_accent(Rgba::rgb(0.36, 0.55, 0.92));
    }
    let step_x = (width / 48).max(1);
    let step_y = (height / 48).max(1);
    // Coarse 4×4×4 RGB bins keep the pass tiny even on a 128×128 decode.
    let mut bins: Vec<(u8, Bin)> = Vec::with_capacity(64);
    for y in (0..height).step_by(step_y as usize) {
        for x in (0..width).step_by(step_x as usize) {
            let idx = ((y * width + x) * 4) as usize;
            if idx + 3 >= pixels.len() {
                continue;
            }
            let a = pixels[idx + 3] as f32 / 255.0;
            if a < 0.1 {
                continue;
            }
            let (r, g, b) = (
                pixels[idx] as f32 / 255.0,
                pixels[idx + 1] as f32 / 255.0,
                pixels[idx + 2] as f32 / 255.0,
            );
            let key = (((r * 3.999) as u8) << 4) | (((g * 3.999) as u8) << 2) | ((b * 3.999) as u8);
            let bin = match bins.iter_mut().find(|(k, _)| *k == key) {
                Some((_, bin)) => bin,
                None => {
                    bins.push((key, Bin::default()));
                    &mut bins.last_mut().expect("just pushed").1
                }
            };
            bin.count += 1;
            bin.r += r;
            bin.g += g;
            bin.b += b;
            bin.x += x as f32 / (width - 1).max(1) as f32;
            bin.y += y as f32 / (height - 1).max(1) as f32;
        }
    }
    if bins.is_empty() {
        return from_accent(Rgba::rgb(0.36, 0.55, 0.92));
    }
    // Merge bins that are close in colour so a single colour region does not
    // win three slots; each chosen bin is marked as used instead.
    let mut used = vec![false; bins.len()];
    let mut pick = |score: &dyn Fn(&Bin) -> f32,
                    want_sat: bool,
                    muted: bool,
                    dark: bool,
                    light: bool| -> Option<Swatch> {
        let mut best: Option<(usize, f32)> = None;
        for (i, (_, bin)) in bins.iter().enumerate() {
            if used[i] {
                continue;
            }
            let color = bin.color();
            let (_, s, v) = color.to_hsv();
            let lum = color.luminance();
            if want_sat && s < 0.18 {
                continue;
            }
            if muted && (s > 0.55 || !(0.15..=0.80).contains(&lum)) {
                continue;
            }
            if dark && v > 0.55 {
                continue;
            }
            if light && v < 0.45 {
                continue;
            }
            if !dark && !light && !want_sat && !muted && v < 0.12 {
                continue;
            }
            let sc = score(bin);
            if sc > 0.0 && best.map_or(true, |(_, b)| sc > b) {
                best = Some((i, sc));
            }
        }
        best.map(|(i, _)| {
            used[i] = true;
            let bin = &bins[i].1;
            let (x, y) = bin.pos();
            Swatch {
                color: bin.color().clamped(),
                x: x.clamp(0.12, 0.88),
                y: y.clamp(0.12, 0.88),
            }
        })
    };
    let count = |b: &Bin| b.count as f32;
    let lum = |b: &Bin| b.color().luminance();
    let sat = |b: &Bin| b.color().to_hsv().1;
    let vibrant = pick(&|b| count(b) * (0.25 + sat(b)), true, false, false, false);
    let muted = pick(&|b| count(b) * (1.0 - sat(b) * 0.7), false, true, false, false);
    let dark = pick(&|b| count(b) * (1.0 - lum(b)), false, false, true, false);
    let light = pick(&|b| count(b) * lum(b), false, false, false, true);
    let dominant = pick(&|b| count(b), false, false, false, false);
    let accent = vibrant
        .or(dominant)
        .unwrap_or_else(|| from_accent(Rgba::rgb(0.36, 0.55, 0.92)).swatches[0]);
    let order = [
        vibrant.unwrap_or(accent),
        muted.unwrap_or(accent),
        dark.unwrap_or(accent),
        light.unwrap_or(accent),
        dominant.unwrap_or(accent),
    ];
    Palette { swatches: order }
}

/// A pleasant mesh palette derived from a single accent (no cover available).
#[must_use]
pub fn from_accent(accent: Rgba) -> Palette {
    let (h, s, v) = accent.to_hsv();
    let s = s.max(0.45);
    let v = v.clamp(0.4, 0.85);
    let c = |dh: f32, ds: f32, dv: f32| {
        Rgba::from_hsv(h + dh, (s * ds).clamp(0.15, 1.0), (v * dv).clamp(0.15, 1.0)).clamped()
    };
    Palette {
        swatches: [
            Swatch { color: c(0.0, 1.0, 1.0), x: 0.22, y: 0.32 },
            Swatch { color: c(28.0, 0.55, 0.85), x: 0.78, y: 0.28 },
            Swatch { color: c(-24.0, 0.75, 0.45), x: 0.68, y: 0.78 },
            Swatch { color: c(8.0, 0.35, 1.35), x: 0.30, y: 0.74 },
            Swatch { color: c(52.0, 0.65, 0.70), x: 0.50, y: 0.50 },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut p = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            p.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        p
    }

    #[test]
    fn empty_input_gives_a_usable_accent_palette() {
        let p = extract(&[], 0, 0);
        assert_eq!(p.swatches.len(), 5);
        for s in &p.swatches {
            assert!(s.color.a > 0.99);
        }
    }

    #[test]
    fn red_cover_picks_red_vibrant_and_keeps_positions_in_range() {
        let p = extract(&solid(16, 16, [220, 30, 40]), 16, 16);
        assert!(p.swatches[0].color.r > 0.7, "{:?}", p.swatches[0]);
        for s in &p.swatches {
            assert!((0.12..=0.88).contains(&s.x));
            assert!((0.12..=0.88).contains(&s.y));
        }
    }

    #[test]
    fn mixed_cover_keeps_five_distinct_swatches() {
        // Four quadrants: red, blue, dark, light.
        let (w, h) = (32u32, 32u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let c = match (x < w / 2, y < h / 2) {
                    (true, true) => [220, 40, 40],
                    (false, true) => [40, 80, 220],
                    (true, false) => [20, 20, 24],
                    (false, false) => [230, 225, 210],
                };
                px.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        let p = extract(&px, w, h);
        assert_eq!(p.swatches.len(), 5);
        // The red quadrant's swatch sits on the left half and stays red.
        assert!(
            p.swatches.iter().any(|s| s.x < 0.5 && s.color.r > 0.6),
            "{:?}",
            p.swatches
        );
        assert!(p.swatches[2].color.luminance() < 0.4, "{:?}", p.swatches[2]);
        assert!(p.swatches[3].color.luminance() > 0.4, "{:?}", p.swatches[3]);
    }

    #[test]
    fn accent_palette_is_finite_and_five_swatched() {
        let p = from_accent(Rgba::rgb(0.2, 0.6, 0.8));
        assert_eq!(p.swatches.len(), 5);
        for s in p.swatches {
            assert!(s.color.r.is_finite() && s.color.g.is_finite() && s.color.b.is_finite());
        }
    }
}
