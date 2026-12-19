use std::{fs, path::Path, time::Duration};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

/// The binary under test, with reading-history recording switched off.
///
/// Without this every test that completes a fetch would append to the real
/// `~/.local/share/airgradient-cli/history.jsonl`, mixing fixture values into
/// the developer's own readings and evicting them through the 2000-line cap.
/// Tests that are *about* the history opt back in and point `XDG_DATA_HOME` at
/// a temp dir, so recording is always written somewhere the test owns.
fn cli() -> Command {
    let mut command = Command::cargo_bin("airgradient-cli").expect("binary should build");
    command.env("AIRGRADIENT_CLI_NO_HISTORY", "1");
    command
}

/// The binary under test with history recording enabled, writing into `data_home`.
fn cli_recording_history(data_home: &Path) -> Command {
    let mut command = Command::cargo_bin("airgradient-cli").expect("binary should build");
    command.env_remove("AIRGRADIENT_CLI_NO_HISTORY");
    command.env("XDG_DATA_HOME", data_home);
    command
}

#[test]
fn fetch_requests_current_measures_endpoint() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .expect(1)
            .mount(&server)
            .await;
        server
    });

    cli()
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success()
        .stdout(predicate::str::contains("AQI"));

    runtime.block_on(async {
        server.verify().await;
    });
}

#[test]
fn captured_text_output_disables_color_by_default() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    });

    let assert = cli().args(["--url", &server.uri()]).assert().success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");

    assert!(stdout.contains("AQI"));
    assert!(stdout.contains("PM2.5"));
    assert!(!stdout.contains("\u{1b}["));
}

#[test]
fn fetch_json_emits_normalized_json() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4,
                "rhumCompensated": 48.1
            })))
            .mount(&server)
            .await;
        server
    });

    let assert = cli()
        .args(["--url", &server.uri(), "fetch", "--json"])
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");
    let json: Value = serde_json::from_str(&stdout).expect("stdout should be JSON");

    assert_eq!(json["device_url"], format!("{}/", server.uri()));
    assert_eq!(json["snapshot"]["co2"], 612.0);
    assert_eq!(json["snapshot"]["pm25"], 7.4);
    assert_eq!(json["snapshot"]["pm1"], Value::Null);
    assert_eq!(json["metrics"][0]["key"], "aqi");
}

#[test]
fn fetch_waybar_emits_one_compact_json_object() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    });

    let uri = server.uri();
    for args in [
        vec!["--url", uri.as_str(), "fetch", "--waybar"],
        vec!["--url", uri.as_str(), "--waybar"],
    ] {
        let report = cli().args(args).assert().success().stderr("");
        let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout is utf8");
        assert_eq!(
            stdout.trim_end().lines().count(),
            1,
            "waybar stdout should be one JSON line, got {stdout}"
        );
        assert!(!stdout.contains("error:"), "{stdout}");

        let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
        let text = json["text"].as_str().expect("text");
        assert!(text.contains("CO2 612 ppm"), "{text}");
        assert!(text.contains("PM2.5 7.4 ug/m3"), "{text}");
        assert!(text.contains("PM1.0 -- ug/m3"), "{text}");
        assert!(!text.contains("PM1.0 0"), "{text}");
        assert!(text.contains(" · "), "{text}");
        assert_eq!(json["class"], "good");
        assert!(json["percentage"].is_number());
        assert!(
            json["tooltip"]
                .as_str()
                .expect("tooltip")
                .starts_with(&format!("{uri}/")),
            "tooltip should lead with the device URL"
        );
    }
}

#[test]
fn missing_configured_url_exits_non_zero_with_setup_guidance() {
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("missing.json");

    cli()
        .args(["--config", path_str(&config_path), "fetch"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("config set-url").and(predicate::str::contains("--url")));
}

#[test]
fn invalid_url_error_is_concise_by_default_and_verbose_shows_source_chain() {
    cli()
        .args(["--url", "http://[::1", "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("error: invalid device URL")
                .and(predicate::str::contains("\u{1b}[").not())
                .and(predicate::str::contains("caused by:").not()),
        );

    cli()
        .args(["-v", "--url", "http://[::1", "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("error: invalid device URL")
                .and(predicate::str::contains("caused by:"))
                .and(predicate::str::contains("\u{1b}[").not()),
        );
}

#[test]
fn unsupported_scheme_error_is_concise() {
    cli()
        .args(["--url", "ftp://192.168.1.201", "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("unsupported device URL scheme `ftp`")
                .and(predicate::str::contains("\u{1b}[").not()),
        );
}

#[test]
fn non_success_http_status_exits_non_zero() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        server
    });

    cli()
        .args(["--url", &server.uri(), "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("non-success status 503")
                .and(predicate::str::contains("\u{1b}[").not()),
        );
}

#[test]
fn invalid_json_response_exits_non_zero() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&server)
            .await;
        server
    });

    cli()
        .args(["--url", &server.uri(), "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("failed to parse AirGradient measurements JSON")
                .and(predicate::str::contains("\u{1b}[").not()),
        );
}

#[test]
fn timeout_error_exits_non_zero_without_slowing_suite() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(100))
                    .set_body_json(serde_json::json!({ "pm02": 7.4 })),
            )
            .mount(&server)
            .await;
        server
    });

    cli()
        .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "10")
        .args(["--url", &server.uri(), "fetch"])
        .assert()
        .failure()
        .stdout("")
        .stderr(
            predicate::str::contains("failed to request AirGradient measurements")
                .and(predicate::str::contains("\u{1b}[").not()),
        );
}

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
    cli()
        .args(["--waybar", "--json"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` cannot be combined with `--json`",
        ));

    cli()
        .args(["--json", "fetch", "--waybar"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` cannot be combined with `--json`",
        ));

    cli()
        .args(["fetch", "--json", "--waybar"])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar` cannot be combined with `--json`",
        ));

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
fn waybar_format_prints_only_the_named_metric() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    });

    let uri = server.uri();
    for args in [
        vec![
            "--url",
            uri.as_str(),
            "--waybar",
            "--waybar-format",
            "{pm2p5}",
        ],
        vec![
            "--url",
            uri.as_str(),
            "fetch",
            "--waybar",
            "--waybar-format",
            "AQI {aqi} PM {pm25}",
        ],
    ] {
        let report = cli().args(args).assert().success().stderr("");
        let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout is utf8");
        let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
        let text = json["text"].as_str().expect("text");
        assert!(text.contains("7.4 ug/m3"), "{text}");
        assert!(!text.contains("CO2"), "{text}");
    }
}

#[test]
fn waybar_failed_fetch_exits_zero_with_offline_json() {
    let data_home = tempdir().expect("temp dir");
    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("missing.json");

    let mut missing_url = cli();
    missing_url.env("XDG_DATA_HOME", data_home.path()).args([
        "--config",
        path_str(&config_path),
        "--waybar",
    ]);
    assert_waybar_offline(missing_url, "No AirGradient device URL");

    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        server
    });
    let empty_history = tempdir().expect("temp dir");

    let mut failed = cli();
    failed.env("XDG_DATA_HOME", empty_history.path()).args([
        "--url",
        &server.uri(),
        "fetch",
        "--waybar",
    ]);
    assert_waybar_offline(failed, "non-success status 503");
}

fn assert_waybar_offline(mut command: Command, error_text: &str) {
    let report = command.assert().success();
    let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout is utf8");
    let stderr = String::from_utf8(report.get_output().stderr.clone()).expect("stderr is utf8");

    assert!(
        stderr.starts_with("error:"),
        "stderr should name the cause, got {stderr}"
    );
    assert!(
        stderr.contains(error_text),
        "stderr should contain {error_text}, got {stderr}"
    );
    assert!(
        !stdout.contains("error:"),
        "stdout should stay JSON, got {stdout}"
    );

    let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    assert_eq!(json["text"], "offline");
    assert_eq!(json["class"], "error");
    assert!(json.get("percentage").is_none(), "{json}");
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
    // Setting one field rewrites the whole file, so a malformed value in
    // another field is repaired to its default on the way past. That repair
    // used to happen in silence: the file this CLI shares with the desktop app
    // came back with a setting changed and nothing said so.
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

    // The repair is still persisted, and the command still prints the config.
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

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be utf8")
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
}

/// Spins up a device that answers one `/measures/current` request.
fn mock_device(runtime: &tokio::runtime::Runtime) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    })
}

#[test]
fn a_one_shot_fetch_records_the_reading_it_displayed() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);
    let data_home = tempdir().expect("temp dir");

    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success();

    let history = data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let recorded = fs::read_to_string(&history).expect("history should have been written");
    assert_eq!(recorded.lines().count(), 1, "one fetch records one reading");
    assert!(
        recorded.contains("\"co2\":612.0"),
        "the recorded line holds the reading that was displayed, got: {recorded}"
    );
}

#[test]
fn waybar_failed_fetch_shows_the_previous_reading_without_recording_the_failure() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let data_home = tempdir().expect("temp dir");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        server
    });

    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "fetch", "--waybar"])
        .assert()
        .success();

    let failed = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();
    let stdout = String::from_utf8(failed.get_output().stdout.clone()).expect("stdout is utf8");
    let stderr = String::from_utf8(failed.get_output().stderr.clone()).expect("stderr is utf8");
    assert!(stderr.starts_with("error:"), "{stderr}");
    assert!(!stdout.contains("error:"), "{stdout}");

    let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    let text = json["text"].as_str().expect("text");
    assert!(text.contains("CO2 612 ppm"), "{text}");
    assert!(text.contains("stale"), "{text}");
    let tooltip = json["tooltip"].as_str().expect("tooltip");
    assert!(
        tooltip.contains(&format!("{}/", server.uri())),
        "stale tooltip should include the resolved device URL, got: {tooltip}"
    );
    let class = json["class"].as_array().expect("stale class is an array");
    assert!(
        class.iter().any(|item| item == "stale"),
        "class should contain stale, got {class:?}"
    );
    assert!(json["percentage"].is_number(), "{json}");

    let history = data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let recorded = fs::read_to_string(&history).expect("history should still be there");
    assert_eq!(
        recorded.lines().filter(|line| !line.is_empty()).count(),
        1,
        "the failed fetch must not append a history line, got {recorded}"
    );
    assert!(recorded.contains("\"co2\":612.0"), "{recorded}");
}

#[test]
fn waybar_missing_url_stays_offline_when_history_exists() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let data_home = tempdir().expect("temp dir");
    let server = mock_device(&runtime);

    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();

    let dir = tempdir().expect("tempdir should be created");
    let config_path = dir.path().join("missing.json");
    let mut missing_url = cli_recording_history(data_home.path());
    missing_url.args(["--config", path_str(&config_path), "--waybar"]);
    assert_waybar_offline(missing_url, "No AirGradient device URL");

    let history = data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let recorded = fs::read_to_string(&history).expect("history should still be there");
    assert_eq!(recorded.lines().filter(|line| !line.is_empty()).count(), 1);
}

#[test]
fn no_history_opts_out_of_recording_entirely() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);
    let data_home = tempdir().expect("temp dir");

    // Same command as the test above, plus the opt-out: the fetch still
    // succeeds, it just leaves nothing behind.
    cli_recording_history(data_home.path())
        .env("AIRGRADIENT_CLI_NO_HISTORY", "1")
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success()
        .stdout(predicate::str::contains("AQI"));

    assert!(
        !data_home.path().join("airgradient-cli").exists(),
        "the opt-out must not even create the data directory"
    );
}

#[test]
fn the_trend_column_is_filled_from_the_previously_recorded_reading() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let data_home = tempdir().expect("temp dir");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        // First fetch reads 600 ppm, the second 900: CO2 is on the way up.
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 600, "pm02": 7.4
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 900, "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    });

    // First run has nothing to compare against, so the trend is empty.
    let first = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success();
    let first: Value =
        serde_json::from_slice(&first.get_output().stdout).expect("json output should parse");
    let co2_trend = |value: &Value| {
        value["metrics"]
            .as_array()
            .expect("metrics is a list")
            .iter()
            .find(|m| m["key"] == "co2")
            .expect("co2 is reported")["trend"]
            .as_str()
            .expect("trend is a string")
            .to_owned()
    };
    assert_eq!(
        co2_trend(&first),
        "unknown",
        "the first ever reading has nothing to trend against"
    );

    // The second run compares against what the first one recorded.
    let second = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success();
    let second: Value =
        serde_json::from_slice(&second.get_output().stdout).expect("json output should parse");
    assert_eq!(
        co2_trend(&second),
        "up",
        "600 ppm then 900 ppm is a rising trend"
    );

    // The table is the default output mode, so it needs its own assertion:
    // the JSON check above passes even if only the JSON renderer is wired up.
    let table = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success();
    let table = String::from_utf8(table.get_output().stdout.clone()).expect("utf-8 output");
    let co2_row = table
        .lines()
        .find(|line| line.contains("CO2"))
        .expect("the table has a CO2 row");
    // This third run reads 900 against a recorded 900, so the trend is
    // *stable* — the point is that the cell carries a real trend rather than
    // the "--" placeholder a completely unwired column would show.
    let trend_cell = co2_row
        .rsplit('|')
        .nth(1)
        .expect("the row has a trailing Trend cell")
        .trim();
    assert_eq!(
        trend_cell, "-",
        "the table's Trend column should be filled too, got row: {co2_row}"
    );
}

#[test]
fn opting_out_of_history_leaves_the_trend_empty() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);
    let data_home = tempdir().expect("temp dir");

    // Two runs, but nothing is recorded between them, so the second has
    // nothing to trend against and must still say so rather than inventing one.
    for _ in 0..2 {
        let run = cli_recording_history(data_home.path())
            .env("AIRGRADIENT_CLI_NO_HISTORY", "1")
            .args(["--url", &server.uri(), "--json"])
            .assert()
            .success();
        let output: Value =
            serde_json::from_slice(&run.get_output().stdout).expect("json output should parse");
        let co2 = output["metrics"]
            .as_array()
            .expect("metrics is a list")
            .iter()
            .find(|m| m["key"] == "co2")
            .expect("co2 is reported");
        assert_eq!(
            co2["trend"], "unknown",
            "with nothing recorded there is nothing to compare against"
        );
    }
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
fn cli_error_stderr_sanitizes_escape_sequences() {
    let output = cli()
        .args([
            "--url",
            "http://\x1b]52;c;SGVsbG8=\x07\x1b[31mbad-host",
            "fetch",
        ])
        .assert()
        .failure();

    let stderr = String::from_utf8(output.get_output().stderr.clone()).expect("stderr utf8");
    assert!(stderr.starts_with("error:"), "{stderr}");
    assert!(
        !stderr.contains('\x1b') && !stderr.contains('\x07') && !stderr.contains("SGVsbG8="),
        "stderr leaked escape sequence: {stderr:?}"
    );
}

#[test]
fn explicit_url_fetch_succeeds_without_home_or_xdg_config_home_and_with_malformed_config() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);

    // No HOME and no XDG_CONFIG_HOME: explicit `--url` must not try to resolve
    // a default config directory.
    cli()
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"co2\": 612.0"));

    // Corrupt `config.json` at `--config`: explicit `--url` must not read it.
    let dir = tempdir().expect("tempdir should be created");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("corrupt config should write");

    cli()
        .args([
            "--config",
            path_str(&corrupt_config),
            "--url",
            &server.uri(),
            "--waybar",
        ])
        .assert()
        .success()
        .stderr("")
        .stdout(predicate::str::contains("CO2 612 ppm"));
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
fn waybar_non_poll_errors_stay_offline_even_when_history_exists() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let data_home = tempdir().expect("temp dir");
    let server = mock_device(&runtime);

    // Seed history with a successful reading first.
    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();

    // Invalid `--url` must render `offline`, not stale cached data.
    let mut bad_url = cli_recording_history(data_home.path());
    bad_url.args(["--url", "http://[::1", "--waybar"]);
    assert_waybar_offline(bad_url, "invalid device URL");

    // Corrupt `--config` must render `offline`, not stale cached data.
    let dir = tempdir().expect("tempdir should be created");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("corrupt config should write");
    let mut bad_config = cli_recording_history(data_home.path());
    bad_config.args(["--config", path_str(&corrupt_config), "--waybar"]);
    assert_waybar_offline(bad_config, "failed to parse config");

    // Invalid timeout env override must render `offline`, not stale cached data.
    let mut bad_timeout = cli_recording_history(data_home.path());
    bad_timeout
        .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "bogus")
        .args(["--url", &server.uri(), "--waybar"]);
    assert_waybar_offline(bad_timeout, "invalid fetch timeout override");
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
fn unwritable_xdg_data_home_keeps_one_shot_fetches_succeeding() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);
    let dir = tempdir().expect("tempdir should be created");
    // A regular file where `XDG_DATA_HOME` expects a directory guarantees
    // history directory creation / append fails on every Unix/Windows setup
    // without relying on root-insensitive chmod bits.
    let blocker = dir.path().join("not-a-directory");
    fs::write(&blocker, "blocker").expect("blocker file should write");

    cli_recording_history(&blocker)
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success()
        .stderr("")
        .stdout(predicate::str::contains("AQI"));

    let json_run = cli_recording_history(&blocker)
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success()
        .stderr("");
    let json: Value =
        serde_json::from_slice(&json_run.get_output().stdout).expect("stdout should be JSON");
    assert_eq!(json["snapshot"]["co2"], 612.0);

    let waybar_run = cli_recording_history(&blocker)
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success()
        .stderr("");
    let waybar: Value =
        serde_json::from_slice(&waybar_run.get_output().stdout).expect("stdout should be JSON");
    assert!(
        waybar["text"]
            .as_str()
            .expect("text")
            .contains("CO2 612 ppm"),
        "{waybar}"
    );
}

#[test]
fn waybar_503_recovers_from_truncated_history_and_goes_offline_on_all_corrupt_history() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let ok_server = mock_device(&runtime);
    let failing_server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        server
    });

    // Partially corrupt: one valid recorded line followed by a crash-truncated line.
    let partial_data_home = tempdir().expect("temp dir");
    cli_recording_history(partial_data_home.path())
        .args(["--url", &ok_server.uri(), "--waybar"])
        .assert()
        .success();
    let history_path = partial_data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let mut contents = fs::read_to_string(&history_path).expect("history should exist");
    contents.push_str(r#"{"at_unix_secs":1700000030,"snapshot":{"co2":"#);
    fs::write(&history_path, contents).expect("truncated line should write");

    let recovered = cli_recording_history(partial_data_home.path())
        .args(["--url", &failing_server.uri(), "--waybar"])
        .assert()
        .success();
    let stdout = String::from_utf8(recovered.get_output().stdout.clone()).expect("stdout utf8");
    let stderr = String::from_utf8(recovered.get_output().stderr.clone()).expect("stderr utf8");
    assert!(stderr.contains("non-success status 503"), "{stderr}");
    let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    let text = json["text"].as_str().expect("text");
    assert!(text.contains("CO2 612 ppm"), "{text}");
    assert!(text.contains("stale"), "{text}");
    let class = json["class"].as_array().expect("stale class array");
    assert!(class.iter().any(|item| item == "stale"), "{class:?}");

    // All corrupt: no parseable line remains, so Waybar falls back to offline.
    let corrupt_data_home = tempdir().expect("temp dir");
    let corrupt_dir = corrupt_data_home.path().join("airgradient-cli");
    fs::create_dir_all(&corrupt_dir).expect("history dir should be created");
    fs::write(
        corrupt_dir.join("history.jsonl"),
        "not json at all\n{\"at_unix_secs\":\n",
    )
    .expect("corrupt history should write");

    let mut all_corrupt = cli_recording_history(corrupt_data_home.path());
    all_corrupt.args(["--url", &failing_server.uri(), "--waybar"]);
    assert_waybar_offline(all_corrupt, "non-success status 503");
}

#[test]
fn waybar_stale_format_applies_template_and_keeps_device_url_in_tooltip() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let data_home = tempdir().expect("temp dir");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        server
    });

    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();

    let stale = cli_recording_history(data_home.path())
        .args([
            "--url",
            &server.uri(),
            "--waybar",
            "--waybar-format",
            "CO2:{co2}",
        ])
        .assert()
        .success();
    let stdout = String::from_utf8(stale.get_output().stdout.clone()).expect("stdout utf8");
    let stderr = String::from_utf8(stale.get_output().stderr.clone()).expect("stderr utf8");
    assert!(stderr.contains("non-success status 503"), "{stderr}");

    let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    assert_eq!(json["text"], "CO2:612 ppm · stale");
    assert_eq!(json["class"], serde_json::json!(["good", "stale"]));
    assert!(json.get("percentage").is_none(), "{json}");
    let tooltip = json["tooltip"].as_str().expect("tooltip");
    assert!(
        tooltip.contains(&format!("{}/", server.uri())),
        "stale formatted tooltip should include device_url, got: {tooltip}"
    );
    assert!(tooltip.contains("503"), "{tooltip}");
}

#[test]
fn waybar_format_handles_conflict_unclosed_braces_and_escaped_braces() {
    let dir = tempdir().expect("tempdir should be created");
    let missing_config = dir.path().join("missing.json");

    cli()
        .args([
            "--config",
            path_str(&missing_config),
            "--waybar",
            "--waybar-format",
            "{aqi}",
            "fetch",
            "--waybar-format",
            "{co2}",
        ])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains(
            "`--waybar-format` was given twice with different templates.",
        ));

    for bad_template in ["{aqi", "aqi}", "{a{qi}", "{{{aqi"] {
        cli()
            .args([
                "--config",
                path_str(&missing_config),
                "--waybar",
                "--waybar-format",
                bad_template,
            ])
            .assert()
            .failure()
            .stdout("")
            .stderr(predicate::str::contains(
                "waybar format has an unmatched `{` or `}`",
            ));
    }

    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let server = mock_device(&runtime);
    let escaped = cli()
        .args([
            "--url",
            &server.uri(),
            "--waybar",
            "--waybar-format",
            "{{co2}}={co2}",
        ])
        .assert()
        .success()
        .stderr("");
    let json: Value =
        serde_json::from_slice(&escaped.get_output().stdout).expect("stdout should be JSON");
    assert_eq!(json["text"], "{co2}=612 ppm");
}

#[test]
fn http_redirect_and_oversized_response_fail_text_json_and_stay_zero_for_waybar() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
    let ok_server = mock_device(&runtime);

    let cases = [
        (
            "HTTP 302 redirect",
            ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1:9/redirected"),
            "non-success status 302",
        ),
        (
            "oversized >1 MiB body",
            ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 1024 * 1024 + 1]),
            "sent more than",
        ),
    ];

    for (label, response, expected_err) in cases {
        let bad_server = runtime.block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/measures/current"))
                .respond_with(response)
                .mount(&server)
                .await;
            server
        });

        // Text and JSON exit non-zero with nothing on stdout.
        for extra in [vec!["fetch"], vec!["fetch", "--json"]] {
            let mut args = vec!["--url".to_owned(), bad_server.uri()];
            args.extend(extra.into_iter().map(str::to_owned));
            cli()
                .args(&args)
                .assert()
                .failure()
                .stdout("")
                .stderr(predicate::str::contains(expected_err));
        }

        // Waybar with no history exits 0 with offline JSON.
        let empty_data = tempdir().expect("temp dir");
        let mut waybar_offline = cli_recording_history(empty_data.path());
        waybar_offline.args(["--url", &bad_server.uri(), "--waybar"]);
        assert_waybar_offline(waybar_offline, expected_err);

        // Waybar with prior history exits 0 with stale JSON.
        let seeded_data = tempdir().expect("temp dir");
        cli_recording_history(seeded_data.path())
            .args(["--url", &ok_server.uri(), "--waybar"])
            .assert()
            .success();
        let stale = cli_recording_history(seeded_data.path())
            .args(["--url", &bad_server.uri(), "--waybar"])
            .assert()
            .success();
        let stdout = String::from_utf8(stale.get_output().stdout.clone()).expect("stdout utf8");
        let stderr = String::from_utf8(stale.get_output().stderr.clone()).expect("stderr utf8");
        assert!(
            stderr.contains(expected_err),
            "{label}: expected stderr to contain {expected_err:?}, got {stderr}"
        );
        let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
        assert!(
            json["text"].as_str().expect("text").contains("stale"),
            "{label}: expected stale text, got {json}"
        );
        assert!(
            json["class"]
                .as_array()
                .expect("stale class array")
                .iter()
                .any(|item| item == "stale"),
            "{label}: expected stale class, got {json}"
        );
    }
}
