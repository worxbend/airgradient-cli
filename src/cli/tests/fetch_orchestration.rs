//! In-process orchestration tests for `run_fetch`: URL resolution, config
//! drift resilience, output formats, color policy, and live snapshot fetching.

use std::{fs, time::Duration};

use serde_json::Value;
use tempfile::tempdir;

use crate::{
    config::ConfigError, device::DeviceError, output::waybar::WaybarTemplate,
    sensors::SensorSnapshot,
};

use super::{
    super::{
        CliError,
        context::{FetchedSnapshot, LiveSnapshotFetcher},
        resolve::OneShotFormat,
    },
    harness::{FetchEnvBuilder, StubFetcher, fetch_action, ok_snapshot, unreachable_fetcher},
};

#[tokio::test]
async fn run_fetch_short_circuits_explicit_url_without_reading_config() {
    let dir = tempdir().expect("tempdir");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("corrupt config should write");

    let mut seen_url = None;
    let out = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(
                Some("192.168.1.201/extra"),
                Some(corrupt_config.clone()),
                OneShotFormat::Json,
            ),
            StubFetcher::new(|_, url| {
                seen_url = Some(url.as_str().to_owned());
                Ok(FetchedSnapshot {
                    snapshot: SensorSnapshot::default(),
                    duration: Duration::from_millis(10),
                })
            }),
        )
        .await;
    out.outcome
        .expect("explicit --url should bypass corrupt config.json");
    assert_eq!(seen_url.as_deref(), Some("http://192.168.1.201/"));

    let invalid = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(
                Some("ftp://192.168.1.201"),
                Some(corrupt_config.clone()),
                OneShotFormat::Json,
            ),
            unreachable_fetcher(),
        )
        .await;
    assert!(matches!(invalid.outcome, Err(CliError::DeviceUrl(_))));

    let missing_override = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(None, Some(corrupt_config), OneShotFormat::Json),
            unreachable_fetcher(),
        )
        .await;
    assert!(matches!(
        missing_override.outcome,
        Err(CliError::Config(ConfigError::Parse { .. }))
    ));
}

#[tokio::test]
async fn run_fetch_ignores_unrelated_shared_config_drift_but_rejects_bad_server_url() {
    let dir = tempdir().expect("tempdir");

    let drifted = dir.path().join("drifted.json");
    fs::write(
        &drifted,
        r#"{
            "server_url": "192.168.1.201/ignored",
            "theme": null,
            "refresh_interval_secs": 1,
            "notifications_enabled": "yes"
        }"#,
    )
    .expect("drifted config should write");
    let mut seen_url = None;
    let out = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(None, Some(drifted), OneShotFormat::Json),
            StubFetcher::new(|_, url| {
                seen_url = Some(url.as_str().to_owned());
                Ok(FetchedSnapshot {
                    snapshot: SensorSnapshot::default(),
                    duration: Duration::from_millis(12),
                })
            }),
        )
        .await;
    out.outcome
        .expect("valid server_url should resolve despite unrelated drifted fields");
    assert_eq!(seen_url.as_deref(), Some("http://192.168.1.201/"));

    let wrong_type = dir.path().join("wrong-type.json");
    fs::write(&wrong_type, r#"{"server_url": 42}"#).expect("wrong-type config should write");
    let err = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(None, Some(wrong_type), OneShotFormat::Json),
            unreachable_fetcher(),
        )
        .await;
    assert!(matches!(
        err.outcome,
        Err(CliError::Config(ConfigError::Parse { .. }))
    ));

    let non_object = dir.path().join("non-object.json");
    fs::write(&non_object, "[]").expect("non-object config should write");
    let err = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(None, Some(non_object), OneShotFormat::Json),
            unreachable_fetcher(),
        )
        .await;
    assert!(matches!(
        err.outcome,
        Err(CliError::Config(ConfigError::TopLevelNotObject { .. }))
    ));

    let bad_scheme = dir.path().join("bad-scheme.json");
    fs::write(
        &bad_scheme,
        r#"{"server_url": "ftp://192.168.1.201", "theme": null}"#,
    )
    .expect("bad-scheme config should write");
    let err = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(None, Some(bad_scheme), OneShotFormat::Json),
            unreachable_fetcher(),
        )
        .await;
    assert!(matches!(err.outcome, Err(CliError::DeviceUrl(_))));
}

#[tokio::test]
async fn run_fetch_renders_text_json_and_waybar_modes_with_color_policy() {
    let dir = tempdir().expect("tempdir");
    let history_path = dir.path().join("history.jsonl");
    let previous = SensorSnapshot {
        co2: Some(600.0),
        pm25: Some(7.4),
        ..SensorSnapshot::default()
    };
    let current = SensorSnapshot {
        co2: Some(900.0),
        pm25: Some(7.4),
        ..SensorSnapshot::default()
    };
    crate::history::append(
        &history_path,
        &crate::history::Reading::new(std::time::UNIX_EPOCH + Duration::from_secs(100), previous),
    )
    .expect("seed history");

    let colored = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_tty(true)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: false },
            ),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    colored.outcome.expect("colored text should succeed");
    assert!(colored.stdout.ends_with('\n'));
    assert!(colored.stdout.contains('\x1b'), "{:?}", colored.stdout);
    assert!(colored.stdout.contains("CO2"));

    let plain_pipe = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_tty(false)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: false },
            ),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    plain_pipe.outcome.expect("non-tty text should succeed");
    assert!(!plain_pipe.stdout.contains('\x1b'));

    let no_color_env = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_tty(true)
        .with_no_color_env(true)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: false },
            ),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    no_color_env.outcome.expect("NO_COLOR text should succeed");
    assert!(!no_color_env.stdout.contains('\x1b'));

    let flag_disabled = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_tty(true)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: true },
            ),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    flag_disabled
        .outcome
        .expect("--no-color text should succeed");
    assert!(!flag_disabled.stdout.contains('\x1b'));

    let json_run = FetchEnvBuilder::default()
        .with_history(Some(history_path), None)
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    json_run.outcome.expect("json should succeed");
    assert!(json_run.stdout.ends_with('\n'));
    let json: Value = serde_json::from_str(&json_run.stdout).expect("valid JSON");
    assert_eq!(json["device_url"], "http://192.168.1.201/");
    assert_eq!(json["fetch_duration_ms"], 42);
    let co2 = json["metrics"]
        .as_array()
        .expect("metrics")
        .iter()
        .find(|metric| metric["key"] == "co2")
        .expect("co2 metric");
    assert_eq!(co2["trend"], "up");

    let waybar_default = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            ok_snapshot(current.clone(), 42),
        )
        .await;
    waybar_default.outcome.expect("waybar should succeed");
    assert!(waybar_default.stdout.ends_with('\n'));
    assert_eq!(waybar_default.stdout.trim_end().lines().count(), 1);
    let waybar: Value =
        serde_json::from_str(waybar_default.stdout.trim()).expect("valid waybar JSON");
    assert!(
        waybar["text"]
            .as_str()
            .expect("text")
            .contains("CO2 900 ppm")
    );

    let template = WaybarTemplate::parse("CO2={co2}").expect("valid template");
    let waybar_custom = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Waybar {
                    template: Some(template),
                },
            ),
            ok_snapshot(current, 42),
        )
        .await;
    waybar_custom.outcome.expect("custom waybar should succeed");
    let custom: Value =
        serde_json::from_str(waybar_custom.stdout.trim()).expect("valid waybar JSON");
    assert_eq!(custom["text"], "CO2=900 ppm");
}

#[tokio::test]
async fn run_fetch_propagates_errors_for_text_and_json_without_printing_stdout() {
    for format in [OneShotFormat::Text { no_color: true }, OneShotFormat::Json] {
        let out = FetchEnvBuilder::default()
            .run_with_fetcher(
                fetch_action(Some("http://192.168.1.201"), None, format),
                StubFetcher::new(|_, url| {
                    Err(DeviceError::NonSuccessStatus {
                        url: url.measures_endpoint(),
                        status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
                    })
                }),
            )
            .await;
        assert!(matches!(
            out.outcome,
            Err(CliError::Device(DeviceError::NonSuccessStatus { .. }))
        ));
        assert!(out.stdout.is_empty(), "unexpected stdout: {:?}", out.stdout);
        assert!(out.stderr.is_empty(), "unexpected stderr: {:?}", out.stderr);
    }
}

#[tokio::test]
async fn live_snapshot_fetcher_fetches_and_parses_measures_via_crate_fetch_snapshot() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "rco2": 640,
            "pm02Compensated": 6.2
        })))
        .expect(1)
        .mount(&server)
        .await;

    let out = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(Some(&server.uri()), None, OneShotFormat::Json),
            LiveSnapshotFetcher,
        )
        .await;
    out.outcome.expect("live fetch should succeed");
    let json: Value = serde_json::from_str(&out.stdout).expect("valid JSON");
    assert_eq!(json["snapshot"]["co2"], 640.0);
    assert_eq!(json["snapshot"]["pm25"], 6.2);
    server.verify().await;
}
