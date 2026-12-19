//! The dashboard body: picks the wide or compact layout, and owns the
//! compact one.
//!
//! The compact layout is the fallback for any terminal too small for the
//! showcase in [`super::air_monitor`]. Layered surfaces and semantic badges
//! retain the cockpit's hierarchy without sacrificing the 36x20 contract.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Padding, Paragraph, Wrap},
};

use crate::{
    sensors::{Metric, MetricId, Metrics},
    tui::{
        app::TuiApp,
        theme::{Theme, VisualState},
        ui::{
            ADVANCED_LAYOUT_HEIGHT, ADVANCED_LAYOUT_WIDTH, air_monitor, components,
            format::aqi_message, gauge, history, vertical_gap, widget_gap,
        },
    },
};

/// Width at or above which the compact grid uses two columns instead of one.
const TWO_COLUMN_GRID_WIDTH: u16 = 72;

/// A grid cell: two lines of text between a top and a bottom border.
const CELL_HEIGHT: u16 = 4;

/// A cell clipped to this height still shows both of its lines; it only loses
/// its bottom border. Anything shorter shows no reading at all.
const MIN_CELL_HEIGHT: u16 = 3;

/// How many grid rows are worth laying out in `height`, given a `gap` between
/// them.
///
/// Rows past this point are not drawn. Handing the layout more rows than fit
/// does not show more readings — each overflow row gets a single line, which
/// is exactly enough for a cell's top border and nothing else, so the grid
/// trails off into a stack of empty box lids.
fn visible_row_count(height: u16, gap: u16) -> usize {
    let mut used: u16 = 0;
    let mut count = 0;

    loop {
        let start = if count == 0 {
            0
        } else {
            used.saturating_add(gap)
        };
        let available = height.saturating_sub(start);
        if available < MIN_CELL_HEIGHT {
            return count;
        }

        used = start.saturating_add(CELL_HEIGHT.min(available));
        count += 1;
    }
}

pub(super) fn render_dashboard(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    if area.width >= ADVANCED_LAYOUT_WIDTH && area.height >= ADVANCED_LAYOUT_HEIGHT {
        air_monitor::render_advanced_dashboard(frame, area, app);
        return;
    }

    render_compact_dashboard(frame, area, app);
}

/// Rows the AQI panel needs for its three lines plus its border.
const AQI_PANEL_HEIGHT: u16 = 7;

/// Rows the panel's text needs when its message wraps onto a second line.
const AQI_TEXT_ROWS_WRAPPED: u16 = 4;

/// Extra rows the AQI panel takes when it can also show the sparkline.
const AQI_SPARKLINE_ROWS: u16 = 4;

/// Whether the compact dashboard can afford the sparkline.
///
/// Only when every metric row still fits underneath it. A reading you cannot
/// see is worse than a trend you cannot see, so the graph is the first thing to
/// give up here — and the full chart (`h`) is a keypress away regardless. The
/// wide showcase layout has fixed rows and spare room in its AQI card, so it
/// shows the sparkline unconditionally.
fn compact_sparkline_rows(area: Rect, metric_count: usize, history: &[Option<f64>]) -> u16 {
    let columns = if area.width >= TWO_COLUMN_GRID_WIDTH {
        2
    } else {
        1
    };
    let full_grid = (metric_count.div_ceil(columns) as u16).saturating_mul(CELL_HEIGHT);
    let required_height = AQI_PANEL_HEIGHT + AQI_SPARKLINE_ROWS + vertical_gap(area) + full_grid;
    let sparkline_probe = Rect::new(0, 0, area.width.saturating_sub(4), AQI_SPARKLINE_ROWS);

    if area.height >= required_height && history::can_render_history(sparkline_probe, history) {
        AQI_SPARKLINE_ROWS
    } else {
        0
    }
}

fn render_compact_dashboard(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let metrics = app.metrics();
    let aqi_history = app.metric_history_for(MetricId::Aqi);
    let sparkline_rows = compact_sparkline_rows(area, metrics.len(), &aqi_history);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .spacing(vertical_gap(area))
        .constraints([
            Constraint::Length(AQI_PANEL_HEIGHT + sparkline_rows),
            // Allow the grid to yield below one cell height so a 9-row
            // dashboard (36x20 with an active error panel) keeps the 7-row AQI
            // panel intact while `render_metric_grid` cleanly skips rows.
            Constraint::Min(0),
        ])
        .split(area);

    render_aqi(frame, chunks[0], metrics.aqi(), app, &aqi_history);
    render_metric_grid(frame, chunks[1], app.theme, &metrics);
}

fn render_aqi(
    frame: &mut Frame<'_>,
    area: Rect,
    metric: &Metric,
    app: &TuiApp,
    history: &[Option<f64>],
) {
    let theme = app.theme;
    let lines = vec![
        Line::from(vec![
            Span::styled("AQI ", theme.label_style()),
            Span::styled(
                metric.display_value(),
                theme
                    .status_style(metric.status)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            components::status_badge(theme, metric.status),
        ]),
        Line::from(Span::styled(aqi_message(app), theme.muted_style())),
        Line::from(vec![
            Span::styled("Trend ", theme.label_style()),
            Span::styled(
                metric.trend.display_symbol(),
                theme.trend_style_for(metric.trend, metric.scale.is_hazard()),
            ),
        ]),
    ];

    let block = components::panel(theme, "Air Quality", VisualState::Normal)
        .padding(Padding::horizontal(1))
        .style(theme.card_surface(metric.status));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Text and the single-row band gauge keep their rows first so taller
    // compact terminals never let the sparkline starve the gauge back to 0.
    let gauge_rows = gauge::SINGLE_ROW.min(inner.height.saturating_sub(AQI_TEXT_ROWS_WRAPPED));
    let history_rows = history::history_rows_beside_text(
        inner.height.saturating_sub(gauge_rows),
        AQI_TEXT_ROWS_WRAPPED,
    );
    let [text_area, meter_area, history_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(AQI_TEXT_ROWS_WRAPPED),
            Constraint::Length(gauge_rows),
            Constraint::Length(history_rows),
        ])
        .areas(inner);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), text_area);
    gauge::render_band_gauge(frame, meter_area, theme, metric);
    history::render_metric_history(frame, history_area, theme, metric, history);
}

fn render_metric_grid(frame: &mut Frame<'_>, area: Rect, theme: Theme, metrics: &Metrics) {
    // The minimum 36x20 dashboard keeps the surrounding panels and controls
    // coherent; lower-priority metric rows may be clipped by this area.
    let column_count = if area.width >= TWO_COLUMN_GRID_WIDTH {
        2
    } else {
        1
    };
    let gap = widget_gap(area);
    let needed_rows = metrics.len().div_ceil(column_count);
    // A gutter between the columns costs a column the grid can spare. A gap
    // between the rows costs a whole row of readings if it pushes the last one
    // off the bottom, so it is only taken when it costs nothing — which is
    // measured against the rows this grid actually has, not against every row
    // the height could hold.
    let fits_with = |gap| visible_row_count(area.height, gap).min(needed_rows);
    let row_gap = if fits_with(gap) == fits_with(0) {
        gap
    } else {
        0
    };
    let row_count = fits_with(row_gap);
    if row_count == 0 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .spacing(row_gap)
        .constraints(vec![Constraint::Length(CELL_HEIGHT); row_count])
        .split(area);

    let column_constraints = [Constraint::Fill(1); 2];

    for (row_area, row_metrics) in rows.iter().zip(metrics.as_slice().chunks(column_count)) {
        // `Fill` rather than `Percentage`: percentages that already add up to
        // 100 leave the layout solver no room for the gutter between them, so
        // the cards end up sharing a seam.
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .spacing(gap)
            .constraints(&column_constraints[..column_count])
            .split(*row_area);

        for (column_area, metric) in columns.iter().zip(row_metrics) {
            render_metric_cell(frame, *column_area, theme, metric);
        }
    }
}

fn render_metric_cell(frame: &mut Frame<'_>, area: Rect, theme: Theme, metric: &Metric) {
    let unit = if metric.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", metric.unit)
    };
    let lines = vec![
        Line::from(vec![
            Span::styled(theme.icon(metric.icon), theme.status_style(metric.status)),
            Span::raw(" "),
            Span::styled(metric.label, theme.label_style()),
            Span::raw("  "),
            components::status_badge(theme, metric.status),
        ]),
        Line::from(vec![
            Span::styled(metric.display_value(), theme.value_style()),
            Span::styled(unit, theme.muted_style()),
            Span::raw("  "),
            Span::styled(
                metric.trend.display_symbol(),
                theme.trend_style_for(metric.trend, metric.scale.is_hazard()),
            ),
        ]),
    ];

    frame.render_widget(
        Paragraph::new(lines).block(
            components::block(theme)
                .style(theme.card_surface(metric.status))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        history::Reading, refresh_interval::RefreshInterval, sensors::SensorSnapshot, tui::ui,
    };

    #[test]
    fn compact_tall_terminal_renders_both_aqi_band_gauge_and_sparkline() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        app.restore_history((0..12).map(|index| {
            Reading::new(
                now - Duration::from_secs((12 - index) * 30),
                SensorSnapshot {
                    aqi: Some(30.0 + index as f64 * 4.0),
                    ..SensorSnapshot::default()
                },
            )
        }));
        app.current_snapshot = Some(SensorSnapshot {
            aqi: Some(74.0),
            ..SensorSnapshot::default()
        });

        let mut terminal = Terminal::new(TestBackend::new(100, 40)).expect("terminal");
        terminal
            .draw(|frame| ui::draw(frame, &app))
            .expect("compact 100x40 should render");
        let buffer = terminal.backend().buffer();
        let output = (0..40)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(
            output.contains('█') && output.contains('░'),
            "compact 100x40 lost the AQI band gauge:\n{output}"
        );
        assert!(
            output.contains("Last 12 readings"),
            "compact 100x40 lost the AQI sparkline:\n{output}"
        );
    }

    #[test]
    fn compact_sparkline_rows_accounts_for_vertical_gap_at_boundary_height() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        app.restore_history((0..6).map(|index| {
            Reading::new(
                now - Duration::from_secs((6 - index) * 30),
                SensorSnapshot {
                    aqi: Some(30.0 + index as f64 * 5.0),
                    ..SensorSnapshot::default()
                },
            )
        }));
        app.current_snapshot = Some(SensorSnapshot {
            aqi: Some(55.0),
            ..SensorSnapshot::default()
        });
        let aqi_history = app.metric_history_for(MetricId::Aqi);
        let metric_count = app.metrics().len();

        // 10 metrics in 2 columns = 5 rows * 4 = 20 rows, plus 7 AQI, 4 sparkline,
        // and 1 vertical gap = 32 rows. At height 31, reserving the sparkline
        // would clip the 5th metric row's bottom border.
        assert_eq!(
            compact_sparkline_rows(Rect::new(0, 0, 100, 31), metric_count, &aqi_history),
            0
        );
        assert_eq!(
            compact_sparkline_rows(Rect::new(0, 0, 100, 32), metric_count, &aqi_history),
            AQI_SPARKLINE_ROWS
        );

        let mut terminal = Terminal::new(TestBackend::new(100, 31)).expect("terminal");
        terminal
            .draw(|frame| render_compact_dashboard(frame, frame.area(), &app))
            .expect("compact 100x31 should render");
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..31)
            .map(|y| (0..100).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let humidity_y = rows
            .iter()
            .position(|row| row.contains("Humidity"))
            .expect("last metric row must remain visible at height 31");
        assert!(
            rows[humidity_y + 2].contains('╰') && rows[humidity_y + 2].contains('╯'),
            "last metric row bottom border was clipped at height 31:\n{}",
            rows.join("\n")
        );
    }

    #[test]
    fn compact_tall_terminal_without_enough_history_does_not_inflate_aqi_panel() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        app.restore_history((0..2).map(|index| {
            Reading::new(
                now - Duration::from_secs((2 - index) * 30),
                SensorSnapshot {
                    aqi: Some(40.0 + index as f64),
                    ..SensorSnapshot::default()
                },
            )
        }));
        app.current_snapshot = Some(SensorSnapshot {
            aqi: Some(41.0),
            ..SensorSnapshot::default()
        });
        let aqi_history = app.metric_history_for(MetricId::Aqi);
        let metric_count = app.metrics().len();

        assert_eq!(
            compact_sparkline_rows(Rect::new(0, 0, 100, 34), metric_count, &aqi_history),
            0
        );

        let mut terminal = Terminal::new(TestBackend::new(100, 34)).expect("terminal");
        terminal
            .draw(|frame| render_compact_dashboard(frame, frame.area(), &app))
            .expect("compact 100x34 should render");
        let buffer = terminal.backend().buffer();
        // AQI panel height is 7 rows (y = 0..=6), so its bottom border sits at y = 6.
        let aqi_bottom: String = (0..100).map(|x| buffer[(x, 6)].symbol()).collect();
        assert!(
            aqi_bottom.starts_with('╰') && aqi_bottom.ends_with('╯'),
            "AQI panel inflated past 7 rows despite < 3 readings; row 6 = {aqi_bottom:?}"
        );
    }
}
