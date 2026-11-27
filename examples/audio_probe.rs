//! Throwaway probe: can this machine's default render endpoint actually take
//! SetMasterVolumeLevelScalar / SetMute? Reads, writes 40%, reads back, mutes,
//! reads, restores. Run: cargo run --example audio_probe

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::*;

fn read(v: &IAudioEndpointVolume) -> Option<(u8, bool)> {
    unsafe {
        let mute = v.GetMute().ok()?.as_bool();
        let level = v.GetMasterVolumeLevelScalar().ok()?;
        Some((((level * 100.0).round() as u8).min(100), mute))
    }
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED).ok();
        let enum_: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER).unwrap();
        let dev = enum_
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .expect("no default render endpoint");
        let id = dev.GetId().unwrap();
        println!("endpoint id: {}", id.to_string().unwrap_or_default());
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_INPROC_SERVER, None).unwrap();
        println!("before: {:?}", read(&vol));
        vol.SetMasterVolumeLevelScalar(0.40, std::ptr::null())
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        println!("after set 40: {:?}", read(&vol));
        vol.SetMute(true, std::ptr::null()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        println!("after mute: {:?}", read(&vol));
        vol.SetMute(false, std::ptr::null()).unwrap();
        vol.SetMasterVolumeLevelScalar(0.60, std::ptr::null())
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        println!("restored 60 unmuted: {:?}", read(&vol));
    }
}
