//! Shelf tab: pinned files in the NotchDrop shape — a Camera tile beside a
//! dashed drop zone that holds the thumbnails.
//!
//! Pure builder, same contract as `ui::calendar`: `content(fw, fh, top, items, clips, hover, pop, camera, frame)`
//! returns scene nodes in panel space and reads nothing else. `items` are the
//! pinned files, `clips` the copied text entries that follow them in the row.
//!
//! A thumbnail draws the file's own bytes when
//! WIC can decode them, and the file's extension otherwise. Click routing lives
//! in the app, the geometry here so drawing and hit-testing cannot disagree.

use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::services::shelf::Item;
use crate::ui::{layout, line_height, PANEL_PAD};

/// Clamp a rect inside the frame, as every ui module does before emitting.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Side of the Camera tile, and the height of the shelf row.
pub const SEND_TILE: f32 = 78.0;
/// Gap between the Camera tile and the dashed zone.
pub const ZONE_GAP: f32 = 12.0;
/// Side of one thumbnail inside the zone.
pub const THUMB: f32 = 44.0;
/// Gap between thumbnails.
pub const THUMB_GAP: f32 = 18.0;
/// Gap above the row.
pub const TOP_PAD: f32 = 8.0;
/// How many characters of a file name fit under a thumbnail.
pub const LABEL_CHARS: usize = 12;

/// The dashed zone's fill: the reference's charcoal tray, a lift off pure black.
const ZONE_FILL: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.09);
/// The dashed border's ink.
const DASH_INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.22);
/// The track a text-only thumbnail sits on.
const TILE_TRACK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.05);
/// A missing file's track: red-tinted, so a stale pin is visible at a glance.
const GONE_FILL: Rgba = Rgba::rgba(0.95, 0.35, 0.35, 0.12);

/// The whole row: Camera tile, gap, then the zone out to the right edge.
pub fn row_rect(fw: f32, top: f32) -> Rect {
    Rect::new(PANEL_PAD, top + TOP_PAD, fw - PANEL_PAD * 2.0, SEND_TILE)
}

/// The dashed drop zone, after the Camera tile.
pub fn zone_rect(fw: f32, top: f32, cam_aspect: f32) -> Rect {
    let row = row_rect(fw, top);
    let cam = camera_rect(fw, top, cam_aspect);
    let x = cam.x + cam.w + ZONE_GAP;
    let right = row.x + row.w;
    Rect::new(x, row.y, (right - x).max(0.0), row.h)
}

/// The Camera tile in the row's first cell — where Send used to sit, so it
/// reads as the shelf's leading action. It lives on the shelf rather than
/// the control tab's circle row: a seventh circle crowded the refresh
/// toggle on narrow frames, and a shelf tile can show the live frame
/// itself instead of a status word.
///
/// The tile keeps the feed's own shape: full row height, width taken from
/// the feed's aspect, so the picture is neither cropped nor stretched.
pub fn camera_rect(fw: f32, top: f32, aspect: f32) -> Rect {
    let row = row_rect(fw, top);
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect.clamp(0.6, 2.4)
    } else {
        1.0
    };
    let w = (SEND_TILE * aspect).min(row.w * 0.5);
    Rect::new(row.x, row.y, w, SEND_TILE)
}

/// `(w, h)` as an aspect ratio; 1.0 when the size is still unknown.
pub fn aspect_of(size: (usize, usize)) -> f32 {
    match size {
        (w, h) if w > 0 && h > 0 => w as f32 / h as f32,
        _ => 1.0,
    }
}

/// Each thumbnail's rect inside the zone, in item order. Drawing and
/// hit-testing both read this, so a click can never land on a different item
/// than the one drawn.
pub fn thumb_rects(fw: f32, top: f32, count: usize, cam_aspect: f32) -> Vec<Rect> {
    let zone = zone_rect(fw, top, cam_aspect);
    let cols = (((zone.w - 24.0 + THUMB_GAP) / (THUMB + THUMB_GAP)).floor() as usize).max(1);
    (0..count)
        .map(|i| {
            let (col, row) = (i % cols, i / cols);
            Rect::new(
                zone.x + 12.0 + (THUMB + THUMB_GAP) * col as f32,
                zone.y + 12.0 + (THUMB + 14.0) * row as f32,
                THUMB,
                THUMB,
            )
        })
        .collect()
}

/// Dashes along the four edges of `rect` — the reference's drop-zone border.
/// The scene has no stroke node, so each dash is a one-pixel rounded bar.
fn dashed_border(rect: Rect) -> Vec<Node> {
    const DASH_LEN: f32 = 5.0;
    const PITCH: f32 = 11.0;
    let mut out = Vec::new();
    let mut x = rect.x;
    while x + DASH_LEN <= rect.x + rect.w {
        for y in [rect.y, rect.y + rect.h - 1.0] {
            out.push(Node::RoundRect {
                rect: Rect::new(x, y, DASH_LEN, 1.0),
                radii: CornerRadii::uniform(0.5),
                fill: DASH_INK,
            });
        }
        x += PITCH;
    }
    let mut y = rect.y + PITCH;
    while y + DASH_LEN <= rect.y + rect.h {
        for x in [rect.x, rect.x + rect.w - 1.0] {
            out.push(Node::RoundRect {
                rect: Rect::new(x, y, 1.0, DASH_LEN),
                radii: CornerRadii::uniform(0.5),
                fill: DASH_INK,
            });
        }
        y += PITCH;
    }
    out
}

/// The hovered tile's rim: a hairline just inside the thumbnail's edge, the
/// reference's per-tile focus ring.
const HOVER_RING: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.22);

/// A soft 2 px halo outside the hovered tile, the reference's faint bloom.
fn hover_halo(r: Rect) -> Node {
    const PAD: f32 = 2.0;
    Node::RoundRect {
        rect: Rect::new(r.x - PAD, r.y - PAD, r.w + 2.0 * PAD, r.h + 2.0 * PAD),
        radii: CornerRadii::uniform(13.0),
        fill: Rgba::rgba(1.0, 1.0, 1.0, 0.05),
    }
}

/// The Shelf tab's content, laid out under `top`.
pub fn content(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    clips: &[crate::services::clipboard::Entry],
    hover: Option<usize>,
    // Per-tile entrance progress: 0 is a tile still below the surface, 1 is
    // one sitting in place. Anything past 1 is the overshoot of the pop.
    pop: &[f32],
    camera: crate::ui::CameraState,
    camera_size: (usize, usize),
    frame: Option<&std::sync::Arc<Vec<u8>>>,
) -> Vec<Node> {
    let mut out = Vec::new();
    let aspect = aspect_of(camera_size);
    let zone = zone_rect(fw, top, aspect);
    let cam = camera_rect(fw, top, aspect);
    let cam_style = TextStyle::numeric(11.0);
    let cam_lh = line_height(&cam_style);
    let label_y = cam.y + cam.h - cam_lh - 9.0;

    // Camera tile: the live frame in the whole tile, its glyph and label
    // otherwise. Tile and feed share an aspect, so nothing is cropped.
    out.push(Node::RoundRect {
        rect: put(fw, fh, cam),
        radii: CornerRadii::uniform(16.0),
        fill: Rgba::rgba(1.0, 1.0, 1.0, 0.05),
    });
    match frame {
        Some(bytes) => {
            out.push(Node::Frame {
                rect: put(
                    fw,
                    fh,
                    Rect::new(cam.x + 1.0, cam.y + 1.0, cam.w - 2.0, cam.h - 2.0),
                ),
                radii: CornerRadii::uniform(15.0),
                bytes: std::sync::Arc::clone(bytes),
                opacity: 1.0,
            });
            // Shutter: a click on the tile takes the picture, so a live feed
            // carries the mark that says so.
            let chip = 26.0;
            let chip_rect = Rect::new(
                cam.x + (cam.w - chip) * 0.5,
                cam.y + (cam.h - chip) * 0.5,
                chip,
                chip,
            );
            out.push(Node::RoundRect {
                rect: put(fw, fh, chip_rect),
                radii: CornerRadii::uniform(chip * 0.5),
                fill: Rgba::rgba(0.0, 0.0, 0.0, 0.4),
            });
            let g = 16.0;
            out.push(Node::Glyph {
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        chip_rect.x + (chip - g) * 0.5,
                        chip_rect.y + (chip - g) * 0.5,
                        g,
                        g,
                    ),
                ),
                name: "aperture",
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.95),
            });
        }
        None => {
            let cam_h = (label_y - 4.0 - cam.y).max(24.0);
            let g = 26.0;
            out.push(Node::Glyph {
                rect: put(
                    fw,
                    fh,
                    Rect::new(cam.x + (cam.w - g) * 0.5, cam.y + (cam_h - g) * 0.5, g, g),
                ),
                name: if matches!(camera, crate::ui::CameraState::Error) {
                    "camera-off"
                } else {
                    "camera"
                },
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.9),
            });
            out.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(cam.x + 6.0, label_y, cam.w - 12.0, cam_lh),
                ),
                // The name turns to "Camera off" when there is no picture to
                // show — the device is gone, the consent is off, the pipeline
                // failed.
                text: match camera {
                    crate::ui::CameraState::Off | crate::ui::CameraState::Error => {
                        "Camera off".to_string()
                    }
                    _ => "Camera".to_string(),
                },
                style: TextStyle {
                    color: Rgba::rgba(1.0, 1.0, 1.0, 0.9),
                    align: Align::Center,
                    ..TextStyle::numeric(11.0)
                },
            });
        }
    }

    // Dashed drop zone.
    out.push(Node::RoundRect {
        rect: put(fw, fh, zone),
        radii: CornerRadii::uniform(16.0),
        fill: ZONE_FILL,
    });
    out.extend(dashed_border(zone));

    if items.is_empty() && clips.is_empty() {
        // Empty zone: tray glyph over the hint, the pair centred as a block —
        // the reference stacks an icon above its line instead of leaving the
        // text floating in the zone's middle.
        let style = TextStyle::numeric(12.0);
        let th = line_height(&style);
        let glyph = 24.0;
        let gap = 8.0;
        let block = glyph + gap + th;
        let top_y = zone.y + ((zone.h - block) / 2.0).max(0.0);
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(zone.x + (zone.w - glyph) / 2.0, top_y, glyph, glyph),
            ),
            name: "tray",
            color: Rgba::rgba(1.0, 1.0, 1.0, 0.45),
        });
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(zone.x, top_y + glyph + gap, zone.w, th)),
            text: "Drop files here to pin them".to_string(),
            style: TextStyle {
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.55),
                align: Align::Center,
                ..style
            },
        });
        return out;
    }

    let th = line_height(&TextStyle::numeric(10.0));
    let total = items.len() + clips.len();
    let rects = thumb_rects(fw, top, total, aspect);
    for (i, (item, base)) in items.iter().zip(rects.iter().copied()).enumerate() {
        let hot = hover == Some(i);
        // A tile that just landed bubbles in: it grows about its own centre
        // from nothing, past full size, and stays out of the scene until it
        // surfaces.
        let p = pop.get(i).copied().unwrap_or(1.0);
        if p <= 0.01 {
            continue;
        }
        let r = grow(base, p);
        // Hover is a highlight, not a lift: the reference keeps every tile's
        // geometry fixed and only lightens the tile under the pointer.
        if hot {
            out.push(hover_halo(r));
            out.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(10.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.05),
            });
        }
        if item.thumb.0 != 0 {
            // The tile stays square and the grid stays a grid; the picture
            // fits inside it at its own ratio rather than being stretched to
            // fill, so a wide shot reads as a wide shot.
            out.push(Node::Image {
                opacity: 1.0,
                blur: 0.0,
                rect: put(fw, fh, fit_ratio(r, item.aspect)),
                handle: item.thumb,
                radii: CornerRadii::uniform(8.0),
            });
        } else {
            out.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(8.0),
                fill: if item.exists() { TILE_TRACK } else { GONE_FILL },
            });
            // No thumbnail WIC could decode: show the extension, which is the
            // part of a file name that says what it is.
            let ext = item
                .path
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_uppercase())
                .filter(|e| !e.is_empty() && e.len() <= 5)
                .unwrap_or_else(|| "FILE".to_string());
            let style = TextStyle::numeric(11.0);
            let lh = line_height(&style);
            out.push(Node::Text {
                rect: put(fw, fh, Rect::new(r.x, r.y + (r.h - lh) / 2.0, r.w, lh)),
                text: ext,
                style: TextStyle {
                    color: Rgba::rgba(1.0, 1.0, 1.0, 0.5),
                    ..style
                },
            });
        }
        let mut label = item.label();
        // Long names run to the tile's inner edge and stop — silent cut, no
        // "…": the app never draws an ellipsis.
        if label.chars().count() > LABEL_CHARS {
            label = label.chars().take(LABEL_CHARS).collect::<String>();
        }
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(r.x, r.y + r.h + 2.0, r.w, th)),
            text: label,
            style: TextStyle {
                size: 10.0,
                color: Rgba::rgba(1.0, 1.0, 1.0, if item.exists() { 0.8 } else { 0.4 }),
                ..TextStyle::default()
            },
        });
        if hot {
            out.extend(ring(r));
        }
    }
    // A copied clipboard entry has no file to thumbnail: the same tile, its
    // own leading glyph over the track, the preview text as its label.
    for (j, e) in clips.iter().enumerate() {
        let i = items.len() + j;
        let hot = hover == Some(i);
        let p = pop.get(i).copied().unwrap_or(1.0);
        if p <= 0.01 {
            continue;
        }
        let r = grow(rects[i], p);
        if hot {
            out.push(hover_halo(r));
            out.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(10.0),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.05),
            });
        }
        out.push(Node::RoundRect {
            rect: put(fw, fh, r),
            radii: CornerRadii::uniform(8.0),
            fill: TILE_TRACK,
        });
        let glyph_style = TextStyle::numeric(11.0);
        let glyph_lh = line_height(&glyph_style);
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(r.x, r.y + (r.h - glyph_lh) / 2.0, r.w, glyph_lh),
            ),
            text: e.kind.to_string(),
            style: TextStyle {
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.5),
                ..glyph_style
            },
        });
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(r.x, r.y + r.h + 2.0, r.w, th)),
            text: e.preview(LABEL_CHARS),
            style: TextStyle {
                size: 10.0,
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.8),
                ..TextStyle::default()
            },
        });
        if hot {
            out.extend(ring(r));
        }
    }
    out
}

/// Contain a tile-sized box's picture at its own ratio: centred, letterboxed,
/// never cropped and never stretched. Extreme ratios clamp so a panorama or a
/// column strip is still a visible sliver instead of a hairline.
fn fit_ratio(r: Rect, aspect: f32) -> Rect {
    let aspect = aspect.clamp(0.25, 4.0);
    if (aspect - 1.0).abs() < 0.01 {
        return r;
    }
    let (w, h) = if aspect > 1.0 {
        (r.w, r.w / aspect)
    } else {
        (r.h * aspect, r.h)
    };
    Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h)
}

/// Scale `r` about its own centre by `p`: a tile born at zero, popping past
/// full size on its way in.
fn grow(r: Rect, p: f32) -> Rect {
    let w = r.w * p;
    let h = r.h * p;
    Rect::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h)
}

/// A one-pixel rim drawn as four bars — the scene has no stroke node.
fn ring(r: Rect) -> Vec<Node> {
    const W: f32 = 1.0;
    let bar = |rect: Rect| Node::RoundRect {
        rect,
        radii: CornerRadii::uniform(0.5),
        fill: HOVER_RING,
    };
    vec![
        bar(Rect::new(r.x, r.y, r.w, W)),
        bar(Rect::new(r.x, r.y + r.h - W, r.w, W)),
        bar(Rect::new(r.x, r.y, W, r.h)),
        bar(Rect::new(r.x + r.w - W, r.y, W, r.h)),
    ]
}

/// What panel-space `(x, y)` hits: a thumbnail's index (files first, then
/// `clips` entries).
pub fn tile_at(
    fw: f32,
    top: f32,
    items: &[Item],
    clips: usize,
    x: f32,
    y: f32,
    cam_aspect: f32,
) -> Option<usize> {
    thumb_rects(fw, top, items.len() + clips, cam_aspect)
        .iter()
        .position(|r| r.contains(x, y))
}

/// What a click hits on the shelf row: the Camera tile, or a thumbnail's
/// combined index (pinned files first, then clipboard entries).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The Camera tile: copy the live frame, or start the pipeline.
    Camera,
    /// A thumbnail under `index`.
    Tile(usize),
}

impl Hit {
    /// The hover slot this hit occupies. A thumbnail's combined index; the
    /// Camera tile wears no lift, so its slot matches no drawn tile.
    pub fn index(self) -> usize {
        match self {
            Hit::Tile(i) => i,
            Hit::Camera => usize::MAX,
        }
    }
}

/// The same geometry as [`tile_at`], resolved to what to act on.
pub fn click(
    fw: f32,
    top: f32,
    items: &[Item],
    clips: usize,
    x: f32,
    y: f32,
    cam_aspect: f32,
) -> Option<Hit> {
    if camera_rect(fw, top, cam_aspect).contains(x, y) {
        return Some(Hit::Camera);
    }
    let hit = tile_at(fw, top, items, clips, x, y, cam_aspect)?;
    Some(Hit::Tile(hit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scene::ImageHandle;

    fn item(path: &str, thumb: bool) -> Item {
        item_ratio(path, thumb, 1.0)
    }

    fn item_ratio(path: &str, thumb: bool, aspect: f32) -> Item {
        Item {
            path: path.into(),
            thumb: if thumb {
                ImageHandle(7)
            } else {
                ImageHandle::default()
            },
            aspect,
        }
    }

    #[test]
    fn empty_shelf_shows_the_drop_zone_and_its_hint() {
        let nodes = content(
            400.0,
            300.0,
            0.0,
            &[],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        assert!(nodes.iter().any(|n| matches!(
            n,
            Node::Text { text, .. } if text.contains("Drop files here")
        )));
        // The zone and its border stay visible with nothing pinned.
        assert!(
            nodes
                .iter()
                .filter(|n| matches!(n, Node::RoundRect { .. }))
                .count()
                > 4
        );
    }

    #[test]
    fn thumbnails_flow_left_to_right_inside_the_zone() {
        let rects = thumb_rects(400.0, 0.0, 9, 1.0);
        assert!(rects[0].x < rects[1].x, "same row, to the right");
        assert!(rects[9 - 1].y >= rects[0].y);
        let zone = zone_rect(400.0, 0.0, 1.0);
        assert!(rects
            .iter()
            .all(|r| r.x >= zone.x && r.x + r.w <= zone.x + zone.w));
    }

    #[test]
    fn an_image_thumbnail_draws_its_bytes_and_a_plain_one_its_extension() {
        let nodes = content(
            400.0,
            300.0,
            0.0,
            &[item("a.png", true), item("b.txt", false)],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        let images = nodes
            .iter()
            .filter(|n| matches!(n, Node::Image { .. }))
            .count();
        assert_eq!(images, 1);
        assert!(nodes
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "TXT")));
    }

    #[test]
    fn a_wide_picture_keeps_its_ratio_inside_the_square_tile() {
        let nodes = content(
            400.0,
            300.0,
            0.0,
            &[item_ratio("a.png", true, 16.0 / 9.0)],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        let art = nodes
            .iter()
            .find_map(|n| match n {
                Node::Image { rect, .. } => Some(*rect),
                _ => None,
            })
            .expect("a thumbnail");
        let tile = thumb_rects(400.0, 0.0, 1, 1.0)[0];
        assert!((art.w - tile.w).abs() < 0.01, "fills the tile's width");
        assert!(
            (art.w / art.h - 16.0 / 9.0).abs() < 0.01,
            "drawn at its own ratio"
        );
        assert!(art.h < tile.h, "letterboxed, not stretched");
    }

    #[test]
    fn thumbnails_are_hit_tested_by_position() {
        let items = vec![item("a.png", true), item("b.png", true)];
        let r = thumb_rects(400.0, 0.0, 2, 1.0)[1];
        assert_eq!(
            tile_at(400.0, 0.0, &items, 0, r.x + 2.0, r.y + 2.0, 1.0),
            Some(1)
        );
        assert_eq!(tile_at(400.0, 0.0, &items, 0, -5.0, -5.0, 1.0), None);
    }

    #[test]
    fn click_resolves_thumbnails_and_camera() {
        let items = vec![item("a.png", true), item("b.png", true)];
        let clips = 1; // a clipboard tile sits past the pinned files
        let r = thumb_rects(400.0, 0.0, 3, 1.0)[2];
        assert_eq!(
            click(400.0, 0.0, &items, clips, r.x + 2.0, r.y + 2.0, 1.0),
            Some(Hit::Tile(2))
        );
        assert_eq!(click(400.0, 0.0, &items, clips, -5.0, -5.0, 1.0), None);
        assert_eq!(Hit::Tile(2).index(), 2);
    }

    #[test]
    fn hovering_a_thumbnail_highlights_it_without_moving_it() {
        let items = [item("a.png", false), item("b.png", false)];
        let cold = content(
            400.0,
            400.0,
            0.0,
            &items,
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        let hot = content(
            400.0,
            400.0,
            0.0,
            &items,
            &[],
            Some(1),
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        assert!(hot.len() > cold.len(), "hover adds a halo and a rim");
        let base = thumb_rects(400.0, 0.0, 2, 1.0)[1];
        let moved = hot.iter().filter_map(|n| match n {
            Node::RoundRect { rect, .. } => Some(*rect),
            _ => None,
        });
        let mut seen_halo = false;
        for r in moved {
            if (r.x - (base.x - 2.0)).abs() < 0.01 {
                seen_halo = true;
            }
        }
        assert!(seen_halo, "the halo sits 2 px outside the hovered tile");
        // Every text node (extension + label) keeps its cold geometry.
        let texts = |v: &Vec<Node>| -> Vec<(Rect, String)> {
            v.iter()
                .filter_map(|n| match n {
                    Node::Text { rect, text, .. } => Some((*rect, text.clone())),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(texts(&hot), texts(&cold), "labels never move on hover");
    }

    #[test]
    fn long_names_are_truncated() {
        let long = "n".repeat(LABEL_CHARS + 8);
        let nodes = content(
            400.0,
            400.0,
            0.0,
            &[item(&long, false)],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        let label = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text),
                _ => None,
            })
            .next_back()
            .unwrap();
        // Silent cut: the head of the name, no "…".
        assert_eq!(label, &long[..LABEL_CHARS]);
        assert!(!label.contains('\u{2026}'));
    }

    #[test]
    fn a_tile_bubbles_in_from_zero_and_lands_at_full_size() {
        // The pop scales the tile about its own centre, so it grows in place.
        let r = Rect::new(10.0, 20.0, 100.0, 100.0);
        let g = grow(r, 0.5);
        assert_eq!(g.w, 50.0);
        assert_eq!(g.h, 50.0);
        assert_eq!(g.x + g.w / 2.0, r.x + r.w / 2.0);
        assert_eq!(g.y + g.h / 2.0, r.y + r.h / 2.0);

        let items = [item("a.png", false)];
        let born = content(
            400.0,
            400.0,
            0.0,
            &items,
            &[],
            None,
            &[0.0],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        // Not surfaced yet: the tile is not in the scene at all.
        assert!(!born
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "a.png")));
        let landed = content(
            400.0,
            400.0,
            0.0,
            &items,
            &[],
            None,
            &[1.0],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        assert!(landed
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "a.png")));
    }

    #[test]
    fn the_camera_tile_sits_at_the_row_left_end_and_claims_its_click() {
        let cam = camera_rect(400.0, 0.0, 1.0);
        let zone = zone_rect(400.0, 0.0, 1.0);
        assert!(
            cam.x + cam.w <= zone.x,
            "the drop zone starts after the camera tile"
        );
        assert_eq!(
            click(
                400.0,
                0.0,
                &[],
                0,
                cam.x + cam.w * 0.5,
                cam.y + cam.h * 0.5,
                1.0
            ),
            Some(Hit::Camera)
        );
        assert_eq!(Hit::Camera.index(), usize::MAX, "no hover lift");
    }

    #[test]
    fn the_camera_tile_keeps_the_feeds_own_ratio() {
        let wide = camera_rect(400.0, 0.0, 16.0 / 9.0);
        let tall = camera_rect(400.0, 0.0, 3.0 / 4.0);
        assert!((wide.w / wide.h - 16.0 / 9.0).abs() < 0.01);
        assert!((tall.w / tall.h - 0.75).abs() < 0.01);
        assert_eq!(wide.h, row_rect(400.0, 0.0).h, "the feed fills the row");
        assert_eq!(
            aspect_of((1280, 720)),
            1280.0 / 720.0,
            "the size sets the shape"
        );
        assert_eq!(camera_rect(400.0, 0.0, aspect_of((0, 0))).w, SEND_TILE);
    }

    #[test]
    fn a_live_frame_fills_the_camera_tile_otherwise_its_glyph() {
        let live = content(
            400.0,
            300.0,
            0.0,
            &[],
            &[],
            None,
            &[],
            crate::ui::CameraState::Live,
            (400, 400),
            Some(&std::sync::Arc::new(vec![0u8; 8])),
        );
        assert!(live.iter().any(|n| matches!(n, Node::Frame { .. })));
        // A live feed carries no name: the tile is the picture, and the
        // shutter chip is what says it can be clicked.
        assert!(live.iter().any(|n| matches!(
            n,
            Node::Glyph {
                name: "aperture",
                ..
            }
        )));
        assert!(!live
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "Camera")));
        let off = content(
            400.0,
            300.0,
            0.0,
            &[],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            (400, 400),
            None,
        );
        assert!(off
            .iter()
            .any(|n| matches!(n, Node::Glyph { name: "camera", .. })));
        assert!(off
            .iter()
            .any(|n| matches!(n, Node::Text { text, .. } if text == "Camera off")));
    }
}
