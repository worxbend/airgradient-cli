//! Waybar failure-fallback tests: exit-0 `offline` vs `stale` selection,
//! truncated/corrupt history recovery, and non-poll error isolation.

use std::fs;

use serde_json::Value;
use tempfile::tempdir;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path},
};

use crate::helpers::{MockDevice, assert_waybar_offline, cli, cli_recording_history, path_str};

fn succeed_once_then_503() -> MockDevice {
    MockDevice::with_mounts(|server| async move {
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
    })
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

    let server = MockDevice::responding(ResponseTemplate::new(503));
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

#[test]
fn waybar_failed_fetch_shows_the_previous_reading_without_recording_the_failure() {
    let data_home = tempdir().expect("temp dir");
    let server = succeed_once_then_503();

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
    assert!(
        json["tooltip"]
            .as_str()
            .expect("tooltip")
            .contains(&format!("{}/", server.uri()))
    );
    assert!(
        json["class"]
            .as_array()
            .expect("stale class is an array")
            .iter()
            .any(|item| item == "stale")
    );
    assert!(json["percentage"].is_number(), "{json}");

    let history = data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let recorded = fs::read_to_string(&history).expect("history should still be there");
    assert_eq!(recorded.lines().filter(|line| !line.is_empty()).count(), 1);
    assert!(recorded.contains("\"co2\":612.0"), "{recorded}");
}

#[test]
fn waybar_missing_url_stays_offline_when_history_exists() {
    let data_home = tempdir().expect("temp dir");
    let server = MockDevice::default_reading();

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
fn waybar_non_poll_errors_stay_offline_even_when_history_exists() {
    let data_home = tempdir().expect("temp dir");
    let server = MockDevice::default_reading();

    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();

    let mut bad_url = cli_recording_history(data_home.path());
    bad_url.args(["--url", "http://[::1", "--waybar"]);
    assert_waybar_offline(bad_url, "invalid device URL");

    let dir = tempdir().expect("tempdir should be created");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("corrupt config should write");
    let mut bad_config = cli_recording_history(data_home.path());
    bad_config.args(["--config", path_str(&corrupt_config), "--waybar"]);
    assert_waybar_offline(bad_config, "failed to parse config");

    for bad_value in ["bogus", "0"] {
        let mut bad_timeout = cli_recording_history(data_home.path());
        bad_timeout
            .env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", bad_value)
            .args(["--url", &server.uri(), "--waybar"]);
        assert_waybar_offline(bad_timeout, "invalid fetch timeout override");
    }
}

#[test]
fn waybar_503_recovers_from_truncated_history_and_goes_offline_on_all_corrupt_history() {
    let ok_server = MockDevice::default_reading();
    let failing_server = MockDevice::responding(ResponseTemplate::new(503));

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
    assert!(
        text.contains("CO2 612 ppm") && text.contains("stale"),
        "{text}"
    );
    assert!(
        json["class"]
            .as_array()
            .expect("stale class array")
            .iter()
            .any(|item| item == "stale")
    );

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
    let data_home = tempdir().expect("temp dir");
    let server = succeed_once_then_503();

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
    assert!(tooltip.contains(&format!("{}/", server.uri())), "{tooltip}");
    assert!(tooltip.contains("503"), "{tooltip}");
}

#[test]
fn empty_200_ok_payload_does_not_poison_history_trends_or_waybar_stale_fallback() {
    let data_home = tempdir().expect("temp dir");
    let server = MockDevice::with_mounts(|server| async move {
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
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "wifi": -57,
                "boot": 1,
                "rco2": -1,
                "pm02": null
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 900,
                "pm02": 7.4
            })))
            .mount(&server)
            .await;
        server
    });

    // 1. Seed one valid reading.
    cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();

    // 2. Warming-up 200 OK JSON renders live `--` values without poisoning history.
    let empty_live = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();
    let empty_json: Value =
        serde_json::from_slice(&empty_live.get_output().stdout).expect("valid waybar JSON");
    assert!(
        empty_json["text"]
            .as_str()
            .expect("text")
            .contains("CO2 -- ppm"),
        "{empty_json}"
    );
    assert_eq!(empty_json["class"], "unknown");

    let history_path = data_home
        .path()
        .join("airgradient-cli")
        .join("history.jsonl");
    let recorded = fs::read_to_string(&history_path).expect("history should exist");
    assert_eq!(
        recorded.lines().filter(|line| !line.is_empty()).count(),
        1,
        "empty 200 OK payload must not append to history.jsonl"
    );

    // Also append a pre-existing empty line manually to verify read-side resilience.
    let mut with_legacy_empty = recorded;
    with_legacy_empty.push_str("{\"at_unix_secs\":1700000030,\"snapshot\":{}}\n");
    fs::write(&history_path, with_legacy_empty).expect("legacy empty line should write");

    // 3. Subsequent 503 still falls back to the last valid reading (CO2 612 ppm).
    let stale = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--waybar"])
        .assert()
        .success();
    let stale_json: Value =
        serde_json::from_slice(&stale.get_output().stdout).expect("valid stale JSON");
    let stale_text = stale_json["text"].as_str().expect("stale text");
    assert!(
        stale_text.contains("CO2 612 ppm") && stale_text.contains("stale"),
        "expected last valid stale reading, got {stale_text}"
    );

    // 4. Subsequent valid `--json` reading still computes trend against 612 ppm.
    let next = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success();
    let next_json: Value =
        serde_json::from_slice(&next.get_output().stdout).expect("valid --json output");
    let co2_trend = next_json["metrics"]
        .as_array()
        .expect("metrics")
        .iter()
        .find(|metric| metric["key"] == "co2")
        .expect("co2 metric")["trend"]
        .as_str()
        .expect("trend string");
    assert_eq!(co2_trend, "up");
}
