//! Shelf tab: a Camera tile over a paged dock of pinned files. Clipboard
//! history lives on the Clipboard tab and never leaks into this dock. The dock
//! plate itself takes the drop: a `#171717` plate on the Camera tile's
//! continuous corners, with a bold dashed rim that thickens in place as a drag
//! goes live. The plate never changes colour; only the rim answers.
//!
//! Pure builder, same contract as `ui::calendar`: `content(fw, fh, top, items,
//! page, hover_t, drag, pop, camera, frame, drop)` returns scene nodes in panel
//! space and reads nothing else. A newly pinned file appends to the end; one
//! page holds [`PAGE`] tiles, dots under the grid turn the page.
//!
//! A thumbnail draws the file's own bytes when WIC can decode them, and the
//! file's extension otherwise. Click routing lives in the app, the geometry
//! here so drawing and hit-testing cannot disagree.

use crate::core::geom::{squircle_segments, CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle};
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
/// The dock plate sits darker than the tile cards: `#171717`.
const DOCK_FILL: Rgba = Rgba::rgba(23.0 / 255.0, 23.0 / 255.0, 23.0 / 255.0, 1.0);
/// Cards and the dock share one continuous-corner radius.
const DOCK_RADIUS: f32 = TILE_RADIUS;
/// The resting dashed rim's ink; it rides the plate's own corners. A quiet
/// gray wash that composites over `DOCK_FILL` to about `#4A4A4A`, the same
/// visual weight as the item cards' borders, instead of a bright white rim.
/// Drag still lifts it toward white to read as a live drop target.
const DASH_INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.22);
/// Rim width at rest and at full drag. The drag only thickens the dashes;
/// the plate itself stays `DOCK_FILL` throughout.
const DASH_THICK: f32 = 2.0;
const DASH_DRAG_THICK: f32 = 3.0;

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
/// Hovered card background: a touch lighter than `TILE_BG` so the lift reads.
const TILE_BG_HOVER: Rgba = Rgba::rgba(52.0 / 255.0, 51.0 / 255.0, 52.0 / 255.0, 1.0);
const HOVER_RING: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.60);
/// Floating hover ring: a rounded outline sitting just outside the card.
const HOVER_GAP: f32 = 2.0;
const HOVER_STROKE: f32 = 1.5;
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

/// One tile's cell on `page` (clamped like the draw), by combined item index.
/// `None` when that index is not on the visible page.
pub fn tile_rect(
    fw: f32,
    fh: f32,
    top: f32,
    count: usize,
    page: usize,
    index: usize,
    aspect: f32,
) -> Option<Rect> {
    let page = page.min(pages(count).saturating_sub(1));
    let local = index.checked_sub(page * PAGE)?;
    thumb_rects(fw, fh, top, count, aspect, page)
        .get(local)
        .copied()
}

/// Whether tiles on `page` carry their name line: yes only on a one-row page.
pub fn labels_shown(fw: f32, fh: f32, top: f32, count: usize, page: usize, aspect: f32) -> bool {
    thumb_rects(fw, fh, top, count, aspect, page)
        .len()
        .div_ceil(COLS)
        == 1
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

/// A floating rounded outline around the hovered card, driven by its hover
/// spring. As `t` goes 0..1 the ring peels off the card edge, thickens and
/// fades in; the inner cut-out matches the dock plate so the gap stays clean.
fn hover_ring(r: Rect, t: f32) -> Vec<Node> {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.001 {
        return Vec::new();
    }
    let gap = HOVER_GAP * t;
    let stroke = HOVER_STROKE * t;
    let grow = gap + stroke;
    let outer = Rect::new(r.x - grow, r.y - grow, r.w + grow * 2.0, r.h + grow * 2.0);
    let inner = Rect::new(r.x - gap, r.y - gap, r.w + gap * 2.0, r.h + gap * 2.0);
    let ink = Rgba::rgba(HOVER_RING.r, HOVER_RING.g, HOVER_RING.b, HOVER_RING.a * t);
    vec![
        Node::RoundRect {
            rect: outer,
            radii: CornerRadii::uniform(TILE_RADIUS + grow),
            fill: ink,
        },
        Node::RoundRect {
            rect: inner,
            radii: CornerRadii::uniform(TILE_RADIUS + gap),
            fill: DOCK_FILL,
        },
    ]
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
    page: usize,
    // Per-tile hover progress, 0..1: 0 rests, 1 is fully lit. The hover
    // spring lives in the app so the ring eases in and out instead of snapping.
    hover_t: &[f32],
    // Drag progress, 0..1: the dashed rim thickens and brightens with it, so
    // the target answers the instant a drag starts and settles after a drop.
    // The plate keeps `DOCK_FILL`; dragging never flips the background white.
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
    let total = items.len();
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

    // Dock plate: solid `#171717` on the Camera tile's continuous corners,
    // with its dashed rim riding those corners at rest. A live drag thickens
    // and brightens the rim in place; the plate stays exactly `DOCK_FILL`.
    let plate = put(fw, fh, dock);
    out.push(Node::RoundRect {
        rect: plate,
        radii: CornerRadii::uniform(DOCK_RADIUS),
        fill: DOCK_FILL,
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
            Rgba::rgba(1.0, 1.0, 1.0, 0.95),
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
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.9 * drag),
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
        let hot_t = hover_t.get(tile).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        // A tile that just arrived settles in: full geometry, fading up and
        // drifting down into place. A delayed tile is still at zero and stays
        // out of the scene until its turn, so a batch cascades one by one.
        let p = pop.get(tile).copied().unwrap_or(1.0);
        if p <= 0.01 {
            continue;
        }

        let start = out.len();
        // The floating ring sits outside the card, so it is drawn first; the
        // card then covers the ring's dock-coloured cut-out.
        out.extend(hover_ring(r, hot_t));
        // Every item lives in its own card: solid gray `#272627`, a 1 px rim
        // following the rounded corners, with air between card and art. The
        // rim is an outer rounded rect under an inset fill — four square bars
        // cut the corners off and read as a box drawn around the card.
        let edge = blend(TILE_BORDER, Rgba::rgba(1.0, 1.0, 1.0, 0.30), hot_t);
        out.push(Node::RoundRect {
            rect: put(fw, fh, r),
            radii: CornerRadii::uniform(TILE_RADIUS),
            fill: edge,
        });
        let inset = put(
            fw,
            fh,
            Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0),
        );
        out.push(Node::RoundRect {
            rect: inset,
            radii: CornerRadii::uniform(TILE_RADIUS - 1.0),
            fill: blend(TILE_BG, TILE_BG_HOVER, hot_t),
        });

        let (_, _, bar) = card_parts(r, show_labels);

        let item = &items[tile];
        out.extend(card_face(fw, fh, r, item, show_labels, th));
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
                    rect: put(fw, fh, Rect::new(bar.x, bar.y, w.max(bar.h), bar.h)),
                    radii: CornerRadii::uniform(bar.h * 0.5),
                    fill: Rgba::WHITE,
                });
            }
        }
        settle_tile(&mut out[start..], p);
        // A small iOS-style lift on hover: the whole tile, ring included,
        // rises a hair as it lights up, eased by the same hover spring.
        if hot_t > 0.001 {
            let lift = -1.5 * hot_t;
            for n in &mut out[start..] {
                n.translate(0.0, lift);
            }
        }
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

/// A card's face — the rounded preview (or its extension plate), and the
/// centred name under it when the page has one row. Kept separate so the
/// delete dust can replay the exact tile it replaces before dissolving it.
fn card_face(fw: f32, fh: f32, r: Rect, item: &Item, with_label: bool, th: f32) -> Vec<Node> {
    let (inner, label_rect, _) = card_parts(r, with_label);
    let mut nodes = Vec::new();
    if item.thumb.0 != 0 {
        // The picture sits inset in the card, rounded to match it, and
        // covers the slot so a wide shot never letterboxes.
        nodes.push(Node::Image {
            opacity: 1.0,
            blur: 0.0,
            cover: true,
            src: None,
            rect: put(fw, fh, inner),
            handle: item.thumb,
            radii: CornerRadii::uniform(INNER_RADIUS),
        });
    } else {
        nodes.push(Node::RoundRect {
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
        nodes.push(Node::Text {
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
        nodes.push(Node::Text {
            rect: put(fw, fh, Rect::new(lr.x, lr.y, lr.w, th.min(lr.h))),
            text: label,
            style: TextStyle {
                color: Rgba::rgba(1.0, 1.0, 1.0, if item.exists() { 0.88 } else { 0.4 }),
                align: Align::Center,
                ..TextStyle::numeric(10.0)
            },
        });
    }
    nodes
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

/// Lifetime of a delete dust burst in seconds, including every mote's delay.
pub const DUST_LIFE: f32 = 0.78;
/// How long the card face itself lingers before it has fully dissolved.
const DUST_GHOST_LIFE: f32 = 0.22;
/// Motes per deleted tile, laid out on a regular grid with jitter so the
/// very first instants already sample the whole card instead of one blob.
const DUST_COUNT: usize = 56;
const DUST_COLS: usize = 8;
const DUST_ROWS: usize = DUST_COUNT / DUST_COLS;

/// One tile deleted from the shelf, kept for the short dissolve that replaces
/// it. `rect` and `item` are the tile as it last sat on screen; the app owns
/// the burst list and steps [`Dust::age`] on the frame clock.
#[derive(Debug, Clone)]
pub struct Dust {
    pub rect: Rect,
    pub item: Item,
    pub with_label: bool,
    pub seed: u64,
    pub age: f32,
}

impl Dust {
    /// Freeze a deleted tile at its on-screen cell. The path seeds the mote
    /// pattern, so deleting the same file plays the same dissolve.
    pub fn new(rect: Rect, item: Item, with_label: bool) -> Self {
        let mut seed = 0xcbf2_9ce4_8422_2325u64;
        for byte in item.path.bytes() {
            seed ^= byte as u64;
            seed = seed.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Self {
            rect,
            item,
            with_label,
            seed,
            age: 0.0,
        }
    }
}

/// SplitMix64 finalizer: deterministic, well-mixed draws from the path seed.
fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// One uniform 0..1 draw for mote `i`, channel `pick`.
fn mote_unit(seed: u64, i: usize, pick: u32) -> f32 {
    let key = seed
        ^ (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (pick as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
    (mix64(key) >> 40) as f32 / 16_777_216.0
}

/// Transient dissolve for tiles removed from the shelf: the deleted card's
/// own face holds for a blink, then lets go into a cloud of small light motes.
/// The motes rise, drift apart and shrink to nothing; after [`DUST_LIFE`] none
/// are emitted, and the app drops the finished bursts from its state.
pub fn dust(fw: f32, fh: f32, bursts: &[Dust]) -> Vec<Node> {
    let mut out = Vec::new();
    let th = line_height(&TextStyle::numeric(10.0));
    for burst in bursts {
        let age = burst.age;
        if !age.is_finite() || age < 0.0 || age >= DUST_LIFE {
            continue;
        }
        let r = burst.rect;
        if r.w <= 0.0 || r.h <= 0.0 {
            continue;
        }

        // The card face lingers just long enough to read as the deleted tile
        // and not an empty gap; it fades fast while the motes pick up its ink.
        let g = (age / DUST_GHOST_LIFE).clamp(0.0, 1.0);
        if g < 1.0 {
            let alpha = (1.0 - g).powf(1.6);
            let mut ghost = Vec::with_capacity(8);
            ghost.push(Node::RoundRect {
                rect: put(fw, fh, r),
                radii: CornerRadii::uniform(TILE_RADIUS),
                fill: TILE_BORDER,
            });
            ghost.push(Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0),
                ),
                radii: CornerRadii::uniform(TILE_RADIUS - 1.0),
                fill: TILE_BG,
            });
            ghost.extend(card_face(fw, fh, r, &burst.item, burst.with_label, th));
            for node in &mut ghost {
                crate::ui::fade_node(node, alpha);
            }
            out.extend(ghost);
        }

        let scale = (r.w.min(r.h) / 64.0).clamp(0.75, 1.4);
        for i in 0..DUST_COUNT {
            let r0 = mote_unit(burst.seed, i, 0);
            let r1 = mote_unit(burst.seed, i, 1);
            let r2 = mote_unit(burst.seed, i, 2);
            let r3 = mote_unit(burst.seed, i, 3);
            let r4 = mote_unit(burst.seed, i, 4);
            let r5 = mote_unit(burst.seed, i, 5);
            let r6 = mote_unit(burst.seed, i, 6);
            let r7 = mote_unit(burst.seed, i, 7);
            let r8 = mote_unit(burst.seed, i, 8);
            let r9 = mote_unit(burst.seed, i, 9);

            // Each mote leaves its patch of the card a little later; the
            // stagger plus the mote's own life always ends by DUST_LIFE.
            let delay = 0.18 * r0.powf(1.4);
            let local = age - delay;
            if local <= 0.0 {
                continue;
            }
            let life = 0.42 + 0.18 * r1;
            let q = (local / life).clamp(0.0, 1.0);
            let fade_in = (q / 0.10).min(1.0);
            let fade_out = (1.0 - q).powf(1.5);
            let alpha = fade_in * fade_out * (0.55 + 0.35 * r2);
            if alpha <= 0.004 {
                continue;
            }

            let col = i % DUST_COLS;
            let row = i / DUST_COLS;
            let u = (col as f32 + 0.18 + 0.64 * r3) / DUST_COLS as f32;
            let v = (row as f32 + 0.18 + 0.64 * r4) / DUST_ROWS as f32;
            let px = r.x + 1.0 + u * (r.w - 2.0);
            let py = r.y + 1.0 + v * (r.h - 2.0);

            // Fast-out drift: lift off the card, spread sideways, flutter a
            // touch, then ease under a little gravity near the end.
            let e = 1.0 - (1.0 - q).powi(3);
            let nx = (u - 0.5) * 2.0;
            let ny = (v - 0.5) * 2.0;
            let side = r5 * 2.0 - 1.0;
            let vx = (nx * 11.0 + side * (5.0 + 7.0 * r6)) * scale;
            let vy = (-18.0 - 12.0 * r7 + ny * 5.0) * scale;
            let flutter = side * (1.0 + 3.0 * r6) * (q * std::f32::consts::PI).sin() * scale;
            let x = px + vx * e + flutter;
            let y = py + vy * e + 9.0 * q * q * scale;

            let half = ((0.55 + 0.95 * r8) * scale * (1.0 - 0.72 * q)).max(0.0);
            if half <= 0.01 {
                continue;
            }
            // Card ink: a few accent glints, mostly white and warm gray dust.
            let (cr, cg, cb) = if r9 < 0.12 {
                (ACCENT.r, ACCENT.g, ACCENT.b)
            } else if r9 < 0.58 {
                (1.0, 1.0, 1.0)
            } else {
                (0.84, 0.84, 0.87)
            };
            out.push(Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(x - half, y - half, half * 2.0, half * 2.0),
                ),
                radii: CornerRadii::uniform(half),
                fill: Rgba::rgba(cr, cg, cb, alpha),
            });
        }
    }
    out
}

/// Dashes along the outline of `rect`'s rounded edge — the dock's drop-zone
/// border. The scene has no stroke node, so each dash is a chain of small
/// round stamps following the same squircle as the fill. Walking by arc length
/// keeps one rhythm across every edge and bends each dash through the corners
/// instead of squaring them off; the stamps overlap on straight runs into a
/// clean 2 px line and thicken to 3 px while a drag is live.
fn dashed_border(rect: Rect, radius: f32, drag: f32) -> Vec<Node> {
    const DASH_LEN: f32 = 6.0;
    const PITCH: f32 = 12.0;
    /// Centre spacing inside one dash. Well under the stroke width so the
    /// stamps fuse into a continuous capsule instead of a dotted line.
    const SAMPLE_STEP: f32 = 0.75;
    let thick = DASH_THICK + (DASH_DRAG_THICK - DASH_THICK) * drag.clamp(0.0, 1.0);
    let ink = Rgba::rgba(
        1.0,
        1.0,
        1.0,
        DASH_INK.a + (0.9 - DASH_INK.a) * drag.clamp(0.0, 1.0),
    );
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
        let end = (s + DASH_LEN).min(total);
        let steps = (((end - s) / SAMPLE_STEP).ceil() as usize).max(1);
        for k in 0..=steps {
            let t = s + (end - s) * k as f32 / steps as f32;
            let (px, py) = point_at(t);
            out.push(Node::RoundRect {
                rect: Rect::new(px - thick * 0.5, py - thick * 0.5, thick, thick),
                radii: CornerRadii::uniform(thick * 0.5),
                fill: ink,
            });
        }
        s += PITCH;
    }
    out
}

/// What panel-space `(x, y)` hits: a thumbnail's index on `page`.
#[allow(clippy::too_many_arguments)]
pub fn tile_at(
    fw: f32,
    fh: f32,
    top: f32,
    items: &[Item],
    page: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<usize> {
    let total = items.len();
    thumb_rects(fw, fh, top, total, aspect, page)
        .iter()
        .position(|r| r.contains(x, y))
        .map(|local| page.min(pages(total) - 1) * PAGE + local)
}

/// What a click hits on the shelf: the Camera tile, a page dot, or a
/// thumbnail index.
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
    /// The hover slot this hit occupies. A thumbnail's index; the Camera
    /// tile and the dots wear no lift, so their slot matches no tile.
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
    page: usize,
    x: f32,
    y: f32,
    aspect: f32,
) -> Option<Hit> {
    if camera_rect(fw, top, aspect).contains(x, y) {
        return Some(Hit::Camera);
    }
    if let Some(i) = dot_at(fw, fh, top, items.len(), x, y, aspect) {
        return Some(Hit::Page(i));
    }
    tile_at(fw, fh, top, items, page, x, y, aspect).map(Hit::Tile)
}

/// Context menu width. Wide enough for the longest label with breathing room.
pub const MENU_W: f32 = 196.0;
/// One action row.
const MENU_ROW_H: f32 = 30.0;
/// Inset between the plate edge and every row.
const MENU_PAD: f32 = 5.0;
/// Gap that holds the hairline before the destructive row.
const MENU_SEP_H: f32 = 9.0;
/// Margin kept between the menu and the panel edge.
const MENU_MARGIN: f32 = 8.0;
const MENU_RADIUS: f32 = 12.0;
const MENU_ROW_RADIUS: f32 = 8.0;
/// Menu labels, in draw/hit order.
pub const MENU_LABELS: [&str; 4] = ["Open", "Show in Explorer", "Copy path", "Remove from shelf"];
/// The separator sits above this row index.
const MENU_SEP_BEFORE: usize = 3;
const MENU_H: f32 = MENU_PAD * 2.0 + MENU_ROW_H * MENU_LABELS.len() as f32 + MENU_SEP_H;
const MENU_FILL: Rgba = Rgba::rgba(39.0 / 255.0, 38.0 / 255.0, 39.0 / 255.0, 1.0);
const MENU_BORDER: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.18);
const MENU_HOVER: Rgba = Rgba::rgba(52.0 / 255.0, 51.0 / 255.0, 52.0 / 255.0, 1.0);
const MENU_INK: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.94);
const MENU_INK_HOVER: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 1.0);
const MENU_SEP: Rgba = Rgba::rgba(1.0, 1.0, 1.0, 0.14);

/// An open shelf context menu: which file it acts on, where the right-click
/// landed, and which row the cursor is over.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub path: String,
    pub x: f32,
    pub y: f32,
    pub hover: Option<usize>,
}

/// The action a menu row performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Open,
    ShowInExplorer,
    CopyPath,
    Remove,
}

impl MenuAction {
    /// Every action in row order; indexes match [`menu_hit`].
    pub const ALL: [MenuAction; 4] = [
        MenuAction::Open,
        MenuAction::ShowInExplorer,
        MenuAction::CopyPath,
        MenuAction::Remove,
    ];

    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }
}

/// The menu plate, clamped inside the panel so a right-click near an edge
/// never pushes rows off-screen. Drawing and hit-testing both read this.
pub fn menu_rect(fw: f32, fh: f32, menu: &Menu) -> Rect {
    let max_x = (fw - MENU_W - MENU_MARGIN).max(MENU_MARGIN);
    let max_y = (fh - MENU_H - MENU_MARGIN).max(MENU_MARGIN);
    Rect::new(
        menu.x.clamp(MENU_MARGIN, max_x),
        menu.y.clamp(MENU_MARGIN, max_y),
        MENU_W,
        MENU_H,
    )
}

/// Row hit rects, in label order. The separator gap is not part of any row.
pub fn menu_rows(fw: f32, fh: f32, menu: &Menu) -> [Rect; MENU_LABELS.len()] {
    let r = menu_rect(fw, fh, menu);
    let mut rows = [Rect::new(0.0, 0.0, 0.0, 0.0); MENU_LABELS.len()];
    let mut y = r.y + MENU_PAD;
    for (i, row) in rows.iter_mut().enumerate() {
        if i == MENU_SEP_BEFORE {
            y += MENU_SEP_H;
        }
        *row = Rect::new(
            r.x + MENU_PAD,
            y,
            (r.w - MENU_PAD * 2.0).max(0.0),
            MENU_ROW_H,
        );
        y += MENU_ROW_H;
    }
    rows
}

/// True when `(x, y)` lands anywhere on the menu plate (including padding
/// and the separator), so a click there can be consumed without dismissing.
pub fn menu_contains(fw: f32, fh: f32, menu: &Menu, x: f32, y: f32) -> bool {
    menu_rect(fw, fh, menu).contains(x, y)
}

/// Which action row `(x, y)` hits, if any. `None` covers padding, the
/// separator and everything outside the plate.
pub fn menu_hit(fw: f32, fh: f32, menu: &Menu, x: f32, y: f32) -> Option<usize> {
    if !menu_contains(fw, fh, menu, x, y) {
        return None;
    }
    menu_rows(fw, fh, menu)
        .iter()
        .position(|r| r.contains(x, y))
}

/// How small the context menu starts its pop: iOS context menus grow out of
/// the pointer instead of fading in at full size.
const MENU_POP_FROM: f32 = 0.88;
/// How far above its resting spot the menu starts as it drops in, logical px.
const MENU_DROP_PX: f32 = 5.0;

/// Scale one menu node about the pop anchor. Only the menu's plates and
/// labels arrive here, so a plate's corners and a label's glyph size shrink
/// with its box and the whole card reads as one piece.
fn pop_menu_node(node: &mut Node, ax: f32, ay: f32, factor: f32) {
    let r = node.rect();
    let scaled = Rect::new(
        ax + (r.x - ax) * factor,
        ay + (r.y - ay) * factor,
        r.w * factor,
        r.h * factor,
    );
    match node {
        Node::RoundRect { rect, radii, .. } => {
            *rect = scaled;
            radii.top_left *= factor;
            radii.top_right *= factor;
            radii.bottom_right *= factor;
            radii.bottom_left *= factor;
        }
        Node::Text { rect, style, .. } => {
            *rect = scaled;
            style.size *= factor;
        }
        // The menu builder emits only plates and labels today; any other
        // node keeps its size rather than being dropped from the scene.
        _ => {}
    }
}

/// Draw the open context menu with its iOS-style pop-in progress, `progress`
/// from 0 (the pointer-sized seed) to 1 (resting). At rest it returns exactly
/// what [`menu`] does, so settled frames carry no animation residue.
pub fn menu_animated(fw: f32, fh: f32, menu: &Menu, progress: f32) -> Vec<Node> {
    let mut out = self::menu(fw, fh, menu);
    if progress >= 1.0 {
        return out;
    }
    let p = progress.clamp(0.0, 1.0);
    let r = menu_rect(fw, fh, menu);
    let factor = MENU_POP_FROM + (1.0 - MENU_POP_FROM) * p;
    // Grow from the click point when it is inside the clamped plate; near an
    // edge the clamp has pulled the plate inward, so anchor on the nearest
    // point of the plate to the click instead of an off-plate origin.
    let ax = menu.x.clamp(r.x, r.max_x());
    let ay = menu.y.clamp(r.y, r.max_y());
    let drop = -MENU_DROP_PX * (1.0 - p);
    for node in &mut out {
        pop_menu_node(node, ax, ay, factor);
        node.translate(0.0, drop);
        super::fade_node(node, p);
    }
    out
}

/// Draw the open context menu. Pure like the rest of the shelf builder.
pub fn menu(fw: f32, fh: f32, menu: &Menu) -> Vec<Node> {
    let r = menu_rect(fw, fh, menu);
    let rows = menu_rows(fw, fh, menu);
    let mut out = Vec::new();
    // 1 px light border drawn as an outer plate under the inset fill, matching
    // the tile cards' solid-ink treatment.
    out.push(Node::RoundRect {
        rect: r,
        radii: CornerRadii::uniform(MENU_RADIUS),
        fill: MENU_BORDER,
    });
    out.push(Node::RoundRect {
        rect: Rect::new(
            r.x + 1.0,
            r.y + 1.0,
            (r.w - 2.0).max(0.0),
            (r.h - 2.0).max(0.0),
        ),
        radii: CornerRadii::uniform(MENU_RADIUS - 1.0),
        fill: MENU_FILL,
    });
    let sep_y = rows[MENU_SEP_BEFORE - 1].max_y() + (MENU_SEP_H - 1.0) / 2.0;
    out.push(Node::RoundRect {
        rect: Rect::new(
            r.x + MENU_PAD + 6.0,
            sep_y,
            (r.w - (MENU_PAD + 6.0) * 2.0).max(0.0),
            1.0,
        ),
        radii: CornerRadii::uniform(0.5),
        fill: MENU_SEP,
    });
    let base = TextStyle {
        size: 12.5,
        color: MENU_INK,
        ..Default::default()
    };
    let lh = line_height(&base);
    for (i, row) in rows.iter().enumerate() {
        let hovered = menu.hover == Some(i);
        if hovered {
            out.push(Node::RoundRect {
                rect: *row,
                radii: CornerRadii::uniform(MENU_ROW_RADIUS),
                fill: MENU_HOVER,
            });
        }
        out.push(Node::Text {
            rect: Rect::new(
                row.x + 12.0,
                row.y + (row.h - lh) / 2.0,
                (row.w - 24.0).max(1.0),
                lh,
            ),
            text: MENU_LABELS[i].to_string(),
            style: TextStyle {
                color: if hovered { MENU_INK_HOVER } else { MENU_INK },
                ..base.clone()
            },
        });
    }
    out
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
    fn the_dock_keeps_its_color_and_thickens_the_dashed_rim_on_drag() {
        let dock = dock_rect(FW, FH, 0.0, FEED_ASPECT);
        let plate = put(FW, FH, dock);
        let cam = put(FW, FH, camera_rect(FW, 0.0, FEED_ASPECT));
        let rest = content(
            FW,
            FH,
            0.0,
            &[],
            0,
            &[],
            0.0,
            &[],
            crate::ui::CameraState::Off,
            None,
            None,
        );
        let shell = rest
            .iter()
            .find_map(|n| match n {
                Node::RoundRect { rect, fill, radii } if *rect == plate => Some((*fill, *radii)),
                _ => None,
            })
            .expect("dock plate drawn");
        let cam_radii = rest
            .iter()
            .find_map(|n| match n {
                Node::RoundRect { rect, radii, .. } if *rect == cam => Some(*radii),
                _ => None,
            })
            .expect("camera tile drawn");
        assert_eq!(
            shell.0,
            Rgba::rgba(23.0 / 255.0, 23.0 / 255.0, 23.0 / 255.0, 1.0),
            "dock plate is #171717"
        );
        assert_eq!(DOCK_RADIUS, TILE_RADIUS);
        assert_eq!(
            shell.1, cam_radii,
            "dock shares the Camera tile's continuous corners"
        );
        let rest_dashes: Vec<Rect> = rest
            .iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, fill, .. } if *fill == DASH_INK => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(
            rest_dashes.len(),
            dashed_border(dock, DOCK_RADIUS, 0.0).len()
        );
        assert!(rest_dashes
            .iter()
            .all(|r| r.w == DASH_THICK && r.h == DASH_THICK));
        let rest_gray = DOCK_FILL.r + (1.0 - DOCK_FILL.r) * DASH_INK.a;
        assert!(
            rest_gray > DOCK_FILL.r + 0.1 && rest_gray < 0.35,
            "resting rim should be a quiet gray over the #171717 dock, not white: {rest_gray}"
        );
        assert!(
            !rest.iter().any(|n| matches!(
                n,
                Node::RoundRect { fill, .. } if *fill == TILE_BORDER
            )),
            "no solid hairline replaces the dashes"
        );
        let dragged = content(
            FW,
            FH,
            0.0,
            &[],
            0,
            &[],
            1.0,
            &[],
            crate::ui::CameraState::Off,
            None,
            None,
        );
        let dragged_plate = dragged
            .iter()
            .find_map(|n| match n {
                Node::RoundRect { rect, fill, .. } if *rect == plate => Some(*fill),
                _ => None,
            })
            .expect("dock plate drawn while dragging");
        assert_eq!(dragged_plate, shell.0, "drag leaves the plate #171717");
        let drag_dashes: Vec<Rect> = dragged
            .iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, fill, .. }
                    if fill.r > 0.99 && fill.g > 0.99 && fill.b > 0.99 && fill.a > 0.8 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect();
        assert!(!drag_dashes.is_empty(), "rim still drawn while dragging");
        assert!(
            drag_dashes
                .iter()
                .all(|r| r.w == DASH_DRAG_THICK && r.h == DASH_DRAG_THICK),
            "dashes thicken in place while dragging"
        );
    }

    #[test]
    fn the_dashed_rim_runs_round_all_four_sides() {
        let dock = dock_rect(FW, FH, 0.0, FEED_ASPECT);
        let dashes = dashed_border(dock, DOCK_RADIUS, 0.0);
        for n in &dashes {
            let Node::RoundRect { rect, .. } = n else {
                panic!("every dash is a stamp");
            };
            assert!(
                (rect.w - DASH_THICK).abs() < 0.001 && (rect.h - DASH_THICK).abs() < 0.001,
                "dash stamp has the rim thickness: {rect:?}"
            );
        }
        let on = |edge: &dyn Fn(f32, f32) -> bool| {
            dashes.iter().any(|n| {
                matches!(n, Node::RoundRect { rect, .. }
                    if edge(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5))
            })
        };
        assert!(on(&|_, y| (y - dock.y).abs() < 0.01), "top edge");
        assert!(on(&|_, y| (y - dock.max_y()).abs() < 0.01), "bottom edge");
        assert!(on(&|x, _| (x - dock.x).abs() < 0.01), "left edge");
        assert!(on(&|x, _| (x - dock.max_x()).abs() < 0.01), "right edge");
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
            tile_at(FW, FH, 0.0, &items, 1, r.x + 2.0, r.y + 2.0, FEED_ASPECT),
            Some(15)
        );
        assert_eq!(
            click(FW, FH, 0.0, &items, 1, r.x + 2.0, r.y + 2.0, FEED_ASPECT),
            Some(Hit::Tile(15))
        );
        let dot = dot_rects(FW, FH, 0.0, 16, FEED_ASPECT)[1];
        assert_eq!(
            click(
                FW,
                FH,
                0.0,
                &items,
                1,
                dot.x + 1.0,
                dot.y + 1.0,
                FEED_ASPECT
            ),
            Some(Hit::Page(1))
        );
        assert_eq!(Hit::Tile(15).index(), 15);
    }

    #[test]
    fn hover_ring_floats_outside_the_card_with_a_clean_gap() {
        let r = Rect::new(20.0, 30.0, 64.0, 80.0);
        assert!(hover_ring(r, 0.0).is_empty(), "resting card has no ring");
        let ring = hover_ring(r, 1.0);
        assert_eq!(ring.len(), 2, "outer ink and dock-coloured cut-out");
        let Node::RoundRect {
            rect: outer, fill, ..
        } = &ring[0]
        else {
            panic!("outer ring is a rounded rect");
        };
        let grow = HOVER_GAP + HOVER_STROKE;
        assert!((outer.x - (r.x - grow)).abs() < 0.001);
        assert!((outer.y - (r.y - grow)).abs() < 0.001);
        assert!((outer.w - (r.w + grow * 2.0)).abs() < 0.001);
        assert_eq!(*fill, HOVER_RING);
        let Node::RoundRect {
            rect: inner, fill, ..
        } = &ring[1]
        else {
            panic!("cut-out is a rounded rect");
        };
        assert!((inner.x - (r.x - HOVER_GAP)).abs() < 0.001);
        assert!((inner.w - (r.w + HOVER_GAP * 2.0)).abs() < 0.001);
        assert_eq!(*fill, DOCK_FILL, "gap shows the dock plate");
        // Halfway through the spring the ring is still thinner and fainter.
        let Node::RoundRect {
            rect: half,
            fill: half_fill,
            ..
        } = &hover_ring(r, 0.5)[0]
        else {
            unreachable!();
        };
        assert!(half.x > outer.x && half.w < outer.w);
        assert!(half_fill.a > 0.0 && half_fill.a < fill.a);
    }

    #[test]
    fn context_menu_pops_in_from_the_pointer_on_its_spring_progress() {
        let ctx = Menu {
            path: "C:\\pics\\a.png".into(),
            x: 100.0,
            y: 50.0,
            hover: Some(1),
        };
        let widest_plate = |nodes: &[Node]| -> Rect {
            nodes
                .iter()
                .filter_map(|n| match n {
                    Node::RoundRect { rect, .. } => Some(*rect),
                    _ => None,
                })
                .max_by(|a, b| a.w.partial_cmp(&b.w).unwrap())
                .unwrap()
        };
        let settled = menu(FW, FH, &ctx);
        assert_eq!(
            menu_animated(FW, FH, &ctx, 1.0),
            settled,
            "at rest the animated menu is exactly the final menu"
        );
        let final_plate = widest_plate(&settled);
        let start = menu_animated(FW, FH, &ctx, 0.0);
        let start_plate = widest_plate(&start);
        assert!(
            (start_plate.w - final_plate.w * MENU_POP_FROM).abs() < 0.001,
            "menu starts at the pointer-sized seed: {start_plate:?}"
        );
        assert!(
            (start_plate.y - (final_plate.y - MENU_DROP_PX)).abs() < 0.001,
            "menu starts a few px above its anchor and drops in: {start_plate:?}"
        );
        assert!(
            start.iter().all(|n| match n {
                Node::RoundRect { fill, .. } => fill.a == 0.0,
                Node::Text { style, .. } => style.color.a == 0.0,
                _ => true,
            }),
            "the menu begins invisible"
        );
        let half = menu_animated(FW, FH, &ctx, 0.5);
        let half_text = half
            .iter()
            .find_map(|n| match n {
                Node::Text { style, .. } => Some(style.size),
                _ => None,
            })
            .unwrap();
        let final_text = settled
            .iter()
            .find_map(|n| match n {
                Node::Text { style, .. } => Some(style.size),
                _ => None,
            })
            .unwrap();
        assert!(half_text > 0.0 && half_text < final_text);
    }

    #[test]
    fn context_menu_hits_every_row_and_skips_the_separator() {
        let menu = Menu {
            path: "C:\\pics\\a.png".into(),
            x: 100.0,
            y: 50.0,
            hover: None,
        };
        let rows = menu_rows(FW, FH, &menu);
        assert_eq!(MENU_LABELS.len(), 4);
        for (i, row) in rows.iter().enumerate() {
            let hit = menu_hit(FW, FH, &menu, row.x + row.w / 2.0, row.y + row.h / 2.0);
            assert_eq!(hit, Some(i), "row {i} ({}) is hittable", MENU_LABELS[i]);
        }
        // The gap above "Remove from shelf" belongs to the plate, not a row.
        let gap_y = (rows[2].max_y() + rows[3].y) / 2.0;
        let gap_x = rows[2].x + rows[2].w / 2.0;
        assert!(menu_contains(FW, FH, &menu, gap_x, gap_y));
        assert_eq!(menu_hit(FW, FH, &menu, gap_x, gap_y), None);
        // Padding at the top and points outside the plate are dead too.
        assert_eq!(menu_hit(FW, FH, &menu, gap_x, rows[0].y - 2.0), None);
        assert!(!menu_contains(FW, FH, &menu, rows[0].x, rows[0].y - 10.0));
    }

    #[test]
    fn context_menu_clamps_inside_the_panel() {
        let ctx = Menu {
            path: "a".into(),
            x: 9999.0,
            y: 9999.0,
            hover: None,
        };
        let r = menu_rect(FW, FH, &ctx);
        assert_eq!(r.max_x(), FW - MENU_MARGIN);
        assert_eq!(r.max_y(), FH - MENU_MARGIN);
        assert_eq!(r.w, MENU_W);
        let low = Menu {
            x: -50.0,
            y: -50.0,
            ..ctx.clone()
        };
        let r = menu_rect(FW, FH, &low);
        assert_eq!((r.x, r.y), (MENU_MARGIN, MENU_MARGIN));
        for row in menu_rows(FW, FH, &ctx) {
            assert!(row.max_x() <= FW - MENU_MARGIN);
            assert!(row.max_y() <= FH - MENU_MARGIN);
        }
    }

    #[test]
    fn context_menu_draws_labels_and_highlights_only_the_hovered_row() {
        let ctx = Menu {
            path: "C:\\a.txt".into(),
            x: 100.0,
            y: 50.0,
            hover: Some(1),
        };
        let rows = menu_rows(FW, FH, &ctx);
        let nodes = menu(FW, FH, &ctx);
        let labels: Vec<&str> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, MENU_LABELS);
        let highlights: Vec<Rect> = nodes
            .iter()
            .filter_map(|n| {
                if let Node::RoundRect { rect, fill, .. } = n {
                    if *fill == MENU_HOVER {
                        return Some(*rect);
                    }
                }
                None
            })
            .collect();
        assert_eq!(highlights, vec![rows[1]]);
        let plate = nodes
            .iter()
            .find_map(|n| {
                if let Node::RoundRect { rect, fill, .. } = n {
                    if *fill == MENU_FILL {
                        return Some(*rect);
                    }
                }
                None
            })
            .expect("menu fill drawn");
        assert_eq!(
            (plate.x, plate.y),
            (rows[0].x - MENU_PAD + 1.0, rows[0].y - MENU_PAD + 1.0)
        );
    }

    #[test]
    fn tile_rect_and_labels_follow_the_same_paged_layout_as_the_draw() {
        let top = 100.0;
        let rects = thumb_rects(FW, FH, top, 7, FEED_ASPECT, 0);
        assert_eq!(rects.len(), 7);
        for (i, expected) in rects.iter().enumerate() {
            let got = tile_rect(FW, FH, top, 7, 0, i, FEED_ASPECT).unwrap();
            assert_eq!(got, *expected, "tile {i}");
        }
        assert_eq!(tile_rect(FW, FH, top, 7, 0, 7, FEED_ASPECT), None);
        // Seven tiles wrap onto a second row, so this page drops its names.
        assert!(!labels_shown(FW, FH, top, 7, 0, FEED_ASPECT));
        // Three tiles stay on one row and keep their centred names.
        assert!(labels_shown(FW, FH, top, 3, 0, FEED_ASPECT));
        // The second page of sixteen names its first tile at that page's cell.
        let p1 = thumb_rects(FW, FH, top, 16, FEED_ASPECT, 1);
        assert_eq!(
            tile_rect(FW, FH, top, 16, 1, 15, FEED_ASPECT),
            p1.first().copied()
        );
        assert_eq!(tile_rect(FW, FH, top, 16, 1, 7, FEED_ASPECT), None);
    }

    #[test]
    fn delete_dust_dissolves_deterministically_and_then_clears() {
        let item = Item {
            path: "C:\\pics\\a.png".into(),
            thumb: ImageHandle(9),
        };
        let rect = Rect::new(40.0, 50.0, 64.0, 64.0);
        let mut burst = Dust::new(rect, item.clone(), true);
        assert_eq!(burst.age, 0.0);
        assert_eq!(burst.seed, Dust::new(rect, item.clone(), true).seed);
        let mut other_item = item.clone();
        other_item.path = "C:\\pics\\b.png".into();
        assert_ne!(
            burst.seed,
            Dust::new(rect, other_item, true).seed,
            "different paths seed different patterns"
        );

        // At birth the deleted tile is still visible where it sat.
        let born = dust(FW, FH, std::slice::from_ref(&burst));
        assert!(matches!(
            born.first(),
            Some(Node::RoundRect { rect: r, fill, .. })
                if *r == rect && *fill == TILE_BORDER
        ));
        assert!(born.len() >= 3, "frame + plate + face: {}", born.len());

        // Mid-dissolve the face is gone and the mote cloud is at its busiest.
        burst.age = 0.35;
        let mid = dust(FW, FH, std::slice::from_ref(&burst));
        assert!(mid.len() > 15, "only {} motes mid-flight", mid.len());
        let again = dust(FW, FH, std::slice::from_ref(&burst));
        assert_eq!(mid, again, "same file and age replay the same burst");

        let mut other = burst.clone();
        other.item.path = "C:\\pics\\b.png".into();
        other.seed = Dust::new(rect, other.item.clone(), true).seed;
        assert_ne!(mid, dust(FW, FH, std::slice::from_ref(&other)));

        // Motes shrink to nothing and the burst is silent at its lifetime.
        burst.age = 0.6;
        let late = dust(FW, FH, std::slice::from_ref(&burst));
        let area = |nodes: &[Node]| -> f32 {
            nodes
                .iter()
                .filter_map(|n| match n {
                    Node::RoundRect { rect, .. } => Some(rect.w * rect.h),
                    _ => None,
                })
                .sum()
        };
        assert!(area(&late) < area(&mid));
        assert!(!late.is_empty());
        burst.age = DUST_LIFE - 0.0001;
        assert!(dust(FW, FH, std::slice::from_ref(&burst)).is_empty());
        burst.age = DUST_LIFE;
        assert!(dust(FW, FH, std::slice::from_ref(&burst)).is_empty());
        burst.age = -0.1;
        assert!(dust(FW, FH, std::slice::from_ref(&burst)).is_empty());
    }
}
