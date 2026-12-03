use std::process::Command;

fn gearlever() -> Command {
    Command::new(env!("CARGO_BIN_EXE_gearlever"))
}

#[test]
fn help_lists_cli_options() {
    let output = gearlever()
        .arg("--help")
        .output()
        .expect("run gearlever --help");

    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    for option in [
        "--integrate",
        "--update",
        "--remove",
        "--list-installed",
        "--list-updates",
        "--fetch-updates",
    ] {
        assert!(stdout.contains(option), "missing {option} in help output");
    }
}

#[test]
fn lists_update_managers() {
    let output = gearlever()
        .args(["--list-update-managers"])
        .output()
        .expect("run gearlever --list-update-managers");

    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    for manager in [
        "StaticFileUpdater",
        "GithubUpdater",
        "GitlabUpdater",
        "CodebergUpdater",
        "FTPUpdater",
        "ForgejoUpdater",
    ] {
        assert!(stdout.contains(manager), "missing {manager} in output");
    }
}

#[test]
fn json_output_is_machine_readable() {
    let output = gearlever()
        .args(["--list-installed", "--json"])
        .output()
        .expect("run gearlever --list-installed --json");

    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("valid JSON from --json");

    assert_eq!(
        value.get("schema_version").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert!(value
        .get("installed")
        .map(|v| v.is_array())
        .unwrap_or(false));
}
