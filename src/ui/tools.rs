//! Shared desktop-utility tool identities.
//!
//! The dedicated Tools tab is gone; the tools live on as the Home tab's six
//! circles and the Clipboard toolbar's four actions. This module is the single
//! source of truth for their order and icons, read by both surfaces and by the
//! click dispatcher.

/// One desktop utility the user can launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    QuickLaunch,
    Draw,
    TextExtractor,
    Qr,
    Lens,
    FontDetector,
}

impl Hit {
    /// Icon name in the glyph atlas.
    pub const fn glyph(self) -> &'static str {
        match self {
            Hit::QuickLaunch => "grid",
            Hit::Draw => "pencil",
            Hit::TextExtractor => "scan-text",
            Hit::Qr => "qr-code",
            Hit::Lens => "scan-search",
            Hit::FontDetector => "type",
        }
    }

    /// Human name, used by hover labels and debug logs.
    pub const fn label(self) -> &'static str {
        match self {
            Hit::QuickLaunch => "Quick Launch",
            Hit::Draw => "Draw",
            Hit::TextExtractor => "Text Extractor",
            Hit::Qr => "QR Code",
            Hit::Lens => "Lens",
            Hit::FontDetector => "Font Detector",
        }
    }
}

/// The Clipboard toolbar's four actions, left to right.
pub const CLIPBOARD_TOOLS: [Hit; 4] = [Hit::Draw, Hit::TextExtractor, Hit::Lens, Hit::FontDetector];

/// The Home tab's six circles, left to right.
pub const HOME_CIRCLES: [Hit; 6] = [
    Hit::QuickLaunch,
    Hit::Draw,
    Hit::TextExtractor,
    Hit::Qr,
    Hit::Lens,
    Hit::FontDetector,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_actions_keep_their_relative_order_from_home() {
        let home: Vec<Hit> = HOME_CIRCLES.to_vec();
        let projected: Vec<Hit> = home
            .into_iter()
            .filter(|h| CLIPBOARD_TOOLS.contains(h))
            .collect();
        assert_eq!(projected, CLIPBOARD_TOOLS.to_vec());
    }

    #[test]
    fn every_tool_has_an_icon_and_label() {
        for hit in HOME_CIRCLES {
            assert!(!hit.glyph().is_empty());
            assert!(!hit.label().is_empty());
        }
    }
}
