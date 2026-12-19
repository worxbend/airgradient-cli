//! The top status bar, in its compact and wide-terminal variants.
//!
//! Both variants lead with a powerline dot colored by the current AQI status,
//! mirroring the physical AirGradient device's LED.

use std::time::SystemTime;

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};
use tui_spinner::{FluxSpinner, Spin};

use crate::{
    sensors::{Icons, Status},
    tui::{
        app::TuiApp,
        ui::{
            ADVANCED_LAYOUT_WIDTH, components,
            format::{
                configured_url_text, fetch_status, format_duration, format_system_time_delta,
            },
            gradient,
        },
    },
};

/// The join between the AQI dot and the rest of the bar.
///
/// The powerline triangle is a Private Use Area codepoint, so it only exists
/// in a patched font — in a plain TTY it draws as an empty box. The stand-in
/// is a geometric-shapes triangle, which is in ordinary fonts and reads the
/// same way. Which is used follows the theme, exactly as the metric icons do.
const POWERLINE_SEPARATOR: Icons = Icons {
    nerd: "\u{e0b0}",
    plain: "\u{25b6}",
};

pub(super) fn render_status_line(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, now: SystemTime) {
    if area.width >= ADVANCED_LAYOUT_WIDTH {
        render_showcase_status_line(frame, area, app, now);
        return;
    }

    render_compact_status_line(frame, area, app, now);
}

/// A leading powerline-style dot, colored by AQI status (mirroring the
/// physical AirGradient device's LED — green/yellow/orange/red/purple via
/// `Theme::status_color`), followed by the original compact top-bar
/// content: app name, device URL, refresh interval, fetch status.
fn render_compact_status_line(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, now: SystemTime) {
    let theme = app.theme;
    let refresh = format_duration(app.refresh_interval.as_duration());
    let block = components::block(theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // The spinner is a widget of its own, so the bar reserves a cell for it
    // rather than trying to thread an animated glyph through a `Line`. The
    // cell is only taken while a fetch is in flight; the rest of the time the
    // text simply has it.
    let [text_area, spinner_area] = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(if app.is_fetching { 2 } else { 0 }),
        ])
        .areas(inner);

    let mut line = vec![
        aqi_indicator_dot(app),
        aqi_indicator_separator(app),
        Span::raw(" "),
    ];
    line.extend(wordmark(app));
    line.extend([
        Span::raw("  "),
        Span::styled(configured_url_text(app), theme.muted_style()),
        Span::raw("  |  refresh "),
        Span::styled(refresh, theme.value_style()),
        Span::raw("  |  "),
        fetch_status(app, now),
    ]);

    frame.render_widget(
        Paragraph::new(Line::from(line)).style(theme.panel_style()),
        text_area,
    );
    render_fetch_spinner(frame, spinner_area, app);
}

/// The app name, coloured along a gradient from the theme's accent to its
/// alternate accent — travelling while something is happening, still when the
/// dashboard is idle.
fn wordmark(app: &TuiApp) -> Vec<Span<'static>> {
    gradient::gradient_spans(
        "AirGradient",
        app.theme.accent,
        app.theme.accent_alt,
        app.animation_frame,
    )
}

/// A braille spinner (or ASCII fallback in `mono`) while a request is in flight.
///
/// Turned by `TuiApp::animation_frame`, which only advances while something is
/// animating — so this costs repaints during a fetch and nothing at all
/// between them.
pub(super) fn render_fetch_spinner(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    if !app.is_fetching || area.width == 0 || area.height == 0 {
        return;
    }

    if !app.theme.nerd_icons {
        const ASCII_SPINNER: [&str; 4] = ["-", "\\", "|", "/"];
        let glyph = ASCII_SPINNER[(app.animation_frame as usize) % ASCII_SPINNER.len()];
        frame.render_widget(
            Paragraph::new(Span::styled(glyph, app.theme.accent_style_for_spinner()))
                .style(app.theme.panel_style()),
            area,
        );
        return;
    }

    frame.render_widget(
        FluxSpinner::new(app.animation_frame)
            .spin(Spin::Clockwise)
            .style(app.theme.accent_style_for_spinner()),
        area,
    );
}

/// Wide-screen identity, navigation hints, and acquisition telemetry.
fn render_showcase_status_line(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, now: SystemTime) {
    let theme = app.theme;
    let tabs = Line::from(vec![
        components::tab(theme, "Air Monitor", true),
        components::tab(theme, "h History", false),
        components::tab(theme, "t Themes", false),
        components::tab(theme, "c Config", false),
    ])
    .right_aligned();
    let block = components::block(theme)
        .border_style(theme.active_border_style())
        .title_top(tabs);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [brand, state, timing] = Layout::horizontal([
        Constraint::Length(24),
        Constraint::Min(15),
        Constraint::Length(46),
    ])
    .areas(inner);
    let mut name = vec![aqi_indicator_dot(app), Span::raw(" ")];
    name.extend(wordmark(app));
    frame.render_widget(Paragraph::new(Line::from(name)), brand);
    let status = Line::from(vec![fetch_status(app, now)]);
    frame.render_widget(Paragraph::new(status), state);
    let updated = app
        .last_success_at
        .map(|time| format_system_time_delta(time, now))
        .unwrap_or_else(|| "not yet".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Last updated: ", theme.muted_style()),
            Span::styled(updated, theme.value_style()),
            Span::styled(
                format!(
                    "  /  refresh {}",
                    format_duration(app.refresh_interval.as_duration())
                ),
                theme.muted_style(),
            ),
        ]))
        .alignment(Alignment::Right),
        timing,
    );
}

fn aqi_indicator_dot(app: &TuiApp) -> Span<'static> {
    Span::styled(
        " ● ",
        app.theme
            .badge_style(app.theme.status_color(aqi_status(app))),
    )
}

fn aqi_indicator_separator(app: &TuiApp) -> Span<'static> {
    Span::styled(
        app.theme.icon(POWERLINE_SEPARATOR),
        app.theme.status_style(aqi_status(app)),
    )
}

fn aqi_status(app: &TuiApp) -> Status {
    app.metrics().aqi().status
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{refresh_interval::RefreshInterval, tui::theme::Theme};

    #[test]
    fn mono_fetch_spinner_cycles_ascii_without_braille_glyphs() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.theme = Theme::by_id("mono");
        app.is_fetching = true;

        let expected = ["-", "\\", "|", "/"];
        for (frame_no, glyph) in expected.iter().enumerate() {
            app.animation_frame = frame_no as u64;
            let mut terminal = Terminal::new(TestBackend::new(2, 1)).expect("terminal");
            terminal
                .draw(|frame| render_fetch_spinner(frame, frame.area(), &app))
                .expect("spinner should render");

            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(0, 0)].symbol(), *glyph);
            for cell in &buffer.content {
                assert!(
                    cell.symbol()
                        .chars()
                        .all(|ch| !('\u{2800}'..='\u{28ff}').contains(&ch)),
                    "mono spinner emitted Braille glyph {:?}",
                    cell.symbol()
                );
            }
        }
    }

    #[test]
    fn unicode_fetch_spinner_renders_braille_and_idle_renders_nothing() {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.theme = Theme::default_theme();
        app.is_fetching = true;
        app.animation_frame = 2;

        let mut terminal = Terminal::new(TestBackend::new(2, 1)).expect("terminal");
        terminal
            .draw(|frame| render_fetch_spinner(frame, frame.area(), &app))
            .expect("spinner should render");
        assert!(
            terminal.backend().buffer()[(0, 0)]
                .symbol()
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch))
        );

        app.is_fetching = false;
        let mut idle_terminal = Terminal::new(TestBackend::new(2, 1)).expect("terminal");
        idle_terminal
            .draw(|frame| render_fetch_spinner(frame, frame.area(), &app))
            .expect("idle render");
        assert_eq!(idle_terminal.backend().buffer()[(0, 0)].symbol(), " ");
    }
}
