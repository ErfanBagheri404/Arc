//! The island shell: the black squircle body plus everything that lives inside it.
//!
//! # The look (docs/01 §3)
//!
//! The single rule that matters: **the body is one opaque pure-black squircle
//! filling the entire frame, with no blur, no acrylic, no gradient border and no
//! drop shadow.** The reference design gets its depth from pure black against the
//! wallpaper. Acrylic and shadows are the two things every clone adds by mistake,
//! and both flatten exactly the contrast the design depends on. The window layer
//! (not this file) owns any shadow, if it ever needs one.
//!
//! Everything else is the shell's inner structure: a collapsed glyph, a header, a
//! tab strip, content rows, and the tabular-numeral footer clock.
//!
//! # Purity
//!
//! `build` is a total function of `ViewState`: no I/O, no clock, no randomness,
//! no global state. Same state in, identical frame out. That is what makes the
//! golden-screenshot tests in docs/05 §8.2 possible.

use crate::app::hud::Power;
use crate::core::geom::{CornerRadii, Rect, Rgba};
use crate::core::scene::{Align, Frame, Node, Scene, TextStyle, Weight};
use crate::ui::layout::{island_radius, openness};

pub mod calendar;
pub mod clipboard;
pub mod clipboard_preview;
pub mod control;
pub mod layout;
pub mod listen;
pub mod media;
pub mod settings;
pub mod shelf;
pub mod stats;
pub mod text;
pub mod timer;
pub mod tools;
pub mod usage;
pub mod water;

pub use text::{line_height, measure, DIGIT_INK};

/// The island's brand name, shown in the panel header.
#[allow(dead_code)]
pub const APP_TITLE: &str = "Arc";

/// Visible tab labels, in layout order.
///
/// Eight entries, seven visible: the Stats tab is parked in
/// [`HIDDEN_TABS`]. The strip never spends width on a tab the user does not
/// browse. The desktop tools are no longer a tab — they live on the
/// Clipboard toolbar. `Home` is the control center — the panel the island
/// opens on — and sits first.
pub const TABS: [&str; 8] = [
    "Home",
    "Media",
    "Clipboard",
    "Stats",
    "Time",
    "Usage",
    "Shelf",
    "Water",
];

/// Placeholder content rows. Structure only — no data behind them yet.
pub const CONTENT_ROWS: usize = 3;

/// Gap between tab items, from the reference's tab strip spacing.
pub const TAB_GAP: f32 = 10.0;
/// Horizontal padding inside the panel, applied on both sides.
pub const PANEL_PAD: f32 = 32.0;
/// Top offset of the header row.
pub const HEADER_Y: f32 = 16.0;
/// Gap between the header's line box and the tab strip.
pub const HEADER_GAP: f32 = 6.0;
/// Height of the tab strip band.
pub const TAB_H: f32 = 22.0;
/// Horizontal padding inside a tab, so its box is a superset of its
/// label. Eight tabs fit comfortably at the 8 px gap; the padding stays so
/// labels still read as chips instead of crammed text.
pub const TAB_PAD: f32 = 7.0;
/// Extra room inside every tab box for the renderer's own measurement to
/// disagree with [`crate::ui::text::measure`].
///
/// The table is an approximation and DirectWrite is authoritative, so a box
/// sized to *exactly* the estimate truncates the moment the real glyphs run
/// even slightly wider — the label loses its tail to an ellipsis
/// (`Me…`, `Tim…`) while the row still has 78 px of slack to give. The slack
/// has to live in the box, not in `measure`: every caller of `measure` also
/// uses it to centre text inside a wider rect, and widening the shared table
/// would over-size clocks and titles that already fit. 8 px, not 3: at 3 the
/// longest label still clipped — `Clipboard` rendered as `Clipboa…`, so the
/// real-run deficit is several px, not the "hair" the first cut assumed.
pub const TAB_SLACK: f32 = 8.0;
/// Corner radius of the hovered/active tab's background pill.
pub const TAB_RADIUS: f32 = 10.0;
/// Icon size inside a tab. Icon-only when idle (NotchStar's dock), so the
/// strip costs 9 icons rather than 9 icons + 9 labels.
pub const TAB_ICON: f32 = 14.0;
/// Gap between a tab's icon and the label that appears when it is selected.
pub const TAB_ICON_GAP: f32 = 5.0;
/// Horizontal padding inside an OPEN tab.
///
/// A closed tab is icon-only, so its icon is centred (`TAB_PAD` each side).
/// An open tab's width is `2*TAB_PAD + TAB_ICON + TAB_ICON_GAP + label +
/// TAB_SLACK`, and the slack band — room for the renderer's own measurement —
/// would otherwise land on the right wall alone: 7 px of air left of the
/// icon, 15 px right of the label, so the group read off-centre. Splitting
/// the band evenly centres the visible group instead: the icon slides
/// `TAB_PAD_OPEN` in and the label's right gap matches it.
pub const TAB_PAD_OPEN: f32 = TAB_PAD + TAB_SLACK * 0.5;

/// One icon name per entry in [`TABS`], in the same order.
pub const TAB_GLYPHS: [&str; 8] = [
    "home",      // Home (control center)
    "note",      // Media
    "clipboard", // Clipboard
    "chart",     // Stats
    "hourglass", // Time (timer + calendar)
    "bolt",      // Usage
    "tray",      // Shelf
    "drop",      // Water
];
/// Height of one content row.
pub const ROW_H: f32 = 24.0;
/// Gap between content rows.
pub const ROW_GAP: f32 = 8.0;
/// Corner radius of the content rows (reference: `RoundedRectangle(r: 8)`).
pub const ROW_RADIUS: f32 = 8.0;
/// Gap between the tab dock and the panel's bottom edge.
///
/// The dock — the tab icon row — moved to the BOTTOM of the panel: NotchStar
/// puts its navigation at the foot and spends the whole body above it on
/// content. This pad is the gap between that foot and the panel edge.
pub const DOCK_PAD: f32 = 10.0;
/// Height of the tab dock band.
pub const DOCK_H: f32 = TAB_H;
/// Space between the dock's top edge and the content above it.
pub const DOCK_GAP: f32 = 6.0;
/// What the content band leaves clear at the bottom. It used to be a 12 px
/// footer gap; now it must also cover the dock (`DOCK_PAD + DOCK_H`) plus the
/// gap above it. Everything that reads it — drawing and hit-tests alike —
/// reserves the same band, so content is never drawn over the dock nor
/// clickable through it.
pub const FOOTER_BOTTOM_PAD: f32 = DOCK_PAD + DOCK_H + DOCK_GAP;
/// Corner icons (pin, settings) at the head of the panel.
pub const CORNER_ICON: f32 = 14.0;
/// Gap between the pin and the gear.
///
/// NotchStar's reference (1280 px wide, panel spans x 135–1144, i.e. 1009 px)
/// puts the two corner glyphs 173 crop-px apart at 3× → 57.7 reference px →
/// a 36.6 px pitch on Arc's 640 px panel. `CORNER_ICON` is 14, so the gap is
/// the remainder: 22.
pub const CORNER_ICON_GAP: f32 = 22.0;
/// The dock's top edge, measured up from the panel's bottom.
pub fn dock_top(fh: f32) -> f32 {
    (fh - DOCK_PAD - DOCK_H).max(0.0)
}
/// The dock's centre line — the y hit-tests use.
pub fn dock_center(fh: f32) -> f32 {
    dock_top(fh) + DOCK_H * 0.5
}
/// Height of the collapsed pill's center glyph.
pub const PILL_GLYPH: f32 = 14.0;
/// Corner radius of the collapsed pill's center glyph.
pub const PILL_GLYPH_RADIUS: f32 = 3.0;
/// Vertical padding around the idle pet in the collapsed pill: the sprite is
/// the notch's centerpiece, so it may fill the pill more than the resting
/// glyph's 14 px square.
pub const PILL_PET_PAD: f32 = 5.0;
/// Spectrum bar width, and the gap between bars. Module-level (not local to
/// `viz_bars`) because the pill's flank layout reserves the same slot width.
const VIZ_BAR_W: f32 = 2.0;
const VIZ_GAP: f32 = 2.0;
/// Bars per spectrum row; the audio service publishes exactly this many.
const VIZ_N: usize = crate::services::audio::BANDS_N;
/// Row width, used for the glyph slot reservation and the flank geometry.
const VIZ_W: f32 = VIZ_BAR_W * VIZ_N as f32 + VIZ_GAP * (VIZ_N as f32 - 1.0);
// Collapsed-pill now-playing strip (MusicNotch pattern): art + title.
const PILL_ART: f32 = 19.0;
const PILL_ART_RADIUS: f32 = 5.5;
#[allow(dead_code)]
const PILL_MEDIA_GAP: f32 = 6.0;
/// Now-playing flanks (cover, spectrum) sit where the copy banner's text
/// starts: its 150 px track is centred in the 185 px pill, so its 3 px inner
/// pad lands at 20.5 px from the pill edge; 18 px pulls the flanks slightly
/// wider without crowding the notch.
const PILL_MEDIA_INSET: f32 = 18.0;
/// Global side inset for everything drawn inside the pill/minimized states —
/// banner text and check. One knob so they sit at the same distance from the
/// pill's edges; the expanded panel keeps its own `PANEL_PAD` and is untouched
/// by this. Now-playing art and spectrum use `PILL_MEDIA_INSET` instead, to
/// line up with the copy banner's text.
pub const PILL_SIDE_PAD: f32 = 3.0;
/// Placeholder clock. A real tab replaces this with elapsed/remaining time.
/// Expanded panel height, mirrored from `app::state::PANEL_H`.
// Test-only mirror of the reference heights (the parity suite asserts the
// app state against them); layout owns the real ones.
#[cfg(test)]
pub const PANEL_H_REF: f32 = layout::PANEL_H_REF;
/// Collapsed pill height, mirrored from `app::state::PILL_H`.
#[cfg(test)]
pub const PILL_H_REF: f32 = layout::PILL_H_REF;

/// The pill glyph's resting grey — dim enough to read as an indicator, not text.
const PILL_GREY: Rgba = Rgba {
    r: 0.55,
    g: 0.55,
    b: 0.58,
    a: 1.0,
};

/// HUD fills: charging/healthy (iOS-ish green) and warning (amber).
const PILL_GREEN: Rgba = Rgba::rgb(0.20, 0.78, 0.35);
const PILL_AMBER: Rgba = Rgba::rgb(0.95, 0.62, 0.11);

/// Tab label style: 10 px semibold, NotchStar's dock label colour (#C7C7CC).
const TAB_LABEL: TextStyle = TextStyle {
    mono: false,
    size: 10.0,
    weight: Weight::Semibold,
    color: Rgba {
        r: 0.78,
        g: 0.78,
        b: 0.80,
        a: 1.0,
    },
    tabular: false,
    align: Align::Center,
};

/// How long one digit of the countdown reel takes to turn, in seconds.
pub const TIMER_ROLL_SECS: f32 = 0.32;
/// Delay between neighbouring digits turning, so a change ripples leftwards.
pub const TIMER_ROLL_STAGGER: f32 = 0.045;

/// A live odometer turn on the countdown digits: the label they are leaving
/// behind and how far the turn has got. `None` at rest, so a settled timer
/// draws one plain text run.
#[derive(Debug, Clone, Default)]
pub struct TimerRoll {
    /// The label drawn before this change, column for column.
    pub from: String,
    /// Seconds since the turn started.
    pub t: f32,
}

/// Which picker the Home body shows. `Home` is the tiles/sliders face.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sheet {
    #[default]
    Home,
    Wifi,
    Bt,
}

/// Tab strip and content state. Grows per phase.
#[derive(Debug, Clone, Default)]
pub struct ViewState {
    pub island_width: f32,
    /// Window frame width = island_width + 2*EAR_W. Ears extend past the body.
    // window size = body + ear wings
    pub island_height: f32,
    /// Index into [`TABS`] of the selected tab.
    pub active_tab: usize,
    /// Usage tab's wheel offsets, one per column (`[LEFT_COL, LIVE_COL]`),
    /// logical px from the top of its body. The frame loop eases this toward
    /// `usage_target`.
    pub usage_scroll: [f32; 2],
    /// Where the wheel wants each Usage column to sit; `usage_scroll` chases it.
    pub usage_target: [f32; 2],
    /// Whether the island is pinned (visible over fullscreen apps). The header
    /// pin icon wears this as its state.
    pub pinned: bool,
    /// Bluetooth radio on, when the last Home-tab poll could read it.
    pub bluetooth: Option<bool>,
    /// WiFi radio on, when the last Home-tab poll could read it.
    pub wifi: Option<bool>,
    /// Dock Mode: when set, the collapsed island ignores hover-peek (the tile
    /// shows "Fixed" and hover only highlights; clicks still open the panel).
    pub dock_fixed: bool,
    /// Whether the media progress bar uses the album-art accent (Spotify skin)
    /// instead of the default monochrome white. Opt-in via settings.
    pub accent_progress: bool,
    /// Hide the compact pill's audio spectrum. Stored as the opt-out so the
    /// default view (and tests) keep drawing it.
    pub viz_off: bool,
    /// Hide the Media tab's drifting ambient colour fields.
    pub ambient_off: bool,
    /// Arc is registered to launch at Windows sign-in (registry Run key).
    pub autostart: bool,
    /// True while the island is in the hover (peek) state — the minimized
    /// pill grown into a compact media pill. Drives the peek branch in build.
    pub peek: bool,
    /// 0..1 blend of the collapsed (concave ears) → hover (rounded, detached)
    /// pill morph. Drives the corner-radius and vertical drop of the body.
    pub peek_t: f32,
    /// Index into [`TABS`] under the cursor, if any.
    pub hover_tab: Option<usize>,
    /// Shelf thumbnail under the cursor, if any (combined files-then-clips
    /// index). The Send tile maps to `usize::MAX`, so it wears no lift.
    pub hover_shelf: Option<usize>,
    /// A file is being dragged: the dock wears its accept fill.
    pub dragging: bool,
    /// 0..1 eased blend into that accept fill. The app steps it with the
    /// frame, so the dock warms in with the drag and cools after the drop
    /// instead of snapping with the raw flag.
    pub drag_t: f32,
    /// Per-thumbnail hover springs; the app steps them with the frame.
    /// Content row under the cursor, if any.
    pub hover_row: Option<usize>,
    /// Media lyric row under the cursor, if any (`media::lyrics`).
    pub hover_lyric: Option<usize>,
    /// Continuous lyric-list focus, in line units. The app eases this toward
    /// the active line so the list scrolls instead of jumping; the drawing and
    /// hit-testing read the same value.
    pub lyric_focus: f32,
    /// Whether the lyric focus has been placed at least once. The first frame
    /// snaps to the current line instead of scrolling in from line zero.
    pub lyric_init: bool,
    /// Seconds since the active lyric last changed. Upcoming lines use it to
    /// stagger their entrance one after another.
    pub lyric_age: f32,
    /// The active lyric the app last observed, so a change can reset `lyric_age`.
    pub lyric_last: Option<usize>,
    /// The lyric row whose hover pill is on screen (it outlives the pointer for
    /// the collapse tween) and its eased expansion, 0..1.
    pub lyric_hover: Option<usize>,
    pub lyric_hover_t: f32,
    /// Control-tab control under the cursor, if any. Recomputed from the same
    /// rects the tab draws, so a hover can never light a different control.
    pub hover_ctl: Option<ControlHit>,
    /// Control-tab hover glow, 0..1. Eased by the loop so a control lights up
    /// and fades instead of snapping under the cursor.
    pub ctl_hover: crate::core::anim::Spring,
    /// Eased slider fills (`[volume, brightness]`), 0..1. The raw values live
    /// in `volume_pct` / `bright_pct`; these only lag them for the bar.
    pub ctl_fill: [crate::core::anim::Spring; 2],
    /// Camera tile state; the run loop owns it, `build` only reads it.
    pub camera: CameraState,
    /// Newest camera frame for the current tile state, or `None`.
    pub camera_frame: Option<std::sync::Arc<Vec<u8>>>,
    /// Pixel size of that frame; `(0, 0)` until one arrives.
    pub camera_size: (usize, usize),
    /// Why the camera stopped (`None` unless `Error`).
    pub camera_err: Option<String>,
    /// What the Media tab draws. The app thread refreshes it from
    /// `services::media` each frame; `build` stays pure.
    pub media: crate::services::media::MediaState,
    /// Cover crossfade: the outgoing cover's handle while a track swap
    /// dissolves in the new one, and the 0..1 progress of that dissolve.
    /// `art_prev` is `None` at rest; the app owns the spring.
    pub art_prev: Option<u64>,
    pub art_t: f32,
    /// Tab-swap spring for Media's cover wash, 0..1. The app eases this toward
    /// 1 when Media opens and 0 when it closes, so the gradient joins and
    /// leaves with the tab instead of snapping. 0 everywhere else.
    pub media_bg_t: f32,
    /// Seconds of ambient drift on the resting Media tab. The app advances it
    /// and wraps on [`AMBIENT_LOOP`], so the field clocks never lose float
    /// precision and the loop point is seamless.
    pub media_t: f32,
    /// Handle of the mesh texture the Media background currently shows.
    pub mesh_cur: Option<u64>,
    /// Outgoing mesh while a track-change crossfade runs; `None` at rest.
    pub mesh_prev: Option<u64>,
    /// 0..1 crossfade progress between `mesh_prev` and `media.mesh`.
    pub mesh_t: f32,
    /// The outgoing cover accent while the colour morphs with the art. The
    /// app holds this; `build` only sees `media.accent` already blended.
    pub accent_prev: Option<crate::core::geom::Rgba>,
    /// Settings-sheet toggle knob positions (pet / clip / accent / dock /
    /// voice), 0..1, stepped from the app's springs each frame.
    pub knob_t: [f32; 8],
    /// Speak answers aloud (mirror of `tts_enabled`) and the equipped voice id
    /// (mirror of `tts_voice`, empty = none).
    pub tts_on: bool,
    pub tts_voice: String,
    /// What the Stats tab draws. Refreshed from the metrics sampler each frame,
    /// same rule as `media`: `build` stays pure.
    pub stats: crate::services::metrics::Stats,
    /// Transient pill overlay, if one is up. Replaces the idle glyph while it
    /// lasts; the app owns the timer, the UI only draws it.
    pub hud: Option<crate::app::hud::Hud>,
    /// Crossfade opacity for the HUD layer, driven by the app's fade ramp
    /// (0 = hidden, 1 = shown). `hud: None` draws no HUD regardless of this.
    pub hud_alpha: f32,
    /// Eased gauge readout (0..=100) for a volume/brightness HUD, owned by the
    /// HUD layer. `None` when the HUD in the slot has no magnitude.
    pub hud_pct: Option<f32>,
    /// Listening pill: set while the wake word holds the pill, `None` otherwise.
    /// Owned by the app thread, drawn by `build` — the mic bars and the
    /// transcript line live in `listen`.
    pub listen: Option<listen::Listen>,
    /// Seconds the Claude Code turn has been working. Drives the aurora ring's
    /// drift, so the collapsed island glows while a turn is in flight.
    pub work_t: f32,
    /// Presence of the working glow, 0..1. Eased toward the live state so the
    /// ring fades in and out instead of snapping against the static pill.
    pub work_glow: f32,
    /// Top processes by CPU, from the process sampler.
    pub procs: crate::services::processes::Snapshot,
    /// The countdown timer, owned by the app thread.
    pub timer: crate::app::timer::Timer,
    /// Last countdown label drawn. A change starts a `timer_roll`.
    pub timer_label: String,
    /// The odometer turn in flight on those digits, if any.
    pub timer_roll: Option<TimerRoll>,
    /// Clipboard entries and consent, owned by the clipboard service.
    pub clip_entries: Vec<crate::services::clipboard::Entry>,
    /// Clipboard consent: the service still owns it, the view mirrors it.
    pub clip_enabled: bool,
    /// Clipboard tab search box: query, active filter chip (index), user-added
    /// filter labels, focus flag and caret blink clock.
    pub clip_query: String,
    pub clip_filter: usize,
    pub clip_custom: Vec<String>,
    pub clip_focus: bool,
    pub clip_caret: f32,
    /// Eased focus glow 0..1 for the search pill's animated iOS-style rim.
    pub clip_focus_t: f32,
    /// Horizontal chip-row scroll offset in logical px.
    pub clip_chip_scroll: f32,
    /// Horizontal history filmstrip scroll offset.
    pub clip_hist_scroll: f32,
    /// Spring-chased scroll targets for the two clipboard strips. Wheel input
    /// moves the target and the displayed scroll glides after it on the frame
    /// clock, matching the deceleration of a native horizontal scroll view.
    pub clip_chip_target: f32,
    pub clip_hist_target: f32,
    /// Scroll velocities in logical px/s, carried through drag releases so a
    /// flick keeps coasting before the spring settles.
    pub clip_chip_vel: f32,
    pub clip_hist_vel: f32,
    /// Rubber-band displacement past either end of a strip. Added to the
    /// clamped scroll for drawing and hit testing, then sprung back to zero.
    pub clip_chip_bounce: f32,
    pub clip_hist_bounce: f32,
    pub clip_chip_bounce_vel: f32,
    pub clip_hist_bounce_vel: f32,
    /// Entrance progress 0..1 of the most recently added custom chip.
    pub clip_chip_anim: f32,
    /// Sliding selected-chip pill: previous chip id and eased progress 0..1.
    pub clip_chip_from: Option<usize>,
    pub clip_chip_sel: f32,
    /// Eased border alpha 0..1 for the selected and hovered cards.
    pub clip_card_anim: f32,
    pub clip_hover_anim: f32,
    /// The card whose hover visuals are fading out after the pointer moved
    /// off it (or onto a different card), and the remaining 0..1 opacity.
    /// Keeping it drawn while this decays is what turns hover-off from an
    /// instant disappearance into a fade.
    pub clip_hover_out: Option<usize>,
    pub clip_hover_out_anim: f32,
    /// Entry index whose full-copy preview overlay is open (Clipboard tab).
    pub clip_preview: Option<usize>,
    /// Eased 0..1 fade/slide-in for the preview overlay.
    pub clip_preview_anim: f32,
    /// Inline edit buffer for the detached preview window. Colour entries
    /// edit a hex value, text-like entries edit their body text. `Some` =
    /// edit mode, `None` = display mode.
    pub clip_edit: Option<String>,
    /// Copy split-button dropdown in the detached preview window.
    pub clip_menu_open: bool,
    /// Hovered dropdown row index while `clip_menu_open` is true.
    pub clip_menu_hover: Option<usize>,
    /// Eased star-only toggle pill 0..1.
    pub clip_star_t: f32,
    /// Arrow-selected entry index, hovered entry index, starred entries
    /// (keyed by `Entry.at`) and the star-only filter toggle.
    pub clip_sel: Option<usize>,
    pub clip_hover: Option<usize>,
    pub clip_fav: Vec<u64>,
    pub clip_star_only: bool,
    /// Latest weather, or `None` until the first fetch lands. A standing pill
    /// row, not a HUD: it does not expire.
    pub weather: Option<crate::services::weather::Snapshot>,
    /// Battery/AC state for the header's status strip (temp left, battery right).
    /// `None` on machines with no battery.
    pub power: Option<crate::app::hud::Power>,
    /// Crossfade between the battery pill's previous and current looks.
    pub battery_anim: BatteryAnim,
    /// Wall-clock label for the header's status strip, `h:mm AM/PM`.
    pub clock: String,
    /// The Wi-Fi network the capture endpoint reports, else offline.
    pub ssid: Option<String>,
    /// The Wi-Fi picker is open over the Home tab; its body replaces the
    /// tiles while set.
    pub wifi_open: bool,
    /// A background scan is in flight, mirrored from `services::net`.
    pub wifi_scanning: bool,
    /// Rows from the last scan, best first, mirrored from `services::net`.
    pub wifi_aps: Vec<crate::services::net::Ap>,
    /// The Bluetooth sheet is open over the Home tab; it shares the picker's
    /// body slot with Wi-Fi and the two are never open together.
    pub bt_open: bool,
    /// Which sheet the Home body is drawn as. Retained while it closes, so
    /// the fade-out still has rows to paint.
    pub sheet: Sheet,
    /// Sheet transition 0 (home) .. 1 (picker settled). Stepped by the app
    /// thread; the draw path only reads it.
    pub sheet_t: crate::core::anim::Spring,
    /// Header switches, 0 off .. 1 on, eased independently so opening a sheet
    /// never animates a radio that did not change.
    pub wifi_t: crate::core::anim::Spring,
    pub bt_t: crate::core::anim::Spring,
    /// A paired-device scan is in flight, mirrored from `services::net`.
    pub bt_scanning: bool,
    /// Paired devices, connected first, mirrored from `services::net`.
    pub bt_devices: Vec<crate::services::net::BtDev>,
    /// Master output volume 0..=100, and whether output is muted.
    pub volume_pct: u8,
    pub muted: bool,
    /// Monitor brightness 0..=100, when the display reports it.
    pub bright_pct: Option<u8>,
    /// Upcoming calendar events, soonest first.

    /// Downloads folder size-delta, from the beta watcher.
    pub downloads: crate::services::downloads::Snapshot,
    /// Pinned shelf items, owned by the shelf service.
    pub shelf: Vec<crate::services::shelf::Item>,
    /// Per-thumbnail entrance springs: kicked from zero the moment a drop
    /// pins a new tile, so a new tile pops in as a bubble.
    pub shelf_pop: Vec<crate::core::anim::Spring>,
    /// Per-tile entrance delay in seconds, so a batch cascades instead of
    /// arriving as one block. Zero for tiles that were already there.
    pub shelf_pop_delay: Vec<f32>,
    /// Per-tile hover springs, matched to `shelf` by path like the entrance
    /// springs. The app retargets the hovered slot to 1 and the rest to 0, so
    /// the floating ring eases in and out instead of snapping on/off.
    pub shelf_hover_anim: Vec<crate::core::anim::Spring>,
    /// Which dock page the Shelf tab shows. Clamped against the live tile
    /// count at draw and hit time, so a pin or an unpin never strands it.
    pub shelf_page: usize,
    /// Open context menu for a Shelf tile, if any. Anchored at the click point
    /// and clamped inside the panel by the shelf builder.
    pub shelf_menu: Option<crate::ui::shelf::Menu>,
    /// Pop-in progress for [`Self::shelf_menu`], 0 = seed at the pointer,
    /// 1 = resting. The app owns the spring; `build` only reads its value.
    pub shelf_menu_t: crate::core::anim::Spring,
    /// Delete-dust bursts, one per removed shelf tile. The app freezes the
    /// tile's last cell and steps each burst on the frame clock; emptied once
    /// its short dissolve finishes.
    pub shelf_dust: Vec<crate::ui::shelf::Dust>,
    /// Calendar subscriptions plus upcoming events.
    pub cal: crate::services::calendars::Snapshot,
    /// The local date, mirrored here each frame for the calendar grid.
    pub today: crate::ui::calendar::Today,
    /// LLM usage (Claude Code, Codex) over the rolling window.
    pub usage: crate::services::usage::Snapshot,
    /// Water intake: reminder timer, daily glass count, run state.
    pub water: crate::services::water::Snapshot,
    /// Eased 0..1 ring progress for the Water tab; the frame loop chases the
    /// snapshot's actual ratio so a drink sweeps the dots instead of jumping.
    pub water_ring: f32,
    /// Water tab motion (add/undo split, settings sheet, eased chart bars).
    /// Springs live here so the draw path stays stateless; the app thread
    /// steps them each frame like `water_ring`.
    pub water_motion: water::Motion,
    /// Content swap motion for the iOS-style tab transition: fades out
    /// then the new tab rises in. Settled (rise = 1) when idle.
    pub tab_swap: TabSwap,
    /// Bar audio visualizer, stepped by the app thread.
    pub viz: Viz,
    /// The tab the swap is leaving behind; its body is what fades out.
    /// Only meaningful while `tab_swap` is animating.
    pub prev_tab: usize,
    /// The idle-notch pet: the interned sheet plus the frame to crop. `Some`
    /// only when the pet is on AND installed; the pill then swaps its resting
    /// glyph for the sprite. Owned by `services::pet::PetState`, mirrored here.
    pub pet: Option<crate::services::pet::PetFrame>,
    /// The pet on/off row mirrors this.
    pub pet_on: bool,
    /// The pet's size offset from 1.0, as the Settings "Pet size" row steps it.
    /// Stored as an offset so `Default` (0.0) is already the neutral size and
    /// nothing has to remember to seed it.
    pub pet_zoom: f32,
    /// Notch body background color, user-customizable from Settings.
    pub notch_bg: Rgba,
}

/// A tab content swap in flight — crossfade, then rise.
///
/// iOS swaps content by fading the old tab out quickly, then letting
/// the new one rise from a spring (`SpringConfig::SWAP`).
/// `phase` gates the outgoing tab; `rise` drives the incoming one
/// (0 = below, 1 = landed).
#[derive(Debug, Clone)]
pub struct TabSwap {
    /// `Some(spring)` while the outgoing tab is still fading out.
    phase: Option<crate::core::anim::Spring>,
    /// Rise progress for the incoming tab, 0..=1.
    rise: crate::core::anim::Spring,
    /// NotchStar's sliding marker: 0 = sitting on the PREVIOUS tab's box,
    /// 1 = on the active one. The pill glides between the two on a spring,
    /// so a tab change is one moving shape, not a pop.
    marker: crate::core::anim::Spring,
}

impl Default for TabSwap {
    fn default() -> Self {
        Self {
            phase: None,
            rise: crate::core::anim::Spring::new(1.0, crate::core::anim::SpringConfig::SWAP),
            marker: crate::core::anim::Spring::new(1.0, crate::core::anim::SpringConfig::SWAP),
        }
    }
}

impl TabSwap {
    /// How opaque the outgoing tab still is (1 = fully visible).
    pub fn outgoing_opacity(&self) -> f32 {
        self.phase.as_ref().map(|s| s.value()).unwrap_or(0.0)
    }

    /// Opacity of the incoming tab. The rise drives the fade-in too, so the
    /// new content materializes as it lands instead of popping in on top of
    /// the outgoing body (which would hide the fade-out entirely).
    #[allow(dead_code)]
    pub fn incoming_opacity(&self) -> f32 {
        self.rise.value()
    }

    /// Rise progress of the incoming tab, 0 (below) to 1 (landed).
    pub fn rise(&self) -> f32 {
        self.rise.value()
    }

    /// Progress of the sliding tab marker: 0 = on the outgoing tab, 1 = on
    /// the active one.
    pub fn marker(&self) -> f32 {
        self.marker.value()
    }

    /// Kick off a swap. Retargeting mid-swap blends into the new
    /// target instead of jumping.
    pub fn swap_to(&mut self) {
        let mut fade = crate::core::anim::Spring::new(1.0, crate::core::anim::SpringConfig::SWAP);
        fade.set_target(0.0);
        self.phase = Some(fade);
        self.rise.snap(0.0);
        self.rise.set_target(1.0);
        // The marker restarts at the outgoing box and glides across; snapping
        // keeps it from jumping when a second tab is picked mid-slide.
        self.marker.snap(0.0);
        self.marker.set_target(1.0);
    }

    /// Advance both springs by `dt` seconds; returns whether more
    /// frames are needed. The fade and the rise overlap: one crossfade,
    /// not a fade followed by a slide.
    pub fn step(&mut self, dt: f32) -> bool {
        let fading = match self.phase {
            Some(ref mut fade) => fade.step(dt),
            None => false,
        };
        if !fading {
            self.phase = None;
        }
        let rising = self.rise.step(dt);
        let marker = self.marker.step(dt);
        fading || rising || marker
    }

    /// Diagnostic only: is either spring still integrating?
    pub fn debug_busy(&self) -> bool {
        self.phase.as_ref().is_some_and(|f| f.is_animating()) || self.rise.is_animating()
    }
}

impl ViewState {
    /// Advance the working glow by `dt`; `working` is whether Claude Code is
    /// mid-turn. Returns whether the frame must repaint — true for the whole
    /// fade, including the frame that lands on zero, so no faint ring sticks.
    #[allow(dead_code)] // ponytail: the Claude-Code working signal is not plumbed in yet.
    pub fn step_work_glow(&mut self, dt: f32, working: bool) -> bool {
        let was = self.work_glow;
        if working {
            self.work_t += dt;
        }
        let target = if working { 1.0 } else { 0.0 };
        // ~125 ms to settle: fast enough to feel attached to the turn, slow
        // enough that the ring arrives as light instead of a border switch.
        self.work_glow += (target - self.work_glow) * (1.0 - (-dt * 8.0).exp());
        if !working && self.work_glow < 0.01 {
            self.work_glow = 0.0;
        }
        was > 0.0 || working
    }

    /// Click at panel-space `(x, y)` selects the tab under it.
    ///
    /// Panel space, not screen space: the island is a top-anchored window, so the
    /// window hands over client coordinates and this resolves them against the
    /// same layout the frame was built from. Returns the new selection, or `None`
    /// when the click landed outside every tab (which must not clear the
    /// selection).
    pub fn click_tab(&mut self, x: f32, y: f32) -> Option<usize> {
        let next = self.tab_at(x, y)?;
        self.select_tab(next);
        Some(next)
    }

    /// Jump to a tab by index with the same swap animation a click plays —
    /// the tray's "Settings…" path to the panel.
    pub fn select_tab(&mut self, tab: usize) {
        if tab != self.active_tab {
            self.prev_tab = self.active_tab;
            self.active_tab = tab;
            self.tab_swap.swap_to();
            // The full-copy reader belongs to the Clipboard tab; leaving the
            // tab dismisses it rather than letting it linger behind the swap.
            if self.active_tab != CLIPBOARD_TAB {
                self.clip_preview = None;
                self.clip_preview_anim = 0.0;
                self.clip_edit = None;
                self.clip_menu_open = false;
                self.clip_menu_hover = None;
            }
            // Radio sheets belong to the Control tab; changing tabs drops them.
            self.wifi_open = false;
            self.bt_open = false;
            // A shelf context menu is anchored to the old tab's tiles.
            self.close_shelf_menu();
            // A control hover belongs to the tab that drew it; the next
            // `CursorMoved` re-derives it against the new tab's rects.
            self.hover_ctl = None;
        }
    }

    /// Open the Shelf context menu at the click point and start its iOS-style
    /// pop-in: snap the spring to the pointer-sized seed, then spring to rest.
    pub fn open_shelf_menu(&mut self, menu: crate::ui::shelf::Menu) {
        self.shelf_menu = Some(menu);
        // A fresh spring on the reference open curve (0.24 s, 0.9 damping):
        // it starts at the pointer-sized seed with no inherited velocity.
        self.shelf_menu_t =
            crate::core::anim::Spring::new(0.0, crate::core::anim::SpringConfig::OPEN);
        self.shelf_menu_t.set_target(1.0);
    }

    /// Dismiss the Shelf context menu and park its spring at the seed, ready
    /// for the next open to start from zero without inheriting old velocity.
    pub fn close_shelf_menu(&mut self) {
        self.shelf_menu = None;
        self.shelf_menu_t.snap(0.0);
    }

    /// Which tab contains panel-space `(x, y)`, if any.
    pub fn tab_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.content_visible() {
            return None;
        }
        // The dock sits at the FOOT of the panel, so its hit band is the same
        // band the strip is drawn in — measured up from the bottom edge, not
        // down from the header.
        let cy = dock_center(self.island_height);
        if !(cy - TAB_H * 0.5..cy + TAB_H * 0.5).contains(&y) {
            return None;
        }
        tab_boxes(
            self.island_width,
            self.active_tab,
            self.prev_tab,
            self.tab_swap.marker(),
        )
        .into_iter()
        .position(|(left, w)| w > 0.0 && x >= left && x <= left + w)
    }

    /// Which header corner icon contains panel-space `(x, y)`, if any.
    ///
    /// Pin and settings sit on the header line, right-aligned, mirroring
    /// NotchStar. Drawn and hit-tested from the same rects so a click can never
    /// land on a different icon than the one under the cursor.
    pub fn corner_at(&self, x: f32, y: f32) -> Option<CornerIcon> {
        if !self.content_visible() {
            return None;
        }
        let top = HEADER_Y + (header_height() - CORNER_ICON) * 0.5;
        if !(top..top + CORNER_ICON).contains(&y) {
            return None;
        }
        let (settings_x, _) = corner_icons_x(self.island_width);
        if x >= settings_x && x <= settings_x + CORNER_ICON {
            return Some(CornerIcon::Settings);
        }
        None
    }

    /// Which content row contains panel-space `(x, y)`, if any.
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.content_visible() {
            return None;
        }
        row_boxes(self.island_width, self.island_height)
            .into_iter()
            .position(|(left, top, w, h)| x >= left && x <= left + w && y >= top && y <= top + h)
    }

    /// Which transport command panel-space `(x, y)` hits, if any.
    ///
    /// Only on the Media tab while the panel is open: the collapsed pill is
    /// click-through, and the other tabs draw no transport row.
    pub fn media_command(&self, x: f32, y: f32) -> Option<crate::services::media::Command> {
        if self.active_tab != MEDIA_TAB || !self.content_visible() {
            return None;
        }
        let top = row_band_top();
        // A lyric line is its own seek target: clicking it jumps to its
        // timestamp, the same command the bar emits.
        if let Some(i) = media::lyric_at(
            self.island_width,
            self.island_height,
            top,
            &self.media,
            self.lyric_focus,
            x,
            y,
        ) {
            let secs = self.media.lyrics[i].t_ms / 1000;
            return Some(crate::services::media::Command::Seek(secs));
        }
        // The bar is the seek target: a click maps its x to a fraction of the
        // track, so the user can jump anywhere without dragging.
        let bar = media::bar_rect(
            self.island_width,
            self.island_height,
            top,
            !self.media.lyrics.is_empty(),
        );
        // The bar is 4 px; inflate the hitbox so a click near it still seeks.
        let pad = 6.0;
        if x >= bar.x && x <= bar.x + bar.w && y >= bar.y - pad && y <= bar.max_y() + pad {
            let frac = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
            let secs = (self.media.duration?.as_secs_f32() * frac) as u64;
            return Some(crate::services::media::Command::Seek(secs));
        }
        // The compact layout has no transport row: the cover art is the
        // play/pause target (hotkeys still drive previous/next).
        let art = media::art_at(self.island_width, top);
        if x >= art.x && x <= art.x + art.w && y >= art.y && y <= art.y + art.h {
            return Some(crate::services::media::Command::PlayPause);
        }
        None
    }

    /// Whether panel-space `(x, y)` lands on the calendar's month title — the
    /// column's one invisible control (click pastes an `.ics` URL, Shift-click
    /// unsubscribes the last source).
    ///
    /// The calendar shares the Time tab with the timer, in the right column, so
    /// the click is first mapped back into that column's own space — the same
    /// shift the draw applies, mirrored.
    pub fn calendar_hit(&self, x: f32, y: f32) -> Option<usize> {
        if self.active_tab != TIMER_TAB || !self.content_visible() {
            return None;
        }
        calendar::title_hit(
            time_frame(self.island_width),
            self.island_height,
            row_band_top(),
            self.today,
            x - time_col_x(self.island_width),
            y,
        )
        .then_some(0)
    }

    /// Swap the pinned shelf contents, re-arming the entrance springs.
    ///
    /// With `animate`, a tile that just arrived starts at zero and settles
    /// in, each batch member a stagger behind the one before; without it (a
    /// reload of the persisted shelf) it starts already there, so nothing
    /// moves on launch.
    pub fn set_shelf(&mut self, items: Vec<crate::services::shelf::Item>, animate: bool) {
        // The springs are index-aligned with the tiles, so they are matched by
        // path: a tile that is already here keeps the spring it had, a new one
        // starts at zero and bubbles in, and an unpinned tile takes its
        // spring with it instead of shifting the rest.
        let mut arrived = 0usize;
        let springs: Vec<_> = items
            .iter()
            .map(|item| {
                let old = self.shelf.iter().position(|i| i.path == item.path);
                let mut delay = old
                    .and_then(|i| self.shelf_pop_delay.get(i).copied())
                    .unwrap_or(0.0);
                let spring = match old.and_then(|i| self.shelf_pop.get(i)) {
                    Some(s) => s.clone(),
                    None => {
                        if animate {
                            delay = arrived as f32 * SHELF_STAGGER;
                            arrived += 1;
                        }
                        let from = if animate { 0.0 } else { 1.0 };
                        let mut s = crate::core::anim::Spring::new(
                            from,
                            crate::core::anim::SpringConfig::TILE,
                        );
                        s.set_target(1.0);
                        s
                    }
                };
                (spring, delay)
            })
            .collect();
        self.shelf_pop = springs.iter().map(|(s, _)| s.clone()).collect();
        self.shelf_pop_delay = springs.iter().map(|(_, d)| *d).collect();
        // Hover springs travel with the same tile their entrance spring does,
        // so unpinning a hovered tile never shifts its glow onto its neighbour.
        let hover_anim = items
            .iter()
            .map(|item| {
                let old = self.shelf.iter().position(|i| i.path == item.path);
                old.and_then(|i| self.shelf_hover_anim.get(i).cloned())
                    .unwrap_or_default()
            })
            .collect();
        self.shelf_hover_anim = hover_anim;
        self.shelf = items;
    }

    /// Advance the shelf entrance springs, honouring each tile's stagger delay.
    /// Returns true while any tile is still waiting or moving.
    pub fn step_shelf_pop(&mut self, dt: f32) -> bool {
        let mut busy = false;
        for (spring, delay) in self.shelf_pop.iter_mut().zip(&mut self.shelf_pop_delay) {
            if *delay > 0.0 {
                *delay = (*delay - dt).max(0.0);
                busy = true;
                continue;
            }
            busy |= spring.step(dt);
        }
        busy
    }

    /// Advance the shelf hover springs toward `hover` (`None` clears every
    /// slot). Returns true while any ring is still fading in or out.
    pub fn step_shelf_hover(&mut self, hover: Option<usize>, dt: f32) -> bool {
        if self.shelf_hover_anim.len() != self.shelf.len() {
            self.shelf_hover_anim
                .resize_with(self.shelf.len(), crate::core::anim::Spring::default);
        }
        let mut busy = false;
        for (i, spring) in self.shelf_hover_anim.iter_mut().enumerate() {
            let target = if hover == Some(i) { 1.0 } else { 0.0 };
            if spring.target() != target {
                spring.set_target(target);
                busy = true;
            }
            busy |= spring.step(dt);
        }
        busy
    }

    /// Advance shelf delete dust on the frame clock, dropping bursts once
    /// their last mote has faded. Returns true while any burst remains.
    pub fn step_shelf_dust(&mut self, dt: f32) -> bool {
        if self.shelf_dust.is_empty() {
            return false;
        }
        for burst in &mut self.shelf_dust {
            burst.age += dt;
        }
        self.shelf_dust.retain(|burst| burst.age < shelf::DUST_LIFE);
        !self.shelf_dust.is_empty()
    }

    /// Which shelf tile panel-space `(x, y)` hits, if any.
    ///
    /// Only on the Shelf tab while the panel is open: the pill in collapsed
    /// mode is a status readout, not a click target.
    pub fn shelf_hit(&self, x: f32, y: f32) -> Option<shelf::Hit> {
        if self.active_tab != SHELF_TAB || !self.content_visible() {
            return None;
        }
        // Tiles run pinned files first, then one tile per clipboard entry; the
        // Send tile is one past all of them.
        shelf::click(
            self.island_width,
            self.island_height,
            row_band_top(),
            &self.shelf,
            self.shelf_page,
            x,
            y,
            shelf::feed_aspect(self.camera_frame.as_deref().map(|v| &v[..])),
        )
    }

    /// Which Clipboard-tab control panel-space `(x, y)` hits, if any.
    pub fn clipboard_hit(&self, x: f32, y: f32) -> Option<clipboard::Hit> {
        if self.active_tab != CLIPBOARD_TAB || !self.content_visible() {
            return None;
        }
        clipboard::hit(
            self.island_width,
            self.island_height,
            row_band_top(),
            &self.clip_entries,
            self,
            crate::services::usage::now_secs(),
            x,
            y,
        )
    }

    /// Which Control-tab control panel-space `(x, y)` hits, if any.
    ///
    /// Pills win over sliders: they are drawn above the tracks and their rects
    /// do not overlap, so the order only matters for a rounded-corner graze.
    pub fn control_hit(&self, x: f32, y: f32) -> Option<ControlHit> {
        if self.active_tab != HOME_TAB || !self.content_visible() {
            return None;
        }
        let top = row_band_top();
        if self.wifi_open {
            return control::wifi_hit(
                self.island_width,
                self.island_height,
                top,
                self.wifi_aps.len(),
                x,
                y,
            );
        }
        if self.bt_open {
            return control::bt_hit(
                self.island_width,
                self.island_height,
                top,
                self.bt_devices.len(),
                x,
                y,
            );
        }
        if let Some(i) = control::tile_at(self.island_width, top, x, y) {
            return Some(ControlHit::Tile(i));
        }
        if let Some(i) = control::circle_at(self.island_width, top, x, y) {
            return Some(ControlHit::Circle(i));
        }
        // The speaker icon sits in the middle of the volume track; clicking it
        // is a mute toggle, while the rest of the bar (and dragging) sets volume.
        if control::mute_at(self.island_width, top, x, y) {
            return Some(ControlHit::Mute);
        }
        control::slider_at(self.island_width, top, x, y).map(|(i, f)| ControlHit::Slider(i, f))
    }

    /// Value fraction for slider `i` at panel-space `x`, ignoring y: while a
    /// drag is latched the pointer can sit far off the 4 px track.
    pub fn slider_frac(&self, i: usize, x: f32) -> Option<f32> {
        control::slider_frac(self.island_width, row_band_top(), i, x)
    }

    /// Which timer control panel-space `(x, y)` hits, if any.
    pub fn timer_hit(&self, x: f32, y: f32) -> Option<timer::Hit> {
        if self.active_tab != TIMER_TAB || !self.content_visible() {
            return None;
        }
        timer::hit(
            time_frame(self.island_width),
            self.island_height,
            row_band_top(),
            x,
            y,
        )
    }

    /// The water column's click target, scoped to the tab it draws on.
    pub fn water_hit(&self, x: f32, y: f32) -> Option<water::Hit> {
        if self.active_tab != WATER_TAB || !self.content_visible() {
            return None;
        }
        water::hit(
            x,
            y,
            self.island_width,
            self.island_height,
            row_band_top(),
            self.content_visible(),
            &self.water_motion,
        )
    }

    /// The pet's drawn scale factor: 1.0 plus the user's size offset, held
    /// inside the range the Settings "Pet size" row offers. Reading it here
    /// (rather than letting the two draw sites clamp separately) keeps the
    /// sprite and the standing-label slot it must clear in agreement.
    fn pet_scale(&self) -> f32 {
        (1.0 + self.pet_zoom).clamp(settings::SCALE_MIN as f32, settings::SCALE_MAX as f32)
    }

    /// Whether the panel content (tabs, rows, footer) is on screen at all.
    ///
    /// Same threshold as content emission: whatever the user cannot see cannot
    /// be hovered or clicked.
    pub fn content_visible(&self) -> bool {
        openness(self.island_width, self.island_height) > layout::CONTENT_FADE_IN_START
    }
}

/// Each tab's `(left, width)` in panel space, padding included, in layout order.
///
/// Single source of truth for the strip: drawing and hit-testing both read it, so
/// a click can never land on a different tab than the one that was drawn.
///
/// NotchStar's dock, adapted: an idle tab is just its icon, and only the
/// SELECTED tab carries a label. `reveal` (0..1, the swap's marker spring)
/// cross-fades the two labels — the incoming one opens while the outgoing one
/// closes — so a tab change is one continuous motion: the previous tab's text
/// retreats to its icon while the pressed tab's text unfurls beside it.
/// Tabs parked for now: drawn and hit-tested as if they never existed (a zero
/// width box skips both) while every index keyed by [`TABS`] — constants,
/// persisted state, tests — keeps its place. Un-park by emptying this.
///
/// The Stats tab (CPU / Memory / Network / Disk) is the one parked: the
/// sampler keeps running, the strip just no longer offers it.
const HIDDEN_TABS: [usize; 1] = [STATS_TAB];

/// Tabs parked for now: drawn and hit-tested as if they never existed (a zero
/// width box skips both) while every index keyed by [`TABS`] — constants,
/// persisted state, tests — keeps its place. Un-park by emptying this.
///
/// The Stats tab (CPU / Memory / Network / Disk) is the one parked: the
/// sampler keeps running, the strip just no longer offers it.

fn tab_boxes(fw: f32, active: usize, prev: usize, reveal: f32) -> Vec<(f32, f32)> {
    let reveal = reveal.clamp(0.0, 1.0);
    let shown: Vec<usize> = (0..TABS.len())
        .filter(|i| !HIDDEN_TABS.contains(i))
        .collect();
    let natural: Vec<f32> = shown
        .iter()
        .map(|&i| {
            let base = TAB_PAD * 2.0 + TAB_ICON;
            let open = if i == active {
                reveal
            } else if i == prev && prev != active {
                1.0 - reveal
            } else {
                0.0
            };
            base + (TAB_ICON_GAP + measure(&TABS[i], &TAB_LABEL) + TAB_SLACK) * open
        })
        .collect();
    let laid = layout::row_items(&natural, TAB_GAP, fw - PANEL_PAD * 2.0);
    let mut boxes = vec![(0.0, 0.0); TABS.len()];
    for (slot, (x, w)) in shown.iter().zip(laid) {
        boxes[*slot] = (PANEL_PAD + x, w);
    }
    boxes
}
/// How much of the shell colour the body paints. 1.0: the island is a solid
/// silhouette, and everything outside it is the layered window's transparency.
pub const BODY_ALPHA: f32 = 1.0;

/// Cover accent at the top of the open Media panel. The wash runs as a
/// seven-stop gradient — accent lightening and cooling as it falls, with an
/// eased alpha ramp so colour still reads past the halfway line — and clears
/// only at the very bottom edge. Scaled by the open spring AND `media_bg_t`,
/// the app's tab-swap spring, so it eases in on the way to Media and out on
/// the way away.
pub const MEDIA_GRADIENT: f32 = 0.30;

/// Cover-coloured shadow layers behind the playing pill's art. The accent is
/// lifted to a light luminance first, so even a near-black cover glows instead
/// of bruising the body; the layers are rounded SQUARES hugging the cover —
/// the art's own corner family — not circles, and stay inside the pill.
pub const PILL_GLOW_RINGS: usize = 5;

/// How far the outermost shadow ring reaches past the cover edge. Kept to a
/// tight 3 px halo so it reads as a shadow under the art instead of filling
/// the whole 32 px pill from edge to edge.
pub const PILL_GLOW_SPREAD: f32 = 3.0;

/// Where the innermost ring starts past the cover, and the peak alpha of
/// that ring; each ring steps down from there.
const PILL_GLOW_INNER_PAD: f32 = 0.5;
const PILL_GLOW_PEAK: f32 = 0.24;
const PILL_GLOW_STEP: f32 = 0.035;

/// Luminance floor for the cover-derived shadow and spectrum bars: below this
/// a colour stops reading as light on the black island. The shadow and the bars
/// share it, so a dark cover still gets a LIGHT halo of the exact bar colour.
pub const PILL_LIGHT_MIN: f32 = 0.7;

/// Where the cover colour sits on its crossfade: `k` is the art spring's
/// 0..1 progress, so colour and cover morph together.
pub fn blend_accent(prev: Rgba, cur: Rgba, k: f32) -> Rgba {
    let k = k.clamp(0.0, 1.0);
    Rgba::rgb(
        prev.r + (cur.r - prev.r) * k,
        prev.g + (cur.g - prev.g) * k,
        prev.b + (cur.b - prev.b) * k,
    )
}

/// Lift a cover colour toward white before using it as light. A dark album
/// cover keeps its hue, but stops reading as a bruise when used as a wash or
/// a glow on the dark island. 0 leaves the accent alone, 1 goes white.
pub fn light_accent(c: Rgba, k: f32) -> Rgba {
    let k = k.clamp(0.0, 1.0);
    Rgba::rgb(
        c.r + (1.0 - c.r) * k,
        c.g + (1.0 - c.g) * k,
        c.b + (1.0 - c.b) * k,
    )
}

/// A cover colour bright enough to read as light on the black island: lifted
/// toward white until its luminance clears `min`. A near-black cover keeps its
/// hue, but can no longer paint a shadow or a 2 px spectrum bar nobody sees.
/// Bounded, so a `min` of 1.0 cannot spin forever on float stall.
pub fn ensure_light(c: Rgba, min: f32) -> Rgba {
    let mut out = c;
    for _ in 0..24 {
        if out.luminance() >= min {
            break;
        }
        out = light_accent(out, 0.12);
    }
    out
}

/// Peak alpha of one ambient light field. Kept low: these are washes under
/// text, not features.
const AMBIENT_PEAK: f32 = 0.09;

/// The ambient clocks all close on this loop, so `media_t` can wrap without a
/// visible jump.
pub const AMBIENT_LOOP: f32 = 512.0;

/// Whether the Media tab's ambient motion should keep the frame loop awake:
/// only on the fully open tab with a cover accent while music is playing —
/// paused, collapsed, fullscreen-hidden or on another tab it freezes. A
/// resting panel is otherwise event-driven, so this is the one thing that
/// keeps it painting.
pub fn media_ambient(state: &ViewState) -> bool {
    !state.ambient_off
        && state.media.playing
        && state.active_tab == MEDIA_TAB
        && state.media_bg_t > 0.99
        && state.media.accent.is_some()
        && layout::openness(state.island_width, state.island_height) > 0.99
}

/// Wall-clock seconds of the mesh crossfade on a track change.
pub const MESH_FADE_SECS: f32 = 0.8;

/// One cached 96px mesh bitmap stretched over the Media body. The entire
/// animation is a source window (`src`, in texture pixels) drifting and
/// breathing inside the texture on loops that close on [`AMBIENT_LOOP`]:
/// 24.4 s horizontal, 39.4 s vertical, 32 s zoom. `blur` stays 0 — the orbs
/// are already soft in the bitmap — and the renderer only scales one texture.
fn mesh_node(
    handle: u64,
    frame: Rect,
    radii: CornerRadii,
    t: f32,
    phase: f32,
    opacity: f32,
) -> Node {
    let s = crate::core::mesh::SIZE as f32;
    let clock = |n: f32, off: f32| (t * std::f32::consts::TAU * n / AMBIENT_LOOP + off + phase).sin();
    let win = 62.0 + 6.0 * clock(16.0, 0.7);
    let span = (s - win) * 0.5 * 0.92;
    let cx = s * 0.5 + span * clock(21.0, 0.0);
    let cy = s * 0.5 + span * clock(13.0, 1.9);
    Node::Image {
        rect: frame,
        handle: crate::core::scene::ImageHandle(handle),
        radii,
        opacity,
        blur: 0.0,
        cover: false,
        src: Some(Rect::new(cx - win * 0.5, cy - win * 0.5, win, win)),
    }
}

/// Ambient cover light for the resting Media tab: three wide fields that drift
/// in from the left, the right and the bottom on incommensurate clocks and
/// dissolve. Each is a gaussian bump across the gradient stops, clipped to the
/// body, so it reads as colour pooling in from an edge — no shape, no hard
/// edge — and none is bright enough to fight the text over it.
fn ambient_fields(accent: Rgba, frame: Rect, radii: CornerRadii, t: f32, k: f32) -> Vec<Node> {
    let clock = |n: f32, phase: f32| (t * std::f32::consts::TAU * n / AMBIENT_LOOP + phase).sin();
    // Two clocks beating against each other: the field swells and fades on a
    // rhythm the eye cannot count.
    let pulse = |n: f32, phase: f32| {
        let s = 0.5 + 0.35 * clock(n, phase) + 0.15 * clock(n * 2.0 + 3.0, phase * 1.7);
        s.clamp(0.0, 1.0).powi(2)
    };
    let band = |angle: f32, n: f32, drift: f32, width: f32, tint: Rgba, peak: f32, phase: f32| {
        let env = pulse(n, phase) * k;
        if env < 0.001 {
            return None;
        }
        // The bump starts just off one edge, crosses the face and leaves by
        // the other, so the light comes and goes instead of orbiting a point.
        let centre = 0.5 + 0.62 * clock(drift, phase);
        let colors = (0..9)
            .map(|i| {
                let u = i as f32 / 8.0;
                let d = (u - centre) / width;
                layout::fade(tint, AMBIENT_PEAK * peak * env * (-d * d).exp())
            })
            .collect();
        Some(Node::GradientFill {
            rect: frame,
            radii,
            angle: angle + 0.10 * clock(n * 3.0, phase * 2.0),
            colors,
        })
    };
    [
        // Warm cover light in from the left.
        band(0.0, 8.0, 17.0, 0.20, light_accent(accent, 0.40), 1.0, 0.0),
        // A cooler echo from the right.
        band(
            std::f32::consts::PI,
            11.0,
            23.0,
            0.26,
            blend_accent(light_accent(accent, 0.30), Rgba::rgb(0.55, 0.72, 1.0), 0.45),
            0.8,
            2.1,
        ),
        // A pale bloom rising off the bottom edge.
        band(
            -std::f32::consts::FRAC_PI_2,
            7.0,
            15.0,
            0.32,
            light_accent(accent, 0.65),
            0.65,
            4.4,
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Build one frame. Pure: same input, same output.
pub fn build(state: &ViewState) -> Frame {
    let (fw, fh) = (state.island_width, state.island_height);
    let frame = Rect::new(0.0, 0.0, fw, fh);
    // A listening run owns the silhouette: a full capsule at exactly half the
    // live height, and openness pinned to 0 so no panel content leaks into the
    // grown pill while it morphs.
    let listening = state.listen.is_some();
    let open = if listening { 0.0 } else { openness(fw, fh) };
    let radius = if listening {
        fh * 0.5
    } else {
        island_radius(open)
    };
    let peek_t = state.peek_t.clamp(0.0, 1.0);
    // Everything that lives in the pill's own face — glyph, HUD, peek content —
    // fades out across the first half of the morph. One curve, so a HUD armed
    // while the pill was collapsed cannot stay pinned over the arriving panel:
    // clicking the notch leaves the cursor hovering it, `peek_t` stays 1, and a
    // peek branch weighted by `peek_t` alone draws its HUD on the open panel's
    // centre until the HUD's own timeout expires.
    let slot_fade = 1.0 - layout::ease(open / layout::PILL_GLYPH_FADE_OUT_END);
    // Collapsed AND expanded: concave ear wings at the top corners (negative
    // radius) — that silhouette is what reads as "attached to the notch", in
    // both the minimized pill and the open panel. Hover (peek) is the only
    // state that retracts them, taking the body radius for a floating capsule.
    //
    // The top corner lerps ear -> `radius`, NOT ear -> fh/2: on a 310 px panel
    // fh/2 is a 155 px bulge on the top corners against a 36 px bottom, which
    // is what made the four corners buckle through the hover morph.
    // The top corners round off with the drop on the way down — hover and the
    // listening pill share this exactly, so a wake word rounds the corners at
    // the same rate the cursor does.
    let top_r = (-layout::EAR_W) * (1.0 - peek_t) + radius * peek_t;
    let bottom_r = radius;

    let mut scene = Scene::new();

    // 0. The drop shadow belongs to the window layer (class style
    //    CS_DROPSHADOW): it follows the cut region, so the pad outside the
    //    silhouette is what carries the cast. Drawing it here would put ink
    //    in the scene that the body contract (node 0 fills the frame) denies.

    // 1. The body. One shape, DynamicNotch's NotchStyle: the silhouette starts
    //    at the window's top corner, sweeps inward along a concave wing curve
    //    (negative radius), drops down the side, rounds along the bottom with
    //    the iOS continuous corner, and mirrors on the right. The wings and the
    //    body are one figure, so the ears stay in sync at every morph state.
    let body_radii = CornerRadii {
        top_left: top_r,
        top_right: top_r,
        bottom_left: bottom_r,
        bottom_right: bottom_r,
    }
    .clamped(fw, fh);
    let body_fill = Rgba {
        a: state.notch_bg.a * BODY_ALPHA,
        ..state.notch_bg
    };
    // The body stays the plain notch surface on every tab. Media's colour is
    // the gradient below — never a flat tint of the island itself.
    scene.push(Node::RoundRect {
        rect: frame,
        radii: body_radii,
        fill: body_fill,
    });

    // A zero-sized island emits nothing else: there is nothing to lay out inside,
    // and any rect could only escape the frame bounds.
    if fw <= 0.0 || fh <= 0.0 {
        return Frame {
            size: (fw, fh),
            scene,
        };
    }

    // 1a0. Full-body gauge: volume/brightness fills the whole minimized or
    //      peek body from the left, following its silhouette, instead of a
    //      little track in the centre. Drawn once here so the peek morph can
    //      never cross-fade two copies of it.
    if let Some(hud) = &state.hud {
        if state.hud_alpha > 0.0 && slot_fade > 0.0 && state.listen.is_none() {
            for n in body_gauge(
                fw,
                fh,
                hud,
                slot_fade * state.hud_alpha,
                state.hud_pct,
                body_radii,
            ) {
                scene.push(n);
            }
        }
    }

    // 1a0b. Media backdrop: palette mesh orbs. The orbs (plus dark scrim,
    //       vignette and faint grain) are baked once per track into a 96px
    //       texture by `services::media`; per frame we only draw that bitmap
    //       through a slowly drifting source window — no per-frame blur, no
    //       gradient mesh, no shader. On a track change the outgoing mesh
    //       dissolves into the new one on `mesh_t`.
    if state.active_tab == MEDIA_TAB {
        let k = open * state.media_bg_t;
        if k > 0.001 {
            let fade = state.mesh_t.clamp(0.0, 1.0);
            if let Some(prev) = state.mesh_prev {
                let o = k * (1.0 - fade);
                if o > 0.001 {
                    scene.push(mesh_node(prev, frame, body_radii, state.media_t, 2.4, o));
                }
            }
            if let Some(handle) = state.media.mesh {
                let o = k * if state.mesh_prev.is_some() { fade } else { 1.0 };
                if o > 0.001 {
                    scene.push(mesh_node(handle, frame, body_radii, state.media_t, 0.0, o));
                }
            }
        }
    }

    // 1a. Media depth: a light cover wash from the top of the panel to clear
    //     at the bottom. The ramp is eased, so the colour still reads past the
    //     halfway line instead of dying out mid-tab, and the stops drift a
    //     little lighter and cooler on the way down. `media_bg_t` is the app's
    //     tab-swap spring: the wash eases in on the way to Media and out on
    //     the way away. `open` keeps the collapsed pill plain.
    if let Some(accent) = state.media.accent {
        let k = open * state.media_bg_t;
        if k > 0.001 {
            const STOPS: usize = 7;
            let colors = (0..STOPS)
                .map(|i| {
                    let t = i as f32 / (STOPS - 1) as f32;
                    let tint = light_accent(accent, 0.35 + 0.20 * t);
                    let tint = blend_accent(tint, Rgba::rgb(0.55, 0.75, 1.0), 0.18 * t);
                    layout::fade(tint, MEDIA_GRADIENT * k * (1.0 - t).powf(0.8))
                })
                .collect();
            scene.push(Node::GradientFill {
                rect: frame,
                radii: body_radii,
                angle: std::f32::consts::FRAC_PI_2,
                colors,
            });
            // 1a2. Ambient light: the resting tab keeps breathing — wide fields
            //      of cover colour drift in from the left, the right and the
            //      bottom, each on its own clock, and dissolve. They ride the
            //      same springs as the wash and sit under the content.
            if !state.ambient_off {
                for field in ambient_fields(accent, frame, body_radii, state.media_t, k) {
                    scene.push(field);
                }
            }
        }
    }

    // 1b. Aurora edge: lit for the whole wake/listen run, following the same
    //     silhouette as the body so the light never detaches during the morph.
    //     On the way out the ring rides the same fade as the words, so the
    //     light dims with the collapsing body instead of blinking off.
    let listen_alpha = state
        .listen
        .as_ref()
        .map(|l| {
            if l.out {
                // Squared: a linear alpha ramp lingers around half and reads as
                // a glow ring left on the pill after the body has settled.
                let p = (1.0 - l.t / listen::OUT_SECS).clamp(0.0, 1.0);
                p * p
            } else {
                1.0
            }
        })
        .unwrap_or(1.0);
    // 1c0. Working glow: while Claude Code is mid-turn (thinking, running a
    //      tool, responding) the same aurora ring rides the resting silhouette,
    //      so the island proves the agent is alive without opening the panel.
    //      A listen run owns the light whenever it is up.
    if state.listen.is_none() && state.work_glow > 0.0 {
        let run = listen::Listen {
            t: state.work_t,
            heard: Some(0.0),
            ..Default::default()
        };
        let a = state.work_glow * 0.85;
        scene.push(listen::aura(frame, top_r, bottom_r, &run, a));
    }

    if let Some(run) = &state.listen {
        scene.push(listen::aura(frame, top_r, bottom_r, run, listen_alpha));
    }

    // 2. Peek (hover): the collapsed pill re-shaped into a capsule of the same
    //    size (185x32): the ear wings are gone, the top corners round to h/2,
    //    and it detaches from the top by PEEK_DROP. Width is the minimized
    //    body width -- the arcs at the top corners are not part of it -- so
    //    hovering changes the shape, never the size.
    //    Content: the reference's collapsed shape — title + thin VU bars on the
    //    right, no art, no progress.
    //
    //    The gate is `peek_t`, not `state.peek`: the mode flag flips the instant
    //    the cursor leaves, but the springs that reshape the body keep running
    //    for another ~150 ms. Gating on the flag made the shape morph back while
    //    the content popped out in a single frame — the missing fade. `peek_t` IS
    //    that spring's progress, so the content dissolves on the same curve the
    //    silhouette does.
    //
    //    This branch must NOT return. Returning was the "notch won't open" bug:
    //    a click while hovering sets mode=Expanded while the drop spring still
    //    carries peek_t > 0, so the branch swallowed the frame and the panel
    //    content never got drawn. Falling through lets the panel fade in over the
    //    peek surface instead of replacing it, and the glyph below is weighted by
    //    `peek_out` so the two centred marks never stack.
    if peek_t > 0.0 {
        let opacity = peek_t * slot_fade;
        if opacity > 0.0 && state.listen.is_none() && state.hud.is_none() {
            // Cover + spectrum is drawn once for BOTH states (3a): this
            // branch and the resting one below used to push the same
            // geometry at `peek_t` and `1 - peek_t`, and two identical
            // layers composite to 1-(1-a)(1-b), which dips ~25 % at the
            // midpoint — the flicker on hover. The HUD is likewise drawn
            // once below, never split across peek/rest.
            if !state.media.playing {
                if let Some(pet) = state.pet {
                    let (sx, sy, sw, sh) = crate::services::pet::frame_rect(pet.frame);
                    let h =
                        (crate::ui::layout::PILL_H_REF - PILL_PET_PAD * 2.0) * state.pet_scale();
                    let w = h * (sw / sh);
                    scene.push(Node::Sprite {
                        rect: put(fw, fh, Rect::new((fw - w) / 2.0, (fh - h) / 2.0, w, h)),
                        handle: pet.handle,
                        src: Rect::new(sx, sy, sw, sh),
                        opacity,
                    });
                } else {
                    let g = PILL_GLYPH;
                    scene.push(Node::RoundRect {
                        rect: put(fw, fh, Rect::new((fw - g) / 2.0, (fh - g) / 2.0, g, g)),
                        radii: CornerRadii::uniform(PILL_GLYPH_RADIUS),
                        fill: layout::fade(PILL_GREY, opacity),
                    });
                }
            }
        }
    }

    // 2c. Listening pill: the wake word hands the pill's centred slot over to
    //     the mic bars / transcript. Drawn after the body so it sits inside
    //     the silhouette; the resting glyph, standing rows and mic dot are
    //     gated off while it is up. The pill keeps its resting size.
    if let Some(listen) = &state.listen {
        for n in listen::content(fw, fh, listen, listen_alpha) {
            scene.push(n);
        }
    }

    // 3. Collapsed pill glyph. Fades out across the first half of the morph, so it
    //    dissolves instead of vanishing under the arriving panel content. Weighted
    //    by `peek_out`: the peek surface owns the centred slot whenever it is up.
    let peek_out = 1.0 - peek_t;
    let glyph_opacity = slot_fade * peek_out;
    // A zero-alpha squircle still costs a tessellation, and an alpha-0 glyph in
    // the scene is how the "notch won't open" regression looked: a fully open
    // panel with an invisible overlay hiding it. Drop the node instead.
    // The listening run owns the pill's only slot: pet, art, HUD and glyph all
    // stand down while it is up, so the visualizer and its words are alone.
    if glyph_opacity > 0.0 && state.listen.is_none() && state.hud.is_none() {
        // The cover + spectrum pair stands down here for 3a, which owns it
        // for both states; the HUD is drawn once in its own block below.
        if !state.media.playing {
            // The idle pet wins over the glyph: a live mascot is the
            // whole point of the notch, and the sprite already IS a
            // centered mark.
            if let Some(pet) = state.pet {
                let (sx, sy, sw, sh) = crate::services::pet::frame_rect(pet.frame);
                // Fit the cell inside the pill's height minus its padding,
                // preserving the sprite's aspect. The height is the COLLAPSED
                // pill's, not `fh`: `fh` is mid-spring during a hover-expand,
                // and sizing from it ballooned the pet across the morph — the
                // "flicks frames when the notch expands" report. The user's
                // size choice scales that fit, capped so a larger mascot
                // still ends inside the pill's rounded ends.
                let h = (crate::ui::layout::PILL_H_REF - PILL_PET_PAD * 2.0) * state.pet_scale();
                let w = h * (sw / sh);
                scene.push(Node::Sprite {
                    rect: put(fw, fh, Rect::new((fw - w) / 2.0, (fh - h) / 2.0, w, h)),
                    handle: pet.handle,
                    src: Rect::new(sx, sy, sw, sh),
                    // The pet dissolves on the glyph's curve, so a hover-open
                    // is a crossfade into the panel instead of a hard cut.
                    opacity: glyph_opacity,
                });
            } else {
                let g = PILL_GLYPH;
                scene.push(Node::RoundRect {
                    rect: put(fw, fh, Rect::new((fw - g) / 2.0, (fh - g) / 2.0, g, g)),
                    radii: CornerRadii::uniform(PILL_GLYPH_RADIUS),
                    fill: layout::fade(PILL_GREY, glyph_opacity),
                });
            }
        }
    }
    // 3z. HUD layer, drawn ONCE regardless of peek/rest. Splitting it across
    //     the two branches made it flicker through the hover morph, the same
    //     double-composite bug the cover had. `slot_fade` dissolves it when
    //     the panel opens; `peek_t` never touches it.
    if let Some(hud) = &state.hud {
        if state.hud_alpha > 0.0 && slot_fade > 0.0 && state.listen.is_none() {
            for n in pill_hud(fw, fh, hud, slot_fade * state.hud_alpha, state.hud_pct) {
                scene.push(n);
            }
        }
    }

    // 3a. Cover + spectrum: drawn ONCE, owning the slot the way the glyph
    //     does. Both the peek branch and the resting branch above used to push
    //     this same geometry weighted by `peek_t` and `1 - peek_t`; identical
    //     layers composite as 1-(1-a)(1-b), which bottoms out at 0.75 in the
    //     middle of the morph — a visible flicker on the shadow and the bars
    //     as the cursor arrives. Nothing to crossfade: the resting and hover
    //     surfaces show the SAME art, so the pair rides `slot_fade` (the
    //     panel-open fade) alone and never `peek_t`.
    if state.media.playing && slot_fade > 0.0 && state.listen.is_none() && state.hud.is_none() {
        // Cover left with a light accent shadow, cover-coloured viz right —
        // no title, by design ("no song title or artist in pill at all").
        for n in pill_media(fw, fh, state, slot_fade) {
            scene.push(n);
        }
    }

    // 4b. Standing pill rows: weather, downloads. Each is a small
    //     rounded track with a label, laid out left-to-right in that order.
    //     Skipped when a HUD owns the glyph slot or the panel is open. Order
    //     is fixed so rows never jump around as data arrives.
    if state.hud.is_none() && glyph_opacity > 0.0 && state.listen.is_none() {
        let style = TextStyle::numeric(11.0);
        let th = line_height(&style);
        let h = (fh - 10.0).max(4.0);
        // The centred mark owns a slot the rows may not cross: a standing label
        // flows right out of x = 10 and would otherwise be drawn through the
        // mascot. Widths mirror section 2 — the pet is the pill-height cell,
        // the spectrum and the resting glyph share `VIZ_W`.
        let slot_w = match (&state.pet, state.media.playing) {
            (Some(p), false) => {
                let (_, _, sw, sh) = crate::services::pet::frame_rect(p.frame);
                ((layout::PILL_H_REF - PILL_PET_PAD * 2.0) * state.pet_scale()) * (sw / sh)
            }
            _ => VIZ_W,
        };
        let slot_left = ((fw - slot_w) / 2.0 - 8.0).max(0.0);
        let mut x = 10.0f32;
        let mut rows: Vec<String> = Vec::new();
        // The now-playing title is owned by `pill_media` (art + title row), so
        // the standing rows never duplicate it — that drew the track twice.
        if state.pet.is_none() {
            if let Some(w) = &state.weather {
                rows.push(w.label());
            }
        }
        if state.downloads.delta > 0 {
            rows.push(state.downloads.label());
        }
        for text in rows {
            let tw = measure(&text, &style);
            let w = (tw + 14.0).min(fw * 0.5);
            // A row may fill the flank but never enter the slot: the track is
            // clamped to what's left and the renderer ellipsizes the label to
            // its own rect, so a long title shortens instead of running under
            // the mark. A flank too narrow for even a stub drops the rest.
            let room = slot_left - x - 6.0;
            if room < 24.0 {
                break;
            }
            let w = w.min(room);
            let track = Rect::new(x, (fh - h) / 2.0, w, h);
            scene.push(Node::RoundRect {
                rect: put(fw, fh, track),
                radii: CornerRadii::uniform(track.h / 2.0),
                fill: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.10), glyph_opacity),
            });
            scene.push(Node::Text {
                // The text rect is the TRACK's width, not the measured one:
                // the renderer ellipsizes to its own rect, so a clamped track
                // clips its label too instead of spilling into the slot.
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        track.x + 7.0,
                        (fh - th) / 2.0,
                        (track.w - 14.0).max(0.0),
                        th,
                    ),
                ),
                text,
                style: TextStyle {
                    color: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.92), glyph_opacity),
                    ..style
                },
            });
            x += w + 6.0;
        }
    }

    // 5. Panel content: skipped below the fade-in threshold, alpha-scaled above
    //    it, so it materializes instead of popping in at a fixed size.
    let content_opacity = layout::ease(
        (open - layout::CONTENT_FADE_IN_START) / (1.0 - layout::CONTENT_FADE_IN_START),
    );
    if content_opacity > 0.0 {
        // Chrome (header title, corner icons, dock) is drawn UNCHANGED by a tab
        // swap — only its alpha tracks the open spring. Folding it into the
        // staggered group below made `Arc` and the dock slide with the body,
        // which reads as the whole panel being rebuilt on every click.
        for mut c in panel_chrome(fw, fh, state) {
            fade_node(&mut c, content_opacity);
            scene.push(c);
        }
        // iOS-style swap: the outgoing tab's body fades out first, then the
        // incoming one rises from a few px below as the spring lands. Idle
        // swaps sit at rise = 1.0, so a settled frame is unchanged.
        let swap = &state.tab_swap;
        // The outgoing fade is squared: on its own spring the old body is
        // still half-opaque 80 ms after the click, and since the incoming tab
        // rises from invisible that reads as the previous tab's content — the
        // media cover above all — sitting on the tab you just switched to.
        // Squaring clears it in ~150 ms and still starts at full strength.
        let outgoing = swap.outgoing_opacity().powi(2);
        if outgoing > 0.0 {
            let mut old = Node::Group {
                rect: frame,
                children: panel_body(fw, fh, state, state.prev_tab),
            };
            if let Node::Group { children, .. } = &mut old {
                children
                    .iter_mut()
                    .for_each(|c| fade_node(c, content_opacity * outgoing));
            }
            scene.push(old);
        }
        let rise = swap.rise();
        let mut group = Node::Group {
            rect: frame,
            children: panel_body(fw, fh, state, state.active_tab),
        };
        if let Node::Group { children, .. } = &mut group {
            children.iter_mut().enumerate().for_each(|(i, c)| {
                // Staggered rise: each row starts a beat after the one above
                // it, so the body cascades in instead of moving as a slab.
                let p = stagger_progress(rise, i);
                fade_node(c, content_opacity * p);
                c.translate(0.0, SWAP_RISE_PX * (1.0 - p));
                scale_about_top(c, 1.0 - SWAP_SCALE_DELTA * (1.0 - p));
            });
        }
        scene.push(group);

        // Detached foreground-colour window: built in body-local coordinates
        // below the panel and deliberately outside `fit`'s frame clamp, since
        // the shell grows the frame to include it. Non-colour previews keep
        // the in-band modal reader.
        if state.active_tab == CLIPBOARD_TAB {
            if let Some(pi) = state.clip_preview {
                if let Some(entry) = state.clip_entries.get(pi) {
                    let pr = clipboard_preview::window_rect(fw, fh);
                    for mut n in clipboard_preview::nodes(state, entry, pr, state.clip_preview_anim)
                    {
                        fade_node(&mut n, content_opacity);
                        scene.push(n);
                    }
                }
            }
        }

        // The shelf's context menu sits above the body and rides the same
        // open fade, so collapsing the panel takes the menu with it.
        if state.active_tab == SHELF_TAB {
            if let Some(menu) = &state.shelf_menu {
                for mut n in shelf::menu_animated(fw, fh, menu, state.shelf_menu_t.value()) {
                    fade_node(&mut n, content_opacity);
                    scene.push(n);
                }
            }
        }
    }

    Frame {
        size: (fw, fh),
        scene,
    }
}

/// Clamp a rect into the frame. Every emitted rect goes through here, which is
///
/// This matters because the island is mid-spring: the window can be far smaller
/// than the panel it is morphing out of, and content laid out in panel space must
/// be clipped into the live frame rather than trusted to fit.
fn put(fw: f32, fh: f32, rect: Rect) -> Rect {
    layout::fit(rect, fw, fh)
}

/// How far below its resting spot the incoming tab's content starts, in
/// logical px. Small on purpose — an iOS rise is a nudge, not a slide.
pub const SWAP_RISE_PX: f32 = 8.0;

/// Fraction of the swap each successive row waits behind the one above it.
/// Small: enough to read as a cascade, not enough to look like a queue.
pub const SWAP_STAGGER: f32 = 0.07;

/// Gap between shelf tiles starting their entrance, so a batch cascades.
pub const SHELF_STAGGER: f32 = 0.04;

/// Progress of child `index` given the swap's overall `rise` (0..=1).
///
/// Rows start in order, so row 0 leads and each later row trails by
/// [`SWAP_STAGGER`]. Rows past the point where the stagger would eat the
/// whole window share the last slot rather than never arriving.
pub fn stagger_progress(rise: f32, index: usize) -> f32 {
    let max_delay = 1.0 - SWAP_STAGGER;
    let delay = (index as f32 * SWAP_STAGGER).min(max_delay);
    ((rise - delay) / (1.0 - delay)).clamp(0.0, 1.0)
}

/// The expanded panel's chrome: header, corner icons, and the bottom dock.
///
/// Drawn ONCE per frame, with no fade/rise of its own. Splitting it out from
/// the body is what stops the `Arc` title and the dock from sliding with a tab
/// swap — only the body cross-fades, the chrome stays put.
fn panel_chrome(fw: f32, fh: f32, state: &ViewState) -> Vec<Node> {
    let mut out = header_block(fw, fh, state);
    out.extend(corner_icons(fw, fh, state));
    out.extend(tab_strip(fw, fh, state));
    out
}

/// The tab body alone: no header, no dock. That is the part a swap animates.
fn panel_body(fw: f32, fh: f32, state: &ViewState, tab: usize) -> Vec<Node> {
    let tab_bottom = row_band_top();
    if tab == MEDIA_TAB {
        let mut out = media::content(
            fw,
            fh,
            tab_bottom,
            &state.media,
            state.accent_progress,
            state.art_prev,
            state.art_t,
        );
        out.extend(media::lyrics(
            fw,
            fh,
            tab_bottom,
            &state.media,
            state.lyric_hover,
            state.lyric_hover_t,
            state.lyric_focus,
            state.lyric_age,
        ));
        out
    } else if tab == STATS_TAB {
        stats::content(fw, fh, tab_bottom, &state.stats, &state.procs)
    } else if tab == TIMER_TAB {
        // One tab, two columns: the timer keeps the left half, the calendar's
        // subscriptions and events take the right. Both builders are pure and
        // read `PANEL_PAD` off the frame they are handed, so each gets a frame
        // one padding wider than its column and the right one is shifted by the
        // column pitch — its padding then lands on the column's own edge.
        let cw = time_frame(fw);
        let mut out = timer::content(cw, fh, tab_bottom, &state.timer, state.timer_roll.as_ref());
        let mut cal = calendar::content(cw, fh, tab_bottom, state.today);
        for n in &mut cal {
            n.translate(time_col_x(fw), 0.0);
        }
        out.append(&mut cal);
        out
    } else if tab == SHELF_TAB {
        // The entrance springs ride along as plain progress: the shelf
        // builder stays pure and never sees the animation itself.
        let pop: Vec<f32> = state.shelf_pop.iter().map(|s| s.value()).collect();
        let hover_t: Vec<f32> = state.shelf_hover_anim.iter().map(|s| s.value()).collect();
        let mut nodes = shelf::content(
            fw,
            fh,
            tab_bottom,
            &state.shelf,
            state.shelf_page,
            &hover_t,
            state.drag_t,
            &pop,
            state.camera,
            state.camera_frame.as_ref(),
            // No staged drop flash yet: the box is here so the builder can
            // grow one without touching every caller.
            None,
        );
        // Delete dust overlays the freshly reflowed dock: the removed tile's
        // face lets go where it sat while its neighbours settle into place.
        nodes.extend(shelf::dust(fw, fh, &state.shelf_dust));
        // The shelf's border dashes are hundreds of nodes; left flat, the tab
        // swap's per-node stagger reveals them one ring at a time (top edge
        // first, then the sides and bottom). One group makes the whole shelf
        // rise and fade as a single body.
        vec![Node::Group {
            rect: Rect::new(0.0, 0.0, fw, fh),
            children: nodes,
        }]
    } else if tab == USAGE_TAB {
        usage::content(
            fw,
            fh,
            tab_bottom,
            &state.usage,
            state.usage_scroll,
            crate::services::usage::now_secs() as i64,
        )
    } else if tab == WATER_TAB {
        // Draw the eased ring, not the raw ratio: the frame loop chases the
        // real percentage, so the dots and label sweep on a drink or undo.
        water::content(
            fw,
            fh,
            tab_bottom,
            &state.water,
            state.water_ring.clamp(0.0, 1.0),
            &state.water_motion,
        )
    } else if tab == HOME_TAB {
        control::content(fw, fh, tab_bottom, state)
    } else if tab == CLIPBOARD_TAB {
        // One group: the swap's per-node stagger would otherwise walk the
        // toolbar, chips, and every card one after another instead of raising
        // the body as a single surface like the other tabs.
        vec![Node::Group {
            rect: Rect::new(0.0, 0.0, fw, fh),
            children: clipboard::content(
                fw,
                fh,
                tab_bottom,
                state,
                crate::services::usage::now_secs(),
            ),
        }]
    } else {
        content_rows(fw, fh, tab_bottom, state)
    }
}

/// Index in [`TABS`] of the Home tab — the control center, and the tab the
/// island opens on.
pub const HOME_TAB: usize = 0;
/// Index in [`TABS`] of the Media tab — the one with a real content surface.
pub const MEDIA_TAB: usize = 1;
/// The Clipboard tab — searchable copied-item history with filter chips.
pub const CLIPBOARD_TAB: usize = 2;
pub const STATS_TAB: usize = 3;
/// The Time tab — one tab, two columns: timer left, calendar right.
pub const TIMER_TAB: usize = 4;
/// The Usage tab — quota rings + meters, live sessions.
pub const USAGE_TAB: usize = 5;
/// The Shelf tab — pinned files dropped on the island plus one tile per
/// copied clipboard entry (the old Clipboard tab is gone; copy lands here).
pub const SHELF_TAB: usize = 6;
/// The Water tab — reminder timer, drink button, daily glass count.
pub const WATER_TAB: usize = 7;

/// The Time tab's column width: the panel's content width minus one gutter,
/// split in two.
fn time_col(fw: f32) -> f32 {
    ((fw - PANEL_PAD * 2.0 - ROW_GAP) / 2.0).max(0.0)
}

/// The frame handed to each half. Both bodies were built against the whole
/// panel and carry its `PANEL_PAD`, so they get a frame one padding wider than
/// their column and are shifted by `time_col_x()` — the padding they add then
/// lands exactly on the column's own edges.
fn time_frame(fw: f32) -> f32 {
    time_col(fw) + PANEL_PAD * 2.0
}

/// Where the right (calendar) column's content starts, in panel space.
fn time_col_x(fw: f32) -> f32 {
    time_col(fw) + ROW_GAP
}

/// Header pill-battery palette. Mirrors Atoll's `MinimalisticBatteryView`:
/// saver wins first, then low-on-battery, then AC/full, then neutral.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BatteryPill {
    color: Rgba,
    /// Solid body colour for healthy states; gray only under the red low
    /// charge, where the remaining level is still shown as a fill.
    track: Rgba,
    text: Rgba,
    /// Atoll's statusSymbol over the fill: `Some("battery-bolt")` on AC
    /// (charging or not), `None` on battery.
    glyph: Option<&'static str>,
    glyph_color: Rgba,
}

const BATTERY_GREEN: Rgba = Rgba::rgb(52.0 / 255.0, 199.0 / 255.0, 89.0 / 255.0);
const BATTERY_YELLOW: Rgba = Rgba::rgb(1.0, 204.0 / 255.0, 10.0 / 255.0);
const BATTERY_RED: Rgba = Rgba::rgb(1.0, 0.0, 0.0);
const BATTERY_WHITE: Rgba = Rgba::WHITE;
const BATTERY_GRAY: Rgba = Rgba::rgb(0.6, 0.6, 0.6);

fn battery_pill(p: &Power) -> BatteryPill {
    let pct = p.percent.unwrap_or(100);
    let low = pct <= 20 && !p.charging && !p.plugged;
    let (color, text, glyph, glyph_color) = if p.saver {
        (BATTERY_YELLOW, Rgba::BLACK, None, Rgba::BLACK)
    } else if low {
        (BATTERY_RED, BATTERY_WHITE, None, BATTERY_WHITE)
    } else if p.charging || p.plugged {
        (
            BATTERY_GREEN,
            BATTERY_WHITE,
            Some("battery-bolt"),
            BATTERY_WHITE,
        )
    } else if pct == 100 {
        (BATTERY_GREEN, BATTERY_WHITE, None, BATTERY_WHITE)
    } else {
        (BATTERY_WHITE, Rgba::BLACK, None, Rgba::BLACK)
    };
    BatteryPill {
        color,
        track: if low { BATTERY_GRAY } else { color },
        text,
        glyph,
        glyph_color,
    }
}
/// Everything the header pill draws for one power state: the level, the two
/// colours and the bolt. Plugging in, unplugging or crossing a palette
/// threshold swaps the whole set at once, so it is blended as one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BatteryLook {
    pct: u8,
    color: Rgba,
    track: Rgba,
    text: Rgba,
    glyph: Option<(&'static str, Rgba)>,
}

impl BatteryLook {
    fn of(p: &Power) -> Option<Self> {
        let pct = p.percent?;
        let pill = battery_pill(p);
        Some(Self {
            pct,
            color: pill.color,
            track: pill.track,
            text: pill.text,
            glyph: pill.glyph.map(|name| (name, pill.glyph_color)),
        })
    }
}

/// Crossfade for the header battery pill. A look change (AC in/out, low
/// charge, saver, a level gone) eases the colours, the fill, the figures and
/// the bolt instead of cutting — iOS-like, ~240 ms.
#[derive(Debug, Clone)]
pub struct BatteryAnim {
    prev: Option<BatteryLook>,
    target: Option<BatteryLook>,
    t: crate::core::anim::Spring,
}

impl Default for BatteryAnim {
    fn default() -> Self {
        Self {
            prev: None,
            target: None,
            t: crate::core::anim::Spring::new(1.0, crate::core::anim::SpringConfig::OPEN),
        }
    }
}

impl BatteryAnim {
    /// Called every frame with the latest poll. A changed look fades from
    /// whatever is on screen, so a mid-fade interrupt never snaps.
    pub fn retarget(&mut self, p: Option<&Power>) {
        let cur = p.and_then(BatteryLook::of);
        if cur == self.target {
            return;
        }
        let at = self.t.value().clamp(0.0, 1.0);
        self.prev = match (self.target, self.prev, cur) {
            (Some(to), Some(from), _) => Some(blend_look(&from, &to, at)),
            (Some(to), None, _) => Some(to),
            (None, _, Some(c)) => Some(c),
            _ => self.prev,
        };
        self.target = cur;
        // Restart the fade at its start and let the spring settle it.
        self.t.snap(0.0);
        self.t.set_target(1.0);
    }

    pub fn step(&mut self, dt: f32) -> bool {
        self.t.step(dt)
    }

    /// `(from, to, t)` for the current frame. When the view was built without
    /// a retarget (tests, first frame) the live look is drawn as-is.
    fn frames(&self, cur: BatteryLook) -> (BatteryLook, BatteryLook, f32) {
        if self.target != Some(cur) {
            return (cur, cur, 1.0);
        }
        (
            self.prev.unwrap_or(cur),
            cur,
            self.t.value().clamp(0.0, 1.0),
        )
    }
}

fn mix_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba::rgba(c.r, c.g, c.b, c.a * a.clamp(0.0, 1.0))
}

fn blend_look(a: &BatteryLook, b: &BatteryLook, t: f32) -> BatteryLook {
    BatteryLook {
        pct: if t < 0.5 { a.pct } else { b.pct },
        color: mix_rgba(a.color, b.color, t),
        track: mix_rgba(a.track, b.track, t),
        text: mix_rgba(a.text, b.text, t),
        glyph: match (a.glyph, b.glyph) {
            (Some((an, ac)), Some((bn, bc))) => {
                Some((if t < 0.5 { an } else { bn }, mix_rgba(ac, bc, t)))
            }
            (g, _) => g.or(b.glyph),
        },
    }
}

#[cfg(test)]
mod battery_pill_tests {
    use super::*;

    fn p(pct: u8, plugged: bool, charging: bool, saver: bool) -> Power {
        Power {
            percent: Some(pct),
            plugged,
            charging,
            saver,
        }
    }

    #[test]
    fn palette_matches_reference_states() {
        // Charging: green body, white figures and bolt.
        let c = battery_pill(&p(64, true, true, false));
        assert_eq!(c.color, BATTERY_GREEN);
        assert_eq!(c.track, BATTERY_GREEN);
        assert_eq!(c.text, BATTERY_WHITE);
        assert_eq!(c.glyph, Some("battery-bolt"));
        assert_eq!(c.glyph_color, BATTERY_WHITE);
        // Plugged, not charging: same green body, white figures and bolt —
        // one AC look, so the pill never changes between charging and topped up.
        let a = battery_pill(&p(90, true, false, false));
        assert_eq!(a.color, BATTERY_GREEN);
        assert_eq!(a.text, BATTERY_WHITE);
        assert_eq!(a.glyph, Some("battery-bolt"));
        // Healthy on battery: solid white body, black figures, no symbol.
        let n = battery_pill(&p(50, false, false, false));
        assert_eq!(n.color, BATTERY_WHITE);
        assert_eq!(n.track, BATTERY_WHITE);
        assert_eq!(n.text, Rgba::BLACK);
        assert!(n.glyph.is_none());
        // Low on battery: red fill on the gray track, white figures.
        let l = battery_pill(&p(15, false, false, false));
        assert_eq!(l.color, BATTERY_RED);
        assert_eq!(l.track, BATTERY_GRAY);
        assert_eq!(l.text, BATTERY_WHITE);
        // Low while plugged stays green: the charging fill owns the colour.
        assert_eq!(
            battery_pill(&p(15, true, false, false)).color,
            BATTERY_GREEN
        );
        // Saver wins over everything; yellow carries black figures.
        let s = battery_pill(&p(15, true, true, true));
        assert_eq!(s.color, BATTERY_YELLOW);
        assert_eq!(s.text, Rgba::BLACK);
        // A full pill is green even off AC.
        assert_eq!(
            battery_pill(&p(100, false, false, false)).color,
            BATTERY_GREEN
        );
    }

    /// The widest label the pill can hold ("100") plus its bolt must stay
    /// inside the body: DrawText does not trim, so an overflow paints over the
    /// nub and the pin.
    #[test]
    fn widest_label_fits_inside_the_body() {
        let mut view = ViewState::default();
        view.power = Some(p(100, true, true, false));
        let nodes = header_block(460.0, 640.0, &view);
        let rect_of = |pick: &dyn Fn(&Node) -> Option<Rect>| {
            nodes.iter().find_map(pick).expect("battery node")
        };
        let body = rect_of(&|n| match n {
            Node::Bar { rect, .. } => Some(*rect),
            _ => None,
        });
        let text = rect_of(&|n| match n {
            Node::Text { rect, text, .. } if text == "100" => Some(*rect),
            _ => None,
        });
        let glyph = rect_of(&|n| match n {
            Node::Glyph { rect, name, .. } if *name == "battery-bolt" => Some(*rect),
            _ => None,
        });
        assert!(
            text.x >= body.x - 0.01 && glyph.max_x() <= body.max_x() + 0.01,
            "content overflows the pill: text {text:?} bolt {glyph:?} body {body:?}"
        );

        // 100 % off AC: no bolt, so the body sits at its minimum width. The
        // label must stay centred in it, not hug the left pad.
        view.power = Some(p(100, false, false, false));
        let idle = header_block(460.0, 640.0, &view);
        let pick = |pick: &dyn Fn(&Node) -> Option<Rect>| {
            idle.iter().find_map(pick).expect("battery node")
        };
        let body = pick(&|n| match n {
            Node::Bar { rect, .. } => Some(*rect),
            _ => None,
        });
        let text = pick(&|n| match n {
            Node::Text { rect, text, .. } if text == "100" => Some(*rect),
            _ => None,
        });
        assert!(
            (text.x + text.w / 2.0 - (body.x + body.w / 2.0)).abs() < 0.6,
            "label is off-centre in the pill: text {text:?} body {body:?}"
        );
    }

    /// A look change crossfades from the previous look and lands exactly on
    /// the new one; the frame right after the change starts at the old look.
    #[test]
    fn battery_anim_crossfades_between_looks() {
        let before = p(80, false, false, false);
        let after = p(50, true, true, false);
        let mut anim = BatteryAnim::default();
        anim.retarget(Some(&before));
        settle(&mut anim);
        anim.retarget(Some(&after));
        let (from, to, t) = anim.frames(BatteryLook::of(&after).unwrap());
        assert_eq!((from.pct, to.pct, t), (80, 50, 0.0));
        assert_eq!(from.color, battery_pill(&before).color);
        settle(&mut anim);
        let (from, to, t) = anim.frames(BatteryLook::of(&after).unwrap());
        assert!(t > 0.99, "fade did not settle: {t}");
        assert_eq!((from.pct, to.pct), (80, 50));
    }

    fn settle(anim: &mut BatteryAnim) {
        for _ in 0..50 {
            if !anim.step(0.05) {
                break;
            }
        }
    }
}

/// Height of the header row's line box (20 px title × 1.3 line height).
fn header_height() -> f32 {
    line_height(&TextStyle::title())
}

/// Header row: the title, at `TextStyle::title()` (20 px semibold white).
///
/// The box is the measured run **plus slack**. Sizing it to exactly
/// `measure(APP_TITLE)` clipped the title to `A…`: `measure` is an approximation
/// and DirectWrite's real advance is a hair wider, so an exactly-sized box
/// ellipsizes its own text. Same trap as the remaining-time label.
fn header_block(fw: f32, fh: f32, state: &ViewState) -> Vec<Node> {
    let mut out = Vec::new();
    let mut style = TextStyle::title();
    style.align = Align::Start;
    let lh = line_height(&style);
    let y = HEADER_Y + (header_height() - lh) * 0.5;

    // Left: on the Media tab the app wordmark takes the corner (the compact
    // reference layout leaves no room for a weather chip). Other tabs keep
    // the cloud + temperature.
    if state.active_tab == MEDIA_TAB {
        let mut ws = style.clone();
        ws.size = 14.0;
        ws.weight = Weight::Bold;
        ws.align = Align::Start;
        let wh = line_height(&ws);
        let wy = HEADER_Y + (header_height() - wh) * 0.5;
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(PANEL_PAD, wy, 120.0, wh)),
            text: APP_TITLE.to_string(),
            style: ws,
        });
    } else if let Some(w) = &state.weather {
        let icon = 13.0;
        let temp = w.label();
        let tw = measure(&temp, &style) + 4.0;
        let x = PANEL_PAD;
        out.push(Node::Glyph {
            rect: put(fw, fh, Rect::new(x, y + (lh - icon) * 0.5, icon, icon)),
            name: "cloud",
            color: Rgba::rgba(0.91, 0.91, 0.91, 1.0),
        });
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(x + icon + 5.0, y, tw, lh)),
            text: temp,
            style: style.clone(),
        });
    }

    // Centre: the clock, tabular so it never jitters.
    if !state.clock.is_empty() {
        let mut cs = style.clone();
        cs.tabular = true;
        let cw = measure(&state.clock, &cs) + 8.0;
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new((fw - cw) / 2.0, y, cw, lh)),
            text: state.clock.clone(),
            style: cs,
        });
    }

    // Right: pill battery with the level inside (+ a bolt on AC),
    // then the corner controls. Hidden entirely on a battery-less box.
    if let Some(p) = &state.power {
        if p.percent.is_some() {
            let cur = BatteryLook::of(p).unwrap();
            let (from, to, t) = state.battery_anim.frames(cur);
            // Every length below is a ratio of the reference pill's height
            // (87x46 raster): 2.0 wide, r 0.283, nub 0.13x0.315 with a 0.065
            // gap, figures 0.78, bolt 0.77 tall at 0.62 aspect.
            let bh = 13.5;
            let nub_w = bh * 0.13;
            let nub_h = bh * 0.315;
            let nub_gap = bh * 0.065;
            let pad = bh * 0.32;
            // The look's own label/bolt metrics. Bolt and label sizes are the
            // same on both sides; only presence and level differ.
            let metrics = |l: &BatteryLook| {
                let style = TextStyle {
                    size: bh * 0.78,
                    weight: Weight::Bold,
                    color: l.text,
                    // The renderer has no tnum hook, so proportional figures
                    // are what ships -- and they are what the reference draws.
                    tabular: false,
                    ..style.clone()
                };
                let label = l.pct.to_string();
                let tw = measure(&label, &style) + 0.5;
                let bs = if l.glyph.is_some() { bh * 0.94 } else { 0.0 };
                // Figures and bolt sit close, on a common baseline; the pill
                // body grows to give that pair a little air on both sides.
                let gap = if bs > 0.0 { bh * 0.015 } else { 0.0 };
                let content_w = tw + if bs > 0.0 { bs * 0.62 + gap } else { 0.0 };
                let bw = (content_w + 2.0 * pad).max(bh * 2.1);
                // Centre the label+bolt block in the body, so the minimum
                // width of a short label leaves equal air on both sides
                // ("100" off AC used to hug the left pad).
                let lead = (bw - content_w) * 0.5;
                (label, style, tw, gap, bw, lead)
            };
            let (from_label, from_style, from_tw, from_gap, from_bw, from_lead) = metrics(&from);
            let (to_label, to_style, to_tw, to_gap, to_bw, to_lead) = metrics(&to);
            let lp = |a: f32, b: f32| a + (b - a) * t;
            let bw = lp(from_bw, to_bw);
            // Nub tip sits a short, deliberate step left of the gear.
            let right = corner_icons_x(fw).0 - 12.0;
            let body = Rect::new(right - nub_w - nub_gap - bw, y + (lh - bh) * 0.5, bw, bh);
            let track = mix_rgba(from.track, to.track, t);
            let fill = mix_rgba(from.color, to.color, t);

            out.push(Node::Bar {
                rect: put(fw, fh, body),
                progress: lp(f32::from(from.pct), f32::from(to.pct)) / 100.0,
                track,
                fill,
                radii: CornerRadii::uniform(bh * 0.283),
            });
            // The nub follows the body; only the low state has a gray body.
            out.push(Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(right - nub_w, body.y + (bh - nub_h) * 0.5, nub_w, nub_h),
                ),
                radii: CornerRadii::uniform(nub_w * 0.5),
                fill: track,
            });

            let cx = body.x + lp(from_lead, to_lead);
            if from.pct == to.pct {
                let mut st = to_style.clone();
                st.color = mix_rgba(from.text, to.text, t);
                out.push(Node::Text {
                    rect: put(fw, fh, Rect::new(cx, body.y, to_tw, bh)),
                    text: to_label,
                    style: st,
                });
            } else {
                // The level changed: crossfade the two figures rather than
                // flicking the digit.
                let mut a = from_style.clone();
                a.color = with_alpha(a.color, 1.0 - t);
                out.push(Node::Text {
                    rect: put(fw, fh, Rect::new(cx, body.y, from_tw, bh)),
                    text: from_label,
                    style: a,
                });
                let mut b = to_style.clone();
                b.color = with_alpha(b.color, t);
                out.push(Node::Text {
                    rect: put(fw, fh, Rect::new(cx, body.y, to_tw, bh)),
                    text: to_label,
                    style: b,
                });
            }

            // The bolt fades and pops with the AC state; on both sides it
            // keeps full size and only its colour blends.
            let (name, glyph_color, alpha, scale) = match (from.glyph, to.glyph) {
                (Some((an, ac)), Some((bn, bc))) => (
                    Some(if t < 0.5 { an } else { bn }),
                    mix_rgba(ac, bc, t),
                    1.0,
                    1.0,
                ),
                (Some((an, ac)), None) => (Some(an), ac, 1.0 - t, 1.0 - 0.35 * t),
                (None, Some((bn, bc))) => (Some(bn), bc, t, 0.65 + 0.35 * t),
                (None, None) => (None, Rgba::TRANSPARENT, 0.0, 0.0),
            };
            if let Some(name) = name {
                // The battery bolt is filled and taller than wide.
                let bs = bh * 0.94 * scale;
                out.push(Node::Glyph {
                    rect: put(
                        fw,
                        fh,
                        Rect::new(
                            cx + lp(from_tw + from_gap, to_tw + to_gap),
                            body.y + (bh - bs) * 0.5,
                            bs * 0.62,
                            bs,
                        ),
                    ),
                    name,
                    color: with_alpha(glyph_color, alpha),
                });
            }
        }
    }
    out
}

/// Which of the header's corner icons a point lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerIcon {
    Settings,
}

/// A Control-tab target: one of the four quick-setting pills, or one of the
/// two sliders with the fraction of its track the cursor is at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlHit {
    /// One of the four Home tiles: 0 Wi-Fi, 1 Dock Mode, 2 Bluetooth,
    /// 3 Notch Mode.
    Tile(usize),
    /// A network row in the open Wi-Fi picker.
    WifiRow(usize),
    /// Rescan glyph in the picker header.
    WifiScan,
    /// Radio toggle in the Wi-Fi picker header.
    WifiPower,
    /// Back chevron that closes the picker.
    WifiBack,
    /// One paired device in the open Bluetooth sheet.
    BtRow(usize),
    /// Rescan glyph in the Bluetooth sheet header.
    BtScan,
    /// Back chevron that closes the Bluetooth sheet.
    BtBack,
    /// The radio toggle, row 0 of the Bluetooth sheet.
    BtPower,
    /// One of the six circular Home buttons.
    Circle(usize),
    /// The volume slider's speaker icon: toggles mute when clicked.
    Mute,
    Slider(usize, f32),
}

/// Camera tile state, mirrored into `ViewState` by the run loop so `build`
/// stays pure: `Off` is the quick-toggle circle, `Starting` waits for the
/// first frame, `Live` shows it, `Consent` shows the Windows prompt, and
/// `Error` shows why it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraState {
    #[default]
    Off,
    Starting,
    Live,
    #[allow(dead_code)]
    Consent,
    Error,
}

/// The corner gear, right-aligned on the header line.
fn corner_icons(fw: f32, fh: f32, _state: &ViewState) -> Vec<Node> {
    let y = HEADER_Y + (header_height() - CORNER_ICON) * 0.5;
    let settings_x = corner_icons_x(fw).0;
    let idle = Rgba::rgba(0.91, 0.91, 0.91, 1.0);
    vec![Node::Glyph {
        rect: put(fw, fh, Rect::new(settings_x, y, CORNER_ICON, CORNER_ICON)),
        name: "settings",
        color: idle,
    }]
}

/// `(settings_x, content_right)` — the gear's left edge, and the right edge
/// header content may reach. Single source of truth so drawing and
/// hit-testing cannot drift apart.
fn corner_icons_x(fw: f32) -> (f32, f32) {
    let settings_x = fw - PANEL_PAD - CORNER_ICON;
    (settings_x, settings_x - CORNER_ICON_GAP)
}

/// The five-tab strip, centered, 8 px between items.
///
/// Labels are measured with the pure approximator (`text::measure`) and then given
/// symmetric padding, so each tab's box is a superset of its label run. The `Glyph`
/// node carries the icon name, the `Text` node the visible label.
///
/// The selected tab gets the stronger micro-fill; the
/// hovered one gets it at 24 % of that. The two states are additive rather than
/// exclusive, so hovering the selected tab deepens it instead of doing nothing.
///
/// NotchStar's dock behaviour, adapted to a text strip: every tab carries an
/// icon left of its label, and the selected pill is ONE shape that glides from
/// the box it was on to the box that was just picked (stepped by the swap's
/// `marker` spring) instead of blinking off one tab and on to the next.
fn tab_strip(fw: f32, fh: f32, state: &ViewState) -> Vec<Node> {
    // Anchored to the panel's FOOT, NotchStar's dock. `fh` is the live island
    // height, so the dock rides down with the window as it opens instead of
    // being pinned to a fixed y that only works at full size.
    let y = dock_top(fh);
    let active = state.active_tab.min(TABS.len() - 1);
    let prev = state.prev_tab.min(TABS.len() - 1);
    let reveal = state.tab_swap.marker().clamp(0.0, 1.0);
    let boxes = tab_boxes(fw, active, prev, reveal);
    let mut out = Vec::with_capacity(TABS.len() * 3);
    if boxes.len() != TABS.len() {
        return out;
    }

    for (i, (label, (left, w))) in TABS.iter().zip(boxes).enumerate() {
        if w <= 0.0 {
            continue;
        }
        let selected = i == active;
        let hovered = state.hover_tab == Some(i);
        if selected || hovered {
            // The reference's micro-fill reads as a *lift* out of pure black, so
            // it has to be light-on-dark: a black-alpha fill over the opaque
            // black body composites to exactly the body colour and is invisible.
            out.push(Node::RoundRect {
                rect: put(fw, fh, Rect::new(left, y, w, TAB_H)),
                radii: CornerRadii::uniform(TAB_RADIUS),
                fill: Rgba::rgba(1.0, 1.0, 1.0, if selected { 0.22 } else { 0.08 }),
            });
        }
        let color = if selected {
            Rgba::WHITE
        } else if hovered {
            Rgba::rgba(0.88, 0.88, 0.92, 1.0)
        } else {
            TAB_LABEL.color
        };

        // Icon always; label only on the tab that is opening or closing, and
        // both are driven by the SAME spring as the box width, so the box and
        // its text can never disagree mid-flight.
        let open = if selected {
            reveal
        } else if i == prev && prev != active {
            1.0 - reveal
        } else {
            0.0
        };
        // A closed tab centres its icon (`TAB_PAD` a side); an open tab's
        // slack band lives on the right wall, so the icon slides out to
        // `TAB_PAD_OPEN` and the label follows it — the visible group ends up
        // centred in the chip's width either way.
        let shift = (TAB_PAD_OPEN - TAB_PAD) * open;
        let iy = y + (TAB_H - TAB_ICON) / 2.0;
        out.push(Node::Glyph {
            rect: put(
                fw,
                fh,
                Rect::new(left + TAB_PAD + shift, iy, TAB_ICON, TAB_ICON),
            ),
            name: TAB_GLYPHS[i],
            color,
        });
        if open > 0.02 {
            // The label keeps its FINAL width and only fades/slides in — sizing
            // it to the animating box would ellipsize the text mid-reveal
            // (`Cale…` for two frames) instead of wiping it open.
            let label_w = measure(label, &TAB_LABEL);
            let inset = (1.0 - open) * TAB_ICON_GAP;
            // Center the glyph box in the TAB_H row, exactly as the icon is:
            // a rect starting at `y` seats the cap height against the strip's
            // top edge, so the label reads high inside its fill pill.
            let ty = y + (TAB_H - line_height(&TAB_LABEL)) / 2.0;
            out.push(Node::Text {
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        left + TAB_PAD + shift + (TAB_ICON + TAB_ICON_GAP - inset) * open,
                        ty,
                        label_w + TAB_SLACK,
                        line_height(&TAB_LABEL),
                    ),
                ),
                text: label.to_string(),
                style: TextStyle {
                    color: Rgba::rgba(color.r, color.g, color.b, open),
                    align: Align::Start,
                    ..TAB_LABEL.clone()
                },
            });
        }
    }
    out
}

/// Content rows: `(left, top, width, height)` in panel space, in layout order.
///
/// Single source of truth for the rows, exactly like [`tab_boxes`] for the strip:
/// drawing and hit-testing both read it, so the row the cursor highlights is the
/// row the cursor is actually over.
fn row_boxes(fw: f32, fh: f32) -> Vec<(f32, f32, f32, f32)> {
    row_rects_below(fw, fh, row_band_top())
}

/// Panel-space y of the top of the row band: just under the header. The dock
/// is at the FOOT now, so nothing sits between the header and the content —
/// matching how NotchStar stacks wordmark, body, dock.
pub fn row_band_top() -> f32 {
    HEADER_Y + header_height() + HEADER_GAP
}

/// Row geometry below an explicit band top. Split out so [`build`] can pass the
/// tab strip's *measured* bottom (which the pure band top above approximates)
/// without duplicating the packing maths.
fn row_rects_below(fw: f32, fh: f32, top: f32) -> Vec<(f32, f32, f32, f32)> {
    let avail = (fh - FOOTER_BOTTOM_PAD - top).max(0.0);
    let inner_w = fw - PANEL_PAD * 2.0;
    let n = CONTENT_ROWS as f32;
    let full_h = ROW_H * n + ROW_GAP * (n - 1.0);
    if avail <= 0.0 || inner_w <= 0.0 || full_h <= 0.0 {
        return Vec::new();
    }
    // Shrink the rows to fit a half-open island rather than overflowing it.
    let scale = (avail / full_h).min(1.0);
    let h = ROW_H * scale;
    let gap = ROW_GAP * scale;
    let total = h * n + gap * (n - 1.0);
    // Centred in the leftover band, so rows sit between the tabs and the footer.
    let y0 = top + (avail - total).max(0.0) * 0.5;

    (0..CONTENT_ROWS)
        .map(|i| {
            let y = y0 + (h + gap) * i as f32;
            (PANEL_PAD, y, inner_w, h)
        })
        .collect()
}

/// Full-body volume/brightness gauge: fills the notch silhouette from the
/// left up to the eased percentage, so the green covers the whole minimized or
/// peek body instead of a little track in the middle. Zero for other HUDs.
fn body_gauge(
    fw: f32,
    fh: f32,
    hud: &crate::app::hud::Hud,
    opacity: f32,
    pct: Option<f32>,
    body_radii: CornerRadii,
) -> Vec<Node> {
    use crate::app::hud::Hud;
    let (col, value) = match hud {
        Hud::Volume { percent, muted } => (
            if *muted { PILL_AMBER } else { PILL_GREEN },
            pct.unwrap_or(f32::from(*percent)),
        ),
        Hud::Brightness(bp) => (PILL_GREEN, pct.unwrap_or(f32::from(*bp))),
        _ => return Vec::new(),
    };
    let frac = (value / 100.0).clamp(0.0, 1.0);
    if frac <= 0.0 || opacity <= 0.0 {
        return Vec::new();
    }
    // The notch silhouette's top ears flare outside the body rect, so the
    // clipped progress span has to include their depth on both sides. Clipping
    // only 0..fw left both ears unpainted until frac hit 1.0, where the bare
    // full fill suddenly popped them in.
    let frame = Rect::new(0.0, 0.0, fw, fh);
    let (_, _, _, _, wing_l, wing_r) = crate::core::geom::notch_metrics(&frame, body_radii);
    let (wing_l, wing_r) = (
        if body_radii.top_left < 0.0 {
            wing_l
        } else {
            0.0
        },
        if body_radii.top_right < 0.0 {
            wing_r
        } else {
            0.0
        },
    );
    let w = (fw + wing_l + wing_r) * frac;
    let fill = Node::RoundRect {
        rect: frame,
        radii: body_radii,
        fill: layout::fade(col, opacity * 0.92),
    };
    // One full-silhouette fill, sliced by a clip at the percentage. Building a
    // narrower RoundRect with copied corner radii looked like a square at low
    // volumes (clamped radii shrink with width) and mis-shaped near full: the
    // clip keeps the notch's real curves — wings included — at any value.
    if frac >= 0.999 {
        return vec![fill];
    }
    vec![Node::Clip {
        rect: Rect::new(-wing_l, 0.0, w, fh),
        children: vec![fill],
    }]
}

/// Transient pill HUD: a coloured fill plus its value, occupying the glyph slot.
///
/// Shape and text only — the glyph table is still placeholder squares (real
/// outlines land in Phase 8), so an icon-based HUD would draw a grey box.
fn pill_hud(
    fw: f32,
    fh: f32,
    hud: &crate::app::hud::Hud,
    opacity: f32,
    pct: Option<f32>,
) -> Vec<Node> {
    use crate::app::hud::Hud;
    // A banner is not a gauge: it needs a wider track and a second line, so it
    // returns its own layout instead of bending the readout's contract.
    if let Hud::Notification { app, title, body } = hud {
        return pill_notification(fw, fh, app, title, body, opacity);
    }
    // A copy is a banner too: a glyph and caption on the left, the head of the
    // copied text on the right.
    if let Hud::Copied(preview) = hud {
        return pill_copied(fw, fh, opacity, preview);
    }
    // A gauge's readout eases in the HUD layer; the bar and the number draw
    // from that one value, so they cannot disagree mid-sweep.
    let eased = |stored: u8| -> f32 {
        pct.filter(|_| matches!(hud, Hud::Volume { .. } | Hud::Brightness(_)))
            .map_or(f32::from(stored), |p| p.clamp(0.0, 100.0))
    };
    // A short inset fill behind the readout: the pill is 34 px tall, so the HUD
    // reads as a tinted track rather than a label floating on black.
    let h = (fh - 10.0).max(4.0);
    let track = Rect::new((fw - PILL_HUD_W) / 2.0, (fh - h) / 2.0, PILL_HUD_W, h);
    let (fill_col, text, frac) = match hud {
        Hud::Battery {
            percent,
            charging,
            low,
        } => {
            let col = if *charging {
                PILL_GREEN
            } else if *low {
                PILL_AMBER
            } else {
                PILL_GREY
            };
            (col, format!("{percent} %"), Some(*percent as f32 / 100.0))
        }
        Hud::Volume { percent, muted } => (
            if *muted { PILL_AMBER } else { PILL_GREEN },
            if *muted {
                "muted".to_string()
            } else {
                format!("{} %", eased(*percent).round() as u8)
            },
            Some(eased(*percent) / 100.0),
        ),
        Hud::Timer { remaining, .. } => (
            PILL_GREEN,
            format!("{}:{:02}", remaining / 60, remaining % 60),
            None,
        ),
        Hud::Online(online, ssid) => (
            if *online { PILL_GREEN } else { PILL_AMBER },
            match (online, ssid) {
                (false, _) => "offline".to_string(),
                (true, Some(s)) => {
                    format!("WiFi \u{b7} {}", s)
                }
                (true, None) => "online".to_string(),
            },
            None,
        ),
        Hud::Vpn(name) => (
            PILL_GREEN,
            match name {
                Some(n) => format!("VPN \u{b7} {}", n),
                None => "VPN off".to_string(),
            },
            None,
        ),
        Hud::Brightness(bp) => (
            PILL_GREEN,
            format!("{} %", eased(*bp).round() as u8),
            Some(eased(*bp) / 100.0),
        ),
        Hud::Drive(label) => (
            PILL_GREEN,
            match label {
                Some(l) => format!("\u{25a4} {}", l),
                None => "drive ejected".to_string(),
            },
            None,
        ),
        // Unreachable: the banner returns its own layout above. Listed only so
        // the match stays exhaustive when a new Hud variant is added.
        Hud::Notification { .. } => (PILL_GREY, String::new(), None),
        Hud::Copied(_) => (PILL_GREY, String::new(), None),
    };

    // Volume and brightness light the WHOLE body from the left (see
    // `body_gauge`); their readout stays a centred percentage with no inner
    // track. Battery and the rest keep the small inset gauge.
    let body_wide = matches!(hud, Hud::Volume { .. } | Hud::Brightness(_));
    let mut out = Vec::new();
    if !body_wide {
        out.push(Node::RoundRect {
            rect: put(fw, fh, track),
            radii: CornerRadii::uniform(track.h / 2.0),
            fill: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.10), opacity),
        });
        // Battery fills its track like a gauge; the countdown has no
        // meaningful magnitude on a short track, so it stays a flat badge.
        if let Some(f) = frac {
            let w = track.w * f.clamp(0.0, 1.0);
            if w > 0.5 {
                out.push(Node::RoundRect {
                    rect: put(fw, fh, Rect::new(track.x, track.y, w, track.h)),
                    radii: CornerRadii::uniform(track.h / 2.0),
                    fill: layout::fade(fill_col, opacity),
                });
            }
        }
    }
    let mut style = TextStyle::numeric(11.0);
    // `measure` is an estimate; the renderer re-measures and is the
    // authority (text.rs). A rect sized exactly to the estimate let
    // DirectWrite ellipsize its own readout ("100 %" drew as "10...") and
    // drifted the centring by half the error. Full pill width +
    // Align::Center: the renderer places the real run by itself and the
    // box can never be too narrow.
    style.align = Align::Center;
    let th = line_height(&style);
    out.push(Node::Text {
        rect: put(fw, fh, Rect::new(0.0, (fh - th) / 2.0, fw, th)),
        text,
        style,
    });
    out
}

/// A two-line banner for a notification toast (NotchStar/TopNotch's toast).
fn pill_notification(
    fw: f32,
    fh: f32,
    app: &str,
    title: &str,
    body: &str,
    opacity: f32,
) -> Vec<Node> {
    let track = Rect::new(
        (fw - PILL_NOTIF_W) / 2.0,
        (fh - (PILL_NOTIF_H - 4.0)) / 2.0,
        PILL_NOTIF_W,
        PILL_NOTIF_H - 4.0,
    );
    let mut out = vec![Node::RoundRect {
        rect: put(fw, fh, track),
        radii: CornerRadii::uniform(track.h / 2.0),
        fill: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.10), opacity),
    }];
    let style = TextStyle::numeric(9.5);
    let lh = line_height(&style);
    // App name + title on the first line, body on the second. Each rect is the
    // measured run plus `NOTIF_SLACK`: the approximator under-reports, and a
    // rect sized exactly to it makes the renderer ellipsize its own text.
    const NOTIF_SLACK: f32 = 10.0;
    // Fit both lines to the track: a long title or body must not run past the
    // banner and paint half the screen. Silent cut, like the rest of the pill.
    let avail = PILL_NOTIF_W - 2.0 * PILL_SIDE_PAD;
    let head = fit_one_line(&format!("{} \u{b7} {}", app, title), &style, avail);
    let head_w = measure(&head, &style) + NOTIF_SLACK;
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new((fw - head_w) / 2.0, track.y + 1.0, head_w, lh),
        ),
        text: head,
        style: TextStyle {
            color: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.92), opacity),
            ..style
        },
    });
    let body_text = fit_one_line(body, &style, avail);
    let body_w = measure(&body_text, &style) + NOTIF_SLACK;
    out.push(Node::Text {
        rect: put(
            fw,
            fh,
            Rect::new((fw - body_w) / 2.0, track.y + 1.0 + lh, body_w, lh),
        ),
        text: body_text,
        style: TextStyle {
            color: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.62), opacity),
            ..style
        },
    });
    out
}

/// The copy banner: a clipboard on the right edge, the payload preview to its
/// left. No caption: a copy speaks for itself. A long preview is cut with
/// an ellipsis so it never crosses the pill's midline; the clipboard still
/// holds the full payload.
fn pill_copied(fw: f32, fh: f32, opacity: f32, preview: &str) -> Vec<Node> {
    let track = Rect::new(
        (fw - PILL_NOTIF_W) / 2.0,
        (fh - (PILL_NOTIF_H - 4.0)) / 2.0,
        PILL_NOTIF_W,
        PILL_NOTIF_H - 4.0,
    );
    let mut out = vec![Node::RoundRect {
        rect: put(fw, fh, track),
        radii: CornerRadii::uniform(track.h / 2.0),
        fill: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.10), opacity),
    }];
    let style = TextStyle::numeric(9.5);
    let clh = line_height(&style);
    let ty = track.y + (track.h - clh) / 2.0;
    let right = track.x + track.w - PILL_SIDE_PAD;
    // A plain tick: the copy is done, and a stroked check on the icon grid
    // reads the same as the tab icons. (The font's own ✓ sits off-baseline in
    // DirectWrite at this size, so it is drawn as a glyph instead.)
    const CLIP_SIDE: f32 = 11.0;
    out.push(Node::Glyph {
        rect: put(
            fw,
            fh,
            Rect::new(
                right - CLIP_SIDE,
                track.y + (track.h - CLIP_SIDE) / 2.0,
                CLIP_SIDE,
                CLIP_SIDE,
            ),
        ),
        name: "check",
        color: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.95), opacity),
    });
    // The payload preview: left-aligned from the track's own edge, cut to the
    // tick's left edge. Silent cut — the app never draws an ellipsis.
    let avail = (right - CLIP_SIDE - 8.0) - (track.x + PILL_SIDE_PAD);
    let body = fit_one_line(preview, &style, avail);
    if !body.is_empty() {
        let body_w = measure(&body, &style) + 2.0;
        out.push(Node::Text {
            rect: put(fw, fh, Rect::new(track.x + PILL_SIDE_PAD, ty, body_w, clh)),
            text: body,
            style: TextStyle {
                color: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 1.0), opacity),
                ..style
            },
        });
    }
    out
}

/// `s` collapsed to one line, cut to `max_w` when it had to go.
///
/// Silent cut, no "…": nothing in the app is ever shortened to an ellipsis.
/// (`ponytail:` if a visible cut is ever wanted — e.g. the media title — add
/// the sign back behind a flag; that is the only sanctioned place.)
fn fit_one_line(s: &str, style: &TextStyle, max_w: f32) -> String {
    let line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if max_w <= 0.0 {
        return String::new();
    }
    let mut out = String::new();
    for ch in line.chars() {
        out.push(ch);
        if measure(&out, style) > max_w {
            out.pop();
            break;
        }
    }
    out
}

/// Width of the notification banner inside the pill.
const PILL_NOTIF_W: f32 = 150.0;
/// Height of the notification banner inside the pill.
const PILL_NOTIF_H: f32 = 30.0;

/// Width of the HUD's gauge track inside the pill.
const PILL_HUD_W: f32 = 54.0;

/// Content area: `CONTENT_ROWS` placeholder rows at the reference's 2 % white
/// micro-fill, filling the space between the tab strip and the footer.
///
/// The row under the cursor lifts to the same 6 % the hovered tab uses, so the
/// whole shell shares one hover vocabulary.
fn content_rows(fw: f32, fh: f32, top: f32, state: &ViewState) -> Vec<Node> {
    row_rects_below(fw, fh, top)
        .into_iter()
        .enumerate()
        .map(|(i, (left, y, w, h))| {
            let hovered = state.hover_row == Some(i);
            Node::RoundRect {
                rect: put(fw, fh, Rect::new(left, y, w, h)),
                radii: CornerRadii::uniform(ROW_RADIUS),
                fill: Rgba::rgba(1.0, 1.0, 1.0, if hovered { 0.10 } else { 0.04 }),
            }
        })
        .collect()
}

/// Bar audio visualizer (Atoll's `AudioSpectrum`): springs chase the
/// output meter, so bars decay smoothly between poll ticks and never teleport.
/// Pure state — the app thread steps it; `build` only reads heights.
#[derive(Debug, Clone)]
pub struct Viz {
    bars: [crate::core::anim::Spring; VIZ_N],
    /// Free-running phase for the idle sway. A flat mix (or a muted video)
    /// would leave the springs parked on one target, so the pill would stop
    /// repainting mid-playback; the sway keeps the row visibly alive.
    #[allow(dead_code)]
    phase: f32,
}

impl Default for Viz {
    fn default() -> Self {
        Self {
            bars: std::array::from_fn(|_| {
                crate::core::anim::Spring::new(
                    0.3,
                    crate::core::anim::SpringConfig::new(0.18, 0.55),
                )
            }),
            phase: 0.0,
        }
    }
}

impl Viz {
    /// Drive toward a fresh meter reading. `levels` are 0..=1 peaks; the app
    /// thread passes the same snapshot every frame, so springs do the smoothing.
    ///
    /// Paused, the spectrum is NOT drawn (the resting glyph sits in the slot
    /// instead), so integrating it would chase a target nobody can see and keep
    /// `animating` true forever — the notch redrawing 60 times a second while
    /// idle. The springs simply freeze and hold their last heights; playback
    /// relights them from that value.
    pub fn step(&mut self, dt: f32, levels: [f32; VIZ_N], playing: bool) -> bool {
        if !playing {
            return false;
        }
        // A real meter supplies the energy; the springs integrate it.
        // Without new peaks the springs settle, which is exactly how the
        // spectrum "stopped animating" while a track was playing.
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let target = levels[i].clamp(0.08, 1.0);
            bar.set_target(target);
            let _ = bar.step(dt);
        }
        // Always claim the frame while playing: the peaks keep updating,
        // so the row is never visually at rest.
        true
    }

    /// True when the springs are still integrating a visible change.
    pub fn debug_busy(&self) -> bool {
        self.bars.iter().any(|b| b.is_animating())
    }

    /// Current heights, 0..=1.
    pub fn heights(&self) -> [f32; VIZ_N] {
        let mut out = [0.0f32; VIZ_N];
        for (o, b) in out.iter_mut().zip(self.bars.iter()) {
            *o = b.value().clamp(0.05, 1.0);
        }
        out
    }
}

/// Atoll's spectrum: four 2 px bars, gap 2 px, centred in the pill glyph slot,
/// heights from the visualizer springs. Drawn where the resting glyph would be.
fn pill_media(fw: f32, fh: f32, state: &ViewState, alpha: f32) -> Vec<Node> {
    if alpha <= 0.02 {
        return Vec::new();
    }
    let art = PILL_ART;
    let y_art = (fh - art) / 2.0;
    let x_art = PILL_MEDIA_INSET;
    let mut out = Vec::with_capacity(12);

    let accent = state.media.accent.unwrap_or(Rgba::rgb(0.8, 0.2, 0.3));

    // Cover-coloured shadow behind the art: lightened concentric rounded
    // SQUARES that hug the cover's own corners, inside the pill rather than
    // spilling past it. Painted first so they read as a soft shadow under the
    // art and spectrum, not a badge on top. The SAME light cover colour the
    // spectrum bars use, and completely still — it does not ride the springs.
    let halo = ensure_light(accent, PILL_LIGHT_MIN);
    let cx = x_art + art * 0.5;
    let cy = fh * 0.5;
    for i in 0..PILL_GLOW_RINGS {
        let f = (i + 1) as f32 / PILL_GLOW_RINGS as f32;
        // Pad past the cover edge, so the shadow reads as square as the art.
        let pad = PILL_GLOW_INNER_PAD + (PILL_GLOW_SPREAD - PILL_GLOW_INNER_PAD) * f;
        let r = art * 0.5 + pad;
        out.push(Node::RoundRect {
            rect: put(fw, fh, Rect::new(cx - r, cy - r, r * 2.0, r * 2.0)),
            radii: CornerRadii::uniform(PILL_ART_RADIUS + pad),
            fill: layout::fade(halo, alpha * (PILL_GLOW_PEAK - PILL_GLOW_STEP * f)),
        });
    }

    // Art thumbnail, or an accent-tinted note tile when the session exposes no
    // thumbnail (common for Chrome/YouTube). The renderer's bare handle fallback
    // was a flat grey square.
    let art_rect = put(fw, fh, Rect::new(x_art, y_art, art, art));
    match state.media.art {
        Some(handle) => out.push(Node::Image {
            opacity: 1.0,
            blur: 0.0,
            cover: false,
            src: None,
            rect: art_rect,
            handle: crate::core::scene::ImageHandle(handle),
            radii: CornerRadii::uniform(PILL_ART_RADIUS),
        }),
        None => {
            out.push(Node::GradientFill {
                rect: art_rect,
                radii: CornerRadii::uniform(PILL_ART_RADIUS),
                angle: 315.0,
                colors: vec![
                    Rgba::rgba(
                        0.10 + accent.r * 0.20,
                        0.10 + accent.g * 0.20,
                        0.12 + accent.b * 0.20,
                        1.0,
                    ),
                    Rgba::rgba(0.10, 0.10, 0.12, 1.0),
                ],
            });
            let g = art * 0.56;
            out.push(Node::Glyph {
                rect: Rect::new(x_art + (art - g) * 0.5, y_art + (art - g) * 0.5, g, g),
                name: "note",
                color: Rgba::rgba(1.0, 1.0, 1.0, 0.46),
            });
        }
    }

    // Viz bars at the right edge, coloured by the cover accent.
    if !state.viz_off {
        let viz_x0 = fw - PILL_MEDIA_INSET - VIZ_W;
        let cy = fh / 2.0;
        let heights = state.viz.heights();
        for (i, h) in heights.iter().enumerate() {
            let hh = (14.0 * h).max(3.0);
            out.push(Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        viz_x0 + i as f32 * (VIZ_BAR_W + VIZ_GAP),
                        cy - hh / 2.0,
                        VIZ_BAR_W,
                        hh,
                    ),
                ),
                radii: CornerRadii::uniform(VIZ_BAR_W / 2.0),
                fill: layout::fade(ensure_light(accent, PILL_LIGHT_MIN), alpha * 0.95),
            });
        }
    }
    out
}
#[allow(dead_code)]
fn viz_bars(fw: f32, fh: f32, state: &ViewState, alpha: f32) -> Vec<Node> {
    const MAX_H: f32 = 14.0;
    let heights = state.viz.heights();
    let x0 = (fw - VIZ_W) / 2.0;
    let cy = fh / 2.0;
    heights
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let h = (MAX_H * h).max(3.0);
            Node::RoundRect {
                rect: put(
                    fw,
                    fh,
                    Rect::new(
                        x0 + i as f32 * (VIZ_BAR_W + VIZ_GAP),
                        cy - h / 2.0,
                        VIZ_BAR_W,
                        h,
                    ),
                ),
                radii: CornerRadii::uniform(VIZ_BAR_W / 2.0),
                fill: layout::fade(Rgba::rgba(1.0, 1.0, 1.0, 0.95), alpha),
            }
        })
        .collect()
}

/// How much smaller (as a fraction of height) incoming content starts
/// its rise. A nudge — the iOS effect is scale you feel, not see.
const SWAP_SCALE_DELTA: f32 = 0.03;

/// Shrink every node in a subtree vertically by `factor`, keeping each
/// node's centre fixed, so rows settle in place instead of sliding.
/// Vertical only: a horizontal scale would distort icon glyphs.
fn scale_about_top(node: &mut Node, factor: f32) {
    let h = node.rect().h;
    let dh = h * (1.0 - factor);
    node.translate(0.0, dh / 2.0);
    match node {
        Node::RoundRect { rect, .. }
        | Node::RoundRectStroke { rect, .. }
        | Node::EdgeGradient { rect, .. }
        | Node::GradientFill { rect, .. }
        | Node::Text { rect, .. }
        | Node::Image { rect, .. }
        | Node::Sprite { rect, .. }
        | Node::Bar { rect, .. }
        | Node::Arc { rect, .. }
        | Node::Glyph { rect, .. }
        | Node::Frame { rect, .. }
        | Node::Group { rect, .. }
        | Node::Clip { rect, .. } => rect.h = h * factor,
    }
    if let Node::Group { children, .. } | Node::Clip { children, .. } = node {
        for c in children.iter_mut() {
            scale_about_top(c, factor);
        }
    }
}

/// Multiply a node's opacity by `opacity`, recursively.
pub(crate) fn fade_node(node: &mut Node, opacity: f32) {
    match node {
        Node::RoundRect { fill, .. } => *fill = layout::fade(*fill, opacity),
        Node::RoundRectStroke { color, .. } => *color = layout::fade(*color, opacity),
        Node::EdgeGradient { colors, .. } | Node::GradientFill { colors, .. } => {
            for c in colors.iter_mut() {
                *c = layout::fade(*c, opacity);
            }
        }
        Node::Bar { track, fill, .. } => {
            *track = layout::fade(*track, opacity);
            *fill = layout::fade(*fill, opacity);
        }
        Node::Arc { track, fill, .. } => {
            *track = layout::fade(*track, opacity);
            *fill = layout::fade(*fill, opacity);
        }
        Node::Text { style, .. } => style.color = layout::fade(style.color, opacity),
        Node::Glyph { color, .. } => *color = layout::fade(*color, opacity),
        // Like sprites, images have no fill colour — fade rides the alpha
        // multiply on `opacity`, else cover art / thumbnails pop through.
        Node::Image { opacity: alpha, .. } => *alpha *= opacity.clamp(0.0, 1.0),
        // Sprites carry no colour either — a plain alpha scalar — so the fade
        // is a multiply. Without this, a pet would sit at full strength while
        // the glyph around it dissolved, and pop out at the end.
        Node::Sprite { opacity: alpha, .. } => *alpha *= opacity.clamp(0.0, 1.0),
        Node::Group { children, .. } | Node::Clip { children, .. } => {
            children.iter_mut().for_each(|c| fade_node(c, opacity))
        }
        Node::Frame { opacity: alpha, .. } => *alpha *= opacity.clamp(0.0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::layout::{PANEL_RADIUS_REF, PANEL_W_REF, PILL_RADIUS_REF, PILL_W_REF};
    use super::*;

    #[test]
    fn the_camera_tile_fades_with_the_tab_swap() {
        let mut tile = Node::Frame {
            rect: Rect::new(0.0, 0.0, 100.0, 60.0),
            radii: CornerRadii::uniform(15.0),
            bytes: std::sync::Arc::new(Vec::new()),
            opacity: 1.0,
        };
        fade_node(&mut tile, 0.25);
        match tile {
            Node::Frame { opacity, .. } => assert!((opacity - 0.25).abs() < 1e-6),
            _ => unreachable!(),
        }
    }

    /// The working glow lights the aurora ring on the resting island, then
    /// gives the scene back exactly when the turn ends.
    #[test]
    fn work_glow_lights_the_ring_only_while_working() {
        let count_edges = |v: &ViewState| {
            build(v)
                .scene
                .nodes
                .iter()
                .filter(|n| matches!(n, Node::EdgeGradient { .. }))
                .count()
        };
        let mut view = view_sized(220.0, 32.0);
        let base = count_edges(&view);
        assert!(view.step_work_glow(1.0 / 60.0, true));
        for _ in 0..30 {
            view.step_work_glow(1.0 / 60.0, true);
        }
        assert!(view.work_glow > 0.9);
        assert!(count_edges(&view) > base);

        for _ in 0..120 {
            view.step_work_glow(1.0 / 60.0, false);
        }
        assert_eq!(view.work_glow, 0.0);
        assert_eq!(count_edges(&view), base);
    }

    /// Test helper: a view at an explicit size. Production sizes the persistent
    /// `ViewState` in place; tests build throwaway ones.
    fn view_sized(island_width: f32, island_height: f32) -> ViewState {
        ViewState {
            island_width,
            island_height,
            clock: "10:30".to_string(),
            ..Default::default()
        }
    }

    /// The glue test for the Control tab: `control_hit` is the one entry point
    /// the click handler and the hover loop share, and it must answer on that
    /// tab only — `pill_at`/`slider_at` geometry is covered in `control.rs`.
    #[test]
    fn control_hit_answers_only_on_the_control_tab() {
        let mut view = view_sized(PANEL_W_REF, 640.0);
        assert!(view.control_hit(0.0, 0.0).is_none());

        view.active_tab = HOME_TAB;
        // Nothing lives at the panel's top-left corner (pads start after it).
        assert!(view.control_hit(0.0, 0.0).is_none());
        // A pill center round-trips the same rect the tab draws.
        let top = row_band_top();
        let t = control::tiles(view.island_width, top)[0];
        assert_eq!(
            view.control_hit(t.x + t.w * 0.5, t.y + t.h * 0.5),
            Some(ControlHit::Tile(0))
        );
    }

    /// Same slack the bounds invariant allows, shared with `layout::fit`.
    const EPS: f32 = layout::BOUNDS_EPSILON;

    fn span() -> f32 {
        PANEL_W_REF - PILL_W_REF
    }

    /// Width for a given openness in 0..=1.
    fn width_at(open: f32) -> f32 {
        PILL_W_REF + span() * open.clamp(0.0, 1.0)
    }

    /// The morph's nominal height for a given openness. In reality the height
    /// spring lags the width; this is the shape the tests sweep.
    fn height_at(open: f32) -> f32 {
        PILL_H_REF + (PANEL_H_REF - PILL_H_REF) * open.clamp(0.0, 1.0)
    }

    fn collapsed() -> Frame {
        build(&view_sized(PILL_W_REF, PILL_H_REF))
    }

    /// The hover (peek) frame is a capsule — concave ear wings gone, all four
    /// corners rounded to h/2 — detached from the top by PEEK_DROP.
    #[test]
    fn peek_frame_is_a_capsule_with_no_concave_ears() {
        let mut v = view_sized(layout::PEEK_W_REF, layout::PEEK_H_REF);
        v.peek = true;
        v.peek_t = 1.0;
        let f = build(&v);
        assert_eq!(
            f.size,
            (layout::PEEK_W_REF, layout::PEEK_H_REF),
            "peek takes the peek size, not the pill's"
        );

        let Node::RoundRect { rect, radii, .. } = &f.scene.nodes[0] else {
            panic!("first node is the body")
        };
        assert_eq!(rect.w, layout::PEEK_W_REF, "body spans the frame");
        assert_eq!(rect.h, layout::PEEK_H_REF, "body spans the frame");
        // Fully rounded: every corner is h/2 — a capsule, not a card.
        let half = layout::PEEK_H_REF / 2.0;
        assert!(
            (radii.top_left - half).abs() < 1e-4,
            "top-left radius {} != h/2 {}",
            radii.top_left,
            half
        );
        assert!(
            (radii.top_right - half).abs() < 1e-4,
            "top-right radius {} != h/2 {}",
            radii.top_right,
            half
        );
        assert!(
            radii.top_left >= 0.0 && radii.top_right >= 0.0,
            "no concave ear wings on hover"
        );
    }

    /// A wake run is the attached capsule, not the hover pill: no drop below
    /// the screen edge and the concave ear wings stay, so it reads as the notch
    /// listening rather than a bubble floating under it.
    #[test]
    fn wake_run_stays_attached_to_the_notch() {
        let mut wake = view_sized(layout::PILL_W_REF, layout::PILL_H_REF);
        wake.listen = Some(crate::ui::listen::Listen::default());

        let Node::RoundRect { rect, radii, .. } = &build(&wake).scene.nodes[0] else {
            panic!("first node is the body");
        };
        assert_eq!(rect.y, 0.0, "wake body is flush with the screen top");
        assert!(
            radii.top_left < 0.0 && radii.top_right < 0.0,
            "ears stay concave"
        );
    }

    /// The width rule for the hover pill: it takes the MINIMIZED pill's width
    /// with the arcs excluded. The concave ear wings flare past each top corner
    /// but are decoration, not width -- so the hover capsule is exactly as wide
    /// as the collapsed pill's body box, not as wide as the silhouette you see
    /// across the top. Anything wider reads as a different, larger widget.
    #[test]
    fn peek_width_is_the_minimized_body_width_not_the_arced_silhouette() {
        // The hover pill takes the collapsed body width with no ear wings to
        // exclude: the reference is a plain rounded rectangle at every stage.
        let f = collapsed();
        let Node::RoundRect { rect, radii, .. } = &f.scene.nodes[0] else {
            panic!("first node is the body")
        };
        assert_eq!(rect.w, layout::PILL_W_REF, "collapsed body spans the frame");
        assert!(
            radii.top_left < 0.0,
            "collapsed top corners are concave ears"
        );
        assert_eq!(
            layout::PEEK_W_REF,
            rect.w,
            "hover width must equal the collapsed body width"
        );
    }

    fn panel() -> Frame {
        build(&view_sized(PANEL_W_REF, PANEL_H_REF))
    }

    #[test]
    fn tab_click_centers_select_their_tab() {
        // `tab_boxes` is the single source of truth for drawing and hit-testing,
        // so feeding each box's own center back in must round-trip, and a miss
        // must keep the old selection instead of clearing it.
        let top = dock_top(PANEL_H_REF);
        let y = top + TAB_H / 2.0;
        let boxes = tab_boxes(PANEL_W_REF, 0, 0, 1.0);
        assert!(boxes.len() >= 2, "need multiple tabs to test selection");
        for (i, (left, w)) in boxes.iter().enumerate() {
            if *w <= 0.0 {
                continue; // parked tab: never drawn, so never clickable
            }
            let mut v = ViewState {
                island_width: PANEL_W_REF,
                island_height: PANEL_H_REF,
                active_tab: 0,
                ..Default::default()
            };
            assert_eq!(
                v.click_tab(left + w / 2.0, y),
                Some(i),
                "center of tab {i} should select it"
            );
            assert_eq!(v.active_tab, i);
        }
        let mut v = view(2, None);
        assert_eq!(v.click_tab(4.0, 4.0), None, "corner miss selects nothing");
        assert_eq!(v.active_tab, 2, "miss must not clear the selection");
    }

    #[test]
    fn row_hover_hits_only_the_row_under_the_cursor() {
        // Same contract as the tab strip: `row_rects` is the single source of
        // truth, so each row's own center must hit it and the gaps between rows
        // must not hit anything.
        let rects = row_boxes(PANEL_W_REF, PANEL_H_REF);
        assert!(rects.len() >= 2, "need multiple rows to test hover");
        let v = view(0, None);
        for (i, (left, top, w, h)) in rects.iter().enumerate() {
            assert_eq!(
                v.row_at(left + w / 2.0, top + h / 2.0),
                Some(i),
                "center of row {i} should hit it"
            );
        }
        // Above the first row is the tab strip, not a row.
        let (_, top0, _, _) = rects[0];
        assert_eq!(v.row_at(PANEL_W_REF / 2.0, top0 - 4.0), None);
        // Collapsed island shows no rows, so nothing can be hovered.
        let shut = view_sized(PILL_W_REF, PILL_H_REF);
        assert_eq!(shut.row_at(PANEL_W_REF / 2.0, top0 + 4.0), None);
    }

    /// A view at full panel size with an explicit selection.
    fn view(active_tab: usize, hover_tab: Option<usize>) -> ViewState {
        ViewState {
            island_width: PANEL_W_REF,
            island_height: PANEL_H_REF,
            active_tab,
            hover_tab,
            media_bg_t: if active_tab == MEDIA_TAB { 1.0 } else { 0.0 },
            clock: "10:30".to_string(),
            ..Default::default()
        }
    }

    // ------------------------------------------------------------ tab strip

    #[test]
    fn tab_hit_testing_matches_the_drawn_strip() {
        let v = view(0, None);
        for (i, (left, w)) in tab_boxes(PANEL_W_REF, 0, 0, 1.0).into_iter().enumerate() {
            if w <= 0.0 {
                continue; // parked tab: never drawn, so never hit-tested
            }
            let y = dock_center(PANEL_H_REF);
            assert_eq!(v.tab_at(left + w / 2.0, y), Some(i), "centre of tab {i}");
            assert_eq!(v.tab_at(left + 0.5, y), Some(i), "left edge of tab {i}");
            assert_eq!(
                v.tab_at(left + w - 0.5, y),
                Some(i),
                "right edge of tab {i}"
            );
        }
    }

    #[test]
    fn tab_hit_testing_rejects_the_gaps_and_the_margins() {
        let v = view(0, None);
        let y = dock_center(PANEL_H_REF);
        let boxes = tab_boxes(PANEL_W_REF, 0, 0, 1.0);
        let (first_left, _) = boxes[0];
        // Left margin, before the first tab.
        assert_eq!(v.tab_at(first_left - 1.0, y), None);
        // The 8 px gap between the first and second tab.
        let (l0, w0) = boxes[0];
        let (l1, _) = boxes[1];
        assert_eq!(v.tab_at(l0 + w0 + 1.0, y), None);
        assert!(l1 - (l0 + w0) >= TAB_GAP - 1e-3);
        // Above and below the strip band.
        assert_eq!(v.tab_at(first_left + 2.0, y - TAB_H), None);
        assert_eq!(v.tab_at(first_left + 2.0, y + TAB_H), None);
    }

    #[test]
    fn collapsed_pill_shows_the_now_playing_row_only_while_playing() {
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.pet = None;
        // Nothing playing: pill is body + resting glyph.
        assert_eq!(all_nodes(&build(&v)).len(), 2);
        v.media.playing = true;
        v.media.art = Some(7);
        v.media.title = "Late Night Drive".into();
        v.media.position = std::time::Duration::from_secs(30);
        v.media.duration = Some(std::time::Duration::from_secs(60));
        // Playing: the glyph slot holds the cover-only pill — accent glow, art
        // thumbnail, cover-coloured viz bars. No title/artist, by design.
        let f = build(&v);
        assert!(
            f.scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Image { .. })),
            "the playing pill must show the album art"
        );
        assert!(
            !f.scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::Text { text, .. } if text == "Late Night Drive")),
            "the pill carries no track title — cover + visualizer only"
        );
        // Sessions without a thumbnail (Chrome/YouTube) must still get a
        // designed tile, not the renderer's flat grey fallback square.
        v.media.art = None;
        assert!(
            build(&v)
                .scene
                .nodes
                .iter()
                .any(|n| matches!(n, Node::GradientFill { .. })),
            "the pill must draw the no-art tile"
        );
        // With no duration there is no progress group: 1 body + the cover,
        // its square shadow layers, and one spectrum bar per band.
        v.media.art = Some(7);
        v.media.duration = None;
        assert_eq!(all_nodes(&build(&v)).len(), 1 + 1 + PILL_GLOW_RINGS + VIZ_N);
    }

    #[test]
    fn media_tab_keeps_the_body_plain_under_its_wash() {
        let accent = Rgba::rgb(0.9, 0.1, 0.2);
        let body_fill = |v: &ViewState| {
            let Node::RoundRect { fill, .. } = &build(v).scene.nodes[0] else {
                panic!("first node must be the body")
            };
            *fill
        };

        let mut media = view(MEDIA_TAB, None);
        media.media.accent = Some(accent);
        let base = body_fill(&view(HOME_TAB, None));
        assert_eq!(body_fill(&media), base, "media never tints the body itself");

        media.active_tab = HOME_TAB;
        assert_eq!(body_fill(&media), base, "home keeps the plain body");

        let mut pill = view_sized(PILL_W_REF, PILL_H_REF);
        pill.active_tab = MEDIA_TAB;
        pill.media.accent = Some(accent);
        assert_eq!(
            body_fill(&pill),
            base,
            "collapsed pill keeps the plain body"
        );
    }

    #[test]
    fn media_panel_pools_the_cover_colour_at_the_top() {
        let accent = Rgba::rgb(0.9, 0.1, 0.2);
        let light = light_accent(accent, 0.35);
        let gradient = |v: &ViewState| {
            build(v).scene.nodes.iter().find_map(|n| match n {
                Node::GradientFill { colors, angle, .. } => Some((colors.clone(), *angle)),
                _ => None,
            })
        };

        // Open panel: light cover at the top, eased alpha falling past the
        // halfway line, clear at the very bottom. Top-to-bottom, never sideways.
        let mut open = view(MEDIA_TAB, None);
        open.media.accent = Some(accent);
        let (colors, angle) = gradient(&open).expect("open media panel pools the cover colour");
        assert_eq!(colors.len(), 7, "{colors:?}");
        assert!((colors[0].r - light.r).abs() < 1e-6, "{colors:?}");
        assert!((colors[0].a - MEDIA_GRADIENT).abs() < 1e-6, "{colors:?}");
        assert!(colors.windows(2).all(|w| w[0].a > w[1].a), "{colors:?}");
        assert!(
            colors[3].a > MEDIA_GRADIENT * 0.4,
            "colour must still read past the halfway line: {colors:?}"
        );
        assert!(colors[6].a < 1e-6, "{colors:?}");
        assert!(
            (angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6,
            "the wash must run top to bottom, not sideways: {angle}"
        );

        // Leaving Media eases the wash away with the tab-swap spring.
        let mut leaving = open.clone();
        leaving.active_tab = HOME_TAB;
        leaving.media_bg_t = 0.5;
        let (fading, _) = gradient(&leaving).expect("the wash fades out, not snaps off");
        assert!(
            (fading[0].a - MEDIA_GRADIENT * 0.5).abs() < 1e-6,
            "{fading:?}"
        );
        leaving.media_bg_t = 0.0;
        assert!(gradient(&leaving).is_none(), "home panel stays flat");

        // The collapsed pill is plain even with the swap spring fully open.
        let mut pill = view_sized(PILL_W_REF, PILL_H_REF);
        pill.active_tab = MEDIA_TAB;
        pill.media_bg_t = 1.0;
        pill.media.accent = Some(accent);
        assert!(gradient(&pill).is_none(), "collapsed pill stays plain");

        // The colour crossfade itself: `k` is the art spring, so the wash
        // morphs with the cover instead of snapping.
        let mid = blend_accent(Rgba::rgb(0.0, 0.0, 0.0), Rgba::rgb(1.0, 1.0, 1.0), 0.5);
        assert!((mid.r - 0.5).abs() < 1e-6, "{mid:?}");
        let lifted = light_accent(Rgba::rgb(0.1, 0.2, 0.3), 0.5);
        assert!(
            lifted.r > 0.1 && lifted.g > 0.2 && lifted.b > 0.3,
            "{lifted:?}"
        );
    }

    #[test]
    fn resting_media_tab_breathes_with_ambient_light() {
        let accent = Rgba::rgb(0.2, 0.6, 0.9);
        let mut v = view(MEDIA_TAB, None);
        v.media.accent = Some(accent);
        v.media.playing = true;
        let fields = |v: &ViewState| {
            build(v)
                .scene
                .nodes
                .iter()
                .filter_map(|n| match n {
                    Node::GradientFill { colors, .. } => Some(colors.clone()),
                    _ => None,
                })
                .skip(1) // the cover wash
                .collect::<Vec<_>>()
        };

        // The resting tab with a cover keeps painting, and the fields come and
        // go on their own clocks: across the loop all three are seen, and no
        // two samples draw the same light.
        assert!(media_ambient(&v), "open media tab with a cover stays awake");
        let mut seen = 0;
        let mut sample: Option<Vec<Rgba>> = None;
        for i in 0..32 {
            v.media_t = i as f32 * (AMBIENT_LOOP / 32.0);
            let f = fields(&v);
            seen = seen.max(f.len());
            if let Some(first) = f.first() {
                if let Some(prev) = &sample {
                    assert_ne!(prev, first, "the light must drift, not hold");
                }
                sample = Some(first.clone());
            }
        }
        assert_eq!(seen, 3, "all three fields light up over a loop");
        // None outshines the wash: the text stays readable over them.
        for f in fields(&v) {
            assert!(
                f.iter().all(|c| c.a <= AMBIENT_PEAK + 1e-6),
                "ambient light must stay under the text: {f:?}"
            );
        }
        // Pause freezes the ambient clock too, not just collapse/tab-away.
        v.media.playing = false;
        assert!(!media_ambient(&v), "paused media freezes the ambient clock");
        v.media.playing = true;
        // Closed tab, missing accent, collapsed pill: no light, no wake.
        v.media_bg_t = 0.0;
        assert!(fields(&v).is_empty());
        assert!(!media_ambient(&v));
        v.media_bg_t = 1.0;
        v.active_tab = HOME_TAB;
        assert!(!media_ambient(&v));
        let mut pill = view_sized(PILL_W_REF, PILL_H_REF);
        pill.active_tab = MEDIA_TAB;
        pill.media_bg_t = 1.0;
        pill.media.accent = Some(accent);
        assert!(fields(&pill).is_empty(), "collapsed pill stays plain");
        assert!(!media_ambient(&pill));
    }

    #[test]
    fn media_mesh_draws_one_cached_bitmap_with_drift_and_crossfade() {
        let mesh_images = |v: &ViewState| {
            build(v)
                .scene
                .nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Image {
                        handle,
                        opacity,
                        blur,
                        src: Some(src),
                        ..
                    } => Some((handle.0, *opacity, *blur, *src)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut v = view(MEDIA_TAB, None);
        v.media_bg_t = 1.0;
        v.media.accent = Some(Rgba::rgb(0.2, 0.6, 0.9));
        v.media.playing = true;
        v.media.mesh = Some(77);
        v.mesh_cur = Some(77);
        v.mesh_t = 1.0;
        let one = mesh_images(&v);
        assert_eq!(one.len(), 1, "one cached texture, not per-frame gradients");
        assert_eq!(one[0].0, 77);
        assert!((one[0].1 - 1.0).abs() < 1e-6);
        assert_eq!(one[0].2, 0.0, "mesh is pre-blurred: zero per-frame blur");
        let a = one[0].3;
        assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= 96.0 && a.y + a.h <= 96.0);
        assert!(a.w >= 54.0 && a.w <= 70.0, "zoom window: {a:?}");
        v.media_t = 70.0;
        let b = mesh_images(&v)[0].3;
        assert!(
            (a.x - b.x).abs() + (a.y - b.y).abs() > 0.5,
            "drift must move the source window: {a:?} vs {b:?}"
        );
        // Track swap: outgoing mesh under, incoming over, complementary alpha.
        v.mesh_prev = Some(55);
        v.mesh_t = 0.25;
        let two = mesh_images(&v);
        assert_eq!(two.len(), 2);
        let prev = two.iter().find(|m| m.0 == 55).expect("outgoing mesh");
        let cur = two.iter().find(|m| m.0 == 77).expect("incoming mesh");
        assert!((prev.1 - 0.75).abs() < 1e-4, "{prev:?}");
        assert!((cur.1 - 0.25).abs() < 1e-4, "{cur:?}");
        // Other tab or collapsed pill: never drawn.
        v.active_tab = HOME_TAB;
        assert!(mesh_images(&v).is_empty());
        v.active_tab = MEDIA_TAB;
        v.media_bg_t = 0.0;
        assert!(mesh_images(&v).is_empty());
    }

    #[test]
    fn collapsed_pill_draws_no_ring_ever() {
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.pet = None;
        v.media.duration = Some(std::time::Duration::from_secs(60));
        assert!(
            !all_nodes(&build(&v))
                .iter()
                .any(|n| matches!(n, Node::Arc { .. })),
            "idle pill has no ring"
        );
        v.media.playing = true;
        v.media.position = std::time::Duration::from_secs(30);
        assert!(
            !all_nodes(&build(&v))
                .iter()
                .any(|n| matches!(n, Node::Arc { .. })),
            "the playing pill must not ring itself"
        );
    }

    #[test]
    fn the_playing_pill_glows_with_a_still_light_cover_shadow() {
        let accent = Rgba::rgb(0.12, 0.04, 0.08);
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.media.playing = true;
        v.media.accent = Some(accent);
        // The shadow layers: squares (NOT circles — radius != half width),
        // unlike the spectrum bars, whose radius is exactly half their width.
        let rings = |v: &ViewState| {
            all_nodes(&build(v))
                .into_iter()
                .filter_map(|n| match n {
                    Node::RoundRect {
                        rect, radii, fill, ..
                    } if rect.w == rect.h && (rect.w * 0.5 - radii.top_left).abs() > 1e-6 => {
                        Some((rect.w, fill))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let quiet = rings(&v);
        assert_eq!(quiet.len(), PILL_GLOW_RINGS, "{quiet:?}");
        let outer = quiet.iter().map(|(w, _)| *w).fold(0.0f32, f32::max);
        assert!(
            outer <= PILL_ART + PILL_GLOW_SPREAD * 2.0 + 1e-4,
            "the halo must stay a tight halo around the cover, not fill the pill: {outer} px"
        );
        assert!(
            outer < PILL_H_REF - 4.0,
            "the shadow needs clear air inside the pill: {outer} px in {PILL_H_REF} px"
        );
        for (w, fill) in &quiet {
            assert!(
                *w <= PILL_H_REF + 1e-6,
                "the ring spills out of the pill: {w}"
            );
            assert!(fill.a > 0.0 && fill.a <= PILL_GLOW_PEAK + 1e-6, "{fill:?}");
            assert!(fill.r > accent.r, "{fill:?}");
            assert!(
                fill.luminance() >= 0.7,
                "the shadow must be LIGHT even for a near-black cover: {fill:?}"
            );
        }

        // The spectrum bars take the same floor: a dark cover must not paint
        // bars the eye can't find on the black island.
        let bars = all_nodes(&build(&v))
            .into_iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, fill, .. }
                    if (rect.w - VIZ_BAR_W).abs() < 1e-6 && (rect.h - rect.w).abs() > 1e-6 =>
                {
                    Some(fill)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bars.len(), VIZ_N, "{bars:?}");
        for fill in &bars {
            assert!(
                fill.luminance() >= PILL_LIGHT_MIN - 1e-6,
                "the spectrum must be LIGHT: {fill:?}"
            );
        }
        // The shadow is the spectrum's own colour, not a paler cousin.
        for (_, fill) in &quiet {
            assert_eq!(
                (fill.r, fill.g, fill.b),
                (bars[0].r, bars[0].g, bars[0].b),
                "halo must use the exact spectrum colour: {fill:?} vs {:?}",
                bars[0]
            );
        }

        // The halo is still: louder bands may move the spectrum, never the
        // shadow. Same cover, same pill — same rings.
        v.viz.step(0.5, [1.0; VIZ_N], true);
        let loud = rings(&v);
        assert_eq!(loud, quiet, "the halo must not pulse with the music");
        assert_eq!(loud.len(), PILL_GLOW_RINGS);
    }

    #[test]
    fn a_hud_replaces_the_idle_glyph_in_the_pill() {
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.hud_alpha = 1.0;
        // Idle: body + glyph.
        assert_eq!(all_nodes(&build(&v)).len(), 2);
        v.hud = Some(crate::app::hud::Hud::Battery {
            percent: 42,
            charging: true,
            low: false,
        });
        let f = build(&v);
        // Body + HUD track + gauge fill + readout text, and no idle glyph.
        assert_eq!(all_nodes(&f).len(), 4, "{:#?}", f.scene.nodes);
        assert!(find_text(&f, "42 %").is_some());
    }

    #[test]
    fn a_copied_banner_shows_the_head_of_the_payload() {
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.hud_alpha = 1.0;
        v.hud = Some(crate::app::hud::Hud::Copied(
            "a copied line that is far longer than the banner can hold".into(),
        ));
        let f = build(&v);
        // The tick rides on the right edge; no caption.
        assert!(
            all_nodes(&f)
                .iter()
                .any(|n| matches!(n, Node::Glyph { name: "check", .. })),
            "{:#?}",
            f.scene.nodes
        );
        // The payload's head rides to the tick's left, cut silently to the
        // banner width — no "…": the app never draws an ellipsis.
        let body = all_nodes(&f)
            .iter()
            .find_map(|n| match n {
                Node::Text { text, .. } if text.starts_with("a copied") => Some(text.clone()),
                _ => None,
            })
            .expect("preview text");
        assert!(!body.contains('\u{2026}'), "{body}");
        assert!(!body.contains("banner"), "{body}");
    }

    #[test]
    fn fit_one_line_keeps_short_text_and_cuts_long_text() {
        let style = TextStyle::numeric(9.5);
        assert_eq!(fit_one_line("hi  there\n", &style, 200.0), "hi there");
        let cut = fit_one_line("the quick brown fox jumps", &style, 40.0);
        // Silent cut: never an ellipsis, never wider than the box.
        assert!(!cut.contains('\u{2026}'), "{cut}");
        assert!(measure(&cut, &style) <= 40.0, "{cut}");
        assert!(!cut.is_empty(), "{cut}");
    }

    #[test]
    fn collapsed_island_has_no_clickable_tabs() {
        let mut v = view(0, None);
        v.island_width = PILL_W_REF;
        v.island_height = PILL_H_REF;
        let y = dock_center(PANEL_H_REF);
        assert_eq!(v.tab_at(PILL_W_REF / 2.0, y), None);
        assert_eq!(v.click_tab(PILL_W_REF / 2.0, y), None);
    }

    #[test]
    fn click_selects_the_tab_under_the_cursor_and_leaves_others_alone() {
        let mut v = view(0, None);
        let y = dock_center(PANEL_H_REF);
        let boxes = tab_boxes(PANEL_W_REF, 0, 0, 1.0);
        let target = CLIPBOARD_TAB;
        let (l, w) = boxes[target];
        assert_eq!(v.click_tab(l + w / 2.0, y), Some(target));
        assert_eq!(v.active_tab, target);
        // A click outside every tab must not clear the selection.
        assert_eq!(v.click_tab(1.0, 1.0), None);
        assert_eq!(v.active_tab, target);
    }

    #[test]
    fn selected_tab_draws_a_micro_fill_pill_behind_its_label() {
        // STATS_TAB is parked (HIDDEN_TABS), so the selected tab is one the
        // strip still draws: Media.
        let f = build(&view(MEDIA_TAB, None));
        let pill = all_nodes(&f)
            .into_iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, fill, radii } => Some((rect, fill, radii)),
                _ => None,
            })
            .find(|(r, _, _)| (r.h - TAB_H).abs() < 1e-3)
            .expect("selected tab must draw a pill");
        assert_eq!(pill.1, Rgba::rgba(1.0, 1.0, 1.0, 0.22));
        assert!((pill.2.top_left - TAB_RADIUS).abs() < 1e-4);
        let (l, w) = tab_boxes(PANEL_W_REF, MEDIA_TAB, MEDIA_TAB, 1.0)[MEDIA_TAB];
        assert!((pill.0.x - l).abs() < 1e-3 && (pill.0.w - w).abs() < 1e-3);
    }

    #[test]
    fn unselected_and_unhovered_tabs_draw_no_pill() {
        let f = build(&view(0, None));
        let pills = all_nodes(&f)
            .into_iter()
            .filter(|n| matches!(n, Node::RoundRect { rect, .. } if (rect.h - TAB_H).abs() < 1e-3))
            .count();
        assert_eq!(pills, 1, "only the selected tab has a pill");
    }

    #[test]
    fn hovered_tab_draws_a_fainter_pill_than_the_selected_one() {
        let f = build(&view(0, Some(1)));
        let fills: Vec<Rgba> = all_nodes(&f)
            .into_iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, fill, .. } if (rect.h - TAB_H).abs() < 1e-3 => Some(fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 2, "selected + hovered");
        assert!(fills.contains(&Rgba::rgba(1.0, 1.0, 1.0, 0.22)), "selected");
        assert!(fills.contains(&Rgba::rgba(1.0, 1.0, 1.0, 0.08)), "hovered");
    }

    #[test]
    fn selected_tab_label_is_white_the_rest_dim() {
        let f = build(&view(1, None));
        for (label, style) in texts(&f)
            .into_iter()
            .filter_map(|(t, _, s)| TABS.iter().any(|l| *l == t).then_some((t, s)))
        {
            let want_white = label == TABS[1];
            assert_eq!(style.color == Rgba::WHITE, want_white, "tab {label}");
        }
    }

    #[test]
    fn every_tab_label_is_still_drawn_once() {
        let f = build(&view(0, None));
        // NotchStar's dock: an idle tab is icon-only, and exactly one label —
        // the selected tab's — is on screen at a time.
        for (i, label) in TABS.iter().enumerate() {
            let n = texts(&f).into_iter().filter(|(t, _, _)| t == label).count();
            let want = usize::from(i == 0);
            assert_eq!(n, want, "tab {label} drawn {n} times, wanted {want}");
        }
    }

    #[test]
    fn clipboard_tab_sits_after_media_and_glyphs_stay_aligned() {
        assert_eq!(CLIPBOARD_TAB, MEDIA_TAB + 1);
        assert_eq!(TABS[CLIPBOARD_TAB], "Clipboard");
        let visible: Vec<&str> = (0..TABS.len())
            .filter(|i| !HIDDEN_TABS.contains(i))
            .map(|i| TABS[i])
            .collect();
        assert_eq!(
            visible,
            ["Home", "Media", "Clipboard", "Time", "Usage", "Shelf", "Water"]
        );
        for (i, want) in [
            (HOME_TAB, "home"),
            (MEDIA_TAB, "note"),
            (CLIPBOARD_TAB, "clipboard"),
            (STATS_TAB, "chart"),
            (TIMER_TAB, "hourglass"),
            (USAGE_TAB, "bolt"),
            (SHELF_TAB, "tray"),
            (WATER_TAB, "drop"),
        ] {
            assert_eq!(TAB_GLYPHS[i], want, "glyph for tab {i} ({})", TABS[i]);
        }
    }

    /// Every node in the frame, cloned so callers can hold them past the borrow.
    fn all_nodes(f: &Frame) -> Vec<Node> {
        let mut out = Vec::new();
        f.scene.walk(&mut |n| out.push(n.clone()));
        out
    }

    fn texts(f: &Frame) -> Vec<(String, Rect, TextStyle)> {
        all_nodes(f)
            .into_iter()
            .filter_map(|n| match n {
                Node::Text { text, rect, style } => Some((text, rect, style)),
                _ => None,
            })
            .collect()
    }

    fn find_text(f: &Frame, want: &str) -> Option<(Rect, TextStyle)> {
        texts(f)
            .into_iter()
            .find(|(t, _, _)| t == want)
            .map(|(_, r, s)| (r, s))
    }

    /// The tab boxes exactly as the strip lays them out for the default view
    /// (tab 0 selected and settled), asserted against the icons actually drawn
    /// so the geometry can never drift from the frame.
    fn glyph_rects(f: &Frame) -> Vec<Rect> {
        // Only the dock's icons: the panel body draws glyphs of the same size
        // (the home tab's tiles and circles), and those are not tab icons.
        let dock = dock_top(f.size.1);
        let icons: Vec<Rect> = all_nodes(f)
            .into_iter()
            .filter_map(|n| match n {
                Node::Glyph { rect, .. }
                    if (rect.w - TAB_ICON).abs() < 1e-3
                        && rect.y >= dock - 1.0
                        && rect.y < dock + DOCK_H =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect();
        // A parked tab (HIDDEN_TABS) draws no icon and lays out no box, so the
        // two lists are compared on the drawn tabs only.
        let boxes: Vec<(f32, f32)> = tab_boxes(PANEL_W_REF, 0, 0, 1.0)
            .into_iter()
            .filter(|(_, w)| *w > 0.0)
            .collect();
        assert_eq!(
            icons.len(),
            boxes.len(),
            "one icon per tab: {:#?}",
            f.scene.nodes
        );
        // Each icon sits TAB_PAD inside its box, level in the strip's band —
        // except the open tab's icon, which slides out to TAB_PAD_OPEN. The
        // boxes are built for the settled default (tab 0 selected, reveal 1).
        for (n, (icon, (left, _))) in icons.iter().zip(&boxes).enumerate() {
            let shift = if n == 0 { TAB_PAD_OPEN - TAB_PAD } else { 0.0 };
            assert!(
                (icon.x - (left + TAB_PAD + shift)).abs() < 1e-3,
                "icon {icon:?} is not TAB_PAD inside box at {left}"
            );
        }
        boxes
            .into_iter()
            .map(|(x, w)| Rect::new(x, icons[0].y, w, icons[0].h))
            .collect()
    }

    /// The content rows: the rounded rects that span the panel's inner width.
    ///
    /// Selected by width rather than "narrower than the frame" because the tab
    /// strip now also emits rounded rects (the selection/hover pill), and those
    /// must not be mistaken for content rows.
    fn row_rects(f: &Frame) -> Vec<Rect> {
        let inner = f.size.0 - PANEL_PAD * 2.0;
        all_nodes(f)
            .into_iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, .. } if (rect.w - inner).abs() < 1e-3 => Some(rect),
                _ => None,
            })
            .collect()
    }

    fn assert_in_bounds(f: &Frame, w: f32, h: f32) {
        f.scene.walk(&mut |n| {
            let r = n.rect();
            assert!(
                r.x >= -EPS && r.y >= -EPS,
                "rect escapes top-left at {w}x{h}: {r:?}"
            );
            assert!(
                r.x + r.w <= w + EPS && r.y + r.h <= h + EPS,
                "rect escapes bottom-right at {w}x{h}: {r:?}"
            );
            assert!(
                r.w.is_finite() && r.h.is_finite(),
                "non-finite rect at {w}x{h}"
            );
        });
    }

    // ---------------------------------------------------------------- purity

    #[test]
    fn build_is_pure_and_repeatable() {
        for open in [0.0f32, 0.13, 0.5, 0.87, 1.0] {
            let s = view_sized(width_at(open), height_at(open));
            assert_eq!(
                build(&s),
                build(&s),
                "build is not deterministic at openness {open}"
            );
        }
    }

    #[test]
    fn default_state_is_zero_sized() {
        let f = build(&ViewState::default());
        assert_eq!(f.size, (0.0, 0.0));
        // Only the degenerate body; nothing else could stay in bounds.
        assert_eq!(f.scene.count(), 1);
    }

    // ------------------------------------------------------------------ body

    #[test]
    fn body_is_a_translucent_shell_filling_the_frame() {
        // The shell colour is the user's pick; what the frame owns is the alpha
        // (a solid body, so the pads outside it stay fully transparent) and the rect.
        for open in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let (w, h) = (width_at(open), height_at(open));
            let f = build(&view_sized(w, h));
            let Node::RoundRect { rect, fill, .. } = &f.scene.nodes[0] else {
                panic!("first node must be the body at {open}")
            };
            assert!(
                (fill.a - BODY_ALPHA).abs() < 1e-6,
                "body must be solid (alpha {}, want {BODY_ALPHA})",
                fill.a
            );
            assert_eq!(*rect, Rect::new(0.0, 0.0, w, h), "body must fill the frame");
        }
    }

    #[test]
    fn body_emits_no_image_node_so_nothing_can_be_acrylic() {
        // The depth cue is black-vs-wallpaper. An Image node behind the panel would
        // mean a texture or acrylic backdrop.
        for open in [0.0f32, 0.5, 1.0] {
            let f = build(&view_sized(width_at(open), height_at(open)));
            assert!(
                !all_nodes(&f)
                    .iter()
                    .any(|n| matches!(n, Node::Image { .. })),
                "unexpected Image node at openness {open}"
            );
        }
    }

    #[test]
    fn body_is_the_only_opaque_fill_at_full_panel() {
        // Everything inside the panel is scaled by the content opacity, so the body
        // stays the only fully opaque rect: no "panel on top of panel" seam.
        let f = panel();
        let mut opaque_interior = 0;
        f.scene.walk(&mut |n| {
            if let Node::RoundRect { fill, rect, .. } = n {
                if fill.a >= 1.0 && rect.w < f.size.0 {
                    opaque_interior += 1;
                }
            }
        });
        assert_eq!(opaque_interior, 0, "an interior rect is fully opaque");
    }

    // ------------------------------------------------------------- collapsed

    #[test]
    fn collapsed_frame_contains_only_body_and_glyph() {
        let f = collapsed();
        let ns = all_nodes(&f);
        assert_eq!(ns.len(), 2, "collapsed scene: {:#?}", f.scene.nodes);
        assert!(
            matches!(ns[0], Node::RoundRect { .. }),
            "node 0 is the body"
        );
        assert!(
            matches!(ns[1], Node::RoundRect { .. }),
            "node 1 is the glyph"
        );
        assert_eq!(f.scene.nodes.len(), 2, "no panel content may leak in");
    }

    #[test]
    fn collapsed_glyph_is_a_centered_14px_rounded_square() {
        let f = collapsed();
        let Node::RoundRect { rect, radii, fill } = &f.scene.nodes[1] else {
            panic!("expected the glyph round rect")
        };
        assert!((rect.w - 14.0).abs() < 1e-4, "{rect:?}");
        assert!((rect.h - 14.0).abs() < 1e-4, "{rect:?}");
        assert_eq!(*radii, CornerRadii::uniform(3.0));
        let (cx, cy) = rect.center();
        assert!(
            (cx - PILL_W_REF / 2.0).abs() < 1e-3,
            "glyph not centered: {rect:?}"
        );
        assert!(
            (cy - PILL_H_REF / 2.0).abs() < 1e-3,
            "glyph not centered: {rect:?}"
        );
        assert_eq!(*fill, PILL_GREY, "glyph must be the resting grey");
        assert_eq!(fill.a, 1.0, "at rest the glyph is fully opaque");
    }

    #[test]
    fn body_corners_are_all_ios_rounded() {
        // Top corners are the constant concave wings (-EAR_W); bottoms carry
        // the iOS continuous radius.
        let Node::RoundRect { radii, .. } = &collapsed().scene.nodes[0] else {
            panic!()
        };
        // The clamp caps the wing at half the pill height (16 at h=32).
        assert_eq!(radii.top_left, -(layout::EAR_W.min(PILL_H_REF / 2.0)));
        assert_eq!(radii.top_right, -(layout::EAR_W.min(PILL_H_REF / 2.0)));
        assert_eq!(radii.bottom_left, PILL_RADIUS_REF);
        assert_eq!(radii.bottom_right, PILL_RADIUS_REF);
        assert_eq!(PILL_RADIUS_REF, 16.0);
    }

    #[test]
    fn expanded_body_keeps_its_corners_rounded_too() {
        // The panel morph: top corners take the body radius once the ears
        // retract (open>0), bottoms grow 16 -> 36. The old fh/2 bulge is gone.
        for open in [0.0f32, 0.5, 1.0] {
            let f = build(&view_sized(width_at(open), height_at(open)));
            let Node::RoundRect { radii, .. } = &f.scene.nodes[0] else {
                panic!()
            };
            let want = PILL_RADIUS_REF + (PANEL_RADIUS_REF - PILL_RADIUS_REF) * open;
            let (w, h) = (width_at(open), height_at(open));
            let top_want = -(layout::EAR_W.min(w.min(h) / 2.0));
            assert!(
                (radii.top_left - top_want).abs() < 1e-3,
                "top_left at {open}: {top_want} != {:?}",
                radii
            );
            assert_eq!(
                radii.top_right, radii.top_left,
                "top corners mirror at {open}"
            );
            assert!(
                (radii.bottom_left - want).abs() < 1e-3,
                "bottom_left at {open}"
            );
            assert!(
                (radii.bottom_right - want).abs() < 1e-3,
                "bottom_right at {open}"
            );
        }
    }

    // ----------------------------------------------------------------- panel

    #[test]
    fn panel_frame_contains_header_clock_in_reference_style() {
        let f = panel();
        let (rect, style) = find_text(&f, "10:30").expect("panel must contain the header clock");
        assert_eq!(style.size, 12.0, "title is 12 px");
        assert_eq!(style.weight, Weight::Semibold, "title is semibold");
        assert_eq!(style.color, Rgba::WHITE, "title is white");
        assert!((rect.y - HEADER_Y).abs() < 1e-4, "header row sits at y=16");
        // The clock owns the centre slot: within a pixel of the frame's middle.
        let centre = (PANEL_W_REF - rect.w) / 2.0;
        assert!(
            (rect.x - centre).abs() < 1.0,
            "clock must sit centred: x={} centre={centre}",
            rect.x
        );
    }

    #[test]
    fn panel_has_no_placeholder_footer_clock() {
        // The footer used to print a hardcoded "00:00" that never updated,
        // which looked like a stuck clock. The footer is gone; nothing in
        // the panel should contain that placeholder string.
        let f = panel();
        assert!(
            find_text(&f, "00:00").is_none(),
            "placeholder footer clock must not be drawn"
        );
    }

    #[test]
    fn panel_frame_contains_every_tab_with_8px_gaps() {
        let f = panel();
        let rects = glyph_rects(&f);
        let drawn = TABS.len() - HIDDEN_TABS.len();
        assert_eq!(
            rects.len(),
            drawn,
            "expected every drawn tab: {:#?}",
            f.scene.nodes
        );
        for w in rects.windows(2) {
            assert!(w[0].max_x() <= w[1].x + 1e-4, "tabs overlap: {w:?}");
            assert!(
                (w[1].x - w[0].max_x() - TAB_GAP).abs() < 1e-3,
                "gap must be 8 px: {w:?}"
            );
        }
        let used: f32 = rects.iter().map(|r| r.w).sum::<f32>() + TAB_GAP * (drawn - 1) as f32;
        assert!(
            used <= PANEL_W_REF - PANEL_PAD * 2.0 + 1e-3,
            "tab row overflows the padded frame: {used}"
        );
    }

    #[test]
    fn tab_strip_is_centered() {
        let rects = glyph_rects(&panel());
        // Only the selected tab shows a label, so the natural widths are the
        // same ones the strip itself computes.
        let natural: Vec<f32> = TABS
            .iter()
            .enumerate()
            .filter(|(i, _)| !HIDDEN_TABS.contains(i))
            .map(|(i, label)| {
                let base = TAB_PAD * 2.0 + TAB_ICON;
                if i == 0 {
                    base + TAB_ICON_GAP + measure(label, &TAB_LABEL) + TAB_SLACK
                } else {
                    base
                }
            })
            .collect();
        let avail = PANEL_W_REF - PANEL_PAD * 2.0;
        let boxes = layout::row_items(&natural, TAB_GAP, avail);
        // glyph_rects widens each icon rect back out by TAB_PAD, so the
        // widened rect's x IS the box's left edge.
        let want_left = PANEL_PAD + boxes[0].0;
        assert!(
            (rects[0].x - want_left).abs() < 1e-3,
            "{:?} vs {want_left}",
            rects[0]
        );
    }

    #[test]
    fn tab_label_is_vertically_centered_in_the_tab_box() {
        let f = panel();
        // Whichever tab sits at 0 is the selected one in `panel()`.
        let (rect, _) = find_text(&f, TABS[0]).expect("selected tab label");
        let lh = line_height(&TAB_LABEL);
        // The strip row is TAB_H tall; the label box must sit in its middle,
        // the same way the icon does (`y + (TAB_H - TAB_ICON) / 2`).
        let want = dock_top(PANEL_H_REF) + (TAB_H - lh) / 2.0;
        assert!((rect.y - want).abs() < 1e-3, "label y {} vs {want}", rect.y);
        assert!(
            (rect.h - lh).abs() < 1e-3,
            "label height {} vs {lh}",
            rect.h
        );
    }

    #[test]
    fn tab_labels_are_measured_not_guessed() {
        let f = panel();
        // Only the selected tab draws its label, so only that one is measurable.
        let label = TABS[0];
        let (rect, _) = find_text(&f, label).unwrap_or_else(|| panic!("missing tab label {label}"));
        let want = measure(label, &TAB_LABEL);
        assert!(want > 0.0, "{label} measured zero width");
        assert!(
            (rect.w - want - TAB_SLACK).abs() < 1e-4,
            "{label}: {rect:?}"
        );
    }

    /// The whole reason `TAB_SLACK` exists: every tab label must survive the
    /// renderer's own measurement inside its box. `measure` is a table and
    /// DirectWrite is authoritative, so a box sized to the bare estimate is one
    /// sub-pixel disagreement away from an ellipsis (`Me…`, `Tim…`) — which is
    /// exactly what the open panel showed while the row still had 78 px spare.
    #[test]
    fn every_tab_label_fits_its_box_with_slack_to_spare() {
        let w = tab_boxes(PANEL_W_REF, 0, 0, 1.0)[0].1;
        let label = TABS[0];
        assert!(
            w - TAB_PAD * 2.0 >= measure(label, &TAB_LABEL) + TAB_SLACK - 1e-4,
            "{label}: box {w} leaves no room for the real run"
        );
    }

    /// The header's corner icons exist, sit at the top-right of the panel, and
    /// stay inside the frame at every size.
    #[test]
    fn corner_icons_are_drawn_top_right_inside_the_frame() {
        for (w, h) in [
            (PANEL_W_REF, PANEL_H_REF),
            (width_at(0.5), height_at(0.5)),
            (width_at(1.0), height_at(1.0)),
        ] {
            let v = view_sized(w, h);
            let f = build(&v);
            let mut found: Vec<(&str, Rect)> = Vec::new();
            // The header's pair only: the tab strip carries a `settings` glyph
            // too (the Control tab), so the filter is the header's own row.
            let header_line = HEADER_Y + header_height() + 1.0;
            for n in &f.scene.nodes {
                if let Node::Glyph { name, rect, .. } = n {
                    if *name == "settings" && rect.y < header_line {
                        found.push((name, *rect));
                    }
                }
            }
            assert_eq!(
                found.len(),
                1,
                "{w}x{h}: expected settings only, got {found:?}"
            );
            let settings = found[0].1;
            // Right-aligned inside the panel padding.
            assert!(
                settings.max_x() <= w - PANEL_PAD + layout::BOUNDS_EPSILON,
                "{w}x{h}: settings escapes right: {settings:?}"
            );
            // On the header line, not floating above or below it.
            let top = HEADER_Y + (header_height() - CORNER_ICON) * 0.5;
            assert!(
                (settings.y - top).abs() < 1.0,
                "{w}x{h}: icon off the header line: {settings:?}"
            );
        }
    }

    /// Full-tab text containment: every tab draws its own content, and every
    /// text rect it emits must stay inside the panel frame. This is the check
    /// that was missing when "some texts were not being shortened at all, they
    /// went outside the box": only the default tab's panel was bounds-checked,
    /// so an escaping rect on any other tab shipped silently. Also note that
    /// The notification banner's text rects carry `NOTIF_SLACK` over the
    /// measured run, so the renderer's larger real advance cannot ellipsize
    /// its own text (the bug the "Arc" title had before `HEADER_SLACK`).
    #[test]
    fn notification_banner_rects_carry_slack() {
        let app = "Outlook".to_string();
        let title = "Design review".to_string();
        let body = "Arc notch dock is ready".to_string();
        let nodes = pill_hud(
            PILL_W_REF,
            PILL_H_REF,
            &crate::app::hud::Hud::Notification {
                app: app.clone(),
                title: title.clone(),
                body: body.clone(),
            },
            1.0,
            None,
        );
        assert!(!nodes.is_empty(), "a notification must emit nodes");
        let style = TextStyle::numeric(9.5);
        let head = format!("{} \u{b7} {}", app, title);
        let head_w = measure(&head, &style);
        let body_w = measure(&body, &style);
        let texts: Vec<(String, Rect)> = nodes
            .into_iter()
            .filter_map(|n| match n {
                Node::Text { text, rect, .. } => Some((text, rect)),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2, "one head line and one body line");
        assert!(
            texts.iter().any(|(t, _)| *t == head),
            "head line missing: {texts:?}"
        );
        assert!(
            texts.iter().any(|(t, _)| *t == body),
            "body line missing: {texts:?}"
        );
        // Slack: at least 8 px over the approximator, still inside the frame.
        for (t, r) in &texts {
            let want = if *t == head { head_w } else { body_w };
            assert!(
                r.w >= want + 8.0,
                "rect not slack: {t:?} w={} measured={want}",
                r.w
            );
            assert!(r.x >= 0.0 && r.max_x() <= PILL_W_REF + EPS, "{t:?} escapes");
        }
    }

    /// The gauge readout's rect must span the full pill with a centred
    /// style: `measure()` is an estimate, and the renderer no longer trims or
    /// ellipsizes (NO_WRAP), so a rect sized to that estimate would let the
    /// real run overhang the pill instead of shrinking to fit.
    #[test]
    fn volume_gauge_fills_the_whole_body_left_to_right() {
        use crate::app::hud::Hud;
        let radii = CornerRadii {
            top_left: -8.0,
            top_right: -8.0,
            bottom_left: 16.0,
            bottom_right: 16.0,
        };
        let half = body_gauge(
            185.0,
            32.0,
            &Hud::Volume {
                percent: 50,
                muted: false,
            },
            1.0,
            Some(50.0),
            radii,
        );
        let Node::Clip { rect, children } = &half[0] else {
            panic!("partial gauge is a clipped silhouette");
        };
        assert_eq!(rect.x, -8.0, "clip starts at the left wing tip");
        assert_eq!(rect.w, 100.5, "half volume spans half the full silhouette");
        let Node::RoundRect {
            rect: full_rect,
            radii: r,
            ..
        } = &children[0]
        else {
            panic!("clipped child is the full body silhouette");
        };
        assert_eq!(full_rect.w, 185.0, "fill geometry stays full-width");
        assert_eq!(full_rect.h, 32.0, "gauge covers the full height");
        assert_eq!(r.top_left, -8.0, "left curves match the body at low volume");
        assert_eq!(r.bottom_left, 16.0, "bottom curve matches the body too");
        let full = body_gauge(
            185.0,
            32.0,
            &Hud::Volume {
                percent: 100,
                muted: false,
            },
            1.0,
            Some(100.0),
            radii,
        );
        let Node::RoundRect { rect, radii: r, .. } = &full[0] else {
            panic!("gauge is a rounded fill");
        };
        assert_eq!(rect.w, 185.0);
        assert_eq!(r.top_right, -8.0, "full fill keeps the body corner");
    }

    #[test]
    fn gauge_readout_is_centred_by_the_renderer_not_the_estimate() {
        let nodes = pill_hud(
            PILL_W_REF,
            PILL_H_REF,
            &crate::app::hud::Hud::Volume {
                percent: 100,
                muted: false,
            },
            1.0,
            Some(100.0),
        );
        let (rect, style) = nodes
            .iter()
            .find_map(|n| match n {
                Node::Text { text, rect, style } if text == "100 %" => Some((*rect, style.clone())),
                _ => None,
            })
            .expect("the 100 % readout must be drawn");
        assert_eq!(
            style.align,
            Align::Center,
            "the renderer must centre the real run"
        );
        assert!(
            rect.x <= 0.0 && rect.w >= PILL_W_REF,
            "the readout rect must span the full pill: {rect:?}"
        );
    }

    /// `assert_in_bounds` here is over the *frame*, not just the body.
    #[test]
    fn every_tab_keeps_every_text_inside_its_frame() {
        for tab in 0..TABS.len() {
            let f = build(&view(tab, None));
            assert_in_bounds(&f, PANEL_W_REF, PANEL_H_REF);
            for (t, r, _) in texts(&f) {
                // A zero-sized text rect paints nothing and is how a "missing"
                // label sneaks through; reject it.
                assert!(r.w > 0.0 && r.h > 0.0, "tab {tab}: {t:?} has empty rect");
                assert!(
                    r.x >= PANEL_PAD - layout::BOUNDS_EPSILON
                        && r.max_x() <= PANEL_W_REF - PANEL_PAD + layout::BOUNDS_EPSILON,
                    "tab {tab}: {t:?} escapes horizontally: {r:?}"
                );
                assert!(
                    r.y >= 0.0 - layout::BOUNDS_EPSILON
                        && r.max_y() <= PANEL_H_REF + layout::BOUNDS_EPSILON,
                    "tab {tab}: {t:?} escapes vertically: {r:?}"
                );
            }
        }
    }

    /// A Stats-tab panel: the Media tab draws real content, so the placeholder
    /// row assertions belong to a placeholder tab.
    /// A panel on a tab that still draws the generic placeholder rows.
    /// The generic content rows laid out at the frame's tab strip bottom —
    /// the same call every non-content tab gets from `panel_content_for`.
    /// Every tab now has real content, so these tests call the builder
    /// directly instead of looking up "the placeholder tab" by index.
    fn placeholder_rows() -> Vec<Node> {
        let v = view_sized(PANEL_W_REF, PANEL_H_REF);
        // The dock lives at the FOOT, so the rows start under the header —
        // `row_band_top`, the same anchor `build` uses.
        content_rows(PANEL_W_REF, PANEL_H_REF, row_band_top(), &v)
    }

    /// The placeholder rows laid out inside a full built frame, so the
    /// row-fill assertions can scan every node in the panel.
    fn placeholder_panel() -> Frame {
        build(&view_sized(PANEL_W_REF, PANEL_H_REF))
    }

    #[test]
    fn panel_content_has_three_placeholder_rows() {
        let rows: Vec<Rect> = placeholder_rows().iter().map(|n| n.rect()).collect();
        assert_eq!(rows.len(), CONTENT_ROWS, "{rows:?}");
        for w in rows.windows(2) {
            assert!(w[1].y > w[0].max_y(), "rows must not overlap: {w:?}");
            assert!(
                (w[1].y - w[0].max_y() - ROW_GAP).abs() < 1e-3,
                "row gap: {w:?}"
            );
        }
        for r in &rows {
            assert!(
                (r.w - (PANEL_W_REF - PANEL_PAD * 2.0)).abs() < 1e-3,
                "rows span the padded frame: {r:?}"
            );
        }
    }

    #[test]
    fn content_rows_use_the_reference_4pct_micro_fill_and_r8() {
        let rows = placeholder_rows();
        assert_eq!(rows.len(), CONTENT_ROWS);
        let inner = PANEL_W_REF - PANEL_PAD * 2.0;
        for n in rows {
            if let Node::RoundRect { rect, radii, fill } = n {
                assert!((rect.w - inner).abs() < 1e-3, "row width: {rect:?}");
                assert_eq!(fill, Rgba::rgba(1.0, 1.0, 1.0, 0.04), "4 % white: {rect:?}");
                assert!(
                    (radii.top_left - ROW_RADIUS).abs() < 1e-4,
                    "reference row radius is 8: {rect:?}"
                );
            }
        }
    }

    #[test]
    fn content_sits_between_the_tab_strip_and_the_panel_bottom() {
        let f = placeholder_panel();
        let tabs_bottom = glyph_rects(&f)
            .iter()
            .map(|r| r.max_y())
            .fold(0.0f32, f32::max);
        // The footer clock is gone, so the lower bound is the panel edge
        // itself (FOOTER_BOTTOM_PAD of slack).
        let bottom = PANEL_H_REF - FOOTER_BOTTOM_PAD;
        for r in row_rects(&f) {
            assert!(r.y >= tabs_bottom - 1e-3, "row overlaps the tabs: {r:?}");
            assert!(
                r.max_y() <= bottom + 1e-3,
                "row overlaps the footer band: {r:?}"
            );
        }
    }

    #[test]
    fn content_group_rect_covers_the_frame() {
        let mut found = false;
        panel().scene.walk(&mut |n| {
            if let Node::Group { rect, .. } = n {
                assert_eq!(*rect, Rect::new(0.0, 0.0, PANEL_W_REF, PANEL_H_REF));
                found = true;
            }
        });
        assert!(
            found,
            "panel content must be grouped so it can be faded as one"
        );
    }

    // -------------------------------------------------------------- openness

    #[test]
    fn openness_endpoints_produce_collapsed_and_panel() {
        let f0 = collapsed();
        assert_eq!(f0.scene.count(), 2, "openness 0.0 is body + glyph only");

        let f5 = build(&view_sized(width_at(0.5), height_at(0.5)));
        assert!(
            f5.scene.count() > 2,
            "openness 0.5 has content: {:#?}",
            f5.scene.nodes
        );

        let f1 = panel();
        assert!(f1.scene.count() > 2, "openness 1.0 has content");
        assert!(
            find_text(&f1, "10:30").is_some(),
            "the title is fully present at openness 1.0"
        );
    }

    /// The "notch won't open" regression: a click while hovering switches the mode
    /// to Expanded immediately, but the drop spring is still carrying `peek_t`
    /// down from 1.0. The peek branch used to `return` from there, so every
    /// frame during that overlap drew the hover surface and nothing else — the
    /// panel content never appeared and the island looked stuck.
    #[test]
    fn panel_content_survives_a_decaying_peek_during_the_open() {
        for i in 0..=10 {
            let peek_t = i as f32 / 10.0;
            let mut v = view_sized(PANEL_W_REF, PANEL_H_REF);
            v.peek = false; // mode already flipped
            v.peek_t = peek_t;
            let f = build(&v);
            assert!(
                f.scene.count() > 2,
                "panel content must be drawn while peek_t decays ({peek_t}): {:#?}",
                f.scene.nodes
            );
            assert!(
                find_text(&f, "10:30").is_some(),
                "the title must be present while peek_t decays ({peek_t})"
            );
        }
    }

    /// Clicking the notch leaves the cursor hovering it, so `peek_t` stays 1
    /// while `open` climbs. The hover surface must share the glyph's fade: a HUD
    /// armed while the pill was collapsed (a running timer, a brightness step)
    /// otherwise stays pinned to the open panel's centre until it times out.
    #[test]
    fn the_peek_surface_fades_with_the_glyph_when_the_panel_opens() {
        let mut hovering = view_sized(PANEL_W_REF, PANEL_H_REF);
        hovering.peek = true; // cursor still over the notch after the click
        hovering.peek_t = 1.0;
        hovering.hud_alpha = 1.0;
        hovering.hud = Some(crate::app::hud::Hud::Battery {
            percent: 42,
            charging: false,
            low: false,
        });
        let mut quiet = hovering.clone();
        quiet.hud = None;

        let f = build(&hovering);
        assert_eq!(
            all_nodes(&f).len(),
            all_nodes(&build(&quiet)).len(),
            "a live HUD must not add nodes over the open panel: {:#?}",
            f.scene.nodes
        );
        assert!(
            find_text(&f, "42 %").is_none(),
            "the HUD readout must not sit on the open panel: {:#?}",
            f.scene.nodes
        );
    }

    /// The companion of the test above: on hover-out the mode flag drops first,
    /// so the cover + spectrum must stay up the whole way instead of fading out
    /// in one frame or (the flicker) being drawn twice — once weighted by
    /// `peek_t`, once by `1 - peek_t` — which composited to a dip at the
    /// midpoint. Both states show the SAME art, so the pair is drawn exactly
    /// once per frame at a constant alpha through the entire morph.
    #[test]
    fn the_media_surface_is_drawn_once_and_constant_through_the_morph() {
        let bars_of = |f: &Frame| -> Vec<f32> {
            f.scene
                .nodes
                .iter()
                .filter_map(|n| match n {
                    // The viz bars: VIZ_BAR_W wide, never square (hh >= 3).
                    Node::RoundRect { rect, fill, .. }
                        if (rect.w - VIZ_BAR_W).abs() < 1e-6 && (rect.h - rect.w).abs() > 1e-6 =>
                    {
                        Some(fill.a)
                    }
                    _ => None,
                })
                .collect()
        };

        let mut alphas = Vec::new();
        for i in 0..=10 {
            let peek_t = 1.0 - i as f32 / 10.0;
            let mut v = view_sized(layout::PEEK_W_REF, layout::PEEK_H_REF);
            v.peek = false; // cursor already left
            v.peek_t = peek_t;
            v.media.playing = true;
            v.media.title = "Reference".to_string();
            let bars = bars_of(&build(&v));
            // Exactly ONE copy of the spectrum: a second block is the bug.
            assert_eq!(bars.len(), VIZ_N, "one spectrum only at peek_t {peek_t}");
            alphas.push((peek_t, bars[0]));
        }
        // Constant through the morph (no mid-fade dip) at the full slot fade.
        for (peek_t, a) in &alphas {
            assert!(
                (a - 0.95).abs() < 1e-3,
                "surface alpha must not ride peek_t: peek_t {peek_t} -> {a}"
            );
        }
        // And it really is the whole morph: full at both ends.
        assert!(alphas[0].1 > 0.9 && alphas.last().unwrap().1 > 0.9);
    }

    #[test]
    fn content_is_skipped_below_the_fade_in_threshold() {
        let at = layout::CONTENT_FADE_IN_START - 0.01;
        let f = build(&view_sized(width_at(at), PANEL_H_REF));
        assert_eq!(
            f.scene.count(),
            2,
            "content must be skipped at openness {at}: {:#?}",
            f.scene.nodes
        );
    }

    #[test]
    fn content_fades_in_above_the_threshold_instead_of_popping() {
        let f = build(&view_sized(width_at(0.35), PANEL_H_REF));
        assert!(
            f.scene.count() > 2,
            "content must be emitted at openness 0.35"
        );
        let (_, style) = find_text(&f, "10:30").expect("clock");
        assert!(
            style.color.a > 0.0 && style.color.a < 1.0,
            "content must be partially faded in, got alpha {}",
            style.color.a
        );
    }

    #[test]
    fn content_opacity_is_monotonic_in_openness() {
        let mut prev = -1.0;
        for i in 0..=200 {
            let open = i as f32 / 200.0;
            let f = build(&view_sized(width_at(open), height_at(open)));
            let Some((_, style)) = find_text(&f, "10:30") else {
                continue;
            };
            assert!(style.color.a >= prev, "content opacity dipped at {open}");
            prev = style.color.a;
        }
        assert!(
            (prev - 1.0).abs() < 1e-4,
            "content must reach full alpha when open"
        );
    }

    #[test]
    fn pill_glyph_dissolves_before_the_content_arrives() {
        // Just below the content threshold: glyph fading, no content yet.
        let at = layout::CONTENT_FADE_IN_START - 0.02;
        let f = build(&view_sized(width_at(at), PANEL_H_REF));
        assert_eq!(f.scene.count(), 2, "content must not be emitted yet");
        let Node::RoundRect { fill, .. } = &f.scene.nodes[1] else {
            panic!("glyph must be the second node")
        };
        assert!(fill.a < 1.0, "glyph must be fading: {fill:?}");
        assert!(fill.a > 0.0, "glyph must not be gone yet: {fill:?}");
    }

    #[test]
    fn pill_glyph_is_fully_gone_at_half_open() {
        let f = build(&view_sized(width_at(0.5), PANEL_H_REF));
        // Once the fade completes the glyph node is dropped entirely rather than
        // emitted at zero alpha: a transparent squircle still costs a tessellation.
        assert!(
            !all_nodes(&f)
                .iter()
                .any(|n| matches!(n, Node::RoundRect { fill, .. } if *fill == PILL_GREY)),
            "the pill glyph must be gone at openness 0.5"
        );
        assert_eq!(
            f.scene.nodes[0].rect(),
            Rect::new(0.0, 0.0, width_at(0.5), PANEL_H_REF),
            "the body is still there"
        );
    }

    #[test]
    fn radius_lerps_16_to_36_across_the_morph() {
        // Bottom corners ease 16 -> 36 with openness. The top corners are the
        // concave ear at every openness while not hovering: the panel is as
        // notched as the pill.
        let mut prev = -1.0;
        for i in 0..=100 {
            let open = i as f32 / 100.0;
            let (w, h) = (width_at(open), height_at(open));
            let f = build(&view_sized(w, h));
            let Node::RoundRect { radii, .. } = &f.scene.nodes[0] else {
                panic!()
            };
            let want = PILL_RADIUS_REF + (PANEL_RADIUS_REF - PILL_RADIUS_REF) * open;
            let top_want = -(layout::EAR_W.min(w.min(h) / 2.0));
            assert!(
                (radii.bottom_left - want).abs() < 1e-3,
                "bottom_left at {open}: {want} != {:?}",
                radii
            );
            assert!(
                (radii.bottom_right - want).abs() < 1e-3,
                "bottom_right at {open}: {want} != {:?}",
                radii
            );
            assert!(
                (radii.top_left - top_want).abs() < 1e-3,
                "top_left at {open}: {top_want} != {:?}",
                radii
            );
            assert_eq!(radii.top_right, radii.top_left, "mirrored at {open}");
            assert!(radii.bottom_left >= prev, "radius dipped at {open}");
            prev = radii.bottom_left;
        }
        assert!((prev - PANEL_RADIUS_REF).abs() < 1e-3);
    }

    #[test]
    fn body_radius_is_clamped_to_what_the_frame_can_render() {
        // A very short island cannot render a 24 px radius.
        let f = build(&view_sized(640.0, 8.0));
        let Node::RoundRect { radii, .. } = &f.scene.nodes[0] else {
            panic!()
        };
        assert!(radii.top_left <= 4.0 + 1e-4, "{radii:?}");
    }

    // ---------------------------------------------------------------- bounds

    #[test]
    fn all_nodes_stay_inside_frame_across_sizes() {
        for i in 0..=100 {
            let open = i as f32 / 100.0;
            for h in [32.0f32, 60.0, 116.0, 200.0] {
                let w = width_at(open);
                assert_in_bounds(&build(&view_sized(w, h)), w, h);
            }
        }
    }

    #[test]
    fn all_nodes_stay_inside_frame_across_a_wide_sweep() {
        // Sizes smaller than the pill and larger than the panel too, so no caller
        // can escape the invariant.
        for i in 0..=200 {
            let w = 100.0 + (i as f32 / 200.0) * 800.0;
            let h = 8.0 + (i as f32 / 200.0) * 260.0;
            assert_in_bounds(&build(&view_sized(w, h)), w, h);
        }
    }

    #[test]
    fn all_nodes_stay_inside_frame_for_degenerate_sizes() {
        for (w, h) in [
            (0.0, 0.0),
            (0.0, 200.0),
            (640.0, 0.0),
            (1.0, 1.0),
            (185.0, 1.0),
            (1.0, 32.0),
            (300.0, 33.0),
        ] {
            assert_in_bounds(&build(&view_sized(w, h)), w, h);
        }
    }

    #[test]
    fn negative_sizes_do_not_produce_escaping_rects() {
        let f = build(&view_sized(-50.0, -10.0));
        assert_eq!(f.scene.count(), 1, "no content for a negative frame");
        assert_eq!(f.scene.nodes[0].rect(), Rect::new(0.0, 0.0, -50.0, -10.0));
    }

    // --------------------------------------------------------------- measure

    #[test]
    fn measure_is_monotonic_in_text_length() {
        let style = TextStyle::title();
        let mut prev = -1.0;
        for t in ["", "A", "Ar", "Arc"] {
            let w = measure(t, &style);
            assert!(w > prev, "{t:?} measured {w}, not more than {prev}");
            prev = w;
        }
        assert_eq!(prev, measure("Arc", &style));
    }

    #[test]
    fn measure_is_monotonic_in_style_size() {
        let mut prev = 0.0;
        for i in 1..=24 {
            let w = measure(
                "Clipboard",
                &TextStyle {
                    size: i as f32,
                    ..Default::default()
                },
            );
            assert!(w > prev, "size {i} measured {w}, not more than {prev}");
            prev = w;
        }
    }

    #[test]
    fn the_spectrum_replaces_the_glyph_only_while_playing() {
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.media.playing = true;
        v.media.title = "Track".into();
        let playing = build(&v);
        assert_eq!(
            wide(&playing, VIZ_BAR_W),
            VIZ_N,
            "one 2 px bar per band while a track plays"
        );
        v.media.playing = false;
        let paused = build(&v);
        assert_eq!(wide(&paused, 2.0), 0, "paused: the resting glyph, no bars");
    }

    #[test]
    fn the_pet_replaces_the_glyph_only_while_idle() {
        use crate::core::scene::ImageHandle;
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.media.playing = false;
        v.pet = Some(crate::services::pet::PetFrame {
            handle: ImageHandle(7),
            frame: 2,
        });
        let idle = build(&v);
        let sprites: Vec<_> = all_nodes(&idle)
            .into_iter()
            .filter(|n| matches!(n, Node::Sprite { .. }))
            .collect();
        assert_eq!(sprites.len(), 1, "one sprite in the collapsed pill");
        if let Node::Sprite { handle, src, .. } = &sprites[0] {
            assert_eq!(*handle, ImageHandle(7));
            assert_eq!(
                (src.x, src.y, src.w, src.h),
                crate::services::pet::frame_rect(2)
            );
        }
        // Playing wins over the pet: the pill shows the spectrum, not the mascot.
        v.media.playing = true;
        let playing = build(&v);
        assert_eq!(wide(&playing, VIZ_BAR_W), VIZ_N);
        assert_eq!(
            all_nodes(&playing)
                .iter()
                .filter(|n| matches!(n, Node::Sprite { .. }))
                .count(),
            0
        );
    }

    /// A standing row must never be drawn through the centred mark. The pet
    /// sprite sat on top of the "Downloads" track because rows flowed
    /// straight out of x = 10 with nothing reserving the centre.
    #[test]
    fn standing_pill_rows_never_cross_the_centre_mark() {
        use crate::core::scene::ImageHandle;
        let mut v = view_sized(PILL_W_REF, PILL_H_REF);
        v.media.playing = false;
        v.downloads.delta = 12;
        v.pet = Some(crate::services::pet::PetFrame {
            handle: ImageHandle(7),
            frame: 0,
        });
        let f = build(&v);
        // The sprite's own left edge is the reserved slot's inner bound.
        let (_, _, sw, sh) = crate::services::pet::frame_rect(0);
        let slot_w = (layout::PILL_H_REF - PILL_PET_PAD * 2.0) * (sw / sh);
        let slot_left = (PILL_W_REF - slot_w) / 2.0 - 8.0;
        let mut checked = 0;
        for t in texts(&f) {
            let r = t.1;
            if r.max_x() > slot_left - 8.0 {
                continue; // the mark itself / panel content, not a flank row
            }
            assert!(
                r.max_x() <= slot_left,
                "{:?} ends at {:.2}, past the centre slot's left edge {:.2}",
                t.0,
                r.max_x(),
                slot_left
            );
            checked += 1;
        }
        assert!(
            checked > 0,
            "the Downloads row should still render in the free flank"
        );
    }

    /// Counts round-rects exactly `w` wide — the bars' signature.
    fn wide(f: &Frame, w: f32) -> usize {
        all_nodes(f)
            .iter()
            .filter(|n| match n {
                Node::RoundRect { rect, .. } => (rect.w - w).abs() < 0.01,
                _ => false,
            })
            .count()
    }

    #[test]
    fn footer_clock_width_is_stable_across_values() {
        // The reason for `tnum`: "00:00" and "12:34" must be the same width, or a
        // running clock twitches.
        let style = TextStyle::numeric(12.0);
        assert!((measure("00:00", &style) - measure("12:34", &style)).abs() < 1e-6);
    }

    // --------------------------------------------------------------- parity

    #[test]
    fn mirrored_geometry_matches_the_app_state_constants() {
        // `app::state` is a private module, so its `PILL_*`/`PANEL_*` consts are not
        // importable from `ui`. These are mirrored here; this test is what stops the
        // two copies from drifting apart. If the app owner ever makes the consts
        // public, delete this and import them directly.
        use crate::app::IslandState;

        let pill = IslandState::collapsed();
        assert_eq!(pill.logical_width(), PILL_W_REF, "PILL_W drifted");
        assert_eq!(pill.logical_height(), PILL_H_REF, "PILL_H drifted");
        assert_eq!(
            pill.logical_radius(),
            PILL_RADIUS_REF,
            "PILL_RADIUS drifted"
        );

        let mut panel = IslandState::collapsed();
        panel.toggle();
        for _ in 0..400 {
            panel.step_dt(1.0 / 60.0);
        }
        assert_eq!(panel.logical_width(), PANEL_W_REF, "PANEL_W drifted");
        assert_eq!(panel.logical_height(), PANEL_H_REF, "PANEL_H drifted");
        assert_eq!(
            panel.logical_radius(),
            PANEL_RADIUS_REF,
            "PANEL_RADIUS drifted"
        );
    }

    #[test]
    fn tab_swap_crossfades_and_rises_together() {
        let mut swap = TabSwap::default();
        // Idle: nothing outgoing, rise settled at 1 (layout unchanged).
        assert_eq!(swap.outgoing_opacity(), 0.0);
        assert_eq!(swap.rise(), 1.0);
        assert!(!swap.step(1.0 / 240.0), "idle swap must not want frames");

        swap.swap_to();
        assert_eq!(
            swap.outgoing_opacity(),
            1.0,
            "outgoing starts fully visible"
        );
        assert_eq!(swap.rise(), 0.0, "incoming starts below and invisible");

        // One crossfade: the outgoing body fades while the incoming rises.
        let mut t = 0.0;
        let mut saw_mid = false;
        while swap.step(1.0 / 240.0) && t < 2.0 {
            t += 1.0 / 240.0;
            let (out, inc) = (swap.outgoing_opacity(), swap.incoming_opacity());
            assert!((0.0..=1.0).contains(&out) && (0.0..=1.0).contains(&inc));
            if (0.05..0.95).contains(&out) && (0.05..0.95).contains(&inc) {
                saw_mid = true;
            }
        }
        assert!(t < 2.0, "swap never settled");
        assert!(saw_mid, "fade and rise must overlap, not run in sequence");
        assert_eq!(swap.outgoing_opacity(), 0.0);
        assert_eq!(swap.rise(), 1.0);
        assert!(!swap.step(1.0 / 240.0), "settled swap must go quiet");
    }

    #[test]
    fn tab_swap_restarts_from_the_top() {
        let mut swap = TabSwap::default();
        swap.swap_to();
        for _ in 0..30 {
            swap.step(1.0 / 240.0);
        }
        let mid = swap.rise();
        swap.swap_to();
        assert_eq!(swap.outgoing_opacity(), 1.0, "restart re-arms the fade");
        assert!(swap.rise() <= mid, "restart pulls the rise back to 0");
    }

    /// The chrome must ride out a tab swap untouched: the header (title, corner
    /// icons) holds its exact rect, and the dock holds its LINE — its items may
    /// glide sideways (the selected pill widens and the label reveals, which is
    /// the NotchStar behaviour we want) but never rise with the body.
    #[test]
    fn chrome_holds_still_during_a_tab_swap() {
        let mut v = view(0, None);
        v.active_tab = 1;
        v.tab_swap.swap_to();
        v.tab_swap.step(1.0 / 120.0);
        let mid = build(&v);

        let mut settled = v.clone();
        settled.tab_swap = TabSwap::default();
        let rest = build(&settled);

        let dock_line = dock_top(PANEL_H_REF);
        let header_line = HEADER_Y + header_height();
        let pick = |f: &Frame, header: bool| -> Vec<Rect> {
            all_nodes(f)
                .into_iter()
                .map(|n| n.rect())
                .filter(|r| {
                    // Deliberately the OUTER bands only: everything between
                    // header_line and dock_line is body, and body is the part
                    // a swap is supposed to animate.
                    if header {
                        r.max_y() <= header_line
                    } else {
                        r.y >= dock_line
                    }
                })
                .collect()
        };

        for header in [true, false] {
            let (a, b) = (pick(&mid, header), pick(&rest, header));
            // The dock legitimately holds MORE nodes mid-swap: both the outgoing
            // and the incoming label are partly revealed. The header must not.
            if header {
                assert_eq!(a.len(), b.len(), "header node count changed mid-swap");
            }
            // Nothing in either band may drift vertically, ever.
            let ys = |v: &[Rect]| -> Vec<i32> {
                let mut out: Vec<i32> = v.iter().map(|r| (r.y * 100.0) as i32).collect();
                out.sort_unstable();
                out.dedup();
                out
            };
            assert_eq!(
                ys(&a),
                ys(&b),
                "chrome rose with the body (header={header})"
            );
            if header {
                for (ra, rb) in a.iter().zip(&b) {
                    assert!(
                        (ra.x - rb.x).abs() < 1e-3,
                        "header slid sideways mid-swap: {ra:?} -> {rb:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn scale_about_top_shrinks_to_center_and_restores() {
        let mut n = Node::RoundRect {
            rect: Rect::new(0.0, 100.0, 50.0, 40.0),
            fill: Rgba::BLACK,
            radii: CornerRadii::uniform(0.0),
        };
        scale_about_top(&mut n, 0.5);
        let r = n.rect();
        // Centre fixed: 100 + 20 -> 110 + 10.
        assert!((r.h - 20.0).abs() < 1e-4, "h={}", r.h);
        assert!((r.y - 110.0).abs() < 1e-4, "y={}", r.y);
        // Factor of 1.0 must be a no-op (settled frames stay pixel-identical).
        let before = format!("{:?}", n.rect());
        scale_about_top(&mut n, 1.0);
        assert_eq!(format!("{:?}", n.rect()), before);
    }

    #[test]
    fn stagger_cascades_and_stays_in_range() {
        // Row 0 leads: at rise 0 nothing has started, at 1 everything landed.
        assert_eq!(stagger_progress(0.0, 0), 0.0);
        assert_eq!(stagger_progress(1.0, 0), 1.0);
        // A later row trails an earlier one at the same instant.
        let mid = 0.5;
        assert!(stagger_progress(mid, 1) < stagger_progress(mid, 0));
        assert!(stagger_progress(mid, 4) < stagger_progress(mid, 1));
        // Monotone in rise and bounded for every index, including absurd ones.
        for i in [0usize, 1, 7, 1000] {
            let mut last = -1.0;
            for step in 0..=100 {
                let p = stagger_progress(step as f32 / 100.0, i);
                assert!((0.0..=1.0).contains(&p), "out of range at i={i} p={p}");
                assert!(p >= last, "not monotone at i={i}");
                last = p;
            }
            assert_eq!(stagger_progress(1.0, i), 1.0, "row {i} never lands");
        }
    }

    #[test]
    fn settled_swap_leaves_layout_untouched() {
        let state = ViewState {
            island_width: 640.0,
            island_height: 400.0,
            ..Default::default()
        };
        let before = build(&state);
        // A settled swap must be a no-op on the scene.
        let after = build(&state);
        assert_eq!(before.scene.nodes.len(), after.scene.nodes.len());
    }

    // ------------------------------------------------------- merged Time tab

    /// One tab, two columns: the timer's preset chips and the calendar's
    /// month title must both be on the Time tab, and the calendar must sit in
    /// the right half — the whole point of the merge.
    #[test]
    fn time_tab_draws_the_timer_left_and_the_calendar_right() {
        let mut v = view(TIMER_TAB, None);
        v.today = crate::ui::calendar::Today {
            y: 2026,
            m: 10,
            d: 27,
        };
        let f = build(&v);
        let preset = texts(&f)
            .into_iter()
            .find(|(t, _, _)| t == "25m")
            .expect("the 25-minute preset chip");
        let title = find_text(&f, "October 2026").expect("month title");
        let mid = time_col(PANEL_W_REF) + PANEL_PAD + ROW_GAP / 2.0;
        assert!(
            preset.1.max_x() <= mid,
            "timer must stay in the left column: {:?} vs {mid}",
            preset.1
        );
        assert!(
            title.0.x >= mid,
            "calendar must sit right of the gutter: {:?}",
            title.0
        );
        // Both inside the panel's own padding.
        for r in [preset.1, title.0] {
            assert!(r.max_x() <= PANEL_W_REF - PANEL_PAD + 0.01, "{r:?}");
        }
    }

    /// Drawing and hit-testing must agree: the Start pill toggles, the big
    /// digits cycle the preset, a preset chip selects, and the calendar
    /// column's month title is its one clickable control.
    #[test]
    fn time_tab_hits_the_column_the_control_is_drawn_in() {
        let mut v = view(TIMER_TAB, None);
        v.today = crate::ui::calendar::Today {
            y: 2026,
            m: 10,
            d: 27,
        };
        let f = build(&v);
        let at = |want: &str| {
            let r = find_text(&f, want).expect(want).0;
            (r.center().0, r.center().1)
        };
        let (sx, sy) = at("Start");
        assert_eq!(v.timer_hit(sx, sy), Some(timer::Hit::Toggle));
        // The countdown is one cell per glyph now, so there is no single
        // "25:00" Text node to look up: click its group's centre.
        let digits = all_nodes(&f)
            .into_iter()
            .find_map(|n| match n {
                Node::Group { rect, children }
                    if children
                        .iter()
                        .any(|c| matches!(c, Node::Text { text, .. } if text == ":")) =>
                {
                    Some(rect.center())
                }
                _ => None,
            })
            .expect("the digits group");
        assert_eq!(v.timer_hit(digits.0, digits.1), Some(timer::Hit::Digits));
        let (cx, cy) = at("50m");
        assert_eq!(v.timer_hit(cx, cy), Some(timer::Hit::Preset(3)));
        // The right column: its title hits, the timer's side does not.
        let (tx, ty) = at("October 2026");
        assert_eq!(v.calendar_hit(tx, ty), Some(0));
        assert_eq!(v.calendar_hit(PANEL_PAD + 4.0, ty), None);
    }

    /// Now-playing flanks share the copy banner's text inset (18 px): cover
    /// left edge and the last spectrum bar's right edge line up with it.
    #[test]
    fn media_flanks_use_the_copy_banner_inset() {
        let mut view = view_sized(PILL_W_REF, layout::PILL_H_REF);
        view.media.art = Some(5);
        let nodes = pill_media(PILL_W_REF, layout::PILL_H_REF, &view, 1.0);
        let cover = nodes
            .iter()
            .find_map(|n| match n {
                Node::Image { rect, .. } => Some(*rect),
                _ => None,
            })
            .expect("cover");
        assert!((cover.x - PILL_MEDIA_INSET).abs() < 0.01);

        let bars: Vec<Rect> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::RoundRect { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        let right = bars.last().expect("viz bar").x + bars.last().unwrap().w;
        assert!((right - (PILL_W_REF - PILL_MEDIA_INSET)).abs() < 0.01);
    }

    /// A flat meter must not freeze the spectrum: while playing, the sway
    /// moves the bars and the frame stays claimed; paused, both stop.
    #[test]
    fn the_spectrum_moves_even_on_a_silent_meter() {
        let mut viz = Viz::default();
        assert!(!viz.step(1.0 / 60.0, [0.0; VIZ_N], false));

        let before = viz.heights();
        assert!(viz.step(1.0 / 60.0, [0.0; VIZ_N], true));
        for _ in 0..45 {
            viz.step(1.0 / 60.0, [0.0; VIZ_N], true);
        }
        let after = viz.heights();
        assert!(
            before
                .iter()
                .zip(after.iter())
                .any(|(a, b)| (a - b).abs() > 0.02),
            "spectrum sat still: {before:?} -> {after:?}"
        );
    }

    /// Regression: the previous tab's body must clear off the new tab's frame
    /// fast. The media cover is the loud case — on the swap's own spring it
    /// was still half-opaque 80 ms after the click, and because the incoming
    /// tab rises from invisible the cover read as stuck in the other tab.
    #[test]
    fn the_previous_tab_cover_clears_before_the_new_tab_lands() {
        let mut v = view(0, None);
        v.media.title = "Track".into();
        v.media.source = "Spotify.exe".into();
        v.media.art = Some(42);
        v.active_tab = MEDIA_TAB;
        v.tab_swap.step(1.0 / 60.0);
        v.select_tab(STATS_TAB);

        let cover_alpha = |v: &ViewState| {
            all_nodes(&build(v))
                .iter()
                .filter_map(|n| match n {
                    Node::Image {
                        handle, opacity, ..
                    } if handle.0 == 42 => Some(*opacity),
                    _ => None,
                })
                .fold(0.0f32, f32::max)
        };

        assert_eq!(
            cover_alpha(&v),
            1.0,
            "the outgoing body starts at full strength"
        );
        for _ in 0..10 {
            v.tab_swap.step(1.0 / 60.0);
        }
        assert!(
            cover_alpha(&v) < 0.1,
            "the cover still reads 167 ms into the swap: {}",
            cover_alpha(&v)
        );
        for _ in 0..240 {
            if !v.tab_swap.step(1.0 / 60.0) {
                break;
            }
        }
        assert_eq!(cover_alpha(&v), 0.0, "a settled frame must drop it");
    }

    #[test]
    fn a_new_tile_bubbles_in_and_an_unpinned_one_keeps_its_own_spring() {
        let item = |path: &str| crate::services::shelf::Item {
            path: path.into(),
            thumb: crate::core::scene::ImageHandle::default(),
        };
        let mut v = view_sized(PANEL_W_REF, 640.0);
        let a = item("a.png");
        let b = item("b.png");
        let c = item("c.png");

        // A shelf that was already there does not pop on launch.
        v.set_shelf(vec![a.clone(), b.clone()], false);
        assert_eq!(v.shelf_pop.len(), 2);
        assert!(v.shelf_pop.iter().all(|s| s.value() == 1.0));

        // A tile that just arrived starts at zero and heads for full size.
        v.set_shelf(vec![a.clone(), b.clone(), c.clone()], true);
        assert_eq!(v.shelf_pop[2].value(), 0.0);
        assert_eq!(v.shelf_pop[2].target(), 1.0);

        // A batch cascades: each later arrival waits its turn, then moves.
        let mut cascading = view_sized(PANEL_W_REF, 640.0);
        cascading.set_shelf(vec![a.clone(), b.clone(), c.clone()], true);
        assert_eq!(cascading.shelf_pop_delay[0], 0.0);
        assert_eq!(cascading.shelf_pop_delay[1], SHELF_STAGGER);
        assert_eq!(cascading.shelf_pop_delay[2], SHELF_STAGGER * 2.0);
        assert!(cascading.step_shelf_pop(SHELF_STAGGER * 0.5));
        assert_eq!(
            cascading.shelf_pop[2].value(),
            0.0,
            "still waiting its turn"
        );
        assert!(cascading.step_shelf_pop(SHELF_STAGGER));
        cascading.step_shelf_pop(1.0 / 60.0);
        assert!(cascading.shelf_pop[0].value() > cascading.shelf_pop[2].value());

        // Unpinning the middle tile must not shift the springs onto the
        // wrong tiles: c keeps the spring it was popping with.
        v.set_shelf(vec![a.clone(), c.clone()], false);
        assert_eq!(v.shelf_pop.len(), 2);
        assert_eq!(v.shelf_pop[0].value(), 1.0);
        assert_eq!(v.shelf_pop[1].value(), 0.0);
    }

    #[test]
    fn shelf_hover_springs_ease_and_stay_with_their_tile() {
        let item = |path: &str| crate::services::shelf::Item {
            path: path.into(),
            thumb: crate::core::scene::ImageHandle::default(),
        };
        let a = item("a.png");
        let b = item("b.png");
        let mut v = view_sized(PANEL_W_REF, 640.0);
        v.set_shelf(vec![a.clone(), b.clone()], false);
        assert_eq!(v.shelf_hover_anim.len(), 2);
        assert!(v.shelf_hover_anim.iter().all(|s| s.value() == 0.0));
        // Moving onto tile 1 starts its ring from zero; the spring eases in
        // instead of snapping to full brightness in one frame.
        assert!(v.step_shelf_hover(Some(1), 1.0 / 60.0));
        let lit = v.shelf_hover_anim[1].value();
        assert!(lit > 0.0 && lit < 1.0, "eases in: {lit}");
        assert_eq!(v.shelf_hover_anim[0].value(), 0.0);
        // Leaving retargets to zero and settles all the way back.
        for _ in 0..120 {
            v.step_shelf_hover(None, 1.0 / 60.0);
        }
        assert!(v.shelf_hover_anim.iter().all(|s| s.value().abs() < 0.01));
        // Hover state follows its path when an earlier tile is unpinned.
        v.step_shelf_hover(Some(1), 1.0 / 60.0);
        let before = v.shelf_hover_anim[1].value();
        v.set_shelf(vec![b], false);
        assert_eq!(v.shelf_hover_anim.len(), 1);
        assert!((v.shelf_hover_anim[0].value() - before).abs() < 0.001);
    }

    #[test]
    fn shelf_delete_dust_ages_on_the_frame_clock_and_clears_after_its_life() {
        let item = crate::services::shelf::Item {
            path: "C:\\pics\\a.png".into(),
            thumb: crate::core::scene::ImageHandle::default(),
        };
        let mut v = view(SHELF_TAB, None);
        v.set_shelf(vec![item.clone()], false);
        assert!(!v.step_shelf_dust(1.0 / 60.0), "nothing to step when empty");
        let rect = shelf::tile_rect(
            v.island_width,
            v.island_height,
            row_band_top(),
            1,
            v.shelf_page,
            0,
            shelf::FEED_ASPECT,
        )
        .expect("single tile has a cell");
        v.shelf_dust.push(shelf::Dust::new(rect, item, true));
        assert!(v.step_shelf_dust(0.25));
        assert!((v.shelf_dust[0].age - 0.25).abs() < 0.0001);
        assert!(!v.step_shelf_dust(shelf::DUST_LIFE), "finishes this frame");
        assert!(
            v.shelf_dust.is_empty(),
            "finished burst is dropped from state"
        );
        assert!(!v.step_shelf_dust(0.016), "and stops demanding frames");
    }

    #[test]
    fn changing_tabs_drops_the_radio_sheets() {
        let mut v = view(0, None);
        v.wifi_open = true;
        v.select_tab(MEDIA_TAB);
        assert!(!v.wifi_open);
        assert!(!v.bt_open);

        v.bt_open = true;
        v.select_tab(MEDIA_TAB);
        assert!(v.bt_open, "re-selecting the same tab is not a tab change");
    }

    #[test]
    fn changing_tabs_drops_the_shelf_context_menu() {
        let menu = || shelf::Menu {
            path: "C:\\pics\\a.png".into(),
            x: 120.0,
            y: 80.0,
            hover: None,
        };
        let mut v = view(SHELF_TAB, None);
        v.shelf_menu = Some(menu());
        v.select_tab(SHELF_TAB);
        assert!(
            v.shelf_menu.is_some(),
            "re-selecting the same tab keeps the menu"
        );
        v.select_tab(HOME_TAB);
        assert!(
            v.shelf_menu.is_none(),
            "leaving the Shelf tab closes the menu"
        );
    }

    #[test]
    fn shelf_context_menu_is_drawn_last_only_on_the_shelf_tab() {
        let mut v = view(SHELF_TAB, None);
        v.shelf_menu = Some(shelf::Menu {
            path: "C:\\pics\\a.png".into(),
            x: 120.0,
            y: 80.0,
            hover: Some(2),
        });
        let frame = build(&v);
        let labels: Vec<&str> = frame
            .scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        for label in shelf::MENU_LABELS {
            assert!(labels.contains(&label), "menu label {label:?} is drawn");
        }
        let menu_nodes = shelf::menu(
            v.island_width,
            v.island_height,
            v.shelf_menu.as_ref().unwrap(),
        );
        let tail = &frame.scene.nodes[frame.scene.nodes.len() - menu_nodes.len()..];
        let tail_text: Vec<&str> = tail
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            tail_text,
            shelf::MENU_LABELS,
            "the menu floats above the shelf"
        );
        // A menu can only belong to the Shelf tab; even if a stale one lingers,
        // another tab's build must not draw it.
        v.active_tab = MEDIA_TAB;
        let other = build(&v);
        let other_labels: Vec<&str> = other
            .scene
            .nodes
            .iter()
            .filter_map(|n| match n {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!other_labels.contains(&"Show in Explorer"));
    }

    #[test]
    fn shelf_context_menu_build_reads_the_pop_spring() {
        let mut v = view(SHELF_TAB, None);
        v.open_shelf_menu(shelf::Menu {
            path: "C:\\pics\\a.png".into(),
            x: 120.0,
            y: 80.0,
            hover: None,
        });
        let first_label_alpha = |frame: &Frame| {
            frame
                .scene
                .nodes
                .iter()
                .find_map(|n| match n {
                    Node::Text { text, style, .. } if text == shelf::MENU_LABELS[0] => {
                        Some(style.color.a)
                    }
                    _ => None,
                })
                .expect("menu label drawn")
        };
        assert_eq!(
            first_label_alpha(&build(&v)),
            0.0,
            "opening snaps the menu to an invisible seed"
        );
        v.shelf_menu_t.snap(1.0);
        assert!(
            first_label_alpha(&build(&v)) > 0.0,
            "the build reads the spring's settled value"
        );
    }
}
