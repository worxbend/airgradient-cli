//! Unit tests for CLI flag resolution, environment seams, URL resolution,
//! history recording policy, and Waybar failure fallback.

use std::{
    ffi::OsStr,
    fs,
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

use clap::Parser;
use serde_json::Value;
use tempfile::tempdir;
use url::Url;

use crate::{
    config::ConfigError,
    device::{DeviceError, FetchSettings},
    device_url::DeviceUrl,
    history,
    output::waybar::{WaybarFormatError, WaybarTemplate},
    sensors::SensorSnapshot,
};

use super::{
    Cli, CliError, ConfigCommand,
    env::{fetch_settings_from, recording_path_from},
    fetch::{
        CachedReading, record_at, render_waybar_failure, resolve_device_url, shows_cached_reading,
    },
    resolve::{CliAction, FetchAction, OneShotFormat, TuiAction, resolve_action},
};

fn parse_cli(args: &[&str]) -> Cli {
    let mut argv = vec!["airgradient-cli"];
    argv.extend_from_slice(args);
    Cli::try_parse_from(argv).expect("test CLI args should parse")
}

#[test]
fn recording_path_opt_out_stops_recording_even_when_empty_value() {
    let path = PathBuf::from("/tmp/airgradient-cli/history.jsonl");

    assert_eq!(recording_path_from(Some(path.clone()), None), Some(path));
    assert_eq!(
        recording_path_from(
            Some(PathBuf::from("/tmp/airgradient-cli/history.jsonl")),
            Some(OsStr::new("1")),
        ),
        None
    );
    assert_eq!(
        recording_path_from(
            Some(PathBuf::from("/tmp/airgradient-cli/history.jsonl")),
            Some(OsStr::new("")),
        ),
        None
    );
    assert_eq!(recording_path_from(None, None), None);
}

#[test]
fn fetch_settings_from_parses_default_valid_and_invalid_overrides() {
    assert_eq!(
        fetch_settings_from(None).expect("unset override should use default"),
        FetchSettings::default()
    );
    assert_eq!(
        fetch_settings_from(Some("250")).expect("numeric override should parse"),
        FetchSettings::new(Duration::from_millis(250))
    );

    for invalid in ["", "abc", "-10"] {
        let err = fetch_settings_from(Some(invalid)).expect_err("invalid timeout should fail");
        assert!(
            matches!(err, CliError::InvalidFetchTimeoutOverride { ref value, .. } if value == invalid),
            "input={invalid:?}, got {err:?}"
        );
    }
}

#[test]
fn resolve_action_builds_typed_actions_for_valid_invocations() {
    assert_eq!(
        resolve_action(parse_cli(&[])).expect("default fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Text { no_color: false },
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["--no-color", "--url", "192.168.1.10"]))
            .expect("text fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: Some("192.168.1.10".to_owned()),
            config_path: None,
            format: OneShotFormat::Text { no_color: true },
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["fetch", "--json"])).expect("json fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Json,
        })
    );

    let expected_template = WaybarTemplate::parse("{aqi}").expect("valid template");
    assert_eq!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{aqi}",
            "fetch",
            "--waybar-format",
            "{aqi}",
        ]))
        .expect("matching duplicate templates should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Waybar {
                template: Some(expected_template),
            },
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&[
            "--tui",
            "--refresh",
            "15",
            "--url",
            "airgradient.local",
            "--theme",
            "nord",
        ]))
        .expect("tui action should resolve"),
        CliAction::Tui(TuiAction {
            config_path: None,
            url_override: Some("airgradient.local".to_owned()),
            refresh_override_secs: Some(15),
            theme_override: Some("nord".to_owned()),
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["config", "path"])).expect("config path should resolve"),
        CliAction::Config {
            command: ConfigCommand::Path,
            config_path: None,
        }
    );
    assert_eq!(
        resolve_action(parse_cli(&["themes"])).expect("themes should resolve"),
        CliAction::Themes
    );
}

#[test]
fn resolve_action_checks_mode_and_subcommand_conflicts_before_parsing_waybar_format() {
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--tui",
            "--waybar",
            "--waybar-format",
            "{bad}"
        ])),
        Err(CliError::WaybarUnsupportedForTui)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--tui", "--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--tui", "fetch", "--waybar-format", "{bad}"])),
        Err(CliError::SubcommandUnsupportedWithTui)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{bad}",
            "config",
            "show",
        ])),
        Err(CliError::WaybarUnsupportedForConfig)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}", "config", "show"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{bad}",
            "themes",
        ])),
        Err(CliError::WaybarUnsupportedForThemes)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}", "themes"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--json",
            "--waybar",
            "--waybar-format",
            "{bad}",
        ])),
        Err(CliError::WaybarConflictsWithJson)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{aqi}",
            "fetch",
            "--waybar-format",
            "{co2}",
        ])),
        Err(CliError::WaybarFormatConflict)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar", "--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormat(WaybarFormatError::UnknownPlaceholder(name))) if name == "bad"
    ));
}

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
    let non_poll_errors = [
        CliError::MissingServerUrl,
        CliError::DeviceUrl(DeviceUrl::parse("ftp://192.168.1.201").expect_err("bad scheme")),
        CliError::Config(ConfigError::ConfigDirectoryUnavailable),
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
        .client()
        .expect("client should build");
    let err = crate::device::fetch_current_measures_with_client(&client, &base)
        .await
        .expect_err("request should time out");

    assert!(matches!(err, DeviceError::Request { .. }));
    assert!(shows_cached_reading(&CliError::Device(err)));
}
