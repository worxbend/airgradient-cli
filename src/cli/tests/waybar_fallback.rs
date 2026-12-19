//! In-process orchestration tests for Waybar error fallback: poll vs non-poll
//! error classification, stale cache rendering, offline rendering, sanitized
//! error source chains, and stderr diagnostics.

use std::{
    num::NonZeroU64,
    time::{Duration, UNIX_EPOCH},
};

use serde_json::Value;
use tempfile::tempdir;

use crate::{
    config::ConfigError,
    device::{DeviceError, FetchSettings},
    history,
    output::waybar::WaybarTemplate,
    sensors::SensorSnapshot,
};

use super::{
    super::{
        CliError,
        context::LiveSnapshotFetcher,
        resolve::{FetchAction, OneShotFormat},
    },
    harness::{FetchEnvBuilder, StubFetcher, fetch_action, unreachable_fetcher},
};

fn seed_cached_history(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("history.jsonl");
    let snapshot = SensorSnapshot {
        co2: Some(612.0),
        pm25: Some(7.4),
        ..SensorSnapshot::default()
    };
    history::append(
        &path,
        &history::Reading::new(UNIX_EPOCH + Duration::from_secs(100), snapshot),
    )
    .expect("seed history");
    path
}

#[tokio::test]
async fn waybar_falls_back_to_stale_for_poll_errors_with_device_url_and_age() {
    let dir = tempdir().expect("tempdir");
    let history_path = seed_cached_history(&dir);
    let now = UNIX_EPOCH + Duration::from_secs(160);

    let poll_errors: [fn(&crate::device_url::DeviceUrl) -> DeviceError; 3] = [
        |url| DeviceError::NonSuccessStatus {
            url: url.measures_endpoint(),
            status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
        },
        |url| DeviceError::ResponseTooLarge {
            url: url.measures_endpoint(),
            limit: 1024,
        },
        |url| DeviceError::JsonParse {
            url: url.measures_endpoint(),
            source: serde_json::from_str::<Value>("{bad").expect_err("invalid json"),
        },
    ];

    for make_error in poll_errors {
        let out = FetchEnvBuilder::default()
            .with_history(Some(history_path.clone()), None)
            .with_now(now)
            .run_with_fetcher(
                fetch_action(
                    Some("http://192.168.1.201"),
                    None,
                    OneShotFormat::Waybar { template: None },
                ),
                StubFetcher::new(move |_, url| Err(make_error(url))),
            )
            .await;

        out.outcome
            .expect("Waybar failure must still return Ok(())");
        assert!(
            out.stderr.contains("error:"),
            "Waybar must report cause on stderr: {:?}",
            out.stderr
        );
        let stale: Value = serde_json::from_str(out.stdout.trim()).expect("valid stale JSON");
        assert!(
            stale["text"].as_str().expect("text").contains("stale"),
            "{stale}"
        );
        let tooltip = stale["tooltip"].as_str().expect("tooltip");
        assert!(
            tooltip.contains("http://192.168.1.201/"),
            "stale tooltip must include resolved device_url, got: {tooltip}"
        );
        assert!(tooltip.contains("1m ago"), "{tooltip}");
    }
}

#[tokio::test]
async fn waybar_renders_offline_for_non_poll_setup_config_and_client_errors() {
    let dir = tempdir().expect("tempdir");
    let history_path = seed_cached_history(&dir);
    let now = UNIX_EPOCH + Duration::from_secs(160);

    // Invalid --url override
    let bad_url = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_now(now)
        .run_with_fetcher(
            fetch_action(
                Some("ftp://192.168.1.201"),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            unreachable_fetcher(),
        )
        .await;
    bad_url.outcome.expect("waybar exits 0 on bad URL");
    let json: Value = serde_json::from_str(bad_url.stdout.trim()).expect("valid JSON");
    assert_eq!(json["text"], "offline");
    assert_eq!(json["class"], "error");

    // Missing server_url in config
    let empty_config = dir.path().join("empty.json");
    std::fs::write(&empty_config, "{}").expect("write empty config");
    let missing_url = FetchEnvBuilder::default()
        .with_history(Some(history_path.clone()), None)
        .with_now(now)
        .run_with_fetcher(
            fetch_action(
                None,
                Some(empty_config),
                OneShotFormat::Waybar { template: None },
            ),
            unreachable_fetcher(),
        )
        .await;
    missing_url.outcome.expect("waybar exits 0 on missing URL");
    let json: Value = serde_json::from_str(missing_url.stdout.trim()).expect("valid JSON");
    assert_eq!(json["text"], "offline");
    assert_eq!(json["class"], "error");

    // Invalid and non-UTF-8 fetch timeout overrides
    let parse_int_err = "0".parse::<NonZeroU64>().expect_err("zero is invalid");
    for env_err in [
        CliError::InvalidFetchTimeoutOverride {
            value: "0".to_owned(),
            source: parse_int_err,
        },
        CliError::NonUtf8FetchTimeoutOverride {
            value: "bad\u{fffd}".to_owned(),
        },
        CliError::Config(ConfigError::ConfigDirectoryUnavailable),
    ] {
        let out = FetchEnvBuilder::default()
            .with_history(Some(history_path.clone()), None)
            .with_now(now)
            .with_fetch_settings(Err(env_err))
            .run_with_fetcher(
                fetch_action(
                    Some("http://192.168.1.201"),
                    None,
                    OneShotFormat::Waybar { template: None },
                ),
                unreachable_fetcher(),
            )
            .await;
        out.outcome.expect("waybar exits 0 on env/config error");
        let json: Value = serde_json::from_str(out.stdout.trim()).expect("valid JSON");
        assert_eq!(json["text"], "offline");
        assert_eq!(json["class"], "error");
    }

    // HTTP client build failure (not a poll failure)
    let client_build = FetchEnvBuilder::default()
        .with_history(Some(history_path), None)
        .with_now(now)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            StubFetcher::new(|_, _| {
                let err = reqwest::Client::builder()
                    .user_agent("invalid\r\nheader")
                    .build()
                    .expect_err("CRLF user-agent must fail");
                Err(DeviceError::ClientBuild(err))
            }),
        )
        .await;
    client_build
        .outcome
        .expect("waybar exits 0 on ClientBuild error");
    let json: Value = serde_json::from_str(client_build.stdout.trim()).expect("valid JSON");
    assert_eq!(json["text"], "offline");
    assert_eq!(json["class"], "error");
}

#[tokio::test]
async fn waybar_failure_includes_sanitized_error_source_chains_and_template() {
    let dir = tempdir().expect("tempdir");
    let history_path = seed_cached_history(&dir);
    let now = UNIX_EPOCH + Duration::from_secs(160);

    let json_source = serde_json::from_str::<Value>("{bad").expect_err("invalid json");
    let source_text = json_source.to_string();
    let template = WaybarTemplate::parse("CO2={co2}").expect("valid template");
    let stale_out = FetchEnvBuilder::default()
        .with_history(Some(history_path), None)
        .with_now(now)
        .run_with_fetcher(
            FetchAction {
                url_override: Some("http://192.168.1.201".to_owned()),
                config_path: None,
                format: OneShotFormat::Waybar {
                    template: Some(template),
                },
                verbose: 1,
            },
            StubFetcher::new(move |_, url| {
                Err(DeviceError::JsonParse {
                    url: url.measures_endpoint(),
                    source: serde_json::from_str::<Value>("{bad").expect_err("invalid json"),
                })
            }),
        )
        .await;
    stale_out.outcome.expect("waybar exits 0");
    assert!(
        stale_out.stderr.contains("caused by:"),
        "verbose=1 should include source chain on stderr: {:?}",
        stale_out.stderr
    );
    let stale: Value = serde_json::from_str(stale_out.stdout.trim()).expect("valid stale JSON");
    assert_eq!(stale["text"], "CO2=612 ppm · stale");
    let stale_tooltip = stale["tooltip"].as_str().expect("stale tooltip");
    assert!(
        stale_tooltip.contains("failed to parse AirGradient measurements JSON"),
        "{stale_tooltip}"
    );
    assert!(
        stale_tooltip.contains(&source_text),
        "stale tooltip should include serde_json source cause `{source_text}`, got: {stale_tooltip}"
    );

    let offline_out = FetchEnvBuilder::default()
        .run_with_fetcher(
            fetch_action(
                Some("http://\x1b]52;c;SGVsbG8=\x07\u{009b}31m[::1"),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            unreachable_fetcher(),
        )
        .await;
    offline_out.outcome.expect("waybar exits 0");
    let offline: Value =
        serde_json::from_str(offline_out.stdout.trim()).expect("valid offline JSON");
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

#[tokio::test]
async fn waybar_falls_back_to_stale_on_live_device_request_timeout() {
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

    let dir = tempdir().expect("tempdir");
    let history_path = seed_cached_history(&dir);

    let out = FetchEnvBuilder::default()
        .with_history(Some(history_path), None)
        .with_now(UNIX_EPOCH + Duration::from_secs(160))
        .with_fetch_settings(Ok(FetchSettings::new(Duration::from_millis(15))))
        .run_with_fetcher(
            fetch_action(
                Some(&server.uri()),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            LiveSnapshotFetcher,
        )
        .await;

    out.outcome
        .expect("Waybar timeout should render stale and exit 0");
    let stale: Value = serde_json::from_str(out.stdout.trim()).expect("valid stale JSON");
    assert!(
        stale["text"].as_str().expect("text").contains("stale"),
        "expected stale fallback on DeviceError::Request timeout, got: {stale}"
    );
}
