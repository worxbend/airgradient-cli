//! Unit tests for one-shot URL resolution, output formatting, cached Waybar
//! fallback policy, and reading-history seams.

use std::{
    fs,
    num::NonZeroU64,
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
    output::waybar::WaybarTemplate,
    sensors::SensorSnapshot,
};

use super::super::{
    CliError,
    fetch::{
        CachedReading, FetchedReading, append_reading, format_fetched, latest_reading_at,
        previous_and_record, render_waybar_failure, resolve_device_url, shows_cached_reading,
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

    let parse_int_err = "0".parse::<NonZeroU64>().expect_err("zero is invalid");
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
            value: "0".to_owned(),
            source: parse_int_err,
        },
        CliError::NonUtf8FetchTimeoutOverride {
            value: "bad\u{fffd}".to_owned(),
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
fn render_waybar_failure_includes_sanitized_error_source_chains() {
    let snapshot = SensorSnapshot {
        co2: Some(612.0),
        pm25: Some(7.4),
        ..SensorSnapshot::default()
    };
    let reading = history::Reading::new(UNIX_EPOCH + Duration::from_secs(100), snapshot);
    let now = UNIX_EPOCH + Duration::from_secs(160);
    let device_url = DeviceUrl::parse("http://192.168.1.201").expect("valid URL");

    let json_source = serde_json::from_str::<Value>("{bad").expect_err("invalid json");
    let source_text = json_source.to_string();
    let parse_error = CliError::Device(DeviceError::JsonParse {
        url: device_url.measures_endpoint(),
        source: json_source,
    });
    let stale_json = render_waybar_failure(
        &parse_error,
        Some(&device_url),
        None,
        Some(CachedReading {
            reading: &reading,
            now,
        }),
    );
    let stale: Value = serde_json::from_str(&stale_json).expect("valid stale JSON");
    let stale_tooltip = stale["tooltip"].as_str().expect("stale tooltip");
    assert!(
        stale_tooltip.contains("failed to parse AirGradient measurements JSON"),
        "{stale_tooltip}"
    );
    assert!(
        stale_tooltip.contains(&source_text),
        "stale tooltip should include serde_json source cause `{source_text}`, got: {stale_tooltip}"
    );

    let url_error = CliError::DeviceUrl(
        DeviceUrl::parse("http://\x1b]52;c;SGVsbG8=\x07\u{009b}31m[::1").expect_err("bad URL"),
    );
    let offline_json = render_waybar_failure(&url_error, None, None, None);
    let offline: Value = serde_json::from_str(&offline_json).expect("valid offline JSON");
    let offline_tooltip = offline["tooltip"].as_str().expect("offline tooltip");
    assert!(
        offline_tooltip.contains("invalid device URL"),
        "{offline_tooltip}"
    );
    assert!(
        offline_tooltip.contains("invalid IPv6 address")
            || offline_tooltip.contains("invalid domain character"),
        "offline tooltip should include url::ParseError source cause, got: {offline_tooltip}"
    );
    assert!(
        !offline_tooltip.contains('\x1b')
            && !offline_tooltip.contains('\x07')
            && !offline_tooltip.contains('\u{009b}')
            && !offline_tooltip.contains("SGVsbG8="),
        "offline tooltip leaked terminal escape payload: {offline_tooltip:?}"
    );
}

#[test]
fn format_fetched_renders_text_json_and_waybar_modes() {
    let fetched = FetchedReading {
        snapshot: SensorSnapshot {
            co2: Some(900.0),
            pm25: Some(7.4),
            ..SensorSnapshot::default()
        },
        previous: Some(SensorSnapshot {
            co2: Some(600.0),
            pm25: Some(7.4),
            ..SensorSnapshot::default()
        }),
        device_url: DeviceUrl::parse("http://192.168.1.201").expect("valid URL"),
        fetch_duration: Duration::from_millis(42),
    };

    let colored = format_fetched(&OneShotFormat::Text { no_color: false }, &fetched, true)
        .expect("colored text should format");
    assert!(colored.ends_with('\n'));
    assert!(
        colored.contains('\x1b'),
        "expected ANSI escapes: {colored:?}"
    );
    assert!(colored.contains("CO2"));

    let plain = format_fetched(&OneShotFormat::Text { no_color: false }, &fetched, false)
        .expect("plain text should format");
    assert!(plain.ends_with('\n'));
    assert!(
        !plain.contains('\x1b'),
        "unexpected ANSI escapes: {plain:?}"
    );

    let flag_disabled = format_fetched(&OneShotFormat::Text { no_color: true }, &fetched, true)
        .expect("no_color flag should suppress ANSI even when color enabled");
    assert!(!flag_disabled.contains('\x1b'));

    let json_text =
        format_fetched(&OneShotFormat::Json, &fetched, true).expect("json should format");
    assert!(json_text.ends_with('\n'));
    let json: Value = serde_json::from_str(&json_text).expect("valid JSON");
    assert_eq!(json["device_url"], "http://192.168.1.201/");
    assert_eq!(json["fetch_duration_ms"], 42);
    let co2 = json["metrics"]
        .as_array()
        .expect("metrics")
        .iter()
        .find(|metric| metric["key"] == "co2")
        .expect("co2 metric");
    assert_eq!(co2["trend"], "up");

    let waybar_default = format_fetched(&OneShotFormat::Waybar { template: None }, &fetched, false)
        .expect("default waybar should format");
    assert!(waybar_default.ends_with('\n'));
    assert_eq!(waybar_default.trim_end().lines().count(), 1);
    let waybar: Value = serde_json::from_str(waybar_default.trim()).expect("valid waybar JSON");
    assert!(
        waybar["text"]
            .as_str()
            .expect("text")
            .contains("CO2 900 ppm")
    );

    let template = WaybarTemplate::parse("CO2={co2}").expect("valid template");
    let waybar_custom = format_fetched(
        &OneShotFormat::Waybar {
            template: Some(template),
        },
        &fetched,
        false,
    )
    .expect("custom waybar should format");
    assert!(waybar_custom.ends_with('\n'));
    let custom: Value = serde_json::from_str(waybar_custom.trim()).expect("valid waybar JSON");
    assert_eq!(custom["text"], "CO2=900 ppm");
}

#[test]
fn previous_and_record_separates_query_from_append_and_honors_read_only_opt_out() {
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

    assert_eq!(
        previous_and_record(Some(&path), Some(&path), &first, &OneShotFormat::Json),
        None
    );
    assert_eq!(
        previous_and_record(
            Some(&path),
            Some(&path),
            &second,
            &OneShotFormat::Text { no_color: true },
        ),
        Some(first)
    );
    assert_eq!(
        previous_and_record(
            Some(&path),
            Some(&path),
            &third,
            &OneShotFormat::Waybar { template: None },
        ),
        None
    );

    let stored = history::load(&path).expect("history should load");
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[2].snapshot.co2, Some(720.0));

    // Read-only opt-out (`record_path = None`) still reads prior trends from an
    // existing history file without appending new entries.
    let fourth = SensorSnapshot {
        co2: Some(810.0),
        ..SensorSnapshot::default()
    };
    assert_eq!(
        previous_and_record(Some(&path), None, &fourth, &OneShotFormat::Json),
        Some(third.clone())
    );
    assert_eq!(
        previous_and_record(
            Some(&path),
            None,
            &fourth,
            &OneShotFormat::Text { no_color: true },
        ),
        Some(third.clone())
    );
    assert_eq!(
        previous_and_record(
            Some(&path),
            None,
            &fourth,
            &OneShotFormat::Waybar { template: None },
        ),
        None
    );
    assert_eq!(
        history::load(&path)
            .expect("history should remain unchanged")
            .len(),
        3
    );

    // Opt-out with a non-existent history file must not create parent dirs.
    let missing_dir = dir.path().join("uncreated-dir");
    let missing_file = missing_dir.join("history.jsonl");
    assert_eq!(
        previous_and_record(Some(&missing_file), None, &fourth, &OneShotFormat::Json),
        None
    );
    assert!(!missing_dir.exists());

    // Unwritable path (a directory) is tolerated for both read and append.
    assert!(latest_reading_at(dir.path()).is_none());
    append_reading(dir.path(), &third);
}

#[test]
fn previous_and_record_skips_empty_snapshots_and_latest_reading_skips_trailing_empty_lines() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("history.jsonl");
    let valid = SensorSnapshot {
        co2: Some(612.0),
        ..SensorSnapshot::default()
    };
    let all_empty = SensorSnapshot::default();
    let all_invalid = SensorSnapshot {
        aqi: Some(-1.0),
        co2: Some(50_000.0),
        ..SensorSnapshot::default()
    };

    assert_eq!(
        previous_and_record(Some(&path), Some(&path), &valid, &OneShotFormat::Json),
        None
    );
    for empty in [&all_empty, &all_invalid] {
        assert_eq!(
            previous_and_record(Some(&path), Some(&path), empty, &OneShotFormat::Json),
            Some(valid.clone())
        );
    }
    assert_eq!(history::load(&path).expect("history loads").len(), 1);

    // Pre-existing empty line at the tail must not shadow the last good entry.
    history::append(
        &path,
        &history::Reading::new(UNIX_EPOCH + Duration::from_secs(200), all_empty),
    )
    .expect("empty entry appends");
    assert_eq!(
        latest_reading_at(&path).map(|reading| reading.snapshot),
        Some(valid)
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
