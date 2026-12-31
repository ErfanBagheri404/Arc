//! Immediate-mode scene graph: the draw list `ui` produces and `platform` replays.
//!
//! Nodes are plain data. `ui` builds them from state; `platform` walks them with D2D.
//! Nothing here touches Win32, which is what keeps the look testable without a GPU.

use super::geom::{CornerRadii, Rect, Rgba};

/// Draw-order index; higher paints later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Z(pub i32);

/// Text weight, mapped to DirectWrite font weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Weight {
    #[default]
    Regular,
    Semibold,
    Bold,
}

/// Horizontal text alignment inside a node's box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

impl Align {
    /// Apply horizontal alignment to `available` width inside a container of `total`.
    pub fn offset(self, used: f32, total: f32) -> f32 {
        match self {
            Align::Start => 0.0,
            Align::Center => ((total - used) / 2.0).max(0.0),
            Align::End => (total - used).max(0.0),
        }
    }
}

/// Text styling. Kept small on purpose — a style table beats a font engine here.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    /// Logical pixel size.
    pub size: f32,
    pub weight: Weight,
    pub color: Rgba,
    /// Use tabular figures (essential for timers and progress so digits don't jitter).
    pub tabular: bool,
    pub align: Align,
    /// Use a monospaced family (the terminal grid).
    pub mono: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 14.0,
            weight: Weight::Regular,
            color: Rgba::WHITE,
            tabular: false,
            align: Align::Start,
            mono: false,
        }
    }
}

impl TextStyle {
    /// Title style: 12px semibold white, per the reference design's media header.
    pub fn title() -> Self {
        Self {
            size: 12.0,
            weight: Weight::Semibold,
            ..Default::default()
        }
    }

    /// Subtitle style: 11px regular, tinted with the album-art accent.
    pub fn subtitle(accent: Rgba) -> Self {
        Self {
            size: 11.0,
            weight: Weight::Regular,
            color: accent,
            ..Default::default()
        }
    }

    /// Numeric style: tabular, used for every clock/duration so width stays stable.
    pub fn numeric(size: f32) -> Self {
        Self {
            size,
            weight: Weight::Semibold,
            tabular: true,
            ..Default::default()
        }
    }
}

/// One drawable element.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// Filled squircle with optional asymmetric radii.
    RoundRect {
        rect: Rect,
        radii: CornerRadii,
        fill: Rgba,
    },
    /// Rounded outline drawn as a band inside `rect`'s edge. Follows the same
    /// per-corner squircle radii as a filled RoundRect instead of squaring off
    /// corners with four rectangular bars.
    RoundRectStroke {
        rect: Rect,
        radii: CornerRadii,
        color: Rgba,
        thickness: f32,
    },
    /// Rounded band filled with a hue-cycling linear gradient. Used for the
    /// listening pill's edge aura; `thickness` is the rim width and the
    /// renderer adds a soft inward halo, while `angle` rotates the gradient
    /// axis each frame.
    EdgeGradient {
        rect: Rect,
        radii: CornerRadii,
        thickness: f32,
        angle: f32,
        colors: Vec<Rgba>,
    },
    /// Filled squircle tinted by a linear gradient along `angle`. Used for the
    /// listen pill's interior shade: the ring's own hue pooled inside the body.
    GradientFill {
        rect: Rect,
        radii: CornerRadii,
        angle: f32,
        colors: Vec<Rgba>,
    },
    /// A text run. `text` is measured by the text engine; `rect` is the draw box.
    Text {
        rect: Rect,
        text: String,
        style: TextStyle,
    },
    /// Decoded image (album art, thumbnails) drawn into `rect`.
    Image {
        rect: Rect,
        /// Handle produced by the platform layer's image cache.
        handle: ImageHandle,
        /// Corner radii applied by clipping the image geometry.
        radii: CornerRadii,
        /// 0.0..=1.0. Like sprites, images have no fill colour, so a tab
        /// crossfade rides this scalar — without it album art and shelf
        /// thumbnails sit at full strength through the dissolve and pop.
        opacity: f32,
        /// Gaussian blur applied before the mask, in logical pixels. `0.0`
        /// draws the plain bitmap (the renderer's fast path).
        blur: f32,
        /// Crop the source to `rect`'s aspect instead of stretching it, so a
        /// wide picture fills a square tile without distorting.
        cover: bool,
        /// Optional source rectangle in bitmap pixels (like `Sprite::src`).
        /// The bitmap is sampled from this window and stretched onto `rect`;
        /// the mesh background uses it to drift over one cached texture.
        src: Option<Rect>,
    },
    /// Sprite: a frame of an image (a spritesheet cell), cropped to `src`.
    Sprite {
        rect: Rect,
        handle: ImageHandle,
        /// Source rect in image-relative pixels, not clamped here: the crop
        /// clips itself against the image bounds in the renderer.
        src: Rect,
        /// 0.0..=1.0. Sprites have no fill colour to fade, so the morph's
        /// dissolve rides on this — without it a pet would sit at full
        /// opacity under a glyph that is fading away, and pop out.
        opacity: f32,
    },
    /// Raw BGRA pixels (the camera tile) drawn into `rect`, clipped to `radii`.
    Frame {
        rect: Rect,
        radii: CornerRadii,
        bytes: std::sync::Arc<Vec<u8>>,
        /// 0.0..=1.0. The camera pixels have no fill colour, so the tab
        /// swap's dissolve rides here — without it the tile stays at full
        /// strength while the rest of the old body fades.
        opacity: f32,
    },
    /// Horizontal progress bar with a filled portion.
    Bar {
        rect: Rect,
        /// 0.0..=1.0
        progress: f32,
        track: Rgba,
        fill: Rgba,
        radii: CornerRadii,
    },
    /// A progress ring: an elliptical band hugging `rect`, filled from the top
    /// clockwise to `progress`. The Dynamic-Island style indicator that rings
    /// the collapsed pill.
    Arc {
        rect: Rect,
        /// 0.0..=1.0
        progress: f32,
        track: Rgba,
        fill: Rgba,
        /// Band thickness in px.
        thickness: f32,
    },
    /// Inline vector glyph, identified by name so art stays data-driven.
    Glyph {
        rect: Rect,
        name: &'static str,
        color: Rgba,
    },
    /// Children painted in order inside `rect` (the caller does layout).
    Group { rect: Rect, children: Vec<Node> },
    /// Children painted clipped to `rect`. The countdown reels ride this so a
    /// glyph rolling out of its column cannot bleed into its neighbour.
    Clip { rect: Rect, children: Vec<Node> },
}

impl Node {
    pub fn rect(&self) -> Rect {
        match self {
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
            | Node::Clip { rect, .. } => *rect,
        }
    }

    /// Translate the node (and, for groups, its subtree) by `(dx, dy)`.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        fn walk(n: &mut Node, dx: f32, dy: f32) {
            let r = n.rect();
            n.translate_self(dx, dy);
            let _ = r;
            let children = match n {
                Node::Group { children, .. } | Node::Clip { children, .. } => Some(children),
                _ => None,
            };
            if let Some(children) = children {
                for c in children {
                    walk(c, dx, dy);
                }
            }
        }
        walk(self, dx, dy);
    }

    fn translate_self(&mut self, dx: f32, dy: f32) {
        let (x, y) = match self {
            Node::RoundRect { rect, .. }
            | Node::RoundRectStroke { rect, .. }
            | Node::EdgeGradient { rect, .. }
            | Node::Text { rect, .. }
            | Node::Image { rect, .. }
            | Node::Sprite { rect, .. }
            | Node::Bar { rect, .. }
            | Node::Arc { rect, .. }
            | Node::Glyph { rect, .. }
            | Node::GradientFill { rect, .. }
            | Node::Frame { rect, .. }
            | Node::Group { rect, .. }
            | Node::Clip { rect, .. } => (rect.x, rect.y),
        };
        let new = Rect::new(x + dx, y + dy, self.rect().w, self.rect().h);
        match self {
            Node::RoundRect { rect, .. }
            | Node::RoundRectStroke { rect, .. }
            | Node::EdgeGradient { rect, .. }
            | Node::Text { rect, .. }
            | Node::Image { rect, .. }
            | Node::Sprite { rect, .. }
            | Node::Bar { rect, .. }
            | Node::Arc { rect, .. }
            | Node::Glyph { rect, .. }
            | Node::GradientFill { rect, .. }
            | Node::Frame { rect, .. }
            | Node::Group { rect, .. }
            | Node::Clip { rect, .. } => *rect = new,
        }
    }

    /// Depth-first count, used by the perf probe and tests.
    pub fn count(&self) -> usize {
        1 + match self {
            Node::Group { children, .. } | Node::Clip { children, .. } => {
                children.iter().map(Node::count).sum::<usize>()
            }
            _ => 0,
        }
    }

    /// Walk every node depth-first (pre-order).
    pub fn walk(&self, f: &mut impl FnMut(&Node)) {
        f(self);
        let children = match self {
            Node::Group { children, .. } | Node::Clip { children, .. } => Some(children),
            _ => None,
        };
        if let Some(children) = children {
            for c in children {
                c.walk(f);
            }
        }
    }
}

/// Opaque handle to a platform-decoded image. `0` means "nothing decoded yet";
/// the platform layer substitutes a placeholder rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ImageHandle(pub u64);

/// A scene: an ordered list of top-level nodes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub nodes: Vec<Node>,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, node: Node) -> &mut Self {
        self.nodes.push(node);
        self
    }

    pub fn count(&self) -> usize {
        self.nodes.iter().map(Node::count).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
    }

    /// Walk every node in the whole scene, depth-first.
    pub fn walk(&self, f: &mut impl FnMut(&Node)) {
        for n in &self.nodes {
            n.walk(f);
        }
    }
}

/// The whole island surface for one frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// Window-space size the scene was laid out for.
    pub size: (f32, f32),
    pub scene: Scene,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rr(x: f32, y: f32, w: f32, h: f32) -> Node {
        Node::RoundRect {
            rect: Rect::new(x, y, w, h),
            radii: CornerRadii::uniform(8.0),
            fill: Rgba::BLACK,
        }
    }

    #[test]
    fn align_offsets() {
        assert_eq!(Align::Start.offset(10.0, 100.0), 0.0);
        assert_eq!(Align::Center.offset(10.0, 100.0), 45.0);
        assert_eq!(Align::End.offset(10.0, 100.0), 90.0);
        // Overflow must not push content left of the container.
        assert_eq!(Align::Center.offset(120.0, 100.0), 0.0);
        assert_eq!(Align::End.offset(120.0, 100.0), 0.0);
    }

    #[test]
    fn count_is_depth_first() {
        let scene = Scene::new()
            .push(rr(0.0, 0.0, 10.0, 10.0))
            .push(rr(0.0, 0.0, 10.0, 10.0))
            .clone();
        assert_eq!(scene.count(), 2);

        let nested = Node::Group {
            rect: Rect::new(0.0, 0.0, 50.0, 50.0),
            children: vec![
                rr(0.0, 0.0, 10.0, 10.0),
                Node::Group {
                    rect: Rect::new(0.0, 0.0, 5.0, 5.0),
                    children: vec![rr(0.0, 0.0, 1.0, 1.0)],
                },
            ],
        };
        assert_eq!(nested.count(), 4);
    }

    #[test]
    fn translate_moves_whole_subtree() {
        let mut n = Node::Group {
            rect: Rect::new(0.0, 0.0, 50.0, 50.0),
            children: vec![
                rr(1.0, 2.0, 10.0, 10.0),
                Node::Group {
                    rect: Rect::new(3.0, 4.0, 8.0, 8.0),
                    children: vec![rr(5.0, 6.0, 2.0, 2.0)],
                },
            ],
        };
        n.translate(10.0, 20.0);
        let mut seen = Vec::new();
        n.walk(&mut |node| seen.push(node.rect()));
        assert_eq!(seen[0], Rect::new(10.0, 20.0, 50.0, 50.0));
        assert_eq!(seen[1], Rect::new(11.0, 22.0, 10.0, 10.0));
        assert_eq!(seen[2], Rect::new(13.0, 24.0, 8.0, 8.0));
        assert_eq!(seen[3], Rect::new(15.0, 26.0, 2.0, 2.0));
    }

    #[test]
    fn bar_progress_is_clamped_by_consumer_not_lost() {
        let b = Node::Bar {
            rect: Rect::new(0.0, 0.0, 100.0, 4.0),
            progress: 1.7,
            track: Rgba::WHITE,
            fill: Rgba::BLACK,
            radii: CornerRadii::uniform(2.0),
        };
        match b {
            Node::Bar { progress, .. } => assert_eq!(progress, 1.7),
            _ => panic!("not a bar"),
        }
    }

    #[test]
    fn text_styles_match_reference_spec() {
        assert_eq!(TextStyle::title().size, 12.0);
        assert_eq!(TextStyle::title().weight, Weight::Semibold);
        assert_eq!(TextStyle::subtitle(Rgba::WHITE).size, 11.0);
        assert!(TextStyle::numeric(13.0).tabular);
    }

    #[test]
    fn frame_carries_size() {
        let f = Frame {
            size: (640.0, 200.0),
            scene: Scene::new().push(rr(0.0, 0.0, 640.0, 200.0)).clone(),
        };
        assert_eq!(f.size, (640.0, 200.0));
        assert_eq!(f.scene.count(), 1);
    }

    #[test]
    fn empty_scene_is_empty() {
        let mut s = Scene::new();
        assert!(s.is_empty());
        s.push(rr(0.0, 0.0, 1.0, 1.0));
        assert!(!s.is_empty());
        s.clear();
        assert!(s.is_empty());
    }
}
