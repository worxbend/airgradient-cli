//! Wide cockpit composition. The height budget reserves every telemetry row
//! before giving extra room to the AQI hero; no card is sacrificed to chrome.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{
    sensors::{Metric, MetricId, Metrics},
    tui::{
        app::TuiApp,
        theme::Theme,
        ui::{
            WIDGET_GAP,
            air_monitor_card::{render_air_monitor_aqi_card, render_air_monitor_metric_card},
            components,
            format::configured_url_text,
        },
    },
};

const HERO_METRIC: MetricId = MetricId::Aqi;

const COMFORT_CARDS: [(MetricId, &str); 2] = [
    (MetricId::TemperatureC, "Temperature"),
    (MetricId::Humidity, "Humidity"),
];

const GAS_CARDS: [(MetricId, &str); 3] = [
    (MetricId::Co2, "CO₂"),
    (MetricId::Tvoc, "TVOC"),
    (MetricId::Nox, "NOx"),
];

const PARTICULATE_CARDS: [(MetricId, &str); 4] = [
    (MetricId::Pm03Count, "PM₀․₃ Count"),
    (MetricId::Pm1, "PM₁․₀"),
    (MetricId::Pm25, "PM₂․₅"),
    (MetricId::Pm10, "PM₁₀"),
];

// Compile-time exhaustiveness guard over `MetricId::ALL` so adding a new
// metric cannot compile while silently dropping it from the wide showcase.
const _: () = {
    let mut counts = [0u8; MetricId::ALL.len()];
    counts[HERO_METRIC as usize] += 1;

    let card_groups: [&[(MetricId, &str)]; 3] = [&COMFORT_CARDS, &GAS_CARDS, &PARTICULATE_CARDS];
    let mut group_idx = 0;
    while group_idx < card_groups.len() {
        let group = card_groups[group_idx];
        let mut card_idx = 0;
        while card_idx < group.len() {
            counts[group[card_idx].0 as usize] += 1;
            card_idx += 1;
        }
        group_idx += 1;
    }

    let mut metric_idx = 0;
    while metric_idx < MetricId::ALL.len() {
        assert!(
            counts[MetricId::ALL[metric_idx] as usize] == 1,
            "every MetricId must appear exactly once across the wide showcase groups"
        );
        metric_idx += 1;
    }
};

/// Reserve the small cards first. Even the 28-row wide-layout threshold fits
/// a complete particulate row, unlike an overconstrained stack of fixed rows.
fn dashboard_rows(area: Rect) -> [Rect; 7] {
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(11),
            Constraint::Length(1),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(7),
        ])
        .areas(area)
}

pub(super) fn render_advanced_dashboard(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = app.theme;
    frame.render_widget(Paragraph::new("").style(theme.page_style()), area);
    let [
        source,
        overview,
        hero,
        gases,
        gas_cards,
        particles,
        pm_cards,
    ] = dashboard_rows(area);
    let metrics = app.metrics();

    render_server_url_line(frame, source, app);
    render_section(
        frame,
        overview,
        theme,
        "OVERVIEW",
        "Air quality / indoor comfort",
    );
    let aqi_history = app.metric_history_for(HERO_METRIC);
    render_air_monitor_hero_row(
        frame,
        hero,
        app,
        metrics.get(HERO_METRIC),
        &metrics,
        &aqi_history,
    );
    render_section(
        frame,
        gases,
        theme,
        "GASES",
        "Ventilation / volatile compounds",
    );
    render_card_row(frame, gas_cards, theme, &metrics, &GAS_CARDS);
    render_section(
        frame,
        particles,
        theme,
        "PARTICULATES",
        "Particle count / mass concentration",
    );
    render_card_row(frame, pm_cards, theme, &metrics, &PARTICULATE_CARDS);
}

fn render_section(frame: &mut Frame<'_>, area: Rect, theme: Theme, label: &str, detail: &str) {
    frame.render_widget(
        Paragraph::new(components::section(theme, label, detail)).style(theme.page_style()),
        area,
    );
}

fn render_server_url_line(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = app.theme;
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Server URL: ", theme.label_style()),
            Span::styled(configured_url_text(app), theme.muted_style()),
        ]))
        .style(theme.page_style()),
        area,
    );
}

/// AQI receives the strongest hierarchy; comfort readings stay stacked beside
/// it without paying for separate, mostly empty icon columns.
fn render_air_monitor_hero_row(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    aqi: &Metric,
    metrics: &Metrics,
    aqi_history: &[Option<f64>],
) {
    let [hero, comfort] = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(WIDGET_GAP)
        .constraints([Constraint::Fill(3), Constraint::Fill(2)])
        .areas(area);
    let comfort = Layout::default()
        .direction(Direction::Vertical)
        .spacing(WIDGET_GAP)
        .constraints([Constraint::Fill(1); COMFORT_CARDS.len()])
        .split(comfort);

    render_air_monitor_aqi_card(frame, hero, app, aqi, aqi_history);
    for ((id, title), area) in COMFORT_CARDS.into_iter().zip(comfort.iter()) {
        render_air_monitor_metric_card(frame, *area, app.theme, metrics.get(id), title);
    }
}

/// Keep every metric's column, including missing readings. A sensor dropout
/// changes its value and status, never the spatial map of the dashboard.
fn render_card_row(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    metrics: &Metrics,
    cards: &[(MetricId, &'static str)],
) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .spacing(WIDGET_GAP)
        .constraints(vec![Constraint::Fill(1); cards.len()])
        .split(area);
    for ((id, title), column) in cards.iter().zip(columns.iter()) {
        render_air_monitor_metric_card(frame, *column, theme, metrics.get(*id), title);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{refresh_interval::RefreshInterval, sensors::SensorSnapshot, tui::ui};
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::Duration;

    #[test]
    fn wide_height_budget_keeps_every_card_at_the_layout_threshold() {
        for height in [28, 29, 32, 34, 44, 60] {
            let rows = dashboard_rows(Rect::new(1, 3, 118, height));
            assert!(rows[2].height >= 11);
            assert_eq!(rows[4].height, 6);
            assert_eq!(rows[6].height, 7);
            assert_eq!(rows[6].bottom(), 3 + height);
            assert_eq!(rows.iter().map(|row| row.height).sum::<u16>(), height);
        }
    }

    #[test]
    fn all_wide_readings_and_units_survive_a_120_by_40_frame() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.current_snapshot = Some(SensorSnapshot {
            aqi: Some(42.0),
            co2: Some(612.0),
            tvoc: Some(82.0),
            nox: Some(3.0),
            pm03_count: Some(1_000_000.0),
            pm1: Some(4.1),
            pm25: Some(7.4),
            pm10: Some(9.8),
            temperature_c: Some(22.6),
            humidity: Some(48.1),
        });
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).expect("terminal");
        terminal
            .draw(|frame| ui::draw(frame, &app))
            .expect("render");
        let buffer = terminal.backend().buffer();
        let output = (0..40)
            .map(|y| {
                (0..120)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for reading in [
            "42",
            "612 ppm",
            "82 index",
            "3 index",
            "1000000 count/dL",
            "4.1 ug/m3",
            "7.4 ug/m3",
            "9.8 ug/m3",
            "22.6 C",
            "48.1 %",
        ] {
            assert!(output.contains(reading), "missing {reading:?}\n{output}");
        }
        for heading in ["OVERVIEW", "GASES", "PARTICULATES"] {
            assert!(output.contains(heading), "missing {heading}\n{output}");
        }
    }

    #[test]
    fn wide_and_compact_dashboards_render_in_one_to_one_metric_parity() {
        use std::collections::HashSet;

        let wide_ids: Vec<MetricId> = std::iter::once(HERO_METRIC)
            .chain(COMFORT_CARDS.iter().map(|&(id, _)| id))
            .chain(GAS_CARDS.iter().map(|&(id, _)| id))
            .chain(PARTICULATE_CARDS.iter().map(|&(id, _)| id))
            .collect();
        let wide_set: HashSet<MetricId> = wide_ids.iter().copied().collect();
        let compact_set: HashSet<MetricId> = MetricId::ALL.into_iter().collect();
        assert_eq!(wide_ids.len(), MetricId::ALL.len());
        assert_eq!(wide_set, compact_set);

        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.current_snapshot = Some(SensorSnapshot {
            aqi: Some(43.0),
            co2: Some(617.0),
            tvoc: Some(89.0),
            nox: Some(4.0),
            pm03_count: Some(1234.0),
            pm1: Some(3.7),
            pm25: Some(8.2),
            pm10: Some(11.4),
            temperature_c: Some(21.9),
            humidity: Some(46.3),
        });

        let render = |width: u16, height: u16| {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
            terminal
                .draw(|frame| ui::draw(frame, &app))
                .expect("render");
            let buffer = terminal.backend().buffer();
            (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let compact = render(100, 40);
        let wide = render(120, 40);
        for metric in app.metrics().iter() {
            let reading = metric.reading_text();
            assert!(
                compact.contains(&reading),
                "compact missing {} ({reading}):\n{compact}",
                metric.key
            );
            assert!(
                wide.contains(&reading),
                "wide missing {} ({reading}):\n{wide}",
                metric.key
            );
        }
    }
}
