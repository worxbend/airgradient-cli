//! Command dialog: the existing verb grammar presented as a readable command reference.
//! This is not a second command router; submission still belongs to app::palette.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table, Wrap},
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

    let safe_input = sanitize_terminal_text(&app.palette_input);
    let line = Line::from(vec![
        Span::styled(": ", theme.key_style()),
        Span::styled(safe_input.as_ref(), theme.value_style()),
        Span::styled(
            if theme.nerd_icons { "▎" } else { "_" },
            theme.title_style(),
        ),
    ]);
    components::render_input(frame, input, line, theme.selected_style());

    let query = safe_input.split_whitespace().next().unwrap_or("");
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
            Paragraph::new("Enter runs the typed command; Esc cancels.")
                .style(theme.muted_style())
                .wrap(Wrap { trim: true }),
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

    use ratatui::{Terminal, backend::TestBackend, style::Color};

    use super::*;
    use crate::{
        refresh_interval::RefreshInterval,
        tui::theme::{self, Theme},
    };

    fn render_palette_at(input: &str, width: u16, height: u16, theme: Theme) -> String {
        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        app.theme = theme;
        app.open_command_palette();
        app.palette_input = input.to_string();

        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| render(frame, frame.area(), &app))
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
    }

    fn render_palette(input: &str) -> String {
        render_palette_at(input, 80, 24, Theme::default_theme())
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

    #[test]
    fn palette_filtering_uses_sanitized_input_so_display_and_matches_agree() {
        let output = render_palette("\x1b[31murl");
        assert!(output.contains(": url"), "{output}");
        assert!(output.contains("url <URL>"), "{output}");
        assert!(!output.contains("Return to your terminal"), "{output}");
    }

    #[test]
    fn unmatched_query_wraps_fallback_hint_at_standard_and_minimum_sizes() {
        for (width, height) in [(80, 24), (36, 20)] {
            let output = render_palette_at("nonexistent", width, height, Theme::default_theme());
            assert!(
                output.contains("Enter runs the typed"),
                "{width}x{height} clipped leading hint:\n{output}"
            );
            assert!(
                output.contains("Esc cancels."),
                "{width}x{height} clipped trailing hint:\n{output}"
            );
        }
    }

    #[test]
    fn narrow_palette_suppresses_descriptions_and_compact_footer_drops_clear_hint() {
        // inner.width = area.width - 8 (4 popup margin + 2 border + 2 padding).
        let wide = render_palette_at("", 56, 24, Theme::default_theme());
        assert!(wide.contains("Return to your terminal"), "{wide}");
        assert!(wide.contains("Ctrl-u clear"), "{wide}");

        // inner.width == 47: narrow (< 48) hides descriptions; footer (>= 47) keeps Ctrl-u.
        let mid = render_palette_at("", 55, 24, Theme::default_theme());
        assert!(mid.contains("quit"), "{mid}");
        assert!(!mid.contains("Return to your terminal"), "{mid}");
        assert!(mid.contains("Ctrl-u clear"), "{mid}");

        // inner.width == 46: footer (< 47) drops Ctrl-u while keeping Enter/Esc.
        let compact = render_palette_at("", 54, 24, Theme::default_theme());
        assert!(compact.contains("quit"), "{compact}");
        assert!(!compact.contains("Return to your terminal"), "{compact}");
        assert!(!compact.contains("Ctrl-u"), "{compact}");
        assert!(compact.contains("Enter run"), "{compact}");
        assert!(compact.contains("Esc cancel"), "{compact}");
    }

    #[test]
    fn palette_clears_underlay_and_preserves_semantic_backgrounds_across_themes() {
        for theme in theme::ALL {
            let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
            app.theme = *theme;
            app.open_command_palette();
            app.palette_input = "unknown-verb".to_string();

            let mut terminal = Terminal::new(TestBackend::new(60, 20)).expect("terminal");
            terminal
                .draw(|frame| {
                    frame.render_widget(
                        Paragraph::new(vec![Line::raw("X".repeat(60)); 20])
                            .style(theme.page_style()),
                        frame.area(),
                    );
                    render(frame, frame.area(), &app);
                })
                .expect("render");
            let buffer = terminal.backend().buffer();
            // Center of dialog must be cleared of underlay and painted with raised surface.
            assert_ne!(buffer[(30, 8)].symbol(), "X");
            assert_eq!(buffer[(30, 8)].bg, theme.surface_hi());
            for cell in &buffer.content {
                assert!(
                    theme.is_background(cell.bg),
                    "{} leaked background {:?}",
                    theme.id,
                    cell.bg
                );
                if theme.id == "mono" {
                    assert!(!matches!(cell.fg, Color::Rgb(..)));
                    assert!(!matches!(cell.bg, Color::Rgb(..)));
                    assert!(
                        cell.symbol()
                            .chars()
                            .all(|ch| !('\u{e000}'..='\u{f8ff}').contains(&ch)),
                        "mono palette emitted PUA glyph {:?}",
                        cell.symbol()
                    );
                }
            }
        }
    }
}
