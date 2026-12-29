//! Temporary: dump the crashing thread's stack to `%TEMP%\arc_crash.log`.
//!
//! An access violation in ntdll leaves nothing behind (no panic, no log line,
//! no trace), so this attaches a filter that walks the faulting stack and
//! resolves every frame's module (and a dbghelp name when the PDB is found).
//! Opt-in via `ARC_CRASH_TRACE=1`; delete once the crash is fixed.

use std::ffi::c_void;
use windows::Win32::System::Diagnostics::Debug::{
    RtlLookupFunctionEntry, RtlVirtualUnwind, SetUnhandledExceptionFilter, CONTEXT,
    EXCEPTION_CONTINUE_SEARCH, EXCEPTION_EXECUTE_HANDLER, EXCEPTION_POINTERS,
    RTL_VIRTUAL_UNWIND_HANDLER_TYPE,
};

#[repr(C)]
struct SymbolInfo {
    size: u32,
    type_index: u32,
    reserved: [u64; 2],
    index: u32,
    size_of: u32,
    mod_base: u64,
    flags: u32,
    value: u64,
    address: u64,
    register: u32,
    scope: u32,
    tag: u32,
    name_len: u32,
    max_name_len: u32,
    name: [u16; 1024],
}

#[link(name = "dbghelp")]
extern "system" {
    fn SymInitializeW(process: *mut c_void, path: *const u16, invade: i32) -> i32;
    fn SymSetOptions(options: u32) -> u32;
    fn SymFromAddrW(process: *mut c_void, addr: u64, disp: *mut u64, sym: *mut SymbolInfo) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, addr: *const u16, module: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, len: u32) -> u32;
}

fn module_of(addr: usize) -> (String, u64) {
    let mut module = std::ptr::null_mut();
    // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | UNCHANGED_REFCOUNT
    let ok = unsafe { GetModuleHandleExW(0x4 | 0x2, addr as *const u16, &mut module) };
    if ok == 0 {
        return ("?".to_string(), 0);
    }
    let mut buf = [0u16; 260];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
    let path = String::from_utf16_lossy(&buf[..n as usize]);
    let name = path.rsplit('\\').next().unwrap_or(&path).to_lowercase();
    // An HMODULE for a loaded image is its base address.
    (name, module as u64)
}

unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
    let code = unsafe { info.as_ref() }
        .and_then(|i| unsafe { i.ExceptionRecord.as_ref() })
        .map(|r| r.ExceptionCode.0);
    // Rust panics and debugger breakpoints land here too; only real faults.
    if let Some(c) = code {
        let c = c as u32;
        if c == 0xE06D_7363 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
    }
    let mut text = format!("exception {:x}\n", code.unwrap_or(0));
    if let Some(record) =
        unsafe { info.as_ref() }.and_then(|i| unsafe { i.ExceptionRecord.as_ref() })
    {
        let addr = record.ExceptionAddress as usize;
        let (module, base) = module_of(addr);
        text.push_str(&format!(
            "at {module}+0x{:x} ({addr:x})\n",
            addr.wrapping_sub(base as usize)
        ));
        let words = record.NumberParameters.min(15) as usize;
        for (i, word) in record.ExceptionInformation[..words].iter().enumerate() {
            text.push_str(&format!("param{i}={word:x}\n"));
        }
    }
    unsafe {
        // SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES
        SymSetOptions(0x2 | 0x4 | 0x10);
        // -1 as the pseudo process handle.
        let proc = -1isize as *mut c_void;
        // dbghelp only finds the PDB when told where to look.
        let mut exe = [0u16; 260];
        let n = GetModuleFileNameW(std::ptr::null_mut(), exe.as_mut_ptr(), exe.len() as u32);
        let exe = String::from_utf16_lossy(&exe[..n as usize]);
        let dir = std::path::Path::new(&exe).parent().map(|p| p.to_path_buf());
        let wide: Vec<u16> = dir
            .as_ref()
            .map(|p| p.to_string_lossy().encode_utf16().chain(Some(0)).collect())
            .unwrap_or_default();
        let init = SymInitializeW(proc, wide.as_ptr(), 1);
        text.push_str(&format!("syminit={init}\n"));
        // RtlCaptureStackBackTrace stops at the filter's own frame, so it only
        // ever showed ntdll. Unwinding from the faulting CONTEXT with the
        // system's own x64 unwind data replays the real call chain.
        let mut frames = [0u64; 64];
        let mut n = 0usize;
        if let Some(ctx) = info.as_ref().and_then(|i| i.ContextRecord.as_ref()) {
            let mut ctx: CONTEXT = std::ptr::read(ctx);
            let mut pc = ctx.Rip;
            for _ in 0..frames.len() {
                if pc == 0 {
                    break;
                }
                frames[n] = pc;
                n += 1;
                let mut base = 0u64;
                let entry = RtlLookupFunctionEntry(pc, &mut base, None);
                if entry.is_null() {
                    // Leaf frame with no unwind data: follow the saved return
                    // address at rsp, as a debugger's heuristics would.
                    pc = *(ctx.Rsp as *const u64);
                    ctx.Rsp += 8;
                } else {
                    let mut handler_data: *mut c_void = std::ptr::null_mut();
                    let mut establisher = 0u64;
                    RtlVirtualUnwind(
                        RTL_VIRTUAL_UNWIND_HANDLER_TYPE(0),
                        base,
                        pc,
                        entry,
                        &mut ctx,
                        &mut handler_data,
                        &mut establisher,
                        None,
                    );
                    pc = ctx.Rip;
                }
            }
        }
        for &addr in frames.iter().take(n) {
            let (module, base) = module_of(addr as usize);
            let mut sym: SymbolInfo = std::mem::zeroed();
            // SYMBOL_INFOW up to and including MaxNameLen; the name follows.
            sym.size = 88;
            sym.max_name_len = sym.name.len() as u32;
            let mut disp = 0u64;
            if SymFromAddrW(proc, addr, &mut disp, &mut sym) != 0 {
                let name = String::from_utf16_lossy(&sym.name[..sym.name_len as usize]);
                let base = sym.mod_base;
                text.push_str(&format!(
                    "{module}+0x{:x} {name}+0x{disp:x}\n",
                    addr.wrapping_sub(base)
                ));
            } else {
                text.push_str(&format!("{module}+0x{:x}\n", addr.wrapping_sub(base)));
            }
        }
    }
    let _ = std::fs::write(std::env::temp_dir().join("arc_crash.log"), text);
    EXCEPTION_EXECUTE_HANDLER
}

/// Install the filter when `ARC_CRASH_TRACE` is set.
pub fn install() {
    if std::env::var_os("ARC_CRASH_TRACE").is_some() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }
}
