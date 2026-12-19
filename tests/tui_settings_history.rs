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
    let (_, flushed, hits) = render_buffers(app, width, height);
    (flushed, hits)
}

/// Returns `(frame_buffer, flushed_buffer, hits)` so tests can inspect
/// wide-character continuation cells before `TestBackend` diffs skip them.
fn render_buffers(app: &TuiApp, width: u16, height: u16) -> (Buffer, Buffer, ui::HitMap) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut hits = ui::HitMap::default();
    let mut frame_buffer = None;
    terminal
        .draw(|frame| {
            ui::draw_with_hits_at(frame, app, &mut hits, fixed_now());
            frame_buffer = Some(frame.buffer_mut().clone());
        })
        .unwrap();
    (
        frame_buffer.expect("frame buffer should be captured"),
        terminal.backend().buffer().clone(),
        hits,
    )
}

fn row_hit_bounds(
    width: u16,
    y: u16,
    hits: &ui::HitMap,
    target: ui::HitTarget,
) -> Option<(u16, u16)> {
    let matching: Vec<u16> = (0..width)
        .filter(|&x| hits.hit(x, y) == Some(target))
        .collect();
    let first = *matching.first()?;
    let last = *matching.last()?;
    assert_eq!(
        matching.len(),
        usize::from(last - first + 1),
        "hit zone for {target:?} on row {y} has interior gaps: {matching:?}"
    );
    if first > 0 {
        assert_eq!(hits.hit(first - 1, y), None, "left bound leaked on row {y}");
    }
    if last + 1 < width {
        assert_eq!(hits.hit(last + 1, y), None, "right bound leaked on row {y}");
    }
    Some((first, last))
}

fn find_box_rect(buffer: &Buffer, title_needle: &str) -> (u16, u16, u16, u16) {
    let top = (0..buffer.area.height)
        .find(|&y| row_text(buffer, y).contains(title_needle))
        .unwrap_or_else(|| panic!("box title {title_needle:?} not rendered"));
    let line = row_text(buffer, top);
    let title_col = line[..line.find(title_needle).unwrap()].chars().count() as u16;
    let left = (0..=title_col)
        .rev()
        .find(|&x| buffer[(x, top)].symbol() == "╭")
        .expect("box top-left corner");
    let right = (title_col..buffer.area.width)
        .find(|&x| buffer[(x, top)].symbol() == "╮")
        .expect("box top-right corner");
    let bottom = ((top + 1)..buffer.area.height)
        .find(|&y| buffer[(left, y)].symbol() == "╰" && buffer[(right, y)].symbol() == "╯")
        .expect("box bottom corners");
    (left, top, right, bottom)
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

    // Wide CJK inline edit must leave blank, themed continuation cells and zero
    // trailing ghost glyphs past the cursor in both Unicode and mono themes.
    for candidate in [theme::Theme::default_theme(), theme::Theme::by_id("mono")] {
        let mut wide_app = self::app();
        wide_app.theme = candidate;
        wide_app.open_config_editor();
        wide_app.config_editor_editing = Some(format!("http://example.com/{}", "界".repeat(24)));
        let (frame_buf, flushed_buf, hits) = render_buffers(&wide_app, 60, 24);
        let (_, edit_y) = target_cell(&flushed_buf, &hits, ui::HitTarget::ConfigRow(0)).unwrap();
        let (min_x, max_x) =
            row_hit_bounds(60, edit_y, &hits, ui::HitTarget::ConfigRow(0)).unwrap();
        let cursor = if candidate.nerd_icons { "█" } else { "_" };
        let value_start = (min_x..=max_x)
            .find(|&x| frame_buf[(x, edit_y)].symbol() == "界")
            .expect("wide CJK tail must render");
        let cursor_x = (value_start..=max_x)
            .find(|&x| frame_buf[(x, edit_y)].symbol() == cursor)
            .expect("edit cursor must render");
        let expected_bg = candidate.selected_style().bg.unwrap();

        let mut x = value_start;
        while x < cursor_x {
            assert_eq!(frame_buf[(x, edit_y)].symbol(), "界");
            assert_eq!(frame_buf[(x + 1, edit_y)].symbol(), " ");
            assert_eq!(frame_buf[(x + 1, edit_y)].bg, expected_bg);
            x += 2;
        }
        for tx in (cursor_x + 1)..=max_x {
            for buf in [&frame_buf, &flushed_buf] {
                assert_eq!(
                    buf[(tx, edit_y)].symbol(),
                    " ",
                    "ghost glyph at ({tx},{edit_y}) in {}",
                    candidate.id
                );
                assert_eq!(buf[(tx, edit_y)].bg, expected_bg);
            }
        }
        // Unstacked spacer row below the edited field must not be clickable.
        for x in 0..60 {
            assert_eq!(hits.hit(x, edit_y + 1), None);
        }
    }
}

fn trigger_alert(app: &mut TuiApp) {
    let now = fixed_now();
    for (co2, age_secs) in [(600.0, 30), (2200.0, 0)] {
        app.finish_fetch_success(
            SensorSnapshot {
                co2: Some(co2),
                ..SensorSnapshot::default()
            },
            Duration::from_millis(50),
            now - Duration::from_secs(age_secs),
        );
    }
    assert!(app.current_alert().is_some(), "alert should be active");
}

struct OcclusionCase {
    name: &'static str,
    open_view: fn(&mut TuiApp),
    width: u16,
    height: u16,
    top_target: ui::HitTarget,
}

#[test]
fn active_alert_popup_occludes_underlying_rows_in_settings_and_history() {
    let cases = [
        OcclusionCase {
            name: "ThemeSettings",
            open_view: TuiApp::open_theme_settings,
            width: 48,
            height: 20,
            top_target: ui::HitTarget::ThemeRow(0),
        },
        OcclusionCase {
            name: "ConfigEditor",
            open_view: TuiApp::open_config_editor,
            width: 48,
            height: 18,
            top_target: ui::HitTarget::ConfigRow(0),
        },
        OcclusionCase {
            name: "History",
            open_view: TuiApp::open_history,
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

        let (left, popup_title_row, right, bottom) = find_box_rect(&alert_buffer, "AIR QUALITY");

        // Every cell inside the rendered alert dialog border must return None,
        // and at least one cell must occlude a previously clickable row.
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
        assert!(
            occluded_cells > 0,
            "{}: popup occluded zero cells",
            case.name
        );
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
