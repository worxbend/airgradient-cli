//! Compact, minimum-size (36x20), below-minimum, zero-sized, and margin/gutter
//! layout tests for the TUI dashboard.

use std::time::Duration;

use airgradient_cli::{device_url::DeviceUrl, tui::theme};

use crate::helpers::{
    app, assert_any_line_contains, assert_nonblank, assert_region_contains, assert_region_excludes,
    device_url, fixed_now, populated_snapshot, render_at,
};

#[test]
fn renders_requested_compact_sizes_without_panics() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    for (width, height) in [(60, 20), (80, 24), (36, 20)] {
        let output = render_at(&app, width, height);
        let width = usize::from(width);
        let height = usize::from(height);

        assert_nonblank(&output);
        assert_region_contains(&output, "top bar", 0, 0, width, 3, "AirGradient");
        if width >= 60 {
            assert_region_contains(&output, "top bar", 0, 0, width, 3, "refresh");
        }

        assert_region_contains(&output, "AQI panel", 0, 3, width, 7, "Air Quality");
        assert_region_contains(&output, "AQI panel", 0, 3, width, 7, "AQI");
        assert_region_contains(&output, "AQI panel", 0, 3, width, 7, "42");
        assert_region_contains(
            &output,
            "AQI panel",
            0,
            3,
            width,
            7,
            "Latest air quality reading.",
        );

        assert_region_excludes(&output, "footer", 0, height - 3, width, 3, "CO2");
        assert_region_contains(&output, "footer", 0, height - 3, width, 3, "r refresh");
        assert_region_contains(&output, "footer", 0, height - 3, width, 3, "q quit");
        assert_region_excludes(&output, "footer", 0, height - 3, width, 3, "AQI");
    }
}

#[test]
fn renders_dashboard_regions_at_compact_supported_size() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 80, 24);

    assert_nonblank(&output);
    assert_region_contains(&output, "top bar", 0, 0, 80, 3, "AirGradient");
    assert_region_contains(&output, "top bar", 0, 0, 80, 3, "http://192.168.1.201");
    assert_region_contains(&output, "top bar", 0, 0, 80, 3, "refresh 30s");
    assert_region_contains(&output, "top bar", 0, 0, 80, 3, "updated");

    assert_region_contains(&output, "AQI panel", 0, 3, 80, 7, "Air Quality");
    assert_region_contains(&output, "AQI panel", 0, 3, 80, 7, "AQI 42");
    assert_region_contains(&output, "AQI panel", 0, 3, 80, 7, "Good");
    assert_region_contains(
        &output,
        "AQI panel",
        0,
        3,
        80,
        7,
        "Latest air quality reading.",
    );

    assert_region_contains(&output, "metric grid", 0, 10, 80, 11, "PM10");
    assert_region_contains(&output, "metric grid", 0, 10, 80, 11, "Good");
    assert_region_contains(&output, "metric grid", 0, 10, 80, 11, "PM0.3 count");
    assert_region_contains(&output, "metric grid", 0, 10, 80, 11, "Elevated");
    assert_region_excludes(&output, "metric grid", 0, 10, 80, 11, "r refresh");

    assert_region_contains(&output, "footer", 0, 21, 80, 3, "r refresh");
    assert_region_contains(&output, "footer", 0, 21, 80, 3, "q quit");
    assert_region_contains(&output, "footer", 0, 21, 80, 3, "Esc quit");
    assert_region_excludes(&output, "footer", 0, 21, 80, 3, "CO2");
}

#[test]
fn renders_minimum_size_with_clipped_lower_metrics_and_intact_controls() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 36, 20);

    assert_nonblank(&output);
    assert_region_contains(&output, "top bar", 0, 0, 36, 3, "AirGradient");
    assert_region_excludes(&output, "top bar", 0, 0, 36, 3, "Air Quality");

    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "Air Quality");
    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "AQI 42");
    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "Good");
    assert_region_excludes(&output, "AQI panel", 0, 3, 36, 7, "r refresh");

    assert_region_excludes(&output, "metric grid", 0, 10, 36, 7, "r refresh");
    assert_region_excludes(&output, "metric grid", 0, 10, 36, 7, "q quit");
    assert_region_contains(&output, "metric grid", 0, 10, 36, 7, "CO2");

    assert_region_contains(&output, "footer", 0, 17, 36, 3, "r refresh");
    assert_region_contains(&output, "footer", 0, 17, 36, 3, "q quit");
    assert_region_contains(&output, "footer", 0, 17, 36, 3, "Esc quit");
    assert_region_excludes(&output, "footer", 0, 17, 36, 3, "AQI");
    assert_region_excludes(&output, "footer", 0, 17, 36, 3, "CO2");

    for clipped_metric in [
        "PM2.5",
        "PM1.0",
        "PM10",
        "PM0.3 count",
        "TVOC",
        "NOx",
        "Temperature",
        "Humidity",
    ] {
        assert!(
            !output.output.contains(clipped_metric),
            "{clipped_metric} should remain clipped at 36x20; full render:\n{}",
            output.output
        );
    }
}

#[test]
fn renders_below_minimum_terminal_fallback_without_dashboard_overlap() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    for (width, height) in [
        (theme::MIN_TERMINAL_WIDTH - 1, theme::MIN_TERMINAL_HEIGHT),
        (theme::MIN_TERMINAL_WIDTH, theme::MIN_TERMINAL_HEIGHT - 1),
        (24, 8),
    ] {
        let output = render_at(&app, width, height);

        assert_nonblank(&output);
        assert_any_line_contains(&output, "Terminal too small");
        assert_any_line_contains(
            &output,
            &format!(
                "Minimum {}x{}",
                theme::MIN_TERMINAL_WIDTH,
                theme::MIN_TERMINAL_HEIGHT
            ),
        );
        assert!(!output.output.contains("Air Quality"));
        assert!(!output.output.contains("r refresh"));
        assert!(!output.output.contains("http://192.168.1.201"));
    }
}

#[test]
fn renders_error_panel_in_dedicated_region_at_compact_size() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));

    let output = render_at(&app, 60, 20);

    assert_nonblank(&output);
    assert_region_contains(&output, "top bar", 0, 0, 60, 3, "AirGradient");
    assert_region_contains(&output, "top bar", 0, 0, 60, 3, "refresh 30s");
    assert_region_contains(&output, "AQI panel", 0, 3, 60, 7, "AQI");
    assert_region_contains(&output, "error panel", 0, 12, 60, 5, "Current Error");
    assert_region_contains(&output, "error panel", 0, 12, 60, 5, "request timed out");
    assert_region_excludes(&output, "AQI panel", 0, 3, 60, 7, "request timed out");
    assert_region_contains(&output, "footer", 0, 17, 60, 3, "r refresh");
    assert_region_contains(&output, "footer", 0, 17, 60, 3, "Esc quit");
}

#[test]
fn truncates_long_configured_url_predictably_on_compact_width() {
    let mut app = app(Some(
        DeviceUrl::parse("https://very-long-airgradient-device-name.example.internal:8443/")
            .expect("url should parse"),
    ));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 60, 20);

    assert_nonblank(&output);
    assert_any_line_contains(&output, "AirGradient");
    assert_any_line_contains(&output, "https://very-long-airgradient-device");
    assert!(
        !output.output.contains("example.internal:8443"),
        "long URL tail should be clipped at compact width\n{}",
        output.output
    );
}

#[test]
fn renders_long_config_error_without_losing_controls() {
    let mut app = app(None);
    app.finish_fetch_failure(
        "configuration error: server_url contains an unsupported scheme and a very long explanatory message",
        Duration::from_millis(5),
    );

    let output = render_at(&app, 60, 20);

    assert_nonblank(&output);
    assert!(output.output.contains("no device URL configured"));
    assert!(
        !output.output.contains("missing config"),
        "compact top bar should clip the trailing missing-config status\n{}",
        output.output
    );
    assert!(output.output.contains("Current Error"));
    assert!(output.output.contains("configuration error"));
    assert!(output.output.contains("r refresh"));
    assert!(output.output.contains("q quit"));
}

#[test]
fn renders_long_fetch_error_with_last_success_on_narrow_width() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure(
        "request failed after retries: connection timed out while reading response headers from the device",
        Duration::from_millis(250),
    );

    let output = render_at(&app, 36, 20);

    assert_nonblank(&output);
    assert!(
        !output.output.contains("fetch failed"),
        "narrow top bar should clip the trailing fetch-failed status\n{}",
        output.output
    );
    assert!(output.output.contains("Current Error"));
    assert!(output.output.contains("request failed"));
    assert!(output.output.contains("AQI"));
    assert!(output.output.contains("42"));
}

#[test]
fn renders_minimum_36x20_with_active_error_without_crushing_chrome_or_aqi() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(110),
        fixed_now(),
    );
    app.finish_fetch_failure(
        "failed to fetch http://192.168.1.201/measures/current: connection timed out after local retry",
        Duration::from_millis(250),
    );

    let output = render_at(&app, 36, 20);

    assert_nonblank(&output);
    assert_region_contains(&output, "top bar", 0, 0, 36, 3, "AirGradient");
    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "Air Quality");
    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "AQI 42");
    assert_region_contains(&output, "AQI panel", 0, 3, 36, 7, "Good");
    assert!(
        output.lines[9].starts_with('╰') && output.lines[9].ends_with('╯'),
        "AQI panel bottom border was clipped at 36x20 with active error:\n{}",
        output.output
    );

    assert_region_contains(&output, "error panel", 0, 12, 36, 5, "Current Error");
    assert_region_contains(&output, "error panel", 0, 12, 36, 5, "ERROR");
    assert_region_contains(&output, "error panel", 0, 12, 36, 5, "r retry");
    assert_region_contains(&output, "error panel", 0, 12, 36, 5, "c configure");

    assert_region_contains(&output, "footer", 0, 17, 36, 3, "r refresh");
    assert_region_contains(&output, "footer", 0, 17, 36, 3, "q quit");
    assert_region_contains(&output, "footer", 0, 17, 36, 3, "Esc quit");
    assert!(
        output.lines[17].starts_with('╭') && output.lines[19].ends_with('╯'),
        "footer borders were crushed at 36x20 with active error:\n{}",
        output.output
    );
}
