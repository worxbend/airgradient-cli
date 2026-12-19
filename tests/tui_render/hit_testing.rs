//! Mouse hit-testing and leader popup rendering tests verifying that recorded
//! click zones match rendered row positions.

use airgradient_cli::{
    device_url::DeviceUrl,
    tui::{app::TuiApp, theme, ui},
};

use crate::helpers::{refresh, render_with_hits};

#[test]
fn theme_rows_are_clickable_where_they_are_drawn() {
    let mut app = TuiApp::new(None, refresh(30));
    app.open_theme_settings();

    let (lines, hits) = render_with_hits(&app, 100, 40);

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

    for (index, label) in [
        (0usize, "Server URL"),
        (1, "Refresh interval"),
        (2, "Notifications enabled"),
        (3, "Start minimized"),
        (4, "Theme"),
        (5, "[ Save & Close ]"),
    ] {
        let row = (0..40u16)
            .find(|row| hits.hit(4, *row) == Some(ui::HitTarget::ConfigRow(index)))
            .unwrap_or_else(|| panic!("config row {index} should be clickable"));

        assert!(
            lines[row as usize].contains(label),
            "config row {index} click zone sits on {:?}",
            lines[row as usize]
        );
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
