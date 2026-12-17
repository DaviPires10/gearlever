use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::appimage::AppElement;
use crate::config::{self, Config};
use crate::hash;
use crate::http;
use crate::paths;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Static,
    Github,
    Gitlab,
    Codeberg,
    Ftp,
    Forgejo,
}

#[derive(Clone, Copy)]
pub struct ManagerDef {
    pub kind: Kind,
    pub name: &'static str,
    pub label: &'static str,
    pub handles_embedded: Option<&'static str>,
}

static MODELS: [ManagerDef; 6] = [
    ManagerDef {
        kind: Kind::Static,
        name: "StaticFileUpdater",
        label: "Static URL",
        handles_embedded: Some("zsync|"),
    },
    ManagerDef {
        kind: Kind::Github,
        name: "GithubUpdater",
        label: "Github",
        handles_embedded: Some("gh-releases-zsync|"),
    },
    ManagerDef {
        kind: Kind::Gitlab,
        name: "GitlabUpdater",
        label: "Gitlab",
        handles_embedded: None,
    },
    ManagerDef {
        kind: Kind::Codeberg,
        name: "CodebergUpdater",
        label: "Codeberg",
        handles_embedded: None,
    },
    ManagerDef {
        kind: Kind::Ftp,
        name: "FTPUpdater",
        label: "FTP",
        handles_embedded: None,
    },
    ManagerDef {
        kind: Kind::Forgejo,
        name: "ForgejoUpdater",
        label: "Forgejo",
        handles_embedded: None,
    },
];

pub fn models() -> &'static [ManagerDef] {
    &MODELS
}

pub fn model_by_name(name: &str) -> Option<&'static ManagerDef> {
    MODELS.iter().find(|model| model.name == name)
}

/// Config keys a manager accepts, with `true` marking boolean values.
pub fn template(def: &ManagerDef) -> Vec<(&'static str, bool)> {
    match def.kind {
        Kind::Static => vec![("url", false)],
        Kind::Github | Kind::Codeberg => vec![
            ("allow_prereleases", true),
            ("repo", false),
            ("repo_filename", false),
        ],
        Kind::Gitlab => vec![("repo_url", false), ("repo_filename", false)],
        Kind::Ftp => vec![("url", false), ("filename", false)],
        Kind::Forgejo => vec![
            ("allow_prereleases", true),
            ("repo_url", false),
            ("repo_filename", false),
        ],
    }
}

fn model_by_embedded(url: &str) -> Option<&'static ManagerDef> {
    MODELS.iter().find(|model| {
        model
            .handles_embedded
            .map(|prefix| url.starts_with(prefix))
            .unwrap_or(false)
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormKind {
    Entry,
    Switch,
}

#[derive(Clone, Debug)]
pub struct FormField {
    pub key: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub kind: FormKind,
    pub text: String,
    pub active: bool,
    pub sensitive: bool,
}

fn set_form_value(values: &mut Vec<(String, String)>, key: &str, value: String) {
    if let Some(entry) = values
        .iter_mut()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
    {
        entry.1 = value;
    } else {
        values.push((key.to_string(), value));
    }
}

#[derive(Clone)]
pub struct Manager {
    pub def: &'static ManagerDef,
    pub embedded: Option<String>,
    pub element: Option<AppElement>,
    pub config: Vec<(String, String)>,
    pub cancel: Arc<AtomicBool>,
}

impl Manager {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn reset_cancel(&self) {
        self.cancel.store(false, Ordering::Relaxed);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn name(&self) -> &'static str {
        self.def.name
    }

    pub fn label(&self) -> &'static str {
        self.def.label
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        config::get_value(&self.config, key)
    }

    pub fn bool_value(&self, key: &str, default: bool) -> bool {
        config::get_bool(&self.config, key, default)
    }

    pub fn config_pairs(&self) -> &[(String, String)] {
        &self.config
    }

    pub fn embedded_url(&self) -> Option<String> {
        self.embedded.as_ref().map(|embedded| {
            if embedded.starts_with("http://") || embedded.starts_with("https://") {
                embedded.clone()
            } else {
                embedded.trim_start_matches("zsync|").to_string()
            }
        })
    }

    /// Values that should be shown in the update source form. Embedded update
    /// information takes precedence over the saved configuration.
    pub fn form_values(&self) -> Vec<(String, String)> {
        let mut values = self.config.clone();

        if let Some(embedded) = &self.embedded {
            match self.def.kind {
                Kind::Static => {
                    set_form_value(&mut values, "url", self.embedded_url().unwrap_or_default());
                }
                Kind::Github => {
                    let parts: Vec<&str> = embedded.split('|').collect();
                    if parts.len() == 5 {
                        set_form_value(&mut values, "repo", format!("{}/{}", parts[1], parts[2]));
                        set_form_value(&mut values, "repo_filename", parts[4].to_string());
                        set_form_value(
                            &mut values,
                            "allow_prereleases",
                            matches!(parts[3], "latest-pre" | "latest-all").to_string(),
                        );
                    }
                }
                _ => {}
            }
        }

        values
    }

    /// UI metadata for the update source form.
    pub fn form_fields(&self) -> Vec<FormField> {
        let values = self.form_values();
        let value = |key: &str| config::get_value(&values, key).unwrap_or("").to_string();
        let boolean = |key: &str| config::get_bool(&values, key, false);
        let sensitive = self.embedded.is_none();

        match self.def.kind {
            Kind::Static => vec![FormField {
                key: "url",
                title: "Update URL",
                icon: "gl-earth-symbolic",
                kind: FormKind::Entry,
                text: value("url"),
                active: false,
                sensitive,
            }],
            Kind::Github | Kind::Codeberg => vec![
                FormField {
                    key: "repo",
                    title: "Username/Repo",
                    icon: "gl-git-symbolic",
                    kind: FormKind::Entry,
                    text: value("repo"),
                    active: false,
                    sensitive,
                },
                FormField {
                    key: "repo_filename",
                    title: "Release file name",
                    icon: "gl-paper-symbolic",
                    kind: FormKind::Entry,
                    text: value("repo_filename"),
                    active: false,
                    sensitive,
                },
                FormField {
                    key: "allow_prereleases",
                    title: "Allow pre-releases",
                    icon: "",
                    kind: FormKind::Switch,
                    text: String::new(),
                    active: boolean("allow_prereleases"),
                    sensitive,
                },
            ],
            Kind::Gitlab | Kind::Forgejo => vec![
                FormField {
                    key: "repo_url",
                    title: "Repo URL",
                    icon: "gl-git-symbolic",
                    kind: FormKind::Entry,
                    text: value("repo_url"),
                    active: false,
                    sensitive,
                },
                FormField {
                    key: "repo_filename",
                    title: "Release file name",
                    icon: "gl-paper-symbolic",
                    kind: FormKind::Entry,
                    text: value("repo_filename"),
                    active: false,
                    sensitive,
                },
            ],
            Kind::Ftp => vec![
                FormField {
                    key: "url",
                    title: "Server URL",
                    icon: "gl-earth-symbolic",
                    kind: FormKind::Entry,
                    text: value("url"),
                    active: false,
                    sensitive,
                },
                FormField {
                    key: "filename",
                    title: "File name pattern",
                    icon: "gl-paper-symbolic",
                    kind: FormKind::Entry,
                    text: value("filename"),
                    active: false,
                    sensitive,
                },
            ],
        }
    }

    fn local_path(&self) -> Result<String> {
        self.element
            .as_ref()
            .map(|element| element.file_path.clone())
            .filter(|path| !path.is_empty())
            .ok_or_else(|| anyhow!("No AppImage path available"))
    }

    fn local_size(&self) -> Result<u64> {
        Ok(fs::metadata(self.local_path()?)?.len())
    }

    fn local_sha1(&self) -> Result<String> {
        hash::sha1_file(Path::new(&self.local_path()?))
    }

    fn local_sha256(&self) -> Result<String> {
        hash::sha256_file(Path::new(&self.local_path()?))
    }

    pub fn is_update_available(&self) -> Result<Option<bool>> {
        match self.def.kind {
            Kind::Static => self.static_is_update_available(),
            Kind::Github => self.github_is_update_available(),
            Kind::Gitlab => self.gitlab_is_update_available(),
            Kind::Codeberg => self.codeberg_is_update_available(),
            Kind::Ftp => self.ftp_is_update_available(),
            Kind::Forgejo => self.forgejo_is_update_available(),
        }
    }

    pub fn download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        match self.def.kind {
            Kind::Static => Ok((download_static(self, status_cb)?, String::new())),
            Kind::Github => self.github_download(status_cb),
            Kind::Gitlab => self.gitlab_download(status_cb),
            Kind::Codeberg => self.codeberg_download(status_cb),
            Kind::Ftp => self.ftp_download(status_cb),
            Kind::Forgejo => self.forgejo_download(status_cb),
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self.def.kind {
            Kind::Static => {
                let url = self.value("url").unwrap_or("");
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    bail!("Enter a valid HTTP url");
                }
            }
            Kind::Github | Kind::Codeberg => {
                let repo = self.value("repo").unwrap_or("");
                if repo.split('/').count() != 2 {
                    bail!("Invalid data, please enter <username>/<repo>");
                }
            }
            Kind::Gitlab => {
                if gitlab_url_data(self.value("repo_url").unwrap_or("")).is_none() {
                    bail!("Invalid GitlabUpdater url");
                }
            }
            Kind::Forgejo => {
                if forgejo_url_data(self.value("repo_url").unwrap_or("")).is_none() {
                    bail!("Invalid ForgejoUpdater url");
                }
            }
            Kind::Ftp => {
                if !self.value("url").unwrap_or("").starts_with("ftp://") {
                    bail!("Invalid FTPUpdater url");
                }
            }
        }

        Ok(())
    }

    fn static_is_update_available(&self) -> Result<Option<bool>> {
        let local_path = self.local_path()?;

        if let Some(embedded_url) = static_embedded_url(self) {
            if let Ok(text) = http::get_text(&embedded_url) {
                let header = text.split("\n\n").next().unwrap_or("");

                if let Some(sha) = find_sha1(header) {
                    return Ok(Some(sha != hash::sha1_file(Path::new(&local_path))?));
                }
            }
        }

        let Some(url) = self.value("url") else {
            return Ok(Some(false));
        };

        if let Some(size) = http::head_length(url)? {
            if size == 0 {
                return Ok(Some(false));
            }

            return Ok(Some(size != fs::metadata(&local_path)?.len()));
        }

        Ok(Some(false))
    }

    fn github_is_update_available(&self) -> Result<Option<bool>> {
        let Some(target) = github_target(self)? else {
            return Ok(
                if self
                    .value("repo_filename")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
                {
                    None
                } else {
                    Some(false)
                },
            );
        };

        let local_path = self.local_path()?;
        if !Path::new(&local_path).exists() {
            return Ok(Some(false));
        }

        if let Some(zsync) = &target.zsync {
            if let Some(url) = zsync.get("browser_download_url").and_then(Value::as_str) {
                if let Ok(text) = http::get_text(url) {
                    if let Some(sha) = find_sha1(text.split("\n\n").next().unwrap_or("")) {
                        return Ok(Some(sha != self.local_sha1()?));
                    }
                }
            }

            return Ok(Some(false));
        }

        let new_size = target.asset.get("size").and_then(Value::as_u64);
        if let Some(size) = new_size {
            if size != self.local_size()? {
                return Ok(Some(true));
            }
        }

        let digest = target
            .asset
            .get("digest")
            .and_then(Value::as_str)
            .unwrap_or("");

        if let Some(expected) = digest.strip_prefix("sha256:") {
            return Ok(Some(expected != self.local_sha256()?));
        }

        Ok(Some(false))
    }

    fn github_download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        let target = github_target(self)?
            .ok_or_else(|| anyhow!("Missing target_asset for GithubUpdater instance"))?;
        let url = target
            .asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Missing download url for Github asset"))?;

        let path = download_to_temp(url, status_cb, &self.cancel)?;
        let id = target
            .asset
            .get("id")
            .map(|value| value.to_string().trim_matches('"').to_string())
            .unwrap_or_default();

        Ok((path, id))
    }

    fn gitlab_is_update_available(&self) -> Result<Option<bool>> {
        let Some(asset) = gitlab_target(self)? else {
            return Ok(
                if self
                    .value("repo_filename")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
                {
                    None
                } else {
                    Some(false)
                },
            );
        };

        if let Some(url) = asset.get("direct_asset_url").and_then(Value::as_str) {
            if let Some(size) = http::head_length(url)? {
                return Ok(Some(size != self.local_size()?));
            }
        }

        Ok(Some(false))
    }

    fn gitlab_download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        let asset = gitlab_target(self)?
            .ok_or_else(|| anyhow!("Missing target_asset for GitlabUpdater instance"))?;
        let url = asset
            .get("direct_asset_url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Missing download url for Gitlab asset"))?;

        let path = download_to_temp(url, status_cb, &self.cancel)?;
        let id = asset
            .get("id")
            .map(|value| value.to_string().trim_matches('"').to_string())
            .unwrap_or_default();

        Ok((path, id))
    }

    fn codeberg_is_update_available(&self) -> Result<Option<bool>> {
        let Some(asset) = codeberg_target(self)? else {
            return Ok(
                if self
                    .value("repo_filename")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
                {
                    None
                } else {
                    Some(false)
                },
            );
        };

        let new_size = asset.get("size").and_then(Value::as_u64);

        match new_size {
            Some(size) => Ok(Some(size != self.local_size()?)),
            None => Ok(Some(false)),
        }
    }

    fn codeberg_download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        let asset = codeberg_target(self)?
            .ok_or_else(|| anyhow!("Missing target_asset for CodebergUpdater instance"))?;
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Missing download url for Codeberg asset"))?;

        let path = download_to_temp(url, status_cb, &self.cancel)?;
        let id = asset
            .get("id")
            .map(|value| value.to_string().trim_matches('"').to_string())
            .unwrap_or_default();

        Ok((path, id))
    }

    fn forgejo_is_update_available(&self) -> Result<Option<bool>> {
        let Some(asset) = forgejo_target(self)? else {
            return Ok(
                if self
                    .value("repo_filename")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
                {
                    None
                } else {
                    Some(false)
                },
            );
        };

        let new_size = asset.get("size").and_then(Value::as_u64);

        match new_size {
            Some(size) => Ok(Some(size != self.local_size()?)),
            None => Ok(Some(false)),
        }
    }

    fn forgejo_download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        let asset = forgejo_target(self)?
            .ok_or_else(|| anyhow!("Missing target_asset for ForgejoUpdater instance"))?;
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Missing download url for Forgejo asset"))?;

        let path = download_to_temp(url, status_cb, &self.cancel)?;
        let id = asset
            .get("id")
            .map(|value| value.to_string().trim_matches('"').to_string())
            .unwrap_or_default();

        Ok((path, id))
    }

    fn ftp_is_update_available(&self) -> Result<Option<bool>> {
        let Some((_, size)) = ftp_target(self)? else {
            return Ok(Some(false));
        };

        Ok(Some(size != self.local_size()?))
    }

    fn ftp_download(&self, status_cb: &mut dyn FnMut(f32)) -> Result<(PathBuf, String)> {
        let (remote_path, _) =
            ftp_target(self)?.ok_or_else(|| anyhow!("Missing target asset for FTPUpdater"))?;

        let server = self.value("url").unwrap_or("").trim_end_matches('/');
        let remote = format!("{server}{remote_path}");

        let folder = paths::downloads_dir();
        fs::create_dir_all(&folder)?;
        let destination = folder.join(format!("{}.appimage", paths::random_string()));

        let mut child = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--location",
                "--output",
                &destination.to_string_lossy(),
                &remote,
            ])
            .spawn()?;

        let status = loop {
            if self.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&destination);
                bail!("Download interrupted");
            }

            if let Some(status) = child.try_wait()? {
                break status;
            }

            std::thread::sleep(std::time::Duration::from_millis(100));
        };

        if !status.success() {
            bail!("FTP download failed for {remote}");
        }

        status_cb(1.0);

        let md5 = hash::md5_file(&destination)?;
        Ok((destination, md5))
    }
}

fn legacy_github_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (netloc, path) = rest.split_once('/')?;

    if netloc != "github.com" {
        return None;
    }

    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();

    if parts.len() < 6 || parts[2] != "releases" || parts[3] != "download" {
        return None;
    }

    Some((
        parts[0].to_string(),
        parts[1].to_string(),
        parts[5].to_string(),
    ))
}

fn legacy_release_url(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (netloc, path) = rest.split_once('/')?;
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();

    if parts.len() < 3 {
        return None;
    }

    Some((
        netloc.to_string(),
        format!("{}/{}", parts[0], parts[1]),
        parts.last().unwrap_or(&"").to_string(),
    ))
}

fn legacy_value(config: Option<&Value>, key: &str) -> String {
    config
        .and_then(|config| config.get(key))
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Bool(flag) => flag.to_string(),
            Value::Null => String::new(),
            other => other.to_string(),
        })
        .unwrap_or_default()
}

fn legacy_bool(config: Option<&Value>, key: &str) -> bool {
    config
        .and_then(|config| config.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Translate a pre-3.0 per-app update configuration into the format used by the
/// current update manager sections.
pub fn migrate_legacy(
    manager_name: &str,
    update_url: Option<&str>,
    update_manager_config: Option<&Value>,
) -> Option<(&'static str, Vec<(String, String)>)> {
    let old = update_manager_config.filter(|value| value.is_object());

    match manager_name {
        "StaticFileUpdater" => update_url.map(|url| {
            (
                "StaticFileUpdater",
                vec![("url".to_string(), url.to_string())],
            )
        }),
        "GithubUpdater" => {
            if old.is_some() {
                let repo_url = legacy_value(old, "repo_url");
                let path = repo_url
                    .split_once("://")
                    .map(|(_, rest)| rest)
                    .unwrap_or(&repo_url)
                    .split_once('/')
                    .map(|(_, path)| path)
                    .unwrap_or("");
                let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
                let repo = if parts.len() >= 2 {
                    format!("{}/{}", parts[0], parts[1])
                } else {
                    String::new()
                };

                return Some((
                    "GithubUpdater",
                    vec![
                        (
                            "allow_prereleases".to_string(),
                            legacy_bool(old, "allow_prereleases").to_string(),
                        ),
                        ("repo".to_string(), repo),
                        (
                            "repo_filename".to_string(),
                            legacy_value(old, "repo_filename"),
                        ),
                    ],
                ));
            }

            update_url
                .and_then(legacy_github_url)
                .map(|(username, repo, filename)| {
                    (
                        "GithubUpdater",
                        vec![
                            ("allow_prereleases".to_string(), "false".to_string()),
                            ("repo".to_string(), format!("{username}/{repo}")),
                            ("repo_filename".to_string(), filename),
                        ],
                    )
                })
        }
        "GitlabUpdater" => {
            if old.is_some() {
                return Some((
                    "GitlabUpdater",
                    vec![
                        ("repo_url".to_string(), legacy_value(old, "repo_url")),
                        (
                            "repo_filename".to_string(),
                            legacy_value(old, "repo_filename"),
                        ),
                    ],
                ));
            }

            update_url
                .and_then(legacy_release_url)
                .map(|(netloc, repo, filename)| {
                    (
                        "GitlabUpdater",
                        vec![
                            ("repo_url".to_string(), format!("https://{netloc}/{repo}")),
                            ("repo_filename".to_string(), filename),
                        ],
                    )
                })
        }
        "CodebergUpdater" => {
            update_url
                .and_then(legacy_release_url)
                .map(|(_netloc, repo, filename)| {
                    (
                        "CodebergUpdater",
                        vec![
                            (
                                "allow_prereleases".to_string(),
                                legacy_bool(old, "allow_prereleases").to_string(),
                            ),
                            ("repo".to_string(), repo),
                            ("repo_filename".to_string(), filename),
                        ],
                    )
                })
        }
        "FTPUpdater" => old.map(|old| {
            (
                "FTPUpdater",
                vec![
                    ("url".to_string(), legacy_value(Some(old), "url")),
                    ("filename".to_string(), legacy_value(Some(old), "filename")),
                ],
            )
        }),
        "ForgejoUpdater" => {
            if old.is_none() {
                return None;
            }

            update_url
                .and_then(legacy_release_url)
                .map(|(netloc, repo, filename)| {
                    (
                        "ForgejoUpdater",
                        vec![
                            (
                                "allow_prereleases".to_string(),
                                legacy_bool(old, "allow_prereleases").to_string(),
                            ),
                            ("repo_url".to_string(), format!("https://{netloc}/{repo}")),
                            ("repo_filename".to_string(), filename),
                        ],
                    )
                })
        }
        _ => None,
    }
}

pub fn check_url_for_app(el: &AppElement, config: &mut Config) -> Result<Option<Manager>> {
    let app_config = config::get_update_config(config, &el.file_path);

    if let Some(manager_name) = config::get_value(&app_config, "manager") {
        let Some(def) = model_by_name(manager_name) else {
            return Ok(None);
        };

        return Ok(Some(Manager {
            def,
            embedded: None,
            element: Some(el.clone()),
            config: app_config,
            cancel: Default::default(),
        }));
    }

    if let Some(embedded) = check_app_embedded_url(&el.file_path)? {
        if let Some(def) = model_by_embedded(&embedded) {
            return Ok(Some(Manager {
                def,
                embedded: Some(embedded),
                element: Some(el.clone()),
                config: app_config,
                cancel: Default::default(),
            }));
        }
    }

    Ok(None)
}

fn embedded_url_from_text(text: &str) -> Option<String> {
    if let Some(position) = text.find("gh-releases-zsync|") {
        if let Some(url) = extract_line(text[position..].as_bytes()) {
            if let Some(end) = url.find(".zsync") {
                return Some(url[..end + ".zsync".len()].to_string());
            }
        }
    }

    if let Some(position) = text.find("zsync|http") {
        return extract_line(text[position..].as_bytes());
    }

    None
}

pub fn check_app_embedded_url(file_path: &str) -> Result<Option<String>> {
    // `readelf` only reads the `.upd_info` section. Scanning whole AppImages is
    // far slower and made listing installed apps take tens of seconds.
    if let Ok(output) = Command::new("readelf")
        .args(["--string-dump=.upd_info", "--wide", file_path])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).replace('\n', " ");
            return Ok(embedded_url_from_text(&text));
        }
    }

    const GITHUB_PREFIX: &[u8] = b"gh-releases-zsync|";
    const ZSYNC_PREFIX: &[u8] = b"zsync|http";

    let mut file = fs::File::open(file_path)?;
    let mut chunk = vec![0u8; 1024 * 1024];
    let mut tail: Vec<u8> = Vec::new();

    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok(None);
        }

        let mut window = tail.clone();
        window.extend_from_slice(&chunk[..read]);

        if let Some(position) = find_bytes(&window, GITHUB_PREFIX) {
            if let Some(url) = extract_line(&window[position..]) {
                if let Some(end) = url.find(".zsync") {
                    return Ok(Some(url[..end + ".zsync".len()].to_string()));
                }
            }
        }

        if let Some(position) = find_bytes(&window, ZSYNC_PREFIX) {
            if let Some(url) = extract_line(&window[position..]) {
                return Ok(Some(url));
            }
        }

        let keep = 64.min(window.len());
        tail = window[window.len() - keep..].to_vec();
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn extract_line(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .position(|&byte| {
            byte == 0 || byte == b'\n' || byte == b'\r' || byte == b' ' || byte == b'\t'
        })
        .unwrap_or(bytes.len());

    if end == 0 {
        return None;
    }

    Some(String::from_utf8_lossy(&bytes[..end]).to_string())
}

fn find_sha1(zsync_header: &str) -> Option<String> {
    for line in zsync_header.lines() {
        if let Some(value) = line.trim().strip_prefix("SHA-1:") {
            let sha: String = value
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();

            if sha.len() == 40 {
                return Some(sha.to_lowercase());
            }
        }
    }

    None
}

fn static_embedded_url(manager: &Manager) -> Option<String> {
    manager.embedded.as_ref().map(|embedded| {
        if embedded.starts_with("http://") || embedded.starts_with("https://") {
            embedded.clone()
        } else {
            embedded.trim_start_matches("zsync|").to_string()
        }
    })
}

fn static_download_url(manager: &Manager) -> Result<String> {
    if let Some(embedded_url) = static_embedded_url(manager) {
        let zsync = http::get_text(&embedded_url)?;
        let header = zsync.split("\n\n").next().unwrap_or("");

        for line in header.lines() {
            if let Some(value) = line.trim().strip_prefix("URL:") {
                let url = value.trim();

                if url.starts_with("http://") || url.starts_with("https://") {
                    return Ok(url.to_string());
                }

                if !url.is_empty() {
                    return Ok(join_url(&embedded_url, url));
                }
            }
        }

        return Ok(embedded_url
            .strip_suffix(".zsync")
            .unwrap_or(&embedded_url)
            .to_string());
    }

    manager
        .value("url")
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Missing download URL"))
}

fn join_url(base: &str, relative: &str) -> String {
    if relative.starts_with("http://") || relative.starts_with("https://") {
        return relative.to_string();
    }

    let base = base.split('?').next().unwrap_or(base);
    let directory = match base.rfind('/') {
        Some(index) => &base[..index + 1],
        None => "",
    };

    format!("{directory}{relative}")
}

fn download_static(manager: &Manager, status_cb: &mut dyn FnMut(f32)) -> Result<PathBuf> {
    let url = static_download_url(manager)?;
    download_to_temp(&url, status_cb, &manager.cancel)
}

fn download_to_temp(
    url: &str,
    status_cb: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let folder = paths::downloads_dir();
    fs::create_dir_all(&folder)?;
    let destination = folder.join(format!("{}.appimage", paths::random_string()));
    http::download(url, &destination, status_cb, cancel)?;

    Ok(destination)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_text = t;
            p += 1;
        } else if let Some(star_position) = star {
            p = star_position + 1;
            star_text += 1;
            t = star_text;
        } else {
            return false;
        }
    }

    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }

    p == pattern.len()
}

fn asset_name(asset: &Value) -> &str {
    asset.get("name").and_then(Value::as_str).unwrap_or("")
}

fn arch_token(name: &str, tokens: &[&str]) -> bool {
    let name = name.to_lowercase();
    let separators = ['-', '_', '.'];

    tokens.iter().any(|token| {
        name.match_indices(token).any(|(index, _)| {
            let before = name[..index].chars().next_back();
            let after = name[index + token.len()..].chars().next();

            before.map(|c| separators.contains(&c)).unwrap_or(false)
                && after.map(|c| separators.contains(&c)).unwrap_or(false)
        })
    })
}

fn is_x86(name: &str) -> bool {
    arch_token(name, &["x86"])
}

fn is_arm(name: &str) -> bool {
    arch_token(name, &["arm64", "aarch64", "armv7l"])
}

fn pick_target(targets: &[Value]) -> Option<Value> {
    if targets.is_empty() {
        return None;
    }

    if targets.len() == 1 {
        return Some(targets[0].clone());
    }

    if std::env::consts::ARCH == "x86_64" {
        for target in targets {
            let name = asset_name(target);
            if is_x86(name) || !is_arm(name) {
                return Some(target.clone());
            }
        }
    }

    None
}

struct GithubTarget {
    asset: Value,
    zsync: Option<Value>,
}

fn github_target(manager: &Manager) -> Result<Option<GithubTarget>> {
    let mut allow_prereleases = manager.bool_value("allow_prereleases", false);

    let (username, repo, filename) = if let Some(embedded) = &manager.embedded {
        let parts: Vec<&str> = embedded.split('|').collect();

        if parts.len() != 5 {
            return Ok(None);
        }

        if matches!(parts[3], "latest-pre" | "latest-all") {
            allow_prereleases = true;
        }

        (
            parts[1].to_string(),
            parts[2].to_string(),
            parts[4].to_string(),
        )
    } else {
        let repo_value = manager.value("repo").unwrap_or("");
        let parts: Vec<&str> = repo_value.split('/').collect();

        if parts.len() < 2 {
            return Ok(None);
        }

        (
            parts[0].to_string(),
            parts[1].to_string(),
            manager.value("repo_filename").unwrap_or("").to_string(),
        )
    };

    let mut url = format!("https://api.github.com/repos/{username}/{repo}/releases");
    if !allow_prereleases {
        url.push_str("/latest");
    }

    let data = match http::get_json(&url) {
        Ok(data) => data,
        Err(_error) => {
            return Ok(None);
        }
    };

    let releases: Vec<&Value> = if allow_prereleases {
        data.as_array()
            .map(|releases| releases.iter().collect())
            .unwrap_or_default()
    } else {
        vec![&data]
    };

    let mut targets: Vec<Value> = Vec::new();
    let mut release_assets: Vec<Value> = Vec::new();

    for release in releases {
        if !allow_prereleases
            && release
                .get("draft")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            continue;
        }

        let assets: Vec<Value> = release
            .get("assets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        for asset in &assets {
            if glob_match(&filename, asset_name(asset)) {
                targets.push(asset.clone());

                if manager.embedded.is_some() {
                    break;
                }
            }
        }

        if !targets.is_empty() {
            release_assets = assets;
            break;
        }
    }

    let Some(zsync_or_asset) = pick_target(&targets) else {
        return Ok(None);
    };

    let temp_name = asset_name(&zsync_or_asset);
    let is_zsync = manager.embedded.is_some() && temp_name.ends_with(".zsync");
    let target_name = temp_name.strip_suffix(".zsync").unwrap_or(temp_name);

    if let Some(asset) = release_assets
        .iter()
        .find(|asset| asset_name(asset) == target_name)
    {
        return Ok(Some(GithubTarget {
            asset: asset.clone(),
            zsync: if is_zsync { Some(zsync_or_asset) } else { None },
        }));
    }

    Ok(None)
}

fn gitlab_url_data(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (netloc, path) = match rest.split_once('/') {
        Some((netloc, path)) => (netloc, path),
        None => (rest, ""),
    };

    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }

    Some((
        netloc.to_string(),
        parts.iter().take(3).cloned().collect::<Vec<_>>().join("/"),
    ))
}

fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn gitlab_target(manager: &Manager) -> Result<Option<Value>> {
    let Some(repo_url) = manager.value("repo_url") else {
        return Ok(None);
    };

    let Some((netloc, repo)) = gitlab_url_data(repo_url) else {
        return Ok(None);
    };

    let url = format!(
        "https://{netloc}/api/v4/projects/{}/releases",
        percent_encode(&repo)
    );

    let data = match http::get_json(&url) {
        Ok(data) => data,
        Err(_error) => {
            return Ok(None);
        }
    };

    let Some(release) = data.as_array().and_then(|releases| releases.first()) else {
        return Ok(None);
    };

    let Some(links) = release
        .get("assets")
        .and_then(|assets| assets.get("links"))
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };

    let filename = manager.value("repo_filename").unwrap_or("");
    let targets: Vec<Value> = links
        .iter()
        .filter(|link| glob_match(filename, asset_name(link)))
        .cloned()
        .collect();

    Ok(pick_target(&targets))
}

fn codeberg_target(manager: &Manager) -> Result<Option<Value>> {
    let repo_value = manager.value("repo").unwrap_or("");
    let parts: Vec<&str> = repo_value.split('/').collect();

    if parts.len() < 2 {
        return Ok(None);
    }

    let allow_prereleases = manager.bool_value("allow_prereleases", false);
    let mut url = format!(
        "https://codeberg.org/api/v1/repos/{}/{}/releases",
        parts[0], parts[1]
    );

    if allow_prereleases {
        url.push_str("?draft=exclude");
    } else {
        url.push_str("?pre-release=exclude&draft=exclude");
    }

    let data = match http::get_json(&url) {
        Ok(data) => data,
        Err(_error) => {
            return Ok(None);
        }
    };

    let Some(release) = data.as_array().and_then(|releases| releases.first()) else {
        return Ok(None);
    };

    let Some(assets) = release.get("assets").and_then(Value::as_array) else {
        return Ok(None);
    };

    let filename = manager.value("repo_filename").unwrap_or("");
    let targets: Vec<Value> = assets
        .iter()
        .filter(|asset| glob_match(filename, asset_name(asset)))
        .cloned()
        .collect();

    Ok(pick_target(&targets))
}

fn forgejo_url_data(url: &str) -> Option<(String, String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (netloc, path) = rest.split_once('/')?;
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();

    if parts.len() < 2 {
        return None;
    }

    Some((
        netloc.to_string(),
        parts[0].to_string(),
        parts[1].to_string(),
    ))
}

fn forgejo_target(manager: &Manager) -> Result<Option<Value>> {
    let Some(repo_url) = manager.value("repo_url") else {
        return Ok(None);
    };

    let Some((netloc, username, repo)) = forgejo_url_data(repo_url) else {
        return Ok(None);
    };

    let allow_prereleases = manager.bool_value("allow_prereleases", false);
    let mut url = format!("https://{netloc}/api/v1/repos/{username}/{repo}/releases");

    if !allow_prereleases {
        url.push_str("/latest");
    }

    let data = match http::get_json(&url) {
        Ok(data) => data,
        Err(_error) => {
            return Ok(None);
        }
    };

    let release = if allow_prereleases {
        data.as_array()
            .and_then(|releases| {
                releases.iter().find(|release| {
                    !release
                        .get("draft")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                })
            })
            .cloned()
    } else {
        Some(data.clone())
    };

    let Some(release) = release else {
        return Ok(None);
    };

    let Some(assets) = release.get("assets").and_then(Value::as_array) else {
        return Ok(None);
    };

    let filename = manager.value("repo_filename").unwrap_or("");
    let targets: Vec<Value> = assets
        .iter()
        .filter(|asset| glob_match(filename, asset_name(asset)))
        .cloned()
        .collect();

    if targets.len() == 1 {
        return Ok(Some(targets[0].clone()));
    }

    Ok(None)
}

struct FtpEntry {
    name: String,
    is_dir: bool,
    size: u64,
}

fn ftp_list(server: &str, path: &str) -> Result<Vec<FtpEntry>> {
    let url = format!(
        "{}/{}/",
        server.trim_end_matches('/'),
        path.trim_matches('/')
    );

    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--max-time",
            "120",
            &url,
        ])
        .output()?;

    if !output.status.success() {
        bail!("FTP listing failed for {url}");
    }

    Ok(parse_ftp_listing(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_ftp_listing(text: &str) -> Vec<FtpEntry> {
    let mut entries = Vec::new();

    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(permissions) = parts.next() else {
            continue;
        };

        if !permissions.starts_with('d') && !permissions.starts_with('-') {
            continue;
        }

        let (Some(_links), Some(_owner), Some(_group), Some(size)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };

        let Ok(size) = size.parse::<u64>() else {
            continue;
        };

        let rest: Vec<&str> = parts.collect();
        if rest.len() < 4 {
            continue;
        }

        entries.push(FtpEntry {
            name: rest[3..].join(" "),
            is_dir: permissions.starts_with('d'),
            size,
        });
    }

    entries
}

fn ftp_find(server: &str, base_path: &str, patterns: &[&str]) -> Result<Option<(String, u64)>> {
    if patterns.is_empty() {
        return Ok(None);
    }

    let entries = ftp_list(server, base_path)?;

    for entry in entries {
        if !glob_match(patterns[0], &entry.name) {
            continue;
        }

        let item_path = format!("{}/{}", base_path.trim_matches('/'), entry.name);

        if patterns.len() == 1 {
            if !entry.is_dir {
                return Ok(Some((
                    format!("/{}", item_path.trim_start_matches('/')),
                    entry.size,
                )));
            }
        } else if entry.is_dir {
            return ftp_find(server, &item_path, &patterns[1..]);
        }
    }

    Ok(None)
}

fn ftp_target(manager: &Manager) -> Result<Option<(String, u64)>> {
    let Some(server) = manager.value("url") else {
        return Ok(None);
    };

    let pattern = manager.value("filename").unwrap_or("");
    let parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();

    if parts.is_empty() {
        return Ok(None);
    }

    let wildcard_index = parts
        .iter()
        .position(|part| part.contains('*') || part.contains('?'));

    let Some(wildcard_index) = wildcard_index else {
        let full_path = parts.join("/");
        let (directory, name) = match full_path.rsplit_once('/') {
            Some((directory, name)) => (directory.to_string(), name.to_string()),
            None => (String::new(), full_path.clone()),
        };

        let entries = ftp_list(server, &directory)?;

        return Ok(entries
            .into_iter()
            .find(|entry| entry.name == name && !entry.is_dir)
            .map(|entry| {
                (
                    format!("/{}", full_path.trim_start_matches('/')),
                    entry.size,
                )
            }));
    };

    let base_path = parts[..wildcard_index].join("/");
    ftp_find(server, &base_path, &parts[wildcard_index..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing_matches_like_fnmatch() {
        assert!(glob_match(
            "LibreWolf-*.x86_64.AppImage",
            "LibreWolf-1.2.x86_64.AppImage"
        ));
        assert!(!glob_match("*.zsync", "app.AppImage"));
        assert!(glob_match("app.AppImage", "app.AppImage"));
        assert!(glob_match("app?.AppImage", "app1.AppImage"));
    }

    #[test]
    fn arch_tokens_require_separators() {
        assert!(is_x86("tool.x86_64.AppImage"));
        assert!(is_arm("tool-aarch64.AppImage"));
        assert!(!is_x86("x86tool.AppImage"));
    }

    #[test]
    fn embedded_urls_are_detected_in_binaries() {
        let data = b"\x7fELF....stuff\x00gh-releases-zsync|user|repo|latest|App-*x86_64.AppImage.zsync\x00";
        let position = find_bytes(data, b"gh-releases-zsync|").unwrap();
        let url = extract_line(&data[position..]).unwrap();
        let end = url.find(".zsync").unwrap();
        assert_eq!(
            &url[..end + 6],
            "gh-releases-zsync|user|repo|latest|App-*x86_64.AppImage.zsync"
        );
    }

    #[test]
    fn parses_embedded_urls_from_readelf_output() {
        let github = "String dump of section '.upd_info': [ 0] \
                      gh-releases-zsync|user|repo|latest|App-x86_64.AppImage.zsync ";
        assert_eq!(
            embedded_url_from_text(github).as_deref(),
            Some("gh-releases-zsync|user|repo|latest|App-x86_64.AppImage.zsync")
        );

        let static_url = "String dump of section '.upd_info': [ 0] \
                          zsync|https://example.org/App.AppImage.zsync ";
        assert_eq!(
            embedded_url_from_text(static_url).as_deref(),
            Some("zsync|https://example.org/App.AppImage.zsync")
        );
    }

    #[test]
    fn migrates_legacy_update_configs() {
        let (name, values) = migrate_legacy(
            "GithubUpdater",
            Some("https://github.com/user/repo/releases/download/v1/App.AppImage"),
            None,
        )
        .expect("github migration");
        assert_eq!(name, "GithubUpdater");
        assert!(values.contains(&("repo".to_string(), "user/repo".to_string())));
        assert!(values.contains(&("repo_filename".to_string(), "App.AppImage".to_string())));

        let (name, values) = migrate_legacy(
            "GitlabUpdater",
            Some("https://gitlab.com/user/repo/-/releases/download/v1/App.AppImage"),
            None,
        )
        .expect("gitlab migration");
        assert_eq!(name, "GitlabUpdater");
        assert!(values.contains(&(
            "repo_url".to_string(),
            "https://gitlab.com/user/repo".to_string()
        )));

        let (name, values) = migrate_legacy(
            "CodebergUpdater",
            Some("https://codeberg.org/user/repo/releases/download/v1/App.AppImage"),
            None,
        )
        .expect("codeberg migration");
        assert_eq!(name, "CodebergUpdater");
        assert!(values.contains(&("repo".to_string(), "user/repo".to_string())));

        let old = serde_json::json!({
            "url": "ftp://example.org/pub",
            "filename": "App-*.AppImage"
        });
        let (name, values) = migrate_legacy("FTPUpdater", None, Some(&old)).expect("ftp migration");
        assert_eq!(name, "FTPUpdater");
        assert!(values.contains(&("filename".to_string(), "App-*.AppImage".to_string())));

        let old = serde_json::json!({
            "repo_url": "https://github.com/user/repo",
            "repo_filename": "App-*.AppImage",
            "allow_prereleases": true
        });
        let (name, values) =
            migrate_legacy("GithubUpdater", None, Some(&old)).expect("github legacy migration");
        assert_eq!(name, "GithubUpdater");
        assert!(values.contains(&("repo".to_string(), "user/repo".to_string())));
        assert!(values.contains(&("allow_prereleases".to_string(), "true".to_string())));
    }

    #[test]
    fn parses_ftp_listings() {
        let listing = "-rw-r--r--    1 ftp      ftp      12345 Nov 01 12:00 App-1.0.AppImage\ndrwxr-xr-x 2 ftp ftp 4096 Nov 01 12:00 sub\n";
        let entries = parse_ftp_listing(listing);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "App-1.0.AppImage");
        assert_eq!(entries[0].size, 12345);
        assert!(entries[1].is_dir);
    }
}
