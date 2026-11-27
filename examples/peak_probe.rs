//! Temporary probe mimics services/audio.rs: fresh meter per tick, 250ms cadence.
use windows::core::GUID;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDevice, IMMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

const ENUM_CLSID: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&ENUM_CLSID, None, CLSCTX_INPROC_SERVER).unwrap();
        let mut device: Option<IMMDevice> = None;
        let mut vol: Option<IAudioEndpointVolume> = None;
        for i in 0..30 {
            let d = en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
            if device.as_ref().map(|m| m != &d).unwrap_or(true) {
                vol = Some(d.Activate(CLSCTX_ALL, None).unwrap());
                device = Some(d);
            }
            let meter: IAudioMeterInformation = device
                .as_ref()
                .unwrap()
                .Activate(CLSCTX_INPROC_SERVER, None)
                .unwrap();
            let p = meter.GetPeakValue().unwrap_or(0.0);
            let v: f32 = 0.0;
            let _ = &vol;
            println!("{i:02} peak={p:.4} vol={v:.3}");
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
}
