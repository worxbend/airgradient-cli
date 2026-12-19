//! Unit tests for one-shot URL resolution, cached Waybar fallback policy, and
//! reading-history recording.

use std::{
    fs,
    time::{Duration, UNIX_EPOCH},
};

use serde_json::Value;
use tempfile::tempdir;
use url::Url;

use crate::{
    config::ConfigError,
    device::{DeviceError, FetchSettings},
    device_url::DeviceUrl,
    history,
    sensors::SensorSnapshot,
};

use super::super::{
    CliError,
    fetch::{
        CachedReading, record_at, render_waybar_failure, resolve_device_url, shows_cached_reading,
    },
    resolve::OneShotFormat,
};

#[test]
fn resolve_device_url_short_circuits_explicit_url_without_reading_config() {
    let dir = tempdir().expect("tempdir");
    let corrupt_config = dir.path().join("config.json");
    fs::write(&corrupt_config, "{ not valid json").expect("corrupt config should write");

    let resolved = resolve_device_url(Some("192.168.1.201/extra"), Some(&corrupt_config))
        .expect("explicit --url should not read config.json");
    assert_eq!(resolved.as_str(), "http://192.168.1.201/");

    let invalid = resolve_device_url(Some("ftp://192.168.1.201"), Some(&corrupt_config))
        .expect_err("invalid --url should fail on URL validation");
    assert!(matches!(invalid, CliError::DeviceUrl(_)));

    let missing_override = resolve_device_url(None, Some(&corrupt_config))
        .expect_err("absent --url should read config.json and report parse error");
    assert!(matches!(
        missing_override,
        CliError::Config(ConfigError::Parse { .. })
    ));
}

#[test]
fn resolve_device_url_ignores_unrelated_shared_config_drift_but_rejects_bad_server_url() {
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
    let resolved = resolve_device_url(None, Some(&drifted))
        .expect("valid server_url should resolve despite unrelated drifted fields");
    assert_eq!(resolved.as_str(), "http://192.168.1.201/");

    let wrong_type = dir.path().join("wrong-type.json");
    fs::write(&wrong_type, r#"{"server_url": 42}"#).expect("wrong-type config should write");
    assert!(matches!(
        resolve_device_url(None, Some(&wrong_type)),
        Err(CliError::Config(ConfigError::Parse { .. }))
    ));

    let non_object = dir.path().join("non-object.json");
    fs::write(&non_object, "[]").expect("non-object config should write");
    assert!(matches!(
        resolve_device_url(None, Some(&non_object)),
        Err(CliError::Config(ConfigError::TopLevelNotObject { .. }))
    ));

    let bad_scheme = dir.path().join("bad-scheme.json");
    fs::write(
        &bad_scheme,
        r#"{"server_url": "ftp://192.168.1.201", "theme": null}"#,
    )
    .expect("bad-scheme config should write");
    assert!(matches!(
        resolve_device_url(None, Some(&bad_scheme)),
        Err(CliError::DeviceUrl(_))
    ));
}

#[test]
fn shows_cached_reading_allowlists_only_device_poll_errors() {
    let url = Url::parse("http://192.168.1.201/measures/current").expect("valid URL");
    let json_err = serde_json::from_str::<Value>("not json").expect_err("invalid json");

    let poll_errors = [
        CliError::Device(DeviceError::NonSuccessStatus {
            url: url.clone(),
            status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
        }),
        CliError::Device(DeviceError::ResponseTooLarge {
            url: url.clone(),
            limit: 1024,
        }),
        CliError::Device(DeviceError::JsonParse {
            url,
            source: json_err,
        }),
    ];
    for error in &poll_errors {
        assert!(
            shows_cached_reading(error),
            "poll error should allow stale fallback: {error:?}"
        );
    }

    let parse_int_err = "bad".parse::<u64>().expect_err("invalid int");
    let client_build_err = reqwest::Client::builder()
        .user_agent("invalid\r\nheader")
        .build()
        .expect_err("CRLF in user-agent must fail client construction");
    let non_poll_errors = [
        CliError::MissingServerUrl,
        CliError::DeviceUrl(DeviceUrl::parse("ftp://192.168.1.201").expect_err("bad scheme")),
        CliError::Config(ConfigError::ConfigDirectoryUnavailable),
        CliError::Device(DeviceError::ClientBuild(client_build_err)),
        CliError::InvalidFetchTimeoutOverride {
            value: "bad".to_owned(),
            source: parse_int_err,
        },
    ];
    for error in &non_poll_errors {
        assert!(
            !shows_cached_reading(error),
            "non-poll error must not fall back to stale cache: {error:?}"
        );
    }
}

#[test]
fn render_waybar_failure_includes_device_url_on_stale_and_offline_on_config_error() {
    let snapshot = SensorSnapshot {
        co2: Some(612.0),
        pm25: Some(7.4),
        ..SensorSnapshot::default()
    };
    let reading = history::Reading::new(UNIX_EPOCH + Duration::from_secs(100), snapshot);
    let now = UNIX_EPOCH + Duration::from_secs(160);
    let device_url = DeviceUrl::parse("http://192.168.1.201").expect("valid URL");
    let poll_error = CliError::Device(DeviceError::NonSuccessStatus {
        url: device_url.measures_endpoint(),
        status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
    });

    let stale_json = render_waybar_failure(
        &poll_error,
        Some(&device_url),
        None,
        Some(CachedReading {
            reading: &reading,
            now,
        }),
    );
    let stale: Value = serde_json::from_str(&stale_json).expect("valid stale JSON");
    assert!(stale["text"].as_str().expect("text").contains("stale"));
    let tooltip = stale["tooltip"].as_str().expect("tooltip");
    assert!(
        tooltip.contains("http://192.168.1.201/"),
        "stale tooltip must include resolved device_url, got: {tooltip}"
    );
    assert!(tooltip.contains("1m ago"), "{tooltip}");

    let config_error = CliError::DeviceUrl(DeviceUrl::parse("http://[::1").expect_err("bad URL"));
    let offline_json = render_waybar_failure(
        &config_error,
        Some(&device_url),
        None,
        Some(CachedReading {
            reading: &reading,
            now,
        }),
    );
    let offline: Value = serde_json::from_str(&offline_json).expect("valid offline JSON");
    assert_eq!(offline["text"], "offline");
    assert_eq!(offline["class"], "error");
}

#[test]
fn record_at_loads_previous_only_for_trend_formats_and_appends_for_waybar() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("history.jsonl");
    let first = SensorSnapshot {
        co2: Some(500.0),
        ..SensorSnapshot::default()
    };
    let second = SensorSnapshot {
        co2: Some(650.0),
        ..SensorSnapshot::default()
    };
    let third = SensorSnapshot {
        co2: Some(720.0),
        ..SensorSnapshot::default()
    };

    assert_eq!(record_at(&path, &first, &OneShotFormat::Json), None);
    assert_eq!(
        record_at(&path, &second, &OneShotFormat::Text { no_color: true }),
        Some(first)
    );
    assert_eq!(
        record_at(&path, &third, &OneShotFormat::Waybar { template: None }),
        None
    );

    let stored = history::load(&path).expect("history should load");
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[2].snapshot.co2, Some(720.0));

    // Unwritable path (a directory) must be silently tolerated.
    assert_eq!(
        record_at(
            dir.path(),
            &third,
            &OneShotFormat::Waybar { template: None }
        ),
        None
    );
}

#[tokio::test]
async fn shows_cached_reading_allows_device_request_errors() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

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

    let base = DeviceUrl::parse(&server.uri()).expect("mock URL should parse");
    let client = FetchSettings::new(Duration::from_millis(15))
        .build_client()
        .expect("client should build");
    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("request should time out");

    assert!(matches!(err, DeviceError::Request { .. }));
    assert!(shows_cached_reading(&CliError::Device(err)));
}
