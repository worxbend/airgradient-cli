//! Reading-history persistence, `AIRGRADIENT_CLI_NO_HISTORY` opt-out, trend
//! calculation, and best-effort unwritable-storage integration tests.

use std::fs;

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path},
};

use crate::helpers::{MockDevice, cli_recording_history};

#[test]
fn a_one_shot_fetch_records_the_reading_it_displayed() {
    let server = MockDevice::default_reading();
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
fn no_history_opts_out_of_recording_entirely() {
    let server = MockDevice::default_reading();
    let data_home = tempdir().expect("temp dir");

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
    let data_home = tempdir().expect("temp dir");
    let server = MockDevice::with_mounts(|server| async move {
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

    let table = cli_recording_history(data_home.path())
        .args(["--url", &server.uri(), "--no-color"])
        .assert()
        .success();
    let table = String::from_utf8(table.get_output().stdout.clone()).expect("utf-8 output");
    let co2_row = table
        .lines()
        .find(|line| line.contains("CO2"))
        .expect("the table has a CO2 row");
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
    let server = MockDevice::default_reading();
    let data_home = tempdir().expect("temp dir");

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
fn unwritable_xdg_data_home_keeps_one_shot_fetches_succeeding() {
    let server = MockDevice::default_reading();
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
