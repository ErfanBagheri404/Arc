//! Text Extractor: drag over any screen text, OCR it with the built-in
//! Windows engine, and copy it to the clipboard. Hold Shift at release to
//! join everything on one line.

use super::ocr;
use super::result;
use super::snip::{self, Snip};
use crate::services::clipboard;

const HINT: &str = "Drag over text to copy it  ·  Shift for one line  ·  Esc to cancel";

pub fn run() {
    let Some(Snip {
        frame, single_line, ..
    }) = snip::snip(HINT)
    else {
        return;
    };
    let Some(text) = ocr::recognize(&frame) else {
        result::message(
            "Text Extractor",
            "No text was recognized in that selection.",
        );
        return;
    };
    if text.lines.is_empty() {
        result::message(
            "Text Extractor",
            "No text was recognized in that selection.",
        );
        return;
    }
    let joined = text.joined(single_line);
    let copied = clipboard::copy_text(&joined);
    if !copied {
        result::message(
            "Text Extractor",
            "Text was read, but the clipboard could not be written.",
        );
    }
    result::text_result("Text Extractor", &joined);
}
