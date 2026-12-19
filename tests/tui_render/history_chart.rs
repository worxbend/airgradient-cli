//! History chart and dashboard sparkline rendering tests across empty,
//! populated, narrow, and wide terminal sizes.

use crate::helpers::{app, app_with_recorded_history, device_url, render, render_at};

#[test]
fn chart_plots_the_selected_metric_with_labelled_axes() {
    let mut app = app_with_recorded_history(20);
    app.open_history();

    let rendered = render(&app);

    assert!(rendered.output.contains("History"), "{}", rendered.output);
    assert!(rendered.output.contains("Metric"), "{}", rendered.output);
    assert!(rendered.output.contains("AQI"), "{}", rendered.output);
    assert!(rendered.output.contains("now"), "{}", rendered.output);
    assert!(rendered.output.contains("ago"), "{}", rendered.output);
    assert!(
        rendered
            .output
            .chars()
            .any(|character| ('\u{2800}'..='\u{28FF}').contains(&character)),
        "expected braille plot points\n{}",
        rendered.output
    );
}

#[test]
fn chart_titles_itself_with_the_metric_and_its_unit() {
    let mut app = app_with_recorded_history(20);
    app.open_history();
    app.history_next_metric();

    let rendered = render(&app);

    assert!(rendered.output.contains("CO2 (ppm)"), "{}", rendered.output);
}

#[test]
fn chart_explains_itself_before_there_are_readings_to_plot() {
    let mut app = app(Some(device_url()));
    app.open_history();

    let rendered = render(&app);

    assert!(
        rendered.output.contains("No readings recorded"),
        "{}",
        rendered.output
    );
    assert!(
        rendered.output.contains("kept between sessions"),
        "{}",
        rendered.output
    );
}

#[test]
fn chart_drops_the_metric_list_on_a_narrow_terminal_but_keeps_the_plot() {
    let mut app = app_with_recorded_history(20);
    app.open_history();

    let narrow = render_at(&app, 44, 24);

    assert!(narrow.output.contains("AQI"), "{}", narrow.output);
    assert!(!narrow.output.contains("Metric "), "{}", narrow.output);
}

#[test]
fn chart_renders_at_every_supported_size_without_panicking() {
    let mut app = app_with_recorded_history(60);
    app.open_history();

    for (width, height) in [(36, 20), (44, 24), (80, 24), (100, 40), (200, 60)] {
        let rendered = render_at(&app, width, height);
        assert_eq!(rendered.lines.len(), usize::from(height));
    }
}

#[test]
fn dashboard_sparkline_shows_the_recorded_range() {
    let app = app_with_recorded_history(20);

    let rendered = render_at(&app, 120, 44);

    assert!(
        rendered.output.contains("readings"),
        "expected the sparkline caption\n{}",
        rendered.output
    );
    assert!(
        rendered.output.contains("30") && rendered.output.contains("49"),
        "expected the recorded range in the caption\n{}",
        rendered.output
    );
}

#[test]
fn dashboard_omits_the_sparkline_when_readings_would_be_pushed_off_screen() {
    let app = app_with_recorded_history(20);

    let rendered = render_at(&app, 80, 24);

    assert!(
        !rendered.output.contains("readings"),
        "the graph must give way to the readings\n{}",
        rendered.output
    );
}
