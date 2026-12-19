//! `config path` and `config set-*` integration tests verifying desktop-shared
//! JSON merge preservation and malformed-field repair.

use std::fs;

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;

use crate::helpers::{cli, path_str};

#[test]
fn config_path_respects_explicit_alternate_path() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("custom.json");

    cli()
        .args(["--config", path_str(&config_path), "config", "path"])
        .assert()
        .success()
        .stdout(predicate::str::contains(path_str(&config_path)));
}

#[test]
fn config_path_respects_xdg_config_home() {
    let dir = tempdir().expect("tempdir should be created");
    let expected = dir.path().join("airgradient-desktop").join("config.json");

    cli()
        .env("XDG_CONFIG_HOME", dir.path())
        .env_remove("HOME")
        .args(["config", "path"])
        .assert()
        .success()
        .stdout(predicate::str::contains(path_str(&expected)));
}

#[test]
fn config_set_url_writes_desktop_compatible_json() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-url",
            "192.168.1.201/sensors?debug=true#now",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be written");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");

    assert_eq!(json["server_url"], "http://192.168.1.201/");
    assert_eq!(json["refresh_interval_secs"], 30);
    assert_eq!(json["notifications_enabled"], true);
    assert_eq!(json["start_minimized"], false);
}

#[test]
fn config_set_refresh_preserves_unknown_top_level_fields() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let original = serde_json::json!({
        "server_url": "http://192.168.1.201/",
        "refresh_interval_secs": 30,
        "notifications_enabled": false,
        "start_minimized": true,
        "future_desktop_field": "preserve someday"
    });
    fs::write(&config_path, original.to_string()).expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-refresh",
            "45",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");

    assert_eq!(json["server_url"], "http://192.168.1.201/");
    assert_eq!(json["refresh_interval_secs"], 45);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
    assert_eq!(json["future_desktop_field"], "preserve someday");
}

#[test]
fn config_set_url_preserves_unknown_top_level_fields() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    let original = serde_json::json!({
        "server_url": "http://192.168.1.201/",
        "refresh_interval_secs": 30,
        "notifications_enabled": false,
        "start_minimized": true,
        "future_desktop_field": {
            "nested": true
        }
    });
    fs::write(&config_path, original.to_string()).expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-url",
            "https://airgradient.local/sensors?debug=true#now",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");

    assert_eq!(json["server_url"], "https://airgradient.local/");
    assert_eq!(json["refresh_interval_secs"], 30);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
    assert_eq!(json["future_desktop_field"]["nested"], true);
}

#[test]
fn config_set_url_repairs_malformed_server_url() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "server_url": "http://[::1",
            "refresh_interval_secs": 45,
            "notifications_enabled": false,
            "start_minimized": true,
            "future_desktop_field": "preserved"
        })
        .to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-url",
            "airgradient.local/status",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["server_url"], "http://airgradient.local/");
    assert_eq!(json["refresh_interval_secs"], 45);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
    assert_eq!(json["future_desktop_field"], "preserved");
}

#[test]
fn config_set_url_repairs_malformed_refresh_interval_and_preserves_unknown_fields() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({
            "server_url": "http://192.168.1.201/",
            "refresh_interval_secs": "fast",
            "notifications_enabled": false,
            "start_minimized": true,
            "future_desktop_field": {
                "nested": true
            }
        })
        .to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-url",
            "https://airgradient.local/sensors?debug=true#now",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["server_url"], "https://airgradient.local/");
    assert_eq!(json["refresh_interval_secs"], 30);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
    assert_eq!(json["future_desktop_field"]["nested"], true);
}

#[test]
fn config_set_reports_the_other_fields_it_had_to_repair() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({ "refresh_interval_secs": 99999 }).to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-theme",
            "nord",
        ])
        .assert()
        .success()
        .stderr(predicate::str::contains("refresh_interval_secs"));

    let contents = fs::read_to_string(&config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["theme"], "nord");
    assert_eq!(json["refresh_interval_secs"], 30);
}

#[test]
fn config_set_says_nothing_extra_about_a_well_formed_file() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({ "refresh_interval_secs": 60 }).to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-theme",
            "nord",
        ])
        .assert()
        .success()
        .stderr("");
}

#[test]
fn config_set_theme_writes_desktop_compatible_json() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-theme",
            "nord",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be written");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["theme"], "nord");
}

#[test]
fn config_set_theme_accepts_unknown_id_without_validation() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-theme",
            "not-a-real-theme",
        ])
        .assert()
        .success();

    let contents = fs::read_to_string(config_path).expect("config should be written");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["theme"], "not-a-real-theme");
}

#[test]
fn config_set_refresh_repairs_malformed_refresh_without_false_default_warning() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({ "refresh_interval_secs": 99999 }).to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-refresh",
            "45",
        ])
        .assert()
        .success()
        .stderr("");

    let contents = fs::read_to_string(&config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["refresh_interval_secs"], 45);
}

#[test]
fn config_set_refresh_warns_only_about_other_repaired_fields() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("config.json");
    fs::write(
        &config_path,
        serde_json::json!({ "refresh_interval_secs": 99999, "theme": 42 }).to_string(),
    )
    .expect("config should be written");

    cli()
        .args([
            "--config",
            path_str(&config_path),
            "config",
            "set-refresh",
            "45",
        ])
        .assert()
        .success()
        .stderr(
            predicate::str::contains("theme")
                .and(predicate::str::contains("refresh_interval_secs").not()),
        );

    let contents = fs::read_to_string(&config_path).expect("config should be rewritten");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["refresh_interval_secs"], 45);
    assert_eq!(json["theme"], "default");
}

#[test]
fn config_set_theme_supports_bare_relative_config_filename() {
    let dir = tempdir().expect("tempdir should be created");

    cli()
        .current_dir(dir.path())
        .args(["--config", "config.json", "config", "set-theme", "nord"])
        .assert()
        .success()
        .stderr("");

    let contents = fs::read_to_string(dir.path().join("config.json")).expect("config written");
    let json: Value = serde_json::from_str(&contents).expect("config should be JSON");
    assert_eq!(json["theme"], "nord");
}
