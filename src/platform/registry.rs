//! Windows "let apps access your camera" store key, read as a plain
//! three-state: `Some(true)` on, `Some(false)` off (or policy-blocked),
//! `None` when the value doesn't exist. The default (no key yet) is
//! `Some(true)` — Windows lets apps in until the user says otherwise.
//! Only reads and writes; no UI, no COM.

use std::path::Path;

use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged";
const VALUE: &str = "Value";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Arc";

fn store_value() -> Option<String> {
    let sub = RegKey::predef(HKEY_CURRENT_USER).open_subkey(KEY).ok()?;
    // `get_value::<String>` decodes REG_SZ (UTF-16) — raw bytes would not.
    sub.get_value::<String, _>(VALUE)
        .ok()
        .map(|s| s.trim().to_string())
}

pub fn camera_access() -> Option<bool> {
    match store_value()?.as_str() {
        "Allow" => Some(true),
        "Deny" => Some(false),
        _ => None,
    }
}

/// Persist the user's Allow/Deny so the setting survives a restart. Returns
/// `false` when the write failed (the run loop still flips the tile itself).
// ponytail: tests only today — drop this when the settings UI wires it up.
#[cfg(test)]
pub fn set_camera_access(allow: bool) -> bool {
    let desired = if allow { "Allow" } else { "Deny" };
    let sub = match RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY) {
        Ok((k, _)) => k,
        Err(_) => return false,
    };
    sub.set_value(VALUE, &desired).is_ok()
}

/// The Run value command for an executable path. Quoted so paths with spaces
/// (the usual `Program Files` install) survive Explorer's parsing.
fn run_command(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// Whether Arc is registered to launch at sign-in under the current user.
pub fn autostart_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok()
}

/// Add or remove Arc's per-user Run entry. Returns whether the registry now
/// reflects `enabled` (false when the write failed or the exe path is unknown).
pub fn set_autostart(enabled: bool) -> bool {
    let res = if enabled {
        std::env::current_exe().ok().and_then(|exe| {
            let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
                .create_subkey(RUN_KEY)
                .ok()?;
            key.set_value(RUN_VALUE, &run_command(&exe)).ok()
        })
    } else {
        match RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(RUN_KEY, winreg::enums::KEY_SET_VALUE)
        {
            Ok(key) => match key.delete_value(RUN_VALUE) {
                Ok(()) => Some(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(()),
                Err(_) => None,
            },
            // No Run key means nothing to remove.
            Err(_) => Some(()),
        }
    };
    res.is_some() && autostart_enabled() == enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_quotes_paths_with_spaces() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\Arc\arc.exe")),
            r#""C:\Program Files\Arc\arc.exe""#
        );
    }
}
