//! Home tab: the control center — the panel a fresh expansion lands on.
//!
//! Layout per the reference image: two rows of two pill tiles (Wi-Fi /
//! Dock Mode, Bluetooth / Notch Mode), one row of six circular buttons, then
//! the Volume and Brightness sliders. Pure — the app thread applies any change
//! and mirrors the new state back into `ViewState`.

use super::{put, ControlHit, ViewState, PANEL_PAD};
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Node, TextStyle, Weight};

/// Tile height for the 2x2 grid.
const TILE_H: f32 = 38.0;
const TILE_COL_GAP: f32 = 8.0;
const TILE_ROW_GAP: f32 = 8.0;
const TILE_ICON: f32 = 14.0;
const TILE_CHEVRON: f32 = 9.0;
/// Circle button diameter.
const CIRCLE_D: f32 = 28.0;
/// Gap between blocks (tiles, circles, sliders).
///
/// 8, not 10: the content band ends at the dock, and the lower slider row's
/// label is the block's lowest ink — at 10 it ran under the dock icons.
const BLOCK_GAP: f32 = 8.0;
/// Vertical pitch of the two slider tracks (label sits inline).
const SLIDER_PITCH: f32 = 16.0;
/// Track thickness of the two sliders.
const TRACK_H: f32 = 4.0;
/// Slider icon size.
const SLIDER_ICON: f32 = 13.0;

/// The four tiles' rects in panel space: `[wifi, dock, bluetooth, notch]`.
pub fn tiles(fw: f32, top: f32) -> [Rect; 4] {
    let inner_w = (fw - PANEL_PAD * 2.0).max(0.0);
    let w = (inner_w - TILE_COL_GAP) / 2.0;
    let mut out = [Rect::new(0.0, 0.0, 0.0, 0.0); 4];
    for (i, t) in out.iter_mut().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        *t = Rect::new(
            PANEL_PAD + col * (w + TILE_COL_GAP),
            top + row * (TILE_H + TILE_ROW_GAP),
            w,
            TILE_H,
        );
    }
    out
}

/// Bottom edge of the tile block, so the circle row anchors below it.
pub fn tiles_bottom(top: f32) -> f32 {
    top + 2.0 * TILE_H + TILE_ROW_GAP
}

/// The six circles' rects in panel space, left to right.
pub fn circles(fw: f32, top: f32) -> [Rect; 6] {
    let inner_w = (fw - PANEL_PAD * 2.0).max(0.0);
    let slot = inner_w / 6.0;
    let mut out = [Rect::new(0.0, 0.0, 0.0, 0.0); 6];
    for (i, c) in out.iter_mut().enumerate() {
        *c = Rect::new(
            PANEL_PAD + slot * (i as f32 + 0.5) - CIRCLE_D / 2.0,
            top,
            CIRCLE_D,
            CIRCLE_D,
        );
    }
    out
}

/// Bottom edge of the circle row.
pub fn circles_bottom(top: f32) -> f32 {
    top + CIRCLE_D
}

/// The two slider tracks' rects in panel space: `[volume, brightness]`.
pub fn sliders(fw: f32, top: f32) -> [Rect; 2] {
    let inner_w = (fw - PANEL_PAD * 2.0).max(0.0);
    // Icon + label left, value right, track between: the track takes the rest.
    let lead_w = 20.0 + 58.0;
    let value_w = 44.0;
    let track_x = PANEL_PAD + lead_w + 8.0;
    let track_w = (inner_w - lead_w - 8.0 - value_w - 6.0).max(40.0);
    [
        Rect::new(
            track_x,
            top + (SLIDER_PITCH - TRACK_H) / 2.0,
            track_w,
            TRACK_H,
        ),
        Rect::new(
            track_x,
            top + SLIDER_PITCH + (SLIDER_PITCH - TRACK_H) / 2.0,
            track_w,
            TRACK_H,
        ),
    ]
}

/// The value text rects, right of each track.
fn slider_values(fw: f32, top: f32) -> [Rect; 2] {
    let tracks = sliders(fw, top);
    [0, 1].map(|i| {
        Rect::new(
            tracks[i].x + tracks[i].w + 6.0,
            tracks[i].y - 5.0,
            44.0,
            14.0,
        )
    })
}

pub fn content(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
    let mut out = Vec::new();
    let st = TextStyle {
        size: 11.0,
        weight: Weight::Semibold,
        color: Rgba::rgba(0.91, 0.91, 0.91, 1.0),
        ..Default::default()
    };
    let mut sub = st.clone();
    sub.size = 9.5;
    sub.weight = Weight::Regular;
    sub.color = Rgba::rgba(0.62, 0.62, 0.66, 1.0);

    let dark = Rgba::rgba(0.12, 0.12, 0.12, 1.0);
    let bright = Rgba::rgba(0.91, 0.91, 0.91, 1.0);
    let dim = Rgba::rgba(0.62, 0.62, 0.66, 1.0);

    let ssid_text = state.ssid.clone().unwrap_or_else(|| "Offline".into());
    let wifi_on = state.ssid.is_some();
    let bt = state.bluetooth;
    let bt_on = bt.unwrap_or(false);
    let pinned = state.pinned;

    let tile_rects = tiles(fw, top);
    let tile_data = [
        (wifi_on, "wifi", "Wi-Fi", ssid_text, true),
        (
            false,
            "tray",
            "Dock Mode",
            if !state.dock_fixed { "Peek" } else { "Fixed" }.to_string(),
            false,
        ),
        (
            bt_on,
            "bluetooth",
            "Bluetooth",
            match bt {
                Some(true) => "On".to_string(),
                Some(false) => "Off".to_string(),
                None => "-".to_string(),
            },
            true,
        ),
        (
            pinned,
            "pin",
            "Notch Mode",
            if pinned { "Fixed" } else { "Auto" }.to_string(),
            false,
        ),
    ];
    for (i, r) in tile_rects.iter().enumerate() {
        let (active, icon, label, value, chev) = &tile_data[i];
        let hover = state.hover_ctl == Some(ControlHit::Tile(i));
        out.push(Node::RoundRect {
            rect: put(fw, fh, *r),
            radii: CornerRadii::uniform(12.0),
            fill: Rgba::rgba(
                1.0,
                1.0,
                1.0,
                if *active {
                    0.92
                } else if hover {
                    0.16
                } else {
                    0.08
                },
            ),
        });
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(
                    r.x + 10.0,
                    r.y + (TILE_H - TILE_ICON) * 0.5,
                    TILE_ICON,
                    TILE_ICON,
                ),
            ),
            name: icon,
            color: if *active { dark } else { bright },
        });
        // Two stacked lines: name over sub-state.
        let tx = r.x + 10.0 + TILE_ICON + 8.0;
        let tw = (r.w - (tx - r.x) - if *chev { 16.0 } else { 6.0 }).max(8.0);
        let mut lst = st.clone();
        lst.color = if *active { dark } else { bright };
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(tx, r.y + 5.0, tw, 14.0)),
            text: (*label).to_string(),
            style: lst,
        });
        let mut vst = sub.clone();
        vst.color = if *active {
            Rgba::rgba(0.4, 0.4, 0.4, 1.0)
        } else {
            dim
        };
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(tx, r.y + 19.0, tw, 12.0)),
            text: value.clone(),
            style: vst,
        });
        if *chev {
            out.push(Node::Glyph {
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        r.x + r.w - 15.0,
                        r.y + (TILE_H - TILE_CHEVRON) * 0.5,
                        TILE_CHEVRON,
                        TILE_CHEVRON,
                    ),
                ),
                name: "chevron-right",
                color: if *active {
                    Rgba::rgba(0.4, 0.4, 0.4, 1.0)
                } else {
                    dim
                },
            });
        }
    }

    // Circle button row.
    let circle_top = tiles_bottom(top) + BLOCK_GAP;
    let circle_rects = circles(fw, circle_top);
    let circle_icons = ["moon", "video", "grid", "bell", "settings", "refresh"];
    for (i, r) in circle_rects.iter().enumerate() {
        let hover = state.hover_ctl == Some(ControlHit::Circle(i));
        out.push(Node::RoundRect {
            rect: put(fw, fh, *r),
            radii: CornerRadii::uniform(CIRCLE_D / 2.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, if hover { 0.16 } else { 0.08 }),
        });
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(r.x + 7.0, r.y + 7.0, CIRCLE_D - 14.0, CIRCLE_D - 14.0),
            ),
            name: circle_icons[i],
            color: bright,
        });
    }

    // Sliders.
    let slider_top = circles_bottom(circle_top) + BLOCK_GAP;
    let tracks = sliders(fw, slider_top);
    let value_rects = slider_values(fw, slider_top);
    let values = [
        state.volume_pct as f32 / 100.0,
        state.bright_pct.unwrap_or(0) as f32 / 100.0,
    ];
    let names = ["Volume", "Brightness"];
    let icons = ["speaker", "sun"];
    let texts = [
        if state.muted {
            "muted".to_string()
        } else {
            format!("{}%", state.volume_pct)
        },
        match state.bright_pct {
            Some(v) => format!("{v}%"),
            None => "-".to_string(),
        },
    ];
    for i in 0..2 {
        let mut lst = st.clone();
        lst.size = 10.0;
        lst.weight = Weight::Regular;
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(
                    PANEL_PAD,
                    tracks[i].y - (SLIDER_ICON - TRACK_H) / 2.0,
                    SLIDER_ICON,
                    SLIDER_ICON,
                ),
            ),
            name: icons[i],
            color: dim,
        });
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD + 20.0, tracks[i].y - 5.0, 58.0, 14.0),
            ),
            text: names[i].to_string(),
            style: lst,
        });
        if state.bright_pct.is_none() && i == 1 {
            // No DDC brightness on this display: dim track, no value.
            out.push(Node::Bar {
                rect: put(fw, fh, tracks[i]),
                progress: 0.0,
                track: Rgba::rgba(1.0, 1.0, 1.0, 0.08),
                fill: Rgba::rgba(1.0, 1.0, 1.0, 0.0),
                radii: CornerRadii::uniform(2.0),
            });
            continue;
        }
        let hover = matches!(state.hover_ctl, Some(ControlHit::Slider(h, _)) if h == i);
        out.push(Node::Bar {
            rect: put(fw, fh, tracks[i]),
            progress: values[i].clamp(0.0, 1.0),
            track: Rgba::rgba(1.0, 1.0, 1.0, if hover { 0.24 } else { 0.14 }),
            fill: Rgba::rgba(0.91, 0.91, 0.91, 0.9),
            radii: CornerRadii::uniform(2.0),
        });
        let mut vst = st.clone();
        vst.size = 10.0;
        vst.weight = Weight::Regular;
        vst.tabular = true;
        vst.color = dim;
        out.push(Node::Text {
            rect: put(fw, fh, value_rects[i]),
            text: texts[i].clone(),
            style: vst,
        });
    }
    out
}

/// Which tile a panel-space point lands on, if any. Same rects as [`tiles`].
pub fn tile_at(fw: f32, top: f32, x: f32, y: f32) -> Option<usize> {
    tiles(fw, top)
        .into_iter()
        .position(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

/// Which circle a panel-space point lands on, if any.
pub fn circle_at(fw: f32, top: f32, x: f32, y: f32) -> Option<usize> {
    let ct = tiles_bottom(top) + BLOCK_GAP;
    circles(fw, ct)
        .into_iter()
        .position(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

/// The value fraction for slider `i` at this x — used while dragging, where
/// the cursor's y may sit far off the track band.
pub fn slider_frac(fw: f32, top: f32, i: usize, x: f32) -> Option<f32> {
    let ct = tiles_bottom(top) + BLOCK_GAP;
    let slider_top = circles_bottom(ct) + BLOCK_GAP;
    let tracks = sliders(fw, slider_top);
    let r = tracks.get(i)?;
    Some(((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0))
}

/// Which slider a panel-space point lands on, with the fraction of the track
/// the x maps to: `Some((0, frac))` = volume, `Some((1, frac))` = brightness.
pub fn slider_at(fw: f32, top: f32, x: f32, y: f32) -> Option<(usize, f32)> {
    let ct = tiles_bottom(top) + BLOCK_GAP;
    let slider_top = circles_bottom(ct) + BLOCK_GAP;
    let tracks = sliders(fw, slider_top);
    for (i, r) in tracks.iter().enumerate() {
        // Generous vertical pad: the track is 4 px and needs a wider target.
        if x >= r.x - 4.0 && x <= r.x + r.w + 4.0 && y >= r.y - 8.0 && y <= r.y + r.h + 8.0 {
            let frac = ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
            return Some((i, frac));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const FW: f32 = 640.0;
    const TOP: f32 = 48.0;

    #[test]
    fn tile_at_round_trips_the_four_rects() {
        let rects = tiles(FW, TOP);
        assert_eq!(rects.len(), 4);
        for (i, r) in rects.iter().enumerate() {
            assert_eq!(tile_at(FW, TOP, r.x + r.w * 0.5, r.y + r.h * 0.5), Some(i));
        }
        assert!(tile_at(FW, TOP, 0.0, 0.0).is_none());
    }

    #[test]
    fn circle_at_round_trips_the_six_rects() {
        let rects = circles(FW, tiles_bottom(TOP) + BLOCK_GAP);
        assert_eq!(rects.len(), 6);
        for (i, r) in rects.iter().enumerate() {
            assert_eq!(
                circle_at(FW, TOP, r.x + r.w * 0.5, r.y + r.h * 0.5),
                Some(i)
            );
        }
        assert!(circle_at(FW, TOP, 0.0, 0.0).is_none());
    }

    #[test]
    fn slider_at_maps_the_track_fraction() {
        let slider_top = circles_bottom(tiles_bottom(TOP) + BLOCK_GAP) + BLOCK_GAP;
        let tracks = sliders(FW, slider_top);
        let (which, frac) = slider_at(FW, TOP, tracks[0].x, tracks[0].y).unwrap();
        assert_eq!(which, 0);
        assert!(frac.abs() < 0.02);
        let (which, frac) = slider_at(FW, TOP, tracks[0].x + tracks[0].w, tracks[0].y).unwrap();
        assert_eq!(which, 0);
        assert!(frac > 0.98);
        assert!(slider_at(FW, TOP, tracks[0].x, tracks[0].y - 30.0).is_none());
    }

    #[test]
    fn slider_frac_ignores_y_and_clamps() {
        // A drag is latched: the fraction comes from x alone, even when the
        // pointer has drifted way above the track, and it clamps at both ends.
        let slider_top = circles_bottom(tiles_bottom(TOP) + BLOCK_GAP) + BLOCK_GAP;
        let tracks = sliders(FW, slider_top);
        let far = slider_frac(FW, TOP, 0, tracks[0].x).unwrap();
        assert!(far.abs() < 0.02, "far above the track still clamps");
        let mid = slider_frac(FW, TOP, 1, tracks[1].x + tracks[1].w * 0.5).unwrap();
        assert!((mid - 0.5).abs() < 0.02);
        assert!(slider_frac(FW, TOP, 0, tracks[0].x + tracks[0].w * 4.0).unwrap() > 0.99);
        assert!(slider_frac(FW, TOP, 2, 0.0).is_none());
    }

    /// The whole block must fit the panel's content band: tiles + circles +
    /// both sliders end above the footer dock, or the last row is clipped.
    #[test]
    fn home_block_fits_the_content_band() {
        let band_top = 48.0;
        let band_bottom = super::super::PANEL_H_REF - super::super::FOOTER_BOTTOM_PAD;
        let slider_top = circles_bottom(tiles_bottom(band_top) + BLOCK_GAP) + BLOCK_GAP;
        let tracks = sliders(FW, slider_top);
        assert!(
            tracks[1].max_y() <= band_bottom,
            "sliders end at {}, band ends at {}",
            tracks[1].max_y(),
            band_bottom
        );
    }
}
