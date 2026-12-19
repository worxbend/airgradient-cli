//! Render-driven scrolling and background contracts for the settings/history surfaces.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use airgradient_cli::{
    history::Reading,
    refresh_interval::RefreshInterval,
    sensors::SensorSnapshot,
    tui::{app::TuiApp, theme, ui},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

fn fixed_now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn app() -> TuiApp {
    TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)))
}

fn render(app: &TuiApp, width: u16, height: u16) -> (Buffer, ui::HitMap) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut hits = ui::HitMap::default();
    terminal
        .draw(|frame| ui::draw_with_hits_at(frame, app, &mut hits, fixed_now()))
        .unwrap();
    (terminal.backend().buffer().clone(), hits)
}

fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

fn target_cell(buffer: &Buffer, hits: &ui::HitMap, target: ui::HitTarget) -> Option<(u16, u16)> {
    (0..buffer.area.height).find_map(|y| {
        (0..buffer.area.width)
            .find(|&x| hits.hit(x, y) == Some(target))
            .map(|x| (x, y))
    })
}

#[test]
fn every_theme_scrolls_into_view_with_its_absolute_click_target() {
    let mut app = app();
    app.open_theme_settings();
    for (width, height) in [(36, 20), (60, 12), (100, 10), (100, 40)] {
        for (selected, candidate) in theme::ALL.iter().enumerate() {
            app.select_theme_index(selected);
            let (buffer, hits) = render(&app, width, height);
            let (x, y) = target_cell(&buffer, &hits, ui::HitTarget::ThemeRow(selected))
                .unwrap_or_else(|| panic!("{} not reachable at {width}x{height}", candidate.id));
            assert!(row_text(&buffer, y).contains(candidate.label));
            assert_eq!(buffer[(x, y)].bg, app.theme.selected_style().bg.unwrap());
            for (index, candidate) in theme::ALL.iter().enumerate() {
                if let Some((_, y)) = target_cell(&buffer, &hits, ui::HitTarget::ThemeRow(index)) {
                    assert!(
                        row_text(&buffer, y).contains(candidate.label),
                        "wrong scrolled target {index}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_full_theme_gallery_fits_the_standard_terminal() {
    let mut app = app();
    app.open_theme_settings();
    for selected in 0..theme::ALL.len() {
        app.select_theme_index(selected);
        let (buffer, hits) = render(&app, 100, 40);
        for (index, candidate) in theme::ALL.iter().enumerate() {
            let y = (0..40)
                .find(|&y| hits.hit(8, y) == Some(ui::HitTarget::ThemeRow(index)))
                .unwrap();
            assert!(row_text(&buffer, y).contains(candidate.label));
        }
    }
}

#[test]
fn compact_config_keeps_values_and_scrolls_each_selected_field_into_view() {
    let mut app = app();
    app.open_config_editor();
    let labels = [
        "Server URL",
        "Refresh interval",
        "Notifications enabled",
        "Start minimized",
        "Theme",
        "[ Save & Close ]",
    ];
    for (width, height) in [(36, 20), (36, 10), (80, 12), (100, 40)] {
        for (index, label) in labels.iter().enumerate() {
            app.select_config_field_index(index);
            let (buffer, hits) = render(&app, width, height);
            let (x, y) = target_cell(&buffer, &hits, ui::HitTarget::ConfigRow(index)).unwrap();
            assert!(row_text(&buffer, y).contains(label));
            if width == 36 && index == 1 {
                assert!(row_text(&buffer, y + 1).contains("30"));
                assert_eq!(hits.hit(x, y + 1), Some(ui::HitTarget::ConfigRow(index)));
            }
        }
    }
}

fn with_history() -> TuiApp {
    let mut app = app();
    let now = fixed_now();
    app.restore_history(
        (0..20)
            .map(|index| {
                Reading::new(
                    now - Duration::from_secs((20 - index) * 30),
                    SensorSnapshot {
                        aqi: Some(30.0 + index as f64),
                        ..SensorSnapshot::default()
                    },
                )
            })
            .collect::<Vec<_>>(),
    );
    app.current_snapshot = Some(SensorSnapshot {
        aqi: Some(42.0),
        ..SensorSnapshot::default()
    });
    app.open_history();
    app
}

#[test]
fn short_history_list_keeps_the_selected_metric_clickable() {
    let mut app = with_history();
    let labels = app
        .metrics()
        .iter()
        .map(|metric| metric.label)
        .collect::<Vec<_>>();
    for (index, label) in labels.iter().enumerate() {
        let (buffer, hits) = render(&app, 100, 12);
        let (_, y) = target_cell(&buffer, &hits, ui::HitTarget::HistoryRow(index)).unwrap();
        assert!(row_text(&buffer, y).contains(label));
        app.history_next_metric();
    }
}

#[test]
fn telemetry_summary_uses_real_recorded_range_and_count() {
    let app = with_history();
    let (buffer, _) = render(&app, 100, 40);
    let text = (0..40)
        .map(|y| row_text(&buffer, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Low 30   High 49"), "{text}");
    assert!(text.contains("20 readings"), "{text}");
    assert!(text.contains("Now  42"), "{text}");
}

#[test]
fn history_canvas_matches_its_panel_in_every_theme() {
    let mut app = with_history();
    for candidate in theme::ALL {
        app.theme = *candidate;
        let (buffer, _) = render(&app, 100, 40);
        let mut plotted = 0;
        for cell in &buffer.content {
            assert!(
                candidate.is_background(cell.bg),
                "{} unexpected fill {:?}",
                candidate.id,
                cell.bg
            );
            if cell
                .symbol()
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
            {
                plotted += 1;
                assert_eq!(
                    cell.bg,
                    candidate.surface(),
                    "canvas hole in {}",
                    candidate.id
                );
            }
        }
        if candidate.nerd_icons {
            assert!(plotted > 0, "{} lost its plot", candidate.id);
        } else {
            assert_eq!(plotted, 0, "TTY-safe charts must not draw braille");
        }
    }
}

#[test]
fn settings_and_history_survive_tiny_resize_frames() {
    let mut app = with_history();
    for (width, height) in [(1, 1), (8, 3), (24, 8)] {
        render(&app, width, height);
        app.open_theme_settings();
        app.theme_cursor_last();
        render(&app, width, height);
        app.open_config_editor();
        app.config_editor_nav_last();
        render(&app, width, height);
        app.open_history();
    }
}

#[test]
fn editing_a_long_value_keeps_its_tail_cursor_label_and_click_target() {
    let mut app = app();
    app.open_config_editor();
    app.config_editor_editing = Some(format!("{}TAIL", "界e\u{301}".repeat(60)));
    for (width, height) in [(36, 20), (80, 24), (120, 40)] {
        let (buffer, hits) = render(&app, width, height);
        let (_, y) = target_cell(&buffer, &hits, ui::HitTarget::ConfigRow(0)).unwrap();
        assert!(row_text(&buffer, y).contains("Server URL"));
        let row = y + u16::from(width == 36);
        assert!(
            row_text(&buffer, row).contains("TAIL█"),
            "{}",
            row_text(&buffer, row)
        );
    }
}

fn trigger_alert(app: &mut TuiApp) {
    let now = fixed_now();
    app.finish_fetch_success(
        SensorSnapshot {
            co2: Some(600.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        now - Duration::from_secs(30),
    );
    app.finish_fetch_success(
        SensorSnapshot {
            co2: Some(2200.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        now,
    );
    assert!(app.current_alert().is_some(), "alert should be active");
}

#[test]
fn active_alert_popup_occludes_underlying_rows_in_settings_and_history() {
    struct OcclusionCase {
        name: &'static str,
        open_view: fn(&mut TuiApp),
        width: u16,
        height: u16,
        top_target: ui::HitTarget,
    }

    let cases = [
        OcclusionCase {
            name: "ThemeSettings",
            open_view: |a| a.open_theme_settings(),
            width: 48,
            height: 20,
            top_target: ui::HitTarget::ThemeRow(0),
        },
        OcclusionCase {
            name: "ConfigEditor",
            open_view: |a| a.open_config_editor(),
            width: 48,
            height: 18,
            top_target: ui::HitTarget::ConfigRow(0),
        },
        OcclusionCase {
            name: "History",
            open_view: |a| a.open_history(),
            width: 60,
            height: 20,
            top_target: ui::HitTarget::HistoryRow(0),
        },
    ];

    for case in cases {
        let mut baseline = app();
        (case.open_view)(&mut baseline);
        let (_, baseline_hits) = render(&baseline, case.width, case.height);

        let mut with_alert = app();
        trigger_alert(&mut with_alert);
        (case.open_view)(&mut with_alert);
        let (alert_buffer, alert_hits) = render(&with_alert, case.width, case.height);

        let popup_title_row = (0..case.height)
            .find(|&y| row_text(&alert_buffer, y).contains("AIR QUALITY"))
            .unwrap_or_else(|| panic!("{}: alert popup title not rendered", case.name));

        // At least one previously clickable cell under the alert popup must now
        // be occluded (hit == None).
        let mut occluded_cells = 0usize;
        for y in popup_title_row..case.height {
            for x in 0..case.width {
                if baseline_hits.hit(x, y).is_some() && alert_hits.hit(x, y).is_none() {
                    occluded_cells += 1;
                }
            }
        }
        assert!(
            occluded_cells > 0,
            "{}: expected alert popup at y={popup_title_row} to occlude underlying rows",
            case.name
        );

        // Non-occluded top row remains clickable.
        assert!(
            target_cell(&alert_buffer, &alert_hits, case.top_target).is_some(),
            "{}: top row {:?} should remain clickable above the alert",
            case.name,
            case.top_target
        );
    }
}

#[test]
fn narrow_history_layouts_register_zero_history_row_hit_targets() {
    let app = with_history();

    for (width, height) in [(36, 20), (44, 24)] {
        let (_, hits) = render(&app, width, height);
        for y in 0..height {
            for x in 0..width {
                assert!(
                    !matches!(hits.hit(x, y), Some(ui::HitTarget::HistoryRow(_))),
                    "narrow {width}x{height} History layout registered unexpected HistoryRow hit at ({x},{y}): {:?}",
                    hits.hit(x, y)
                );
            }
        }
    }
}
