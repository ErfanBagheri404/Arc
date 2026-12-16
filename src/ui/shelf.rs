//! Shelf tab: a Camera tile over a paged dock of pinned files and copied
//! clips. The dock plate itself takes the drop: one dashed rim, one hit area.
//!
//! Pure builder, same contract as `ui::calendar`: `content(fw, fh, top, items,
//! clips, page, hover, drag, pop, camera, frame, drop)` returns scene nodes in
//! panel space and reads nothing else. Pinned files come first, then clipboard
//! entries; one page holds [`PAGE`] tiles, dots under the grid turn the page.
//!
//! A thumbnail draws the file's own bytes when WIC can decode them, and the
//! file's extension otherwise. Click routing lives in the app, the geometry
//! here so drawing and hit-testing cannot disagree.

use crate::core::geom::{squircle_segments, CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
use crate::services::clipboard::Entry;
use crate::services::shelf::Item;
use crate::ui::{layout, line_height, PANEL_PAD};

/// Clamp a rect inside the frame, as every ui module does before emitting.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// Height of the Camera tile above the dock.
pub const SEND_TILE: f32 = 78.0;
/// Gap between the Camera tile and the dock.
pub const ZONE_GAP: f32 = 12.0;
/// Gap above the Camera row.
pub const TOP_PAD: f32 = 8.0;
/// Thumbnails per row. Five keeps the tiles finger-sized.
const COLS: usize = 5;
/// Rows per page: three rows is what the dock's full height holds.
const ROWS: usize = 3;
/// Tiles per page.
pub const PAGE: usize = COLS * ROWS;
/// Gap between thumbnails.
const THUMB_GAP: f32 = 8.0;
/// Gap between thumbnail rows, with the name line under one-row tiles.
const ROW_GAP: f32 = 6.0;
/// Top/bottom breathing room inside the dock.
const DOCK_PAD: f32 = 10.0;
/// Room the page dots take under the grid, when there is more than one page.
const DOTS_H: f32 = 14.0;
/// Tap target around a 4 px dot: 12 px wide (the dot pitch, no dead gap) and
/// 16 px tall, since a 4 px dot is all but unhittable with a mouse.
const DOT_HIT: (f32, f32) = (12.0, 16.0);
/// Chars a name or clip preview keeps: the shelf never draws an ellipsis.
pub const LABEL_CHARS: usize = 12;

const ACCENT: Rgba = Rgba::rgba(0.2078, 0.5176, 0.8941, 1.0);
/// The dock plate: `#1a181a`, solid, per the shelf spec.
const DOCK_FILL: Rgba = Rgba::rgba(26.0 / 255.0, 24.0 / 255.0, 26.0 / 255.0, 1.0);
/// What the plate blends to while a file drag is live: white.
const DOCK_ACCEPT: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.96);
const DOCK_RADIUS: f32 = 20.0;
/// The dashed rim's ink; it rides the plate's own corners.
const DASH_INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.45);
/// Rim ink while the plate turns white: dark, so the dashes stay visible.
const DASH_ACCEPT: Rgba = Rgba::rgba(0.12, 0.12, 0.12, 0.55);

/// Straight channel mix, `t` from `a` to `b`. The scene has no colour lerp.
fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}
/// Item container background: `#272627`, solid gray card.
const TILE_BG: Rgba = Rgba::rgba(39.0 / 255.0, 38.0 / 255.0, 39.0 / 255.0, 1.0);
/// Solid 1 px border around every item container.
const TILE_BORDER: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.18);
/// iOS-style corner radii: outer card and inner preview.
const TILE_RADIUS: f32 = 16.0;
const INNER_RADIUS: f32 = 12.0;
/// Padding inside a card around its preview, label and progress bar.
const CARD_PAD: f32 = 6.0;
const CARD_GAP: f32 = 4.0;
const CARD_LABEL_H: f32 = 12.0;
const CARD_BAR_H: f32 = 2.5;
const CARD_BAR_PAD: f32 = 5.0;
/// Extra height a one-row card adds over its width for image padding, the
/// centered name and the bottom progress bar. The result is a soft rectangle.
const CARD_EXTRA: f32 = CARD_GAP * 2.0 + CARD_LABEL_H + CARD_BAR_H + CARD_BAR_PAD - CARD_PAD;
const GONE_FILL: Rgba = Rgba::rgba(0.95, 0.35, 0.35, 0.12);
const HOVER_RING: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.55);
const DOT_IDLE: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.22);
/// Drop-to-pin phase: how long the bottom bar sweeps before the pin lands.
pub const DROP_FILL: f32 = 0.45;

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

/// The Camera tile at the leading edge, sized by the feed's own ratio. A
/// portrait or absurd feed is clamped so the dock keeps a usable width.
pub fn camera_rect(fw: f32, top: f32, aspect: f32) -> Rect {
    let w = (SEND_TILE * aspect).clamp(SEND_TILE * 0.6, fw * 0.55);
    Rect::new(PANEL_PAD, top + TOP_PAD, w, SEND_TILE)
}

/// The dock plate: from the Camera tile's right edge out to the pad, down to
/// the footer, so the grid keeps the panel's full height.
pub fn dock_rect(fw: f32, fh: f32, top: f32, aspect: f32) -> Rect {
    let cam = camera_rect(fw, top, aspect);
    let left = cam.x + cam.w + ZONE_GAP;
    let w = (fw - PANEL_PAD - left).max(0.0);
    let h = (fh - crate::ui::FOOTER_BOTTOM_PAD - cam.y).max(SEND_TILE);
    Rect::new(left, cam.y, w, h)
}

/// Page count for a combined tile total. An empty shelf still shows one page.
pub fn pages(count: usize) -> usize {
    count.div_ceil(PAGE).max(1)
}

/// Cell rects for `count` tiles on `page`, in reading order. Drawing and
/// hit-testing both read this, so a click can never land on a different item.
pub fn thumb_rects(
    fw: f32,
    fh: f32,
    top: f32,
    count: usize,
    aspect: f32,
    page: usize,
) -> Vec<Rect> {
    let dock = dock_rect(fw, fh, top, aspect);
    let first = page.min(pages(count) - 1) * PAGE;
    let n = count.saturating_sub(first).min(PAGE);
    if n == 0 {
        return Vec::new();
    }
    let rows = n.div_ceil(COLS);
    let dots = if pages(count) > 1 { DOTS_H } else { 0.0 };
    let avail_w = (dock.w - DOCK_PAD * 2.0).max(1.0);
    let avail_h = (dock.h - DOCK_PAD * 2.0 - dots).max(1.0);
    let col_w = ((avail_w - (COLS - 1) as f32 * THUMB_GAP) / COLS as f32).max(24.0);
    // One row: a soft rectangle a little taller than wide, carrying the
    // centered name and the bottom progress bar inside the card. Two or three
    // rows: squares with the name hidden, so the grid spends its height on
    // pictures instead.
    let (cell_w, cell_h) = if rows == 1 {
        (col_w, (col_w + CARD_EXTRA).min(avail_h).max(24.0))
    } else {
        let side = ((avail_h - (rows - 1) as f32 * ROW_GAP) / rows as f32)
            .min(col_w)
            .max(24.0);
        (side, side)
    };
    let grid_w = COLS as f32 * cell_w + (COLS - 1) as f32 * THUMB_GAP;
    let grid_h = rows as f32 * cell_h + (rows - 1) as f32 * ROW_GAP;
    let x0 = dock.x + (dock.w - grid_w) * 0.5;
    let y0 = dock.y + DOCK_PAD + ((avail_h - grid_h) * 0.5).max(0.0);
    (0..n)
        .map(|i| {
            let (col, row) = (i % COLS, i / COLS);
            Rect::new(
                x0 + (cell_w + THUMB_GAP) * col as f32,
                y0 + (cell_h + ROW_GAP) * row as f32,
                cell_w,
                cell_h,
            )
        })
        .collect()
}

/// Dot centres under the grid, left to right. Empty when one page holds all.
pub fn dot_rects(fw: f32, fh: f32, top: f32, count: usize, aspect: f32) -> Vec<Rect> {
    let p = pages(count);
    if p < 2 {
        return Vec::new();
    }
    let dock = dock_rect(fw, fh, top, aspect);
    let d = 4.0;
    let gap = 8.0;
    let y = dock.y + dock.h - DOCK_PAD - d;
    let w = p as f32 * d + (p - 1) as f32 * gap;
    (0..p)
        .map(|i| Rect::new(dock.x + (dock.w - w) * 0.5 + i as f32 * (d + gap), y, d, d))
        .collect()
}

/// A dot's hit test: the 4 px mark plus the generous box around it. Drawing
/// keeps the small rect; only the pointer gets [`DOT_HIT`].
pub fn dot_at(
    fw: f32,
    fh: f32,
    top: f32,
    count: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<usize> {
    dot_rects(fw, fh, top, count, aspect).iter().position(|r| {
        (x - (r.x + r.w * 0.5)).abs() <= DOT_HIT.0 * 0.5
            && (y - (r.y + r.h * 0.5)).abs() <= DOT_HIT.1 * 0.5
    })
}

/// A soft 2 px accent halo outside the hovered tile, GTK's flat focus wash.
fn hover_halo(r: Rect) -> Node {
    const PAD: f32 = 2.0;
    Node::RoundRect {
        rect: Rect::new(r.x - PAD, r.y - PAD, r.w + 2.0 * PAD, r.h + 2.0 * PAD),
        radii: CornerRadii::uniform(TILE_RADIUS + PAD),
        fill: Rgba::rgba(0.2078, 0.5176, 0.8941, 0.08),
    }
}

/// The Shelf tab's content, laid out under `top`. `page` picks the visible
/// dock page; `drop` names a combined index under the pointer and how long a
/// file has hovered it, drawing the fill-then-flash before the pin lands.
#[allow(clippy::too_many_arguments)]
pub fn content(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    clips: &[Entry],
    page: usize,
    hover: Option<usize>,
    // Drag progress, 0..1: the dock's accept fill and dashed rim warm with it,
    // so the target shows the instant a drag starts and settles after a drop.
    drag: f32,
    // Per-tile entrance progress: 0 is a tile still below the surface, 1 is
    // one sitting in place. Anything past 1 is the overshoot of the pop.
    pop: &[f32],
    camera: crate::ui::CameraState,
    frame: Option<&std::sync::Arc<Vec<u8>>>,
    drop: Option<(usize, f32)>,
) -> Vec<Node> {
    let drag = drag.clamp(0.0, 1.0);
    let mut out = Vec::new();
    let aspect = feed_aspect(frame.map(|v| &v[..]));
    let total = items.len() + clips.len();
    let dock = dock_rect(fw, fh, top, aspect);
    let cam = camera_rect(fw, top, aspect);
    let cam_style = TextStyle::numeric(11.0);
    let cam_lh = line_height(&cam_style);
    let label_y = cam.y + cam.h - cam_lh - 9.0;

    // Camera tile: the feed's own ratio, rounded like the dock, the renderer
    // covering the frame into it so the picture fills the tile.
    out.push(Node::RoundRect {
        rect: put(fw, fh, cam),
        radii: CornerRadii::uniform(DOCK_RADIUS),
        fill: TILE_BG,
    });
    match frame {
        Some(bytes) => {
            out.push(Node::Frame {
                rect: put(
                    fw,
                    fh,
                    Rect::new(cam.x + 1.0, cam.y + 1.0, cam.w - 2.0, cam.h - 2.0),
                ),
                radii: CornerRadii::uniform(DOCK_RADIUS - 1.0),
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
                    ..cam_style
                },
            });
        }
    }

    // Dock plate: solid `#1a181a` with the dashed rim riding its own corners.
    // A live drag blends the plate all the way to white, eased by `drag`, so
    // the whole right side turns white as the pointer enters and settles on
    // drop. The rim goes dark as the plate lightens so its dashes stay legible.
    let plate = put(fw, fh, dock);
    out.push(Node::RoundRect {
        rect: plate,
        radii: CornerRadii::uniform(DOCK_RADIUS),
        fill: blend(DOCK_FILL, DOCK_ACCEPT, drag),
    });
    out.extend(dashed_border(dock, DOCK_RADIUS, drag));

    if total == 0 {
        // Empty dock: the tray glyph over the hint, both centred in the plate.
        // A live drag lifts the glyph, brightens it toward the accent and
        // crossfades the hint to "Let go to pin" — the dock answers the drag
        // before the pointer ever reaches it.
        let style = TextStyle::numeric(12.0);
        let th = line_height(&style);
        let g = 30.0;
        let gap = 10.0;
        let y0 = dock.y + (dock.h - (g + gap + th)) * 0.5 - 4.0 * drag;
        let lift = blend(
            Rgba::rgba(1.0, 1.0, 1.0, 0.55),
            Rgba::rgba(0.1, 0.1, 0.1, 0.85),
            drag,
        );
        out.push(Node::Glyph {
            rect: put(fw, fh, Rect::new(dock.x + (dock.w - g) * 0.5, y0, g, g)),
            name: "tray",
            color: lift,
        });
        let label = Rect::new(dock.x, y0 + g + gap, dock.w, th);
        out.push(Node::Text {
            rect: put(fw, fh, label),
            text: "Drop files here to pin them".to_string(),
            style: TextStyle {
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.55 * (1.0 - drag)),
                align: Align::Center,
                ..style
            },
        });
        out.push(Node::Text {
            rect: put(fw, fh, label),
            text: "Let go to pin".to_string(),
            style: TextStyle {
                color: Rgba::rgba(0.1, 0.1, 0.1, 0.85 * drag),
                align: Align::Center,
                ..style
            },
        });
        return out;
    }

    let page = page.min(pages(total) - 1);
    let first = page * PAGE;
    let rects = thumb_rects(fw, fh, top, total, aspect, page);
    // One row of tiles is tall enough to carry a name under each; a full
    // three-row page is not, so the grid takes all the height.
    let show_labels = rects.len().div_ceil(COLS) == 1;
    let th = line_height(&TextStyle::numeric(10.0));
    for (r, tile) in rects.iter().copied().zip(first..total) {
        let hot = hover == Some(tile);
        // A tile that just arrived settles in: full geometry, fading up and
        // drifting down into place. A delayed tile is still at zero and stays
        // out of the scene until its turn, so a batch cascades one by one.
        let p = pop.get(tile).copied().unwrap_or(1.0);
        if p <= 0.01 {
            continue;
        }

        let start = out.len();
        if hot {
            out.push(hover_halo(r));
        }
        // Every item lives in its own card: solid gray `#272627`, solid 1 px
        // border, iOS-style rounded corners, with air between card and art.
        out.push(Node::RoundRect {
            rect: put(fw, fh, r),
            radii: CornerRadii::uniform(TILE_RADIUS),
            fill: TILE_BG,
        });
        out.extend(ring(r, if hot { HOVER_RING } else { TILE_BORDER }));

        let (inner, label_rect, bar) = card_parts(r, show_labels);

        if tile < items.len() {
            let item = &items[tile];
            if item.thumb.0 != 0 {
                // The picture sits inset in the card, rounded to match it, and
                // covers the slot so a wide shot never letterboxes.
                out.push(Node::Image {
                    opacity: 1.0,
                    blur: 0.0,
                    cover: true,
                    rect: put(fw, fh, inner),
                    handle: item.thumb,
                    radii: CornerRadii::uniform(INNER_RADIUS),
                });
            } else {
                out.push(Node::RoundRect {
                    rect: put(fw, fh, inner),
                    radii: CornerRadii::uniform(INNER_RADIUS),
                    fill: if item.exists() {
                        Rgba::rgba(0.0, 0.0, 0.0, 0.22)
                    } else {
                        GONE_FILL
                    },
                });
                // No picture, so the tile names the file by its extension, the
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
                    rect: put(
                        fw,
                        fh,
                        Rect::new(inner.x, inner.y + (inner.h - lh) / 2.0, inner.w, lh),
                    ),
                    text: ext,
                    style: TextStyle {
                        color: Rgba::rgba(1.0, 1.0, 1.0, 0.5),
                        align: Align::Center,
                        ..style
                    },
                });
            }
            if let Some(lr) = label_rect {
                let mut label = item.label();
                // Long names are shortened to fit the card and centred under
                // the art; no ellipsis is ever drawn.
                if label.chars().count() > LABEL_CHARS {
                    label = label.chars().take(LABEL_CHARS).collect::<String>();
                }
                out.push(Node::Text {
                    rect: put(fw, fh, Rect::new(lr.x, lr.y, lr.w, th.min(lr.h))),
                    text: label,
                    style: TextStyle {
                        color: Rgba::rgba(1.0, 1.0, 1.0, if item.exists() { 0.88 } else { 0.4 }),
                        align: Align::Center,
                        ..TextStyle::numeric(10.0)
                    },
                });
            }
        } else {
            let e = &clips[tile - items.len()];
            out.push(Node::RoundRect {
                rect: put(fw, fh, inner),
                radii: CornerRadii::uniform(INNER_RADIUS),
                fill: Rgba::rgba(0.0, 0.0, 0.0, 0.22),
            });
            let glyph_style = TextStyle::numeric(11.0);
            let glyph_lh = line_height(&glyph_style);
            out.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(inner.x, inner.y + (inner.h - glyph_lh) / 2.0, inner.w, glyph_lh),
                ),
                text: e.kind.to_string(),
                style: TextStyle {
                    color: Rgba::rgba(1.0, 1.0, 1.0, 0.5),
                    align: Align::Center,
                    ..glyph_style
                },
            });
            if let Some(lr) = label_rect {
                out.push(Node::Text {
                    rect: put(fw, fh, Rect::new(lr.x, lr.y, lr.w, th.min(lr.h))),
                    text: e.preview(LABEL_CHARS),
                    style: TextStyle {
                        color: Rgba::rgba(1.0, 1.0, 1.0, 0.88),
                        align: Align::Center,
                        ..TextStyle::numeric(10.0)
                    },
                });
            }
        }

        // Bottom progress bar: a white line that sweeps left to right inside
        // the card while a just-dropped item settles in. A drop target gets
        // its own phase; settled tiles draw none.
        let drop_frac = drop
            .filter(|(di, _)| *di == tile)
            .map(|(_, t)| (t / DROP_FILL).clamp(0.0, 1.0));
        let frac = drop_frac.unwrap_or_else(|| p.clamp(0.0, 1.0));
        if frac < 1.0 || drop_frac.is_some() {
            let w = bar.w * frac;
            if w > 0.0 {
                out.push(Node::RoundRect {
                    rect: put(
                        fw,
                        fh,
                        Rect::new(bar.x, bar.y, w.max(bar.h), bar.h),
                    ),
                    radii: CornerRadii::uniform(bar.h * 0.5),
                    fill: Rgba::WHITE,
                });
            }
        }
        settle_tile(&mut out[start..], p);
    }

    // Dots: one per page, the current one filled. A dot is its own hit target.
    for (i, d) in dot_rects(fw, fh, top, total, aspect)
        .iter()
        .copied()
        .enumerate()
    {
        out.push(Node::RoundRect {
            rect: put(fw, fh, d),
            radii: CornerRadii::uniform(d.w * 0.5),
            fill: if i == page { ACCENT } else { DOT_IDLE },
        });
    }

    out
}

/// A card's inner geometry: the rounded preview square (inset by `CARD_PAD`),
/// the centered name line under it when the page is a single row, and the
/// bottom progress-bar track.
fn card_parts(r: Rect, with_label: bool) -> (Rect, Option<Rect>, Rect) {
    let side = (r.w.min(r.h) - CARD_PAD * 2.0).max(0.0);
    let inner = Rect::new(
        r.x + (r.w - side) * 0.5,
        if with_label {
            r.y + CARD_PAD
        } else {
            r.y + (r.h - side) * 0.5
        },
        side,
        side,
    );
    let label = with_label.then(|| {
        Rect::new(
            r.x + CARD_PAD,
            inner.max_y() + CARD_GAP,
            (r.w - CARD_PAD * 2.0).max(0.0),
            CARD_LABEL_H,
        )
    });
    let bar = Rect::new(
        r.x + CARD_PAD,
        r.y + r.h - CARD_BAR_PAD - CARD_BAR_H,
        (r.w - CARD_PAD * 2.0).max(0.0),
        CARD_BAR_H,
    );
    (inner, label, bar)
}

/// Ease a just-arrived tile's nodes toward their resting state: fade on, and
/// a short downward drift that closes to zero, so a batch cascades instead of
/// popping. `p` is clamped; settled tiles are left pixel-identical.
fn settle_tile(nodes: &mut [Node], p: f32) {
    let p = p.clamp(0.0, 1.0);
    if p >= 1.0 {
        return;
    }
    for n in nodes {
        crate::ui::fade_node(n, p);
        n.translate(0.0, crate::ui::SWAP_RISE_PX * (1.0 - p));
    }
}

/// Dashes along the outline of `rect`'s rounded edge — the dock's drop-zone
/// border. The scene has no stroke node, so each dash is a one-pixel rounded
/// bar. The outline is walked by arc length, so the dashes bend through the
/// corners with the fill instead of squaring them off.
fn dashed_border(rect: Rect, radius: f32, drag: f32) -> Vec<Node> {
    const DASH_LEN: f32 = 5.0;
    const PITCH: f32 = 11.0;
    let ink = blend(DASH_INK, DASH_ACCEPT, drag);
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
                    fill: ink,
                }),
                None => out.extend(pts.iter().map(|&(px, py)| Node::RoundRect {
                    rect: Rect::new(px as f32, py as f32, 1.0, 1.0),
                    radii: CornerRadii::uniform(0.5),
                    fill: ink,
                })),
            }
        }
        s += PITCH;
    }
    out
}

/// A one-pixel solid border drawn as four bars — the scene has no stroke node.
fn ring(r: Rect, color: Rgba) -> Vec<Node> {
    const W: f32 = 1.0;
    let bar = |rect: Rect| Node::RoundRect {
        rect,
        radii: CornerRadii::uniform(0.5),
        fill: color,
    };
    vec![
        bar(Rect::new(r.x, r.y, r.w, W)),
        bar(Rect::new(r.x, r.y + r.h - W, r.w, W)),
        bar(Rect::new(r.x, r.y, W, r.h)),
        bar(Rect::new(r.x + r.w - W, r.y, W, r.h)),
    ]
}

/// What panel-space `(x, y)` hits: a thumbnail's combined index (files first,
/// then `clips` entries) on `page`.
#[allow(clippy::too_many_arguments)]
pub fn tile_at(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    clips: usize,
    page: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<usize> {
    let total = items.len() + clips;
    thumb_rects(fw, fh, top, total, aspect, page)
        .iter()
        .position(|r| r.contains(x, y))
        .map(|local| page.min(pages(total) - 1) * PAGE + local)
}

/// What a click hits on the shelf: the Camera tile, a page dot, or a
/// thumbnail's combined index (pinned files first, then clipboard entries).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// The Camera tile: copy the live frame, or start the pipeline.
    Camera,
    /// A thumbnail under `index`.
    Tile(usize),
    /// A page dot: turn the dock to this page.
    Page(usize),
}

impl Hit {
    /// The hover slot this hit occupies. A thumbnail's combined index; the
    /// Camera tile and the dots wear no lift, so their slot matches no tile.
    pub fn index(self) -> usize {
        match self {
            Hit::Tile(i) => i,
            Hit::Camera | Hit::Page(_) => usize::MAX,
        }
    }
}

/// The same geometry as [`tile_at`], resolved to what to act on.
#[allow(clippy::too_many_arguments)]
pub fn click(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    clips: usize,
    page: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<Hit> {
    if camera_rect(fw, top, aspect).contains(x, y) {
        return Some(Hit::Camera);
    }
    if let Some(i) = dot_at(fw, fh, top, items.len() + clips, x, y, aspect) {
        return Some(Hit::Page(i));
    }
    tile_at(fw, fh, top, items, clips, page, x, y, aspect).map(Hit::Tile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scene::ImageHandle;

    fn item(path: &str) -> Item {
        Item {
            path: path.into(),
            thumb: ImageHandle::default(),
        }
    }

    const FW: f32 = 420.0;
    const FH: f32 = 340.0;

    #[test]
    fn the_dock_holds_fifteen_tiles_a_page() {
        assert_eq!(PAGE, 15);
        assert_eq!(pages(0), 1);
        assert_eq!(pages(15), 1);
        assert_eq!(pages(16), 2);
        assert_eq!(thumb_rects(FW, FH, 0.0, 16, FEED_ASPECT, 1).len(), 1);
        assert_eq!(dot_rects(FW, FH, 0.0, 16, FEED_ASPECT).len(), 2);
        assert!(dot_rects(FW, FH, 0.0, 15, FEED_ASPECT).is_empty());
    }

    #[test]
    fn the_dashed_rim_runs_round_all_four_sides() {
        let dock = dock_rect(FW, FH, 0.0, FEED_ASPECT);
        let dashes = dashed_border(dock, DOCK_RADIUS, 0.0);
        for n in &dashes {
            let Node::RoundRect { rect, .. } = n else {
                panic!("every dash is a bar");
            };
            assert!(rect.w > 0.0 && rect.h > 0.0, "dash has no area: {rect:?}");
        }
        let on = |edge: &dyn Fn(f32, f32) -> bool| {
            dashes.iter().any(|n| {
                matches!(n, Node::RoundRect { rect, .. }
                    if edge(rect.x, rect.y))
            })
        };
        assert!(on(&|_, y| (y - dock.y).abs() < 1.0), "top edge");
        assert!(on(&|_, y| (y - dock.y - dock.h).abs() < 1.0), "bottom edge");
        assert!(on(&|x, _| (x - dock.x).abs() < 1.0), "left edge");
        assert!(on(&|x, _| (x - dock.x - dock.w).abs() < 1.0), "right edge");
    }

    #[test]
    fn tiles_stay_inside_the_dock_and_do_not_overlap() {
        let dock = dock_rect(FW, FH, 0.0, FEED_ASPECT);
        let rects = thumb_rects(FW, FH, 0.0, PAGE, FEED_ASPECT, 0);
        assert_eq!(rects.len(), PAGE);
        for (i, r) in rects.iter().enumerate() {
            assert!(r.x >= dock.x && r.x + r.w <= dock.x + dock.w);
            assert!(r.y >= dock.y && r.y + r.h <= dock.y + dock.h);
            for q in &rects[i + 1..] {
                assert!(
                    !(r.x < q.max_x() && q.x < r.max_x() && r.y < q.max_y() && q.y < r.max_y())
                );
            }
        }
    }

    #[test]
    fn one_row_cards_are_tall_rectangles_and_multi_row_cards_are_squares() {
        let one = thumb_rects(FW, FH, 0.0, 3, FEED_ASPECT, 0);
        assert!(one[0].h > one[0].w, "one row card is a soft rectangle");
        let two = thumb_rects(FW, FH, 0.0, 6, FEED_ASPECT, 0);
        assert_eq!(two[0].w, two[0].h, "two row cards are squares");
        let parts = card_parts(one[0], true);
        assert!(parts.0.x > one[0].x && parts.0.y > one[0].y, "art is inset");
        assert!(parts.1.is_some(), "one row carries the name");
        assert!(card_parts(two[0], false).1.is_none(), "two rows hide it");
        assert!(parts.2.y + parts.2.h <= one[0].max_y(), "bar sits in card");
    }

    #[test]
    fn camera_sits_above_the_dock() {
        let cam = camera_rect(FW, 0.0, FEED_ASPECT);
        let dock = dock_rect(FW, FH, 0.0, FEED_ASPECT);
        assert_eq!(cam.x, PANEL_PAD);
        assert_eq!(dock.x, cam.x + cam.w + ZONE_GAP);
        assert_eq!(dock.x + dock.w, FW - PANEL_PAD);
    }

    #[test]
    fn a_dot_takes_a_tap_well_outside_its_four_pixels() {
        let dots = dot_rects(FW, FH, 0.0, 16, FEED_ASPECT);
        let d = dots[1];
        let (cx, cy) = (d.x + d.w * 0.5, d.y + d.h * 0.5);
        assert_eq!(
            dot_at(FW, FH, 0.0, 16, cx + 5.0, cy + 7.0, FEED_ASPECT),
            Some(1)
        );
        assert_eq!(dot_at(FW, FH, 0.0, 16, cx, cy + 9.0, FEED_ASPECT), None);
    }

    #[test]
    fn tile_at_and_click_agree_on_page_two() {
        let items: Vec<_> = (0..16).map(|i| item(&format!("{i}.png"))).collect();
        let r = thumb_rects(FW, FH, 0.0, 16, FEED_ASPECT, 1)[0];
        assert_eq!(
            tile_at(FW, FH, 0.0, &items, 0, 1, r.x + 2.0, r.y + 2.0, FEED_ASPECT),
            Some(15)
        );
        assert_eq!(
            click(FW, FH, 0.0, &items, 0, 1, r.x + 2.0, r.y + 2.0, FEED_ASPECT),
            Some(Hit::Tile(15))
        );
        let dot = dot_rects(FW, FH, 0.0, 16, FEED_ASPECT)[1];
        assert_eq!(
            click(
                FW,
                FH,
                0.0,
                &items,
                0,
                1,
                dot.x + 1.0,
                dot.y + 1.0,
                FEED_ASPECT
            ),
            Some(Hit::Page(1))
        );
        assert_eq!(Hit::Tile(15).index(), 15);
    }
}
