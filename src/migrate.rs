use serde_json::Value;
use std::fs;

use crate::appimage;
use crate::config::{self, Config};
use crate::managers;
use crate::paths;
use crate::settings;

const STANDARD_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut output = String::with_capacity((input.len() + 2) / 3 * 4);

    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);

        output.push(STANDARD_ALPHABET[(first >> 2) as usize] as char);
        output.push(
            STANDARD_ALPHABET[(((first & 0b0000_0011) << 4) | (second >> 4)) as usize] as char,
        );

        if chunk.len() > 1 {
            output.push(
                STANDARD_ALPHABET[(((second & 0b0000_1111) << 2) | (third >> 6)) as usize] as char,
            );
        } else {
            output.push('=');
        }

        if chunk.len() > 2 {
            output.push(STANDARD_ALPHABET[(third & 0b0011_1111) as usize] as char);
        } else {
            output.push('=');
        }
    }

    output
}

fn read_json(name: &str) -> Value {
    let path = paths::config_dir().join(format!("{name}.json"));

    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// Migrate the pre-3.0 JSON configuration into `gearlever.conf` and the
/// per-app update manager sections. This mirrors `migrate_to_v2_config` from
/// the Python implementation so existing installations keep their website and
/// update settings after upgrading.
pub fn run(config: &mut Config) {
    let legacy_settings = read_json("settings");
    if let Some(enabled) = legacy_settings
        .get("fetch-updates-in-background")
        .and_then(Value::as_bool)
    {
        settings::set_boolean("fetch-updates-in-background", enabled);
    }

    let legacy_apps = read_json("apps");
    if !legacy_apps.is_object() {
        return;
    }

    for element in appimage::list_installed() {
        let key = base64_encode(element.name.as_bytes());
        let app_config = legacy_apps.get(&key);

        let website = app_config
            .and_then(|config| config.get("website"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let data = vec![("website".to_string(), website)];
        let _ = config::set_app_config(config, &element.file_path, &element.name, &data);

        let Some(manager_name) = app_config
            .and_then(|config| config.get("manager"))
            .and_then(Value::as_str)
        else {
            continue;
        };

        let update_url = app_config
            .and_then(|config| config.get("update_url"))
            .and_then(Value::as_str);
        let update_manager_config =
            app_config.and_then(|config| config.get("update_manager_config"));

        if let Some((name, values)) =
            managers::migrate_legacy(manager_name, update_url, update_manager_config)
        {
            let _ = config::set_update_config(config, &element.file_path, name, &values);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_standard_encoding() {
        assert_eq!(base64_encode(b"gearlever"), "Z2VhcmxldmVy");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
    }
}
