use anyhow::{anyhow, bail, Context, Result};
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::config::{self, Config};
use crate::desktop::DesktopFile;
use crate::hash;
use crate::managers::Manager;
use crate::paths;
use crate::settings;
use crate::shell;

pub const PROVIDER_NAME: &str = "AppImage";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum UpdateLogic {
    #[default]
    Unset,
    Keep,
    Replace,
}

#[derive(Clone, Debug, Default)]
pub struct AppElement {
    pub name: String,
    pub description: String,
    pub provider: String,
    pub installed: bool,
    pub file_path: String,
    pub trusted: bool,
    pub env_variables: Vec<String>,
    pub exec_arguments: String,
    pub desktop_file_path: Option<String>,
    pub desktop: Option<DesktopFile>,
    pub version: Option<String>,
    pub architecture: Option<String>,
    pub external_folder: bool,
    pub size: u64,
    pub update_logic: UpdateLogic,
    pub updating_from: Option<Box<AppElement>>,
}

#[derive(Debug, Clone)]
pub struct Extracted {
    pub extraction_folder: PathBuf,
    pub desktop_file: Option<PathBuf>,
    pub desktop: Option<DesktopFile>,
    pub icon_file: Option<PathBuf>,
    pub md5: String,
}

impl AppElement {
    pub fn config(&self, config: &Config) -> Vec<(String, String)> {
        config::get_app_config(config, &self.file_path)
    }
}

pub fn can_install_file(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };

    let mut head = [0u8; 16];
    let read = file.read(&mut head).unwrap_or(0);

    if read >= 11 && (&head[8..11] == b"AI\x01" || &head[8..11] == b"AI\x02") {
        return true;
    }

    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.eq_ignore_ascii_case("appimage"))
        .unwrap_or(false)
}

pub fn get_appimage_type(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut head = [0u8; 11];
    let read = file.read(&mut head)?;

    if read >= 11 {
        match &head[8..11] {
            b"AI\x01" => return Ok("1".to_string()),
            b"AI\x02" => return Ok("2".to_string()),
            _ => {}
        }
    }

    Ok("0".to_string())
}

/// If an AppImage was updated in place, its desktop entry may still hold the
/// old `X-AppImage-Version`. Refresh it when the binary is newer than the file.
fn refresh_stale_desktop_version(el: &mut AppElement) {
    let Some(desktop_path) = el.desktop_file_path.as_deref() else {
        return;
    };
    let Some(mut desktop) = el.desktop.clone() else {
        return;
    };

    let appimage_path = Path::new(&el.file_path);
    let desktop_path = Path::new(desktop_path);

    let (Ok(app_meta), Ok(desktop_meta)) =
        (fs::metadata(appimage_path), fs::metadata(desktop_path))
    else {
        return;
    };
    let (Ok(app_modified), Ok(desktop_modified)) = (app_meta.modified(), desktop_meta.modified())
    else {
        return;
    };
    if app_modified <= desktop_modified {
        return;
    }

    let Ok(extracted) = load_metadata(appimage_path) else {
        return;
    };
    let Some(version) = extracted.desktop.as_ref().and_then(|file| file.version()) else {
        return;
    };
    if desktop.version().as_deref() == Some(version.as_str()) {
        return;
    }

    desktop.set("Desktop Entry", "X-AppImage-Version", &version);
    if desktop.write(desktop_path).is_ok() {
        el.desktop = Some(desktop);
        el.version = Some(version);
    }
}

pub fn list_installed() -> Vec<AppElement> {
    let mut output = Vec::new();
    let desktop_dir = paths::applications_dir();

    if !desktop_dir.exists() {
        return output;
    }

    let default_folder = settings::appimages_folder();
    let manage_outside = settings::manage_files_outside_default_folder();

    let Ok(entries) = fs::read_dir(&desktop_dir) else {
        return output;
    };

    for entry in entries.flatten() {
        let desktop_path = entry.path();

        if !desktop_path.is_file() {
            continue;
        }

        if desktop_path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension != "desktop")
            .unwrap_or(true)
        {
            continue;
        }

        let Ok(desktop) = DesktopFile::from_path(&desktop_path) else {
            continue;
        };

        let try_exec = desktop.try_exec();
        if try_exec.is_empty() {
            continue;
        }

        let exec_path = PathBuf::from(&try_exec);
        if !exec_path.is_file() {
            continue;
        }

        let basename = exec_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let in_default_folder = default_folder.join(&basename).is_file();
        let included = manage_outside || in_default_folder;

        if !included || !can_install_file(&exec_path) {
            continue;
        }

        let args = shell::terminal_arguments(&desktop.exec());
        let version = desktop.version();
        let name = desktop.name();
        let description = desktop.comment();
        let size = fs::metadata(&exec_path).map(|meta| meta.len()).unwrap_or(0);

        let element = AppElement {
            name,
            description,
            provider: PROVIDER_NAME.to_string(),
            installed: true,
            file_path: try_exec,
            trusted: true,
            env_variables: args.env_vars,
            exec_arguments: args.arguments.join(" "),
            desktop_file_path: Some(desktop_path.to_string_lossy().to_string()),
            desktop: Some(desktop),
            version,
            external_folder: !in_default_folder,
            size,
            ..Default::default()
        };

        // Several desktop files can point at the same AppImage (for example
        // after a rename or a manual integration). Show the app only once and
        // prefer the desktop file whose name matches the AppImage name.
        let app_stem = exec_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let new_desktop_stem = desktop_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let new_matches = new_desktop_stem == app_stem;

        if let Some(existing) = output
            .iter_mut()
            .find(|existing| existing.file_path == element.file_path)
        {
            let old_matches = existing
                .desktop_file_path
                .as_deref()
                .and_then(|path| Path::new(path).file_stem())
                .map(|stem| stem.to_string_lossy().to_lowercase() == app_stem)
                .unwrap_or(false);

            if new_matches && !old_matches {
                *existing = element;
            }
            continue;
        }

        output.push(element);
    }

    for element in &mut output {
        refresh_stale_desktop_version(element);
    }

    output
}

fn files_equal(first: &Path, second: &Path) -> bool {
    let (Ok(mut a), Ok(mut b)) = (fs::File::open(first), fs::File::open(second)) else {
        return false;
    };

    let mut buf_a = [0u8; 64 * 1024];
    let mut buf_b = [0u8; 64 * 1024];

    loop {
        let read_a = match a.read(&mut buf_a) {
            Ok(read) => read,
            Err(_) => return false,
        };
        let read_b = match b.read(&mut buf_b) {
            Ok(read) => read,
            Err(_) => return false,
        };

        if read_a != read_b || buf_a[..read_a] != buf_b[..read_b] {
            return false;
        }

        if read_a == 0 {
            return true;
        }
    }
}

fn new_element(path: &Path) -> Result<AppElement> {
    let app_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| anyhow!("Invalid file path"))?;

    let name = if app_name.to_lowercase().ends_with(".appimage") {
        app_name[..app_name.len() - ".appimage".len()].to_string()
    } else {
        app_name
    };

    let size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);

    Ok(AppElement {
        name,
        description: String::new(),
        provider: PROVIDER_NAME.to_string(),
        installed: false,
        file_path: path.to_string_lossy().to_string(),
        trusted: true,
        size,
        ..Default::default()
    })
}

pub fn is_installed(el: &mut AppElement) -> bool {
    if el.file_path.is_empty() || !Path::new(&el.file_path).exists() {
        return false;
    }

    for installed in list_installed() {
        if installed.file_path.is_empty() || !Path::new(&installed.file_path).exists() {
            continue;
        }

        if installed.file_path == el.file_path
            || files_equal(Path::new(&installed.file_path), Path::new(&el.file_path))
        {
            el.file_path = installed.file_path.clone();
            return true;
        }
    }

    false
}

pub fn create_element_from_file(path: &Path) -> Result<AppElement> {
    if !can_install_file(path) {
        bail!("This file type is not supported");
    }

    let mut element = new_element(path)?;

    if is_installed(&mut element) {
        if let Some(installed) = list_installed()
            .into_iter()
            .find(|installed| installed.file_path == element.file_path)
        {
            return Ok(installed);
        }
    }

    Ok(element)
}

pub fn create_new_element(path: &Path) -> Result<AppElement> {
    if !can_install_file(path) {
        bail!("This file type is not supported");
    }

    new_element(path)
}

pub fn refresh_data(el: &mut AppElement) -> Result<()> {
    let extracted = load_metadata(Path::new(&el.file_path))?;
    apply_extracted_data(el, &extracted);
    Ok(())
}

pub fn apply_extracted_data(el: &mut AppElement, extracted: &Extracted) {
    if let Some(desktop) = &extracted.desktop {
        el.name = desktop.name();
        el.description = desktop.comment();
        el.version = desktop.version();
        el.desktop = Some(desktop.clone());
    }
}

pub fn set_trusted(path: &Path) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

fn remove_special_chars(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
        .collect()
}

/// Turn an application name into a CapitalCamelCase file name part. Existing
/// capitalisation inside words is kept (e.g. "OpenGOAL" -> "OpenGOAL").
fn camel_case_name(value: &str) -> String {
    let mut result = String::new();

    for word in value.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }

        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            result.extend(first.to_uppercase());
            result.extend(chars);
        }
    }

    result
}

fn stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn cleanup_duplicate_desktop_files(destination_appimage: &Path, destination_desktop: &Path) {
    let Ok(entries) = fs::read_dir(paths::applications_dir()) else {
        return;
    };

    let target = destination_appimage.to_string_lossy().to_string();

    for entry in entries.flatten() {
        let path = entry.path();

        if path == destination_desktop || !path.is_file() {
            continue;
        }

        if path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension != "desktop")
            .unwrap_or(true)
        {
            continue;
        }

        let Ok(desktop) = DesktopFile::from_path(&path) else {
            continue;
        };

        let managed = desktop.get("Desktop Entry", "X-AppImage-Name").is_some()
            || desktop.get("Desktop Entry", "X-AppImage-Version").is_some();

        if !managed {
            continue;
        }

        let try_exec = desktop.try_exec();
        let exec = desktop.exec();
        let points_to_target = try_exec == target
            || exec
                .split_whitespace()
                .any(|part| part.trim_matches('"') == target);

        if points_to_target {
            let _ = fs::remove_file(&path);
        }
    }
}

fn upsert(entries: &mut Vec<(String, String)>, key: &str, value: String) {
    if let Some(entry) = entries
        .iter_mut()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(key))
    {
        entry.1 = value;
    } else {
        entries.push((key.to_string(), value));
    }
}

pub fn update_desktop_file(el: &mut AppElement) -> Result<()> {
    let desktop_path = el
        .desktop_file_path
        .clone()
        .ok_or_else(|| anyhow!("desktop_file_path not specified"))?;
    let mut desktop = DesktopFile::from_path(Path::new(&desktop_path))?;

    let try_exec = desktop.try_exec();
    let exec_arguments = if el.exec_arguments.is_empty() {
        String::new()
    } else {
        format!(" {}", el.exec_arguments)
    };
    let env_variables = if el.env_variables.is_empty() {
        String::new()
    } else {
        format!("env {} ", el.env_variables.join(" "))
    };

    let exec_command = format!("{env_variables}{}{exec_arguments}", shell::quote(&try_exec));

    desktop.set("Desktop Entry", "Exec", &exec_command);
    desktop.write(Path::new(&desktop_path))?;
    el.desktop = Some(desktop);

    Ok(())
}

pub fn install_file(el: &mut AppElement, config: &mut Config) -> Result<()> {
    let source = PathBuf::from(&el.file_path);
    let destination_folder = settings::appimages_folder();
    let extracted = load_metadata(&source)?;
    let extracted_desktop = extracted
        .desktop
        .clone()
        .ok_or_else(|| anyhow!("No desktop entry was found inside {}", source.display()))?;

    let desktop_name = extracted_desktop.name();
    let version = extracted_desktop.version();
    let default_arguments = shell::terminal_arguments(&extracted_desktop.exec()).arguments;
    let previous = el.updating_from.as_ref().map(|element| (**element).clone());

    fs::create_dir_all(&destination_folder)?;

    let source_parent = source
        .parent()
        .map(|parent| fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf()));
    let destination_canonical = fs::canonicalize(&destination_folder).ok();
    let source_in_destination = match (&source_parent, &destination_canonical) {
        (Some(source), Some(destination)) => source == destination,
        _ => false,
    };

    let appimage_filename;
    let prefixed_filename;

    if el.update_logic == UpdateLogic::Replace && previous.is_some() {
        let previous = previous.as_ref().expect("previous element checked above");
        appimage_filename = Path::new(&previous.file_path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        prefixed_filename = previous
            .desktop_file_path
            .as_deref()
            .map(|path| {
                stem(
                    &Path::new(path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                )
            })
            .unwrap_or_default();
    } else if source_in_destination {
        appimage_filename = source
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        prefixed_filename = stem(&appimage_filename);
    } else {
        let source_stem = stem(&source.file_name().unwrap_or_default().to_string_lossy());
        let mut base_name = if desktop_name.is_empty() {
            format!("GearLever{}", camel_case_name(&source_stem))
        } else {
            camel_case_name(&desktop_name)
        };

        if base_name.is_empty() {
            base_name = "GearLever".to_string();
        }

        let mut append_extension = true;

        if settings::exec_as_name_for_terminal_apps() && extracted_desktop.terminal() {
            append_extension = false;
            if base_name == "AppDir" && !desktop_name.is_empty() {
                base_name = camel_case_name(&desktop_name);
            }
        }

        let extension = if append_extension { ".AppImage" } else { "" };
        let files_in_destination: Vec<String> = fs::read_dir(&destination_folder)?
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();

        let mut filename = format!("{base_name}{extension}");
        let mut index = 0;

        while files_in_destination.contains(&filename) {
            if index == 0 {
                if let Some(version) = version.as_ref().filter(|value| !value.is_empty()) {
                    filename = format!(
                        "{base_name}_{}{extension}",
                        remove_special_chars(version).replace('.', "_")
                    );
                } else {
                    filename = format!("{base_name}_{index}{extension}");
                }
            } else {
                filename = format!("{base_name}_{index}{extension}");
            }

            index += 1;
        }

        prefixed_filename = stem(&filename);
        appimage_filename = filename;
    }

    let destination_appimage = if source_in_destination {
        source.clone()
    } else {
        let destination = destination_folder.join(&appimage_filename);
        fs::copy(&source, &destination).with_context(|| {
            format!(
                "Cannot copy {} to {}",
                source.display(),
                destination.display()
            )
        })?;
        destination
    };

    el.file_path = destination_appimage.to_string_lossy().to_string();
    set_trusted(&destination_appimage)?;

    let mut destination_icon: Option<PathBuf> = None;
    if let Some(icon_file) = &extracted.icon_file {
        if icon_file.exists() {
            let icons_folder = destination_folder.join(".icons");
            fs::create_dir_all(&icons_folder)?;

            let extension = icon_extension(icon_file);
            let target = icons_folder.join(format!("{prefixed_filename}{extension}"));
            fs::copy(icon_file, &target)?;
            destination_icon = Some(target);
        }
    }

    fs::create_dir_all(paths::applications_dir())?;
    let desktop_filename = format!("{prefixed_filename}.desktop").replace(' ', "_");
    let destination_desktop = paths::applications_dir().join(desktop_filename);

    let mut exec_arguments = default_arguments.clone();

    if let Some(previous) = &previous {
        if !previous.exec_arguments.is_empty() {
            let previous_config = config::get_app_config(config, &previous.file_path);
            let previous_default =
                config::get_value(&previous_config, "default_exec_arguments").unwrap_or("");

            if previous.exec_arguments != previous_default {
                exec_arguments = shell::split_command(&previous.exec_arguments);
            }
        }
    }

    el.exec_arguments = exec_arguments.join(" ");

    let mut desktop = extracted_desktop.clone();
    let destination_path = destination_appimage.to_string_lossy().to_string();
    desktop.set("Desktop Entry", "TryExec", &destination_path);

    let mut exec_argv = vec![destination_path.clone()];
    exec_argv.extend(exec_arguments.iter().cloned());
    desktop.set("Desktop Entry", "Exec", &shell::join_command(&exec_argv));

    // `destination_icon` is the AppImage's own `.DirIcon`, so it always matches
    // the version being integrated. Only fall back to a host theme icon when the
    // AppImage does not ship one.
    let desktop_icon = destination_icon
        .as_ref()
        .map(|path| path.to_string_lossy().to_string())
        .or_else(|| theme_icon_name(&extracted_desktop))
        .unwrap_or_else(|| "applications-other".to_string());
    desktop.set("Desktop Entry", "Icon", &desktop_icon);

    for action in desktop.actions() {
        let section = format!("Desktop Action {action}");
        let action_arguments =
            shell::terminal_arguments(&desktop.get(&section, "Exec").unwrap_or_default()).arguments;

        desktop.set(&section, "Icon", &desktop_icon);

        let mut action_argv = vec![destination_path.clone()];
        action_argv.extend(action_arguments);
        desktop.set(&section, "Exec", &shell::join_command(&action_argv));
    }

    // When several versions of the same app are kept side by side, append the
    // version (or a short content hash) so their menu entries stay distinct.
    if el.update_logic == UpdateLogic::Keep {
        let display_version = version
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                let md5 = if extracted.md5.is_empty() {
                    hash::md5_file(&source).unwrap_or_default()
                } else {
                    extracted.md5.clone()
                };
                md5.chars().take(6).collect::<String>()
            });
        desktop.set(
            "Desktop Entry",
            "Name",
            &format!("{desktop_name} ({display_version})"),
        );
    }

    if let Some(version) = &version {
        desktop.set("Desktop Entry", "X-AppImage-Version", version);
    }
    desktop.set("Desktop Entry", "X-AppImage-Name", &desktop_name);

    desktop.write(&destination_desktop)?;
    cleanup_duplicate_desktop_files(&destination_appimage, &destination_desktop);

    el.desktop = Some(desktop);
    el.desktop_file_path = Some(destination_desktop.to_string_lossy().to_string());
    el.installed = true;
    el.name = desktop_name;
    el.description = extracted_desktop.comment();
    el.version = version;
    el.size = fs::metadata(&destination_appimage)
        .map(|meta| meta.len())
        .unwrap_or(0);

    if let Some(previous) = &previous {
        if !previous.env_variables.is_empty() {
            el.env_variables = previous.env_variables.clone();
            update_desktop_file(el)?;
        }
    }

    if !el
        .env_variables
        .iter()
        .any(|variable| variable.starts_with("DESKTOPINTEGRATION="))
    {
        el.env_variables.push("DESKTOPINTEGRATION=1".to_string());
        update_desktop_file(el)?;
    }

    let mut app_config = config::get_app_config(config, &el.file_path);
    upsert(
        &mut app_config,
        "default_exec_arguments",
        default_arguments.join(" "),
    );
    config::set_app_config(config, &el.file_path, &el.name, &app_config)?;

    if settings::move_appimage_on_integration() && !source_in_destination {
        let _ = fs::remove_file(&source);
    }

    let _ = Command::new("update-desktop-database")
        .arg(paths::applications_dir())
        .arg("-q")
        .output();

    el.updating_from = None;

    Ok(())
}

/// Prefer an icon provided by the current icon theme so custom themes can
/// override the icon bundled with the AppImage.
fn theme_icon_name(desktop: &DesktopFile) -> Option<String> {
    let icon = desktop.icon();

    if icon.is_empty() || icon.contains('/') {
        return None;
    }

    let icon = match Path::new(&icon)
        .extension()
        .and_then(|value| value.to_str())
    {
        Some("png" | "svg" | "xpm") => Path::new(&icon)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or(icon),
        _ => icon,
    };

    let display = gtk::gdk::Display::default()?;
    let theme = gtk::IconTheme::for_display(&display);
    theme.has_icon(&icon).then_some(icon)
}

fn trash(path: &Path) -> Result<()> {
    let output = Command::new("gio")
        .arg("trash")
        .arg("--")
        .arg(path)
        .output()
        .context("gio trash failed to start")?;

    if !output.status.success() {
        bail!("gio trash failed");
    }

    Ok(())
}

pub fn uninstall(
    el: &AppElement,
    force_delete: bool,
    remove_configuration: bool,
    config: &mut Config,
) {
    let file_path = Path::new(&el.file_path);

    if force_delete {
        let _ = fs::remove_file(file_path);
    } else if trash(file_path).is_err() {
        let _ = fs::remove_file(file_path);
    }

    if let Some(desktop_path) = &el.desktop_file_path {
        let _ = fs::remove_file(desktop_path);
    }

    let icon = el
        .desktop
        .as_ref()
        .and_then(|desktop| desktop.get("Desktop Entry", "Icon"))
        .unwrap_or_default();

    if icon.contains('/') && Path::new(&icon).is_file() {
        let _ = fs::remove_file(&icon);
    } else if let Some(desktop_path) = &el.desktop_file_path {
        let icons_folder = settings::appimages_folder().join(".icons");

        if icons_folder.is_dir() {
            let desktop_stem = Path::new(desktop_path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_default();

            if let Ok(entries) = fs::read_dir(&icons_folder) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy() == desktop_stem)
                        .unwrap_or(false)
                    {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
    }

    if remove_configuration {
        let _ = config::delete_update_config(config, &el.file_path);
    }

    let _ = config::delete_app_config(config, &el.file_path);
    let _ = config::delete_update_config(config, &el.file_path);
}

/// Detect the ELF architecture of an AppImage, mirroring the Python provider.
pub fn get_elf_architecture(path: &Path) -> Option<String> {
    let output = Command::new("file")
        .args(["--brief", &path.to_string_lossy()])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let description = String::from_utf8_lossy(&output.stdout).to_lowercase();

    if description.contains("aarch64") || description.contains(" arm ") {
        Some("aarch64".to_string())
    } else if description.contains("x86-64") || description.contains("x86_64") {
        Some("x86_64".to_string())
    } else {
        None
    }
}

fn is_nixos() -> bool {
    fs::read_to_string("/etc/os-release")
        .map(|text| text.lines().any(|line| line.trim() == "NAME=NixOS"))
        .unwrap_or(false)
}

const DESKTOP_EXEC_CODES: [&str; 7] = ["%f", "%F", "%u", "%U", "%i", "%c", "%k"];

fn launch_command(el: &AppElement) -> Result<Command> {
    let mut command = if is_nixos() {
        let mut command = Command::new("appimage-run");
        command.arg(&el.file_path);
        command
    } else if el.installed {
        if let Some(desktop_path) = &el.desktop_file_path {
            let desktop_name = Path::new(desktop_path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();

            let gtk_launch = Command::new("gtk-launch").arg(desktop_name).spawn();
            if gtk_launch.is_ok() {
                return Ok(Command::new("true"));
            }
        }

        let desktop = el.desktop.as_ref();
        let command_line = desktop
            .map(DesktopFile::exec)
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| el.file_path.clone());
        let mut tokens = shell::split_command(&command_line);
        tokens.retain(|token| !DESKTOP_EXEC_CODES.contains(&token.as_str()));

        let (program, args) = tokens
            .split_first()
            .ok_or_else(|| anyhow!("Missing executable for {}", el.name))?;

        let mut command = Command::new(program);
        command.args(args);
        command
    } else {
        let mut tokens = el
            .desktop
            .as_ref()
            .map(DesktopFile::exec)
            .map(|line| shell::split_command(&line))
            .unwrap_or_default();

        tokens.retain(|token| !DESKTOP_EXEC_CODES.contains(&token.as_str()));
        if tokens.first().map(String::as_str) != Some(el.file_path.as_str()) {
            tokens.insert(0, el.file_path.clone());
        }

        let (program, args) = tokens
            .split_first()
            .ok_or_else(|| anyhow!("Missing executable for {}", el.name))?;

        let mut command = Command::new(program);
        command.args(args);
        command
    };

    if let Some(parent) = Path::new(&el.file_path).parent() {
        command.current_dir(parent);
    }

    Ok(command)
}

#[allow(deprecated)]
fn show_fuse_dialog() {
    let dialog = adw::MessageDialog::builder()
        .heading("Error")
        .body(
            "AppImages require FUSE to run. You might still be able to run it with \
             --appimage-extract-and-run in the command line arguments.\n\nClick the link below \
             for more information.\n<a href=\"https://github.com/AppImage/AppImageKit/wiki/FUSE\">\
             https://github.com/AppImage/AppImageKit/wiki/FUSE</a>",
        )
        .body_use_markup(true)
        .build();

    dialog.add_response("close", "Dismiss");

    if let Some(window) = gtk::Application::default().active_window() {
        dialog.set_transient_for(Some(&window));
    }

    dialog.present();
}

/// Launch an AppImage through its desktop entry, or directly when it has not
/// been integrated yet.
pub fn launch(el: &AppElement) -> Result<()> {
    if !el.trusted {
        bail!("This app has not been trusted yet");
    }

    let mut command = launch_command(el)?;

    if command.get_program() == "true" {
        return Ok(());
    }

    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    // Show launcher output in the terminal and surface the FUSE error the same
    // way the Python provider did, without blocking the GTK main thread.
    std::thread::spawn(move || {
        let Ok(output) = child.wait_with_output() else {
            return;
        };

        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stderr));

        let text = text.trim();
        if text.is_empty() {
            return;
        }

        eprintln!("{text}");

        if text.contains("AppImages require FUSE to run.") {
            glib::MainContext::default().invoke(show_fuse_dialog);
        }
    });

    Ok(())
}

/// Re-read the metadata of an installed AppImage by reinstalling a temporary
/// copy. Useful when an AppImage updated itself in place.
pub fn reload_metadata(el: &mut AppElement, config: &mut Config) -> Result<()> {
    if !el.installed {
        return Ok(());
    }

    let destination = paths::extraction_dir().join(format!("gearlever_{}", paths::random_string()));
    fs::create_dir_all(&destination)?;
    let temporary = destination.join("tmp.appimage");
    fs::copy(&el.file_path, &temporary)?;
    set_trusted(&temporary)?;

    uninstall(el, false, false, config);

    el.file_path = temporary.to_string_lossy().to_string();
    el.installed = false;
    el.desktop_file_path = None;
    install_file(el, config)
}

pub fn is_app_running(el: &AppElement) -> bool {
    if el.file_path.is_empty() {
        return false;
    }

    let Ok(output) = Command::new("ps").args(["-eo", "exe"]).output() else {
        return false;
    };

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim() == el.file_path)
}

pub fn update_from_url(
    el: &mut AppElement,
    manager: &Manager,
    config: &mut Config,
    status_cb: &mut dyn FnMut(f32),
) -> Result<Option<AppElement>> {
    let (update_path, _hash) = manager.download(status_cb)?;

    if !can_install_file(&update_path) {
        bail!("The downloaded file is not a valid appimage, please check if the provided URL is correct");
    }

    let mut new_element = create_new_element(&update_path)?;
    new_element.update_logic = UpdateLogic::Replace;
    new_element.updating_from = Some(Box::new(el.clone()));

    install_file(&mut new_element, config)?;

    new_element.updating_from = None;
    new_element.update_logic = UpdateLogic::Unset;

    Ok(Some(new_element))
}

fn has_desktop(directory: &Path) -> bool {
    fs::read_dir(directory)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension == "desktop")
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn elf_appimage_offset(path: &Path) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let mut identifier = [0u8; 64];
    let read = file.read(&mut identifier).ok()?;

    if read < 52 {
        return None;
    }

    let is_64 = identifier[4] == 2;
    let is_little_endian = identifier[5] == 1;

    let read_u16 = |bytes: &[u8]| {
        if is_little_endian {
            u16::from_le_bytes([bytes[0], bytes[1]])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        }
    };
    let read_u32 = |bytes: &[u8]| {
        let mut buffer = [0u8; 4];
        buffer.copy_from_slice(bytes);
        if is_little_endian {
            u32::from_le_bytes(buffer)
        } else {
            u32::from_be_bytes(buffer)
        }
    };
    let read_u64 = |bytes: &[u8]| {
        let mut buffer = [0u8; 8];
        buffer.copy_from_slice(bytes);
        if is_little_endian {
            u64::from_le_bytes(buffer)
        } else {
            u64::from_be_bytes(buffer)
        }
    };

    let (section_offset, section_entry_size, section_count) = if is_64 {
        (
            read_u64(&identifier[0x28..0x30]),
            read_u16(&identifier[0x3A..0x3C]),
            read_u16(&identifier[0x3C..0x3E]),
        )
    } else {
        (
            read_u32(&identifier[0x20..0x24]) as u64,
            read_u16(&identifier[0x2E..0x30]),
            read_u16(&identifier[0x30..0x32]),
        )
    };

    Some(section_offset + section_entry_size as u64 * section_count as u64)
}

fn run_extractor(command: &mut Command) -> bool {
    command
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn extract_appimage(file: &Path) -> Result<PathBuf> {
    let destination = paths::extraction_dir().join(format!("gearlever_{}", paths::random_string()));
    fs::create_dir_all(&destination)?;

    let squashfs_root = destination.join("squashfs-root");
    let file_path = file.to_string_lossy().to_string();

    let dwarfs_available = run_extractor(Command::new("dwarfsck").args([
        format!("--input={file_path}"),
        "-q".to_string(),
        "-detail=0".to_string(),
        "--no-check".to_string(),
    ]));

    if dwarfs_available {
        fs::create_dir_all(&squashfs_root)?;

        let extracted = run_extractor(Command::new("dwarfsextract").args([
            format!("--input={file_path}"),
            format!("--output={}", squashfs_root.display()),
            "--pattern=**.png".to_string(),
            "--pattern=**.svg".to_string(),
            "--pattern=**.desktop".to_string(),
            "--pattern=.DirIcon".to_string(),
        ]));

        if extracted && has_desktop(&squashfs_root) {
            return Ok(squashfs_root);
        }

        let _ = fs::remove_dir_all(&squashfs_root);
    }

    // Skip `7zz t`: it scans the whole AppImage and is very slow on large
    // files. `7zz x` with patterns is fast and fails cleanly if unsupported.
    let extracted = run_extractor(
        Command::new("7zz")
            .args([
                "x".to_string(),
                file_path.clone(),
                format!("-o{}", squashfs_root.display()),
                "-y".to_string(),
                "-bso0".to_string(),
                "-bsp0".to_string(),
                "-ir!*.png".to_string(),
                "-ir!*.svg".to_string(),
                "-ir!*.desktop".to_string(),
                "-xr!*.desktop*/".to_string(),
                "-xr!*.svg*/".to_string(),
                "-xr!*.png*/".to_string(),
                "-ir0!.DirIcon".to_string(),
            ])
            .current_dir(&destination),
    );

    if extracted && has_desktop(&squashfs_root) {
        return Ok(squashfs_root);
    }

    let _ = fs::remove_dir_all(&squashfs_root);

    if let Some(offset) = elf_appimage_offset(file) {
        let offset = offset.to_string();

        let list_works = run_extractor(Command::new("unsquashfs").args([
            "-o".to_string(),
            offset.clone(),
            "-l".to_string(),
            file_path.clone(),
        ]));

        if list_works {
            let extracted = run_extractor(Command::new("unsquashfs").args([
                "-o".to_string(),
                offset,
                "-d".to_string(),
                squashfs_root.to_string_lossy().to_string(),
                file_path.clone(),
            ]));

            if extracted && has_desktop(&squashfs_root) {
                return Ok(squashfs_root);
            }

            let _ = fs::remove_dir_all(&squashfs_root);
        }
    }

    if settings::block_unsafe_extractor() {
        bail!("Any attempts at loading this app's metadata failed; if you want proceed using appimage-extract, please disable the security option in the settings.");
    }

    let cloned = destination.join("app.appimage");
    fs::copy(file, &cloned)?;
    set_trusted(&cloned)?;

    let extracted = run_extractor(
        Command::new(&cloned)
            .arg("--appimage-extract")
            .current_dir(&destination),
    );

    if extracted && squashfs_root.exists() {
        Ok(squashfs_root)
    } else {
        bail!("Could not extract {}", file.display());
    }
}

fn strip_icon_extension(icon: &str) -> String {
    let mut name = icon;
    for extension in [".png", ".svg", ".xpm"] {
        if let Some(stripped) = name.strip_suffix(extension) {
            name = stripped;
            break;
        }
    }
    name.to_string()
}

fn is_image_data(head: &[u8]) -> bool {
    head.starts_with(b"\x89PNG\r\n\x1a\n") || String::from_utf8_lossy(head).contains("<svg")
}

/// Work out an extension for an icon from its contents. AppImage `.DirIcon`
/// files are often extensionless, and `GtkImage`/desktop environments are more
/// reliable when the copied icon has the right suffix.
fn icon_extension(path: &Path) -> String {
    if let Ok(mut file) = fs::File::open(path) {
        let mut head = [0u8; 4096];
        if let Ok(read) = file.read(&mut head) {
            let head = &head[..read];

            if head.starts_with(b"\x89PNG\r\n\x1a\n") {
                return ".png".to_string();
            }

            if String::from_utf8_lossy(head).contains("<svg") {
                return ".svg".to_string();
            }
        }
    }

    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_lowercase())
        .as_deref()
    {
        Some("png") => ".png".to_string(),
        Some("svg") => ".svg".to_string(),
        Some("xpm") => ".xpm".to_string(),
        _ => String::new(),
    }
}

fn resolve_diricon(path: &Path) -> Option<PathBuf> {
    let mut file = fs::File::open(path).ok()?;
    let mut head = [0u8; 4096];
    let read = file.read(&mut head).ok()?;
    let head = &head[..read];

    if is_image_data(head) {
        return Some(path.to_path_buf());
    }

    // A text `.DirIcon` contains the path of the real icon, relative to the
    // AppDir root.
    let content = fs::read_to_string(path).ok()?;
    let linked = path.parent()?.join(content.trim());

    if linked.is_file() {
        Some(linked)
    } else {
        None
    }
}

fn find_icon(extraction_folder: &Path, icon_name: &str) -> Option<PathBuf> {
    // The AppImage spec makes `.DirIcon` the canonical icon for the AppDir.
    let diricon = extraction_folder.join(".DirIcon");
    if diricon.is_file() {
        if let Some(resolved) = resolve_diricon(&diricon) {
            return Some(resolved);
        }
    }

    if icon_name.is_empty() {
        return None;
    }

    let root_svg = extraction_folder.join(format!("{icon_name}.svg"));
    if root_svg.is_file() {
        return Some(root_svg);
    }

    let hicolor = format!("/usr/share/icons/hicolor");
    let candidates = [
        format!("{hicolor}/scalable/apps/{icon_name}.svg"),
        format!("{hicolor}/512x512/apps/{icon_name}.png"),
        format!("{hicolor}/256x256/apps/{icon_name}.png"),
        format!("{hicolor}/128x128/apps/{icon_name}.png"),
        format!("{hicolor}/96x96/apps/{icon_name}.png"),
    ];

    for candidate in candidates {
        let path = extraction_folder.join(candidate.trim_start_matches('/'));
        if path.is_file() {
            return Some(path);
        }
    }

    let root_png = extraction_folder.join(format!("{icon_name}.png"));
    if root_png.is_file() {
        return Some(root_png);
    }

    None
}

pub fn load_metadata(file: &Path) -> Result<Extracted> {
    let md5 = String::new();
    let tmp_folder =
        paths::extraction_dir().join(format!("gearlever_appimage_{}", paths::random_string()));

    if tmp_folder.exists() {
        let _ = fs::remove_dir_all(&tmp_folder);
    }

    fs::create_dir_all(&tmp_folder)?;

    let extraction_folder = extract_appimage(file)?;

    if !extraction_folder.exists() {
        bail!(
            "Missing mounted extraction folder {}",
            extraction_folder.display()
        );
    }

    let mut desktop_file = None;
    let mut desktop = None;
    let mut icon_file = None;

    if let Ok(entries) = fs::read_dir(&extraction_folder) {
        for entry in entries.flatten() {
            let path = entry.path();

            if path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .map(|extension| extension == "desktop")
                    .unwrap_or(false)
            {
                let destination = tmp_folder.join("app.desktop");
                fs::copy(&path, &destination)?;
                desktop_file = Some(destination);
                break;
            }
        }
    }

    if let Some(path) = &desktop_file {
        desktop = DesktopFile::from_path(path).ok();
    }

    let icon_name = desktop
        .as_ref()
        .map(|desktop_entry| strip_icon_extension(&desktop_entry.icon()))
        .unwrap_or_default();

    if let Some(source) = find_icon(&extraction_folder, &icon_name) {
        let extension = icon_extension(&source);
        let destination = tmp_folder.join(format!("icon{extension}"));

        if fs::copy(&source, &destination).is_ok() {
            icon_file = Some(destination);
        }
    }

    Ok(Extracted {
        extraction_folder: tmp_folder,
        desktop_file,
        desktop,
        icon_file,
        md5,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_appdir() -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!(
            "gearlever-diricon-test-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn diricon_text_file_resolves_relative_icon() {
        let appdir = temp_appdir();
        fs::create_dir_all(appdir.join("icons")).unwrap();
        let icon = appdir.join("icons/app.svg");
        fs::write(&icon, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        fs::write(appdir.join(".DirIcon"), "icons/app.svg").unwrap();

        let resolved = find_icon(&appdir, "").unwrap();
        assert_eq!(resolved, icon);
        assert_eq!(icon_extension(&resolved), ".svg");

        let _ = fs::remove_dir_all(&appdir);
    }

    #[test]
    fn diricon_image_is_preferred_over_desktop_icon() {
        let appdir = temp_appdir();
        let diricon = appdir.join(".DirIcon");
        fs::write(&diricon, b"\x89PNG\r\n\x1a\nrest").unwrap();
        fs::write(appdir.join("other.svg"), "<svg/>").unwrap();

        assert_eq!(find_icon(&appdir, "other"), Some(diricon.clone()));
        assert_eq!(icon_extension(&diricon), ".png");

        let _ = fs::remove_dir_all(&appdir);
    }

    #[test]
    fn camel_case_app_names() {
        assert_eq!(camel_case_name("Hedge Mod Manager"), "HedgeModManager");
        assert_eq!(camel_case_name("PhotoCraft"), "PhotoCraft");
        assert_eq!(camel_case_name("Z-Library"), "ZLibrary");
        assert_eq!(camel_case_name("OpenGOAL-Launcher"), "OpenGOALLauncher");
        assert_eq!(camel_case_name("PS5 Dump Forge"), "PS5DumpForge");
    }

    #[test]
    fn falls_back_to_icon_named_by_desktop_entry() {
        let appdir = temp_appdir();
        let icon = appdir.join("other.svg");
        fs::write(&icon, "<svg/>").unwrap();

        assert_eq!(find_icon(&appdir, "other"), Some(icon));
        assert_eq!(find_icon(&appdir, ""), None);

        let _ = fs::remove_dir_all(&appdir);
    }
}
