//! Mouse hit-testing and leader popup rendering tests verifying that recorded
//! click zones match rendered row positions.

use airgradient_cli::{
    device_url::DeviceUrl,
    tui::{app::TuiApp, theme, ui},
};

use crate::helpers::{app_with_recorded_history, refresh, render_with_hits};

fn assert_full_width_hit_row(
    hits: &ui::HitMap,
    width: u16,
    row: u16,
    expected: ui::HitTarget,
) -> (u16, u16) {
    let cols: Vec<u16> = (0..width)
        .filter(|&x| hits.hit(x, row) == Some(expected))
        .collect();
    let first = *cols
        .first()
        .unwrap_or_else(|| panic!("no hit for {expected:?} on row {row}"));
    let last = *cols.last().expect("non-empty cols");
    assert_eq!(
        cols.len(),
        usize::from(last - first + 1),
        "hit bounds for {expected:?} on row {row} have interior gaps: {cols:?}"
    );
    assert!(
        last - first >= 10,
        "hit bounds for {expected:?} on row {row} unexpectedly narrow: {first}..={last}"
    );
    if first > 0 {
        assert_eq!(hits.hit(first - 1, row), None);
    }
    if last + 1 < width {
        assert_eq!(hits.hit(last + 1, row), None);
    }
    (first, last)
}

#[test]
fn theme_rows_are_clickable_where_they_are_drawn() {
    let mut app = TuiApp::new(None, refresh(30));
    app.open_theme_settings();

    let (lines, hits) = render_with_hits(&app, 100, 40);
    let mut expected_bounds = None;

    for (index, candidate) in theme::ALL.iter().enumerate() {
        let target = ui::HitTarget::ThemeRow(index);
        let row = (0..40u16)
            .find(|row| hits.hit(8, *row) == Some(target))
            .unwrap_or_else(|| panic!("theme row {index} should be clickable"));

        assert!(
            lines[row as usize].contains(candidate.label),
            "click zone for {:?} sits on {:?}, which does not show that theme",
            candidate.id,
            lines[row as usize]
        );
        let bounds = assert_full_width_hit_row(&hits, 100, row, target);
        assert_eq!(*expected_bounds.get_or_insert(bounds), bounds);
    }
}

#[test]
fn clicking_outside_the_theme_list_hits_nothing() {
    let mut app = TuiApp::new(None, refresh(30));
    app.open_theme_settings();

    let (_, hits) = render_with_hits(&app, 100, 40);

    assert_eq!(hits.hit(0, 0), None);
}

#[test]
fn config_rows_are_clickable_where_they_are_drawn() {
    let mut app = TuiApp::new(None, refresh(30));
    app.open_config_editor();

    let (lines, hits) = render_with_hits(&app, 100, 40);

    let row = (0..40u16)
        .find(|row| hits.hit(4, *row) == Some(ui::HitTarget::ConfigRow(0)))
        .expect("the first config row should be clickable");

    assert!(
        lines[row as usize].contains("Server URL"),
        "config row 0 click zone sits on {:?}",
        lines[row as usize]
    );
    let _ = assert_full_width_hit_row(&hits, 100, row, ui::HitTarget::ConfigRow(0));
    // Unstacked config rows leave a non-clickable spacer line at y + 1.
    for x in 0..100 {
        assert_eq!(
            hits.hit(x, row + 1),
            None,
            "unstacked config spacer row ({x}, {}) should not be clickable",
            row + 1
        );
    }
}

#[test]
fn config_rows_stay_clickable_when_a_long_value_would_wrap() {
    let mut app = TuiApp::new(
        Some(
            DeviceUrl::parse("http://airgradient-living-room-upstairs-by-the-window.lan:9925/")
                .expect("test URL should parse"),
        ),
        refresh(30),
    );
    app.open_config_editor();

    let (lines, hits) = render_with_hits(&app, 80, 40);
    let mut expected_bounds = None;

    for (index, label) in [
        (0usize, "Server URL"),
        (1, "Refresh interval"),
        (2, "Notifications enabled"),
        (3, "Start minimized"),
        (4, "Theme"),
        (5, "[ Save & Close ]"),
    ] {
        let target = ui::HitTarget::ConfigRow(index);
        let row = (0..40u16)
            .find(|row| hits.hit(4, *row) == Some(target))
            .unwrap_or_else(|| panic!("config row {index} should be clickable"));

        assert!(
            lines[row as usize].contains(label),
            "config row {index} click zone sits on {:?}",
            lines[row as usize]
        );
        let bounds = assert_full_width_hit_row(&hits, 80, row, target);
        assert_eq!(*expected_bounds.get_or_insert(bounds), bounds);
        for x in 0..80 {
            assert_eq!(
                hits.hit(x, row + 1),
                None,
                "unstacked spacer row beneath config row {index} must hit None"
            );
        }
    }
}

#[test]
fn history_rows_span_full_width_across_two_row_entries() {
    let mut app = app_with_recorded_history(10);
    app.open_history();

    let (lines, hits) = render_with_hits(&app, 100, 40);
    let labels: Vec<&str> = app.metrics().iter().map(|m| m.label).collect();
    let mut expected_bounds = None;

    for (index, label) in labels.iter().enumerate() {
        let target = ui::HitTarget::HistoryRow(index);
        let row = (0..40u16)
            .find(|row| hits.hit(8, *row) == Some(target))
            .unwrap_or_else(|| panic!("history row {index} should be clickable"));
        assert!(lines[row as usize].contains(label));
        let top_bounds = assert_full_width_hit_row(&hits, 100, row, target);
        let sub_bounds = assert_full_width_hit_row(&hits, 100, row + 1, target);
        assert_eq!(top_bounds, sub_bounds);
        assert_eq!(*expected_bounds.get_or_insert(top_bounds), top_bounds);
    }
}

#[test]
fn the_dashboard_records_no_click_zones() {
    let app = TuiApp::new(None, refresh(30));

    let (_, hits) = render_with_hits(&app, 100, 40);

    assert_eq!(hits.hit(10, 10), None);
}

#[test]
fn the_leader_popup_lists_every_binding() {
    let mut app = TuiApp::new(None, refresh(30));
    app.toggle_leader();

    let (lines, _) = render_with_hits(&app, 100, 40);
    let screen = lines.join("\n");

    for binding in airgradient_cli::tui::app::LEADER_BINDINGS {
        assert!(
            screen.contains(binding.label),
            "which-key popup is missing {:?}",
            binding.label
        );
    }
}
