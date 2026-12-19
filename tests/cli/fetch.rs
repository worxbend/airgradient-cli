//! One-shot fetch happy-path, verbosity, config-drift tolerance, and
//! `.no_proxy()` LAN-only enforcement tests.

use std::{
    fs, io,
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use predicates::prelude::*;
use serde_json::Value;
use tempfile::tempdir;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path},
};

use crate::helpers::{MockDevice, assert_waybar_offline, cli, path_str};

#[test]
fn fetch_requests_current_measures_endpoint() {
    let server = MockDevice::with_mounts(|server| async move {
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

    server.verify();
}

#[test]
fn captured_text_output_disables_color_by_default() {
    let server = MockDevice::default_reading();

    let assert = cli().args(["--url", &server.uri()]).assert().success();
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).expect("stdout is utf8");

    assert!(stdout.contains("AQI"));
    assert!(stdout.contains("PM2.5"));
    assert!(!stdout.contains("\u{1b}["));
}

#[test]
fn fetch_json_emits_normalized_json() {
    let server =
        MockDevice::responding(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "rco2": 612,
            "pm02": 7.4,
            "rhumCompensated": 48.1
        })));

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
fn fetch_ignores_http_https_and_all_proxy_env_vars() {
    let trap = TcpListener::bind("127.0.0.1:0").expect("proxy trap should bind");
    trap.set_nonblocking(true)
        .expect("proxy trap should be nonblocking");
    let trap_addr = trap.local_addr().expect("trap addr should resolve");
    let proxy_url = format!("http://{trap_addr}");
    let proxy_hits = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));

    let hits_for_thread = Arc::clone(&proxy_hits);
    let stop_for_thread = Arc::clone(&stop);
    let trap_thread = thread::spawn(move || {
        while !stop_for_thread.load(Ordering::SeqCst) {
            match trap.accept() {
                Ok((stream, _)) => {
                    hits_for_thread.fetch_add(1, Ordering::SeqCst);
                    drop(stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    let server = MockDevice::with_mounts(|server| async move {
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

    let report = cli()
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env("http_proxy", &proxy_url)
        .env("https_proxy", &proxy_url)
        .env("all_proxy", &proxy_url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .args(["--url", &server.uri(), "fetch", "--json"])
        .assert()
        .success();

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(trap_addr);
    trap_thread.join().expect("proxy trap thread should join");

    let json: Value =
        serde_json::from_slice(&report.get_output().stdout).expect("stdout should be JSON");
    assert_eq!(json["snapshot"]["co2"], 612.0);
    server.verify();
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        0,
        "LAN-only client must enforce .no_proxy() and never connect to proxy env vars"
    );
}

#[test]
fn explicit_url_fetch_succeeds_without_home_or_xdg_config_home_and_with_malformed_config() {
    let server = MockDevice::default_reading();

    cli()
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["--url", &server.uri(), "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"co2\": 612.0"));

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
fn verbose_captured_stderr_emits_diagnostics_without_ansi_escapes() {
    let server = MockDevice::default_reading();

    for args in [
        vec!["-v", "--url", server.uri().as_str(), "fetch", "--json"],
        vec!["--url", server.uri().as_str(), "fetch", "-vv", "--json"],
        vec!["--no-color", "-v", "--url", server.uri().as_str(), "--json"],
    ] {
        let report = cli().args(&args).assert().success();
        let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout utf8");
        let stderr = String::from_utf8(report.get_output().stderr.clone()).expect("stderr utf8");
        let parsed: Value = serde_json::from_str(&stdout).expect("stdout must remain valid JSON");
        assert_eq!(parsed["snapshot"]["co2"], 612.0);
        assert!(
            !stderr.contains("\u{1b}["),
            "captured stderr for {args:?} leaked ANSI escapes: {stderr:?}"
        );
        assert!(
            stderr.contains("DEBUG") || stderr.contains("TRACE"),
            "expected tracing output on captured stderr for {args:?}, got: {stderr:?}"
        );
    }
}

#[test]
fn one_shot_and_waybar_fetches_tolerate_unrelated_shared_config_drift() {
    let server = MockDevice::default_reading();
    let dir = tempdir().expect("tempdir should be created");
    let drifted = dir.path().join("config.json");
    fs::write(
        &drifted,
        serde_json::json!({
            "server_url": server.uri(),
            "theme": null,
            "refresh_interval_secs": 1,
            "notifications_enabled": "yes"
        })
        .to_string(),
    )
    .expect("drifted config should write");

    cli()
        .args(["--config", path_str(&drifted), "--no-color"])
        .assert()
        .success()
        .stdout(predicate::str::contains("CO2").and(predicate::str::contains("612")));

    let json_run = cli()
        .args(["--config", path_str(&drifted), "--json"])
        .assert()
        .success();
    let json: Value =
        serde_json::from_slice(&json_run.get_output().stdout).expect("stdout should be JSON");
    assert_eq!(json["snapshot"]["co2"], 612.0);

    let waybar_run = cli()
        .args(["--config", path_str(&drifted), "--waybar"])
        .assert()
        .success()
        .stderr("");
    let waybar: Value =
        serde_json::from_slice(&waybar_run.get_output().stdout).expect("stdout should be JSON");
    assert!(
        waybar["text"]
            .as_str()
            .expect("text")
            .contains("CO2 612 ppm")
    );

    let bad_url_type = dir.path().join("bad-url-type.json");
    fs::write(&bad_url_type, r#"{"server_url": 42}"#).expect("config should write");
    cli()
        .args(["--config", path_str(&bad_url_type), "fetch"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("failed to parse config"));
    let mut bad_url_waybar = cli();
    bad_url_waybar.args(["--config", path_str(&bad_url_type), "--waybar"]);
    assert_waybar_offline(bad_url_waybar, "failed to parse config");

    let array_config = dir.path().join("array.json");
    fs::write(&array_config, "[]").expect("config should write");
    cli()
        .args(["--config", path_str(&array_config), "fetch"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("must be a JSON object"));
}
