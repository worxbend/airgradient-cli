//! Scroll-window and hit-target alignment tests for settings and history views.
//!
//! Verifies that scrolled rows map back to absolute model indices across
//! narrow, short, and standard viewports without leaking clickable spacer rows.

use airgradient_cli::tui::{theme, ui};

use crate::helpers::{app, render, row_hit_bounds, row_text, target_cell, with_history};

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

#[test]
fn short_history_list_keeps_scrolled_and_two_row_metrics_clickable() {
    let mut app = with_history();
    let labels: Vec<&str> = app.metrics().iter().map(|m| m.label).collect();

    // 100x12 scrolls 1-row metrics; verify selected AND every visible non-selected row.
    for (index, label) in labels.iter().enumerate() {
        let (buffer, hits) = render(&app, 100, 12);
        let (_, y) = target_cell(&buffer, &hits, ui::HitTarget::HistoryRow(index)).unwrap();
        assert!(row_text(&buffer, y).contains(label));
        let bounds = row_hit_bounds(100, y, &hits, ui::HitTarget::HistoryRow(index)).unwrap();
        assert!(bounds.1 - bounds.0 >= 10);

        let mut visible_others = 0usize;
        for (other, other_label) in labels.iter().enumerate().filter(|&(i, _)| i != index) {
            if let Some((_, oy)) = target_cell(&buffer, &hits, ui::HitTarget::HistoryRow(other)) {
                assert!(row_text(&buffer, oy).contains(other_label));
                assert_eq!(
                    row_hit_bounds(100, oy, &hits, ui::HitTarget::HistoryRow(other)),
                    Some(bounds)
                );
                visible_others += 1;
            }
        }
        assert!(visible_others > 0, "expected scrolled non-selected rows");
        app.history_next_metric();
    }

    // 100x40 renders 2-row metric entries; verify both y and y + 1 across full width.
    let (buffer, hits) = render(&app, 100, 40);
    let mut previous_y: Option<u16> = None;
    for (index, label) in labels.iter().enumerate() {
        let target = ui::HitTarget::HistoryRow(index);
        let (_, y) = target_cell(&buffer, &hits, target).expect("HistoryRow missing at 100x40");
        assert!(row_text(&buffer, y).contains(label));
        let top_bounds = row_hit_bounds(100, y, &hits, target).unwrap();
        let sub_bounds = row_hit_bounds(100, y + 1, &hits, target).unwrap();
        assert_eq!(top_bounds, sub_bounds);
        assert!(top_bounds.1 - top_bounds.0 >= 10);
        if let Some(prev) = previous_y {
            assert_eq!(y, prev + 2, "expected 2-row HistoryRow stride at 100x40");
        }
        previous_y = Some(y);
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
        if width >= 80 {
            // Unstacked spacer row below the edited field must not be clickable.
            for x in 0..width {
                assert_eq!(hits.hit(x, y + 1), None);
            }
        }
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
