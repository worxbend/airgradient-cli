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
