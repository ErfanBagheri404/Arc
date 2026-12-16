//! Arc — a dynamic-island-style overlay for Windows.
//!
//! Layers (see `docs/05-ARCHITECTURE.md`): platform → core → app → services → ui.
//! Only `platform` may touch Win32; `ui` is a pure function of state.

mod app;
mod core;
mod platform;
mod services;
mod ui;

/// Guard-page allocator, inert unless `ARC_GUARD_HEAP=1`. Heap overruns then
/// fault where they happen instead of aborting in ntdll minutes later.
#[global_allocator]
static HEAP: platform::guard::GuardHeap = platform::guard::GuardHeap;

/// Minimal stderr logger, so a failed GPU chain is visible in a console or a
/// captured log instead of vanishing. `ponytail: no file/rolling sinks, no level
/// filter — swap in `env_logger` if Arc ever needs a log file.`
struct Stderr;

/// `%TEMP%\arc.log`, opened once. `None` when the path is unwritable, which
/// only costs the file copy, never the run.
static FILE: std::sync::OnceLock<std::sync::Mutex<std::fs::File>> = std::sync::OnceLock::new();

use std::io::Write;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            // File only: a detached Arc has no console, and `eprintln!` on an
            // invalid stderr handle panics — which aborts the whole process.
            if let Some(f) = FILE.get() {
                if let Ok(mut f) = f.lock() {
                    let _ = writeln!(f, "arc {}: {}", record.level(), record.args());
                }
            }
        }
    }

    fn flush(&self) {}
}

static LOGGER: Stderr = Stderr;

fn main() -> std::process::ExitCode {
    if let Some(code) = services::net::radio_cli() {
        return code;
    }
    if let Ok(f) = std::fs::File::create(std::env::temp_dir().join("arc.log")) {
        let _ = FILE.set(std::sync::Mutex::new(f));
    }
    // Fails only if something else already claimed the global logger.
    let _ = log::set_logger(&LOGGER).map(|()| log::set_max_level(log::LevelFilter::Info));
    platform::crash::install();
    // Release aborts on panic, so without a hook a panic in any service thread
    // kills the overlay with no trace. This hook runs before the abort.
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let at = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<no location>".into());
        let path = std::env::temp_dir().join("arc_panic.log");
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| {
                writeln!(f, "{at} :: {info}")?;
                writeln!(f, "{}", std::backtrace::Backtrace::force_capture())
            });
    }));
    app::run()
}
