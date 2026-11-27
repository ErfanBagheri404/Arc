//! Windows "let apps access your camera" store key, read as a plain
//! three-state: `Some(true)` on, `Some(false)` off (or policy-blocked),
//! `None` when the value doesn't exist. The default (no key yet) is
//! `Some(true)` — Windows lets apps in until the user says otherwise.
//! Only reads and writes; no UI, no COM.

use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged";
const VALUE: &str = "Value";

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
