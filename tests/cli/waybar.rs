//! Waybar output contract tests: single-line JSON schema, custom format
//! templates, template validation, and verbosity behavior.

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;

use crate::helpers::{MockDevice, cli, path_str};

#[test]
fn fetch_waybar_emits_one_compact_json_object() {
    let server = MockDevice::default_reading();
    let uri = server.uri();

    for args in [
        vec!["--url", uri.as_str(), "fetch", "--waybar"],
        vec!["--url", uri.as_str(), "--waybar"],
    ] {
        let report = cli().args(args).assert().success().stderr("");
        let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout is utf8");
        assert_eq!(stdout.trim_end().lines().count(), 1, "{stdout}");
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
fn waybar_format_prints_only_the_named_metric() {
    let server = MockDevice::default_reading();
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

    let server = MockDevice::default_reading();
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
fn waybar_failures_honor_verbose_and_very_verbose_while_keeping_exit_zero_and_json_stdout() {
    let data_home = tempdir().expect("temp dir");

    let quiet = cli()
        .env("XDG_DATA_HOME", data_home.path())
        .args(["--url", "http://[::1", "--waybar"])
        .assert()
        .success();
    let quiet_stdout = String::from_utf8(quiet.get_output().stdout.clone()).expect("stdout utf8");
    let quiet_stderr = String::from_utf8(quiet.get_output().stderr.clone()).expect("stderr utf8");
    assert_eq!(quiet_stdout.trim_end().lines().count(), 1);
    let quiet_json: Value = serde_json::from_str(quiet_stdout.trim()).expect("valid waybar json");
    assert_eq!(quiet_json["text"], "offline");
    assert_eq!(quiet_json["class"], "error");
    assert!(quiet_stderr.contains("error: invalid device URL"));
    assert!(!quiet_stderr.contains("caused by:"));
    assert!(!quiet_stderr.contains("debug:"));

    for (args, expect_debug) in [
        (vec!["-v", "--url", "http://[::1", "--waybar"], false),
        (
            vec!["--url", "http://[::1", "fetch", "-v", "--waybar"],
            false,
        ),
        (vec!["-vv", "--url", "http://[::1", "--waybar"], true),
        (
            vec!["--url", "http://[::1", "fetch", "-vv", "--waybar"],
            true,
        ),
    ] {
        let report = cli()
            .env("XDG_DATA_HOME", data_home.path())
            .args(&args)
            .assert()
            .success();
        let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout utf8");
        let stderr = String::from_utf8(report.get_output().stderr.clone()).expect("stderr utf8");
        assert_eq!(stdout.trim_end().lines().count(), 1);
        let json: Value = serde_json::from_str(stdout.trim()).expect("valid waybar json");
        assert_eq!(json["text"], "offline");
        assert_eq!(json["class"], "error");
        assert!(stderr.contains("caused by:"), "{stderr}");
        assert_eq!(stderr.contains("debug:"), expect_debug, "{stderr}");
        assert!(!stderr.contains("\u{1b}["), "{stderr:?}");
    }
}
