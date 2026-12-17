use anyhow::Result;
use md5::{Digest, Md5};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths;

#[derive(Debug, Clone)]
struct Section {
    name: String,
    entries: Vec<(String, String)>,
}

/// A configparser-compatible INI document. Gear Lever stores per-app settings in
/// `~/.config/gearlever.conf`, so keeping the format intact lets both
/// implementations manage the same apps.
#[derive(Debug, Clone)]
pub struct Config {
    path: PathBuf,
    sections: Vec<Section>,
}

impl Config {
    pub fn load() -> Self {
        let path = paths::config_file();
        let exists = path.exists();
        let mut config = Self::load_from(&path);

        if !exists {
            crate::migrate::run(&mut config);
        }

        config
    }

    pub fn load_from(path: &Path) -> Self {
        let mut sections: Vec<Section> = Vec::new();

        if let Ok(text) = fs::read_to_string(path) {
            let mut current: Option<Section> = None;

            for raw_line in text.lines() {
                let line = raw_line.trim();

                if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                    continue;
                }

                if line.starts_with('[') && line.ends_with(']') {
                    if let Some(section) = current.take() {
                        sections.push(section);
                    }
                    current = Some(Section {
                        name: line[1..line.len() - 1].to_string(),
                        entries: Vec::new(),
                    });
                    continue;
                }

                if let Some(section) = current.as_mut() {
                    if let Some((key, value)) = line.split_once('=') {
                        section
                            .entries
                            .push((key.trim().to_lowercase(), value.trim().to_string()));
                    }
                }
            }

            if let Some(section) = current {
                sections.push(section);
            }
        }

        Config {
            path: path.to_path_buf(),
            sections,
        }
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out = String::new();

        for (index, section) in self.sections.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(&format!("[{}]\n", section.name));
            for (key, value) in &section.entries {
                out.push_str(&format!("{key} = {value}\n"));
            }
        }

        fs::write(&self.path, out)?;
        Ok(())
    }

    fn find(&self, name: &str) -> Option<&Section> {
        self.sections.iter().find(|section| section.name == name)
    }

    fn find_mut(&mut self, name: &str) -> Option<&mut Section> {
        self.sections
            .iter_mut()
            .find(|section| section.name == name)
    }

    fn ensure(&mut self, name: &str) -> &mut Section {
        if self.find(name).is_none() {
            self.sections.push(Section {
                name: name.to_string(),
                entries: Vec::new(),
            });
        }

        self.find_mut(name).expect("section was just inserted")
    }

    fn remove(&mut self, name: &str) {
        self.sections.retain(|section| section.name != name);
    }

    fn entries(&self, name: &str) -> Vec<(String, String)> {
        self.find(name)
            .map(|section| section.entries.clone())
            .unwrap_or_default()
    }
}

pub fn app_hash(file_path: &str) -> String {
    let digest = Md5::digest(file_path.as_bytes());
    format!("{digest:x}")
}

pub fn get_value<'a>(map: &'a [(String, String)], key: &str) -> Option<&'a str> {
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

pub fn get_bool(map: &[(String, String)], key: &str, default: bool) -> bool {
    match get_value(map, key) {
        Some(value) => matches!(
            value.trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        None => default,
    }
}

pub fn get_app_config(config: &Config, file_path: &str) -> Vec<(String, String)> {
    config.entries(&format!("app.{}", app_hash(file_path)))
}

pub fn set_app_config(
    config: &mut Config,
    file_path: &str,
    app_name: &str,
    data: &[(String, String)],
) -> Result<()> {
    let key = format!("app.{}", app_hash(file_path));
    let entries = vec![
        ("name".to_string(), app_name.to_string()),
        ("file_path".to_string(), file_path.to_string()),
    ];

    let section = config.ensure(&key);
    section.entries = entries;
    for (k, v) in data {
        if k == "name" || k == "file_path" {
            continue;
        }
        section.entries.push((k.clone(), v.clone()));
    }

    config.save()
}

pub fn delete_app_config(config: &mut Config, file_path: &str) -> Result<()> {
    let hash = app_hash(file_path);
    config.remove(&format!("app.{hash}"));
    config.remove(&format!("app.{hash}.update_manager"));
    config.save()
}

pub fn get_update_config(config: &mut Config, file_path: &str) -> Vec<(String, String)> {
    let hash = app_hash(file_path);
    let key = format!("app.{hash}.update_manager");
    let entries = config.entries(&key);

    if config.find(&key).is_none() {
        config.ensure(&key);
    }

    entries
}

pub fn set_update_config(
    config: &mut Config,
    file_path: &str,
    manager: &str,
    data: &[(String, String)],
) -> Result<()> {
    let hash = app_hash(file_path);
    let key = format!("app.{hash}.update_manager");
    let section = config.ensure(&key);
    section.entries = data.to_vec();
    section
        .entries
        .push(("manager".to_string(), manager.to_string()));

    config.save()
}

pub fn delete_update_config(config: &mut Config, file_path: &str) -> Result<()> {
    let hash = app_hash(file_path);
    config.remove(&format!("app.{hash}.update_manager"));
    config.save()
}
