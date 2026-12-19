//! In-process orchestration tests for local `themes` and `config` CLI commands
//! routed through [`super::super::context::CliIo`].

use std::fs;

use serde_json::Value;
use tempfile::tempdir;

use crate::tui;

use super::super::{
    ConfigCommand,
    commands::{run_config_command, run_themes},
    context::CliIo,
};

fn run_with_captured_io(
    action: impl FnOnce(&mut CliIo<'_>) -> Result<(), super::super::CliError>,
) -> (Result<(), super::super::CliError>, String, String) {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let outcome = {
        let mut io = CliIo::new(&mut stdout, &mut stderr, false);
        action(&mut io)
    };
    (
        outcome,
        String::from_utf8(stdout).expect("stdout UTF-8"),
        String::from_utf8(stderr).expect("stderr UTF-8"),
    )
}

#[test]
fn run_themes_lists_every_builtin_theme_id_and_label() {
    let (outcome, stdout, stderr) = run_with_captured_io(run_themes);
    outcome.expect("themes should succeed");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr:?}");
    for theme in tui::theme::ALL {
        assert!(
            stdout.contains(theme.id),
            "missing id {}:\n{stdout}",
            theme.id
        );
        assert!(
            stdout.contains(theme.label),
            "missing label {}:\n{stdout}",
            theme.label
        );
    }
}

#[test]
fn run_config_path_prints_resolved_path_without_reading_file() {
    let dir = tempdir().expect("tempdir");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("write corrupt config");

    let (outcome, stdout, stderr) = run_with_captured_io(|io| {
        run_config_command(ConfigCommand::Path, Some(&corrupt_config), io)
    });
    outcome.expect("config path must not parse config.json");
    assert_eq!(stdout.trim_end(), corrupt_config.display().to_string());
    assert!(stderr.is_empty(), "unexpected stderr: {stderr:?}");
}

#[test]
fn run_config_show_redacts_credentials_and_emits_sanitized_warnings_to_stderr() {
    let dir = tempdir().expect("tempdir");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        r#"{
            "server_url": "http://user:secret@192.168.1.201/",
            "refresh_interval_secs": 1,
            "theme": "tokyo-night"
        }"#,
    )
    .expect("write drifted config");

    let (outcome, stdout, stderr) =
        run_with_captured_io(|io| run_config_command(ConfigCommand::Show, Some(&config_path), io));
    outcome.expect("config show should succeed");

    assert!(
        stderr.contains("warning:"),
        "expected warning on stderr: {stderr:?}"
    );
    assert!(
        !stderr.contains('\x1b'),
        "stderr warning leaked ESC: {stderr:?}"
    );

    let json: Value = serde_json::from_str(&stdout).expect("stdout must be valid JSON");
    assert!(
        !stdout.contains("secret"),
        "stdout must redact embedded credentials: {stdout}"
    );
    assert_eq!(json["theme"], "tokyo-night");
}

#[test]
fn run_config_mutations_persist_and_print_updated_json() {
    let dir = tempdir().expect("tempdir");
    let config_path = dir.path().join("config.json");
    fs::write(&config_path, r#"{"desktop_only_key": "keep-me"}"#).expect("seed config");

    let (outcome, stdout, stderr) = run_with_captured_io(|io| {
        run_config_command(
            ConfigCommand::SetUrl {
                url: "192.168.1.201".to_owned(),
            },
            Some(&config_path),
            io,
        )
    });
    outcome.expect("set-url should succeed");
    assert!(stderr.is_empty(), "{stderr:?}");
    let json: Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(json["server_url"], "http://192.168.1.201/");

    let (outcome, stdout, _) = run_with_captured_io(|io| {
        run_config_command(
            ConfigCommand::SetRefresh { seconds: 45 },
            Some(&config_path),
            io,
        )
    });
    outcome.expect("set-refresh should succeed");
    let json: Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(json["refresh_interval_secs"], 45);

    let (outcome, stdout, _) = run_with_captured_io(|io| {
        run_config_command(
            ConfigCommand::SetTheme {
                id: "nord".to_owned(),
            },
            Some(&config_path),
            io,
        )
    });
    outcome.expect("set-theme should succeed");
    let json: Value = serde_json::from_str(&stdout).expect("valid JSON");
    assert_eq!(json["theme"], "nord");

    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(&config_path).expect("read config"))
            .expect("persisted JSON");
    assert_eq!(persisted["desktop_only_key"], "keep-me");
    assert_eq!(persisted["server_url"], "http://192.168.1.201/");
    assert_eq!(persisted["refresh_interval_secs"], 45);
    assert_eq!(persisted["theme"], "nord");
}
