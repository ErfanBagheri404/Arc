use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

unsafe extern "system" fn cb(
    h: HWND,
    _: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    let a: Vec<String> = std::env::args().collect();
    let q = a.get(2).map(String::as_str).unwrap_or("");
    if !unsafe { IsWindowVisible(h) }.as_bool() {
        return windows::core::BOOL(1);
    }
    let len = unsafe { GetWindowTextLengthW(h) };
    if len <= 0 {
        return windows::core::BOOL(1);
    }
    let mut buf = vec![0u16; len as usize + 1];
    unsafe { GetWindowTextW(h, &mut buf) };
    let title = String::from_utf16_lossy(&buf);
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return windows::core::BOOL(1);
    };
    let mut pb = [0u16; 1024];
    let mut pl = pb.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(pb.as_mut_ptr()), &mut pl)
    }
    .is_ok();
    let _ = unsafe { CloseHandle(process) };
    if !ok {
        return windows::core::BOOL(1);
    }
    let path = String::from_utf16_lossy(&pb[..pl as usize]).to_lowercase();
    if path.rsplit(['\\', '/']).next() != Some("spotify.exe") {
        return windows::core::BOOL(1);
    }
    println!("spotify: {} | {title}", h.0 as isize);
    unsafe { ShowWindow(h, SW_RESTORE) };
    unsafe { SetForegroundWindow(h) };
    std::thread::sleep(std::time::Duration::from_millis(400));
    match a.get(1).map(String::as_str).unwrap_or("") {
        "sleep" => {
            let ms: u64 = q.trim().parse().unwrap_or(1000);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            println!("slept {ms}");
        }
        "type" => {
            key(0x11, true);
            key(0x4b, true);
            key(0x4b, false);
            key(0x11, false);
            std::thread::sleep(std::time::Duration::from_millis(700));
            for ch in q.chars() {
                for u in ch.encode_utf16(&mut [0u16; 2]) {
                    unicode(*u, false);
                    unicode(*u, true);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1200));
            println!("type done");
        }
        "vk" => {
            let vk: u16 = u32::from_str_radix(q.trim_start_matches("0x"), 16).unwrap_or(0) as u16;
            key(vk, true);
            key(vk, false);
            println!("vk {vk:#04x} sent");
        }
        "search" => {
            key(0x11, true);
            key(0x4b, true);
            key(0x4b, false);
            key(0x11, false);
            std::thread::sleep(std::time::Duration::from_millis(700));
            for ch in q.chars() {
                for u in ch.encode_utf16(&mut [0u16; 2]) {
                    unicode(*u, false);
                    unicode(*u, true);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1000));
            key(0x1b, true);
            key(0x1b, false);
            std::thread::sleep(std::time::Duration::from_millis(300));
            key(0x0d, true);
            key(0x0d, false);
            std::thread::sleep(std::time::Duration::from_millis(2200));
            println!("search done");
        }
        "prep" => {
            key(0x11, true);
            key(0x4b, true);
            key(0x4b, false);
            key(0x11, false);
            std::thread::sleep(std::time::Duration::from_millis(900));
            for ch in q.chars() {
                for u in ch.encode_utf16(&mut [0u16; 2]) {
                    unicode(*u, false);
                    unicode(*u, true);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
            key(0x0d, true);
            key(0x0d, false);
            std::thread::sleep(std::time::Duration::from_millis(2500));
            println!("prep done");
        }
        "tabs" => {
            let n: u32 = q.parse().unwrap_or(1);
            for _ in 0..n {
                key(0x09, true);
                key(0x09, false);
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            println!("{n} tabs done");
        }
        "enter" => {
            key(0x0d, true);
            key(0x0d, false);
            println!("enter done");
        }
        _ => {}
    }
    windows::core::BOOL(0)
}

unsafe fn key(vk: u16, up: bool) {
    unsafe {
        keybd_event(
            vk as u8,
            0,
            if up {
                KEYEVENTF_KEYUP
            } else {
                Default::default()
            },
            0,
        )
    };
}
unsafe fn unicode(u: u16, up: bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, VIRTUAL_KEY,
    };
    let i = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: u,
                dwFlags: KEYEVENTF_UNICODE
                    | if up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
}

fn main() {
    unsafe { EnumWindows(Some(cb), Default::default()) }.ok();
    let h = unsafe { GetForegroundWindow() };
    println!("foreground: {}", h.0 as isize);
}
