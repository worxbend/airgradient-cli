//! CLI flag validation, subcommand/mode conflicts, `themes` listing, non-TTY
//! TUI rejection, and crate-root library re-export checks.

use predicates::prelude::*;
use tempfile::tempdir;

use crate::helpers::{cli, path_str};

#[test]
fn refresh_without_tui_is_rejected_for_one_shot_fetch() {
    cli()
        .args(["--url", "192.168.1.201", "--refresh", "30", "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--refresh` is only supported with `--tui`",
        ));
}

#[test]
fn refresh_without_tui_is_rejected_for_config_commands() {
    cli()
        .args(["--refresh", "30", "config", "path"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--refresh` is only supported with `--tui`",
        ));
}

#[test]
fn top_level_json_is_rejected_for_config_commands() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "--json",
            "config",
            "show",
        ])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--json` only applies to one-shot fetch output",
        ));
}

#[test]
fn waybar_is_rejected_with_json_tui_config_and_themes() {
    for args in [
        vec!["--waybar", "--json"],
        vec!["--json", "fetch", "--waybar"],
        vec!["fetch", "--json", "--waybar"],
    ] {
        cli()
            .args(args)
            .assert()
            .failure()
            .stdout("")
            .stderr(predicate::str::contains(
                "`--waybar` cannot be combined with `--json`",
            ));
    }

    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    cli()
        .args([
            "--config",
            path_str(&config_path),
            "--waybar",
            "config",
            "show",
        ])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` only applies to one-shot fetch output",
        ));

    cli()
        .args(["--waybar", "themes"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("themes"));

    cli()
        .args(["--tui", "--waybar"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--tui` does not support it"));
}

#[test]
fn waybar_format_rejects_a_template_without_waybar_or_an_unknown_placeholder() {
    cli()
        .args(["--waybar-format", "{aqi}"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar-format` only applies with `--waybar`",
        ));

    cli()
        .args(["--waybar", "--waybar-format", "{nope}"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "unknown waybar placeholder `{nope}`",
        ));
}

#[test]
fn waybar_mode_conflict_is_reported_before_invalid_waybar_format() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "--waybar",
            "--waybar-format",
            "{nope}",
            "config",
            "show",
        ])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` only applies to one-shot fetch output",
        ));

    cli()
        .args(["--tui", "--waybar", "--waybar-format", "{nope}"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--tui` does not support it"));
}

#[test]
fn tui_requires_interactive_terminal() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("missing.json");
    let assert = cli()
        .args([
            "--config",
            path_str(&config_path),
            "--tui",
            "--refresh",
            "30",
        ])
        .assert()
        .failure();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let stderr = String::from_utf8(assert.get_output().stderr.clone()).expect("stderr is utf8");
    let combined_output = format!("{stdout}{stderr}");

    assert!(stderr.contains("TUI requires an interactive terminal"));
    assert!(!combined_output.contains("TUI is not implemented yet."));
}

#[test]
fn themes_command_lists_all_built_in_themes() {
    cli()
        .args(["themes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("default"))
        .stdout(predicate::str::contains("nord"))
        .stdout(predicate::str::contains("dracula"))
        .stdout(predicate::str::contains("Mono (TTY-safe)"));
}

#[test]
fn themes_command_rejects_json_flag() {
    cli()
        .args(["--json", "themes"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("themes"));
}

#[test]
fn tui_with_a_subcommand_is_rejected_rather_than_ignored() {
    cli()
        .args(["--tui", "config", "path"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--tui` starts the dashboard and cannot be combined with a subcommand",
        ));
}

#[test]
fn tui_with_json_is_rejected_rather_than_ignored() {
    cli()
        .args(["--tui", "--json"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--tui` does not support it"));

    cli()
        .args(["--tui", "--json", "--waybar"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` cannot be combined with `--json`",
        ));
}

#[test]
fn unsupported_url_and_config_flags_are_rejected_for_config_and_themes() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args(["--url", "192.168.1.201", "config", "show"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--url`"));

    cli()
        .args(["--url", "192.168.1.201", "themes"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--url`"));

    cli()
        .args(["--config", path_str(&config_path), "themes"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("`--config`"));

    // `--no-color` remains accepted on non-fetch subcommands.
    cli()
        .args([
            "--no-color",
            "--config",
            path_str(&config_path),
            "config",
            "path",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(path_str(&config_path)));
    cli()
        .args(["--no-color", "themes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("default"));
}

#[test]
fn non_network_commands_ignore_invalid_fetch_timeout_env() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "not-a-number")
        .args(["themes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("default"));

    cli()
        .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "not-a-number")
        .args(["--config", path_str(&config_path), "config", "path"])
        .assert()
        .success()
        .stdout(predicate::str::contains(path_str(&config_path)));

    cli()
        .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "not-a-number")
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"theme\": \"default\""));
}

#[test]
fn theme_without_tui_is_rejected_for_non_tui_commands() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    for args in [
        vec!["--theme", "nord"],
        vec!["--theme", "nord", "fetch"],
        vec![
            "--config",
            path_str(&config_path),
            "--theme",
            "nord",
            "config",
            "path",
        ],
        vec!["--theme", "nord", "themes"],
    ] {
        cli()
            .args(&args)
            .assert()
            .failure()
            .stdout("")
            .stderr(predicate::str::contains(
                "`--theme` is only supported with `--tui`",
            ));
    }
}

#[test]
fn subcommands_accept_global_verbose_and_crate_root_reexports_work() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args(["--config", path_str(&config_path), "config", "show", "-v"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"theme\": \"default\""));

    let url: Result<airgradient_cli::DeviceUrl, airgradient_cli::DeviceUrlError> =
        airgradient_cli::DeviceUrl::parse("192.168.1.201");
    assert_eq!(url.expect("valid url").as_str(), "http://192.168.1.201/");
    let _interval = airgradient_cli::RefreshInterval::from_secs(30).expect("valid interval");
    let _client: Result<airgradient_cli::DeviceClient, airgradient_cli::DeviceError> =
        airgradient_cli::FetchSettings::default().build_client();
    let _snapshot = airgradient_cli::SensorSnapshot::default();
}
