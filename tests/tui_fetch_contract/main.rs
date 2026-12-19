//! End-to-end PTY fetch-lifecycle contract tests for `--tui`.
//!
//! Exercises the compiled binary against a local HTTP `/measures/current` test
//! server inside a real PTY, verifying rendered sensor readings on success,
//! visible error / `--` missing placeholders (never fresh zeros) on HTTP 503
//! failure, manual and scheduled refreshes, and CLI precedence over config.

#[path = "../common/mod.rs"]
mod common;
mod harness;

use std::{error::Error, thread};

use airgradient_cli::{
    sensors::{self, SensorSnapshot},
    tui::runtime::TUI_TEST_REFRESH_INTERVAL_MS_ENV,
};
use harness::{
    INTERVAL_REFRESH_TIMEOUT, NO_EARLY_INTERVAL_REFRESH_OBSERVATION, PRODUCTION_REFRESH_SECS,
    STARTUP_TIMEOUT, ServerResponse, TEST_REFRESH_INTERVAL_MS, TestConfig, TestServer,
    assert_completed_cleanly, run_tui_until, run_tui_until_with_env, strip_ansi_csi,
};

#[test]
fn tui_startup_success_requests_current_measures_endpoint() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(ServerResponse::Success)?;
    let server_uri = server.uri();
    let config = TestConfig::missing();

    let result = run_tui_until(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &server_uri,
            "--refresh",
            "3600",
        ],
        |tui| {
            assert!(
                server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not request /measures/current; observed paths: {:?}",
                server.paths()
            );
            assert!(
                tui.wait_for_output(b"612", STARTUP_TIMEOUT),
                "TUI did not render fetched CO2 reading 612; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            assert!(
                tui.wait_for_output(b"7.4", STARTUP_TIMEOUT),
                "TUI did not render fetched PM2.5 reading 7.4; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            tui.press_q();
        },
    );

    let _ = assert_completed_cleanly(result);
    Ok(())
}

#[test]
fn tui_startup_failure_still_requests_current_measures_endpoint() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(ServerResponse::Failure)?;
    let server_uri = server.uri();
    let config = TestConfig::missing();

    let result = run_tui_until(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &server_uri,
            "--refresh",
            "3600",
        ],
        |tui| {
            assert!(
                server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not request /measures/current for failed startup fetch; observed paths: {:?}",
                server.paths()
            );
            assert!(
                tui.wait_for_output(b"Current Error", STARTUP_TIMEOUT),
                "TUI did not render Current Error panel on HTTP 503; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            assert!(
                tui.wait_for_output(b"503", STARTUP_TIMEOUT),
                "TUI did not surface HTTP 503 status in failure UI; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            assert!(
                tui.wait_for_output(b"--", STARTUP_TIMEOUT),
                "TUI did not render missing-value placeholder '--' on HTTP 503; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            tui.press_q();
        },
    );

    if let Some((output, bounds)) = assert_completed_cleanly(result) {
        let screen = strip_ansi_csi(&output[bounds.enter..bounds.leave]);
        assert!(
            screen.contains("503") && screen.contains("--"),
            "failed startup frame missing 503 error or '--' placeholder:\n{screen}"
        );
        let zero_markers = fabricated_zero_markers();
        assert!(
            zero_markers.iter().any(|marker| marker == "0.0 C"),
            "zero-marker guard should derive the real temperature unit '0.0 C': {zero_markers:?}"
        );
        for fabricated_zero in zero_markers {
            assert!(
                !screen.contains(&fabricated_zero),
                "failed startup fetch must never fabricate {fabricated_zero:?}:\n{screen}"
            );
        }
    }
    Ok(())
}

fn fabricated_zero_markers() -> Vec<String> {
    let all_zeros = SensorSnapshot {
        aqi: Some(0.0),
        co2: Some(0.0),
        pm25: Some(0.0),
        pm1: Some(0.0),
        pm10: Some(0.0),
        pm03_count: Some(0.0),
        tvoc: Some(0.0),
        nox: Some(0.0),
        temperature_c: Some(0.0),
        humidity: Some(0.0),
    };
    let mut markers = Vec::new();
    for metric in sensors::metrics(&all_zeros, None).iter() {
        let marker = if metric.unit.is_empty() {
            format!("{} {}", metric.label, metric.reading_text())
        } else {
            metric.reading_text()
        };
        if !markers.contains(&marker) {
            markers.push(marker);
        }
    }
    markers
}

#[test]
fn tui_manual_refresh_requests_current_measures_endpoint_again() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(ServerResponse::Success)?;
    let server_uri = server.uri();
    let config = TestConfig::missing();

    let result = run_tui_until(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &server_uri,
            "--refresh",
            "3600",
        ],
        |tui| {
            assert!(
                server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not perform the initial fetch; observed paths: {:?}",
                server.paths()
            );

            tui.write_all(b"r");

            assert!(
                server.wait_for_current_count(2, STARTUP_TIMEOUT),
                "manual refresh did not request /measures/current again; observed paths: {:?}",
                server.paths()
            );
            tui.press_q();
        },
    );

    let _ = assert_completed_cleanly(result);
    Ok(())
}

#[test]
fn tui_interval_refresh_requests_current_measures_endpoint_again() -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(ServerResponse::Success)?;
    let server_uri = server.uri();
    let config = TestConfig::missing();

    let result = run_tui_until_with_env(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &server_uri,
            "--refresh",
            PRODUCTION_REFRESH_SECS,
        ],
        &[(TUI_TEST_REFRESH_INTERVAL_MS_ENV, TEST_REFRESH_INTERVAL_MS)],
        |tui| {
            assert!(
                server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not perform the initial fetch; observed paths: {:?}",
                server.paths()
            );

            assert!(
                server.wait_for_current_count(2, INTERVAL_REFRESH_TIMEOUT),
                "interval refresh did not request /measures/current again without manual input; observed paths: {:?}",
                server.paths()
            );
            tui.press_q();
        },
    );

    let _ = assert_completed_cleanly(result);
    Ok(())
}

#[test]
fn unsupported_tui_interval_refresh_hook_values_do_not_trigger_early_second_request()
-> Result<(), Box<dyn Error>> {
    // Exhaustive parser/boundary coverage lives in `src/tui/runtime/tests/schedule.rs`;
    // here we exercise two representative PTY boundaries (just below the 100ms
    // floor and above the 1h production interval).
    for hook_value in ["99", "3600001"] {
        assert_tui_refresh_hook_value_does_not_trigger_early_second_request(hook_value)?;
    }

    Ok(())
}

#[test]
fn tui_cli_url_and_refresh_overrides_take_precedence_over_config() -> Result<(), Box<dyn Error>> {
    let configured_server = TestServer::start(ServerResponse::Success)?;
    let override_server = TestServer::start(ServerResponse::Success)?;
    let configured_uri = configured_server.uri();
    let override_uri = override_server.uri();
    let config = TestConfig::with_server_url_and_refresh(&configured_uri, 5)?;

    let result = run_tui_until(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &override_uri,
            "--refresh",
            "3600",
        ],
        |tui| {
            assert!(
                override_server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not request the CLI --url server; observed override paths: {:?}",
                override_server.paths()
            );
            assert!(
                tui.wait_for_output(b"1h", STARTUP_TIMEOUT),
                "TUI did not render the CLI --refresh 3600 (1h) override; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            assert_eq!(
                override_server.current_count(),
                1,
                "config refresh interval was used despite a CLI --refresh override"
            );
            assert_eq!(
                configured_server.current_count(),
                0,
                "config-file server was requested while the CLI --url override was active"
            );
            tui.press_q();
        },
    );

    if let Some((output, _)) = assert_completed_cleanly(result) {
        assert!(
            String::from_utf8_lossy(&output).contains("1h"),
            "TUI did not render the CLI --refresh override; output:\n{}",
            String::from_utf8_lossy(&output)
        );
    }
    Ok(())
}

fn assert_tui_refresh_hook_value_does_not_trigger_early_second_request(
    hook_value: &str,
) -> Result<(), Box<dyn Error>> {
    let server = TestServer::start(ServerResponse::Success)?;
    let server_uri = server.uri();
    let config = TestConfig::missing();

    let result = run_tui_until_with_env(
        &[
            "--config",
            config.path_str(),
            "--tui",
            "--url",
            &server_uri,
            "--refresh",
            PRODUCTION_REFRESH_SECS,
        ],
        &[(TUI_TEST_REFRESH_INTERVAL_MS_ENV, hook_value)],
        |tui| {
            assert!(
                server.wait_for_current_count(1, STARTUP_TIMEOUT),
                "TUI did not perform the initial fetch with hook value {hook_value:?}; observed paths: {:?}",
                server.paths()
            );
            assert!(
                tui.wait_for_output(b"1h", STARTUP_TIMEOUT),
                "TUI did not render the production refresh interval with hook value {hook_value:?}; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );

            thread::sleep(NO_EARLY_INTERVAL_REFRESH_OBSERVATION);

            assert_eq!(
                server.current_count(),
                1,
                "hook value {hook_value:?} caused an early second /measures/current request; observed paths: {:?}",
                server.paths()
            );
            assert!(
                server
                    .paths()
                    .iter()
                    .all(|path| path == "/measures/current"),
                "TUI requested an unexpected path with hook value {hook_value:?}; observed paths: {:?}",
                server.paths()
            );
            tui.press_q();
        },
    );

    let _ = assert_completed_cleanly(result);
    Ok(())
}
