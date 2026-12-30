//! Home tab: the control center — the panel a fresh expansion lands on.
//!
//! Layout per the reference image: two rows of two pill tiles (Wi-Fi /
//! Dock Mode, Bluetooth / Notch Mode), one row of six circular buttons, then
//! the Volume and Brightness sliders. Pure — the app thread applies any change
//! and mirrors the new state back into `ViewState`.

use super::{fade_node, put, ControlHit, Sheet, ViewState, PANEL_PAD, TAB_RADIUS};
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Node, TextStyle, Weight};

/// Tile height for the 2x2 grid.
const TILE_H: f32 = 36.0;
const TILE_COL_GAP: f32 = 8.0;
const TILE_ROW_GAP: f32 = 8.0;
const TILE_ICON: f32 = 14.0;
const TILE_CHEVRON: f32 = 9.0;
/// Circle button diameter.
const CIRCLE_D: f32 = 28.0;
/// Gap between blocks (tiles, circles, sliders).
///
/// Fills the leftover band height: 4 left a 26 px hole between the last track
/// and the dock while the blocks above sat shoulder to shoulder.
const BLOCK_GAP: f32 = 11.0;
/// Height of each slider bar — an iOS-style pill, icon centred inside it.
const SLIDER_H: f32 = 18.0;
/// Air between the two slider bars.
const SLIDER_GAP: f32 = 4.0;
/// Slider icon size.
const SLIDER_ICON: f32 = 10.0;
/// Half-width of the volume slider speaker icon's mute button hit target.
const MUTE_HIT_HALF_W: f32 = 12.0;
/// Wi-Fi picker: one network row, and the header band the rows start under.
const SHEET_ROW_H: f32 = 26.0;
const SHEET_HEAD_H: f32 = 24.0;

/// Top edge of the picker's row band, below its header.
fn sheet_rows_top(top: f32) -> f32 {
    top + SHEET_HEAD_H
}

/// How many network rows fit between the header and the panel's bottom edge.
fn sheet_capacity(fh: f32, top: f32) -> usize {
    ((fh - sheet_rows_top(top) - 6.0) / SHEET_ROW_H).max(0.0) as usize
}

fn sheet_row_rect(fw: f32, top: f32, i: usize) -> Rect {
    Rect::new(
        PANEL_PAD,
        sheet_rows_top(top) + i as f32 * SHEET_ROW_H,
        (fw - PANEL_PAD * 2.0).max(0.0),
        SHEET_ROW_H,
    )
}

fn sheet_back_rect(top: f32) -> Rect {
    Rect::new(PANEL_PAD - 4.0, top - 2.0, 24.0, 18.0)
}

/// Rescan glyph, 8 px left of the power switch and on the header's centre line.
fn sheet_refresh_rect(fw: f32, top: f32) -> Rect {
    let power = sheet_power_rect(fw, top);
    Rect::new(power.x - 20.0, top + 2.0, 12.0, 12.0)
}

fn sheet_scan_rect(fw: f32, top: f32) -> Rect {
    let icon = sheet_refresh_rect(fw, top);
    Rect::new(icon.x - 4.0, icon.y - 4.0, 20.0, 20.0)
}

/// Radio toggle pill in a sheet header: 26x14, flush at the right edge.
fn sheet_power_rect(fw: f32, top: f32) -> Rect {
    Rect::new(fw - PANEL_PAD - 26.0, top + 1.0, 26.0, 14.0)
}

/// Header on/off switch. `t` is the radio spring, 0 off to 1 on. The off
/// state is a dark track with a thin outline so it stays visible against the
/// dark sheet; on fills the track bright and drops the outline.
fn radio_switch(fw: f32, fh: f32, top: f32, t: f32) -> Vec<Node> {
    let r = sheet_power_rect(fw, top);
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let knob = 10.0;
    vec![
        Node::RoundRect {
            rect: put(fw, fh, r),
            radii: CornerRadii::uniform(7.0),
            fill: Rgba::rgba(
                0.58 + 0.42 * t,
                0.58 + 0.42 * t,
                0.58 + 0.42 * t,
                0.80 + 0.08 * t,
            ),
        },
        Node::EdgeGradient {
            rect: put(fw, fh, r),
            radii: CornerRadii::uniform(7.0),
            thickness: 1.0,
            angle: 0.0,
            colors: vec![
                Rgba::rgba(1.0, 1.0, 1.0, 0.50 * inv),
                Rgba::rgba(1.0, 1.0, 1.0, 0.50 * inv),
            ],
        },
        Node::RoundRect {
            rect: put(
                fw,
                fh,
                Rect::new(r.x + 2.0 + 12.0 * t, r.y + 2.0, knob, knob),
            ),
            radii: CornerRadii::uniform(knob * 0.5),
            fill: Rgba::rgba(0.2 + 0.8 * inv, 0.2 + 0.8 * inv, 0.2 + 0.8 * inv, 1.0),
        },
    ]
}

/// Which picker target panel-space `(x, y)` hits while the sheet is open.
/// `n` is the row count on screen; rows past the fold are unreachable.
pub fn wifi_hit(fw: f32, fh: f32, top: f32, n: usize, x: f32, y: f32) -> Option<ControlHit> {
    let hit = if sheet_back_rect(top).contains(x, y) {
        Some(ControlHit::WifiBack)
    } else if sheet_scan_rect(fw, top).contains(x, y) {
        Some(ControlHit::WifiScan)
    } else if sheet_power_rect(fw, top).contains(x, y) {
        Some(ControlHit::WifiPower)
    } else {
        (0..n.min(sheet_capacity(fh, top)))
            .find(|&i| sheet_row_rect(fw, top, i).contains(x, y))
            .map(ControlHit::WifiRow)
    };
    log::info!("wifi_hit fw={fw} fh={fh} top={top} n={n} at=({x},{y}) -> {hit:?}");
    hit
}

/// Which Bluetooth sheet target panel-space `(x, y)` hits. Devices start at
/// row 0; the radio switch lives in the header. `n` is the device count on
/// screen.
pub fn bt_hit(fw: f32, fh: f32, top: f32, n: usize, x: f32, y: f32) -> Option<ControlHit> {
    let hit = if sheet_back_rect(top).contains(x, y) {
        Some(ControlHit::BtBack)
    } else if sheet_scan_rect(fw, top).contains(x, y) {
        Some(ControlHit::BtScan)
    } else if sheet_power_rect(fw, top).contains(x, y) {
        Some(ControlHit::BtPower)
    } else {
        (0..n.min(sheet_capacity(fh, top)))
            .find(|&i| sheet_row_rect(fw, top, i).contains(x, y))
            .map(ControlHit::BtRow)
    };
    log::info!("bt_hit fw={fw} fh={fh} top={top} n={n} at=({x},{y}) -> {hit:?}");
    hit
}

/// Four capsule bars at a row's right edge. Quality maps to lit bars the way
/// the Wi-Fi fan does (25/50/75/100), so a strong network reads at a glance
/// without a percentage glyph run.
fn signal_bars(fw: f32, fh: f32, r: Rect, quality: u8, lit: bool) -> Vec<Node> {
    let lit_n = match quality {
        0 => 0,
        1..=25 => 1,
        26..=50 => 2,
        51..=75 => 3,
        _ => 4,
    };
    let on = if lit {
        Rgba::rgba(0.91, 0.91, 0.91, 1.0)
    } else {
        Rgba::rgba(0.62, 0.62, 0.66, 1.0)
    };
    let off = Rgba::rgba(0.62, 0.62, 0.66, 0.25);
    let bw = 3.0;
    let gap = 2.0;
    let right = r.x + r.w - 2.0;
    let base = r.y + r.h - 8.0;
    (0..4)
        .map(|i| {
            let h = 4.0 + i as f32 * 2.0;
            Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(right - (4 - i) as f32 * (bw + gap) + gap, base - h, bw, h),
                ),
                radii: CornerRadii::uniform(bw / 2.0),
                fill: if i < lit_n { on } else { off },
            }
        })
        .collect()
}

/// The Wi-Fi picker body: a header (back, title, rescan) over one row per
/// network, connected first. Replaces the tiles while `wifi_open`.
fn wifi_sheet(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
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
    let bright = st.color;

    // Header: back chevron, title, rescan glyph — the same 22 px band the
    // tiles start under, so opening the sheet doesn't shift the panel.
    let head = top + 1.0;
    out.push(Node::Glyph {
        rect: put(fw, fh, Rect::new(PANEL_PAD - 2.0, head + 2.0, 11.0, 11.0)),
        name: "chevron-left",
        color: bright,
    });
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(PANEL_PAD + 14.0, head, 90.0, 14.0)),
        text: "Wi-Fi".into(),
        style: st.clone(),
    });
    out.push(Node::Glyph {
        rect: put(fw, fh, sheet_refresh_rect(fw, top)),
        name: "refresh",
        color: if state.wifi_scanning {
            sub.color
        } else {
            bright
        },
    });
    out.extend(radio_switch(fw, fh, top, state.wifi_t.value()));

    let rows_top = sheet_rows_top(top);
    if state.wifi_aps.is_empty() {
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD, rows_top + 6.0, fw - PANEL_PAD * 2.0, 14.0),
            ),
            text: if state.wifi_scanning {
                "Scanning…".into()
            } else {
                "No networks found".into()
            },
            style: sub,
        });
        return out;
    }

    let mut right = sub.clone();
    right.align = Align::End;
    for (i, ap) in state
        .wifi_aps
        .iter()
        .take(sheet_capacity(fh, top))
        .enumerate()
    {
        let r = sheet_row_rect(fw, top, i);
        let hovered = state.hover_ctl == Some(ControlHit::WifiRow(i));
        let lit = ap.connected || hovered;
        // Every row is a dock-style pill; the connected one reads as selected.
        out.push(Node::RoundRect {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD - 4.0, r.y, r.w + 8.0, r.h - 2.0),
            ),
            radii: CornerRadii::uniform(TAB_RADIUS),
            fill: Rgba::rgba(
                1.0,
                1.0,
                1.0,
                if ap.connected {
                    0.22
                } else if hovered {
                    0.12
                } else {
                    0.08
                },
            ),
        });
        out.push(Node::Glyph {
            rect: put(fw, fh, Rect::new(PANEL_PAD, r.y + 6.0, 12.0, 12.0)),
            name: "wifi",
            color: if lit { bright } else { sub.color },
        });
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD + 18.0, r.y + 5.0, r.w - 90.0, 14.0),
            ),
            text: ap.ssid.clone(),
            style: st.clone(),
        });
        if ap.connected {
            let mut rs = right.clone();
            rs.color = bright;
            out.push(Node::Text {
                rect: put(fw, fh, Rect::new(r.x + r.w - 60.0, r.y + 5.0, 60.0, 14.0)),
                text: "Connected".into(),
                style: rs,
            });
        } else {
            // A secure network with no saved profile shows a lock where the
            // strength bars would sit: there is nothing to connect to yet.
            if ap.secure && ap.profile.is_none() {
                out.push(Node::Glyph {
                    rect: put(fw, fh, Rect::new(r.x + r.w - 30.0, r.y + 7.0, 11.0, 11.0)),
                    name: "lock",
                    color: sub.color,
                });
            } else {
                out.extend(signal_bars(fw, fh, r, ap.signal, lit));
            }
        }
    }
    out
}

/// The Bluetooth sheet: same header band as the Wi-Fi picker, then one row
/// per paired device. Clicking a device hands off to the OS — WinRT has no
/// connect call.
fn bt_sheet(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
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
    let bright = st.color;

    let head = top + 1.0;
    out.push(Node::Glyph {
        rect: put(fw, fh, Rect::new(PANEL_PAD - 2.0, head + 2.0, 11.0, 11.0)),
        name: "chevron-left",
        color: bright,
    });
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(PANEL_PAD + 14.0, head, 90.0, 14.0)),
        text: "Bluetooth".into(),
        style: st.clone(),
    });
    out.push(Node::Glyph {
        rect: put(fw, fh, sheet_refresh_rect(fw, top)),
        name: "refresh",
        color: if state.bt_scanning { sub.color } else { bright },
    });
    out.extend(radio_switch(fw, fh, top, state.bt_t.value()));

    let mut right = sub.clone();
    right.align = Align::End;

    let cap = sheet_capacity(fh, top);
    if state.bt_devices.is_empty() {
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(
                    PANEL_PAD,
                    sheet_rows_top(top) + 6.0,
                    fw - PANEL_PAD * 2.0,
                    14.0,
                ),
            ),
            text: if state.bt_scanning {
                "Scanning…".into()
            } else {
                "No paired devices".into()
            },
            style: sub,
        });
        return out;
    }

    for (i, dev) in state.bt_devices.iter().take(cap).enumerate() {
        let r = sheet_row_rect(fw, top, i);
        let hovered = state.hover_ctl == Some(ControlHit::BtRow(i));
        out.push(Node::RoundRect {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD - 4.0, r.y, r.w + 8.0, r.h - 2.0),
            ),
            radii: CornerRadii::uniform(TAB_RADIUS),
            fill: Rgba::rgba(
                1.0,
                1.0,
                1.0,
                if dev.connected {
                    0.22
                } else if hovered {
                    0.12
                } else {
                    0.08
                },
            ),
        });
        out.push(Node::Glyph {
            rect: put(fw, fh, Rect::new(PANEL_PAD, r.y + 6.0, 12.0, 12.0)),
            name: "bluetooth",
            color: if dev.connected { bright } else { sub.color },
        });
        out.push(Node::Text {
            rect: put(
                fw,
                fh,
                Rect::new(PANEL_PAD + 18.0, r.y + 5.0, r.w - 90.0, 14.0),
            ),
            text: dev.name.clone(),
            style: st.clone(),
        });
        let mut rs = right.clone();
        rs.color = if dev.connected { bright } else { sub.color };
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(r.x + r.w - 64.0, r.y + 5.0, 64.0, 14.0)),
            text: if dev.connected { "Connected" } else { "Paired" }.into(),
            style: rs,
        });
    }
    out
}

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

/// The two slider bars' rects in panel space: `[volume, brightness]`.
///
/// Both are the same full-width pill; the icon sits in the middle of the bar,
/// so there is no separate label row to steal height.
pub fn sliders(fw: f32, top: f32) -> [Rect; 2] {
    let inner_w = (fw - PANEL_PAD * 2.0).max(0.0);
    [0, 1].map(|i| {
        Rect::new(
            PANEL_PAD,
            top + i as f32 * (SLIDER_H + SLIDER_GAP),
            inner_w,
            SLIDER_H,
        )
    })
}

pub fn content(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
    let kind = if state.wifi_open {
        Sheet::Wifi
    } else if state.bt_open {
        Sheet::Bt
    } else {
        state.sheet
    };
    let t = state.sheet_t.value().clamp(0.0, 1.0);
    let mut home = home_content(fw, fh, top, state);
    if t <= 0.001 || kind == Sheet::Home {
        return home;
    }
    let mut sheet = match kind {
        Sheet::Wifi => wifi_sheet(fw, fh, top, state),
        Sheet::Bt => bt_sheet(fw, fh, top, state),
        Sheet::Home => return home,
    };
    // Cross-fade: the picker rises a hair and fades in while the tiles go
    // under it, so neither face pops on the swap.
    for n in &mut home {
        fade_node(n, 1.0 - t);
    }
    for n in &mut sheet {
        fade_node(n, t);
        n.translate(0.0, (1.0 - t) * 6.0);
    }
    home.extend(sheet);
    home
}

fn home_content(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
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
    // Eased hover glow: the run loop drives it, so a control lights up over a
    // few frames and fades back out instead of snapping under the cursor.
    let hov = state.ctl_hover.value().clamp(0.0, 1.0);

    // The radio state is the truth the switch follows; the SSID only fills
    // the subtitle. A stale association with the radio off must not light
    // the tile.
    let wifi_on = state.wifi.unwrap_or_else(|| state.ssid.is_some());
    let ssid_text = if !wifi_on {
        "Off".into()
    } else {
        state.ssid.clone().unwrap_or_else(|| "On".into())
    };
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
        let h = if hover { hov } else { 0.0 };
        out.push(Node::RoundRect {
            rect: put(fw, fh, *r),
            radii: CornerRadii::uniform(12.0),
            fill: Rgba::rgba(1.0, 1.0, 1.0, if *active { 0.92 } else { 0.08 + 0.08 * h }),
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
            fill: Rgba::rgba(1.0, 1.0, 1.0, 0.08 + 0.08 * if hover { hov } else { 0.0 }),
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

    // Sliders: two identical full-width pills, each icon centred in its bar.
    // No label row above them — the icon and fill carry the meaning.
    let slider_top = circles_bottom(circle_top) + BLOCK_GAP;
    let tracks = sliders(fw, slider_top);
    let icons = ["speaker", "sun"];
    for i in 0..2 {
        let disabled = state.bright_pct.is_none() && i == 1;
        let progress = if disabled {
            0.0
        } else {
            state.ctl_fill[i].value().clamp(0.0, 1.0)
        };
        let hover = matches!(state.hover_ctl, Some(ControlHit::Slider(h, _)) if h == i)
            || (i == 0 && state.hover_ctl == Some(ControlHit::Mute));
        out.push(Node::Bar {
            rect: put(fw, fh, tracks[i]),
            progress,
            track: Rgba::rgba(
                1.0,
                1.0,
                1.0,
                if disabled {
                    0.08
                } else {
                    0.14 + 0.10 * if hover { hov } else { 0.0 }
                },
            ),
            fill: if disabled {
                Rgba::rgba(1.0, 1.0, 1.0, 0.0)
            } else if i == 0 && state.muted {
                super::PILL_AMBER
            } else {
                Rgba::rgba(1.0, 1.0, 1.0, 1.0)
            },
            radii: CornerRadii::uniform(6.0),
        });
        // Dark glyph once the fill has passed the centre, light before it.
        let color = if disabled {
            dim
        } else if progress >= 0.5 {
            Rgba::rgba(0.06, 0.06, 0.06, 0.78)
        } else {
            Rgba::rgba(1.0, 1.0, 1.0, 0.62)
        };
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(
                    tracks[i].x + (tracks[i].w - SLIDER_ICON) / 2.0,
                    tracks[i].y + (SLIDER_H - SLIDER_ICON) / 2.0,
                    SLIDER_ICON,
                    SLIDER_ICON,
                ),
            ),
            name: if i == 0 && state.muted {
                "volume-x"
            } else {
                icons[i]
            },
            color,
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

/// Whether a panel-space point lands on the volume slider's centred speaker
/// icon, which acts as the mute toggle. The target is a 24 px strip around
/// the 10 px glyph, inside the slider's own vertical hit band.
pub fn mute_at(fw: f32, top: f32, x: f32, y: f32) -> bool {
    let ct = tiles_bottom(top) + BLOCK_GAP;
    let slider_top = circles_bottom(ct) + BLOCK_GAP;
    let r = sliders(fw, slider_top)[0];
    let cx = r.x + r.w * 0.5;
    let band_top = slider_top;
    y >= band_top && y <= band_top + SLIDER_H + SLIDER_GAP && (x - cx).abs() <= MUTE_HIT_HALF_W
}

/// Which slider a panel-space point lands on, with the fraction of the track
/// the x maps to: `Some((0, frac))` = volume, `Some((1, frac))` = brightness.
///
/// The hit band is the bar plus the gap below it, so a drag can start on
/// either pill without a dead strip between them.
pub fn slider_at(fw: f32, top: f32, x: f32, y: f32) -> Option<(usize, f32)> {
    let ct = tiles_bottom(top) + BLOCK_GAP;
    let slider_top = circles_bottom(ct) + BLOCK_GAP;
    let tracks = sliders(fw, slider_top);
    for (i, r) in tracks.iter().enumerate() {
        let band_top = slider_top + i as f32 * (SLIDER_H + SLIDER_GAP);
        if y >= band_top
            && y <= band_top + SLIDER_H + SLIDER_GAP
            && x >= r.x - 4.0
            && x <= r.x + r.w + 4.0
        {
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
    fn hover_and_fill_ride_their_springs() {
        use crate::core::anim::Spring;
        let mut s = ViewState {
            volume_pct: 40,
            bright_pct: Some(70),
            hover_ctl: Some(ControlHit::Tile(0)),
            ..Default::default()
        };
        s.ctl_hover = Spring::new(1.0, crate::core::anim::SpringConfig::GENERIC);
        s.ctl_fill[0] = Spring::new(0.25, crate::core::anim::SpringConfig::GENERIC);
        s.ctl_fill[1] = Spring::new(0.5, crate::core::anim::SpringConfig::GENERIC);
        let nodes = content(FW, 700.0, TOP, &s);
        // The bars read the eased fill, so a volume key slides them; the raw
        // 40% / 70% only ever reach the label.
        let bars: Vec<f32> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Bar { progress, .. } => Some(*progress),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 2);
        assert!((bars[0] - 0.25).abs() < 1e-6);
        assert!((bars[1] - 0.5).abs() < 1e-6);
        // The hovered tile glows through the same spring.
        let hovered = nodes.iter().find_map(|n| match n {
            Node::RoundRect { rect, fill, .. } if (rect.y - tiles(FW, TOP)[0].y).abs() < 1e-3 => {
                Some(*fill)
            }
            _ => None,
        });
        let mut plain = s.clone();
        plain.hover_ctl = None;
        plain.ctl_hover = Spring::new(0.0, crate::core::anim::SpringConfig::GENERIC);
        let idle = content(FW, 700.0, TOP, &plain);
        let dim = idle.iter().find_map(|n| match n {
            Node::RoundRect { rect, fill, .. } if (rect.y - tiles(FW, TOP)[0].y).abs() < 1e-3 => {
                Some(*fill)
            }
            _ => None,
        });
        assert!(hovered.unwrap().a > dim.unwrap().a);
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
    fn speaker_icon_is_the_volume_mute_target_only() {
        let slider_top = circles_bottom(tiles_bottom(TOP) + BLOCK_GAP) + BLOCK_GAP;
        let tracks = sliders(FW, slider_top);
        let (cx, cy) = (
            tracks[0].x + tracks[0].w * 0.5,
            tracks[0].y + tracks[0].h * 0.5,
        );
        assert!(mute_at(FW, TOP, cx, cy));
        // The rest of the volume track stays a slider target.
        assert!(!mute_at(FW, TOP, tracks[0].x + 8.0, cy));
        // Brightness shares the geometry but has no mute button.
        let (bx, by) = (
            tracks[1].x + tracks[1].w * 0.5,
            tracks[1].y + tracks[1].h * 0.5,
        );
        assert!(!mute_at(FW, TOP, bx, by));
    }

    #[test]
    fn muted_volume_draws_the_slashed_speaker_and_amber_fill() {
        let mut s = ViewState {
            muted: true,
            volume_pct: 40,
            bright_pct: Some(70),
            ..Default::default()
        };
        s.ctl_fill[0] = crate::core::anim::Spring::new(0.25, crate::core::anim::SpringConfig::IOS);
        let nodes = content(FW, 700.0, TOP, &s);
        assert!(nodes.iter().any(|n| matches!(
            n,
            Node::Glyph {
                name: "volume-x",
                ..
            }
        )));
        let bar = nodes.iter().find_map(|n| match n {
            Node::Bar { fill, .. } => Some(*fill),
            _ => None,
        });
        assert_eq!(bar, Some(super::super::PILL_AMBER));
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
        let band_top = super::super::row_band_top();
        let band_bottom = super::super::PANEL_H_REF - super::super::FOOTER_BOTTOM_PAD;
        let slider_top = circles_bottom(tiles_bottom(band_top) + BLOCK_GAP) + BLOCK_GAP;
        let tracks = sliders(FW, slider_top);
        assert!(
            tracks[1].max_y() <= band_bottom - 2.0,
            "sliders end at {}, band ends at {} (need 2 px air)",
            tracks[1].max_y(),
            band_bottom
        );
    }
}
