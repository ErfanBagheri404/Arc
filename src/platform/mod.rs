//! Platform layer: the only place allowed to touch Win32 / D3D / DirectWrite.
//!
//! Contract consumed by `app`:
//! - [`window::Overlay`] owns the HWND, placement, DPI, and click-through policy.
//! - [`render::Renderer`] owns the D3D/DirectComposition/D2D device chain and
//!   replays a [`crate::core::scene::Frame`] onto it.
//!
//! Both are created against the same HWND: window first, then renderer.

pub mod appicon;
pub mod crash;
pub mod dpi;
pub mod drop;
pub mod glyphs;
pub mod guard;
pub mod input;
pub mod registry;
pub mod render;
pub mod settings_window;
pub mod tray;
pub mod window;

// Re-exports consumed by `app`; see the note on the core barrel about
// `allow(unused_imports)`.
#[allow(unused_imports)]
pub use dpi::Dpi;
pub use render::Renderer;
pub use window::Overlay;

/// Input/notification events the window layer hands to `app` each pump.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Hotkey toggled the island (Ctrl+Shift+A by default).
    ToggleIsland,
    /// Ctrl+Shift+Z: hide the island, or force it visible everywhere (even
    /// over a fullscreen app). Sticky until pressed again.
    ToggleVisibility,
    /// Ctrl+Shift+V: run the zero-shot VLM over the clipboard text — the text
    /// entry point the "hey arc" voice path will feed once speech is wired.
    AskVlm,
    /// Cursor moved over the window (window-space px, plus time-since-enter).
    CursorMoved {
        x: f32,
        y: f32,
    },
    /// Cursor left the window.
    CursorLeft,
    /// Vertical wheel over the window, in signed notches (120 = one detent).
    /// `x` is the cursor's window-space x, so two-column tabs can route the
    /// scroll to the column under the pointer.
    Wheel {
        delta: i32,
        x: f32,
        y: f32,
    },
    /// Left button went down at this point (slider drags latch here; the
    /// click itself still fires on release).
    LeftDown {
        x: f32,
        y: f32,
    },
    LeftClick {
        x: f32,
        y: f32,
    },
    RightClick {
        x: f32,
        y: f32,
    },
    /// Display/DPI/window-placement change; renderer must resize.
    Resized {
        width: u32,
        height: u32,
    },
    /// Files dropped onto the island (from the OLE drop target).
    FilesDropped {
        paths: Vec<String>,
    },
    /// A file drag entered the island: open the panel onto the Shelf now, so
    /// the drop lands on a visible target.
    DragEnter,
    /// That drag left without dropping.
    DragLeave,
    /// A key swallowed by the typing relay while the timer's digits are being
    /// edited, as a Win32 virtual-key code (`VK_*`). Nothing else gets one:
    /// the island is `WS_EX_NOACTIVATE`, so it never owns focus.
    Key {
        vk: u32,
    },
    /// Foreground window became fullscreen on our monitor → hide.
    FullscreenEnter,
    FullscreenExit,
    /// Ask for a repaint (state changed, or a service published data).
    Redraw,
    /// Tray "Settings…" picked: expand the island and land on the Settings tab.
    OpenSettings,
    /// A process put a new sequence on the clipboard. Our `WM_CLIPBOARDUPDATE`
    /// carrier: it both wakes `clipboard`'s sleep and breaks the app loop's
    /// `wait_for_input` park, so a copy is seen on the very next pump.
    ClipboardChange,
    Quit,
}
