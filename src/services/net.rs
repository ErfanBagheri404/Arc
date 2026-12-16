//! Network state: internet reachability and VPN adapter status.
//!
//! Both facts come from cheap, allocation-free calls on the app's own thread,
//! so there is no worker and no snapshot type. `InternetGetConnectedState` is
//! the OS's own answer to "do I have a link" (DynamicNotch's offline HUD),
//! and the interface table's descriptions tell us whether a VPN tunnel
//! adapter exists — every Windows VPN driver names itself `... VPN`
//! (WireGuard Tunnel, AnyConnect VPN, L2TP VPN…), so a case-insensitive
//! substring match classifies them without touching the registry or
//! spawning anything.
//!
//! Reachability is deliberately the OS's link answer, not a ping: no probe
//! traffic, no false "offline" behind a captive portal, and it is what the
//! Windows tray icon itself reports.
//!
//! `INTERNET_CONNECTION_*` flags live in `Win32::Networking::WinInet` and the
//! interface table in `Win32::NetworkManagement::IpHelper`.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};

use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::Networking::WinInet::{
    InternetGetConnectedState, INTERNET_CONNECTION_LAN, INTERNET_CONNECTION_MODEM,
};

/// Both facts at once, so the caller polls once per frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetState {
    /// The OS reports some network connection.
    pub online: bool,
    /// Name of a VPN/tunnel adapter that is present, e.g. `WireGuard Tunnel`.
    pub vpn: Option<String>,
    /// The WiFi network we are joined to, when it can be named at all.
    pub ssid: Option<String>,
    /// Whether the WiFi radio is on, when it can be queried.
    pub wifi: Option<bool>,
    /// Whether the Bluetooth radio is on, when it can be queried.
    pub bluetooth: Option<bool>,
}

/// Read every field now. At the HUD's 2 Hz this is a handful of syscall-cheap
/// queries; the radios share one cached WinRT pass on the worker.
///
/// `want_bt` gates the radio probe: WinRT's `Radio::GetRadiosAsync` spins an
/// async worker and a thread to await, so it only runs while Home or a picker
/// sheet (the places the values are drawn and toggled) is on screen. Every
/// other tab reads `wifi`/`bluetooth: None`.
pub fn sample(want_bt: bool) -> NetState {
    let (wifi, bluetooth) = if want_bt { radios_on() } else { (None, None) };
    NetState {
        online: {
            crate::app::STAGE.store(30, std::sync::atomic::Ordering::Relaxed);
            online()
        },
        vpn: {
            crate::app::STAGE.store(31, std::sync::atomic::Ordering::Relaxed);
            vpn_tunnel()
        },
        ssid: {
            crate::app::STAGE.store(32, std::sync::atomic::Ordering::Relaxed);
            wifi_ssid()
        },
        wifi,
        bluetooth,
    }
}

/// Last Bluetooth answer published by the worker: 1 on, 0 off, 2 unknown.
static BT: AtomicU8 = AtomicU8::new(2);
/// Guard so a wedged probe is never started twice.
static BT_BUSY: AtomicBool = AtomicBool::new(false);
/// Bumped by every user toggle. A probe that started before the toggle carries
/// the old value and its stale answer is dropped instead of flipping the switch
/// back while Windows catches up.
static RADIO_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Work for the WinRT threads. Radio reads and toggles live on the radio
/// threads; pair enumeration has its own so a wedged read cannot block it.
enum RtJob {
    RadioState,
    BtSet(bool),
    WifiSet(bool),
    BtScan,
}

impl RtJob {
    fn name(&self) -> &'static str {
        match self {
            RtJob::RadioState => "RadioState",
            RtJob::BtSet(_) => "BtSet",
            RtJob::WifiSet(_) => "WifiSet",
            RtJob::BtScan => "BtScan",
        }
    }
}

/// A long-lived MTA thread that owns every WinRT value it touches.
///
/// Spawning a fresh apartment per probe tore COM state down on thread exit
/// while async callbacks were still in flight — the heap corruption that
/// crashed arc.exe inside ntdll and Radios.dll. So the threads live forever.
fn spawn(name: &str, handle: fn(RtJob)) -> Sender<RtJob> {
    let (tx, rx) = mpsc::channel::<RtJob>();
    let name = name.to_string();
    let _ = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            // SAFETY: a fresh worker is an uninitialised apartment, so this is
            // the one legal init; WinRT values stay on this thread.
            unsafe {
                windows::Win32::System::WinRT::RoInitialize(
                    windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
                )
            }
            .ok();
            while let Ok(job) = rx.recv() {
                log::info!("{name} job {}", job.name());
                handle(job);
            }
        });
    tx
}

/// Same worker loop, but without `RoInitialize`.
///
/// Only for workers that never touch WinRT in-process and merely re-launch
/// this exe (`--radio-query`, `--radio-set`): creating a process from a
/// thread with an MTA apartment corrupted ntdll's CSR heap and killed the
/// app inside `CreateProcessW`/`RtlAllocateHeap` every ~2 minutes.
fn spawn_plain(name: &str, handle: fn(RtJob)) -> Sender<RtJob> {
    let (tx, rx) = mpsc::channel::<RtJob>();
    let name = name.to_string();
    let _ = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                log::info!("{name} job {}", job.name());
                handle(job);
            }
        });
    tx
}

/// Reads and toggles share this one thread on purpose. Two WinRT threads
/// calling into Radios.dll at once (a probe landing inside a set) corrupted
/// its COM state and took the process down in an access violation; earlier,
/// two concurrent `GetRadiosAsync` calls wedged `SetStateAsync` forever.
/// Serialising every radio call here costs at most one probe before a toggle,
/// and `wait_op` keeps a wedged call from holding the thread.
fn rt_radio() -> &'static Sender<RtJob> {
    static RT: OnceLock<Sender<RtJob>> = OnceLock::new();
    RT.get_or_init(|| {
        // Plain thread on purpose: this worker never calls WinRT in-process —
        // it only re-launches the helper child. `CreateProcessW` from an
        // MTA-initialised thread corrupted ntdll's CSR heap and killed arc.exe
        // inside `RtlAllocateHeap` after a couple of minutes (~8 probes).
        spawn_plain("radio-helper", |job| match job {
            RtJob::RadioState => {
                let epoch = RADIO_EPOCH.load(AtomicOrdering::SeqCst);
                // A failed probe answers nothing: keep the cache rather
                // than blanking the switches.
                if let Some((wifi, bt)) = probe_child() {
                    // Drop the answer if a toggle landed while the probe was
                    // running; it describes the old state.
                    if RADIO_EPOCH.load(AtomicOrdering::SeqCst) == epoch {
                        WIFI.store(wifi.map_or(2, u8::from), AtomicOrdering::Relaxed);
                        BT.store(bt.map_or(2, u8::from), AtomicOrdering::Relaxed);
                    }
                }
                BT_BUSY.store(false, AtomicOrdering::Relaxed);
            }
            RtJob::BtSet(on) => spawn_radio_set("bt", on),
            RtJob::WifiSet(on) => spawn_radio_set("wifi", on),
            RtJob::BtScan => log::warn!("BtScan on the radio thread"),
        })
    })
}

/// Pair enumeration runs here so a wedged radio call never swallows the
/// picker's list. The thread lives forever like the others.
fn rt_bt() -> &'static Sender<RtJob> {
    static RT: OnceLock<Sender<RtJob>> = OnceLock::new();
    RT.get_or_init(|| {
        spawn("bt-scan", |job| match job {
            RtJob::BtScan => {
                let mut devs = bt_devices_probe();
                devs.sort_by(|a, b| {
                    b.connected
                        .cmp(&a.connected)
                        .then_with(|| a.name.cmp(&b.name))
                });
                *BT_DEVS.lock().unwrap_or_else(|e| e.into_inner()) = (false, devs);
            }
            _ => log::warn!("non-scan job on bt thread"),
        })
    })
}

/// The first Bluetooth radio's `State == On`, or `None` if there is no radio
/// or the query fails. The kind filter matters on machines that report an
/// "Unknown" or "Cellular" radio first.
///
/// `GetRadiosAsync(..).join()` blocks its *calling* thread until the Radio
/// manager answers. When that stack is wedged it never answers, and on the
/// app thread that was an AppHang, so the join runs on a worker and this only
/// ever reads the cache. A wedged probe leaves `BT_BUSY` set: the tile shows
/// nothing from then on, which beats freezing the window.
/// Both radio states, `(wifi, bluetooth)`, from one `GetRadiosAsync` pass.
/// A kind the machine lacks comes back `None`.
fn radios_on() -> (Option<bool>, Option<bool>) {
    if !BT_BUSY.swap(true, AtomicOrdering::Relaxed) {
        // A probe per frame is what wedged the Radio manager in the first
        // place: open a sheet and the frame loop kept asking until the factory
        // call blocked and every later click queued behind the corpse. One
        // probe a second keeps the switches honest when the OS flips a radio
        // behind the app (F11, vendor keys); the cache answers in between.
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        let now = std::time::Instant::now();
        let start = *START.get_or_init(|| now);
        static LAST: AtomicU64 = AtomicU64::new(0);
        let ms = now.duration_since(start).as_millis() as u64;
        let seen = LAST.load(AtomicOrdering::Relaxed);
        if ms.saturating_sub(seen) >= 15_000
            && LAST
                .compare_exchange(seen, ms, AtomicOrdering::Relaxed, AtomicOrdering::Relaxed)
                .is_ok()
        {
            let _ = rt_radio().send(RtJob::RadioState);
        } else {
            BT_BUSY.store(false, AtomicOrdering::Relaxed);
        }
    }
    let read = |a: &AtomicU8| match a.load(AtomicOrdering::Relaxed) {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    };
    (read(&WIFI), read(&BT))
}

/// The cached Bluetooth radio state, querying on the worker if idle.
pub fn bluetooth_on() -> Option<bool> {
    radios_on().1
}

/// How long a WinRT async op may run before the worker walks away.
const PROBE_MS: u64 = 2_000;
const SET_MS: u64 = 5_000;

/// Waits up to `ms` for a WinRT async op, then gives up.
///
/// `.join()` blocks forever when the Radio manager never completes a call —
/// seen right after a toggle — and every WinRT call shares one worker, so one
/// wedged `GetRadiosAsync` silently ended every later radio action. Polling
/// `Status()` lets the worker abandon the op and keep serving.
fn wait_op<T: windows_core::RuntimeType + 'static>(
    op: &windows_future::IAsyncOperation<T>,
    ms: u64,
) -> Option<T> {
    use std::time::{Duration, Instant};
    use windows_future::AsyncStatus;
    let deadline = Instant::now() + Duration::from_millis(ms);
    let mut last = None;
    loop {
        match op.Status() {
            Ok(s) if Some(s) != last => {
                log::info!("probe: status {s:?}");
                last = Some(s);
                continue;
            }
            Ok(AsyncStatus::Completed) => return op.GetResults().ok(),
            Ok(AsyncStatus::Started) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => return None,
        }
    }
}

thread_local! {
    /// The radios, enumerated once in the helper child. Re-calling
    /// `GetRadiosAsync` every probe blocked the Radio manager after a couple
    /// of calls (the switch then read stale and every toggle queued behind
    /// the hung call forever); the cached objects answer `State()` fine and
    /// are the only place WinRT creates Radio values.
    ///
    /// Child-only: Radios.dll corrupts its heap inside a long-lived process
    /// (a bare state probe took arc.exe down after ~2 minutes), so no radio
    /// call runs in the app — see [`probe_child`].
    static RADIOS: std::cell::RefCell<Vec<windows::Devices::Radios::Radio>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// One long-lived radio helper child (`--radio-serve`), started on the first
/// call and reused for every query and set.
///
/// Creating a throwaway child per probe put `CreateProcessW` on the radio
/// thread every few seconds, and that path kept taking the app down inside
/// ntdll (`CsrCaptureMessageMultiUnicodeStringsInPlace`). One child per app
/// lifetime stops the churn. Radios.dll still lives outside the app, and if
/// the helper dies the next call spawns a fresh one.
struct Helper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

static HELPER: std::sync::Mutex<Option<Helper>> = std::sync::Mutex::new(None);

/// Send one command line to the helper and return its one line of reply.
fn helper_call(line: &str) -> Option<String> {
    use std::io::{BufRead, Write};
    let mut slot = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    let dead = slot
        .as_mut()
        .map(|h| matches!(h.child.try_wait(), Ok(Some(_))))
        .unwrap_or(false);
    if dead {
        *slot = None;
    }
    if slot.is_none() {
        use std::os::windows::process::CommandExt as _;
        let mut cmd = std::process::Command::new(radio_exe()?);
        cmd.arg("--radio-serve")
            .creation_flags(0x0800_0000)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = std::io::BufReader::new(child.stdout.take()?);
        log::info!("radio helper: started {}", child.id());
        *slot = Some(Helper {
            child,
            stdin,
            stdout,
        });
    }
    let mut out = String::new();
    let ok = {
        let h = slot.as_mut()?;
        writeln!(h.stdin, "{line}")
            .and_then(|()| h.stdin.flush())
            .is_ok()
            && h.stdout.read_line(&mut out).is_ok()
    };
    if !ok || out.is_empty() {
        if let Some(mut h) = slot.take() {
            let _ = h.child.kill();
        }
        return None;
    }
    Some(out.trim().to_string())
}

/// Both radio states from the helper child. `None` when it fails, so a bad
/// probe leaves the switches as they were.
fn probe_child() -> Option<(Option<bool>, Option<bool>)> {
    if std::env::var_os("ARC_NO_RADIO_QUERY").is_some() {
        return None;
    }
    let text = helper_call("q")?;
    log::info!("radio query: {text}");
    let mut wifi = None;
    let mut bt = None;
    for field in text.split_whitespace() {
        let Some((key, val)) = field.split_once('=') else {
            continue;
        };
        let val = match val {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        match key {
            "wifi" => wifi = val,
            "bt" => bt = val,
            _ => {}
        }
    }
    Some((wifi, bt))
}

fn radio_states_probe() -> Option<(Option<bool>, Option<bool>)> {
    use windows::Devices::Radios::{Radio, RadioKind, RadioState};

    RADIOS.with(|cell| {
        let mut radios = cell.borrow_mut();
        if radios.is_empty() {
            log::info!("probe: enumerate");
            let found = Radio::GetRadiosAsync()
                .ok()
                .and_then(|op| wait_op(&op, PROBE_MS))?;
            for i in 0..found.Size().ok()? {
                if let Ok(radio) = found.GetAt(i) {
                    radios.push(radio);
                }
            }
            log::info!("probe: cached {}", radios.len());
        }
        let mut wifi = None;
        let mut bt = None;
        for radio in radios.iter() {
            let Ok(kind) = radio.Kind() else { continue };
            let on = radio.State().ok() == Some(RadioState::On);
            match kind {
                RadioKind::WiFi => wifi = Some(on),
                RadioKind::Bluetooth => bt = Some(on),
                _ => {}
            }
        }
        Some((wifi, bt))
    })
}

/// Radio set through the helper child (`s <kind> on|off`).
fn spawn_radio_set(kind: &str, on: bool) {
    log::info!("radio set {kind} -> {on}");
    let line = format!("s {kind} {}", if on { "on" } else { "off" });
    match helper_call(&line) {
        Some(reply) => log::info!("radio set done: {reply}"),
        None => log::error!("radio set: helper unavailable"),
    }
}

/// The exe every radio helper re-launches. Tests run from
/// `deps/arc-<hash>.exe`, which is a libtest harness and does not speak
/// `--radio-set`; they point this at the real binary instead.
fn radio_exe() -> Option<std::path::PathBuf> {
    std::env::var_os("ARC_RADIO_HELPER")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

/// Child half of the radio helper. `None` when this process is the app.
/// Every WinRT radio call happens here: inside the long-lived app the same
/// calls corrupt Radios.dll's heap and kill it.
pub fn radio_cli() -> Option<std::process::ExitCode> {
    use windows::Devices::Radios::RadioKind;
    let mut args = std::env::args().skip(1);
    let mode = args.next()?;
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }
    if mode == "--radio-serve" {
        return Some(radio_serve());
    }
    // Never let a wedged radio call keep the helper alive.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(8));
        std::process::exit(3);
    });
    if mode == "--radio-query" {
        let (wifi, bt) = radio_states_probe().unwrap_or((None, None));
        println!("wifi={} bt={}", flag(wifi), flag(bt));
        return Some(std::process::ExitCode::SUCCESS);
    }
    let kind = match args.next().as_deref() {
        Some("bt") => RadioKind::Bluetooth,
        Some("wifi") => RadioKind::WiFi,
        _ => return Some(std::process::ExitCode::FAILURE),
    };
    let on = args.next().as_deref() == Some("on");
    let ok = set_radio_now(kind, on) == Some(on);
    Some(if ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    })
}

fn flag(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "1",
        Some(false) => "0",
        None => "-",
    }
}

/// Serve `q` / `s <kind> on|off` lines until stdin closes.
///
/// Every WinRT call runs on one dedicated thread so the cached radio
/// instances stay apartment-bound; the loop gives a command six seconds and
/// exits (which the parent sees as EOF) if Radios.dll wedges.
fn radio_serve() -> std::process::ExitCode {
    use std::io::{BufRead, Write};
    let (job_tx, job_rx) = std::sync::mpsc::channel::<String>();
    let (reply_tx, reply_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            );
        }
        for line in job_rx {
            if reply_tx.send(serve_cmd(&line)).is_err() {
                break;
            }
        }
    });
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if job_tx.send(line).is_err() {
            break;
        }
        match reply_rx.recv_timeout(std::time::Duration::from_secs(6)) {
            Ok(reply) => {
                if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
            Err(_) => return std::process::ExitCode::from(3),
        }
    }
    std::process::ExitCode::SUCCESS
}

fn serve_cmd(line: &str) -> String {
    use windows::Devices::Radios::RadioKind;
    let mut it = line.split_whitespace();
    match it.next() {
        Some("q") => {
            let (wifi, bt) = radio_states_probe().unwrap_or((None, None));
            format!("wifi={} bt={}", flag(wifi), flag(bt))
        }
        Some("s") => {
            let kind = match it.next() {
                Some("bt") => RadioKind::Bluetooth,
                Some("wifi") => RadioKind::WiFi,
                _ => return "err=kind".into(),
            };
            let on = it.next() == Some("on");
            let ok = set_radio_now(kind, on) == Some(on);
            format!("ok={}", u8::from(ok))
        }
        _ => "err=cmd".into(),
    }
}

/// Set the first Bluetooth radio's state, optimistically.
///
/// Both WinRT joins here block their caller, so the request runs on the
/// radio worker and this reports the requested state at once; the next probe
/// publishes what actually happened.
///
/// Sets share the probe thread on purpose: two apartments calling into
/// Radios.dll at once wedged the manager (and crashed it) before. The worker
/// answers from its cached radios, so a set never re-enumerates — that
/// repeated `GetRadiosAsync` is what used to wedge the queue for good.
pub fn set_bluetooth(on: bool) -> Option<bool> {
    RADIO_EPOCH.fetch_add(1, AtomicOrdering::SeqCst);
    BT.store(u8::from(on), AtomicOrdering::Relaxed);
    if let Err(e) = rt_radio().send(RtJob::BtSet(on)) {
        log::error!("bt set send failed: {e}");
    }
    Some(on)
}

/// Last WiFi answer published by a setter: 1 on, 0 off, 2 unknown.
static WIFI: AtomicU8 = AtomicU8::new(2);

/// Turn the WiFi radio on/off, optimistically — the WinRT joins block, so they
/// run on a worker and the caller gets the requested state at once.
pub fn set_wifi(on: bool) -> Option<bool> {
    RADIO_EPOCH.fetch_add(1, AtomicOrdering::SeqCst);
    WIFI.store(u8::from(on), AtomicOrdering::Relaxed);
    if let Err(e) = rt_radio().send(RtJob::WifiSet(on)) {
        log::error!("wifi set send failed: {e}");
    }
    Some(on)
}

/// The last state a setter asked for, or `None` before the first toggle. The
/// SSID is the honest "is it up" answer; this only says what we requested.
pub fn wifi_requested() -> Option<bool> {
    match WIFI.load(AtomicOrdering::Relaxed) {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

/// Flip the first radio of `kind`. Both WinRT waits block the caller, so this
/// only ever runs on the radio worker.
fn set_radio_now(kind: windows::Devices::Radios::RadioKind, on: bool) -> Option<bool> {
    use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioState};
    let radios = Radio::GetRadiosAsync()
        .ok()
        .and_then(|o| wait_op(&o, SET_MS))?;
    let radio = (0..radios.Size().ok()?)
        .filter_map(|i| radios.GetAt(i).ok())
        .find(|r| r.Kind().ok() == Some(kind))?;
    log::info!("radio set start {kind:?} -> {on}");
    let res = radio
        .SetStateAsync(if on {
            RadioState::On
        } else {
            // `Disabled` is the policy state; SetStateAsync rejects it
            // with E_INVALIDARG. Only On and Off are settable.
            RadioState::Off
        })
        .ok()
        .and_then(|op| wait_op(&op, SET_MS));
    let cache = if kind == windows::Devices::Radios::RadioKind::Bluetooth {
        &BT
    } else {
        &WIFI
    };
    // A failed set leaves the radio where it was; clear the cache so the
    // next probe reports the truth instead of what we wished for.
    log::info!("radio {kind:?} -> {on}: {res:?}");
    cache.store(
        if res == Some(RadioAccessStatus::Allowed) {
            u8::from(on)
        } else {
            2
        },
        AtomicOrdering::Relaxed,
    );
    res.map(|_| on)
}

/// Whether the machine currently reports a network connection.
///
/// `INTERNET_CONNECTION` is the aggregate "we have a connection" bit; the
/// LAN and MODEM bits say how. Only the aggregate matters here, and a
/// failed query reads as offline: a HUD claiming "online" when we cannot tell
/// would be a lie, and this is the state the Windows tray icon also shows.
pub fn online() -> bool {
    let mut flags = windows::Win32::Networking::WinInet::INTERNET_CONNECTION(0);
    // SAFETY: `flags` is a live out-param for the call's duration.
    if unsafe { InternetGetConnectedState(&mut flags, None) }.is_err() {
        return false;
    }
    flags.0 & (INTERNET_CONNECTION_LAN.0 | INTERNET_CONNECTION_MODEM.0) != 0
}

/// The first VPN-looking adapter's description, or `None`.
///
/// `GetIfTable2` allocates the table, so it is freed here with
/// `FreeMibTable` the moment we are done with it: no drop-glue struct, and
/// `name` is an owned `String` so nothing borrows the table across the free.
pub fn vpn_tunnel() -> Option<String> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: `table` is a live out-param written only on success.
    if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
        return None;
    }
    let name = unsafe { vpn_name_in_table(table) };
    // SAFETY: `table` is an owned allocation from `GetIfTable2`; the `name`
    // we return is an owned `String`, so nothing still borrows it.
    unsafe { FreeMibTable(table as *mut _) };
    name
}

/// Borrow a VPN-looking description out of a live table.
///
/// # Safety
///
/// `table` must be a valid pointer from a successful `GetIfTable2`.
unsafe fn vpn_name_in_table(table: *mut MIB_IF_TABLE2) -> Option<String> {
    // SAFETY: `table` is valid and owned by the caller.
    let table_ref = unsafe { &*table };
    let rows = unsafe {
        std::slice::from_raw_parts(table_ref.Table.as_ptr(), table_ref.NumEntries as usize)
    };
    rows.iter().find_map(|row| {
        let units: Vec<u16> = row
            .Description
            .iter()
            .copied()
            .take_while(|c| *c != 0)
            .collect();
        if units.is_empty() {
            return None;
        }
        let name = String::from_utf16(&units).ok()?;
        looks_like_vpn(&name).then_some(name)
    })
}

/// The SSID of the current WiFi connection, when there is one.
///
/// Open a client handle, enumerate interfaces, ask the first connected one for
/// its `wlan_intf_opcode_current_connection` blob, free it, close the handle.
/// Machines with no radio answer the enum with an empty list, and this returns
/// `None` — the "no name to show" case the HUD already handles.
pub fn wifi_ssid() -> Option<String> {
    use windows::Win32::NetworkManagement::WiFi::{
        wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanCloseHandle,
        WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
        WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
    };

    // SAFETY: all four WLAN calls below are plain out-param reads on handles
    // this function opens and closes within its own scope.
    let mut handle = Default::default();
    // SAFETY: out-params written by the service.
    if unsafe { WlanOpenHandle(2, None, &mut Default::default(), &mut handle) } != 0 {
        return None;
    }

    let name = (|| {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: `list` is a live out-param written only on success.
        if unsafe { WlanEnumInterfaces(handle, None, &mut list) } != 0 || list.is_null() {
            return None;
        }
        // SAFETY: `list` is valid until `WlanFreeMemory`; `ssid` is owned, so
        // nothing borrows the allocation across the free at the bottom.
        let ssid = unsafe {
            let list_ref = &*list;
            let mut ssid = None;
            for i in 0..list_ref.dwNumberOfItems {
                let iface = &list_ref.InterfaceInfo[i as usize];
                if iface.isState != wlan_interface_state_connected {
                    continue;
                }
                let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
                let mut size = 0u32;
                let query = WlanQueryInterface(
                    handle,
                    &iface.InterfaceGuid,
                    wlan_intf_opcode_current_connection,
                    None,
                    &mut size,
                    &mut data,
                    None,
                );
                if query != 0 || data.is_null() {
                    continue;
                }
                // SAFETY (outer block): the blob for this opcode is a
                // `WLAN_CONNECTION_ATTRIBUTES`.
                let conn = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                let raw = &conn.wlanAssociationAttributes.dot11Ssid;
                let n = (raw.uSSIDLength as usize).min(raw.ucSSID.len());
                if n > 0 {
                    ssid = Some(ssid_string(&raw.ucSSID[..n]));
                }
                // `data` is a service allocation, freed immediately.
                WlanFreeMemory(data as *const _);
                if ssid.is_some() {
                    break;
                }
            }
            let _ = list_ref;
            ssid
        };
        // SAFETY: `list` is the owned allocation from `WlanEnumInterfaces`.
        unsafe { WlanFreeMemory(list as *const _) };
        ssid
    })();

    // SAFETY: the handle was opened above and is closed exactly once.
    unsafe { WlanCloseHandle(handle, None) };
    name
}

/// SSIDs are UTF-8 by the 802.11 standard; latin-1 is the fallback for the
/// access points that ignore it, so a hotspot name never becomes U+FFFD.
fn ssid_string(raw: &[u8]) -> String {
    String::from_utf8(raw.to_vec())
        .unwrap_or_else(|_| raw.iter().map(|&b| b as char).collect())
        .trim()
        .to_string()
}

/// Every VPN driver Windows ships describes its adapter with `VPN`,
/// `Tunnel` or `WireGuard` in the name. Case-insensitive, so a user's custom
/// description ("home VPN") classifies too.
fn looks_like_vpn(description: &str) -> bool {
    let d = description.to_ascii_uppercase();
    d.contains("VPN") || d.contains("TUNNEL") || d.contains("WIREGUARD")
}

/// One HTTPS GET that returns raw bytes, capped at `cap` bytes. `None` on any
/// failure: callers (pet downloads) tolerate soft failures as \"not installed\".
pub fn get_bytes(url: &str, cap: usize) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinInet::{
        InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_RELOAD, INTERNET_FLAG_SECURE,
        INTERNET_OPEN_TYPE_PRECONFIG,
    };
    let agent: Vec<u16> = "Arc\0".encode_utf16().collect();
    let mut wide: Vec<u16> = url.encode_utf16().collect();
    wide.push(0);
    // SAFETY: WinINet calls are well-formed; handles are guarded.
    unsafe {
        let h = InternetOpenW(
            PCWSTR(agent.as_ptr()),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            None,
            None,
            0,
        );
        if h.is_null() {
            return None;
        }
        struct S(*const core::ffi::c_void);
        impl Drop for S {
            fn drop(&mut self) {
                unsafe {
                    let _ = InternetCloseHandle(self.0);
                }
            }
        }
        let _s = S(h);
        let flags = INTERNET_FLAG_SECURE | INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE;
        let file = InternetOpenUrlW(h, PCWSTR(wide.as_ptr()), None, flags, None);
        if file.is_null() {
            return None;
        }
        let _f = S(file);
        let mut body = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut n = 0u32;
            if InternetReadFile(file, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).is_err()
                || n == 0
            {
                break;
            }
            body.extend_from_slice(&buf[..n as usize]);
            if body.len() > cap {
                break;
            }
        }
        if body.is_empty() {
            None
        } else {
            Some(body)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vpn_classification_covers_every_shipped_driver() {
        for name in [
            "WireGuard Tunnel",
            "Cisco AnyConnect VPN",
            "VPN Adapter",
            "IKEv2 VPN",
            "Ethernet 2",
        ] {
            assert_eq!(looks_like_vpn(name), !name.contains("Ethernet"), "{name}");
        }
    }

    #[test]
    fn sampling_never_panics_and_is_consistent_with_its_parts() {
        let s = sample(true);
        assert_eq!(s.online, online());
        // VPN name, when present, actually looks like one.
        if let Some(v) = &s.vpn {
            assert!(looks_like_vpn(v), "{v}");
        }
    }

    /// Real radio, real driver. Run with `cargo test radio_ -- --ignored`.
    #[test]
    #[ignore = "needs a wireless radio"]
    fn scan_lists_networks() {
        let aps = scan_now();
        assert!(!aps.is_empty(), "scan found no networks");
        assert!(aps.iter().all(|a| !a.ssid.is_empty()));
        assert!(aps.iter().all(|a| a.signal <= 100));
    }

    /// Point the UI path at the real binary: the test harness cannot act as
    /// the `--radio-set` child.
    fn use_helper() {
        let exe = std::env::current_exe().expect("test exe");
        let app = exe.ancestors().nth(2).expect("target dir").join("arc.exe");
        std::env::set_var("ARC_RADIO_HELPER", app);
    }

    /// Off and back on through the same path the UI takes. Ignored because it
    /// yanks the real radio; run with `cargo test bluetooth_radio -- --ignored`.
    #[test]
    #[ignore = "toggles the real Bluetooth radio"]
    fn bluetooth_radio_toggles() {
        use windows::Devices::Radios::RadioKind;
        let before = radio_states_probe()
            .expect("probe")
            .1
            .expect("no Bluetooth radio");
        assert_eq!(set_radio_now(RadioKind::Bluetooth, !before), Some(!before));
        assert_eq!(
            radio_states_probe().expect("probe").1,
            Some(!before),
            "radio did not follow the set"
        );
        assert_eq!(set_radio_now(RadioKind::Bluetooth, before), Some(before));
        assert_eq!(
            radio_states_probe().expect("probe").1,
            Some(before),
            "radio was not restored"
        );
    }

    /// The path the switch actually takes - `set_bluetooth` (optimistic cache
    /// plus the worker's cached radios) must move the real radio, not just the
    /// cache. Needs a Bluetooth radio; run with
    /// `cargo test bluetooth_ui_toggle -- --ignored`.
    #[test]
    #[ignore = "toggles the real Bluetooth radio"]
    fn bluetooth_ui_toggle_reaches_the_radio() {
        use_helper();
        let before = radio_states_probe()
            .expect("probe")
            .1
            .expect("no Bluetooth radio");
        set_bluetooth(!before);
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(
            radio_states_probe().expect("probe").1,
            Some(!before),
            "radio did not follow the UI set"
        );
        set_bluetooth(before);
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(
            radio_states_probe().expect("probe").1,
            Some(before),
            "radio was not restored"
        );
    }

    /// Wi-Fi half of the same contract: `set_wifi` must move the real radio
    /// through the worker's child process, not just the optimistic cache.
    /// Run with `cargo test wifi_ui_toggle -- --ignored`.
    #[test]
    #[ignore = "toggles the real Wi-Fi radio"]
    fn wifi_ui_toggle_reaches_the_radio() {
        use_helper();
        let before = radio_states_probe()
            .expect("probe")
            .0
            .expect("no Wi-Fi radio");
        set_wifi(!before);
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(
            radio_states_probe().expect("probe").0,
            Some(!before),
            "Wi-Fi radio did not follow the UI set"
        );
        set_wifi(before);
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(
            radio_states_probe().expect("probe").0,
            Some(before),
            "Wi-Fi radio was not restored"
        );
    }

    /// Many probes in one process, then a toggle: the old probe re-enumerated
    /// every time and hung the Radio manager on the third call, after which
    /// every toggle silently did nothing. Run with
    /// `cargo test radio_probe_soak -- --ignored`.
    #[test]
    #[ignore = "hardware soak: repeated probes then a toggle"]
    fn radio_probe_soak_then_toggle() {
        use windows::Devices::Radios::RadioKind;
        let before = radio_states_probe()
            .expect("probe")
            .1
            .expect("no Bluetooth radio");
        for _ in 0..8 {
            assert!(radio_states_probe().is_some());
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let set = set_radio_now(RadioKind::Bluetooth, !before);
        assert_eq!(set, Some(!before), "set after repeated probes failed");
        assert_eq!(radio_states_probe().expect("probe").1, Some(!before));
        assert_eq!(set_radio_now(RadioKind::Bluetooth, before), Some(before));
        // And through the worker the UI actually talks to.
        set_bluetooth(!before);
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert_eq!(
            radio_states_probe().expect("probe").1,
            Some(!before),
            "worker-path set did not flip the radio"
        );
        set_bluetooth(before);
        std::thread::sleep(std::time::Duration::from_millis(800));
    }

    /// The Wi-Fi half of the same path, because Bluetooth passing says nothing
    /// about the Wi-Fi radio. Run with `cargo test wifi_radio -- --ignored`.
    #[test]
    #[ignore = "toggles the real Wi-Fi radio"]
    fn wifi_radio_toggles() {
        use windows::Devices::Radios::RadioKind;
        let before = radio_states_probe()
            .expect("probe")
            .0
            .expect("no Wi-Fi radio exposed");
        let set = set_radio_now(RadioKind::WiFi, !before);
        let after = radio_states_probe().expect("probe").0;
        println!("wifi before={before} set={set:?} after={after:?}");
        assert_eq!(set, Some(!before));
        assert_eq!(after, Some(!before), "Wi-Fi radio did not follow the set");
        assert_eq!(set_radio_now(RadioKind::WiFi, before), Some(before));
        assert_eq!(
            radio_states_probe().expect("probe").0,
            Some(before),
            "Wi-Fi not restored"
        );
    }
}

/// One row of the Wi-Fi picker. Scans list a row per BSSID, so the same SSID
/// can arrive several times; `scan_now` keeps the best signal and whether any
/// of its radios is the connected one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ap {
    pub ssid: String,
    /// `wlanSignalQuality`, 0–100.
    pub signal: u8,
    /// WPA/WPA2/WPA3 — a fresh join needs a password.
    pub secure: bool,
    /// This is the network Windows is currently joined to.
    pub connected: bool,
    /// A saved profile exists, so `wifi_join` can connect without a prompt.
    pub profile: Option<String>,
}

/// The last scan: rows, and whether a scan is still running.
///
/// Scanning is the one WLAN call that blocks for a second, so it runs on a
/// worker and lands here; the picker polls this while it is open.
static SCAN: Mutex<(bool, Vec<Ap>)> = Mutex::new((false, Vec::new()));

/// The last completed scan. `true` while a new one is in flight.
pub fn wifi_scan() -> (bool, Vec<Ap>) {
    SCAN.lock().map(|s| (s.0, s.1.clone())).unwrap_or_default()
}

/// Kick a background scan; a second call while one runs is a no-op.
pub fn wifi_scan_now() {
    {
        let Ok(mut s) = SCAN.lock() else { return };
        if s.0 {
            return;
        }
        s.0 = true;
    }
    std::thread::spawn(|| {
        let aps = scan_now();
        if let Ok(mut s) = SCAN.lock() {
            *s = (false, aps);
        }
    });
}

/// Ask Windows to join `ap`. `false` means this sheet can't: a secure network
/// with no saved profile needs a password, which only the OS flyout can take.
pub fn wifi_join(ap: &Ap) -> bool {
    let profile = ap.profile.clone();
    let ssid = ap.ssid.clone();
    match (profile, ap.secure) {
        (Some(name), _) => {
            std::thread::spawn(move || {
                connect_profile(&name);
            });
            true
        }
        (None, false) => {
            std::thread::spawn(move || {
                // The profile is named after the SSID so the next scan reports
                // it as saved and later joins skip this path entirely.
                if add_open_profile(&ssid) {
                    connect_profile(&ssid);
                }
            });
            true
        }
        (None, true) => false,
    }
}

/// One paired Bluetooth device, as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BtDev {
    pub name: String,
    pub connected: bool,
}

/// A scan in flight, then the last list the worker published. The picker
/// polls this like the Wi-Fi one; the probe itself blocks on WinRT, so it
/// never runs on the app thread.
static BT_DEVS: Mutex<(bool, Vec<BtDev>)> = Mutex::new((false, Vec::new()));

/// Kick a paired-device scan if none is running.
pub fn bt_scan_now() {
    {
        let Ok(mut g) = BT_DEVS.lock() else {
            return;
        };
        if g.0 {
            return;
        }
        g.0 = true;
    }
    let _ = rt_bt().send(RtJob::BtScan);
}

/// Snapshot of `(scanning, devices)`, cheap enough for a 200 ms poll.
pub fn bt_devices() -> (bool, Vec<BtDev>) {
    BT_DEVS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Paired devices only: the picker is a connector, not a discovery UI.
/// `bluetoothapis` walks the cached/remembered devices; no inquiry, so this
/// never pokes a radio and cannot wedge like a WinRT async op can.
fn bt_devices_probe() -> Vec<BtDev> {
    use windows::Win32::Devices::Bluetooth::{
        BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice,
        BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS,
    };

    let search = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: true.into(),
        fReturnRemembered: true.into(),
        fReturnConnected: true.into(),
        // Unknown devices need an inquiry; the picker lists known ones only.
        fReturnUnknown: false.into(),
        fIssueInquiry: false.into(),
        cTimeoutMultiplier: 1,
        hRadio: Default::default(),
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: `search` and `info` are fully initialised and outlive the find
    // handle, which is closed before returning.
    let Ok(find) = (unsafe { BluetoothFindFirstDevice(&search, &mut info) }) else {
        return out;
    };
    loop {
        let name = String::from_utf16_lossy(
            &info.szName[..info.szName.iter().position(|c| *c == 0).unwrap_or(0)],
        );
        if !name.is_empty() {
            out.push(BtDev {
                name,
                connected: info.fConnected.as_bool(),
            });
        }
        info.dwSize = std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        // SAFETY: `find` is still open here and `info` is the same buffer.
        if unsafe { BluetoothFindNextDevice(find, &mut info) }.is_err() {
            break;
        }
    }
    // SAFETY: the handle came from BluetoothFindFirstDevice and is closed once.
    let _ = unsafe { BluetoothFindDeviceClose(find) };
    out
}

/// Open a WLAN client handle, hand the first interface's GUID to `f`, then
/// close and free everything. `None` when there is no client or no interface.
fn with_wlan<T>(
    f: impl FnOnce(windows::Win32::Foundation::HANDLE, &windows::core::GUID) -> T,
) -> Option<T> {
    use windows::Win32::NetworkManagement::WiFi::{
        WlanCloseHandle, WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle,
        WLAN_INTERFACE_INFO_LIST,
    };

    let mut handle = Default::default();
    // SAFETY: plain out-param on a handle opened and closed in this scope.
    if unsafe { WlanOpenHandle(2, None, &mut Default::default(), &mut handle) } != 0 {
        return None;
    }
    let out = {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: `list` is a live out-param written only on success.
        if unsafe { WlanEnumInterfaces(handle, None, &mut list) } != 0 || list.is_null() {
            None
        } else {
            // SAFETY: valid until the free below; the GUID is copied out first.
            let r = unsafe {
                let l = &*list;
                (l.dwNumberOfItems > 0).then(|| f(handle, &l.InterfaceInfo[0].InterfaceGuid))
            };
            // SAFETY: `list` is the owned allocation from `WlanEnumInterfaces`.
            unsafe { WlanFreeMemory(list as *const _) };
            r
        }
    };
    // SAFETY: the handle was opened above and is closed exactly once.
    unsafe { WlanCloseHandle(handle, None) };
    out
}

/// A blocking scan on the caller's thread. `WlanScan` returns as soon as the
/// request is queued, so the sleep is what gives the driver time to fill the
/// list — without it every scan after the first shows stale rows.
fn scan_now() -> Vec<Ap> {
    use windows::Win32::NetworkManagement::WiFi::{
        WlanFreeMemory, WlanGetAvailableNetworkList, WlanScan, WLAN_AVAILABLE_NETWORK_LIST,
    };

    let mut aps = with_wlan(|handle, guid| {
        // SAFETY: the GUID belongs to the open handle's interface.
        unsafe { WlanScan(handle, guid, None, None, None) };
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let mut raw: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: out-param written only on success.
        if unsafe { WlanGetAvailableNetworkList(handle, guid, 0, None, &mut raw) } != 0
            || raw.is_null()
        {
            return Vec::new();
        }
        // SAFETY: the allocation is valid until the free below; rows are copied
        // out, so nothing borrows it across the free.
        let aps = unsafe {
            let l = &*raw;
            let mut aps: Vec<Ap> = Vec::new();
            for i in 0..l.dwNumberOfItems as usize {
                // `Network` is declared as a one-element array; the list is
                // really `dwNumberOfItems` long, so index by pointer.
                // SAFETY: `i` is inside the count the API just wrote.
                let Some(ap) = ap_from(&*l.Network.as_ptr().add(i)) else {
                    continue;
                };
                match aps.iter_mut().find(|a| a.ssid == ap.ssid) {
                    Some(slot) => {
                        slot.connected |= ap.connected;
                        slot.signal = slot.signal.max(ap.signal);
                        if slot.profile.is_none() {
                            slot.profile = ap.profile;
                        }
                    }
                    None => aps.push(ap),
                }
            }
            aps
        };
        // SAFETY: owned allocation from `WlanGetAvailableNetworkList`.
        unsafe { WlanFreeMemory(raw as *const _) };
        aps
    })
    .unwrap_or_default();

    // Connected first, then strongest: the row a user wants is at the top.
    aps.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
    aps
}

/// One `WLAN_AVAILABLE_NETWORK` as a picker row. Hidden networks (zero-length
/// SSID) are dropped: there is nothing to label a row with, and joining one
/// needs the name typed in.
fn ap_from(n: &windows::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK) -> Option<Ap> {
    use windows::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK_CONNECTED;

    let len = (n.dot11Ssid.uSSIDLength as usize).min(n.dot11Ssid.ucSSID.len());
    if len == 0 {
        return None;
    }
    let ssid = ssid_string(&n.dot11Ssid.ucSSID[..len]);
    if ssid.is_empty() {
        return None;
    }
    Some(Ap {
        ssid,
        signal: n.wlanSignalQuality.min(100) as u8,
        secure: n.bSecurityEnabled.as_bool(),
        connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        profile: wide_str(&n.strProfileName).filter(|p| !p.is_empty()),
    })
}

/// A NUL-padded UTF-16 buffer as a `String`; `None` when it is empty.
fn wide_str(buf: &[u16]) -> Option<String> {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// Join a saved profile by name.
fn connect_profile(name: &str) -> bool {
    use windows::Win32::NetworkManagement::WiFi::{
        dot11_BSS_type_any, wlan_connection_mode_profile, WlanConnect, WLAN_CONNECTION_PARAMETERS,
    };

    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: windows::core::PCWSTR(wide.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_any,
        dwFlags: 0,
    };
    // SAFETY: `params` borrows `wide`, which outlives the call.
    with_wlan(|handle, guid| unsafe { WlanConnect(handle, guid, &params, None) == 0 })
        .unwrap_or(false)
}

/// Create (or overwrite) an all-user profile for an open network. Windows
/// requires this before `WlanConnect` will touch a network it has never seen.
fn add_open_profile(ssid: &str) -> bool {
    use windows::Win32::NetworkManagement::WiFi::WlanSetProfile;

    // SSIDs are user-controlled text; escape what would break the XML.
    let esc = ssid
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let xml = format!(
        "<WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{esc}</name>\
         <SSIDConfig><SSID><name>{esc}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType>\
         <connectionMode>auto</connectionMode>\
         <MSM><security>\
         <authEncryption><authentication>open</authentication>\
         <encryption>none</encryption><useOneX>false</useOneX></authEncryption>\
         </security></MSM></WLANProfile>"
    );
    let wide: Vec<u16> = xml.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` outlives the call; the reason-code out-param is optional.
    with_wlan(|handle, guid| unsafe {
        WlanSetProfile(
            handle,
            guid,
            0,
            windows::core::PCWSTR(wide.as_ptr()),
            windows::core::PCWSTR::null(),
            true.into(),
            None,
            std::ptr::null_mut(),
        ) == 0
    })
    .unwrap_or(false)
}
