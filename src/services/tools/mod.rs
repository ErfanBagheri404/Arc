//! Desktop utility tools opened from the Arc toolbar submenu.

pub mod capture;
pub mod draw;
pub mod font_detector;
pub mod fontmatch;
pub mod lens;
pub mod ocr;
pub mod qr;
mod qr_render;
pub mod quick_launch;
pub mod result;
pub mod snip;
pub mod text_extractor;
pub mod win;

use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use std::sync::atomic::{AtomicBool, Ordering};

const SLOTS: usize = 7;
static BUSY: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];

fn exclusive(slot: usize, name: &str, job: fn()) -> bool {
    if BUSY[slot].swap(true, Ordering::SeqCst) {
        return false;
    }
    let spawned = std::thread::Builder::new()
        .name(format!("arc-tool-{name}"))
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            // Tool workers own their message loops and several of them call
            // WinRT/COM (OCR, DirectWrite, file pickers). WinRT async on an
            // uninitialised thread fail-fasts through the thread pool, which
            // took the whole overlay down when Text Extractor was opened.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            job();
            if com {
                unsafe { CoUninitialize() };
            }
            BUSY[slot].store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        BUSY[slot].store(false, Ordering::SeqCst);
        return false;
    }
    true
}

pub fn quick_launch() -> bool {
    exclusive(0, "quick-launch", quick_launch::open)
}
pub fn qr_code() -> bool {
    exclusive(1, "qr-code", qr::open)
}
pub fn text_extractor() -> bool {
    exclusive(2, "text-extractor", text_extractor::run)
}
pub fn lens() -> bool {
    exclusive(3, "lens", lens::run)
}
pub fn font_detector() -> bool {
    exclusive(4, "font-detector", font_detector::run)
}
pub fn draw() -> bool {
    exclusive(5, "draw", draw::open)
}
