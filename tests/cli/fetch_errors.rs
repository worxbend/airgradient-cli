//! One-shot fetch error-handling tests: missing/invalid URLs, HTTP status and
//! redirect rejection, malformed JSON, timeouts, oversized responses, and
//! stderr escape-sequence sanitization.

use std::time::Duration;

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;
use wiremock::ResponseTemplate;

use crate::helpers::{MockDevice, assert_waybar_offline, cli, cli_recording_history, path_str};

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
    let server = MockDevice::responding(ResponseTemplate::new(503));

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
    let server = MockDevice::responding(ResponseTemplate::new(200).set_body_string("not json"));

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
    let server = MockDevice::responding(
        ResponseTemplate::new(200)
            .set_delay(Duration::from_millis(100))
            .set_body_json(serde_json::json!({ "pm02": 7.4 })),
    );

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
fn http_redirect_and_oversized_response_fail_text_json_and_stay_zero_for_waybar() {
    let ok_server = MockDevice::default_reading();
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
        let bad_server = MockDevice::responding(response);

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

        let empty_data = tempdir().expect("temp dir");
        let mut waybar_offline = cli_recording_history(empty_data.path());
        waybar_offline.args(["--url", &bad_server.uri(), "--waybar"]);
        assert_waybar_offline(waybar_offline, expected_err);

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
        assert!(stderr.contains(expected_err), "{label}: {stderr}");
        let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
        assert!(json["text"].as_str().expect("text").contains("stale"));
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
