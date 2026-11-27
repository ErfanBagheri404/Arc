//! Outbound typing: the only input Arc sends to another window.
//!
//! `KEYEVENTF_UNICODE` ships the character itself, so a Persian or CJK layout
//! is irrelevant — the target receives the code point, not a key position.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, VIRTUAL_KEY,
};

/// Top-level windows that could receive typing, keyed by handle. A step that
/// launches an app is snapshotted before the launch so the newcomer is the one
/// that gets focus, not the window the user happened to be on.
pub fn windows() -> Vec<isize> {
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, IsWindowVisible,
    };
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        // SAFETY: `lparam` is the Vec we passed in; the call is single-threaded.
        let out = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
        // SAFETY: read-only window queries on a live handle.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 {
                out.push(hwnd.0 as isize);
            }
        }
        windows::core::BOOL(1)
    }
    let mut out: Vec<isize> = Vec::new();
    // SAFETY: `out` outlives the synchronous enumeration.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// Give `hwnd` the foreground and the keyboard focus. Windows refuses the
/// handover to a process that is not already foreground, so the calling thread
/// is briefly attached to the current foreground thread — the documented way
/// to make this work from a background overlay like the island.
pub fn focus(hwnd: isize) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };
    let h = HWND(hwnd as *mut _);
    // SAFETY: `h` comes from `windows()`; every call is a documented win32 call
    // on handles we own or were handed.
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
        let fg = GetForegroundWindow();
        let fg_tid = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != me && AttachThreadInput(me, fg_tid, true).as_bool();
        let _ = BringWindowToTop(h);
        let ok = SetForegroundWindow(h).as_bool();
        if attached {
            let _ = AttachThreadInput(me, fg_tid, false);
        }
        ok || GetForegroundWindow() == h
    }
}

/// Poll for a window that was not in `before` and hand it the focus. Bounded:
/// an app that never shows a window must not stall the run.
pub fn focus_new_window(before: &[isize], max_ms: u64) -> Option<isize> {
    let mut waited = 0u64;
    while waited < max_ms {
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 100;
        if let Some(&h) = windows().iter().find(|h| !before.contains(h)) {
            if focus(h) {
                return Some(h);
            }
        }
    }
    log::warn!("type_text: no new window to focus in {max_ms} ms, typing anyway");
    None
}

/// Enter: `KEYEVENTF_UNICODE` drops `\r`/`\n`, so a line break is a real tap.
const VK_RETURN: VIRTUAL_KEY = VIRTUAL_KEY(0x0D);

/// Sends `text` to whatever window holds focus, one character per event.
/// Returns after the events are queued; the target decides its own pace.
pub fn type_text(text: &str) {
    let mut batch = Vec::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if ch == '\n' {
            batch.push(vk_event(VK_RETURN, KEYBD_EVENT_FLAGS(0)));
            batch.push(vk_event(VK_RETURN, KEYEVENTF_KEYUP));
            continue;
        }
        let mut units = [0u16; 2];
        for unit in ch.encode_utf16(&mut units) {
            batch.push(unicode_event(*unit, KEYEVENTF_UNICODE));
            batch.push(unicode_event(*unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
    }
    if batch.is_empty() {
        return;
    }
    // SAFETY: `batch` is a live, correctly sized `INPUT` array and the call is
    // the documented way to inject input into the session's input queue.
    let sent = unsafe { SendInput(&batch, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != batch.len() {
        log::warn!("type_text: sent {sent}/{} events", batch.len());
    }
}

fn unicode_event(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn vk_event(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// A window's caption; empty when it has none or the handle is stale.
pub fn title(hwnd: isize) -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    let h = HWND(hwnd as *mut _);
    // SAFETY: length query first, buffer sized from it, both on a live handle.
    unsafe {
        let len = GetWindowTextLengthW(h);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

/// The window the user is typing into, with its caption.
pub fn foreground() -> Option<(isize, String)> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: plain getter; a null handle is handled below.
    let h = unsafe { GetForegroundWindow() };
    if h.0.is_null() {
        return None;
    }
    let hwnd = h.0 as isize;
    Some((hwnd, title(hwnd)))
}

/// The first visible window whose caption contains `needle`
/// (case-insensitive) — "focus chrome" only has a title to match on.
pub fn find(needle: &str) -> Option<(isize, String)> {
    let n = needle.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    windows().into_iter().find_map(|h| {
        let t = title(h);
        t.to_lowercase().contains(&n).then_some((h, t))
    })
}

/// First visible window owned by `exe` (e.g. "spotify.exe"). Some apps retitle
/// the window to whatever is playing — Spotify shows the current song — so
/// matching on the caption loses the window exactly when the app is in use.
pub fn find_exe(exe: &str) -> Option<(isize, String)> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let want = exe.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    windows().into_iter().find_map(|hwnd| {
        let t = title(hwnd);
        if t.is_empty() {
            return None;
        }
        let h = HWND(hwnd as *mut _);
        let mut pid = 0u32;
        // SAFETY: plain getter on a live top-level handle.
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid == 0 {
            return None;
        }
        // SAFETY: the handle is closed below; the buffer length is its own size.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        let _ = unsafe { CloseHandle(process) };
        if !ok {
            return None;
        }
        same_exe(&String::from_utf16_lossy(&buf[..len as usize]), &want).then_some((hwnd, t))
    })
}

/// Does `path` end in the wanted file name? Compared case-insensitively on the
/// last component only, so "C:\...\Spotify.exe" matches "spotify.exe".
fn same_exe(path: &str, want: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(want))
}

#[cfg(test)]
mod tests {
    use super::same_exe;

    #[test]
    fn exe_match_ignores_path_and_case() {
        assert!(same_exe(
            r"C:\Users\m\AppData\Roaming\Spotify\Spotify.exe",
            "spotify.exe"
        ));
        assert!(same_exe(
            "C:/Program Files/Spotify/Spotify.exe",
            "spotify.exe"
        ));
        assert!(!same_exe(r"C:\Windows\explorer.exe", "spotify.exe"));
    }
}

/// Ask the foreground window to close the way its title-bar × does: the app
/// still gets to prompt to save, and an unsaved document is never lost.
pub fn close_foreground() -> Option<String> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };
    let (hwnd, t) = foreground()?;
    // Never close ourselves: Arc posts WM_CLOSE like any other window.
    let mut pid = 0u32;
    // SAFETY: out-param on a live handle.
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut pid)) };
    if pid == std::process::id() {
        return None;
    }
    // SAFETY: post, not send — never blocks on a hung window.
    unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.ok()?;
    Some(t)
}

/// Tap a chord: modifiers down in order, `key` between them, then up in
/// reverse. Virtual-key codes, so Ctrl is 0x11, C 0x43, V 0x56.
pub fn chord(mods: &[u16], key: u16) {
    let mut batch: Vec<INPUT> = Vec::with_capacity(mods.len() * 2 + 2);
    for m in mods {
        batch.push(vk_event(VIRTUAL_KEY(*m), KEYBD_EVENT_FLAGS(0)));
    }
    batch.push(vk_event(VIRTUAL_KEY(key), KEYBD_EVENT_FLAGS(0)));
    batch.push(vk_event(VIRTUAL_KEY(key), KEYEVENTF_KEYUP));
    for m in mods.iter().rev() {
        batch.push(vk_event(VIRTUAL_KEY(*m), KEYEVENTF_KEYUP));
    }
    // Chromium reads the modifier state when it handles the keydown, not the
    // state the event was queued with. Injecting the whole chord in one
    // SendInput call lets it observe the modifiers already released (Ctrl+K
    // and Shift+Enter become plain K/Enter), so space the events out to keep
    // the modifier held across the key.
    for event in batch {
        // SAFETY: one live `INPUT`, correct size.
        let sent = unsafe { SendInput(&[event], std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            log::warn!("chord: sent {sent}/1 events");
        }
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
}
