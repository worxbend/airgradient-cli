//! Dashboard state rendering tests: missing config, initial/refresh/retry
//! lifecycles, populated readings, error retention, and wide summary cards.

use std::time::Duration;

use airgradient_cli::sensors::SensorSnapshot;

use crate::helpers::{
    app, assert_nonblank, device_url, fixed_now, populated_snapshot, render, render_at,
    snapshot_with_aqi,
};

#[test]
fn renders_useful_dashboard_without_configured_url() {
    let output = render(&app(None));

    assert_nonblank(&output);
    assert!(output.output.contains("AirGradient"));
    assert!(output.output.contains("no device URL configured"));
    assert!(output.output.contains("missing config"));
    assert!(output.output.contains("--"));
    assert!(output.output.contains("r refresh"));
}

#[test]
fn renders_missing_config_without_pending_fetch_status() {
    let mut app = app(None);
    app.begin_fetch();

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("missing config"));
    assert!(!output.output.contains("fetching"));
    assert!(!output.output.contains("refreshing"));
    assert!(output.output.contains("Set a device URL"));
}

#[test]
fn renders_initial_fetching_status_without_snapshot() {
    let mut app = app(Some(device_url()));
    app.begin_fetch();

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("fetching"));
    assert!(
        output
            .output
            .contains("Fetching the first air quality reading.")
    );
    assert!(output.output.contains("--"));
    assert!(!output.output.contains("fetch failed"));
}

#[test]
fn renders_refreshing_status_while_preserving_previous_success() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );
    app.begin_fetch();

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("refreshing"));
    assert!(
        output
            .output
            .contains("Refreshing; showing the latest successful reading.")
    );
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
    assert!(output.output.contains("CO2"));
    assert!(output.output.contains("612"));
    assert!(!output.output.contains("waiting for first fetch"));
}

#[test]
fn renders_populated_snapshot() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("AirGradient"));
    assert!(output.output.contains("http://192.168.1.201"));
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
    assert!(output.output.contains("CO2"));
    assert!(output.output.contains("612"));
    assert!(output.output.contains("PM2.5"));
    assert!(output.output.contains("7.4"));
}

#[test]
fn renders_wide_dashboard_with_summary_groups_and_interval_controls() {
    let mut app = app(Some(device_url()));
    for aqi in [32.0, 38.0, 45.0, 42.0] {
        app.finish_fetch_success(
            snapshot_with_aqi(aqi),
            Duration::from_millis(125),
            fixed_now(),
        );
    }

    let output = render_at(&app, 120, 40);

    assert_nonblank(&output);
    assert!(output.output.contains("Air Monitor"));
    assert!(output.output.contains("Last updated:"));
    assert!(output.output.contains("Server URL:"));
    assert!(output.output.contains("Air Quality Index"));
    assert!(output.output.contains("Temperature"));
    assert!(output.output.contains("Humidity"));
    assert!(output.output.contains("CO₂"));
    assert!(output.output.contains("TVOC"));
    assert!(output.output.contains("NOx"));
    assert!(output.output.contains("PM₀"));
    assert!(output.output.contains("PM₁"));
    assert!(output.output.contains("PM₂"));
    assert!(output.output.contains("Latest measurements loaded."));
    assert!(output.output.contains("+/- interval"));
}

#[test]
fn renders_active_error_without_dropping_previous_successful_snapshot() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("fetch failed"));
    assert!(output.output.contains("Current Error"));
    assert!(output.output.contains("request timed out"));
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
    assert!(output.output.contains("CO2"));
    assert!(output.output.contains("612"));
}

#[test]
fn renders_retry_after_initial_failure_without_stale_completed_failure_status() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));
    app.begin_fetch();

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("retrying"));
    assert!(output.output.contains("Retrying After Error"));
    assert!(output.output.contains("Retrying now; previous error:"));
    assert!(output.output.contains("request timed out"));
    assert!(
        output
            .output
            .contains("Retrying after a fetch failure; waiting for first successful reading.")
    );
    assert!(output.output.contains("--"));
    assert!(!output.output.contains("fetch failed"));
    assert!(!output.output.contains("Current Error"));
    assert!(
        !output
            .output
            .contains("Fetching the first air quality reading.")
    );
}

#[test]
fn renders_retry_after_failure_with_retained_last_success() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));
    app.begin_fetch();

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("retrying"));
    assert!(output.output.contains("Retrying After Error"));
    assert!(output.output.contains("request timed out"));
    assert!(
        output
            .output
            .contains("Retrying after a fetch failure; showing the latest successful reading.")
    );
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
    assert!(output.output.contains("CO2"));
    assert!(output.output.contains("612"));
    assert!(!output.output.contains("fetch failed"));
    assert!(
        !output
            .output
            .contains("Refreshing; showing the latest successful reading.")
    );
}

#[test]
fn renders_latest_failure_after_retry_as_completed_failure() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));
    app.begin_fetch();
    app.finish_fetch_failure("connection refused", Duration::from_millis(75));

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("fetch failed"));
    assert!(output.output.contains("Current Error"));
    assert!(output.output.contains("connection refused"));
    assert!(!output.output.contains("Retrying After Error"));
    assert!(!output.output.contains("request timed out"));
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
}

#[test]
fn renders_all_missing_metric_values_after_success() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        SensorSnapshot::default(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render(&app);

    assert_nonblank(&output);
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("--"));
    assert!(output.output.contains("Unknown"));
    assert!(output.output.contains("CO2"));
    assert!(output.output.contains("PM2.5"));
    assert!(output.output.contains("Humidity"));
}

#[test]
fn wide_dashboard_comfort_cards_report_the_measured_status() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        SensorSnapshot {
            temperature_c: Some(4.0),
            humidity: Some(91.0),
            ..populated_snapshot()
        },
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 120, 40);

    assert!(!output.output.contains("Warm"), "{}", output.output);
    assert!(!output.output.contains("Comfortable"), "{}", output.output);
    assert!(output.output.contains("Elevated"), "{}", output.output);
    assert!(output.output.contains("Unhealthy"), "{}", output.output);
}

#[test]
fn first_fetch_failure_does_not_claim_to_retain_measurements() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_failure("connection refused", Duration::from_millis(75));
    for fetching in [false, true] {
        app.is_fetching = fetching;
        let rendered = render_at(&app, 120, 40);
        assert!(rendered.output.contains("No successful measurements yet."));
        assert!(!rendered.output.contains("measurements retained"));
        assert!(!rendered.output.contains("Latest measurements loaded"));
    }
}
