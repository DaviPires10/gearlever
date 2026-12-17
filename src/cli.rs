use anyhow::Result;
use serde_json::json;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::appimage::{self, AppElement, UpdateLogic};
use crate::config::{self, Config};
use crate::http;
use crate::managers::{self, ManagerDef};

const OPTIONS: &[(&str, &str)] = &[
    ("integrate", "Integrate an AppImage file"),
    ("update", "Update an AppImage file"),
    ("remove", "Trashes an AppImage, its .desktop file and icons"),
    ("remove-all", "Removes all AppImages"),
    ("list-installed", "List integrated apps"),
    ("list-updates", "List available updates"),
    ("list-update-managers", "List available update managers"),
    (
        "set-update-url",
        "(DEPRECATED, use set-update-source instead) Set a custom update url",
    ),
    ("set-update-source", "Set a custom update source"),
    (
        "fetch-updates",
        "Fetch updates in the background and sends a desktop notification, used on system startup",
    ),
];

/// Whether the given arguments request a command-line operation instead of
/// launching the GTK application.
pub fn is_cli_invocation(argv: &[String]) -> bool {
    let Some(argument) = argv.get(1) else {
        return false;
    };

    if argument == "--help" {
        return true;
    }

    argument
        .strip_prefix("--")
        .map(|name| OPTIONS.iter().any(|(option, _)| *option == name))
        .unwrap_or(false)
}

pub fn run(argv: &[String]) -> i32 {
    if argv.len() < 2 || argv[1] == "--help" {
        print_main_help();
        return 0;
    }

    let Some(option) = argv[1].strip_prefix("--") else {
        print_main_help();
        return 1;
    };

    let mut config = Config::load();

    let result = match option {
        "integrate" => cmd_integrate(argv, &mut config),
        "update" => cmd_update(argv, &mut config),
        "remove" => cmd_remove(argv, &mut config),
        "remove-all" => cmd_remove_all(argv, &mut config),
        "list-installed" => cmd_list_installed(argv, &mut config),
        "list-updates" => cmd_list_updates(argv, &mut config),
        "list-update-managers" => cmd_list_update_managers(argv),
        "set-update-source" => cmd_set_update_source(argv, &mut config),
        "set-update-url" => cmd_set_update_url(argv, &mut config),
        "fetch-updates" => cmd_fetch_updates(argv, &mut config),
        _ => {
            print_main_help();
            return 1;
        }
    };

    match result {
        Ok(code) => code,
        Err(error) => {
            println!("{error}");
            1
        }
    }
}

fn print_table(rows: &[Vec<String>]) {
    if rows.is_empty() {
        return;
    }

    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);

    let mut widths = vec![0usize; columns];
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.len());
        }
    }

    for row in rows {
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            line.push_str(&format!("{:<width$}", cell, width = widths[index] + 3));
        }
        println!("{line}");
    }
}

fn print_main_help() {
    let rows: Vec<Vec<String>> = OPTIONS
        .iter()
        .map(|(name, description)| vec![format!("--{name}"), description.to_string()])
        .collect();

    println!("Usage: gearlever [OPTION...]");
    println!("If you are using the AppImage, run it with `./gearlever-*.AppImage [OPTION...]`");
    print_table(&rows);
    println!("\nMore documentation available at https://gearlever.mijorus.it");
}

fn print_help_if_requested(args: &[String], help: &[(&str, &str)], text: &str) -> bool {
    if !args.iter().any(|arg| arg == "--help") {
        return false;
    }

    if !text.is_empty() {
        println!("{text}");
    }

    let rows: Vec<Vec<String>> = help
        .iter()
        .map(|(name, description)| vec![name.to_string(), description.to_string()])
        .collect();
    print_table(&rows);
    println!("\nMore documentation available at https://gearlever.mijorus.it");

    true
}

fn ask(message: &str, options: &[&str]) -> String {
    loop {
        print!("{} ", message.trim());
        io::stdout().flush().ok();

        let mut input = String::new();
        if io::stdin().read_line(&mut input).is_err() {
            return "n".to_string();
        }

        let input = input.trim().to_string();
        if options.contains(&input.as_str()) {
            return input;
        }
    }
}

fn get_file_from_args(args: &[String]) -> Option<PathBuf> {
    for arg in args {
        if arg.starts_with('-') {
            continue;
        }

        let path = PathBuf::from(arg);
        if path.is_file() && appimage::can_install_file(&path) {
            return Some(path);
        }
    }

    None
}

fn get_arg_value(args: &[String], name: &str) -> Option<String> {
    let index = args.iter().position(|arg| arg == name)?;

    if args.len() < index + 2 {
        println!("Error: {name} requires a value");
        return None;
    }

    Some(args[index + 1].clone())
}

fn get_key_pairs(args: &[String]) -> Vec<(String, String)> {
    args.iter()
        .filter_map(|arg| {
            arg.split_once('=')
                .map(|(key, value)| (key.to_string(), value.to_string()))
        })
        .collect()
}

fn find_installed(path: &Path) -> Option<AppElement> {
    let target = path.to_string_lossy().to_string();
    appimage::list_installed()
        .into_iter()
        .find(|element| element.file_path == target)
}

fn cmd_integrate(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[
            (
                "--keep-both",
                "If a name conflict occurs, keeps both files (default behaviour)",
            ),
            (
                "--replace",
                "If a name conflict occurs, replaces the old file with the one that you are currently integrating",
            ),
            (
                "--yes | -y",
                "Skips any interactive question and integrates the file",
            ),
            ("--update-url <url>", "Set a custom URL for updates"),
        ],
        "Usage: --integrate <file_path>",
    ) {
        return Ok(0);
    }

    let Some(path) = get_file_from_args(args) else {
        println!("Error: please specify a valid AppImage file");
        return Ok(1);
    };

    let mut element = match appimage::create_element_from_file(&path) {
        Ok(element) => element,
        Err(error) => {
            println!("{error}");
            return Ok(1);
        }
    };

    if appimage::is_installed(&mut element) {
        println!("This AppImage is already integrated");
        return Ok(0);
    }

    appimage::refresh_data(&mut element)?;

    let manager = managers::check_url_for_app(&element, config)?;
    let already_installed = appimage::list_installed()
        .into_iter()
        .find(|installed| installed.name == element.name);
    let replace_requested = args.iter().any(|arg| arg == "--replace");

    let assume_yes = args.iter().any(|arg| arg == "-y" || arg == "--yes");

    if !assume_yes {
        let info = vec![
            vec!["Name".to_string(), element.name.clone()],
            vec![
                "Version".to_string(),
                element
                    .version
                    .clone()
                    .unwrap_or_else(|| "Not specified".to_string()),
            ],
            vec![
                "Description".to_string(),
                if element.description.is_empty() {
                    "None".to_string()
                } else {
                    element.description.clone()
                },
            ],
            vec![
                "Update Source".to_string(),
                manager
                    .as_ref()
                    .map(|manager| manager.name().to_string())
                    .unwrap_or_else(|| "None".to_string()),
            ],
        ];

        print_table(&info);

        let answer = ask(
            "\nDo you really want to integrate this AppImage? (y/N) ",
            &["y", "Y", "n", "N"],
        );

        if answer.to_lowercase() != "y" {
            return Ok(0);
        }
    }

    if let Some(installed) = already_installed {
        let replace = if assume_yes {
            replace_requested
        } else {
            ask(
                "\nAnother version of this app is already integrated.\nHow do you want to proceed? ((K)eep both/(R)eplace): ",
                &["k", "r", "K", "R"],
            )
            .to_lowercase()
                == "r"
        };

        if replace {
            element.update_logic = UpdateLogic::Replace;
            element.updating_from = Some(Box::new(installed));
        } else {
            element.update_logic = UpdateLogic::Keep;
        }
    }

    appimage::install_file(&mut element, config)?;
    println!("{} was integrated successfully", element.file_path);

    Ok(0)
}

fn cmd_update(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[
            ("--yes | -y", "Skips any interactive question"),
            ("--force", "Forces updates for running applications"),
            ("--all", "Updates all AppImages"),
        ],
        "Usage: --update <file_path>",
    ) {
        return Ok(0);
    }

    let mut assume_yes = args.iter().any(|arg| arg == "-y" || arg == "--yes");
    let update_all = args.iter().any(|arg| arg == "--all");
    let force = args.iter().any(|arg| arg == "--force");

    if !http::check_internet(3) {
        println!("Internet connection not available");
        return Ok(1);
    }

    let mut updates: Vec<AppElement> = Vec::new();

    if update_all {
        let _ = cmd_list_updates(&[], config)?;

        if !assume_yes {
            let answer = ask(
                "\nDo you really want to update all AppImages? (y/N)",
                &["y", "Y", "n", "N"],
            );

            if answer.to_lowercase() != "y" {
                return Ok(0);
            }
        }

        assume_yes = true;

        for element in appimage::list_installed() {
            if let Some(manager) = managers::check_url_for_app(&element, config)? {
                if manager.is_update_available()? == Some(true) {
                    updates.push(element);
                }
            }
        }
    } else {
        let Some(path) = get_file_from_args(args) else {
            println!("Error: please specify a valid AppImage file");
            return Ok(1);
        };

        let Some(element) = find_installed(&path) else {
            println!("Error: AppImage not integrated");
            return Ok(1);
        };

        updates.push(element);
    }

    if updates.is_empty() {
        return Ok(0);
    }

    for mut element in updates {
        if appimage::is_app_running(&element) && !force {
            println!(
                "{} was skipped because the application is running; use --force to skip this check.",
                element.file_path
            );
            continue;
        }

        let Some(manager) = managers::check_url_for_app(&element, config)? else {
            println!("No update method was found for this AppImage");
            return Ok(0);
        };

        if !assume_yes {
            let answer = ask(
                "Do you really want to update this AppImage? (y/N)",
                &["y", "Y", "n", "N"],
            );

            if answer.to_lowercase() != "y" {
                return Ok(0);
            }
        }

        println!("Downloading update from: {}", manager.name());

        appimage::update_from_url(&mut element, &manager, config, &mut |status| {
            print!("\rStatus: {}%", (status * 100.0).round() as i32);
            io::stdout().flush().ok();
        })?;

        println!("\n{} updated successfully", element.file_path);
    }

    Ok(0)
}

fn cmd_remove(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[
            ("Usage: --remove <file_path>", ""),
            (
                "--delete",
                "Deletes the AppImage file from disk, instead of trashing it",
            ),
            ("--yes | -y", "Skips any interactive question"),
        ],
        "",
    ) {
        return Ok(0);
    }

    let Some(path) = get_file_from_args(args) else {
        println!("Error: please specify a valid AppImage file");
        return Ok(1);
    };

    let force = args.iter().any(|arg| arg == "--delete");
    let assume_yes = args.iter().any(|arg| arg == "-y" || arg == "--yes");

    let Some(mut element) = find_installed(&path) else {
        println!("Error: AppImage not integrated");
        return Ok(1);
    };

    if !appimage::is_installed(&mut element) {
        println!("This AppImage is not integrated");
        return Ok(1);
    }

    let mut question = "Do you really want to delete this AppImage?".to_string();
    if force {
        question.push_str(" This action is irreversible");
    }

    let answer = if assume_yes {
        "y".to_string()
    } else {
        ask(&format!("{question} (y/N)"), &["y", "Y", "n", "N"])
    };

    if answer.to_lowercase() == "y" {
        appimage::uninstall(&element, force, true, config);
        println!("{} was removed successfully", element.file_path);
    }

    Ok(0)
}

fn cmd_remove_all(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[
            ("Usage: --remove-all", ""),
            ("--yes | -y", "Skips any interactive question"),
        ],
        "",
    ) {
        return Ok(0);
    }

    let assume_yes = args.iter().any(|arg| arg == "-y" || arg == "--yes");
    let apps = appimage::list_installed();

    let answer = if assume_yes {
        "y".to_string()
    } else {
        ask(
            "Do you really want to delete all AppImages? (y/N)",
            &["y", "Y", "n", "N"],
        )
    };

    if answer.to_lowercase() == "y" {
        for mut element in apps {
            if appimage::is_installed(&mut element) {
                println!("Removing {}", element.file_path);
                appimage::uninstall(&element, true, true, config);
            }
        }
    }

    Ok(0)
}

fn make_app_json(element: &AppElement, manager: Option<&managers::Manager>) -> serde_json::Value {
    let running = appimage::is_app_running(element);
    let desktop_id = element.desktop_file_path.as_ref().and_then(|path| {
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
    });

    json!({
        "name": element.name,
        "path": element.file_path,
        "desktop_id": desktop_id,
        "current_version": element.version,
        "available_version": null,
        "download_size": null,
        "manager": manager.map(|manager| manager.name()),
        "embedded_source": manager.map(|manager| manager.embedded.is_some()).unwrap_or(false),
        "running": running,
    })
}

fn cmd_list_installed(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[(
            "--json",
            "Prints a versioned, machine-readable JSON document",
        )],
        "",
    ) {
        return Ok(0);
    }

    let apps = appimage::list_installed();
    let json_output = args.iter().any(|arg| arg == "--json");
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut json_rows: Vec<serde_json::Value> = Vec::new();

    for element in apps {
        let manager = managers::check_url_for_app(&element, config)?;

        if json_output {
            json_rows.push(make_app_json(&element, manager.as_ref()));
            continue;
        }

        let mut update_manager = match &manager {
            Some(manager) => {
                let mut label = manager.name().to_string();
                if manager.embedded.is_some() {
                    label.push_str("|embedded");
                }
                label
            }
            None => "UpdatesNotAvailable".to_string(),
        };

        update_manager = format!("[{update_manager}]");

        rows.push(vec![
            element.name.clone(),
            format!(
                "[{}]",
                element
                    .version
                    .clone()
                    .unwrap_or_else(|| "Not specified".to_string())
            ),
            update_manager,
            element.file_path.clone(),
        ]);
    }

    if json_output {
        println!("{}", json!({"schema_version": 1, "installed": json_rows}));
    } else {
        print_table(&rows);
    }

    Ok(0)
}

fn cmd_list_updates(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[(
            "--json",
            "Prints a versioned, machine-readable JSON document",
        )],
        "",
    ) {
        return Ok(0);
    }

    let installed = appimage::list_installed();
    let json_output = args.iter().any(|arg| arg == "--json");
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut updates: Vec<serde_json::Value> = Vec::new();

    if !http::check_internet(3) {
        if json_output {
            eprintln!("Internet connection not available");
        } else {
            println!("Internet connection not available");
        }
        return Ok(1);
    }

    for element in installed {
        let Some(manager) = managers::check_url_for_app(&element, config)? else {
            continue;
        };

        match manager.is_update_available() {
            Ok(Some(true)) => {
                if json_output {
                    updates.push(make_app_json(&element, Some(&manager)));
                } else {
                    let mut label = manager.name().to_string();
                    if manager.embedded.is_some() {
                        label.push_str("|embedded");
                    }

                    rows.push(vec![
                        element.name.clone(),
                        format!("[Update available, {label}]"),
                        element.file_path.clone(),
                    ]);
                }
            }
            Ok(_) => {}
            Err(error) => eprintln!("{error}"),
        }
    }

    if json_output {
        println!("{}", json!({"schema_version": 1, "updates": updates}));
        return Ok(0);
    }

    if rows.is_empty() {
        println!("No updates available");
        return Ok(0);
    }

    print_table(&rows);

    Ok(0)
}

fn cmd_list_update_managers(args: &[String]) -> Result<i32> {
    if print_help_if_requested(args, &[], "") {
        return Ok(0);
    }

    let rows: Vec<Vec<String>> = managers::models()
        .iter()
        .map(|model| vec![model.label.to_string(), model.name.to_string()])
        .collect();

    print_table(&rows);

    Ok(0)
}

fn template_keys(def: &ManagerDef) -> Vec<(&'static str, bool)> {
    managers::template(def)
}

fn cmd_set_update_source(args: &[String], config: &mut Config) -> Result<i32> {
    let manager_names = managers::models()
        .iter()
        .map(|model| model.name)
        .collect::<Vec<_>>()
        .join(", ");

    let Some(manager_name) = get_arg_value(args, "--manager") else {
        if print_help_if_requested(
            args,
            &[
                (
                    "--manager <manager>",
                    "Specify an update manager between the available ones",
                ),
                ("--unset", "Unset a custom config for an app"),
            ],
            "Usage: --set-update-source <file_path> --manager <manager> [...OPTIONS]",
        ) {
            return Ok(0);
        }

        println!("Error: \"None\" is not a valid update manager ({manager_names})");
        return Ok(1);
    };

    let Some(def) = managers::model_by_name(&manager_name) else {
        println!("Error: \"{manager_name}\" is not a valid update manager ({manager_names})");
        return Ok(1);
    };

    let keys = template_keys(def);

    let help_rows: Vec<(&str, &str)> = vec![("--manager <manager>", "Selected update manager")];

    if print_help_if_requested(
        args,
        &help_rows,
        "Usage: --set-update-source <file_path> --manager <manager> [...OPTIONS]",
    ) {
        return Ok(0);
    }

    let Some(path) = get_file_from_args(args) else {
        println!("Error: please specify a valid AppImage file");
        return Ok(1);
    };

    let element = appimage::create_element_from_file(&path)?;
    let mut options = get_key_pairs(args);

    if args.iter().any(|arg| arg == "--unset") {
        config::delete_update_config(config, &element.file_path)?;
        return Ok(0);
    }

    let keys_match = keys
        .iter()
        .all(|(key, _)| options.iter().any(|(option, _)| option == key))
        && options.len() == keys.len();

    if !keys_match {
        println!(
            "Missing or invalid update configuration, required keys: {}",
            keys.iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Ok(1);
    }

    for (key, is_boolean) in &keys {
        let Some(value) = options
            .iter_mut()
            .find(|(option, _)| option == key)
            .map(|(_, value)| value)
        else {
            continue;
        };

        if *is_boolean {
            let normalized = value.to_lowercase();
            if !matches!(normalized.as_str(), "0" | "1" | "false" | "true") {
                println!("{key} is not a boolean value, allowed values: 0/1/false/true");
                return Ok(1);
            }

            *value = if matches!(normalized.as_str(), "1" | "true") {
                "True".to_string()
            } else {
                "False".to_string()
            };
        }
    }

    let manager = managers::Manager {
        def,
        embedded: None,
        element: Some(element.clone()),
        config: options.clone(),
        cancel: Default::default(),
    };

    if let Err(error) = manager.validate() {
        println!("{error}");
        return Ok(1);
    }

    config::delete_update_config(config, &element.file_path)?;
    config::set_update_config(config, &element.file_path, manager_name.as_str(), &options)?;

    Ok(0)
}

fn cmd_set_update_url(args: &[String], config: &mut Config) -> Result<i32> {
    if print_help_if_requested(
        args,
        &[("--update-url <url>", "Set a custom URL for updates")],
        "Usage: --set-update-url <file_path> <url>",
    ) {
        return Ok(0);
    }

    println!("Note: --set-update-url is deprecated, use --set-update-source instead");

    let Some(path) = get_file_from_args(args) else {
        println!("Error: please specify a valid AppImage file");
        return Ok(1);
    };

    let Some(url) = args
        .iter()
        .find(|arg| arg.starts_with("http://") || arg.starts_with("https://"))
    else {
        println!("Error: please specify a valid update URL");
        return Ok(1);
    };

    let element = appimage::create_element_from_file(&path)?;
    let manager = managers::Manager {
        def: managers::model_by_name("StaticFileUpdater").expect("static manager exists"),
        embedded: None,
        element: None,
        config: vec![("url".to_string(), url.clone())],
        cancel: Default::default(),
    };
    manager.validate()?;

    config::delete_update_config(config, &element.file_path)?;
    config::set_update_config(
        config,
        &element.file_path,
        manager.name(),
        &[("url".to_string(), url.clone())],
    )?;

    Ok(0)
}

fn cmd_fetch_updates(_args: &[String], config: &mut Config) -> Result<i32> {
    if !http::check_internet(3) {
        return Ok(0);
    }

    let mut names = Vec::new();

    for element in appimage::list_installed() {
        let Some(manager) = managers::check_url_for_app(&element, config)? else {
            continue;
        };

        if manager.is_update_available()? == Some(true) {
            names.push(element.name.clone());
        }
    }

    if !names.is_empty() {
        let body = if names.len() == 1 {
            "1 update available".to_string()
        } else {
            format!("{} updates available", names.len())
        };

        let output = Command::new("notify-send")
            .arg(body)
            .arg(format!("--action=0={}", "Open Gear Lever"))
            .arg("--expire-time=600000")
            .output();

        if output
            .map(|output| String::from_utf8_lossy(&output.stdout).trim() == "0")
            .unwrap_or(false)
        {
            let executable = std::env::var("APPIMAGE").unwrap_or_else(|_| "gearlever".to_string());
            let _ = Command::new(executable).spawn();
        }

        println!("{}", names.join("\n"));
    }

    Ok(0)
}
