//! Tests for the reading chart.
//!
//! A child module rather than an inline block, so `mod.rs` stays within the
//! file-size limit while the tests keep reaching the private items they
//! exercise (`PlotBounds`, `split_into_bands`, `render_summary`) through
//! `use super::*`.

use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::sensors::{Status, thresholds};

#[test]
fn bounds_pad_the_range_without_going_below_zero() {
    let bounds = PlotBounds::of(&[(-60.0, 10.0), (-30.0, 20.0), (0.0, 15.0)], 0.0)
        .expect("points should yield bounds");

    assert_eq!(bounds.x_min, -60.0);
    assert_eq!(bounds.x_max, 0.0);
    // Padded above, floored at zero below rather than going negative.
    assert!(bounds.y_max > 20.0);
    assert!(bounds.y_min >= 0.0);
    assert!(bounds.y_min < 10.0);
}

#[test]
fn sub_zero_and_zero_crossing_temperature_series_keep_valid_bounds() {
    let floor = thresholds::TEMPERATURE.min();

    let all_negative = PlotBounds::of(&[(-60.0, -15.0), (-30.0, -10.0), (0.0, -5.0)], floor)
        .expect("all-negative series should yield bounds");
    assert!(all_negative.y_min < -15.0 && all_negative.y_min >= floor);
    assert!(all_negative.y_max > -5.0);
    assert!(all_negative.y_min < all_negative.y_max);

    let zero_crossing = PlotBounds::of(&[(-60.0, -8.0), (-30.0, 0.0), (0.0, 6.0)], floor)
        .expect("zero-crossing series should yield bounds");
    assert!(zero_crossing.y_min < -8.0 && zero_crossing.y_min >= floor);
    assert!(zero_crossing.y_max > 6.0);
    assert!(zero_crossing.y_min < zero_crossing.y_max);

    let at_floor = PlotBounds::of(&[(-60.0, floor), (0.0, floor)], floor)
        .expect("flat floor series should yield bounds");
    assert_eq!(at_floor.y_min, floor);
    assert!(at_floor.y_max > at_floor.y_min);
}

#[test]
fn a_flat_series_still_gets_a_range_to_draw_in() {
    let bounds =
        PlotBounds::of(&[(-60.0, 42.0), (0.0, 42.0)], 0.0).expect("points should yield bounds");

    assert!(
        bounds.y_max > bounds.y_min,
        "a zero-height axis would put every point in one cell"
    );
    assert!(bounds.y_min < 42.0 && bounds.y_max > 42.0);
}

#[test]
fn a_single_instant_still_has_a_non_zero_width() {
    let bounds = PlotBounds::of(&[(0.0, 5.0)], 0.0).expect("one point should yield bounds");

    assert!(bounds.x_max > bounds.x_min);
}

fn co2(ppm: f64) -> Metric {
    let snapshot = crate::sensors::SensorSnapshot {
        co2: Some(ppm),
        ..crate::sensors::SensorSnapshot::default()
    };
    crate::sensors::metrics(&snapshot, None)
        .get(MetricId::Co2)
        .clone()
}

#[test]
fn a_line_that_stays_in_one_band_is_one_segment() {
    let metric = co2(700.0);
    let bands = split_into_bands(&[(-60.0, 600.0), (-30.0, 700.0), (0.0, 750.0)], &metric);

    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0].0, Status::Good);
    assert_eq!(bands[0].1.len(), 3);
}

#[test]
fn crossing_a_band_splits_the_line_and_the_halves_still_touch() {
    // 700 is Good, 1200 is Elevated.
    let metric = co2(1200.0);
    let bands = split_into_bands(&[(-60.0, 700.0), (0.0, 1200.0)], &metric);

    assert_eq!(bands.len(), 2);
    assert_eq!(bands[0].0, Status::Good);
    assert_eq!(bands[1].0, Status::Elevated);
    // The second segment starts where the first ended, so the coloured
    // lines join instead of leaving a gap.
    assert_eq!(bands[0].1.last(), bands[1].1.first());
}

#[test]
fn no_points_means_no_bands_rather_than_an_empty_segment() {
    assert!(split_into_bands(&[], &co2(700.0)).is_empty());
}

#[test]
fn zero_readings_have_no_bounds() {
    assert!(PlotBounds::of(&[], 0.0).is_none());
}

#[test]
fn axis_values_follow_the_metrics_own_precision() {
    let whole = Metric {
        key: "co2",
        label: "CO2",
        unit: "ppm",
        value: Some(612.0),
        formatted_value: Some("612".to_string()),
        status: Status::Good,
        trend: crate::sensors::Trend::Stable,
        scale: thresholds::CO2,
        icon: crate::sensors::Icons {
            nerd: "",
            plain: "",
        },
        decimals: 0,
    };
    let fractional = Metric {
        decimals: 1,
        formatted_value: Some("7.4".to_string()),
        ..whole.clone()
    };

    assert_eq!(whole.format_reading(612.4), "612");
    assert_eq!(fractional.format_reading(7.44), "7.4");
}

/// A PM2.5 metric, optionally reporting a value.
fn pm25_metric(value: Option<f64>) -> Metric {
    let snapshot = crate::sensors::SensorSnapshot {
        pm25: value,
        ..crate::sensors::SensorSnapshot::default()
    };
    crate::sensors::metrics(&snapshot, None)
        .get(MetricId::Pm25)
        .clone()
}

#[test]
fn axis_precision_survives_a_metric_the_device_is_not_reporting() {
    // The precision used to be inferred by looking for a "." inside the
    // *current* formatted reading. A metric the device is not reporting has
    // no formatted reading, so a PM2.5 chart drawn from recorded history
    // lost its decimal and drew 0/5/10 for a range where the decimal is the
    // whole point.
    let reported = pm25_metric(Some(7.4));
    let absent = pm25_metric(None);

    assert_eq!(reported.format_reading(7.44), "7.4");
    assert_eq!(
        absent.format_reading(7.44),
        "7.4",
        "precision belongs to the metric, not to whether it has a reading"
    );
}

#[test]
fn summary_badge_uses_theme_status_color_for_every_status_and_trims_unitless_spacing() {
    let theme = Theme::default_theme();
    let cases = [
        (None, Status::Unknown),
        (Some(25.0), Status::Good),
        (Some(75.0), Status::Moderate),
        (Some(125.0), Status::Elevated),
        (Some(175.0), Status::Unhealthy),
        (Some(250.0), Status::VeryUnhealthy),
    ];

    for (aqi, expected_status) in cases {
        let snapshot = crate::sensors::SensorSnapshot {
            aqi,
            ..crate::sensors::SensorSnapshot::default()
        };
        let metric = crate::sensors::metrics(&snapshot, None).aqi().clone();
        assert_eq!(metric.status, expected_status);

        let mut terminal = Terminal::new(TestBackend::new(60, 3)).expect("terminal");
        terminal
            .draw(|frame| render_summary(frame, frame.area(), theme, &metric, &[(-30.0, 42.0)]))
            .expect("render");
        let buffer = terminal.backend().buffer();
        let first_row: String = (0..60).map(|x| buffer[(x, 0)].symbol()).collect();

        // Unitless AQI separates reading and badge with two spaces (plus the
        // badge's own leading space), never an empty-unit gap.
        let expected_prefix = format!(
            "Now  {}   {} ",
            metric.display_value(),
            expected_status.label()
        );
        assert!(
            first_row.starts_with(&expected_prefix),
            "unexpected summary spacing for {expected_status:?}: {first_row:?}"
        );

        let label_start = first_row
            .find(expected_status.label())
            .expect("status badge label must be visible");
        assert_eq!(
            buffer[(label_start as u16, 0)].fg,
            theme.status_color(expected_status),
            "badge fg drifted from Theme::status_color for {expected_status:?}"
        );
    }
}

fn label_texts(spans: Vec<Span<'static>>) -> Vec<String> {
    spans
        .into_iter()
        .map(|span| span.content.into_owned())
        .collect()
}

#[test]
fn x_labels_reflect_stale_offline_single_instant_and_live_windows() {
    let theme = Theme::default_theme();

    let stale = PlotBounds::of(&[(-7200.0, 10.0), (-3600.0, 20.0)], 0.0)
        .expect("stale window should yield bounds");
    assert_eq!(
        label_texts(stale.x_labels(theme)),
        vec!["2h ago", "1h 30m ago", "1h ago"]
    );

    let single_stale = PlotBounds::of(&[(-3600.0, 10.0), (-3600.0, 12.0)], 0.0)
        .expect("single-instant stale window should yield bounds");
    let single_stale_labels = label_texts(single_stale.x_labels(theme));
    assert_eq!(single_stale_labels[2], "1h ago");
    assert_ne!(single_stale_labels[2], "now");

    let live = PlotBounds::of(&[(-60.0, 10.0), (0.0, 20.0)], 0.0)
        .expect("live window should yield bounds");
    assert_eq!(
        label_texts(live.x_labels(theme)),
        vec!["1m ago", "30s ago", "now"]
    );

    let single_live =
        PlotBounds::of(&[(0.0, 10.0)], 0.0).expect("single-instant live point should yield bounds");
    assert_eq!(label_texts(single_live.x_labels(theme))[2], "now");
}

#[test]
fn bounds_and_labels_handle_non_finite_and_extreme_finite_values_without_overflow() {
    let theme = Theme::default_theme();
    let metric = co2(700.0);

    assert!(PlotBounds::of(&[(f64::NAN, 10.0), (0.0, f64::INFINITY)], 0.0).is_none());
    assert!(PlotBounds::of(&[(f64::NEG_INFINITY, 10.0), (-5.0, f64::NAN)], 0.0).is_none());

    let filtered = PlotBounds::of(
        &[
            (f64::NAN, 10.0),
            (-60.0, 15.0),
            (-30.0, f64::INFINITY),
            (0.0, 25.0),
        ],
        0.0,
    )
    .expect("finite points survive non-finite neighbours");
    assert_eq!(filtered.x_min, -60.0);
    assert_eq!(filtered.x_max, 0.0);
    assert!(filtered.y_min < 15.0 && filtered.y_max > 25.0);

    for points in [
        &[(-60.0, 1.7e308), (0.0, 1.7e308)][..],
        &[(-60.0, -1e308), (0.0, 1e308)][..],
    ] {
        let bounds = PlotBounds::of(points, 0.0).expect("extreme finite range should stay finite");
        assert!(bounds.x_min.is_finite() && bounds.x_max.is_finite());
        assert!(bounds.y_min.is_finite() && bounds.y_max.is_finite());
        assert!(bounds.x_min < bounds.x_max);
        assert!(bounds.y_min < bounds.y_max);

        let y_texts = label_texts(bounds.y_labels(theme, &metric));
        assert!(
            y_texts
                .iter()
                .all(|text| !text.contains("inf") && !text.contains("NaN")),
            "unexpected non-finite y_labels: {y_texts:?}"
        );

        let mut terminal = Terminal::new(TestBackend::new(60, 12)).expect("terminal");
        terminal
            .draw(|frame| {
                let dataset = Dataset::default()
                    .marker(symbols::Marker::Dot)
                    .graph_type(GraphType::Line)
                    .data(points);
                frame.render_widget(
                    Chart::new(vec![dataset])
                        .x_axis(
                            Axis::default()
                                .bounds([bounds.x_min, bounds.x_max])
                                .labels(bounds.x_labels(theme)),
                        )
                        .y_axis(
                            Axis::default()
                                .bounds([bounds.y_min, bounds.y_max])
                                .labels(bounds.y_labels(theme, &metric)),
                        ),
                    frame.area(),
                );
            })
            .expect("extreme finite bounds must render without panicking");
    }

    // Extreme x magnitudes must never panic inside Duration conversion.
    let extreme_age = PlotBounds::of(&[(-1e30, 10.0), (-5e29, 20.0)], 0.0)
        .expect("extreme x ages should yield bounds");
    let x_texts = label_texts(extreme_age.x_labels(theme));
    assert_eq!(x_texts.len(), 3);
}

#[test]
fn plot_points_filters_non_finite_readings_and_chart_degrades_to_waiting_state() {
    use std::time::{Duration, UNIX_EPOCH};

    use crate::{
        history::Reading, refresh_interval::RefreshInterval, sensors::SensorSnapshot,
        tui::ui::hit::HitMap,
    };

    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
    app.restore_history([
        Reading::new(
            now - Duration::from_secs(90),
            SensorSnapshot {
                aqi: Some(f64::NAN),
                ..SensorSnapshot::default()
            },
        ),
        Reading::new(
            now - Duration::from_secs(60),
            SensorSnapshot {
                aqi: Some(f64::INFINITY),
                ..SensorSnapshot::default()
            },
        ),
        Reading::new(
            now - Duration::from_secs(30),
            SensorSnapshot {
                aqi: Some(f64::NEG_INFINITY),
                ..SensorSnapshot::default()
            },
        ),
    ]);

    let metric_id = app.history_metric_id();
    assert!(plot_points(&app, metric_id, now).is_empty());

    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let mut hits = HitMap::default();
    terminal
        .draw(|frame| render_history(frame, frame.area(), &app, &mut hits, now))
        .expect("history view should render");
    let buffer = terminal.backend().buffer();
    let output: String = (0..24)
        .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        output.contains("No readings recorded for this metric yet."),
        "non-finite-only history should degrade to waiting state:\n{output}"
    );
    assert!(
        output.contains("Waiting for recorded telemetry"),
        "{output}"
    );
    assert!(!output.contains("NaN") && !output.contains("inf"));

    // Adding two finite readings alongside non-finite ones plots only the finite points.
    app.restore_history([
        Reading::new(
            now - Duration::from_secs(90),
            SensorSnapshot {
                aqi: Some(f64::NAN),
                ..SensorSnapshot::default()
            },
        ),
        Reading::new(
            now - Duration::from_secs(60),
            SensorSnapshot {
                aqi: Some(25.0),
                ..SensorSnapshot::default()
            },
        ),
        Reading::new(
            now - Duration::from_secs(30),
            SensorSnapshot {
                aqi: Some(f64::INFINITY),
                ..SensorSnapshot::default()
            },
        ),
        Reading::new(
            now,
            SensorSnapshot {
                aqi: Some(45.0),
                ..SensorSnapshot::default()
            },
        ),
    ]);
    let points = plot_points(&app, metric_id, now);
    assert_eq!(points, vec![(-60.0, 25.0), (0.0, 45.0)]);
}
