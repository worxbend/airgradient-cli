//! The full-screen reading chart.
//!
//! The dashboard answers "what is it now" and "which way is it going". This
//! answers "and for how long", which is the question the other two cannot: a
//! CO2 reading of 900 means something different on the way up from a spike
//! that is already subsiding.
//!
//! One metric is plotted at a time, chosen from the list down the left. Pure
//! series math and band segmentation live in [`series`].

mod series;

#[cfg(test)]
mod tests;

use std::time::SystemTime;

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    symbols,
    text::{Line, Span},
    widgets::{Axis, Chart, Dataset, GraphType, Padding, Paragraph},
};

use self::series::{PlotBounds, plot_points, split_into_bands};
use crate::{
    sensors::{Metric, MetricId},
    tui::{
        app::TuiApp,
        theme::{Theme, VisualState},
        ui::{
            components::{key_hints, panel, section, status_badge},
            hit::{HitMap, HitTarget, ScrollWindow},
            screen_inset, widget_gap,
        },
    },
};

/// Width the metric list takes, leaving the rest to the plot.
///
/// Sized to its contents: a selection marker, a space, the longest label
/// ("PM0.3 count", 11), and six columns for a value wide enough for a
/// five-figure particle count — plus the block's border and padding. Too
/// narrow and the values clip, which is worse than not showing them.
const METRIC_LIST_WIDTH: u16 = 26;

/// Columns the label and value get inside the list.
const METRIC_LABEL_WIDTH: usize = 12;
const METRIC_VALUE_WIDTH: usize = 6;

/// Readings below which there is no line to draw: one point is a dot, and it
/// takes two to join a segment between them.
const MIN_PLOTTABLE_READINGS: usize = 2;

pub(super) fn render_history(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    hits: &mut HitMap,
    now: SystemTime,
) {
    let theme = app.theme;
    let area = screen_inset(area);
    let metric_id = app.history_metric_id();
    let metric = app.history_metric();

    let outer = panel(theme, "History", VisualState::Focused).padding(Padding::horizontal(1));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);
    let [heading, content, controls] = Layout::vertical([
        Constraint::Length(if inner.height >= 10 { 2 } else { 0 }),
        Constraint::Min(1),
        Constraint::Length(if inner.height >= 6 { 2 } else { 0 }),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(section(theme, "TELEMETRY", "Recorded readings")),
        heading,
    );
    let keys: &[(&str, &str)] = if controls.width >= 56 {
        &[("j/k", "metric"), ("gg/G", "ends"), ("h/Esc", "close")]
    } else {
        &[("j/k", "metric"), ("h/Esc", "close")]
    };
    frame.render_widget(Paragraph::new(Line::from(key_hints(theme, keys))), controls);

    // On a narrow terminal the plot is worth more than the list: the title bar
    // already names the metric, and j/k still change it.
    if content.width < METRIC_LIST_WIDTH * 2 {
        render_plot(frame, content, app, metric_id, &metric, now);
        return;
    }

    let [list_area, plot_area] = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(widget_gap(content))
        .constraints([
            Constraint::Length(METRIC_LIST_WIDTH),
            Constraint::Min(METRIC_LIST_WIDTH),
        ])
        .areas(content);

    render_metric_list(frame, list_area, app, hits);
    render_plot(frame, plot_area, app, metric_id, &metric, now);
}

/// The metric picker: status-coloured live values and, when height allows,
/// explicit status labels so colour is not the only source of meaning.
fn render_metric_list(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, hits: &mut HitMap) {
    let theme = app.theme;
    let metrics = app.metrics();
    let selected = app.history_cursor.index(metrics.len());

    let block = panel(theme, "Metric", VisualState::Focused).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let row_height = if usize::from(inner.height) >= metrics.len() * 2 {
        2
    } else {
        1
    };
    let window = ScrollWindow::new(inner, metrics.len(), selected, row_height);

    for (index, rect) in window.rows() {
        let metric = metrics.get(MetricId::ALL[index]);
        let row_style = if index == selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };

        let line = Line::from(vec![
            Span::styled(if index == selected { "> " } else { "  " }, row_style),
            Span::styled(format!("{:<METRIC_LABEL_WIDTH$}", metric.label), row_style),
            Span::styled(
                format!("{:>METRIC_VALUE_WIDTH$}", metric.display_value()),
                if index == selected {
                    row_style
                } else {
                    theme.status_style(metric.status)
                },
            ),
        ])
        .style(row_style);
        let mut lines = vec![line];
        if row_height == 2 {
            lines.push(Line::from(Span::styled(
                format!("  {}  {}", metric.status.label(), metric.unit),
                if index == selected {
                    row_style
                } else {
                    theme.muted_style()
                },
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(row_style), rect);
    }
    hits.push_window(window, row_height, HitTarget::HistoryRow);
}

fn render_plot(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    metric_id: MetricId,
    metric: &Metric,
    now: SystemTime,
) {
    let theme = app.theme;
    let block = panel(theme, &plot_title(metric), VisualState::Normal)
        .padding(Padding::horizontal(1))
        .border_style(theme.status_style(metric.status));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let points = plot_points(app, metric_id, now);
    let [summary, graph] = Layout::vertical([
        Constraint::Length(if inner.height >= 7 { 3 } else { 0 }),
        Constraint::Min(1),
    ])
    .areas(inner);
    render_summary(frame, summary, theme, metric, &points);
    if points.len() < MIN_PLOTTABLE_READINGS {
        render_waiting_for_readings(frame, graph, theme, points.len());
        return;
    }

    let Some(bounds) = PlotBounds::of(&points, metric.scale.min()) else {
        return;
    };

    // Band the line by value the way btop and bottom colour their meters: the
    // points are split into one dataset per status band, so a run that climbs
    // out of "Good" changes colour where it crosses rather than being one flat
    // colour chosen from the latest reading. Splitting keeps a shared point at
    // each boundary so the segments join instead of showing a gap.
    let bands = split_into_bands(&points, metric);
    let datasets: Vec<Dataset<'_>> = bands
        .iter()
        .map(|(status, band_points)| {
            Dataset::default()
                .marker(if theme.nerd_icons {
                    symbols::Marker::Braille
                } else {
                    symbols::Marker::Dot
                })
                .graph_type(GraphType::Line)
                .style(theme.status_style(*status))
                .data(band_points)
        })
        .collect();

    frame.render_widget(
        Chart::new(datasets)
            // Chart forwards this explicit fill to its internal Canvas.
            // It must match the surrounding panel, not the page background.
            .style(theme.surface_style().bg(theme.surface()))
            .x_axis(
                Axis::default()
                    .style(theme.border_style())
                    .bounds([bounds.x_min, bounds.x_max])
                    .labels(bounds.x_labels(theme)),
            )
            .y_axis(
                Axis::default()
                    .style(theme.border_style())
                    .bounds([bounds.y_min, bounds.y_max])
                    .labels(bounds.y_labels(theme, metric)),
            )
            // The datasets here are colour bands of one line -- see
            // `split_into_bands` -- not separate named series, so there is
            // nothing a legend could usefully list. Saying so explicitly keeps
            // that true if a band is ever given a name of its own.
            .legend_position(None),
        graph,
    );
}

fn render_summary(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    metric: &Metric,
    points: &[(f64, f64)],
) {
    let mut lines = vec![Line::from(vec![
        Span::styled("Now  ", theme.muted_style()),
        Span::styled(format!("{}  ", metric.reading_text()), theme.value_style()),
        status_badge(theme, metric.status),
    ])];
    let range = points
        .iter()
        .map(|point| point.1)
        .filter(|value| value.is_finite())
        .fold(None, |range, value| {
            Some(match range {
                None => (value, value),
                Some((low, high)) => (f64::min(low, value), f64::max(high, value)),
            })
        });
    if let Some((low, high)) = range {
        let count = if area.width >= 40 {
            format!("   {} readings", points.len())
        } else {
            String::new()
        };
        lines.push(Line::from(Span::styled(
            format!(
                "Low {}   High {}{count}",
                metric.format_reading(low),
                metric.format_reading(high)
            ),
            theme.muted_style(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "Waiting for recorded telemetry",
            theme.muted_style(),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme.surface_style()), area);
}

/// The chart's title: "AQI" / "CO2 (ppm)".
///
/// The metric and its unit only. How far back the plot reaches is on the x
/// axis, which is where it can stay correct as the window fills.
fn plot_title(metric: &Metric) -> String {
    if metric.unit.is_empty() {
        metric.label.to_string()
    } else {
        format!("{} ({})", metric.label, metric.unit)
    }
}

/// What the plot shows before there is anything to plot.
///
/// The chart is fed by a file that previous sessions wrote, so this is only the
/// genuine first run (or a metric this device does not report) rather than
/// something the user sees every launch.
fn render_waiting_for_readings(frame: &mut Frame<'_>, area: Rect, theme: Theme, recorded: usize) {
    let message = if recorded == 0 {
        "No readings recorded for this metric yet.".to_string()
    } else {
        format!("Only {recorded} reading recorded for this metric so far; a line needs two.")
    };

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(message, theme.muted_style())),
            Line::raw(""),
            Line::from(Span::styled(
                "Readings are recorded as they arrive.",
                theme.label_style(),
            )),
            Line::from(Span::styled(
                "History is kept between sessions.",
                theme.muted_style(),
            )),
        ])
        .alignment(Alignment::Center)
        .style(theme.surface_style())
        .wrap(ratatui::widgets::Wrap { trim: true }),
        area,
    );
}
