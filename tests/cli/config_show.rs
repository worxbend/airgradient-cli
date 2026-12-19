//! `config show` integration tests covering normalization, lossy repair
//! warnings, read-only preservation, and stderr escape-sequence sanitization.

use std::fs;

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;

use crate::helpers::{cli, path_str};

#[test]
fn config_show_prints_normalized_server_url_without_rewriting_file() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let original = serde_json::json!({
        "server_url": "http://192.168.1.201/foo?debug=true#now",
        "refresh_interval_secs": 30,
        "notifications_enabled": true,
        "start_minimized": false
    })
    .to_string();
    fs::write(&config_path, &original).expect("config should be written");

    cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stdout(predicate::str::contains("http://192.168.1.201/"));

    let contents = fs::read_to_string(config_path).expect("config should remain readable");
    assert_eq!(contents, original);
}

#[test]
fn config_show_prints_unsupported_scheme_with_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let original = serde_json::json!({
        "server_url": "ftp://192.168.1.201",
        "refresh_interval_secs": 30,
        "notifications_enabled": true,
        "start_minimized": false
    })
    .to_string();
    fs::write(&config_path, &original).expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("warning:").and(predicate::str::contains(
                "unsupported device URL scheme `ftp`",
            )),
        );

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["server_url"], "ftp://192.168.1.201");

    let contents = fs::read_to_string(config_path).expect("config should remain readable");
    assert_eq!(contents, original);
}

#[test]
fn config_show_prints_malformed_url_with_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let original = serde_json::json!({
        "server_url": "http://[::1",
        "refresh_interval_secs": 30,
        "notifications_enabled": true,
        "start_minimized": false
    })
    .to_string();
    fs::write(&config_path, &original).expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("warning:")
                .and(predicate::str::contains("invalid device URL `http://[::1`")),
        );

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["server_url"], "http://[::1");

    let contents = fs::read_to_string(config_path).expect("config should remain readable");
    assert_eq!(contents, original);
}

#[test]
fn config_show_prints_empty_server_url_without_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "server_url": "",
            "refresh_interval_secs": 30,
            "notifications_enabled": false,
            "start_minimized": true
        })
        .to_string(),
    )
    .expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr("");

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["server_url"], "");
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
}

#[test]
fn config_show_prints_missing_server_url_without_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "refresh_interval_secs": 45,
            "notifications_enabled": false,
            "start_minimized": true
        })
        .to_string(),
    )
    .expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr("");

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["server_url"], Value::Null);
    assert_eq!(json["refresh_interval_secs"], 45);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
}

#[test]
fn config_show_defaults_out_of_range_refresh_interval_with_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "server_url": "http://192.168.1.201/",
            "refresh_interval_secs": 1,
            "notifications_enabled": false,
            "start_minimized": true,
            "future_desktop_field": "preserved"
        })
        .to_string(),
    )
    .expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("warning:")
                .and(predicate::str::contains("refresh_interval_secs"))
                .and(predicate::str::contains("using 30")),
        );

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["refresh_interval_secs"], 30);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);

    let contents = fs::read_to_string(config_path).expect("config should remain readable");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["refresh_interval_secs"], 1);
    assert_eq!(json["future_desktop_field"], "preserved");
}

#[test]
fn config_show_defaults_wrong_known_field_types_with_warnings() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "server_url": 42,
            "refresh_interval_secs": "fast",
            "notifications_enabled": "yes",
            "start_minimized": null
        })
        .to_string(),
    )
    .expect("config should be written");

    let assert = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("server_url")
                .and(predicate::str::contains("refresh_interval_secs"))
                .and(predicate::str::contains("notifications_enabled"))
                .and(predicate::str::contains("start_minimized")),
        );

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");
    assert_eq!(json["server_url"], Value::Null);
    assert_eq!(json["refresh_interval_secs"], 30);
    assert_eq!(json["notifications_enabled"], true);
    assert_eq!(json["start_minimized"], false);
}

#[test]
fn config_show_rejects_non_object_top_level_json() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(&config_path, "[]").expect("config should be written");

    cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("error:")
                .and(predicate::str::contains("must be a JSON object")),
        );
}

#[test]
fn config_show_includes_theme_field() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"theme\": \"default\""));
}

#[test]
fn config_show_sanitizes_escape_sequences_on_stderr_without_changing_json_stdout() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let raw_url = "ftp://\x1b]52;c;SGVsbG8=\x07\x1b[31mbad-host";
    fs::write(
        &config_path,
        serde_json::json!({ "server_url": raw_url }).to_string(),
    )
    .expect("config should write");

    let output = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success();

    let stderr = String::from_utf8(output.get_output().stderr.clone()).expect("stderr utf8");
    let stdout = String::from_utf8(output.get_output().stdout.clone()).expect("stdout utf8");

    assert!(stderr.contains("warning:"), "{stderr}");
    assert!(
        !stderr.contains('\x1b') && !stderr.contains('\x07') && !stderr.contains("SGVsbG8="),
        "stderr leaked escape sequence: {stderr:?}"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("stdout must remain valid JSON");
    assert_eq!(parsed["server_url"], raw_url);
}

#[test]
fn config_commands_redact_server_url_credentials_on_stdout_without_rewriting_stored_url() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let raw_url = "http://admin:hunter2@192.168.1.201";
    let original = serde_json::json!({
        "server_url": raw_url,
        "refresh_interval_secs": 30,
        "theme": "default"
    })
    .to_string();
    fs::write(&config_path, &original).expect("config should write");

    for args in [
        vec!["--config", path_str(&config_path), "config", "show"],
        vec![
            "--config",
            path_str(&config_path),
            "config",
            "set-refresh",
            "45",
        ],
        vec![
            "--config",
            path_str(&config_path),
            "config",
            "set-theme",
            "nord",
        ],
    ] {
        let output = cli().args(&args).assert().success();
        let stdout = String::from_utf8(output.get_output().stdout.clone()).expect("stdout utf8");
        let stderr = String::from_utf8(output.get_output().stderr.clone()).expect("stderr utf8");

        assert!(
            !stdout.contains("hunter2") && !stderr.contains("hunter2"),
            "args={args:?} leaked password: stdout={stdout:?} stderr={stderr:?}"
        );
        let parsed: Value = serde_json::from_str(&stdout).expect("stdout must be valid JSON");
        assert_eq!(parsed["server_url"], "http://***@192.168.1.201");
    }

    // `config show` and non-URL mutations must not overwrite the stored URL.
    let on_disk: Value = serde_json::from_str(
        &fs::read_to_string(&config_path).expect("config should remain readable"),
    )
    .expect("on-disk config should be JSON");
    assert_eq!(on_disk["server_url"], raw_url);
    assert_eq!(on_disk["refresh_interval_secs"], 45);
    assert_eq!(on_disk["theme"], "nord");
}

#[test]
fn config_show_escapes_del_and_c1_terminal_controls_losslessly_on_stdout() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let raw_url = "ftp://\u{009d}52;c;SGVsbG8=\u{009c}\u{009b}31m\u{007f}bad-host";
    fs::write(
        &config_path,
        serde_json::json!({ "server_url": raw_url }).to_string(),
    )
    .expect("config should write");

    let output = cli()
        .args(["--config", path_str(&config_path), "config", "show"])
        .assert()
        .success();

    let stdout = String::from_utf8(output.get_output().stdout.clone()).expect("stdout utf8");
    let stderr = String::from_utf8(output.get_output().stderr.clone()).expect("stderr utf8");

    assert!(
        !stdout
            .chars()
            .any(|ch| matches!(ch, '\u{007f}'..='\u{009f}')),
        "stdout leaked raw DEL/C1 control bytes: {stdout:?}"
    );
    assert!(stdout.contains("\\u009d"), "{stdout}");
    assert!(stdout.contains("\\u009b"), "{stdout}");
    assert!(stdout.contains("\\u007f"), "{stdout}");

    assert!(
        !stderr.chars().any(char::is_control) || stderr.trim_end().chars().all(|c| !c.is_control()),
        "stderr leaked control chars: {stderr:?}"
    );
    assert!(
        !stderr.contains("SGVsbG8="),
        "stderr leaked OSC 52 payload: {stderr:?}"
    );

    let parsed: Value = serde_json::from_str(&stdout).expect("stdout must remain valid JSON");
    assert_eq!(parsed["server_url"], raw_url);
}
