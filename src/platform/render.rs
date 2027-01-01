//! DirectComposition/D3D11 renderer with a safe degraded mode.
//!
//! The renderer owns the GPU objects, but never owns application state. A device
//! failure is non-fatal: counters continue working and the window remains usable.
//!
//! Contract (do not change without updating `app::run`):
//! - `new(hwnd)` once, after the window exists.
//! - `resize(physical_w, physical_h)` whenever the island geometry changes.
//! - `present(frame, dpi_scale, dt_seconds, body_offset_x, sync)` exactly once per
//!   frame the app loop asks for; the renderer must not present on its own.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;

/// Frame-draw probe counter (temporary): every 30th frame logs its pixels.
use std::os::windows::ffi::OsStrExt;
use windows::core::{Error, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_ALTERNATE, D2D1_FILL_MODE_WINDING, D2D1_GRADIENT_STOP,
    D2D1_BORDER_MODE_HARD, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1CreateFactory, ID2D1Bitmap, ID2D1Bitmap1, ID2D1DeviceContext,
    ID2D1Factory, ID2D1Factory1, ID2D1Geometry, ID2D1GeometrySink, ID2D1Image, ID2D1Layer,
    ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID,
    D2D1_DEVICE_CONTEXT_OPTIONS, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_PROPERTY_TYPE_ENUM, D2D1_PROPERTY_TYPE_FLOAT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteTextFormat,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICFormatConverter,
    IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::SHCreateMemStream;

use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, IDXGISwapChain2, IDXGISwapChain3,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows_numerics::Matrix3x2;

use crate::core::geom::{notch_metrics, squircle_segments, CornerRadii, Rect, Rgba};
use crate::core::imagedb;
use crate::core::scene::{Align, Frame, ImageHandle, Node, TextStyle, Weight};

/// Runtime counters for the debug overlay and the release perf gate
/// (idle presents must be 0; see docs/05-ARCHITECTURE.md §9).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PerfProbe {
    /// Frames handed to `present` since start.
    pub presents: u64,
    /// Nodes in the last presented frame.
    pub last_node_count: usize,
    /// Rolling average frame time in milliseconds, or `None` when nothing animated.
    pub avg_frame_ms: Option<f32>,
}

pub static DBG_WALK_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_TEXT_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_TEXT_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_TEXT_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// TEMP DEBUG: renderer-internal stage timings (acquire / draw / Present).
pub static DBG_NODES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_ACQ_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_ENDDRAW_US: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static DBG_RS_PRESENT_US: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Cache key for a DirectWrite text format. Sizes are stored as bits so two sizes
/// 12 and 12.0000001 do not collide through float equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    size_bits: u32,
    weight: i32,
    tabular: bool,
    mono: bool,
    align: u8,
}

/// D2D renders onto a premultiplied surface, so a brush colour must be
/// premultiplied by its own alpha against black — which is exactly
/// `(r*a, g*a, b*a, a)`.
fn color_key(color: &D2D1_COLOR_F) -> [u32; 4] {
    [
        color.r.to_bits(),
        color.g.to_bits(),
        color.b.to_bits(),
        color.a.to_bits(),
    ]
}

/// Identity of a filled outline: rect bits, radius bits, and a tag so a glyph
/// and a squircle that happen to share a rect never collide in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GeomKey([u32; 9]);

fn geometry_key(rect: &Rect, radii: &CornerRadii, tag: u32) -> GeomKey {
    GeomKey([
        rect.x.to_bits(),
        rect.y.to_bits(),
        rect.w.to_bits(),
        rect.h.to_bits(),
        radii.top_left.to_bits(),
        radii.top_right.to_bits(),
        radii.bottom_right.to_bits(),
        radii.bottom_left.to_bits(),
        tag,
    ])
}

fn premultiply(c: Rgba) -> D2D1_COLOR_F {
    let c = c.clamped();
    D2D1_COLOR_F {
        r: c.r * c.a,
        g: c.g * c.a,
        b: c.b * c.a,
        a: c.a,
    }
}

fn clamp_progress(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn wide(value: &str) -> Vec<u16> {
    // PCWSTR and friends are null-terminated; without the NUL the callee reads
    // past the end and every CreateTextFormat / DrawText gets garbage.
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn format_key(style: &TextStyle) -> FormatKey {
    let weight = match style.weight {
        Weight::Regular => DWRITE_FONT_WEIGHT_REGULAR.0,
        Weight::Semibold => DWRITE_FONT_WEIGHT_SEMI_BOLD.0,
        Weight::Bold => DWRITE_FONT_WEIGHT_BOLD.0,
    };
    FormatKey {
        size_bits: style.size.max(0.0).to_bits(),
        weight,
        tabular: style.tabular,
        mono: style.mono,
        // Alignment is baked into the IDWriteTextFormat at creation time, so a
        // centred run that hits a cached leading format silently renders flush
        // left — the key has to carry it or the cache returns the wrong one.
        align: match style.align {
            Align::Start => 0,
            Align::Center => 1,
            Align::End => 2,
        },
    }
}

// The point each of the four corner segments departs from.
/// start of the matching segment in [`squircle_segments`], or the outline closes
/// with visible kinks between corners.
fn corner_start(rect: &Rect, radii: CornerRadii, index: usize) -> (f32, f32) {
    // A negative top radius is the concave wing, which flares OUTSIDE the body.
    // NOW TL-first order: index 0 is the TL wing (preceded by the top edge),
    // then BL, BR, TR wing last.
    // `notch_metrics` is the one source of truth for that geometry.
    if radii.top_left < 0.0 || radii.top_right < 0.0 {
        let (body_l, body_r, bl, br, wl, wr) = notch_metrics(rect, radii);
        return match index {
            // TL wing tip: the ear tip is OUTSIDE the body, at the frame's
            // left top corner. `corner_start` pins segment 0 there, so the
            // straight edge starts from the tip, not from the body's corner.
            0 => (body_l - wl, rect.y),
            1 => (body_l, rect.max_y() - bl),
            2 => (body_r - br, rect.max_y()),
            _ => (body_r, rect.y + wr),
        };
    }
    match index {
        0 => (rect.x + radii.top_left, rect.y),
        1 => (rect.x, rect.max_y() - radii.bottom_left),
        2 => (rect.max_x() - radii.bottom_right, rect.max_y()),
        _ => (rect.max_x(), rect.y + radii.top_right),
    }
}

/// One operation of a squircle outline, as data. `fill_squircle` replays this
/// against a Direct2D geometry sink; keeping it as a value lets a test pin the
/// path's shape (one continuous figure) without a GPU.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OutlineStep {
    Begin((f32, f32)),
    Line((f32, f32)),
    Bezier((f32, f32), (f32, f32), (f32, f32)),
    End,
}

/// Walk the four corner curves as ONE figure: open at the first corner, join each
/// curve to the next with a straight edge, close along the last edge.
///
/// Emitting a figure per corner instead fills four leaf-shaped slivers, which is
/// how the island once rendered as nothing at all.
fn outline_steps(rect: &Rect, radii: CornerRadii) -> Vec<OutlineStep> {
    let mut steps = Vec::with_capacity(6);
    steps.push(OutlineStep::Begin(corner_start(rect, radii, 0)));
    for (index, seg) in squircle_segments(rect, radii.clamped(rect.w, rect.h))
        .iter()
        .enumerate()
    {
        if index > 0 {
            steps.push(OutlineStep::Line(corner_start(rect, radii, index)));
        }
        steps.push(OutlineStep::Bezier(seg.c1, seg.c2, seg.to));
    }
    steps.push(OutlineStep::End);
    steps
}

/// Shrink a shape toward its own interior by `by`. Rounded corners lose the same
/// radius they move in, so a band offset off the edge keeps following small
/// arcs instead of cutting the corner square. Negative radii (notch ears) lose
/// wing depth the same way.
fn inset_squircle(rect: Rect, radii: CornerRadii, by: f32) -> Option<(Rect, CornerRadii)> {
    let inset = Rect::new(
        rect.x + by,
        rect.y + by,
        rect.w - by * 2.0,
        rect.h - by * 2.0,
    );
    if inset.w <= 0.0 || inset.h <= 0.0 {
        return None;
    }
    let inward = |r: f32| {
        if r < 0.0 {
            (r + by).min(0.0)
        } else {
            (r - by).max(0.0)
        }
    };
    let shrunk = CornerRadii {
        top_left: inward(radii.top_left),
        top_right: inward(radii.top_right),
        bottom_right: inward(radii.bottom_right),
        bottom_left: inward(radii.bottom_left),
    };
    Some((inset, shrunk.clamped(inset.w, inset.h)))
}

fn push_outline(sink: &ID2D1GeometrySink, rect: Rect, radii: CornerRadii) {
    for step in outline_steps(&rect, radii) {
        match step {
            OutlineStep::Begin(p) => unsafe {
                sink.BeginFigure(point(p), D2D1_FIGURE_BEGIN_FILLED)
            },
            OutlineStep::Line(p) => unsafe { sink.AddLine(point(p)) },
            OutlineStep::Bezier(c1, c2, to) => unsafe {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: point(c1),
                    point2: point(c2),
                    point3: point(to),
                })
            },
            OutlineStep::End => unsafe { sink.EndFigure(D2D1_FIGURE_END_CLOSED) },
        }
    }
}

/// Names the failing chain step in the log. A silent `Err` here means an invisible
/// island with no clue why, which is the one failure mode that cannot be debugged
/// from the outside.
macro_rules! step {
    ($what:literal, $expr:expr) => {
        match $expr {
            Ok(value) => value,
            Err(error) => {
                log::error!("arc: GPU step {} failed: {error}", $what);
                return Err(error);
            }
        }
    };
}

/// Bind a Direct2D render target to the swapchain's current back buffer.
///
/// Flip-model swapchains require every reference to a back buffer to be released
/// before `Present`, or the buffers cannot rotate: `Present` still returns `S_OK`
/// and the composition silently never updates. Holding one render target for the
/// life of the window is therefore a no-op bug, so the target is acquired before
/// drawing and dropped before presenting.
/// Replays a scene onto the overlay's swapchain.
pub struct Renderer {
    hwnd: HWND,
    width: u32,
    height: u32,
    swapchain: Option<IDXGISwapChain1>,
    dcomp: Option<IDCompositionDevice>,
    dcomp_target: Option<IDCompositionTarget>,
    visual: Option<IDCompositionVisual>,
    d2d_factory: Option<ID2D1Factory>,
    dwrite: Option<IDWriteFactory>,
    /// Keeps the D3D device (and the whole D3D feature level chain that
    /// created the swapchain) alive for the renderer's lifetime. Dropping it
    /// mid-session releases the device's last reference and every later
    /// `Present` silently re-creates it: that re-create is the ~26 ms stall
    /// seen mid-morph.
    d3d_device: Option<ID3D11Device>,
    /// Collection holding the bundled proportional face. `None` when the
    /// asset is missing or the font stack could not be built; the family
    /// chain then falls through to the system fonts.
    font_collection: Option<IDWriteFontCollection>,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    /// Device bitmaps already built from their WIC sources. Rebuilding one per
    /// frame was the morph's biggest cost: `CreateBitmapFromWicBitmap` copies
    /// and converts the whole image inside `EndDraw`, ~11 ms for the demo art.
    bitmaps: HashMap<ImageHandle, ID2D1Bitmap>,
    /// The one D2D device context every frame draws through. Targets made by
    /// `CreateDxgiSurfaceRenderTarget` are target-bound: a bitmap or brush
    /// minted on one fails on the next frame with "the resource was realized
    /// on the wrong render target", the whole `EndDraw` aborts and the island
    /// never appears. A device context mints device-level brushes and bitmaps
    /// that are valid for the session, and binding a frame is `SetTarget` on a
    /// fresh back-buffer bitmap instead of building a target per frame.
    dc: Option<ID2D1DeviceContext>,
    /// Back-buffer bitmap currently bound as `dc`'s target. `SetTarget` does
    /// not keep it alive; this field does.
    frame_bitmap: Option<ID2D1Bitmap1>,
    /// Handle signalled when the chain can take another frame. Waited on once
    /// per `present`; it *is* the display-rate pacing.
    latency_wait: windows::Win32::Foundation::HANDLE,
    /// When the last frame was presented; the first frame after an idle gap
    /// skips the latency wait (see `present`).
    last_present: std::time::Instant,
    /// WIC factory, built lazily on the first image draw. `None` until then, and
    /// permanently `None` if the platform has no imaging stack.
    wic: Option<IWICImagingFactory>,
    /// CPU-side decode cache, keyed by the handle `ui` interned the bytes under.
    /// Holds the converted 32bpp source, not a GPU bitmap: the render target is
    /// rebuilt from the swapchain every frame, so a device bitmap cached across
    /// frames lands in the wrong resource domain. `None` is a cached *failure* —
    /// a handle that failed once must not be re-decoded every frame.
    images: HashMap<ImageHandle, Option<IWICFormatConverter>>,
    /// Solid brushes keyed by the exact bits of the premultiplied colour. A
    /// brush is device-dependent, not target-dependent, so one outlives every
    /// per-frame render target the swapchain hands us. Creating one per node
    /// per frame was the idle burn: a 40 px pill cost ~20 ms of CPU a second.
    /// Animated fades mint new colours every frame, so the map is dropped
    /// wholesale once it grows past `64` rather than leaking.
    brushes: HashMap<[u32; 4], ID2D1SolidColorBrush>,
    /// Filled path geometries keyed by the exact shape that produced them. A
    /// committed geometry cannot be re-`Open`ed, so the only way to avoid
    /// rebuilding an unchanged outline every frame is to keep the finished
    /// geometry and `FillGeometry` it directly. Animating shapes miss (correct,
    /// they changed); every static node in the scene hits.
    geom_cache: HashMap<GeomKey, ID2D1PathGeometry>,
    /// Per-factory stroke style with round caps/join (17 px glyph line weight).
    stroke_style: Option<ID2D1StrokeStyle>,
    /// Scratch UTF-16 buffer for text runs: cleared per draw, never reallocated.
    scratch_utf16: Vec<u16>,
    probe: PerfProbe,
    /// True when the GPU chain could not be built (RDP, no GPU, CI). Everything
    /// except drawing still works, so the app runs and tests pass anywhere.
    degraded: bool,
    /// Set once the device is lost; drawing stops but counters keep counting.
    dead: bool,
    warned: bool,
}

impl Renderer {
    /// Build the device chain against `hwnd`. Always `Some`: a machine without a
    /// usable GPU gets a degraded renderer rather than a failed app.
    pub fn new(hwnd: NonNull<c_void>) -> Option<Self> {
        let mut renderer = Self {
            hwnd: HWND(hwnd.as_ptr()),
            width: 1,
            height: 1,
            swapchain: None,
            dcomp: None,
            dcomp_target: None,
            visual: None,
            d2d_factory: None,
            dwrite: None,
            d3d_device: None,
            font_collection: None,
            formats: HashMap::new(),
            bitmaps: HashMap::new(),
            dc: None,
            frame_bitmap: None,
            latency_wait: windows::Win32::Foundation::HANDLE::default(),
            last_present: std::time::Instant::now(),
            wic: None,
            images: HashMap::new(),
            brushes: HashMap::new(),
            geom_cache: HashMap::new(),
            stroke_style: None,
            scratch_utf16: Vec::with_capacity(64),
            probe: PerfProbe::default(),
            degraded: true,
            dead: false,
            warned: false,
        };
        renderer.rebuild(1, 1);
        Some(renderer)
    }

    fn rebuild(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        self.release_chain();
        if let Err(error) = self.build_chain() {
            self.degraded = true;
            if !self.warned {
                log::error!("arc: GPU chain unavailable, running without drawing ({error})");
                self.warned = true;
            }
        } else {
            self.degraded = false;
        }
    }

    /// Drop every GPU object. Reused by `Drop`, so it must tolerate being called
    /// on a half-built renderer.
    fn release_chain(&mut self) {
        if !self.latency_wait.is_invalid() {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.latency_wait) };
            self.latency_wait = windows::Win32::Foundation::HANDLE::default();
        }
        self.bitmaps.clear();
        self.frame_bitmap = None;
        self.dc = None;
        self.swapchain = None;
        self.visual = None;
        self.dcomp_target = None;
        self.dcomp = None;
        self.d2d_factory = None;
        self.formats.clear();
        self.geom_cache.clear();
        self.stroke_style = None;
    }

    fn build_chain(&mut self) -> windows::core::Result<()> {
        let mut device = None;
        let mut level = D3D_FEATURE_LEVEL(0);
        let mut context = None;
        // Hardware first; WARP keeps the app alive on machines with no usable GPU
        // driver, which is what makes this path safe in CI and over RDP.
        let attempt = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        crate::app::dbg_spawn_log(&format!("D3D hw_ok={} level={}", attempt.is_ok(), level.0));
        if attempt.is_err() {
            device = None;
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    Some(&mut level),
                    Some(&mut context),
                )?;
            }
        }
        let device = device.ok_or(Error::from_thread())?;
        let dxgi: IDXGIDevice = step!("IDXGIDevice", device.cast());
        let adapter = step!("GetAdapter", unsafe { dxgi.GetAdapter() });
        if let Ok(desc) = unsafe { adapter.GetDesc() } {
            let name: String = desc
                .Description
                .iter()
                .take_while(|c| **c != 0)
                .map(|c| char::from_u32(*c as u32).unwrap_or('?'))
                .collect();
            crate::app::dbg_spawn_log(&format!("adapter {name}"));
        }
        let factory: IDXGIFactory2 = step!("IDXGIFactory2", unsafe { adapter.GetParent() });

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: self.width,
            Height: self.height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: BOOL(0),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            // Two buffers: each back buffer carries its own Direct2D glyph
            // cache, so every extra buffer is another full re-rasterisation of
            // the panel's text on the first morph frame that reaches it.
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            // A waitable latency object is the only way to pace frames to the
            // display without a timer: `thread::sleep` rounds up to the 15.6 ms
            // system tick, and `Present(0)` alone free-runs at ~180 fps.
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
        };
        let swapchain = step!("CreateSwapChainForComposition", unsafe {
            factory.CreateSwapChainForComposition(&device, &desc, None)
        });
        // The composition surface is sampled by DComp, so a queued frame
        // must not sit in the back buffer longer than one present, and
        // the chain must never report lost just because we asked it to.
        // Explicit sRGB rather than the driver's default (risks T3).
        if let Ok(swapchain3) = swapchain.cast::<IDXGISwapChain3>() {
            let _ = unsafe { swapchain3.SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709) };
        }
        // One frame in flight, waited on explicitly before each draw.
        if let Ok(chain2) = swapchain.cast::<IDXGISwapChain2>() {
            let _ = unsafe { chain2.SetMaximumFrameLatency(1) };
            self.latency_wait = unsafe { chain2.GetFrameLatencyWaitableObject() };
        }

        let dcomp: IDCompositionDevice = step!("DCompositionCreateDevice", unsafe {
            DCompositionCreateDevice(&dxgi)
        });
        let dcomp_target = step!("CreateTargetForHwnd", unsafe {
            dcomp.CreateTargetForHwnd(self.hwnd, true)
        });
        let visual = step!("CreateVisual", unsafe { dcomp.CreateVisual() });
        unsafe {
            visual.SetContent(&swapchain)?;
            dcomp_target.SetRoot(Some(&visual))?;
            dcomp.Commit()?;
        }

        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        // One device context owns the frame target and every device-level
        // bitmap and brush (see `dc`).
        self.dc = d2d
            .cast::<ID2D1Factory1>()
            .ok()
            .and_then(|factory| unsafe { factory.CreateDevice(&dxgi).ok() })
            .and_then(|device| unsafe {
                device
                    .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS(0))
                    .ok()
            });
        self.bitmaps.clear();
        self.frame_bitmap = None;
        let dwrite: IDWriteFactory = step!("DWriteCreateFactory", unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
        });

        // Inter, bundled (OFL): Apple's SF faces ship under a licence that
        // forbids redistribution, so the stack's reference font is a
        // stand-in. Held in its own collection rather than registered with
        // the system, so nothing leaks outside this process.
        let font_collection = dwrite
            .cast::<IDWriteFactory5>()
            .ok()
            .and_then(|f| bundled_collection(&f));

        self.font_collection = font_collection;
        self.swapchain = Some(swapchain);
        self.dcomp = Some(dcomp);
        self.dcomp_target = Some(dcomp_target);
        self.visual = Some(visual);
        let stroke_style = unsafe {
            d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 2.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )
        };
        self.stroke_style = stroke_style.ok();
        self.d2d_factory = Some(d2d);
        self.dwrite = Some(dwrite);
        self.d3d_device = Some(device);
        Ok(())
    }

    /// Resize the back buffers for a new size. Idempotent for an unchanged size.
    ///
    /// `ResizeBuffers` on the live swapchain, never a device rebuild: the
    /// island animates its size every frame while it morphs, and tearing down
    /// the D3D device, the composition visual and the DComp target that often
    /// is what makes the morph flicker. Nothing here needs the device recreated.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height && !self.degraded {
            return;
        }
        self.width = width;
        self.height = height;
        // No chain yet (or a degraded one): a full build is the only path.
        let Some(swapchain) = self.swapchain.clone() else {
            self.rebuild(width, height);
            return;
        };
        // The bound target bitmap must go before `ResizeBuffers`; brushes,
        // bitmaps and geometries are device- or factory-level and survive.
        self.unbind_frame();
        // SAFETY: our own swapchain; no buffer references are outstanding.
        // ResizeBuffers requires the flags the chain was created with:
        // dropping FRAME_LATENCY_WAITABLE_OBJECT here fails with
        // DXGI_ERROR_INVALID_CALL, and the old rebuild path left the window
        // blank white after maximize/restore.
        let resized = unsafe {
            swapchain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
            )
        };
        if let Err(error) = resized {
            log::warn!("arc: ResizeBuffers failed ({error}); rebuilding the chain");
            // A failed resize can leave the chain unusable; rebuild once.
            self.rebuild(width, height);
        }
    }

    /// Bind back buffer `index` to the device context and hand back the
    /// target to draw through. The context survives across frames; only the
    /// target bitmap is per frame, and `SetTarget` is a pointer swap instead
    /// of building a render target (which would invalidate every cached
    /// brush and bitmap with it).
    fn bind_frame(&mut self, index: u32, scale: f32) -> Option<ID2D1RenderTarget> {
        let (dc, swapchain) = (self.dc.clone()?, self.swapchain.clone()?);
        let surface: IDXGISurface = unsafe { swapchain.GetBuffer(index) }.ok()?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // The scene is authored in DIPs, the back buffer is physical
            // pixels. Reporting the real DPI is what makes 185 DIPs land on
            // 231 px, so the island is centred and sharp instead of
            // top-left pinned and undersized.
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let bitmap = unsafe { dc.CreateBitmapFromDxgiSurface(&surface, Some(&props)) }.ok()?;
        unsafe { dc.SetTarget(&bitmap) };
        // The context keeps its own DPI (96 by default) and does NOT adopt the
        // target bitmap's: without this the whole scene renders at 96 DPI in a
        // buffer sized for 96*scale, so the island comes out 0.8x too small and
        // pinned toward the top-left instead of centred.
        unsafe { dc.SetDpi(96.0 * scale, 96.0 * scale) };
        self.frame_bitmap = Some(bitmap);
        dc.cast::<ID2D1RenderTarget>().ok()
    }

    /// Release the back buffer before the chain rotates or resizes.
    fn unbind_frame(&mut self) {
        if let Some(dc) = &self.dc {
            unsafe { dc.SetTarget(None) };
        }
        self.frame_bitmap = None;
    }

    /// Draw one frame and present it.
    ///
    /// `offset_x` shifts the whole scene right, in logical units. The window is
    /// a fixed frame (see `app::run`), so the morphing island is *centred* by
    /// translating the scene instead of resizing the HWND — a `SetWindowPos` +
    /// `ResizeBuffers` every animating frame is what made the expand stutter.
    pub fn present(
        &mut self,
        frame: &Frame,
        scale: f32,
        dt: f32,
        offset_x: f32,
        offset_y: f32,
        sync: bool,
    ) {
        let _ = (
            DBG_ACQ_US.load(std::sync::atomic::Ordering::Relaxed),
            DBG_ENDDRAW_US.load(std::sync::atomic::Ordering::Relaxed),
            DBG_RS_PRESENT_US.load(std::sync::atomic::Ordering::Relaxed),
        );
        self.probe.presents = self.probe.presents.saturating_add(1);
        self.probe.last_node_count = frame.scene.count();
        DBG_NODES.store(
            self.probe.last_node_count,
            std::sync::atomic::Ordering::Relaxed,
        );
        let ms = dt.max(0.0) * 1000.0;
        self.probe.avg_frame_ms = Some(match self.probe.avg_frame_ms {
            Some(prev) => prev * 0.9 + ms * 0.1,
            None => ms,
        });

        if self.degraded || self.dead {
            return;
        }
        // Release the previous frame's back buffer *before* touching the
        // swapchain: a flip-model buffer cannot rotate while a reference is
        // alive.
        let Some(swapchain) = self.swapchain.clone() else {
            return;
        };
        self.unbind_frame();
        // Block until the chain has room for this frame. Returns at the next
        // composition pass, so the loop runs at the display's rate instead of
        // as fast as D2D can draw. 200 ms guards a wedged compositor.
        //
        // The first frame of a morph does NOT wait: after an idle gap DWM has
        // stopped compositing this surface, so the waitable object stays
        // unsignalled for ~25 ms and the morph opened with a visible hitch.
        // Three back buffers mean the frame can be queued immediately, and the
        // loop's own `frame_clock` sleep keeps it from free-running.
        // Bounded to a couple of refresh periods. The waitable object only
        // signals on a composition pass, and DWM is free to skip this surface
        // for far longer than a frame — an unbounded wait then blocks the loop
        // for 80 ms mid-morph, which is the hitch the user sees. The loop's own
        // `frame_clock` sleep is the real pacer; this only stops the chain from
        // building a backlog.
        if !self.latency_wait.is_invalid() {
            let _ = unsafe {
                windows::Win32::System::Threading::WaitForSingleObject(self.latency_wait, 2)
            };
        }
        self.last_present = std::time::Instant::now();
        let dbg_a0 = std::time::Instant::now();
        // Bind this frame's back buffer. Only the target bitmap is per frame;
        // the context, its brushes and its bitmaps are device-level and live
        // for the session.
        let index = match swapchain.cast::<IDXGISwapChain3>() {
            Ok(chain3) => unsafe { chain3.GetCurrentBackBufferIndex() },
            Err(_) => 0,
        };
        let target = match self.bind_frame(index, scale) {
            Some(target) => target,
            None => {
                log::error!("arc: could not bind the back buffer to the device context");
                self.degraded = true;
                return;
            }
        };

        DBG_ACQ_US.store(
            dbg_a0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        let dbg_b0 = std::time::Instant::now();
        unsafe { target.BeginDraw() };
        // Transparent (alpha) targets cannot use ClearType: D2D silently falls
        // back to a per-run intermediate surface, which is what made every
        // DrawText cost ~190 us. Grayscale is both legal and the fast path.
        unsafe { target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        if offset_x != 0.0 || offset_y != 0.0 {
            unsafe { target.SetTransform(&Matrix3x2::translation(offset_x, offset_y)) };
        }
        unsafe {
            // Transparent clear every frame: the body is drawn at alpha 1 and
            // everything outside it must stay see-through.
            let transparent = D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            };
            target.Clear(Some(&transparent));
        }
        let dbg_w0 = std::time::Instant::now();
        if std::env::var("ARC_DBG_EMPTY").is_err() {
            // Walk only the top-level nodes here: `draw_node` recurses into
            // Group and Clip children itself (the latter under its clip).
            // `Scene::walk` also descends, which painted every nested child a
            // second time unclipped — e.g. a clipped gauge filled the whole
            // body.
            for node in &frame.scene.nodes {
                self.draw_node(&target, node);
            }
        }
        DBG_WALK_US.store(
            dbg_w0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        let drawn = unsafe { target.EndDraw(None, None) };
        // Release the back buffer before presenting; see `acquire_target`.
        drop(target);
        if let Err(error) = drawn {
            let code = error.code();
            log::error!("arc: draw failed ({error})");
            if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
                self.dead = true;
            }
            return;
        }

        // Sync interval 1 only while a spring is live: that is what keeps the
        // morph tear-free. An idle frame (the pet's 5 Hz loop) must NOT wait for
        // a vblank — blocking there cost ~28 ms per repaint, ~25 % of a core,
        // for a 40 px pill nobody is interacting with. Sync 0 returns as soon as
        // the buffer is queued, and the loop's own pacing is the frame clock.
        let interval = u32::from(sync);
        DBG_ENDDRAW_US.store(
            dbg_b0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        let dbg_p0 = std::time::Instant::now();
        let result = unsafe { swapchain.Present(interval, Default::default()) };
        DBG_RS_PRESENT_US.store(
            dbg_p0.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        if !result.is_ok() {
            log::warn!("arc: Present failed: {result:?} (0x{:08X})", result.0);
        }
        if result == DXGI_ERROR_DEVICE_REMOVED || result == DXGI_ERROR_DEVICE_RESET {
            log::error!("arc: device lost while presenting");
            self.dead = true;
        }
    }

    fn draw_node(&mut self, target: &ID2D1RenderTarget, node: &Node) {
        // TEMP MEASUREMENT: node-class isolation for the EndDraw stall.
        // ARC_DBG_NODESKIP is a bitmask: 1=RoundRect/Bar, 2=Text, 4=Image, 8=Sprite,
        // 32=Arc, 64=Glyph, 128=Group.
        let skip: u32 = std::env::var("ARC_DBG_NODESKIP")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let class = match node {
            Node::RoundRect { .. }
            | Node::RoundRectStroke { .. }
            | Node::Bar { .. }
            | Node::EdgeGradient { .. } => 1,
            Node::GradientFill { .. } => 1,
            Node::Text { .. } => 2,
            Node::Image { .. } => 4,
            Node::Frame { .. } => 4,
            Node::Sprite { .. } => 8,
            Node::Arc { .. } => 32,
            Node::Glyph { .. } => 64,
            Node::Group { .. } | Node::Clip { .. } => 128,
        };
        if skip & class != 0 {
            return;
        }
        match node {
            Node::RoundRect { rect, radii, fill } => {
                self.fill_squircle(target, *rect, *radii, *fill)
            }
            Node::RoundRectStroke {
                rect,
                radii,
                color,
                thickness,
            } => self.fill_squircle_ring(target, *rect, *radii, *color, *thickness),
            Node::EdgeGradient {
                rect,
                radii,
                thickness,
                angle,
                colors,
            } => self.fill_edge_gradient(target, *rect, *radii, *thickness, *angle, colors),
            Node::GradientFill {
                rect,
                radii,
                angle,
                colors,
            } => self.fill_gradient(target, *rect, *radii, *angle, colors),
            Node::Text { rect, text, style } => self.draw_text(target, *rect, text, style),
            Node::Image {
                rect,
                handle,
                radii,
                opacity,
                blur,
                cover,
            } => self.draw_image(target, *rect, *handle, *radii, *opacity, *blur, *cover),
            Node::Frame {
                rect,
                radii,
                bytes,
                opacity,
            } => self.draw_frame(target, *rect, *radii, bytes, *opacity),
            Node::Bar {
                rect,
                progress,
                track,
                fill,
                radii,
            } => {
                self.fill_squircle(target, *rect, *radii, *track);
                let progress = clamp_progress(*progress);
                if progress > 0.0 {
                    self.fill_squircle(
                        target,
                        Rect::new(rect.x, rect.y, rect.w * progress, rect.h),
                        *radii,
                        *fill,
                    );
                }
            }
            Node::Sprite {
                rect,
                handle,
                src,
                opacity,
            } => self.draw_sprite(target, *rect, *handle, *src, *opacity),
            Node::Glyph { rect, name, color } => self.fill_glyph(target, *rect, name, *color),
            Node::Arc {
                rect,
                progress,
                track,
                fill,
                thickness,
            } => self.fill_arc(target, *rect, *progress, *track, *fill, *thickness),
            Node::Group { children, .. } => {
                for child in children {
                    self.draw_node(target, child);
                }
            }
            Node::Clip { rect, children } => {
                // Clip to the reel's column: glyphs slide through it, and the
                // outgoing one must not spill into its neighbour.
                unsafe {
                    target.PushAxisAlignedClip(&to_rect(*rect), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
                };
                for child in children {
                    self.draw_node(target, child);
                }
                unsafe { target.PopAxisAlignedClip() };
            }
        }
    }

    /// Paint one named glyph as a filled path. Only the four transport names
    /// exist; an unknown name draws nothing (fail-visible would be a blob).
    fn fill_glyph(&mut self, target: &ID2D1RenderTarget, rect: Rect, name: &str, color: Rgba) {
        if color.a <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let Some(shapes) = glyph_shapes(name, &rect) else {
            return;
        };
        let Some(brush) = self.brush(target, color) else {
            return;
        };
        // One path for fills, one for strokes: a stroke is not a fill, and the
        // whole point of this split is that D2D widens a stroked figure itself
        // instead of us tessellating a band of triangles around every segment.
        let tag = glyph_tag(name);
        let mut stroke_w = 0.0f32;
        let fill = self.glyph_path(&rect, tag, &shapes, false);
        let stroke = self.glyph_path(&rect, tag | 0x8000, &shapes, true);
        for s in &shapes {
            if let GlyphShape::Stroke(_, _, w) = s {
                stroke_w = *w;
            }
        }
        if let Some(path) = fill {
            unsafe { target.FillGeometry(&path, &brush, None) };
        }
        if let Some(path) = stroke {
            unsafe { target.DrawGeometry(&path, &brush, stroke_w, self.stroke_style.as_ref()) };
        }
    }

    /// Cached path for one glyph: `stroke == false` collects the filled figures,
    /// `true` the stroked ones.
    fn glyph_path(
        &mut self,
        rect: &Rect,
        tag: u32,
        shapes: &[GlyphShape],
        stroke: bool,
    ) -> Option<ID2D1PathGeometry> {
        let key = geometry_key(rect, &CornerRadii::uniform(0.0), tag);
        if let Some(path) = self.cached_geometry(&key) {
            return Some(path);
        }
        let path = self.new_geometry()?;
        let sink = unsafe { path.Open() }.ok()?;
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for shape in shapes {
                let (pts, closed) = match shape {
                    GlyphShape::Fill(p) if !stroke && p.len() >= 3 => (p, true),
                    GlyphShape::Stroke(p, c, _) if stroke && p.len() >= 2 => (p, *c),
                    _ => continue,
                };
                sink.BeginFigure(p2(pts[0]), D2D1_FIGURE_BEGIN_FILLED);
                for p in &pts[1..] {
                    sink.AddLine(p2(*p));
                }
                sink.EndFigure(if closed {
                    D2D1_FIGURE_END_CLOSED
                } else {
                    D2D1_FIGURE_END_OPEN
                });
            }
            if sink.Close().is_err() {
                return None;
            }
        }
        self.cache_geometry(key, &path);
        Some(path)
    }

    /// A finished geometry for `key`, or `None` on a miss (caller builds it).
    ///
    /// A cache hit is already committed, so callers must `FillGeometry` it
    /// *without* `Open`ing it — re-opening a committed geometry is the E_INVALIDARG
    /// that made the pill vanish after its first frame.
    fn cached_geometry(&self, key: &GeomKey) -> Option<ID2D1PathGeometry> {
        self.geom_cache.get(key).cloned()
    }

    fn new_geometry(&mut self) -> Option<ID2D1PathGeometry> {
        let factory = self.d2d_factory.clone()?;
        unsafe { factory.CreatePathGeometry() }.ok()
    }

    /// Store a freshly built geometry. Dropped wholesale past the cap so an
    /// endlessly animating scene cannot grow the map without bound.
    fn cache_geometry(&mut self, key: GeomKey, path: &ID2D1PathGeometry) {
        if self.geom_cache.len() >= 128 {
            self.geom_cache.clear();
        }
        self.geom_cache.insert(key, path.clone());
    }

    /// A cached rounded-rect path. `tag` separates outline uses from filled
    /// shapes so a dashed stroke never inherits the fill geometry's style.
    fn squircle_geometry(
        &mut self,
        rect: Rect,
        radii: CornerRadii,
        tag: u32,
    ) -> Option<ID2D1PathGeometry> {
        let key = geometry_key(&rect, &radii, tag);
        if let Some(path) = self.cached_geometry(&key) {
            return Some(path);
        }
        let path = self.new_geometry()?;
        let Ok(sink) = (unsafe { path.Open() }) else {
            return None;
        };
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            for step in outline_steps(&rect, radii) {
                match step {
                    OutlineStep::Begin(p) => sink.BeginFigure(point(p), D2D1_FIGURE_BEGIN_FILLED),
                    OutlineStep::Line(p) => sink.AddLine(point(p)),
                    OutlineStep::Bezier(c1, c2, to) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                        point1: point(c1),
                        point2: point(c2),
                        point3: point(to),
                    }),
                    OutlineStep::End => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
                }
            }
            if sink.Close().is_err() {
                return None;
            }
        }
        self.cache_geometry(key, &path);
        Some(path)
    }

    /// A band `[outer, inner]` px inside the edge, built as two nested squircle
    /// outlines filled even-odd. Unlike a centered stroke, both contours carry
    /// the edge's own corner radii inward, so the glow follows a 2 px top arc
    /// just as closely as a 16 px capsule end.
    fn squircle_band_geometry(
        &mut self,
        rect: Rect,
        radii: CornerRadii,
        outer: f32,
        inner: f32,
    ) -> Option<ID2D1PathGeometry> {
        let (outer_rect, outer_radii) = inset_squircle(rect, radii, outer)?;
        let (inner_rect, inner_radii) = inset_squircle(rect, radii, inner)?;
        let path = self.new_geometry()?;
        let Ok(sink) = (unsafe { path.Open() }) else {
            return None;
        };
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
        }
        push_outline(&sink, outer_rect, outer_radii);
        push_outline(&sink, inner_rect, inner_radii);
        if unsafe { sink.Close() }.is_err() {
            return None;
        }
        Some(path)
    }

    fn fill_squircle(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        radii: CornerRadii,
        color: Rgba,
    ) {
        if color.a <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(target, color) else {
            return;
        };
        let key = geometry_key(&rect, &radii, 0);
        let path = if let Some(path) = self.cached_geometry(&key) {
            path
        } else {
            let Some(path) = self.new_geometry() else {
                return;
            };
            let Ok(sink) = (unsafe { path.Open() }) else {
                return;
            };
            unsafe {
                sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                for step in outline_steps(&rect, radii) {
                    match step {
                        OutlineStep::Begin(p) => {
                            sink.BeginFigure(point(p), D2D1_FIGURE_BEGIN_FILLED)
                        }
                        OutlineStep::Line(p) => sink.AddLine(point(p)),
                        OutlineStep::Bezier(c1, c2, to) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: point(c1),
                            point2: point(c2),
                            point3: point(to),
                        }),
                        OutlineStep::End => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
                    }
                }
                if sink.Close().is_err() {
                    return;
                }
            }
            self.cache_geometry(key, &path);
            path
        };
        unsafe { target.FillGeometry(&path, &brush, None) };
    }

    /// Paint a solid rounded outline hugging the silhouette, as a crisp band
    /// inside the edge. Unlike a centered stroke, the inner contour keeps the
    /// corner radius, so small arcs do not square off under the line width.
    fn fill_squircle_ring(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        radii: CornerRadii,
        color: Rgba,
        thickness: f32,
    ) {
        if color.a <= 0.0 || thickness <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let width = thickness.min(rect.w * 0.5).min(rect.h * 0.5);
        let Some(brush) = self.brush(target, color) else {
            return;
        };
        let Some(path) = self.squircle_band_geometry(rect, radii, 0.0, width) else {
            return;
        };
        unsafe { target.FillGeometry(&path, &brush, None) };
    }

    /// Linear gradient brush along `angle` across `rect`'s bounds, stops spread
    /// evenly. Shared by the edge aura and the interior shade.
    fn gradient_brush(
        &self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        angle: f32,
        colors: &[Rgba],
    ) -> Option<ID2D1LinearGradientBrush> {
        let stops: Vec<D2D1_GRADIENT_STOP> = colors
            .iter()
            .enumerate()
            .map(|(i, color)| D2D1_GRADIENT_STOP {
                position: i as f32 / (colors.len() - 1) as f32,
                color: premultiply(*color),
            })
            .collect();
        let collection = unsafe {
            target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        }
        .ok()?;
        let (cx, cy) = rect.center();
        let (dx, dy) = (angle.cos(), angle.sin());
        // Span the gradient edge to edge along its own axis. A diagonal reach
        // would compress every stop into the middle of a wide pill, washing the
        // ramp out (and starving the interior shade of its bottom stop).
        let reach = (rect.w * dx.abs() + rect.h * dy.abs()) * 0.5;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: point((cx - dx * reach, cy - dy * reach)),
            endPoint: point((cx + dx * reach, cy + dy * reach)),
        };
        unsafe { target.CreateLinearGradientBrush(&props, None, &collection) }.ok()
    }

    /// Squircle filled with a linear gradient; the interior counterpart to the
    /// edge aura, so the body can sit inside the light instead of beside it.
    fn fill_gradient(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        radii: CornerRadii,
        angle: f32,
        colors: &[Rgba],
    ) {
        if colors.len() < 2 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let Some(brush) = self.gradient_brush(target, rect, angle, colors) else {
            return;
        };
        let Some(path) = self.squircle_geometry(rect, radii, 0) else {
            return;
        };
        unsafe { target.FillGeometry(&path, &brush, None) };
    }

    /// Sentient's pill light: a gradient ring on the silhouette with a halo
    /// blooming inward from it. Both are bands inset from the same squircle, so
    /// the light follows each corner's own radius inward instead of a centered
    /// stroke whose width squares off arcs smaller than half the stroke.
    fn fill_edge_gradient(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        radii: CornerRadii,
        thickness: f32,
        angle: f32,
        colors: &[Rgba],
    ) {
        if colors.len() < 2 || thickness <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let radii = radii.clamped(rect.w, rect.h);
        let Some(body) = self.squircle_geometry(rect, radii, 0) else {
            return;
        };
        let Some(brush) = self.gradient_brush(target, rect, angle, colors) else {
            return;
        };
        let Ok(layer) = (unsafe { target.CreateLayer(None) }) else {
            return;
        };
        let Ok(mask) = body.cast::<ID2D1Geometry>() else {
            return;
        };
        let parameters = D2D1_LAYER_PARAMETERS {
            contentBounds: to_rect(rect),
            geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        // Halo profile: immediate ring, then four dimmer bands matching the old
        // stacked-stroke falloff. The last band is clamped to the pill's half
        // height so thin rows keep a valid inner contour.
        let ring = (thickness * 2.2).clamp(1.6, 5.0) * 0.5;
        let limit = (rect.w * 0.5).min(rect.h * 0.5) - 0.5;
        let reach = (thickness * 4.0 + 2.0).min(limit).max(ring + 0.01);
        let bands = [
            (ring.min(reach), 0.95),
            ((thickness * 1.1 + 0.75).min(reach), 0.47),
            ((thickness * 1.8 + 1.0).min(reach), 0.32),
            ((thickness * 2.75 + 1.5).min(reach), 0.19),
            (reach, 0.08),
        ];
        unsafe {
            target.PushLayer(&parameters, &layer);
            let mut outer = 0.0;
            for (inner, alpha) in bands {
                if inner <= outer {
                    continue;
                }
                let Some(band) = self.squircle_band_geometry(rect, radii, outer, inner) else {
                    continue;
                };
                brush.SetOpacity(alpha);
                target.FillGeometry(&band, &brush, None);
                outer = inner;
            }
            target.PopLayer();
        }
    }

    /// Paint a progress ring: an elliptical band hugging `rect`, with a dark
    /// track and a fill that runs from the top clockwise to `progress`.
    fn fill_arc(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        progress: f32,
        track: Rgba,
        fill: Rgba,
        thickness: f32,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 || thickness <= 0.0 {
            return;
        }
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let rx = (rect.w * 0.5 - thickness * 0.5).max(0.0);
        let ry = (rect.h * 0.5 - thickness * 0.5).max(0.0);
        let outer_rx = rx + thickness * 0.5;
        let outer_ry = ry + thickness * 0.5;
        let inner_rx = (rx - thickness * 0.5).max(0.0);
        let inner_ry = (ry - thickness * 0.5).max(0.0);
        const SEGS: usize = 48;
        // Track: full ring.
        if track.a > 0.0 {
            if let Some(brush) = self.brush(target, track) {
                if let Some(path) = self.new_geometry() {
                    if let Ok(sink) = unsafe { path.Open() } {
                        unsafe {
                            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                            // outer clockwise 0..2π
                            sink.BeginFigure(point((cx + outer_rx, cy)), D2D1_FIGURE_BEGIN_FILLED);
                            for i in 1..=SEGS {
                                let _a = (i as f32 / SEGS as f32) * std::f32::consts::TAU
                                    - std::f32::consts::FRAC_PI_2;
                                // start at top (-π/2), go clockwise => increasing angle
                                let th = -std::f32::consts::FRAC_PI_2
                                    + (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                                sink.AddLine(point((
                                    cx + outer_rx * th.cos(),
                                    cy + outer_ry * th.sin(),
                                )));
                            }
                            // inner clockwise-back 2π..0
                            for i in (0..=SEGS).rev() {
                                let th = -std::f32::consts::FRAC_PI_2
                                    + (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                                sink.AddLine(point((
                                    cx + inner_rx * th.cos(),
                                    cy + inner_ry * th.sin(),
                                )));
                            }
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            let _ = sink.Close();
                        }
                        unsafe { target.FillGeometry(&path, &brush, None) };
                    }
                }
            }
        }
        let progress = clamp_progress(progress);
        if progress <= 0.0 || fill.a <= 0.0 {
            return;
        }
        // Fill: partial ring from top clockwise.
        if let Some(brush) = self.brush(target, fill) {
            if let Some(path) = self.new_geometry() {
                if let Ok(sink) = unsafe { path.Open() } {
                    unsafe {
                        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                        let n = ((progress * SEGS as f32).round() as usize).clamp(1, SEGS);
                        sink.BeginFigure(
                            point((
                                cx + outer_rx * (-std::f32::consts::FRAC_PI_2).cos(),
                                cy + outer_ry * (-std::f32::consts::FRAC_PI_2).sin(),
                            )),
                            D2D1_FIGURE_BEGIN_FILLED,
                        );
                        for i in 1..=n {
                            let th = -std::f32::consts::FRAC_PI_2
                                + (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                            sink.AddLine(point((
                                cx + outer_rx * th.cos(),
                                cy + outer_ry * th.sin(),
                            )));
                        }
                        // inner back along the same span
                        for i in (0..=n).rev() {
                            let th = -std::f32::consts::FRAC_PI_2
                                + (i as f32 / SEGS as f32) * std::f32::consts::TAU;
                            sink.AddLine(point((
                                cx + inner_rx * th.cos(),
                                cy + inner_ry * th.sin(),
                            )));
                        }
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        let _ = sink.Close();
                    }
                    unsafe { target.FillGeometry(&path, &brush, None) };
                }
            }
        }
    }
    /// Decode `bytes` into a 32bpp premultiplied WIC source, cached by `handle`.
    /// initialises COM on the thread that calls `present`, so this does not.
    fn decoded(&mut self, handle: ImageHandle) -> Option<IWICFormatConverter> {
        if let Some(cached) = self.images.get(&handle) {
            return cached.clone();
        }
        let decoded = self.decode(handle);
        self.images.insert(handle, decoded.clone());
        decoded
    }

    fn decode(&mut self, handle: ImageHandle) -> Option<IWICFormatConverter> {
        let bytes = imagedb::bytes(handle)?;
        if bytes.is_empty() {
            return None;
        }
        if self.wic.is_none() {
            // Build it once. A machine with no imaging stack keeps `None` and the
            // placeholder fill, rather than retrying CoCreateInstance per frame.
            self.wic = unsafe {
                CoCreateInstance::<_, IWICImagingFactory>(
                    &CLSID_WICImagingFactory,
                    None,
                    CLSCTX_INPROC_SERVER,
                )
                .ok()
            };
        }
        let wic = self.wic.clone()?;
        unsafe {
            let stream = SHCreateMemStream(Some(&bytes))?;
            let decoder = wic
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let converter = wic.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None::<&IWICPalette>,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;
            Some(converter)
        }
    }

    /// Draw a decoded image, clipped to the same squircle outline the fills use so
    /// album art corners match the island's.
    fn draw_image(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        handle: ImageHandle,
        radii: CornerRadii,
        opacity: f32,
        blur: f32,
        cover: bool,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        // The placeholder must honour `opacity` like the bitmap path does:
        // `DrawBitmap` fades real art, but the failed/absent-cover rect here
        // used to paint at full strength, so a gray cover sat opaque through
        // the whole tab swap while everything around it dissolved.
        if opacity <= 0.0 {
            return;
        }
        let placeholder = Rgba::rgba(0.16, 0.16, 0.18, opacity.clamp(0.0, 1.0));
        let Some(_source) = self.decoded(handle) else {
            self.fill_squircle(target, rect, radii, placeholder);
            return;
        };
        let Some(bitmap) = self.bitmap_for(target, handle) else {
            self.fill_squircle(target, rect, radii, placeholder);
            return;
        };
        // Concave top ears flare outside `rect`: the mask layer below is
        // widened to the ear tips, so the bitmap has to be painted over that
        // same wider rect or the wings stay unfilled behind a backdrop image.
        // With no winged corners (`wl`/`wr` are zero) this is just `rect`.
        let (_, _, _, _, wl, wr) = notch_metrics(&rect, radii);
        let draw_rect = Rect {
            x: rect.x - wl,
            y: rect.y,
            w: rect.w + wl + wr,
            h: rect.h,
        };
        // Cover crops the source to the tile's aspect, so a wide picture fills
        // a square tile without stretching; the layer mask rounds the corners.
        let crop = if cover {
            let size = unsafe { bitmap.GetSize() };
            let (w, h) = (size.width, size.height);
            if w <= 0.0 || h <= 0.0 {
                None
            } else {
                let dest = draw_rect.w / draw_rect.h;
                let (sw, sh) = if w / h > dest {
                    (h * dest, h)
                } else {
                    (w, w / dest)
                };
                Some(D2D_RECT_F {
                    left: (w - sw) * 0.5,
                    top: (h - sh) * 0.5,
                    right: (w + sw) * 0.5,
                    bottom: (h + sh) * 0.5,
                })
            }
        } else {
            None
        };

        // Art is not a fill: a squircle mask needs a geometry layer, because a
        // bitmap draws as one opaque quad and the layer is what cuts its corners.
        let Some(factory) = self.d2d_factory.clone() else {
            return;
        };
        let Ok(path) = (unsafe { factory.CreatePathGeometry() }) else {
            return;
        };
        if let Ok(sink) = unsafe { path.Open() } {
            unsafe {
                sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                for step in outline_steps(&rect, radii) {
                    match step {
                        OutlineStep::Begin(p) => {
                            sink.BeginFigure(point(p), D2D1_FIGURE_BEGIN_FILLED)
                        }
                        OutlineStep::Line(p) => sink.AddLine(point(p)),
                        OutlineStep::Bezier(c1, c2, to) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: point(c1),
                            point2: point(c2),
                            point3: point(to),
                        }),
                        OutlineStep::End => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
                    }
                }
                let _ = sink.Close();
            }
        }

        let layer: Option<ID2D1Layer> = unsafe { target.CreateLayer(None).ok() };
        let Some(layer) = layer else {
            unsafe {
                target.DrawBitmap(
                    &bitmap,
                    Some(&to_rect(draw_rect)),
                    opacity.clamp(0.0, 1.0),
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    crop.as_ref().map(|c| c as *const _),
                )
            };
            return;
        };
        // Concave top ears flare outside `rect`, so a mask layer bounded by
        // `rect` clipped them off: the wings stayed unpainted while a gradient
        // fill (no layer) covered them. Widen the layer to the ear tips.
        let (_, _, _, _, wl, wr) = notch_metrics(&rect, radii);
        let parameters = D2D1_LAYER_PARAMETERS {
            contentBounds: to_rect(Rect {
                x: rect.x - wl,
                y: rect.y,
                w: rect.w + wl + wr,
                h: rect.h,
            }),
            geometricMask: std::mem::ManuallyDrop::new(path.cast::<ID2D1Geometry>().ok()),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: opacity.clamp(0.0, 1.0),
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        unsafe {
            target.PushLayer(&parameters, &layer);
            if blur > 0.5 {
                if self.draw_blurred(target, &bitmap, &draw_rect, blur, crop.as_ref()) {
                    target.PopLayer();
                    return;
                }
                log::warn!("blur fallback: effect path unavailable");
            }
            target.DrawBitmap(
                &bitmap,
                Some(&to_rect(draw_rect)),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                crop.as_ref().map(|c| c as *const _),
            );
            target.PopLayer();
        }
    }

    /// Draw `bitmap` into `rect` through a Gaussian blur. Returns `false` when
    /// the render target cannot be a device context or the effect graph cannot
    /// be built, so the caller falls back to the plain bitmap.
    ///
    /// The effect samples in source pixels while `rect` is in DIPs, so the
    /// device-context transform carries the stretch, the source rect honours
    /// the same cover crop as the unblurred path, and the sigma is scaled back
    /// into source pixels to keep the blur the same optical size.
    ///
    /// `D2D1_BORDER_MODE_HARD` clamps at the bitmap edges. The default soft
    /// border outputs a smaller image (shrunk by the blur radius on each edge),
    /// which left the bottom and right edges of the blurred backdrop unfilled.
    ///
    /// # Safety
    /// `target` must be a valid Direct2D render target for this draw.
    unsafe fn draw_blurred(
        &self,
        target: &ID2D1RenderTarget,
        bitmap: &ID2D1Bitmap,
        rect: &Rect,
        blur: f32,
        crop: Option<&D2D_RECT_F>,
    ) -> bool {
        unsafe {
            let Ok(dc) = target.cast::<ID2D1DeviceContext>() else {
                return false;
            };
            let Ok(effect) = dc.CreateEffect(&CLSID_D2D1GaussianBlur) else {
                return false;
            };
            let Ok(image) = bitmap.cast::<ID2D1Image>() else {
                return false;
            };
            let px = bitmap.GetPixelSize();
            let source = crop.copied().unwrap_or(D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: px.width.max(1) as f32,
                bottom: px.height.max(1) as f32,
            });
            let sx = (source.right - source.left).max(1.0);
            let sy = (source.bottom - source.top).max(1.0);
            // Logical px (DIPs of the target) per source pixel, and the
            // optical blur expressed in source pixels: sigma is in the
            // effect's input pixel space, so it has to shrink as the crop is
            // stretched across `rect`.
            let kx = rect.w / sx;
            let ky = rect.h / sy;
            let sigma = (blur / kx).max(0.1);
            // The effect graph rasterises at the target DPI: its output's
            // natural coordinate space is DIPs (source pixels * 96 / dpi), not
            // source pixels. Without the dpi/96 factor the backdrop drew at
            // 1/1.25 size, leaving the right and bottom of the panel dark.
            let mut dpi_x = 96.0f32;
            let mut dpi_y = 96.0f32;
            let _ = target.GetDpi(&mut dpi_x, &mut dpi_y);
            let dpi = (dpi_x / 96.0).max(0.01);
            effect.SetInput(0, &image, true);
            if effect
                .SetValue(
                    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
                    D2D1_PROPERTY_TYPE_FLOAT,
                    &sigma.to_le_bytes(),
                )
                .is_err()
            {
                return false;
            }
            if effect
                .SetValue(
                    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
                    D2D1_PROPERTY_TYPE_ENUM,
                    &(D2D1_BORDER_MODE_HARD.0 as u32).to_le_bytes(),
                )
                .is_err()
            {
                return false;
            }
            let matrix = Matrix3x2 {
                M11: kx * dpi,
                M12: 0.0,
                M21: 0.0,
                M22: ky * dpi,
                M31: rect.x - source.left * kx * dpi,
                M32: rect.y - source.top * ky * dpi,
            };
            let Ok(output) = effect.cast::<ID2D1Image>() else {
                return false;
            };
            // The frame may carry an ambient transform (window offset); compose
            // with it and restore it, never clobber it with identity. Draw the
            // whole effect output: the transform already maps the cover-cropped
            // source rect exactly onto `rect` (the rest lands outside and the
            // layer mask clips it). Passing the crop as `imageRectangle` made
            // Direct2D paint only a thin strip at the top of the panel.
            let mut base = Matrix3x2::identity();
            dc.GetTransform(&mut base);
            let composed = Matrix3x2 {
                M11: base.M11 * matrix.M11 + base.M12 * matrix.M21,
                M12: base.M11 * matrix.M12 + base.M12 * matrix.M22,
                M21: base.M21 * matrix.M11 + base.M22 * matrix.M21,
                M22: base.M21 * matrix.M12 + base.M22 * matrix.M22,
                M31: base.M11 * matrix.M31 + base.M12 * matrix.M32 + base.M31,
                M32: base.M21 * matrix.M31 + base.M22 * matrix.M32 + base.M32,
            };
            let _ = dc.SetTransform(&composed);
            let _ = dc.DrawImage(
                &output,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            let _ = dc.SetTransform(&base);
            true
        }
    }

    /// Draw one camera frame: a BGRA buffer straight into a device bitmap,
    /// clipped to the squircle outline like [`Self::draw_image`]. No image
    /// cache entry — every frame is a new key; the bitmap lives one draw.
    fn draw_frame(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        radii: CornerRadii,
        bytes: &[u8],
        opacity: f32,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 || bytes.len() < 12 || &bytes[..4] != b"ARCF" {
            return;
        }
        let w = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let h = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let bgra = &bytes[12..];
        if w == 0 || h == 0 || bgra.len() != (w * h * 4) as usize {
            return;
        }
        let Some(factory) = self.d2d_factory.clone() else {
            return;
        };
        let Ok(path) = (unsafe { factory.CreatePathGeometry() }) else {
            return;
        };
        if let Ok(sink) = unsafe { path.Open() } {
            unsafe {
                sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                for step in outline_steps(&rect, radii) {
                    match step {
                        OutlineStep::Begin(p) => {
                            sink.BeginFigure(point(p), D2D1_FIGURE_BEGIN_FILLED)
                        }
                        OutlineStep::Line(p) => sink.AddLine(point(p)),
                        OutlineStep::Bezier(c1, c2, to) => sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: point(c1),
                            point2: point(c2),
                            point3: point(to),
                        }),
                        OutlineStep::End => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
                    }
                }
                let _ = sink.Close();
            }
        }
        let layer: Option<ID2D1Layer> = unsafe { target.CreateLayer(None).ok() };
        let Some(layer) = layer else {
            return;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                // Camera frames are opaque; MF RGB32 leaves the X byte
                // undefined. Premultiplied alpha tints or hides the picture.
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 0.0,
            dpiY: 0.0,
        };
        let Some(bitmap) = (unsafe {
            target.CreateBitmap(
                windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                Some(bgra.as_ptr().cast()),
                w * 4,
                &props,
            )
        })
        .ok() else {
            return;
        };
        let parameters = D2D1_LAYER_PARAMETERS {
            contentBounds: to_rect(rect),
            geometricMask: std::mem::ManuallyDrop::new(path.cast::<ID2D1Geometry>().ok()),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        // Cover: crop the source to the tile's aspect so the frame keeps its
        // shape and fills the tile instead of stretching into it.
        let dest = rect.w / rect.h;
        let (sw, sh) = if w as f32 / h as f32 > dest {
            (h as f32 * dest, h as f32)
        } else {
            (w as f32, w as f32 / dest)
        };
        let crop = D2D_RECT_F {
            left: (w as f32 - sw) * 0.5,
            top: (h as f32 - sh) * 0.5,
            right: (w as f32 + sw) * 0.5,
            bottom: (h as f32 + sh) * 0.5,
        };
        unsafe {
            target.PushLayer(&parameters, &layer);
            target.DrawBitmap(
                &bitmap,
                Some(&to_rect(rect)),
                opacity.clamp(0.0, 1.0),
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&crop),
            );
            target.PopLayer();
        }
    }

    /// Device bitmap for `handle`, decoded once and reused.
    ///
    /// `CreateBitmapFromWicBitmap` copies and converts the whole image, and
    /// doing that inside every frame's `EndDraw` cost ~11 ms of the morph.
    /// The bitmap is created on the device context (not the frame target) so
    /// it survives the target being rebuilt each frame.
    fn bitmap_for(
        &mut self,
        target: &ID2D1RenderTarget,
        handle: ImageHandle,
    ) -> Option<ID2D1Bitmap> {
        if let Some(bitmap) = self.bitmaps.get(&handle) {
            return Some(bitmap.clone());
        }
        let source = self.decoded(handle)?;
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bitmap = match &self.dc {
            Some(owner) => unsafe {
                owner
                    .CreateBitmapFromWicBitmap(
                        &source,
                        Some(&D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: properties.pixelFormat,
                            dpiX: properties.dpiX,
                            dpiY: properties.dpiY,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                            colorContext: std::mem::ManuallyDrop::new(None),
                        }),
                    )
                    .and_then(|bitmap| bitmap.cast::<ID2D1Bitmap>())
            },
            None => unsafe { target.CreateBitmapFromWicBitmap(&source, Some(&properties)) },
        }
        .ok()?;
        self.bitmaps.insert(handle, bitmap.clone());
        Some(bitmap)
    }

    /// Draw one frame of a spritesheet: the same bitmap path as `draw_image`,
    /// but `src` crops the sheet to the frame. Used by the idle-notch pet,
    /// where the sheet is one atlas and the frame is a 192x208 cell.
    /// `opacity` rides on `DrawBitmap` itself — the sheet has no fill colour
    /// to fade — and the node is skipped at 0, mirroring the glyph branch.
    fn draw_sprite(
        &mut self,
        target: &ID2D1RenderTarget,
        rect: Rect,
        handle: ImageHandle,
        src: Rect,
        opacity: f32,
    ) {
        if rect.w <= 0.0 || rect.h <= 0.0 || src.w <= 0.0 || src.h <= 0.0 || opacity <= 0.0 {
            return;
        }
        let Some(bitmap) = self.bitmap_for(target, handle) else {
            return;
        };
        let crop = D2D_RECT_F {
            left: src.x,
            top: src.y,
            right: src.max_x(),
            bottom: src.max_y(),
        };
        unsafe {
            target.DrawBitmap(
                &bitmap,
                Some(&to_rect(rect)),
                opacity.clamp(0.0, 1.0),
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&crop),
            )
        };
    }

    fn brush(&mut self, target: &ID2D1RenderTarget, color: Rgba) -> Option<ID2D1SolidColorBrush> {
        let color = premultiply(color);
        let key = color_key(&color);
        if let Some(cached) = self.brushes.get(&key) {
            return Some(cached.clone());
        }
        let brush = unsafe { target.CreateSolidColorBrush(&color, None).ok() };
        if let Some(brush) = &brush {
            if self.brushes.len() >= 64 {
                self.brushes.clear();
            }
            self.brushes.insert(key, brush.clone());
        }
        brush
    }

    fn draw_text(&mut self, target: &ID2D1RenderTarget, rect: Rect, text: &str, style: &TextStyle) {
        let Some(format) = self.text_format(style) else {
            return;
        };
        let Some(brush) = self.brush(target, style.color) else {
            return;
        };
        let layout = D2D_RECT_F {
            left: rect.x,
            top: rect.y,
            right: rect.max_x(),
            bottom: rect.max_y(),
        };
        // DrawText with a fixed rect would wrap silently, so NO_WRAP keeps every
        // run on one line and lets long text overflow its box whole — nothing is
        // ever shortened to an ellipsis here. Trimming used to live on the cached
        // format; it is gone by design (only the media title truncates, and only
        // app-side via `fit_one_line`).
        // DrawText takes a slice, so it gets the length the text actually has --
        // the NUL that wide() appends for PCWSTR is not part of it.
        if style.size > 30.0 {
            let size = unsafe { target.GetSize() };
            let mut tx = 0.0f32;
            let mut ty = 0.0f32;
            unsafe { target.GetDpi(&mut tx, &mut ty) };
            log::info!(
                "DBGTEXT rect=({:.1},{:.1},{:.1},{:.1}) align={:?} size_px=({:.1},{:.1}) dpi=({:.1},{:.1})",
                rect.x, rect.y, rect.w, rect.h, style.align, size.width, size.height, tx, ty
            );
        }
        if style.size > 30.0 {
            let size = unsafe { target.GetSize() };
            let mut tx = 0.0f32;
            let mut ty = 0.0f32;
            unsafe { target.GetDpi(&mut tx, &mut ty) };
            log::info!(
                "DBGTEXT rect=({:.1},{:.1},{:.1},{:.1}) align={:?} size_px=({:.1},{:.1}) dpi=({:.1},{:.1})",
                rect.x, rect.y, rect.w, rect.h, style.align, size.width, size.height, tx, ty
            );
        }
        self.scratch_utf16.clear();
        self.scratch_utf16.extend(text.encode_utf16());
        let dbg_t = std::time::Instant::now();
        let dbg_len = self.scratch_utf16.len();
        unsafe {
            target.DrawText(
                &self.scratch_utf16,
                &format,
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
        DBG_TEXT_US.fetch_add(
            dbg_t.elapsed().as_micros() as usize,
            std::sync::atomic::Ordering::Relaxed,
        );
        DBG_TEXT_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        DBG_TEXT_LEN.fetch_add(dbg_len, std::sync::atomic::Ordering::Relaxed);
    }

    fn text_format(&mut self, style: &TextStyle) -> Option<IDWriteTextFormat> {
        let key = format_key(style);
        if let Some(cached) = self.formats.get(&key) {
            return Some(cached.clone());
        }
        let factory = self.dwrite.as_ref()?;
        // "Segoe UI Variable Display" is absent on some Win10/11 SKUs, and a
        // missing family fails the whole CreateTextFormat call -- so walk down
        // to plain Segoe UI instead of rendering nothing.
        // Proportional runs resolve against the bundled collection so
        // "Inter" is found; the mono chain stays on the system set.
        // DirectWrite rejects a null locale name with E_INVALIDARG, so the
        // locale has to be a real, empty-terminated string even when we want the
        // user default.
        let locale = wide("");
        let mut last_err = None;
        let mut format = None;
        // Inter resolves only through the bundled collection; when that
        // build failed the family chain starts at Segoe UI so every run
        // still gets a real format.
        let families: [&str; 5] = if style.mono {
            [
                "Cascadia Mono",
                "Cascadia Code",
                "Consolas",
                "Courier New",
                "Arial",
            ]
        } else if self.font_collection.is_some() {
            [
                "Inter",
                "Segoe UI Variable Display",
                "Segoe UI Variable",
                "Segoe UI",
                "Segoe UI",
            ]
        } else {
            [
                "Segoe UI Variable Display",
                "Segoe UI Variable",
                "Segoe UI",
                "Segoe UI",
                "Segoe UI",
            ]
        };
        let collection = if style.mono {
            None
        } else {
            self.font_collection.as_ref()
        };
        for family_name in families {
            let family = wide(family_name);
            match unsafe {
                factory.CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    collection,
                    windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT(key.weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    style.size.max(1.0),
                    PCWSTR(locale.as_ptr()),
                )
            } {
                Ok(f) => {
                    format = Some(f);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let format = match format {
            Some(f) => f,
            None => {
                // One warn per frame would flood; the format is never going to
                // appear mid-run, so report once and stay quiet.
                if !self.warned {
                    self.warned = true;
                    log::warn!("arc: CreateTextFormat failed: {last_err:?}");
                }
                return None;
            }
        };
        unsafe {
            let _ = format.SetTextAlignment(match style.align {
                Align::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            // Vertically centred: the UI hands out boxes, not baselines.
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            // NO_WRAP (never ellipsis): text overflows its box whole instead of
            // being shortened to "...". Trimming was removed by design — only the
            // media title truncates, app-side via `fit_one_line`.
            let _ = format.SetWordWrapping(
                windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING_NO_WRAP,
            );
        }
        self.formats.insert(key, format.clone());
        Some(format)
    }

    /// Live counters for the perf gates. Unused by the app until the debug
    /// overlay lands (phase 4); tests assert the idle-present budget directly.
    #[cfg(test)]
    pub fn probe(&self) -> PerfProbe {
        self.probe
    }

    /// True when the GPU chain is not live; the debug overlay surfaces this.
    #[allow(dead_code)]
    pub fn degraded(&self) -> bool {
        self.degraded
    }
}

/// Build a DirectWrite collection holding just the bundled face.
///
/// GDI's `AddFontResourceExW(FR_PRIVATE)` and `AddFontMemResourceEx` are
/// the obvious route, but DirectWrite's system collection does not surface
/// process-private fonts, so `CreateTextFormat(.., None, ..)` never resolves
/// the family. A font set built from the file and wrapped in its own
/// collection is the supported path, and it keeps the face out of the
/// system-wide namespace.
/// Needs Factory5 for the builder that accepts a font file (Factory3's
/// builder only takes face references and existing sets).
fn bundled_collection(factory: &IDWriteFactory5) -> Option<IDWriteFontCollection> {
    // ponytail: path is relative to the process CWD; packaging should embed
    // the bytes and use an in-memory font file loader instead.
    let path = std::fs::canonicalize("assets/fonts/Inter.ttf").ok()?;
    let wpath: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: every handle is an owned COM reference kept alive by the
    // returned collection; `wpath` outlives the call.
    unsafe {
        let file = factory
            .CreateFontFileReference(PCWSTR(wpath.as_ptr()), None)
            .ok()?;
        let builder = factory.CreateFontSetBuilder().ok()?;
        builder.AddFontFile(&file).ok()?;
        let set = builder.CreateFontSet().ok()?;
        factory
            .CreateFontCollectionFromFontSet(&set)
            .ok()?
            .cast()
            .ok()
    }
}

/// Convert a scene rect to the D2D float rect. Shared by text and image drawing
/// so both hit the same bounds.
fn to_rect(rect: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.x,
        top: rect.y,
        right: rect.max_x(),
        bottom: rect.max_y(),
    }
}

fn point((x, y): (f32, f32)) -> windows_numerics::Vector2 {
    windows_numerics::Vector2::new(x, y)
}

fn p2(p: [f32; 2]) -> windows_numerics::Vector2 {
    point((p[0], p[1]))
}
/// Geometry for glyphs: fill polygons or stroked polylines.
#[derive(Debug)]
pub(super) enum GlyphShape {
    /// Filled polygon (triangle soup) — used for play/pause/etc.
    Fill(Vec<[f32; 2]>),
    /// Stroked polyline with width and closed flag. Round cap/join handled by D2D.
    Stroke(Vec<[f32; 2]>, bool /*closed*/, f32 /*width*/),
}

/// Transport glyph outlines as triangles inside `rect`. Each glyph is centered
/// with a slight optical shift right (play/next lean forward, like SF Symbols).
/// `pause` is a degenerate quad drawn as two skinny triangles.
/// Return a per-glyph tag so two icons that share a rect never reuse the same path geometry.
fn glyph_tag(name: &str) -> u32 {
    let mut h = 0u32;
    for b in name.as_bytes() {
        h = h.wrapping_mul(31).wrapping_add(*b as u32);
    }
    // Tag bits are the low 5 bits of GeomKey[8]; this maps them into [64..] so they don't conflict
    // with tag=1 for tab icons etc.
    64 + (h & 0x3f)
}

fn glyph_shapes(name: &str, rect: &Rect) -> Option<Vec<GlyphShape>> {
    // Outlines are Lucide's, vendored under `assets/lucide` and flattened into
    // `platform::glyphs`; points live on a 0..1 box. Per frame this only
    // scales them into the rect and picks the stroke weight.
    let shapes = crate::platform::glyphs::find(name)?;
    let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
    let sw = w.min(h) * crate::platform::glyphs::STROKE;
    let at = |p: &[f32; 2]| [x + w * p[0], y + h * p[1]];
    Some(
        shapes
            .iter()
            .map(|s| match s {
                crate::platform::glyphs::Shape::Fill(pts) => {
                    GlyphShape::Fill(pts.iter().map(at).collect())
                }
                crate::platform::glyphs::Shape::Stroke(pts, closed) => {
                    GlyphShape::Stroke(pts.iter().map(at).collect(), *closed, sw)
                }
            })
            .collect(),
    )
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // Release in reverse creation order; each field drops its own COM ref, so
        // the swapchain cannot outlive the composition target that displays it.
        self.release_chain();
        self.dwrite = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scene::{Node, Scene};

    /// Flatten a glyph to its points, whichever shape kind produced them.
    fn glyph_points(name: &str, rect: &Rect) -> Vec<[f32; 2]> {
        glyph_shapes(name, rect)
            .unwrap_or_else(|| panic!("{name} has no geometry"))
            .into_iter()
            .flat_map(|s| match s {
                GlyphShape::Fill(p) | GlyphShape::Stroke(p, _, _) => p,
            })
            .collect()
    }

    /// Every glyph must put real points inside its rect. A vertex outside the
    /// rect paints over the neighbouring button; no points is a button the user
    /// can click but never see. Unknown names draw nothing.
    #[test]
    fn glyphs_fit_their_rect() {
        let rect = Rect::new(100.0, 50.0, 22.0, 22.0);
        for name in [
            "play",
            "pause",
            "prev",
            "next",
            "note",
            "chart",
            "hourglass",
            "clipboard",
            "drop",
            "bolt",
            "battery-bolt",
            "calendar",
            "tray",
            "terminal",
            "settings",
            "pin",
        ] {
            let pts = glyph_points(name, &rect);
            assert!(!pts.is_empty(), "{name} draws nothing");
            for [x, y] in pts {
                assert!(
                    (rect.x - 0.001..=rect.x + rect.w + 0.001).contains(&x)
                        && (rect.y - 0.001..=rect.y + rect.h + 0.001).contains(&y),
                    "{name} vertex ({x},{y}) escapes its rect"
                );
            }
        }
        assert!(glyph_shapes("seek", &rect).is_none());
    }

    /// The pause glyph must read as TWO bars. Its inner edges used to sit
    /// 0.04·s apart (~0.4 px at 22 px), so the bars fused into one solid block
    /// at every size. Assert a real gap between the left and right bar.
    #[test]
    fn pause_glyph_has_a_visible_gap_between_its_bars() {
        let rect = Rect::new(100.0, 50.0, 22.0, 22.0);
        let pts = glyph_points("pause", &rect);
        let cx = rect.x + rect.w * 0.5;
        let left_max = pts
            .iter()
            .map(|p| p[0])
            .filter(|x| *x < cx)
            .fold(f32::MIN, f32::max);
        let right_min = pts
            .iter()
            .map(|p| p[0])
            .filter(|x| *x > cx)
            .fold(f32::MAX, f32::min);
        let gap = right_min - left_max;
        assert!(
            gap >= 1.5,
            "pause bars are {gap:.2} px apart at 22 px — they fuse into one block"
        );
    }

    /// Tab icons are MONOLINE art: strokes, not solid plates. Each must still
    /// put real ink on the box — an empty glyph is an invisible tab.
    #[test]
    fn line_art_tab_icons_have_ink() {
        let rect = Rect::new(0.0, 0.0, 14.0, 14.0);
        for name in [
            "note",
            "chart",
            "hourglass",
            "clipboard",
            "drop",
            "bolt",
            "calendar",
            "tray",
            "terminal",
            "settings",
            "pin",
        ] {
            let shapes =
                glyph_shapes(name, &rect).unwrap_or_else(|| panic!("{name} has no geometry"));
            let ink: f32 = shapes
                .iter()
                .map(|s| match s {
                    GlyphShape::Stroke(p, closed, w) => {
                        let mut len: f32 = p
                            .windows(2)
                            .map(|w| {
                                ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt()
                            })
                            .sum();
                        if *closed && p.len() > 2 {
                            let (a, b) = (p[p.len() - 1], p[0]);
                            len += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
                        }
                        len * w
                    }
                    GlyphShape::Fill(_) => 0.0,
                })
                .sum();
            let cover = ink / (rect.w * rect.h);
            assert!(
                (0.02..0.75).contains(&cover),
                "{name} inks {cover:.2} of its box — a monoline glyph should be stroke-thin but visible"
            );
        }
    }

    fn frame() -> Frame {
        Frame {
            size: (185.0, 32.0),
            scene: Scene::new()
                .push(Node::RoundRect {
                    rect: Rect::new(0.0, 0.0, 185.0, 32.0),
                    radii: CornerRadii::uniform(16.0),
                    fill: Rgba::BLACK,
                })
                .clone(),
        }
    }

    /// The bundled face is the whole point of the asset: if the collection
    /// cannot resolve "Inter", every proportional run silently falls back to
    /// Segoe UI and the app loses its reference look with no other symptom.
    #[test]
    fn bundled_inter_is_visible_to_directwrite() {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.expect("dwrite factory");
        let factory5 = factory.cast::<IDWriteFactory5>().expect("factory5");
        let collection = bundled_collection(&factory5).expect("bundled collection");

        let name = wide("Inter");
        let (mut index, mut exists) = (0u32, windows::core::BOOL(0));
        unsafe {
            collection
                .FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists)
                .expect("FindFamilyName");
        }
        assert!(exists.as_bool(), "bundled collection must expose Inter");
    }

    #[test]
    fn probe_starts_at_zero_presents() {
        let r = Renderer::new(NonNull::dangling()).expect("renderer");
        assert_eq!(r.probe().presents, 0);
        assert_eq!(r.probe().avg_frame_ms, None);
    }

    #[test]
    fn present_counts_frames_and_nodes() {
        let mut r = Renderer::new(NonNull::dangling()).expect("renderer");
        r.present(&frame(), 1.0, 1.0 / 60.0, 0.0, 0.0, true);
        r.present(&frame(), 1.0, 1.0 / 60.0, 0.0, 0.0, true);
        assert_eq!(r.probe().presents, 2);
        assert_eq!(r.probe().last_node_count, 1);
        assert!(r.probe().avg_frame_ms.is_some());
    }

    #[test]
    fn resize_is_safe_to_repeat() {
        let mut r = Renderer::new(NonNull::dangling()).expect("renderer");
        r.resize(185, 32);
        r.resize(185, 32);
        assert_eq!(r.probe().presents, 0);
    }

    #[test]
    fn degenerate_sizes_are_clamped_not_fatal() {
        let mut r = Renderer::new(NonNull::dangling()).expect("renderer");
        r.resize(0, 0);
        assert_eq!((r.width, r.height), (1, 1));
        r.present(&frame(), 1.0, 1.0 / 60.0, 0.0, 0.0, true);
        assert_eq!(
            r.probe().presents,
            1,
            "a 0x0 size must still count the frame"
        );
    }

    #[test]
    fn premultiply_matches_a_black_composite() {
        let c = premultiply(Rgba::rgba(0.5, 0.25, 1.0, 0.5));
        assert!((c.r - 0.25).abs() < 1e-6);
        assert!((c.g - 0.125).abs() < 1e-6);
        assert!((c.b - 0.5).abs() < 1e-6);
        assert!((c.a - 0.5).abs() < 1e-6);
        // Out-of-range channels must be clamped before use, not fed to D2D.
        let wild = premultiply(Rgba::rgba(2.0, -1.0, 0.5, 1.0));
        assert_eq!((wild.r, wild.g, wild.b), (1.0, 0.0, 0.5));
    }

    #[test]
    fn progress_is_clamped_including_nan() {
        assert_eq!(clamp_progress(-0.5), 0.0);
        assert_eq!(clamp_progress(1.5), 1.0);
        assert_eq!(clamp_progress(f32::NAN), 0.0);
        assert_eq!(clamp_progress(0.25), 0.25);
    }

    #[test]
    fn format_keys_distinguish_size_weight_and_tabular() {
        let numeric = TextStyle::numeric(12.0);
        assert_eq!(format_key(&numeric), format_key(&TextStyle::numeric(12.0)));
        assert_ne!(format_key(&numeric), format_key(&TextStyle::numeric(13.0)));
        assert_ne!(format_key(&numeric), format_key(&TextStyle::title()));
        let mut proportional = numeric.clone();
        proportional.tabular = false;
        assert_ne!(format_key(&numeric), format_key(&proportional));
        // Alignment is baked into the cached IDWriteTextFormat, so two styles
        // that differ only in alignment must not share a cache entry: a centred
        // run that reused a leading format rendered flush left.
        let mut centred = numeric.clone();
        centred.align = crate::core::scene::Align::Center;
        assert_ne!(format_key(&numeric), format_key(&centred));
        let mut trailing = numeric.clone();
        trailing.align = crate::core::scene::Align::End;
        assert_ne!(format_key(&centred), format_key(&trailing));
    }

    #[test]
    fn corner_starts_match_the_squircle_segments() {
        // The renderer draws the straight edge from segment N's endpoint to
        // segment N+1's start; if these disagree the outline has a visible kink.
        let rect = Rect::new(4.0, 6.0, 200.0, 80.0);
        let radii = CornerRadii::uniform(20.0);
        let segments = squircle_segments(&rect, radii);
        for index in 0..segments.len() {
            let start = corner_start(&rect, radii, index);
            let previous = segments[(index + segments.len() - 1) % segments.len()].to;
            assert!(
                (start.0 - previous.0).abs() < 1e-3 || (start.1 - previous.1).abs() < 1e-3,
                "corner {index} does not share an axis with the previous endpoint"
            );
        }
    }

    #[test]
    fn measure_falls_back_and_stays_monotonic() {
        // The UI-level approximation must be sane without a GPU and grow
        // with the string; DirectWrite takes over when it is live.
        let style = TextStyle::numeric(12.0);
        let short = crate::ui::text::measure("00:00", &style);
        let long = crate::ui::text::measure("00:00:00", &style);
        assert!(short > 0.0, "a clock must measure wider than nothing");
        assert!(long > short, "more characters must measure wider");
    }

    #[test]
    fn outline_is_one_continuous_figure() {
        let rect = Rect::new(0.0, 0.0, 231.0, 40.0);
        let steps = outline_steps(&rect, CornerRadii::uniform(12.0));

        assert!(
            matches!(steps[0], OutlineStep::Begin(_)),
            "must open a figure"
        );
        assert!(
            matches!(steps[steps.len() - 1], OutlineStep::End),
            "must close the figure"
        );
        let begins = steps
            .iter()
            .filter(|s| matches!(s, OutlineStep::Begin(_)))
            .count();
        let ends = steps
            .iter()
            .filter(|s| matches!(s, OutlineStep::End))
            .count();
        assert_eq!((begins, ends), (1, 1), "exactly one figure");

        // Four curves, each joined to the next by a straight edge: the third
        // operation is a Line only when a curve precedes it.
        let curves = steps
            .iter()
            .filter(|s| matches!(s, OutlineStep::Bezier(..)))
            .count();
        let lines = steps
            .iter()
            .filter(|s| matches!(s, OutlineStep::Line(_)))
            .count();
        assert_eq!(
            (curves, lines),
            (4, 3),
            "4 curves, 3 joins; closure is implicit"
        );

        // Every curve endpoint must meet the next join or, for the last, the start.
        let start = match steps[0] {
            OutlineStep::Begin(p) => p,
            _ => unreachable!(),
        };
        let mut last_to = start;
        let mut joins = 0;
        for step in &steps {
            match step {
                OutlineStep::Line(p) => {
                    let at = last_to;
                    assert!(
                        (at.0 - p.0).abs() < 0.001 || (at.1 - p.1).abs() < 0.001,
                        "join must start where the previous curve ended: {at:?} vs {p:?}"
                    );
                    joins += 1;
                    last_to = *p;
                }
                OutlineStep::Bezier(_, _, to) => last_to = *to,
                _ => {}
            }
        }
        // Closure: final endpoint connects back along an edge to the start.
        assert!(
            (last_to.0 - start.0).abs() < 0.001 || (last_to.1 - start.1).abs() < 0.001,
            "closing edge must be axis-aligned: {last_to:?} vs {start:?}"
        );
        assert_eq!(joins, 3);
    }
}
