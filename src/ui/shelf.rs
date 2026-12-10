//! Shelf tab: pinned files in the NotchDrop shape — a Camera tile beside a
//! dashed drop zone that holds the thumbnails.
//!
//! Pure builder, same contract as `ui::calendar`: `content(fw, fh, top,
//! items, clips, hover, pop, camera, frame)` returns scene nodes in panel
//! space and reads nothing else. `items` are the pinned files, `clips` the
//! copied text entries that follow them in the row.
//!
//! A thumbnail draws the file's own bytes when
//! WIC can decode them, and the file's extension otherwise. Click routing lives
//! in the app, the geometry here so drawing and hit-testing cannot disagree.

use crate::core::geom::{squircle_segments, CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::services::shelf::Item;
use crate::ui::{layout, line_height, PANEL_PAD};

/// Clamp a rect inside the frame, as every ui module does before emitting.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Height of the shelf row, Camera tile included.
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
const DASH_INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.45);
/// The drop zone's corner radius; the border rides the same curve.
const ZONE_RADIUS: f32 = 16.0;
/// The track a text-only thumbnail sits on.
const TILE_TRACK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.05);
/// A missing file's track: red-tinted, so a stale pin is visible at a glance.
const GONE_FILL: Rgba = Rgba::rgba(0.95, 0.35, 0.35, 0.12);

/// The feed shape to fall back on before the first frame lands.
pub const FEED_ASPECT: f32 = 16.0 / 9.0;

/// The live frame's width/height from the wire header; [`FEED_ASPECT`] until
/// a real frame arrives, so the tile never jumps to a placeholder ratio.
pub fn feed_aspect(frame: Option<&[u8]>) -> f32 {
    frame
        .and_then(crate::services::camera::frame_size)
        .map(|(w, h)| w as f32 / h.max(1) as f32)
        .filter(|a| a.is_finite() && *a > 0.1)
        .unwrap_or(FEED_ASPECT)
}

/// The whole row: the Camera tile at the leading edge, gap, then the dashed
/// zone out to the right pad.
pub fn row_rect(fw: f32, top: f32) -> Rect {
    Rect::new(PANEL_PAD, top + TOP_PAD, fw - PANEL_PAD * 2.0, SEND_TILE)
}

/// The dashed drop zone, spanning the row from the Camera tile to the right.
pub fn zone_rect(fw: f32, top: f32, aspect: f32) -> Rect {
    let row = row_rect(fw, top);
    let cam = camera_rect(fw, top, aspect);
    let left = cam.x + cam.w + ZONE_GAP;
    Rect::new(left, row.y, (row.x + row.w - left).max(0.0), row.h)
}

/// The tray as it is actually drawn and hit: the row's zone carried down to
/// the dock's edge, so the empty space under the row is drop target too.
/// Tiles keep their top-left origin, so [`thumb_rects`] stays row-sized.
pub fn dock_rect(fw: f32, fh: f32, top: f32, aspect: f32) -> Rect {
    let z = zone_rect(fw, top, aspect);
    let bottom = (fh - crate::ui::FOOTER_BOTTOM_PAD).max(z.y + z.h);
    Rect::new(z.x, z.y, z.w, bottom - z.y)
}

/// The dock's clear-all mark, ringed in the tray's top-right corner.
pub fn dock_trash(fw: f32, fh: f32, top: f32, aspect: f32) -> Rect {
    let z = dock_rect(fw, fh, top, aspect);
    Rect::new(
        z.x + z.w - DOCK_TRASH - 10.0,
        z.y + 10.0,
        DOCK_TRASH,
        DOCK_TRASH,
    )
}

/// The Camera tile in the row's first cell, ahead of the shelf. It lives on
/// the shelf rather than the control tab's circle row: a seventh circle
/// crowded the refresh toggle on narrow frames, and a shelf tile can show
/// the live frame itself instead of a status word.
///
/// The tile wears the feed's own ratio at the row's full height, so the
/// picture sits in it uncropped; `aspect` comes from [`feed_aspect`]. A
/// portrait or absurd feed is clamped so the zone keeps a usable width.
pub fn camera_rect(fw: f32, top: f32, aspect: f32) -> Rect {
    let row = row_rect(fw, top);
    let w = (row.h * aspect).clamp(row.h * 0.6, row.w * 0.55);
    Rect::new(row.x, row.y, w, row.h)
}

/// Each thumbnail's rect inside the zone, in item order. Drawing and
/// hit-testing both read this, so a click can never land on a different item
/// than the one drawn.
pub fn thumb_rects(fw: f32, top: f32, count: usize, aspect: f32) -> Vec<Rect> {
    let zone = zone_rect(fw, top, aspect);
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

/// Dashes along the outline of `rect`'s rounded edge — the reference's
/// drop-zone border. The scene has no stroke node, so each dash is a one-pixel
/// rounded bar.
///
/// The outline is walked by arc length rather than by edge, so the dashes bend
/// through the corners with the fill instead of squaring them off. A dash on a
/// straight run collapses into one bar; only a corner dash pays per pixel,
/// which is what lets it follow the radius.
fn dashed_border(rect: Rect, radius: f32) -> Vec<Node> {
    const DASH_LEN: f32 = 5.0;
    const PITCH: f32 = 11.0;
    let radii = CornerRadii::uniform(radius).clamped(rect.w, rect.h);
    let segs = squircle_segments(&rect, radii);
    // Chain the fill's own Bézier corners and the straight runs between them
    // into one outline, so a dash follows the tile's squircle instead of a
    // circular arc that cuts the corner tighter than the fill does.
    let mut path: Vec<(f32, f32)> = Vec::new();
    let starts = [
        (rect.x + radii.top_left, rect.y),
        (rect.x, rect.max_y() - radii.bottom_left),
        (rect.max_x() - radii.bottom_right, rect.max_y()),
        (rect.max_x(), rect.y + radii.top_right),
    ];
    for (i, seg) in segs.iter().enumerate() {
        let (p0, p1, p2, p3) = (starts[i], seg.c1, seg.c2, seg.to);
        path.push(p0);
        for k in 1..=8 {
            let t = k as f32 / 8.0;
            let u = 1.0 - t;
            path.push((
                u * u * u * p0.0
                    + 3.0 * u * u * t * p1.0
                    + 3.0 * u * t * t * p2.0
                    + t * t * t * p3.0,
                u * u * u * p0.1
                    + 3.0 * u * u * t * p1.1
                    + 3.0 * u * t * t * p2.1
                    + t * t * t * p3.1,
            ));
        }
    }
    path.push(path[0]);
    let mut cum = vec![0.0];
    for w in path.windows(2) {
        let len = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        cum.push(cum[cum.len() - 1] + len);
    }
    let total = cum[cum.len() - 1];

    // Point at arc length `s` along the closed outline.
    let point_at = |s: f32| -> (f32, f32) {
        let s = s.clamp(0.0, total);
        let i = cum.partition_point(|&c| c < s).max(1).min(path.len() - 1);
        let span = cum[i] - cum[i - 1];
        let t = if span > 0.0 {
            (s - cum[i - 1]) / span
        } else {
            0.0
        };
        let (a, b) = (path[i - 1], path[i]);
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    };

    let mut out = Vec::new();
    let mut s = 0.0;
    while s < total {
        // Sample the dash a pixel at a time so a corner dash curves with it.
        let end = (s + DASH_LEN).min(total);
        let mut pts: Vec<(i32, i32)> = Vec::new();
        let mut t = s;
        while t < end {
            let (px, py) = point_at(t);
            let key = (px.round() as i32, py.round() as i32);
            if pts.last() != Some(&key) {
                pts.push(key);
            }
            t += 1.0;
        }
        if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
            // The walk runs clockwise, so the bottom and left edges arrive
            // right-to-left and bottom-to-top: normalise or the bar's width
            // (or height) comes out negative and the side never draws.
            let bar = if first.1 == last.1 && pts.len() > 1 {
                Some(Rect::new(
                    first.0.min(last.0) as f32,
                    first.1 as f32,
                    (last.0 - first.0).unsigned_abs() as f32 + 1.0,
                    1.0,
                ))
            } else if first.0 == last.0 && pts.len() > 1 {
                Some(Rect::new(
                    first.0 as f32,
                    first.1.min(last.1) as f32,
                    1.0,
                    (last.1 - first.1).unsigned_abs() as f32 + 1.0,
                ))
            } else {
                None
            };
            match bar {
                Some(rect) => out.push(Node::RoundRect {
                    rect,
                    radii: CornerRadii::uniform(0.5),
                    fill: DASH_INK,
                }),
                None => out.extend(pts.iter().map(|&(px, py)| Node::RoundRect {
                    rect: Rect::new(px as f32, py as f32, 1.0, 1.0),
                    radii: CornerRadii::uniform(0.5),
                    fill: DASH_INK,
                })),
            }
        }
        s += PITCH;
    }
    out
}

/// The hovered tile's rim: a hairline just inside the thumbnail's edge, the
/// reference's per-tile focus ring.
const HOVER_RING: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.22);

/// The dock's clear-all mark: one per tray, not one per tile.
const DOCK_TRASH: f32 = 24.0;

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
    frame: Option<&std::sync::Arc<Vec<u8>>>,
) -> Vec<Node> {
    let mut out = Vec::new();
    let aspect = feed_aspect(frame.map(|v| &v[..]));
    let zone = dock_rect(fw, fh, top, aspect);
    let cam = camera_rect(fw, top, aspect);
    let cam_style = TextStyle::numeric(11.0);
    let cam_lh = line_height(&cam_style);
    let label_y = cam.y + cam.h - cam_lh - 9.0;

    // Camera tile: the feed's own ratio, rounded like the dock, the renderer
    // covering the frame into it so the picture fills the tile.
    out.push(Node::RoundRect {
        rect: put(fw, fh, cam),
        radii: CornerRadii::uniform(ZONE_RADIUS),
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
                radii: CornerRadii::uniform(ZONE_RADIUS - 1.0),
                bytes: std::sync::Arc::clone(bytes),
                opacity: 1.0,
            });
            // Shutter: a click on the tile takes the picture, so a live feed
            // carries the mark that says so.
            let chip = 26.0;
            let chip_rect = Rect::new(
                cam.x + (cam.w - chip) * 0.5,
                cam.y + cam.h - chip - 8.0,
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
                rect: put(fw, fh, Rect::new(cam.x + 3.0, label_y, cam.w - 6.0, cam_lh)),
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

    // Dashed drop zone: one node, so the tab-swap stagger treats the tray and
    // its border as a single row. Left flat, every dash is its own leaf and
    // the border snakes in dash by dash instead of arriving with the zone.
    let mut tray = Vec::with_capacity(1);
    tray.push(Node::RoundRect {
        rect: put(fw, fh, zone),
        radii: CornerRadii::uniform(ZONE_RADIUS),
        fill: ZONE_FILL,
    });
    tray.extend(dashed_border(zone, ZONE_RADIUS));
    out.push(Node::Group {
        rect: put(fw, fh, zone),
        children: tray,
    });

    // One clear-all mark for the whole tray, in the dock's top-right corner:
    // per-tile delete corners covered the thumbnails they sat on.
    let t = dock_trash(fw, fh, top, aspect);
    let live = !items.is_empty();
    out.push(Node::RoundRect {
        rect: put(fw, fh, t),
        radii: CornerRadii::uniform(t.w * 0.5),
        fill: Rgba::rgba(0.0, 0.0, 0.0, if live { 0.45 } else { 0.2 }),
    });
    out.push(Node::Glyph {
        rect: put(
            fw,
            fh,
            Rect::new(t.x + 3.0, t.y + 3.0, t.w - 6.0, t.h - 6.0),
        ),
        name: "trash",
        color: Rgba::rgba(1.0, 1.0, 1.0, if live { 0.9 } else { 0.3 }),
    });

    if items.is_empty() && clips.is_empty() {
        // Empty dock: tray glyph over the hint, the pair centred as a block on
        // the dock itself — the zone's full width and height — so the clear
        // mark in the corner can't shove the hint off-centre.
        let style = TextStyle::numeric(12.0);
        let th = line_height(&style);
        let glyph = 24.0;
        let gap = 8.0;
        let block = glyph + gap + th;
        let cx = zone.x + zone.w / 2.0;
        let top_y = zone.y + ((zone.h - block) / 2.0).max(0.0);
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(cx - glyph / 2.0, top_y, glyph, glyph),
            ),
            name: "tray",
            color: Rgba::rgba(1.0, 1.0, 1.0, 0.45),
        });
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(zone.x, top_y + glyph + gap, zone.w, th),
            ),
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
            // A grid of letterboxed slivers reads as a broken grid, so the
            // picture covers the square and the renderer crops the overflow.
            out.push(Node::Image {
                opacity: 1.0,
                blur: 0.0,
                cover: true,
                rect: put(fw, fh, r),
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
    aspect: f32,
) -> Option<usize> {
    thumb_rects(fw, top, items.len() + clips, aspect)
        .iter()
        .position(|r| r.contains(x, y))
}

/// What a click hits on the shelf: the Camera tile, a thumbnail's combined
/// index (pinned files first, then clipboard entries), or the dock's clear-all
/// mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The Camera tile: copy the live frame, or start the pipeline.
    Camera,
    /// A thumbnail under `index`.
    Tile(usize),
    /// The tray's clear-all mark: unpin every file.
    Clear,
}

impl Hit {
    /// The hover slot this hit occupies. A thumbnail's combined index; the
    /// Camera tile wears no lift, so its slot matches no drawn tile.
    pub fn index(self) -> usize {
        match self {
            Hit::Tile(i) => i,
            Hit::Camera | Hit::Clear => usize::MAX,
        }
    }
}

/// The same geometry as [`tile_at`], resolved to what to act on.
pub fn click(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    clips: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<Hit> {
    if camera_rect(fw, top, aspect).contains(x, y) {
        return Some(Hit::Camera);
    }
    // The clear-all mark floats over the tray's corner: it wins over any tile
    // underneath, and Empty shelves have nothing to clear.
    if !items.is_empty() && dock_trash(fw, fh, top, aspect).contains(x, y) {
        return Some(Hit::Clear);
    }
    Some(Hit::Tile(tile_at(fw, top, items, clips, x, y, aspect)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scene::ImageHandle;

    fn item(path: &str, thumb: bool) -> Item {
        Item {
            path: path.into(),
            thumb: if thumb {
                ImageHandle(7)
            } else {
                ImageHandle::default()
            },
        }
    }

    #[test]
    fn the_dashed_border_bends_round_the_zone_corners() {
        let zone = zone_rect(400.0, 0.0, FEED_ASPECT);
        let dashes = dashed_border(zone, ZONE_RADIUS);
        assert!(!dashes.is_empty());
        // The old border ran on the bounding box, so its first dash sat on the
        // square corner. On the rounded outline the corner's dash pixels stay
        // inside the radius.
        let r = ZONE_RADIUS;
        for n in &dashes {
            let Node::RoundRect { rect, .. } = n else {
                panic!("every dash is a bar");
            };
            for (px, py) in [
                (rect.x, rect.y),
                (rect.x + rect.w - 1.0, rect.y + rect.h - 1.0),
            ] {
                let cx = px.clamp(zone.x + r, zone.x + zone.w - r);
                let cy = py.clamp(zone.y + r, zone.y + zone.h - r);
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                // A squircle bows toward the square corner, so a corner dash
                // sits farther from the radius centre than a circular arc.
                assert!(
                    d <= r * 1.2 + 1.0,
                    "dash at ({px}, {py}) leaves the rounded outline"
                );
            }
        }
        assert!(
            !dashes
                .iter()
                .any(|n| matches!(n, Node::RoundRect { rect, .. }
                if rect.x <= zone.x + 0.5 && rect.y <= zone.y + 0.5)),
            "the square corner stays empty"
        );
    }

    #[test]
    fn the_dashed_border_runs_round_all_four_sides() {
        let zone = Rect::new(10.0, 10.0, 500.0, 78.0);
        let dashes = dashed_border(zone, ZONE_RADIUS);
        for n in &dashes {
            let Node::RoundRect { rect, .. } = n else {
                panic!("every dash is a bar");
            };
            assert!(rect.w > 0.0 && rect.h > 0.0, "dash has no area: {rect:?}");
        }
        // A dash on each straight edge, not just the two the clockwise walk
        // happens to emit forwards.
        let on = |edge: &dyn Fn(f32, f32) -> bool| {
            dashes.iter().any(|n| {
                matches!(n, Node::RoundRect { rect, .. }
                    if edge(rect.x, rect.y))
            })
        };
        assert!(on(&|_, y| (y - zone.y).abs() < 1.0), "top edge");
        assert!(on(&|_, y| (y - zone.y - zone.h).abs() < 1.0), "bottom edge");
        assert!(on(&|x, _| (x - zone.x).abs() < 1.0), "left edge");
        assert!(on(&|x, _| (x - zone.x - zone.w).abs() < 1.0), "right edge");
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
            None,
        );
        assert!(nodes.iter().any(|n| matches!(
            n,
            Node::Text { text, .. } if text.contains("Drop files here")
        )));
        // The zone and its border stay visible with nothing pinned, and the
        // tray + dashes ride in one group so a tab swap brings them in as a row.
        assert!(nodes.iter().any(|n| matches!(
            n,
            Node::Group { children, .. }
                if children.iter().filter(|c| matches!(c, Node::RoundRect { .. })).count() > 4
        )));
        // The hint centres on the dock's own middle — the zone's full width and
        // height — not a width narrowed by the clear mark in the corner.
        let glyph = nodes
            .iter()
            .find_map(|n| match n {
                Node::Glyph { rect, name, .. } if *name == "tray" => Some(*rect),
                _ => None,
            })
            .expect("tray glyph");
        let dock = dock_rect(400.0, 300.0, 0.0, FEED_ASPECT);
        assert!(
            (glyph.x + glyph.w / 2.0 - (dock.x + dock.w / 2.0)).abs() < 0.5,
            "hint sits on the dock's centre line: {glyph:?} vs {dock:?}"
        );
        let text = nodes
            .iter()
            .find_map(|n| match n {
                Node::Text { rect, text, .. } if text == "Drop files here to pin them" => {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("hint text");
        assert!(
            (text.x + text.w / 2.0 - (glyph.x + glyph.w / 2.0)).abs() < 0.5,
            "text is centred under the tray, not on the island: {text:?} vs {glyph:?}"
        );
        assert!(
            glyph.y > dock.y && glyph.y + glyph.h < dock.y + dock.h,
            "hint stays inside the tall dock: {glyph:?} vs {dock:?}"
        );
    }

    #[test]
    fn thumbnails_flow_left_to_right_inside_the_zone() {
        let rects = thumb_rects(400.0, 0.0, 9, FEED_ASPECT);
        assert!(rects[0].x < rects[1].x, "same row, to the right");
        assert!(rects[9 - 1].y >= rects[0].y);
        let zone = zone_rect(400.0, 0.0, FEED_ASPECT);
        assert!(
            rects
                .iter()
                .all(|r| r.x >= zone.x && r.x + r.w <= zone.x + zone.w)
        );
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
            None,
        );
        let images = nodes
            .iter()
            .filter(|n| matches!(n, Node::Image { .. }))
            .count();
        assert_eq!(images, 1);
        assert!(
            nodes
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "TXT"))
        );
    }

    #[test]
    fn a_wide_picture_covers_the_camera_tile() {
        let nodes = content(
            400.0,
            300.0,
            0.0,
            &[item("a.png", true)],
            &[],
            None,
            &[],
            crate::ui::CameraState::Off,
            None,
        );
        let (art, cover) = nodes
            .iter()
            .find_map(|n| match n {
                Node::Image { rect, cover, .. } => Some((*rect, *cover)),
                _ => None,
            })
            .expect("a thumbnail");
        let tile = thumb_rects(400.0, 0.0, 1, FEED_ASPECT)[0];
        // Cover crops the source in the renderer; the node fills the tile.
        assert!(cover, "crop instead of letterbox");
        assert!((art.w - tile.w).abs() < 0.01 && (art.h - tile.h).abs() < 0.01);
    }

    #[test]
    fn thumbnails_are_hit_tested_by_position() {
        let items = vec![item("a.png", true), item("b.png", true)];
        let r = thumb_rects(400.0, 0.0, 2, FEED_ASPECT)[1];
        assert_eq!(
            tile_at(400.0, 0.0, &items, 0, r.x + 2.0, r.y + 2.0, FEED_ASPECT),
            Some(1)
        );
        assert_eq!(
            tile_at(400.0, 0.0, &items, 0, -5.0, -5.0, FEED_ASPECT),
            None
        );
    }

    #[test]
    fn click_resolves_thumbnails_and_camera() {
        let items = vec![item("a.png", true), item("b.png", true)];
        let clips = 1; // a clipboard tile sits past the pinned files
        let r = thumb_rects(400.0, 0.0, 3, FEED_ASPECT)[2];
        assert_eq!(
            click(
                400.0,
                300.0,
                0.0,
                &items,
                clips,
                r.x + 2.0,
                r.y + 2.0,
                FEED_ASPECT
            ),
            Some(Hit::Tile(2))
        );
        assert_eq!(
            click(400.0, 300.0, 0.0, &items, clips, -5.0, -5.0, FEED_ASPECT),
            None
        );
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
            None,
        );
        assert!(hot.len() > cold.len(), "hover adds a halo and a rim");
        let base = thumb_rects(400.0, 0.0, 2, FEED_ASPECT)[1];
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
            None,
        );
        // Not surfaced yet: the tile is not in the scene at all.
        assert!(
            !born
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "a.png"))
        );
        let landed = content(
            400.0,
            400.0,
            0.0,
            &items,
            &[],
            None,
            &[1.0],
            crate::ui::CameraState::Off,
            None,
        );
        assert!(
            landed
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "a.png"))
        );
    }

    #[test]
    fn the_camera_tile_leads_the_row_and_claims_its_click() {
        let cam = camera_rect(400.0, 0.0, FEED_ASPECT);
        let zone = zone_rect(400.0, 0.0, FEED_ASPECT);
        assert_eq!(
            zone.x - (cam.x + cam.w),
            ZONE_GAP,
            "one even gap between the tile and the shelf"
        );
        let row = row_rect(400.0, 0.0);
        assert_eq!(cam.x, row.x, "flush with the row's start");
        assert_eq!(zone.x + zone.w, row.x + row.w, "the zone takes the rest");
        assert_eq!(
            click(
                400.0,
                300.0,
                0.0,
                &[],
                0,
                cam.x + cam.w * 0.5,
                cam.y + cam.h * 0.5,
                FEED_ASPECT,
            ),
            Some(Hit::Camera)
        );
        assert_eq!(Hit::Camera.index(), usize::MAX, "no hover lift");
    }

    #[test]
    fn the_camera_tile_takes_the_feed_ratio_at_the_row_height() {
        let row = row_rect(400.0, 0.0);
        let cam = camera_rect(400.0, 0.0, FEED_ASPECT);
        assert_eq!(cam.h, SEND_TILE, "the row height, border included");
        assert!(
            (cam.w / cam.h - FEED_ASPECT).abs() < 0.001,
            "feed's own ratio"
        );
        let portrait = camera_rect(400.0, 0.0, 9.0 / 16.0);
        assert_eq!(
            portrait.w,
            cam.h * 0.6,
            "portrait feed clamped for the zone"
        );
        let wide = camera_rect(400.0, 0.0, 4.0);
        assert_eq!(wide.w, row.w * 0.55, "absurd feed clamped for the zone");
    }

    #[test]
    fn the_feed_aspect_comes_from_the_frame_header() {
        assert_eq!(feed_aspect(None), FEED_ASPECT);
        let mut wire = b"ARCF".to_vec();
        wire.extend_from_slice(&4u32.to_le_bytes());
        wire.extend_from_slice(&3u32.to_le_bytes());
        wire.extend_from_slice(&[0u8; 4 * 3 * 4]);
        assert!((feed_aspect(Some(&wire)) - 4.0 / 3.0).abs() < 0.001);
    }

    #[test]
    fn the_dock_mark_clears_all_and_the_rest_open() {
        let items = [item("C:/a.png", false)];
        let r = thumb_rects(800.0, 0.0, 1, FEED_ASPECT)[0];
        // The mark rides the tray's far corner, well clear of the first tile.
        let t = dock_trash(800.0, 300.0, 0.0, FEED_ASPECT);
        assert!(!r.contains(t.x + t.w * 0.5, t.y + t.h * 0.5));
        assert_eq!(
            click(
                800.0,
                300.0,
                0.0,
                &items,
                0,
                t.x + t.w * 0.5,
                t.y + t.h * 0.5,
                FEED_ASPECT
            ),
            Some(Hit::Clear),
            "the dock mark clears"
        );
        assert_eq!(
            click(
                800.0,
                300.0,
                0.0,
                &items,
                0,
                r.x + r.w * 0.25,
                r.y + r.h * 0.75,
                FEED_ASPECT
            ),
            Some(Hit::Tile(0)),
            "the picture still opens"
        );
        assert_eq!(Hit::Clear.index(), usize::MAX, "the mark wears no lift");
        assert!(
            crate::platform::glyphs::GLYPHS
                .iter()
                .any(|g| g.name == "trash"),
            "the mark resolves to a drawn glyph"
        );
    }
}
