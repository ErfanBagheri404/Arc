//! Audio endpoint poller: master volume, mute, and the render peak meter.
//!
//! One worker thread owns the COM pointers (MTA apartment of its own, same
//! pattern as the media service). It reads the endpoint every display frame
//! and posts a wake to the UI loop whenever volume or mute changes, so a key
//! press reaches the HUD on the next frame instead of waiting out the loop's
//! idle park. There is no callback path — the endpoint getter is a microsecond
//! read, cheaper than the COM callback vtable.
//!
//! Device switches (headphones plugged in) surface as failing `get` calls: the
//! service then re-resolves the default endpoint on the next tick.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use windows::core::GUID;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

/// Poll cadence. This is a HUD clock as much as a meter clock: at 250 ms a
/// volume-key step sat unseen for up to a quarter second before the gauge even
/// started easing, which read as a lag after every press. 16 ms is one display
/// frame — fast enough to catch every key repeat, and the endpoint getters are
/// cheap enough that the extra wake-ups are noise.
const POLL: Duration = Duration::from_millis(16);

/// The CLSID isn't vendored by the `windows` crate; this GUID is public and
/// fixed for ever (mmdevapi.dll).
const MMDEVICE_ENUMERATOR_CLSID: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);

/// Latest audio reading. All fields are `None` until the first successful poll.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioState {
    /// Master volume 0..=100.
    pub volume: Option<u8>,
    pub muted: Option<bool>,
    /// Output peak 0..=1, the render endpoint's last reading. `None` until the
    /// first successful poll; the visualizer chases this.
    pub peak: Option<f32>,
    /// Log-spaced bands (low → high), 0..=1. `None` until the loopback
    /// capture has heard a packet, or while nothing is playing.
    pub bands: Option<[f32; BANDS_N]>,
}

/// Bar count, shared with the visualizer so the two cannot drift apart.
pub const BANDS_N: usize = 6;

/// Latest spectrum, published by the capture thread as f32 bit patterns so the
/// render thread never blocks on a lock.
static BANDS: [AtomicU32; BANDS_N] = [const { AtomicU32::new(0) }; BANDS_N];

/// Millisecond timestamp of the last `publish_bands` call (see `now_ms`).
static BANDS_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Capture gate: the loopback stream costs a wake-up every 20 ms, so it is only
/// open while a track is playing. Set from the frame loop.
static SPECTRUM_ON: AtomicBool = AtomicBool::new(false);

/// A write the app thread hands to the worker: the COM endpoint pointers live
/// on the worker's MTA apartment, so a setter only stores the request. The
/// condvar below wakes the worker for it the moment it lands, so a slider drag
/// shows up in the next frame instead of a quarter of a second later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    /// Master volume 0..=100.
    Volume(u8),
    Mute(bool),
}

/// The write slot plus the doorbell that wakes the worker for it. One mutex
/// guards both: the worker tests the slot under the same lock it waits on, so
/// a command can never be missed between the two.
type CmdSlot = (Mutex<Option<Cmd>>, Condvar);

pub struct Audio {
    shared: Arc<Mutex<AudioState>>,
    cmd: Arc<CmdSlot>,
}

impl Audio {
    /// Spawn the poller. Like the media service: a machine with no audio
    /// endpoint gets a thread publishing `None`s, never a failed startup.
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(AudioState::default()));
        let worker = shared.clone();
        let cmd = Arc::new((Mutex::new(None as Option<Cmd>), Condvar::new()));
        std::thread::Builder::new()
            .name("arc-audio".into())
            .spawn({
                let cmd = cmd.clone();
                move || run(worker, cmd)
            })
            .ok();
        std::thread::Builder::new()
            .name("arc-spectrum".into())
            .spawn(run_spectrum)
            .ok();
        Self { shared, cmd }
    }

    /// Set master volume 0..=100; applied the moment the worker wakes for it.
    pub fn set_volume(&self, pct: u8) {
        self.write(Cmd::Volume(pct.min(100)));
    }

    /// Mute or unmute the default output; applied the moment the worker wakes for it.
    pub fn set_mute(&self, mute: bool) {
        self.write(Cmd::Mute(mute));
    }

    fn write(&self, cmd: Cmd) {
        let mut slot = self.cmd.0.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(cmd);
        // Notify under the lock: the worker holds that same lock while it
        // waits, so the wake-up cannot be missed by a racing command.
        self.cmd.1.notify_one();
    }

    /// Open/close the loopback capture. Called every frame with the player's
    /// state: the stream is a 20 ms wake-up source, not something to leave on.
    pub fn set_spectrum(&self, on: bool) {
        SPECTRUM_ON.store(on, Ordering::Relaxed);
    }

    /// Current reading. Cheap: a mutex read plus four atomics.
    pub fn snapshot(&self) -> AudioState {
        let mut state = self.shared.lock().map(|s| *s).unwrap_or_default();
        // A closed gate also means "no spectrum": loopback delivers nothing at
        // all once the render stream stops, so the last frame would otherwise
        // freeze the bars mid-air on pause.
        state.bands = if SPECTRUM_ON.load(Ordering::Relaxed) {
            bands()
        } else {
            None
        };
        state
    }
}

fn now_ms() -> u64 {
    static SINCE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    SINCE
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Read the published spectrum; `None` when the capture thread has not produced
/// a frame yet, or when the last one is stale (a muted render stream delivers no
/// packets at all, which would otherwise freeze the bars mid-air).
fn bands() -> Option<[f32; BANDS_N]> {
    if now_ms().saturating_sub(BANDS_MS.load(Ordering::Relaxed)) > 250 {
        return None;
    }
    let mut out = [0.0f32; BANDS_N];
    for (o, a) in out.iter_mut().zip(BANDS.iter()) {
        *o = f32::from_bits(a.load(Ordering::Relaxed));
    }
    (out.iter().any(|v| *v > 0.0)).then_some(out)
}

fn publish_bands(v: [f32; BANDS_N]) {
    for (a, x) in BANDS.iter().zip(v.iter()) {
        a.store(x.to_bits(), Ordering::Relaxed);
    }
    // Two statics, one writer: stamp after the payload so a reader that sees the
    // new stamp also sees the new bands.
    BANDS_MS.store(now_ms(), Ordering::Relaxed);
}

/// Take the pending command, waiting up to `timeout` for one to land. The
/// slot and the condvar share a lock, so a command queued while the worker
/// was busy is found at once instead of waiting out the full timeout.
fn take_cmd(cmd: &CmdSlot, timeout: Duration) -> Option<Cmd> {
    let mut slot = cmd.0.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        slot = cmd
            .1
            .wait_timeout(slot, timeout)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    slot.take()
}

/// Take the pending command, waiting up to `timeout` for one to land. The
/// slot and the condvar share a lock, so a command queued while the worker
/// was busy is found at once instead of waiting out the full timeout.

fn run(shared: Arc<Mutex<AudioState>>, cmd: Arc<CmdSlot>) {
    crate::app::dbg_spawn_log("audio.rs");
    let mut out_meter: Option<IAudioMeterInformation> = None;
    // SAFETY: MTA apartment for this thread alone; the media service uses the
    // same model. Refusing audio (audio-less session) is fine.
    crate::app::dbg_spawn_log("audio:entry");
    let _com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
    crate::app::dbg_spawn_log("audio:com");

    let enumerator: windows::core::Result<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDEVICE_ENUMERATOR_CLSID, None, CLSCTX_INPROC_SERVER) };
    let Ok(enumerator) = enumerator else {
        return; // no COM audio at all: publish nothing, stay quiet
    };

    let mut volume: Option<(IMMDevice, IAudioEndpointVolume)> = None;

    crate::app::dbg_spawn_log("audio:loop");
    loop {
        // Sleep until a command lands or the poll deadline passes.
        let pending = take_cmd(&cmd, POLL);

        let mut state = AudioState::default();

        // Apply one pending write, if any, against the endpoint we hold. The
        // request is consumed: leaving it in the slot would re-assert the old
        // value every tick and fight volume keys / external mixer changes.
        if let Some(c) = pending {
            if let Some((_, v)) = volume.as_ref() {
                // SAFETY: setters on a live endpoint, same object as reads.
                match c {
                    // Raising slider volume while muted unmutes (Win11 flyout
                    // behaviour); SetMute(false) when already unmuted is free.
                    Cmd::Volume(p) => unsafe {
                        let _ = v.SetMasterVolumeLevelScalar(p as f32 / 100.0, std::ptr::null());
                        if p > 0 {
                            let _ = v.SetMute(false, std::ptr::null());
                        }
                    },
                    Cmd::Mute(m) => unsafe {
                        let _ = v.SetMute(m, std::ptr::null());
                    },
                }
            }
        }

        // Output: volume + mute. `Activate` re-resolves nothing, so a dead
        // device (unplugged headphones) fails the get and forces a re-acquire.
        if volume.as_ref().and_then(|(_, v)| read_volume(v)).is_some() {
            // happy path below
        } else {
            volume = default_endpoint(&enumerator, eRender, eConsole).and_then(|device| {
                let v = activate_endpoint_volume(&device).ok()?;
                Some((device, v))
            });
        }
        if let Some((_, v)) = volume.as_ref() {
            if let Some((vol, muted)) = read_volume(v) {
                state.volume = Some(vol);
                state.muted = Some(muted);
            }
        }

        // Output: peak meter for the visualizer. The volume endpoint already
        // holds the render device, so activating the meter on it is one call;
        // re-acquired together with the volume endpoint when it dies.
        if let Some((device, _)) = volume.as_ref() {
            if out_meter.is_none() {
                // SAFETY: in-proc activation of the standard meter interface.
                out_meter = unsafe {
                    device.Activate::<IAudioMeterInformation>(CLSCTX_INPROC_SERVER, None)
                }
                .ok();
            }
            if let Some(m) = out_meter.as_ref() {
                // SAFETY: plain out-param read.
                if let Ok(p) = unsafe { m.GetPeakValue() } {
                    state.peak = Some(p);
                }
            }
        }

        let changed = match shared.lock() {
            Ok(mut s) => {
                let changed = s.volume != state.volume || s.muted != state.muted;
                *s = state;
                changed
            }
            Err(_) => false,
        };
        // Only the HUD fields need an immediate repaint; the peak meter rides
        // the UI's normal frame loop while something is playing.
        if changed {
            crate::platform::window::wake();
        }
    }
}

fn default_endpoint(
    enumerator: &IMMDeviceEnumerator,
    flow: windows::Win32::Media::Audio::EDataFlow,
    role: windows::Win32::Media::Audio::ERole,
) -> Option<IMMDevice> {
    // SAFETY: plain COM getter on a live enumerator.
    unsafe { enumerator.GetDefaultAudioEndpoint(flow, role) }.ok()
}

fn activate_endpoint_volume(device: &IMMDevice) -> windows::core::Result<IAudioEndpointVolume> {
    // SAFETY: standard device activation; CLSCTX in-proc is what the endpoint
    // supports.
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_INPROC_SERVER, None) }
}

fn read_volume(v: &IAudioEndpointVolume) -> Option<(u8, bool)> {
    // SAFETY: scalar getters on a live endpoint.
    let level = unsafe { v.GetMasterVolumeLevelScalar() }.ok()?;
    let muted = unsafe { v.GetMute() }
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false);
    Some((((level * 100.0).round() as u8).min(100), muted))
}

// ---------------------------------------------------------------------------
// Spectrum: WASAPI loopback + a 1024-point FFT, four log-spaced bands.
//
// The peak meter answers "how loud", which is all the meter needs, but it makes
// all four bars move as one slab. Loopback capture gives the shape for free
// (no driver, no hook): render endpoint in shared mode with LOOPBACK set hands
// the mixed output back as PCM. Packets are polled every 20 ms rather than
// event-driven — one extra wake-up per tick is cheaper than an event handle
// and its vtable.
// ---------------------------------------------------------------------------

/// FFT window. 1024 @ 48 kHz = 46.9 Hz bins: fine enough for the bands, cheap
/// enough to run inside the poll loop.
const FFT_N: usize = 1024;

/// Band edges, Hz. Music energy sits under ~8 kHz; above that is air.
const BAND_EDGES: [f32; BANDS_N + 1] = [40.0, 120.0, 300.0, 800.0, 2000.0, 5000.0, 12000.0];

fn run_spectrum() {
    // SAFETY: MTA apartment owned by this thread, same model as the poller.
    let _com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok();
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDEVICE_ENUMERATOR_CLSID, None, CLSCTX_INPROC_SERVER) } {
            Ok(e) => e,
            Err(_) => return,
        };
    loop {
        if !SPECTRUM_ON.load(Ordering::Relaxed) {
            publish_bands([0.0; BANDS_N]);
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        // A dead stream (device switch, driver reset) comes back as an error:
        // drop to the gate and re-resolve on the next pass.
        if capture_stream(&enumerator).is_err() || !SPECTRUM_ON.load(Ordering::Relaxed) {
            publish_bands([0.0; BANDS_N]);
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// One loopback stream, until the gate closes or the endpoint dies.
fn capture_stream(enumerator: &IMMDeviceEnumerator) -> windows::core::Result<()> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_INPROC_SERVER, None) }?;
    let fmt = unsafe { client.GetMixFormat() }?;
    // SAFETY: `fmt` is a CoTaskMem block owned by us until the free below.
    let (rate, channels, bits) = unsafe {
        (
            (*fmt).nSamplesPerSec as f32,
            (*fmt).nChannels as usize,
            (*fmt).wBitsPerSample,
        )
    };
    // Mix formats are 32-bit float on every endpoint that matters here; anything
    // else (a 16-bit virtual cable) just gets no spectrum, never a retry loop.
    let usable = bits == 32 && channels > 0;
    let init = if usable {
        // SAFETY: valid format block, plain out-param call.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000, // 200 ms buffer: survives a stalled poll tick
                0,
                fmt,
                None,
            )
        }
    } else {
        Ok(())
    };
    // SAFETY: the format block was only borrowed by Initialize.
    unsafe { CoTaskMemFree(Some(fmt as *const _)) };
    init?;
    if !usable {
        return Ok(());
    }

    let capture: IAudioCaptureClient = unsafe { client.GetService() }?;
    unsafe { client.Start()? };

    let mut mono: Vec<f32> = Vec::with_capacity(FFT_N * 2);
    while SPECTRUM_ON.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        loop {
            // No ready packet (or the endpoint died) ends this poll's batch.
            if matches!(unsafe { capture.GetNextPacketSize() }, Ok(0) | Err(_)) {
                break;
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let (mut got, mut flags) = (0u32, 0u32);
            // SAFETY: the buffer belongs to the capture client until
            // ReleaseBuffer, which is called for exactly `got` frames.
            if unsafe { capture.GetBuffer(&mut data, &mut got, &mut flags, None, None) }.is_err() {
                break;
            }
            // SILENT packets carry no samples but still advance the clock; they
            // must be released, and the bands must decay instead of freezing.
            if flags & 2 == 0 && !data.is_null() && got > 0 {
                let samples = unsafe {
                    std::slice::from_raw_parts(data as *const f32, got as usize * channels)
                };
                for frame in samples.chunks_exact(channels) {
                    mono.push(frame.iter().sum::<f32>() / channels as f32);
                }
            } else {
                publish_bands([0.0; BANDS_N]);
            }
            let _ = unsafe { capture.ReleaseBuffer(got) };
            if mono.len() >= FFT_N {
                // Newest window only: a poll can return several packets and the
                // analyser should show now, not a backlog.
                publish_bands(spectrum(&mono[mono.len() - FFT_N..], rate));
                mono.clear();
            }
        }
    }
    let _ = unsafe { client.Stop() };
    Ok(())
}

/// Band levels, 0..=1, mapped to a fixed dB window so quiet passages do not
/// vanish and loud ones do not peg.
fn spectrum(samples: &[f32], rate: f32) -> [f32; BANDS_N] {
    let mut re = [0.0f32; FFT_N];
    let mut im = [0.0f32; FFT_N];
    for i in 0..FFT_N {
        let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_N as f32).cos();
        re[i] = samples[i] * w;
    }
    fft(&mut re, &mut im);

    // Hann halves the peak bin and a full-scale sine peaks at N/2, so 4/N lands
    // a full-scale tone at ~1.0.
    let scale = 4.0 / FFT_N as f32;
    // Peak bin per band, not the mean: averaging over the many bins a wide
    // low band owns flattened the highs to nothing (only the first two bars
    // ever moved).
    let mut peak = [0.0f32; BANDS_N];
    let mut count = [0u32; BANDS_N];
    for k in 1..FFT_N / 2 {
        let f = k as f32 * rate / FFT_N as f32;
        let Some(b) = BAND_EDGES.windows(2).position(|w| f >= w[0] && f < w[1]) else {
            continue;
        };
        let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() * scale;
        peak[b] = peak[b].max(mag);
        count[b] += 1;
    }
    let mut out = [0.0f32; BANDS_N];
    for i in 0..BANDS_N {
        if count[i] == 0 {
            continue;
        }
        let db = 20.0 * (peak[i] + 1e-7).log10();
        out[i] = ((db + 62.0) / 56.0).clamp(0.0, 1.0);
    }
    out
}

/// In-place iterative radix-2 FFT (bit reversal, then butterflies).
fn fft(re: &mut [f32; FFT_N], im: &mut [f32; FFT_N]) {
    let n = FFT_N;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // One twiddle table per analysis beats recomputing cos/sin inside every
    // butterfly (10x the calls for the same result).
    let mut tw = [(0.0f32, 0.0f32); FFT_N / 2];
    for (k, t) in tw.iter_mut().enumerate() {
        let a = -std::f32::consts::TAU * k as f32 / n as f32;
        *t = (a.cos(), a.sin());
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = tw[k * step];
                let (i0, i1) = (start + k, start + k + len / 2);
                let tr = wr * re[i1] - wi * im[i1];
                let ti = wr * im[i1] + wi * re[i1];
                re[i1] = re[i0] - tr;
                im[i1] = im[i0] - ti;
                re[i0] += tr;
                im[i0] += ti;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queued command reaches the worker without waiting out the poll: the
    /// doorbell wakes it, so a slider drag lands in the next frame.
    #[test]
    fn a_queued_command_wakes_the_worker() {
        use std::time::Instant;
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        let s = slot.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let mut g = s.0.lock().unwrap();
            *g = Some(Cmd::Volume(42));
            s.1.notify_one();
        });
        let start = Instant::now();
        assert_eq!(
            take_cmd(&slot, Duration::from_secs(5)),
            Some(Cmd::Volume(42))
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    /// The other half of the handshake: a command queued while the worker was
    /// busy must not be swallowed by the wake-up it arrived between.
    #[test]
    fn a_command_queued_before_the_wait_is_taken_at_once() {
        use std::time::Instant;
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        {
            let mut g = slot.0.lock().unwrap();
            *g = Some(Cmd::Mute(true));
            slot.1.notify_one();
        }
        let start = Instant::now();
        assert_eq!(
            take_cmd(&slot, Duration::from_secs(5)),
            Some(Cmd::Mute(true))
        );
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "{:?}",
            start.elapsed()
        );
    }
    /// A 1 kHz tone lights band 3 (800-2000 Hz) and nothing else; flat noise is
    /// spread. Catches a broken bit-reversal, twiddle sign, or edge table.
    #[test]
    fn spectrum_locates_a_tone() {
        let rate = 48_000.0;
        let tone: Vec<f32> = (0..FFT_N)
            .map(|i| 0.5 * (std::f32::consts::TAU * 1000.0 * i as f32 / rate).sin())
            .collect();
        let b = spectrum(&tone, rate);
        assert!(b[3] > 0.5, "{b:?}");
        assert!(b[2] < 0.2 && b[4] < 0.2, "{b:?}");

        let mut seed = 0x2545_f491u32;
        let noise: Vec<f32> = (0..FFT_N)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.4
            })
            .collect();
        let n = spectrum(&noise, rate);
        assert!(n.iter().filter(|v| **v > 0.1).count() >= 3, "{n:?}");
    }
}
