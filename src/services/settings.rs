//! Persistence: one directory, one format, one rule — a missing or broken file
//! means default, never a crash on a hand edit.
//!
//! `settings.toml` holds the clipboard history today; later surfaces append
//! their own top-level keys. The reader is a small typed getter over
//! `toml::Table` rather than a derived struct, which keeps the on-disk format
//! explicit and the error paths few.

use std::path::PathBuf;

use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// Where Arc keeps its files.
pub fn app_dir() -> PathBuf {
    let Some(base) = roaming_appdata() else {
        return PathBuf::from(".");
    };
    base.join("Arc")
}

/// The roaming app-data dir, or `None` when it cannot be resolved.
fn roaming_appdata() -> Option<PathBuf> {
    // SAFETY: SHGetKnownFolderPath writes a properly terminated buffer.
    let p =
        unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) }.ok()?;
    let s = unsafe { p.to_string() }.ok()?;
    Some(PathBuf::from(s))
}

/// Parse a settings file's text; broken input means default, never a panic.
fn parse_settings(raw: &str) -> toml::Table {
    raw.parse().unwrap_or_default()
}

/// The whole settings file, or an empty table when it is missing or broken.
pub fn load() -> toml::Table {
    let Ok(raw) = std::fs::read_to_string(app_dir().join("settings.toml")) else {
        return toml::Table::new();
    };
    parse_settings(&raw)
}

/// Overwrite the settings file, creating the directory if needed.
pub fn save(table: &toml::Table) {
    let path = app_dir().join("settings.toml");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = toml::to_string(table).unwrap_or_default();
    let _ = std::fs::write(path, text);
}

/// A persistent boolean with a fallback.
pub fn get_bool(table: &toml::Table, key: &str, fallback: bool) -> bool {
    table.get(key).and_then(|v| v.as_bool()).unwrap_or(fallback)
}

/// Write one boolean into a table.
pub fn set_bool(table: &mut toml::Table, key: &str, value: bool) {
    table.insert(key.to_string(), toml::Value::Boolean(value));
}

/// A persistent string with a fallback.
#[must_use]
pub fn get_string(table: &toml::Table, key: &str, fallback: &str) -> String {
    table
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or(fallback)
        .to_string()
}

/// A persistent floating-point number with a fallback.
#[must_use]
pub fn get_f64(table: &toml::Table, key: &str, fallback: f64) -> f64 {
    table
        .get(key)
        .and_then(|v| v.as_float())
        .unwrap_or(fallback)
}

/// Write one string into a table.
pub fn set_string(table: &mut toml::Table, key: &str, value: &str) {
    table.insert(key.to_string(), toml::Value::String(value.to_string()));
}

/// Write one floating-point number into a table.
pub fn set_f64(table: &mut toml::Table, key: &str, value: f64) {
    table.insert(key.to_string(), toml::Value::Float(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_fall_back() {
        let t = toml::Table::new();
        assert!(!get_bool(&t, "on", false));
    }

    #[test]
    fn present_keys_win() {
        let mut t = toml::Table::new();
        set_bool(&mut t, "on", true);
        assert!(get_bool(&t, "on", false));
    }

    #[test]
    fn a_broken_file_loads_as_empty() {
        // Parse in memory: the old test wrote and then deleted the real
        // `%APPDATA%/Arc/settings.toml`, wiping the user's saved state on
        // every `cargo test`.
        assert!(parse_settings("not = = toml").is_empty());
        assert!(!parse_settings("on = true").is_empty());
    }
}
