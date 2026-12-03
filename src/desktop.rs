use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
struct Section {
    name: String,
    lines: Vec<String>,
}

/// Minimal .desktop reader/writer that preserves every key it does not touch.
#[derive(Debug, Clone)]
pub struct DesktopFile {
    sections: Vec<Section>,
}

impl DesktopFile {
    pub fn parse(text: &str) -> Self {
        let mut sections: Vec<Section> = Vec::new();
        let mut current: Option<Section> = None;

        for raw_line in text.lines() {
            let line = raw_line.trim_end();

            if line.trim_start().starts_with('[') && line.trim_end().ends_with(']') {
                if let Some(section) = current.take() {
                    sections.push(section);
                }

                let name = line.trim().trim_start_matches('[').trim_end_matches(']');
                current = Some(Section {
                    name: name.to_string(),
                    lines: Vec::new(),
                });
                continue;
            }

            if let Some(section) = current.as_mut() {
                section.lines.push(line.to_string());
            }
        }

        if let Some(section) = current {
            sections.push(section);
        }

        DesktopFile { sections }
    }

    pub fn from_path(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("Cannot read desktop file {}", path.display()))?;
        Ok(Self::parse(&text))
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();

        for (index, section) in self.sections.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }

            out.push_str(&format!("[{}]\n", section.name));
            for line in &section.lines {
                out.push_str(line);
                out.push('\n');
            }
        }

        out
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        fs::write(path, self.to_text())
            .with_context(|| format!("Cannot write desktop file {}", path.display()))
    }

    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        let section = self.sections.iter().find(|s| s.name == section)?;

        section.lines.iter().find_map(|line| {
            let (line_key, value) = line.split_once('=')?;
            if line_key.trim().eq_ignore_ascii_case(key) {
                Some(value.trim().to_string())
            } else {
                None
            }
        })
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        if !self.sections.iter().any(|s| s.name == section) {
            self.sections.push(Section {
                name: section.to_string(),
                lines: Vec::new(),
            });
        }

        let section = self
            .sections
            .iter_mut()
            .find(|s| s.name == section)
            .expect("section exists");

        let new_line = format!("{key}={value}");

        for line in section.lines.iter_mut() {
            if let Some((line_key, _)) = line.split_once('=') {
                if line_key.trim().eq_ignore_ascii_case(key) {
                    *line = new_line;
                    return;
                }
            }
        }

        let insert_at = section
            .lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map(|index| index + 1)
            .unwrap_or(0);

        section.lines.insert(insert_at, new_line);
    }

    pub fn actions(&self) -> Vec<String> {
        self.get("Desktop Entry", "Actions")
            .map(|value| {
                value
                    .split(';')
                    .map(str::trim)
                    .filter(|action| !action.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn name(&self) -> String {
        self.get("Desktop Entry", "Name").unwrap_or_default()
    }

    pub fn comment(&self) -> String {
        self.get("Desktop Entry", "Comment").unwrap_or_default()
    }

    pub fn exec(&self) -> String {
        self.get("Desktop Entry", "Exec").unwrap_or_default()
    }

    pub fn try_exec(&self) -> String {
        self.get("Desktop Entry", "TryExec")
            .filter(|value| !value.is_empty())
            .or_else(|| self.exec().split_whitespace().next().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn icon(&self) -> String {
        self.get("Desktop Entry", "Icon").unwrap_or_default()
    }

    pub fn terminal(&self) -> bool {
        self.get("Desktop Entry", "Terminal")
            .map(|value| value.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    pub fn version(&self) -> Option<String> {
        self.get("Desktop Entry", "X-AppImage-Version")
            .filter(|value| !value.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unknown_keys_and_rewrites_exec() {
        let text = "[Desktop Entry]\nType=Application\nName=Foo\nExec=/old/foo %U\nActions=NewWindow;\n\n[Desktop Action NewWindow]\nName=New\nExec=/old/foo --new\n";
        let mut desktop = DesktopFile::parse(text);

        desktop.set("Desktop Entry", "TryExec", "/opt/foo.AppImage");
        desktop.set("Desktop Entry", "Exec", "/opt/foo.AppImage");
        desktop.set("Desktop Action NewWindow", "Icon", "/icons/foo.png");

        assert_eq!(desktop.get("Desktop Entry", "Name").as_deref(), Some("Foo"));
        assert_eq!(
            desktop.get("Desktop Entry", "Exec").as_deref(),
            Some("/opt/foo.AppImage")
        );
        assert_eq!(desktop.actions(), vec!["NewWindow"]);
        assert_eq!(
            desktop.get("Desktop Action NewWindow", "Icon").as_deref(),
            Some("/icons/foo.png")
        );
        assert!(desktop.to_text().contains("Exec=/old/foo --new"));
    }
}
