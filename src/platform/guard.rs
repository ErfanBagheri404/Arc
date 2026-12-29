//! Debug-only guard-page allocator: every guarded allocation ends flush against
//! an unreadable page, so a one-byte heap overrun faults on the writing
//! instruction instead of surfacing minutes later as 0xC0000374 in ntdll.
//!
//! Off unless `ARC_GUARD_HEAP=1`. Each block gets its own VirtualAlloc region
//! rounded to a page: the block sits at the end of the committed part, the page
//! after it is `PAGE_NOACCESS`. Regions are sized to the block, so big buffers
//! (grabs, capture queues) are guarded too, up to 16 MiB, or `ARC_GUARD_MAX`
//! MiB. `ARC_GUARD_MIN` guards only blocks at least that big (bisecting which
//! size class corrupts). Guarded commit is capped at 256 MiB; past it blocks
//! fall back to `System`.
//!
//! Ownership in `dealloc` comes from a side table: the region base cannot be
//! derived from the block pointer once regions are size-rounded. The table is a
//! `Vec` behind a mutex - this is a debugging allocator, not a fast one.
//!
//! `ponytail: overruns only - no underrun page, no double-free ledger. Add a
//! front guard page + per-block stamp if a corruptor ever writes before a block.`

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;

pub struct GuardHeap;

/// Largest guarded block (bytes).
const MAX: usize = 16 << 20;
/// Total guarded commit cap (bytes).
const BUDGET: usize = 256 << 20;

/// `0` unknown, `1` off, `2` on. Read once per process from the environment.
static MODE: AtomicU8 = AtomicU8::new(0);
static ONCE: AtomicBool = AtomicBool::new(false);
/// Only blocks at least this big are guarded (`ARC_GUARD_MIN`, default 0).
static MIN: AtomicU32 = AtomicU32::new(0);
/// Largest guarded block (`ARC_GUARD_MAX` MiB, default `MAX`).
static LIMIT: AtomicUsize = AtomicUsize::new(0);
/// Live guarded commit (bytes), for the budget.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// `(block ptr, region base)` for every live guarded block.
static TABLE: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

unsafe extern "system" {
    fn GetEnvironmentVariableW(name: *const u16, buf: *mut u16, size: u32) -> u32;
}

/// Decimal value of an environment variable whose name is `name`.
fn env_u32(name: &[u16]) -> u32 {
    let mut buf = [0u16; 12];
    let n = unsafe { GetEnvironmentVariableW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    let mut v: u32 = 0;
    for &c in &buf[..(n.min(buf.len() as u32) as usize)] {
        if !(b'0' as u16..=b'9' as u16).contains(&c) {
            break;
        }
        v = v
            .saturating_mul(10)
            .saturating_add(u32::from(c - b'0' as u16));
    }
    v
}

/// Whether guard pages are enabled for this process.
fn on() -> bool {
    match MODE.load(Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    if ONCE.swap(true, Ordering::Relaxed) {
        return MODE.load(Ordering::Relaxed) == 2;
    }
    let mut buf = [0u16; 8];
    // Direct kernel32 link: `std::env::var` allocates, which re-enters this
    // allocator before `MODE` is known.
    const NAME: [u16; 15] = [65, 82, 67, 95, 71, 85, 65, 82, 68, 95, 72, 69, 65, 80, 0];
    const MINNAME: [u16; 14] = [65, 82, 67, 95, 71, 85, 65, 82, 68, 95, 77, 73, 78, 0];
    const MAXNAME: [u16; 14] = [65, 82, 67, 95, 71, 85, 65, 82, 68, 95, 77, 65, 88, 0];
    let n = unsafe { GetEnvironmentVariableW(NAME.as_ptr(), buf.as_mut_ptr(), 8) };
    let hit = n == 1 && (buf[0] == b'1' as u16 || buf[0] == b'y' as u16);
    if hit {
        MIN.store(env_u32(&MINNAME), Ordering::Relaxed);
        // MiB; `0` keeps the 16 MiB default cap.
        LIMIT.store((env_u32(&MAXNAME) as usize) << 20, Ordering::Relaxed);
    }
    MODE.store(if hit { 2 } else { 1 }, Ordering::Relaxed);
    hit
}

fn limit() -> usize {
    match LIMIT.load(Ordering::Relaxed) {
        0 => MAX,
        v => v,
    }
}

impl GuardHeap {
    /// `None` when the block is too big, too aligned, or over the guard budget.
    fn carve(layout: Layout) -> Option<*mut u8> {
        if layout.size() == 0 || layout.size() > limit() || layout.align() > 4096 {
            return None;
        }
        if layout.size() < MIN.load(Ordering::Relaxed) as usize {
            return None;
        }
        use windows::Win32::System::Memory::{
            VirtualAlloc, VirtualProtect, MEM_COMMIT, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE,
        };
        // Committed span holding the block plus one trailing guard page.
        let span = (layout.size() + 0xFFF) & !0xFFF;
        if LIVE.load(Ordering::Relaxed) + span + 0x1000 > BUDGET {
            return None;
        }
        unsafe {
            let base = VirtualAlloc(
                None,
                span + 0x1000,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            ) as *mut u8;
            if base.is_null() {
                return None;
            }
            let mut old = Default::default();
            let _ = VirtualProtect(base.add(span) as *const _, 0x1000, PAGE_NOACCESS, &mut old);
            // Flush the block against the guard page so overflow lands there.
            let end = base as usize + span;
            let ptr = (end - layout.size()) & !(layout.align() - 1);
            if let Ok(mut t) = TABLE.lock() {
                t.push((ptr, base as usize));
            }
            LIVE.fetch_add(span + 0x1000, Ordering::Relaxed);
            Some(ptr as *mut u8)
        }
    }

    /// Region base for `ptr`, if it is a guarded block; removes the table row.
    fn release(ptr: *mut u8) -> Option<*mut u8> {
        let mut t = TABLE.lock().ok()?;
        let i = t.iter().position(|(p, _)| *p == ptr as usize)?;
        let (_, base) = t.swap_remove(i);
        Some(base as *mut u8)
    }
}

unsafe impl GlobalAlloc for GuardHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if on() {
            if let Some(p) = Self::carve(layout) {
                return p;
            }
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { self.alloc(layout) };
        if !p.is_null() {
            unsafe { std::ptr::write_bytes(p, 0, layout.size()) }
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if on() {
            if let Some(base) = Self::release(ptr) {
                use windows::Win32::System::Memory::{VirtualFree, MEM_RELEASE};
                let _ = unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
                let span = (layout.size() + 0xFFF) & !0xFFF;
                LIVE.fetch_sub(span + 0x1000, Ordering::Relaxed);
                return;
            }
        }
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = Layout::from_size_align_unchecked(new_size, layout.align());
        let p = unsafe { self.alloc(new_layout) };
        if !p.is_null() {
            let n = layout.size().min(new_size);
            unsafe { std::ptr::copy_nonoverlapping(ptr, p, n) }
            unsafe { self.dealloc(ptr, layout) }
        }
        p
    }
}
