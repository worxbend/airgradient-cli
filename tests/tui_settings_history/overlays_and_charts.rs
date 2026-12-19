//! Chart surface, tiny-resize, and alert-occlusion tests for settings/history.
//!
//! Verifies history canvas background integrity across every theme, summary
//! statistics, tiny-viewport resilience, and alert hit-target occlusion
//! including at the documented 36x20 minimum terminal size.

use airgradient_cli::tui::{app::TuiApp, theme, ui};
use ratatui::{buffer::Buffer, layout::Rect};

use crate::helpers::{
    app, find_box_rect, render, row_text, target_cell, trigger_alert, with_history,
};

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

fn assert_plot_canvas_surface(
    buffer: &Buffer,
    candidate: theme::Theme,
    label: &str,
) -> (usize, usize) {
    let (left, top, right, bottom) = find_box_rect(buffer, " AQI ");
    let surface = candidate.surface();
    let (mut braille, mut dots) = (0usize, 0usize);
    for cell in &buffer.content {
        assert!(
            candidate.is_background(cell.bg),
            "{} {label}: {:?}",
            candidate.id,
            cell.bg
        );
    }
    for y in (top + 1)..bottom {
        for x in (left + 1)..right {
            let cell = &buffer[(x, y)];
            let symbol = cell.symbol();
            // Summary badge cells use `surface_hi`; canvas cells below the 3-row
            // summary and every plotted point must use `surface()`.
            if y >= top + 4 {
                assert_eq!(
                    cell.bg, surface,
                    "{} {label} hole at ({x},{y})",
                    candidate.id
                );
            }
            if symbol
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
            {
                braille += 1;
                assert_eq!(cell.bg, surface, "braille hole in {}", candidate.id);
            }
            if symbol.contains('\u{2022}') {
                dots += 1;
                assert_eq!(cell.bg, surface, "dot hole in {}", candidate.id);
            }
        }
    }
    (braille, dots)
}

#[test]
fn history_canvas_matches_its_panel_in_every_theme() {
    let mut populated = with_history();
    let mut empty = app();
    empty.open_history();

    for &candidate in theme::ALL {
        populated.theme = candidate;
        let (buffer, _) = render(&populated, 100, 40);
        let (braille, dots) = assert_plot_canvas_surface(&buffer, candidate, "populated");
        if candidate.nerd_icons {
            assert!(braille > 0, "{} lost its Braille plot", candidate.id);
        } else {
            assert_eq!(braille, 0, "TTY-safe charts must not draw braille");
            assert!(dots > 0, "{} lost its DOT (•) plot", candidate.id);
        }

        empty.theme = candidate;
        let (empty_buf, _) = render(&empty, 100, 40);
        let (eb, ed) = assert_plot_canvas_surface(&empty_buf, candidate, "empty");
        assert_eq!((eb, ed), (0, 0), "empty plot should draw no markers");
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

struct OcclusionCase {
    name: &'static str,
    open_view: fn(&mut TuiApp),
    width: u16,
    height: u16,
    top_target: Option<ui::HitTarget>,
    expect_occluded_hits: bool,
}

#[test]
fn active_alert_popup_occludes_underlying_rows_in_settings_and_history() {
    let cases = [
        OcclusionCase {
            name: "ThemeSettings 48x20",
            open_view: TuiApp::open_theme_settings,
            width: 48,
            height: 20,
            top_target: Some(ui::HitTarget::ThemeRow(0)),
            expect_occluded_hits: true,
        },
        OcclusionCase {
            name: "ThemeSettings 36x20",
            open_view: TuiApp::open_theme_settings,
            width: 36,
            height: 20,
            top_target: Some(ui::HitTarget::ThemeRow(0)),
            expect_occluded_hits: true,
        },
        OcclusionCase {
            name: "ConfigEditor 48x18",
            open_view: TuiApp::open_config_editor,
            width: 48,
            height: 18,
            top_target: Some(ui::HitTarget::ConfigRow(0)),
            expect_occluded_hits: true,
        },
        OcclusionCase {
            name: "ConfigEditor 36x20",
            open_view: TuiApp::open_config_editor,
            width: 36,
            height: 20,
            top_target: Some(ui::HitTarget::ConfigRow(0)),
            expect_occluded_hits: true,
        },
        OcclusionCase {
            name: "History 60x20",
            open_view: TuiApp::open_history,
            width: 60,
            height: 20,
            top_target: Some(ui::HitTarget::HistoryRow(0)),
            expect_occluded_hits: true,
        },
        OcclusionCase {
            name: "History 36x20",
            open_view: TuiApp::open_history,
            width: 36,
            height: 20,
            top_target: None,
            expect_occluded_hits: false,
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

        let (left, popup_title_row, right, bottom) = find_box_rect(&alert_buffer, "AIR QUALITY");

        // Every cell inside the rendered alert dialog border must return None,
        // and layouts with underlying clickable rows must occlude at least one.
        let mut occluded_cells = 0usize;
        for y in popup_title_row..=bottom {
            for x in left..=right {
                assert_eq!(
                    alert_hits.hit(x, y),
                    None,
                    "{}: cell ({x},{y}) inside alert popup leaked hit target",
                    case.name
                );
                if baseline_hits.hit(x, y).is_some() {
                    occluded_cells += 1;
                }
            }
        }
        if case.expect_occluded_hits {
            assert!(
                occluded_cells > 0,
                "{}: popup occluded zero cells",
                case.name
            );
        }
        if let Some(top_target) = case.top_target {
            assert!(
                target_cell(&alert_buffer, &alert_hits, top_target).is_some(),
                "{}: top row {top_target:?} should remain clickable above the alert",
                case.name
            );
        }
    }
}

#[test]
fn find_box_rect_tracks_cell_columns_after_wide_and_combining_glyphs() {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 24, 3));
    // Place a combining sequence (`e\u{301}`) in a single cell before the box:
    // `chars().count()` on `row_text` would overcount by 1 column, while cell
    // scanning locates the exact `╭`..`╮` bounds.
    buffer[(0, 0)].set_symbol("e\u{301}");
    for (offset, ch) in "╭─ BOX ─╮".chars().enumerate() {
        buffer[(2 + offset as u16, 0)].set_symbol(&ch.to_string());
    }
    buffer[(2, 2)].set_symbol("╰");
    buffer[(10, 2)].set_symbol("╯");

    assert_eq!(find_box_rect(&buffer, " BOX "), (2, 0, 10, 2));
}
