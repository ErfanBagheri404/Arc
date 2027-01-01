//! Font Detector: drag over a line of screen text and see which installed
//! font it most looks like. The best family name is copied on open.

use super::fontmatch;
use super::result;
use super::snip::{self, Snip};
use crate::services::clipboard;

const HINT: &str = "Drag over a line of text to detect its font  ·  Esc to cancel";

pub fn run() {
    let Some(Snip { frame, .. }) = snip::snip(HINT) else {
        return;
    };
    match fontmatch::detect(&frame, 5) {
        Ok(det) => {
            let copied = det
                .matches
                .first()
                .is_some_and(|m| clipboard::copy_text(&m.family));
            result::font_result(&det, copied);
        }
        Err(e) => result::message("Font Detector", &e),
    }
}
