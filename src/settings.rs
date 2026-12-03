use std::path::PathBuf;
use std::process::Command;

use crate::paths;

/// Thin wrapper over the `it.mijorus.gearlever` GSettings schema, so the Rust
/// port and the Python UI share the same configuration.
fn raw(key: &str) -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", paths::APP_ID, key])
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn unquote_gvariant(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        value[1..value.len() - 1]
            .replace("\\'", "'")
            .replace("\\\\", "\\")
    } else {
        value.to_string()
    }
}

pub fn set_string(key: &str, value: &str) -> bool {
    Command::new("gsettings")
        .args(["set", paths::APP_ID, key, value])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn set_boolean(key: &str, value: bool) -> bool {
    Command::new("gsettings")
        .args([
            "set",
            paths::APP_ID,
            key,
            if value { "true" } else { "false" },
        ])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn string(key: &str, default: &str) -> String {
    match raw(key) {
        Some(value) => unquote_gvariant(&value),
        None => default.to_string(),
    }
}

pub fn boolean(key: &str, default: bool) -> bool {
    match raw(key) {
        Some(value) => value == "true",
        None => default,
    }
}

pub fn appimages_folder() -> PathBuf {
    paths::expand_tilde(&string("appimages-default-folder", "~/AppImages"))
}

pub fn move_appimage_on_integration() -> bool {
    boolean("move-appimage-on-integration", true)
}

pub fn exec_as_name_for_terminal_apps() -> bool {
    boolean("exec-as-name-for-terminal-apps", false)
}

pub fn manage_files_outside_default_folder() -> bool {
    boolean("manage-files-outside-default-folder", true)
}

pub fn block_unsafe_extractor() -> bool {
    boolean("block-unsafe-extractor", true)
}
