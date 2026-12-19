//! Command dialog: the existing verb grammar presented as a readable command reference.
//! This is not a second command router; submission still belongs to app::palette.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table},
};

use super::components;
use crate::{
    terminal_text::sanitize_terminal_text,
    tui::{app::TuiApp, command::COMMAND_SPECS, theme::VisualState},
};

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = app.theme;
    let width = area.width.saturating_sub(4).min(78);
    let height = area.height.saturating_sub(4).min(15);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 3,
        width,
        height,
    );
    let inner = components::dialog(
        frame,
        popup,
        components::Dialog::focused(theme, "COMMAND / Type a command"),
    );
    let [input, _, reference, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);

    let safe_input = sanitize_terminal_text(&app.palette_input).into_owned();
    let line = Line::from(vec![
        Span::styled(": ", theme.key_style()),
        Span::styled(safe_input, theme.value_style()),
        Span::styled(
            if theme.nerd_icons { "▎" } else { "_" },
            theme.title_style(),
        ),
    ]);
    components::render_input(frame, input, line, theme.selected_style());

    let query = app.palette_input.split_whitespace().next().unwrap_or("");
    let narrow = reference.width < 48;
    let rows = COMMAND_SPECS
        .iter()
        .filter(|spec| spec.matches_prefix(query))
        .map(|spec| {
            Row::new(vec![
                Cell::from(spec.usage).style(theme.state_style(VisualState::Info)),
                Cell::from(if narrow { "" } else { spec.description }).style(theme.muted_style()),
            ])
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new("Enter runs the typed command; Esc cancels.").style(theme.muted_style()),
            reference,
        );
    } else {
        frame.render_widget(
            Table::new(
                rows,
                [
                    Constraint::Length(if narrow { reference.width } else { 22 }),
                    Constraint::Min(0),
                ],
            )
            .column_spacing(if narrow { 0 } else { 2 })
            .style(theme.raised_style()),
            reference,
        );
    }
    let hints: &[(&str, &str)] = if footer.width >= 47 {
        &[("Enter", "run"), ("Esc", "cancel"), ("Ctrl-u", "clear")]
    } else {
        &[("Enter", "run"), ("Esc", "cancel")]
    };
    frame.render_widget(
        Paragraph::new(Line::from(components::key_hints(theme, hints))),
        footer,
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::refresh_interval::RefreshInterval;

    fn render_palette(input: &str) -> String {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.open_command_palette();
        app.palette_input = input.to_string();

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        terminal
            .draw(|frame| render(frame, frame.area(), &app))
            .expect("render");
        let buffer = terminal.backend().buffer();
        (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn alias_prefixes_match_authoritative_command_specs() {
        for (alias, expected_usage) in [
            ("seturl", "url <URL>"),
            ("interval", "refresh <SECONDS>"),
            ("settings", "config"),
            ("q", "quit"),
        ] {
            let output = render_palette(alias);
            assert!(
                output.contains(expected_usage),
                "alias {alias:?} should keep {expected_usage:?} visible:\n{output}"
            );
        }
    }

    #[test]
    fn palette_input_strips_terminal_escape_sequences() {
        let output = render_palette("url \x1b]52;c;ZGF0YQ==\x07http://host\r\n");
        assert!(output.contains("http://host"), "{output}");
        assert!(!output.contains('\x1b'), "{output:?}");
        assert!(!output.contains("ZGF0YQ=="), "{output}");
    }
}
