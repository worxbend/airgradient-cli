//! The trend sparkline: a metric's recent readings drawn as a bar graph.
//!
//! Fed by `TuiApp::metric_history`, which keeps the last several dozen
//! successful readings. The dashboard already answers "what is it now" (the
//! value) and "which way is it going" (the trend arrow); this answers "and for
//! how long", which is the question the other two cannot — a CO2 reading of
//! 900 means something different on the way up from a spike that is already
//! subsiding.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    symbols,
    text::{Line, Span},
    widgets::{Paragraph, Sparkline},
};

use crate::{sensors::Metric, tui::theme::Theme};

/// Rows the graph needs before it is worth drawing: one caption, and at least
/// two for bars — a one-row sparkline can only be present or absent, which says
/// less than the trend arrow already does.
pub(super) const MIN_HISTORY_HEIGHT: u16 = 3;

/// Rows beyond which a sparkline stops gaining from the extra height. Past
/// this it is competing with the text above it for no benefit.
const MAX_HISTORY_HEIGHT: u16 = 6;

/// The rows to give a sparkline sharing a panel with `text_rows` of text.
///
/// Zero when the text's own worst case — every line wrapped — would not leave
/// enough behind. The text is what the panel is for; the graph takes what is
/// spare and nothing more.
pub(super) fn history_rows_beside_text(available: u16, text_rows: u16) -> u16 {
    let spare = available.saturating_sub(text_rows);

    if spare >= MIN_HISTORY_HEIGHT {
        spare.min(MAX_HISTORY_HEIGHT)
    } else {
        0
    }
}

/// Readings below which there is no shape to show yet. Two points is a line
/// segment, not a trend.
const MIN_READINGS: usize = 3;

/// Fractional readings survive the trip through `Sparkline`'s integer bars by
/// being scaled up first: PM2.5 values of 7.4 and 7.8 are two different bar
/// heights at this resolution and the same one without it.
const FIXED_POINT: f64 = 100.0;

/// Narrowest area worth drawing a sparkline into.
const MIN_HISTORY_WIDTH: u16 = 8;

/// Single-column ASCII bar progression for the TTY-safe `mono` theme so
/// Unicode Block Elements (U+2580..=U+259F) never leak into plain terminals.
const ASCII_BAR_SET: symbols::bar::Set<'static> = symbols::bar::Set {
    full: "#",
    seven_eighths: "#",
    three_quarters: "=",
    five_eighths: "=",
    half: "+",
    three_eighths: "-",
    one_quarter: ":",
    one_eighth: ".",
    empty: " ",
};

/// The slice of `history` that actually fits in `area`, newest reading last.
///
/// The graph is one bar per cell, so only the most recent `area.width` readings
/// are ever drawn. Both the guard and the renderer take their window from here,
/// so they cannot disagree about which readings are in play.
fn visible_window(area: Rect, history: &[Option<f64>]) -> &[Option<f64>] {
    let dropped = history.len().saturating_sub(usize::from(area.width));
    &history[dropped..]
}

/// Whether `history` has enough in it, and `area` enough room, to draw.
///
/// The reading count is taken over the *visible* window rather than the whole
/// history. A history that is long but whose recent tail is all absent readings
/// has nothing to plot, and the bounds computed from such a window would be
/// infinite.
pub(super) fn can_render_history(area: Rect, history: &[Option<f64>]) -> bool {
    area.height >= MIN_HISTORY_HEIGHT
        && area.width >= MIN_HISTORY_WIDTH
        && visible_window(area, history)
            .iter()
            .flatten()
            .filter(|value| value.is_finite())
            .count()
            >= MIN_READINGS
}

/// Draws `history` as a captioned sparkline, newest reading at the right.
///
/// Bar heights are relative to the tallest reading *in this window*, not to the
/// metric's health scale. Drawing an AQI window against its full 0-500 range
/// would flatten every ordinary reading onto the floor and show nothing at all;
/// the caption carries the absolute numbers so the shape can be read without
/// the axis being misleading.
pub(super) fn render_metric_history(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    metric: &Metric,
    history: &[Option<f64>],
) {
    if !can_render_history(area, history) {
        return;
    }

    // Guarded above, so this window holds at least `MIN_READINGS` values and
    // the bounds taken from it below are finite.
    let window = visible_window(area, history);

    let [caption_area, bars_area] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(2)])
        .areas(area);

    let peak = window
        .iter()
        .flatten()
        .copied()
        .filter(|value| value.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    let low = window
        .iter()
        .flatten()
        .copied()
        .filter(|value| value.is_finite())
        .fold(f64::INFINITY, f64::min);

    frame.render_widget(
        Paragraph::new(Line::from(caption_spans(
            theme,
            metric,
            window.len(),
            low,
            peak,
        )))
        .style(theme.raised_style()),
        caption_area,
    );

    let bars: Vec<Option<u64>> = window
        .iter()
        .map(|value| {
            value
                .filter(|v| v.is_finite())
                .map(|v| (v.max(0.0) * FIXED_POINT) as u64)
        })
        .collect();

    let (bar_set, absent_symbol) = if theme.nerd_icons {
        (symbols::bar::NINE_LEVELS, "·")
    } else {
        (ASCII_BAR_SET, "-")
    };

    frame.render_widget(
        Sparkline::default()
            .data(bars)
            .bar_set(bar_set)
            // A flat run would otherwise be scaled against itself and drawn at
            // full height, which reads as "at maximum" rather than "steady".
            .max(((peak.max(low * 2.0)).max(1.0) * FIXED_POINT) as u64)
            .style(theme.status_style(metric.status))
            .absent_value_style(theme.muted_style())
            .absent_value_symbol(absent_symbol)
            .direction(ratatui::widgets::RenderDirection::LeftToRight),
        bars_area,
    );
}

/// "Last 12 readings   4 - 47" — how many, and the range they covered, so the
/// bars can be read as values rather than only as a shape.
fn caption_spans(
    theme: Theme,
    metric: &Metric,
    count: usize,
    low: f64,
    peak: f64,
) -> Vec<Span<'static>> {
    let unit = if metric.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", metric.unit)
    };

    vec![
        Span::styled(format!("Last {count} readings"), theme.label_style()),
        Span::raw("   "),
        Span::styled(format!("{}{unit}", format_bound(low)), theme.muted_style()),
        Span::styled(" - ", theme.muted_style()),
        Span::styled(format!("{}{unit}", format_bound(peak)), theme.value_style()),
    ]
}

/// One decimal only when it says something, so a caption of whole-numbered
/// readings does not read as `47.0 - 47.0`.
fn format_bound(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    fn area(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn needs_room_and_readings_before_it_will_draw() {
        let enough = [Some(1.0), Some(2.0), Some(3.0)];

        assert!(can_render_history(area(20, 3), &enough));
        // Too short, too narrow, too few readings.
        assert!(!can_render_history(area(20, 2), &enough));
        assert!(!can_render_history(area(7, 3), &enough));
        assert!(!can_render_history(area(20, 3), &[Some(1.0), Some(2.0)]));
    }

    #[test]
    fn readings_scrolled_out_of_the_window_do_not_keep_the_graph_alive() {
        // A long history whose recent tail is all absent readings: the sensor
        // dropped out a while ago. Counting over the whole history would say
        // "plenty of readings" while the window that actually gets drawn holds
        // none, and the min/max folds over an empty window return infinities —
        // a caption reading "inf - -inf" and every bar the same height.
        let mut history = vec![Some(1.0), Some(2.0), Some(3.0), Some(4.0)];
        history.extend(std::iter::repeat_n(None, 10));

        // Width 10 keeps only the trailing ten entries, all of them absent.
        assert!(!can_render_history(area(10, 3), &history));
        // Wide enough to reach back to the real readings, so it draws again.
        assert!(can_render_history(area(20, 3), &history));
    }

    #[test]
    fn absent_readings_do_not_count_toward_the_minimum() {
        // Three entries but only two readings: a device that dropped a sensor
        // must not make the graph appear with a hole where its data is.
        let sparse = [Some(1.0), None, Some(3.0)];

        assert!(!can_render_history(area(20, 3), &sparse));
        assert!(can_render_history(
            area(20, 3),
            &[Some(1.0), None, Some(3.0), Some(4.0)]
        ));
    }

    #[test]
    fn a_sparkline_only_takes_rows_the_text_does_not_need() {
        // Text needing 5 of 12 rows leaves 7, capped at the useful maximum.
        assert_eq!(history_rows_beside_text(12, 5), MAX_HISTORY_HEIGHT);
        // Exactly enough to clear the minimum.
        assert_eq!(history_rows_beside_text(8, 5), 3);
        // One short of it: the text keeps everything.
        assert_eq!(history_rows_beside_text(7, 5), 0);
        assert_eq!(history_rows_beside_text(5, 5), 0);
        assert_eq!(history_rows_beside_text(3, 5), 0);
    }

    #[test]
    fn bounds_drop_the_decimal_when_it_says_nothing() {
        assert_eq!(format_bound(47.0), "47");
        assert_eq!(format_bound(47.04), "47");
        assert_eq!(format_bound(7.4), "7.4");
    }

    fn aqi_metric() -> Metric {
        let snapshot = crate::sensors::SensorSnapshot {
            aqi: Some(42.0),
            ..crate::sensors::SensorSnapshot::default()
        };
        crate::sensors::metrics(&snapshot, None).aqi().clone()
    }

    #[test]
    fn absent_slots_use_single_cell_symbols_and_mono_avoids_block_elements() {
        use ratatui::{Terminal, backend::TestBackend};

        let metric = aqi_metric();
        let history = [Some(12.0), None, Some(28.0), None, Some(45.0), Some(38.0)];

        for (theme, expected_absent) in [(Theme::default_theme(), "·"), (Theme::by_id("mono"), "-")]
        {
            let mut terminal = Terminal::new(TestBackend::new(20, 4)).expect("terminal");
            terminal
                .draw(|frame| {
                    render_metric_history(frame, frame.area(), theme, &metric, &history);
                })
                .expect("render");
            let buffer = terminal.backend().buffer();

            // Absent slots sit on the bottom sparkline row (y = 3) at columns 1 and 3.
            for absent_col in [1u16, 3u16] {
                let symbol = buffer[(absent_col, 3)].symbol();
                assert_eq!(symbol, expected_absent, "theme {}", theme.id);
                assert!(
                    symbol.chars().count() <= 1,
                    "absent cell symbol {symbol:?} must fit in one terminal column"
                );
            }

            if !theme.nerd_icons {
                for y in 1..4 {
                    for x in 0..20 {
                        let symbol = buffer[(x, y)].symbol();
                        assert!(
                            symbol
                                .chars()
                                .all(|ch| !('\u{2580}'..='\u{259f}').contains(&ch)),
                            "mono sparkline leaked Unicode Block Element {symbol:?} at ({x},{y})"
                        );
                        assert!(
                            symbol.is_ascii(),
                            "mono sparkline bar cell {symbol:?} at ({x},{y}) must be ASCII"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn non_finite_readings_are_ignored_in_guard_caption_and_bars() {
        use ratatui::{Terminal, backend::TestBackend};

        let only_non_finite = [Some(f64::NAN), Some(f64::INFINITY), Some(f64::NEG_INFINITY)];
        assert!(!can_render_history(area(20, 3), &only_non_finite));

        let two_finite_plus_bad = [
            Some(10.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(20.0),
            Some(f64::NEG_INFINITY),
        ];
        assert!(!can_render_history(area(20, 3), &two_finite_plus_bad));

        let mixed = [
            Some(12.0),
            Some(f64::NAN),
            Some(24.0),
            Some(f64::INFINITY),
            Some(36.0),
            Some(f64::NEG_INFINITY),
        ];
        assert!(can_render_history(area(30, 4), &mixed));

        let metric = aqi_metric();
        let mut terminal = Terminal::new(TestBackend::new(30, 4)).expect("terminal");
        terminal
            .draw(|frame| {
                render_metric_history(frame, frame.area(), Theme::default_theme(), &metric, &mixed);
            })
            .expect("render");
        let buffer = terminal.backend().buffer();
        let caption: String = (0..30).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(
            caption.contains("12 - 36"),
            "unexpected caption: {caption:?}"
        );
        assert!(!caption.contains("inf") && !caption.contains("NaN"));
        for bad_col in [1u16, 3u16, 5u16] {
            assert_eq!(buffer[(bad_col, 3)].symbol(), "·");
        }
    }
}
