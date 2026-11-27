//! Brightness for panels that don't speak DDC/CI — every laptop, and any
//! internal display behind a mux. Windows keeps the backlight level in WMI
//! (`root\wmi`, `WmiMonitorBrightness` / `WmiMonitorBrightnessMethods`), which
//! is the same store the Settings app and the Fn keys drive, so reading and
//! writing it keeps the Home tab's slider honest on those machines while
//! `status::brightness` keeps trying DDC first for external monitors.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

/// Wide, NUL-terminated copy of `s`, kept alive by the caller.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A connection into this machine's `root\wmi`, with the proxy blanket that
/// lets property reads and method calls through. `CoInitializeEx` is per
/// call: the caller polls every couple of seconds and `S_FALSE` (already
/// initialized on this thread) is not an error, so there is nothing to cache.
fn services() -> Option<IWbemServices> {
    // SAFETY: COM init + locator creation + connect; no caller buffers.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = locator
            .ConnectServer(
                &BSTR::from("ROOT\\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .ok()?;
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        Some(svc)
    }
}

/// The first row of one WQL query, or `None` for an empty result.
fn first_of(svc: &IWbemServices, query: &str) -> Option<IWbemClassObject> {
    let lang = BSTR::from("WQL");
    let what = BSTR::from(query);
    // SAFETY: BSTRs outlive the call; the enumerator is heap-managed by WMI.
    unsafe {
        let rows = svc
            .ExecQuery(
                &lang,
                &what,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        let mut objs = [None::<IWbemClassObject>];
        let mut returned = 0u32;
        let _ = rows.Next(WBEM_INFINITE, &mut objs, &mut returned);
        (returned > 0).then(|| objs[0].take()).flatten()
    }
}

/// A zeroed `VT_I4` VARIANT carrying `v` (WMI's numeric params are all I4 and
/// the bindings expose the union, not a `From<i32>`).
fn variant_i32(v: i32) -> VARIANT {
    // SAFETY: every field the union is read through is written first.
    unsafe {
        let mut out: VARIANT = core::mem::zeroed();
        (*out.Anonymous.Anonymous).vt = VT_I4;
        (*out.Anonymous.Anonymous).Anonymous.lVal = v;
        out
    }
}

/// A zeroed `VT_UI1` VARIANT carrying `v`. The WDM backlight method declares
/// `Brightness` as `uint8` (CIM_UINT8) and rejects a widened `VT_I4`.
fn variant_u8(v: u8) -> VARIANT {
    // SAFETY: every field the union is read through is written first.
    unsafe {
        let mut out: VARIANT = core::mem::zeroed();
        (*out.Anonymous.Anonymous).vt = VT_UI1;
        (*out.Anonymous.Anonymous).Anonymous.bVal = v;
        out
    }
}

/// A zeroed `VT_UI1` VARIANT carrying `v`. The WDM backlight method declares
/// `Brightness` as `uint8` (CIM_UINT8) and rejects a widened `VT_I4`.

/// One property of `obj`, or `None` when it is missing or the wrong type.
fn prop(obj: &IWbemClassObject, name: &str) -> Option<VARIANT> {
    let w = wide(name);
    // SAFETY: `w` is live and NUL-terminated for the duration of the call;
    // `out` is a zeroed VARIANT that WMI fills on success.
    let mut out: VARIANT = unsafe { core::mem::zeroed() };
    unsafe { obj.Get(PCWSTR(w.as_ptr()), 0, &mut out, None, None).ok()? };
    Some(out)
}

/// The panel's brightness, 0..=100 as WMI reports it. `None` when no
/// backlight is exposed this way (every monitor is external DDC, or WMI is off).
pub fn read() -> Option<u8> {
    let svc = services()?;
    let v = prop(
        &first_of(&svc, "SELECT * FROM WmiMonitorBrightness")?,
        "CurrentBrightness",
    )?;
    // The MOF declares `uint8 CurrentBrightness`, so WMI hands back `VT_UI1`
    // (`VT_I4` is what a widened/value-type provider would send).
    // SAFETY: `vt` is checked before the VARIANT union is read.
    let n = match unsafe { v.Anonymous.Anonymous.vt } {
        VT_UI1 => (unsafe { v.Anonymous.Anonymous.Anonymous.bVal }) as i32,
        VT_I4 => unsafe { v.Anonymous.Anonymous.Anonymous.lVal },
        _ => return None,
    };
    Some(n.clamp(0, 100) as u8)
}

/// CIM_UINT8: `WmiMonitorBrightnessMethods` declares `Brightness` as `uint8`,
/// and the WDM provider type-checks the VARIANT against that on `Put`.
const CIM_UINT8: i32 = 17;

/// CIM_UINT8: `WmiMonitorBrightnessMethods` declares `Brightness` as `uint8`,
/// and the WDM provider type-checks the VARIANT against that on `Put`.

/// Set the panel's brightness, 0..=100, through `WmiSetBrightness(0, n)` on
/// the first instance the provider lists. `true` only when the method call
/// itself succeeded — an empty result stays `false`, same as the DDC path.
pub fn set(pct: u8) -> bool {
    let go = || -> Option<()> {
        let svc = services()?;
        let instance = first_of(&svc, "SELECT * FROM WmiMonitorBrightnessMethods")?;
        // SAFETY: out-params are caller-owned Options filled by WMI; the method
        // signatures are the documented WMI shape (class GetMethod, SpawnInstance,
        // Put on the spawned in-params, ExecMethod on the instance path).
        unsafe {
            let mut path = prop(&instance, "__RELPATH")?;
            if path.Anonymous.Anonymous.vt != VT_BSTR {
                return None;
            }
            let path =
                core::mem::ManuallyDrop::take(&mut (*path.Anonymous.Anonymous).Anonymous.bstrVal);
            let mut class = None;
            svc.GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class),
                None,
            )
            .ok()?;
            let class = class?;
            let mut in_sig = None;
            let mut out_sig = None;
            class
                .GetMethod(
                    PCWSTR(wide("WmiSetBrightness").as_ptr()),
                    0,
                    &mut in_sig,
                    &mut out_sig,
                )
                .ok()?;
            let in_sig = in_sig?;
            let input = in_sig.SpawnInstance(0).ok()?;
            let timeout = wide("Timeout");
            let bright = wide("Brightness");
            // `Timeout` is declared CIM_UINT32 but the WDM provider only accepts it
            // through the unchecked cimtype (0); `Brightness` must be the exact
            // CIM_UINT8 it is declared as, so pass 17.
            input
                .Put(PCWSTR(timeout.as_ptr()), 0, &variant_i32(0), 0)
                .ok()?;
            input
                .Put(PCWSTR(bright.as_ptr()), 0, &variant_u8(pct), CIM_UINT8)
                .ok()?;
            svc.ExecMethod(
                &path,
                &BSTR::from("WmiSetBrightness"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &input,
                None,
                None,
            )
            .ok()?;
        }
        Some(())
    };
    go().is_some()
}

/// Minimum gap between hardware brightness writes. A slider drag fires once
/// per mouse-move, and each DDC/WMI round-trip costs real milliseconds —
/// doing that on the window thread stalls (and kills) the app mid-drag.
const WRITE_GAP: core::time::Duration = core::time::Duration::from_millis(80);

/// Queue the latest brightness value for a writer thread that applies it at
/// most once every [`WRITE_GAP`]. Never blocks, never fails.
pub fn queue_brightness(pct: u8) {
    let pct = pct.min(100);
    // The UI reads this back right away: the panel's read-back is a 1.5 s
    // poll, so without it a slider drag would show up a poll behind.
    DESIRED.store(pct, Ordering::Relaxed);
    static ONCE: OnceLock<mpsc::Sender<u8>> = OnceLock::new();
    let tx = ONCE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<u8>();
        let _ = std::thread::spawn(move || writer_loop(rx, |v| super::status::set_brightness(v)));
        tx
    });
    let _ = tx.send(pct);
}

/// Applies the latest queued value at most once every [`WRITE_GAP`]; a burst
/// collapses to its most recent value. `write` is injected so tests can run
/// this without touching the panel, and reports whether the write landed.
fn writer_loop(rx: mpsc::Receiver<u8>, mut write: impl FnMut(u8) -> bool) {
    let mut last = Instant::now();
    while let Ok(v) = rx.recv() {
        // Drain any bursts so a fast drag writes only its most recent value.
        let mut v = v;
        while let Ok(next) = rx.try_recv() {
            v = next;
        }
        let elapsed = last.elapsed();
        if elapsed < WRITE_GAP {
            std::thread::sleep(WRITE_GAP - elapsed);
        }
        if !write(v) {
            // The panel refused the value: the read-back owns it again.
            DESIRED.store(0xFF, Ordering::Relaxed);
        }
        last = Instant::now();
    }
}

/// Cached brightness for the UI thread: `0xFF` = no answer yet.
static CACHED: AtomicU8 = AtomicU8::new(0xFF);

/// The value Arc last asked for, `0xFF` = none. It owns the value until the
/// panel confirms it: the read-back below is a 1.5 s poll of the hardware, so
/// the UI has to show the value it just wrote, not the one from before it.
static DESIRED: AtomicU8 = AtomicU8::new(0xFF);

/// The value Arc last asked for, `0xFF` = none. It owns the value until the
/// panel confirms it: the read-back below is a 1.5 s poll of the hardware, so
/// the UI has to show the value it just wrote, not the one from before it.

/// The value Arc last asked for, `0xFF` = none. It owns the value until the
/// panel confirms it: the read-back below is a 1.5 s poll of the hardware, so
/// the UI has to show the value it just wrote, not the one from before it.

/// Poll `status::brightness()` (a DDC/CI or WMI round-trip that can block for
/// hundreds of ms — or, on a busy bus mid-drag, indefinitely) on a background
/// thread so the window thread never touches hardware. Call once at boot.
pub fn start_reader() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let _ = std::thread::spawn(|| loop {
            let v = super::status::brightness();
            let v = v.unwrap_or(0xFF).min(100);
            CACHED.store(v, Ordering::Relaxed);
            // The panel caught up with what Arc asked for: from here the
            // read-back owns the value again, so a change made outside Arc
            // (the monitor's own key) still shows up.
            let d = DESIRED.load(Ordering::Relaxed);
            if v != 0xFF && d != 0xFF && d.abs_diff(v) <= 1 {
                DESIRED.store(0xFF, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(1500));
        });
    });
}

/// Non-blocking cached brightness — what the UI polls.
pub fn cached() -> Option<u8> {
    pick(
        DESIRED.load(Ordering::Relaxed),
        CACHED.load(Ordering::Relaxed),
    )
}

/// What the UI shows: Arc's own value until the panel's read-back confirms
/// it, the read-back again afterwards. `0xFF` means "no answer yet".
fn pick(desired: u8, cached: u8) -> Option<u8> {
    if desired != 0xFF {
        return Some(desired);
    }
    match cached {
        0xFF => None,
        v => Some(v),
    }
}

#[cfg(test)]
mod tests {
    use super::{pick, read, set, writer_loop, Duration, Instant};

    /// Arc's own value owns the display until the panel's read-back confirms
    /// it: the read-back is a 1.5 s poll, so the UI cannot wait for it.
    #[test]
    fn arc_value_wins_until_the_panel_confirms_it() {
        assert_eq!(pick(42, 10), Some(42), "Arc's value is the fresh one");
        assert_eq!(pick(0xFF, 42), Some(42), "the read-back owns it after");
        assert_eq!(pick(0xFF, 0xFF), None, "nothing to show yet");
    }

    /// A slider drag fires this once per mouse‑move: queuing must never block
    /// the caller, the burst must coalesce, and the final value must land.
    /// The writer is injected so this test never touches the panel.
    #[test]
    fn a_drag_burst_queues_without_blocking() {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel::<u8>();
        let (done_tx, done_rx) = channel::<Vec<u8>>();
        let _ = std::thread::spawn(move || {
            let mut wrote = Vec::new();
            writer_loop(rx, |v| {
                wrote.push(v);
                true
            });
            let _ = done_tx.send(wrote);
        });
        let start = Instant::now();
        for v in 0..=100u8 {
            tx.send(v).expect("an unbounded channel never blocks");
        }
        assert!(
            start.elapsed() < Duration::from_millis(5),
            "queueing blocked the caller for {:?}",
            start.elapsed()
        );
        drop(tx);
        let wrote = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the writer loop must terminate");
        assert_eq!(
            wrote.last(),
            Some(&100),
            "the drag's final value has to land"
        );
    }

    /// Read the panel, write the same value back, read it again: the pair has
    /// to round-trip on a machine that exposes the WMI backlight, and both
    /// calls have to fail cleanly (no panic) on one that does not. Writes the
    /// value it just read, so nothing on screen moves.
    #[test]
    fn the_roundtrip_round_trips() {
        let Some(before) = read() else {
            return;
        };
        assert!(set(before), "a readable panel must be writable");
        std::thread::sleep(core::time::Duration::from_millis(700));
        let after = read().expect("the panel answered before, it answers after");
        let diff = after.abs_diff(before);
        assert!(
            diff <= 1,
            "wrote {before}, read {after}: the provider moved by {diff}"
        );
        let _ = set(before);
    }
}

