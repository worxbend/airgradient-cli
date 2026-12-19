//! Shared visual vocabulary. Components consume semantic intent, never palette literals.

use ratatui::{
    Frame,
    buffer::CellDiffOption,
    layout::Rect,
    style::{Color, Style},
    symbols,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Padding, Paragraph},
};

use crate::{
    sensors::Status,
    terminal_text::sanitize_terminal_text,
    tui::theme::{Theme, VisualState},
};

/// The frame every dashboard widget is drawn inside.
///
/// One definition so the whole screen agrees on a corner style — the top bar
/// used rounded corners while the panels below it used square ones, which read
/// as two different applications stacked on top of each other.
pub(super) fn block(theme: Theme) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_set(symbols::border::ROUNDED)
        .border_style(theme.border_style())
        .style(theme.surface_style())
}

pub(super) fn panel(theme: Theme, title: &str, state: VisualState) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_set(symbols::border::ROUNDED)
        .border_style(if state == VisualState::Normal {
            theme.border_style()
        } else {
            theme.state_style(state)
        })
        .style(theme.surface_style())
        .title(Span::styled(format!(" {title} "), theme.title_style()))
}

pub(super) fn badge(theme: Theme, label: impl Into<String>, state: VisualState) -> Span<'static> {
    badge_with_color(theme, label, theme.state_color(state))
}

/// Severity badge backed by `Theme::status_color` so every dashboard card and
/// chart summary uses the same six-band sensor colour scale.
pub(super) fn status_badge(theme: Theme, status: Status) -> Span<'static> {
    badge_with_color(theme, status.label(), theme.status_color(status))
}

fn badge_with_color(theme: Theme, label: impl Into<String>, color: Color) -> Span<'static> {
    let label = label.into();
    let text = if theme.nerd_icons {
        format!(" {label} ")
    } else {
        format!("[{label}]")
    };
    Span::styled(text, theme.badge_style(color))
}

const KEY_HINT_SEPARATOR: &str = "   ";

/// Keep key and description adjacent in text dumps as well as styled terminals.
pub(super) fn key_hint(theme: Theme, key: &str, label: &str) -> Vec<Span<'static>> {
    vec![
        Span::styled(key.to_owned(), theme.key_style()),
        Span::styled(format!(" {label}"), theme.muted_style()),
    ]
}

/// Joins multiple key hints with the shared spacing separator.
pub(super) fn key_hints(theme: Theme, hints: &[(&str, &str)]) -> Vec<Span<'static>> {
    let mut spans = Vec::with_capacity(hints.len().saturating_mul(3));
    for (index, &(key, label)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw(KEY_HINT_SEPARATOR));
        }
        spans.extend(key_hint(theme, key, label));
    }
    spans
}

pub(super) fn section(theme: Theme, label: &str, detail: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(label.to_owned(), theme.title_style()),
        Span::styled(format!("  /  {detail}"), theme.muted_style()),
    ])
}

pub(super) fn tab(theme: Theme, label: &str, active: bool) -> Span<'static> {
    Span::styled(
        format!(" {label} "),
        if active {
            theme.selected_style()
        } else {
            theme.muted_style()
        },
    )
}

/// A bounded progress meter, with an eighth-cell tip only in the Unicode theme.
pub(super) fn meter(theme: Theme, ratio: f64, width: u16, state: VisualState) -> Line<'static> {
    meter_with_color(theme, Some(ratio), width, theme.state_color(state))
}

/// Severity-coloured progress meter backed by [`Theme::status_color`].
///
/// A missing or non-finite `ratio` draws an all-track empty bar so an absent
/// reading never appears as a filled zero measurement.
pub(super) fn status_meter(
    theme: Theme,
    ratio: Option<f64>,
    width: u16,
    status: Status,
) -> Line<'static> {
    meter_with_color(theme, ratio, width, theme.status_color(status))
}

fn meter_with_color(theme: Theme, ratio: Option<f64>, width: u16, color: Color) -> Line<'static> {
    let ratio = ratio
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 1.0))
        .unwrap_or(0.0);
    let filled = ratio * f64::from(width);
    let spans = (0..width)
        .map(|column| {
            let remaining = (filled - f64::from(column)).clamp(0.0, 1.0);
            let (symbol, is_filled) = meter_cell(theme.nerd_icons, remaining);
            Span::styled(
                symbol,
                Style::default().fg(if is_filled { color } else { theme.track() }),
            )
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

fn meter_cell(nerd_icons: bool, remaining: f64) -> (&'static str, bool) {
    if !nerd_icons {
        return if remaining >= 0.5 {
            ("#", true)
        } else {
            ("-", false)
        };
    }

    if remaining >= 1.0 {
        return ("━", true);
    }

    const PARTIAL: [&str; 7] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (remaining * 8.0) as usize;
    if eighths > 0 {
        (PARTIAL[(eighths - 1).min(PARTIAL.len() - 1)], true)
    } else {
        ("─", false)
    }
}

/// Parameters for a raised overlay dialog frame.
pub(super) struct Dialog<'a> {
    pub(super) theme: Theme,
    pub(super) title: &'a str,
    pub(super) state: VisualState,
}

impl<'a> Dialog<'a> {
    pub(super) fn focused(theme: Theme, title: &'a str) -> Self {
        Self {
            theme,
            title,
            state: VisualState::Focused,
        }
    }
}

/// Clear and repaint overlays: Clear alone introduces terminal-default holes.
pub(super) fn dialog(frame: &mut Frame<'_>, area: Rect, spec: Dialog<'_>) -> Rect {
    frame.render_widget(Clear, area);
    let block = panel(spec.theme, spec.title, spec.state)
        .style(spec.theme.raised_style())
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

/// Keep the cursor visible without starting a viewport inside a wide grapheme.
/// Cell-offset scrolling can round across that boundary and clip the final cell.
pub(super) fn render_input(frame: &mut Frame<'_>, area: Rect, line: Line<'_>, style: Style) {
    let clamped = area.intersection(frame.area());
    if clamped.width == 0 || clamped.height == 0 {
        return;
    }

    // Blank every cell in `clamped` with `style` before drawing so a shorter
    // cropped tail cannot leave behind stale glyphs or wide-char continuation
    // cells, without introducing `Clear`'s `Color::Reset` holes.
    let buffer = frame.buffer_mut();
    for y in clamped.top()..clamped.bottom() {
        for x in clamped.left()..clamped.right() {
            buffer[(x, y)]
                .set_symbol(" ")
                .set_diff_option(CellDiffOption::None)
                .set_style(style);
        }
    }

    if line.width() <= usize::from(clamped.width) {
        frame.render_widget(Paragraph::new(line).style(style), clamped);
        return;
    }
    let graphemes = line.styled_graphemes(style).collect::<Vec<_>>();
    let mut spans = Vec::new();
    let mut width = 0;
    for grapheme in graphemes.into_iter().rev() {
        let span = Span::styled(grapheme.symbol, grapheme.style);
        width += span.width();
        if width > usize::from(clamped.width) {
            break;
        }
        spans.push(span);
    }
    spans.reverse();
    frame.render_widget(Paragraph::new(Line::from(spans)).style(style), clamped);
}

/// Log-style feedback shared by errors and command results; labels carry severity without color.
pub(super) fn log_line(
    theme: Theme,
    label: &str,
    message: &str,
    state: VisualState,
) -> Line<'static> {
    let safe_message = sanitize_terminal_text(message);
    Line::from(vec![
        badge(theme, label, state),
        Span::styled(format!(" {safe_message}"), theme.state_style(state)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_bounded_and_mono_has_no_block_elements() {
        for ratio in [f64::NAN, -1.0, 0.0, 0.17, 1.0, 2.0] {
            let line = meter(Theme::by_id("mono"), ratio, 12, VisualState::Active);
            assert_eq!(line.width(), 12);
            assert!(line.spans.iter().all(|span| span.content.is_ascii()));
        }
        assert_eq!(
            meter(Theme::default_theme(), 0.5, 0, VisualState::Active).width(),
            0
        );
    }

    #[test]
    fn status_badge_uses_theme_status_color_and_mono_brackets() {
        for status in Status::ALL {
            let default = Theme::default_theme();
            let span = status_badge(default, status);
            assert_eq!(span.content, format!(" {} ", status.label()));
            assert_eq!(span.style.fg, Some(default.status_color(status)));

            let mono = Theme::by_id("mono");
            let mono_span = status_badge(mono, status);
            assert_eq!(mono_span.content, format!("[{}]", status.label()));
            assert_eq!(mono_span.style.fg, Some(mono.status_color(status)));
        }
    }

    #[test]
    fn status_meter_uses_status_color_and_renders_empty_track_for_missing_or_non_finite() {
        let theme = Theme::default_theme();
        for status in Status::ALL {
            let line = status_meter(theme, Some(0.5), 10, status);
            assert_eq!(line.width(), 10);
            assert_eq!(line.spans[0].content, "━");
            assert_eq!(line.spans[0].style.fg, Some(theme.status_color(status)));
            assert_eq!(line.spans[9].content, "─");
            assert_eq!(line.spans[9].style.fg, Some(theme.track()));
        }

        for missing in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
        ] {
            let line = status_meter(theme, missing, 8, Status::Unhealthy);
            assert_eq!(line.width(), 8);
            assert!(
                line.spans
                    .iter()
                    .all(|span| span.content == "─" && span.style.fg == Some(theme.track())),
                "missing/non-finite {missing:?} should draw all-track bar: {line:?}"
            );
        }
    }

    #[test]
    fn meter_keeps_glyph_and_color_coupled_at_partial_boundaries() {
        let mono = Theme::by_id("mono");
        let active_mono = mono.state_color(VisualState::Active);
        // width 10, ratio 0.14 -> filled = 1.4: cell 0 is full (1.0), cell 1 has
        // remaining = 0.4 (< 0.5) so it must draw '-' in track colour, not active.
        let mono_line = meter(mono, 0.14, 10, VisualState::Active);
        assert_eq!(mono_line.spans[0].content, "#");
        assert_eq!(mono_line.spans[0].style.fg, Some(active_mono));
        assert_eq!(mono_line.spans[1].content, "-");
        assert_eq!(mono_line.spans[1].style.fg, Some(mono.track()));

        // width 10, ratio 0.15 -> filled = 1.5: cell 1 hits remaining = 0.5 -> filled '#'.
        let mono_half = meter(mono, 0.15, 10, VisualState::Active);
        assert_eq!(mono_half.spans[1].content, "#");
        assert_eq!(mono_half.spans[1].style.fg, Some(active_mono));

        let unicode = Theme::default_theme();
        let active_unicode = unicode.state_color(VisualState::Active);
        // width 10, ratio 0.105 -> filled = 1.05: cell 1 has remaining = 0.05 (< 1/8)
        // so it must render the unfilled track glyph '─' in track colour, never a blank space.
        let unicode_sub_eighth = meter(unicode, 0.105, 10, VisualState::Active);
        assert_eq!(unicode_sub_eighth.spans[0].content, "━");
        assert_eq!(unicode_sub_eighth.spans[0].style.fg, Some(active_unicode));
        assert_eq!(unicode_sub_eighth.spans[1].content, "─");
        assert_eq!(unicode_sub_eighth.spans[1].style.fg, Some(unicode.track()));

        // width 10, ratio 0.115 -> filled = 1.15: cell 1 has remaining = 0.15 (>= 1/8) -> '▏'.
        let unicode_eighth = meter(unicode, 0.115, 10, VisualState::Active);
        assert_eq!(unicode_eighth.spans[1].content, "▏");
        assert_eq!(unicode_eighth.spans[1].style.fg, Some(active_unicode));
    }

    #[test]
    fn key_hints_joins_entries_with_shared_separator() {
        let theme = Theme::default_theme();
        assert!(key_hints(theme, &[]).is_empty());

        let single: String = key_hints(theme, &[("r", "refresh")])
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(single, "r refresh");

        let joined: String = key_hints(theme, &[("Enter", "run"), ("Esc", "cancel")])
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(joined, "Enter run   Esc cancel");
    }

    #[test]
    fn log_line_sanitizes_control_and_escape_sequences() {
        let line = log_line(
            Theme::default_theme(),
            "ERROR",
            "bad \x1b]52;c;ZGF0YQ==\x07url\r\nnext",
            VisualState::Error,
        );
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("bad url next"), "{text:?}");
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }

    #[test]
    fn render_input_blanks_stale_cells_and_wide_continuations_without_reset_holes() {
        use ratatui::{Terminal, backend::TestBackend};

        let theme = Theme::default_theme();
        let style = theme.selected_style();
        let expected_bg = style.bg.expect("selected bg");
        let area = Rect::new(0, 0, 10, 1);

        let mut terminal = Terminal::new(TestBackend::new(10, 1)).expect("terminal");
        let mut frame_buffer = None;
        terminal
            .draw(|frame| {
                // Pre-populate stale ASCII glyphs across the entire area.
                frame.render_widget(
                    Paragraph::new("ABCDEFGHIJ").style(theme.surface_style()),
                    area,
                );
                // 4 wide CJK chars (8 cols) + 1-col cursor = 9 cols (1 short of width 10).
                render_input(
                    frame,
                    area,
                    Line::from(format!("prefix{}█", "界".repeat(8))),
                    style,
                );
                frame_buffer = Some(frame.buffer_mut().clone());
            })
            .expect("render");

        let buffer = frame_buffer.expect("captured frame buffer");
        for x in [0u16, 2, 4, 6] {
            assert_eq!(buffer[(x, 0)].symbol(), "界");
            assert_eq!(buffer[(x + 1, 0)].symbol(), " ");
            assert_eq!(buffer[(x, 0)].bg, expected_bg);
            assert_eq!(buffer[(x + 1, 0)].bg, expected_bg);
        }
        assert_eq!(buffer[(8, 0)].symbol(), "█");
        assert_eq!(buffer[(8, 0)].bg, expected_bg);
        assert_eq!(buffer[(9, 0)].symbol(), " ");
        assert_eq!(buffer[(9, 0)].bg, expected_bg);
    }

    #[test]
    fn render_input_uses_clamped_width_when_area_extends_past_frame_right_edge() {
        use ratatui::{Terminal, backend::TestBackend};

        let theme = Theme::default_theme();
        let style = theme.selected_style();
        let expected_bg = style.bg.expect("selected bg");
        let overflowing_area = Rect::new(2, 0, 16, 1);

        let mut terminal = Terminal::new(TestBackend::new(12, 1)).expect("terminal");
        let mut frame_buffer = None;
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new("0123456789AB").style(theme.surface_style()),
                    frame.area(),
                );
                // Line width is 15 (<= overflowing area.width 16, > clamped width 10),
                // so using unclamped `area` would clip `TAIL█` past the right edge.
                render_input(
                    frame,
                    overflowing_area,
                    Line::from("abcdefghijTAIL█"),
                    style,
                );
                frame_buffer = Some(frame.buffer_mut().clone());
            })
            .expect("render");

        let buffer = frame_buffer.expect("captured frame buffer");
        let clamped_text: String = (2..12).map(|x| buffer[(x, 0)].symbol()).collect();
        assert_eq!(clamped_text, "fghijTAIL█");
        for x in 2..12 {
            assert_eq!(buffer[(x, 0)].bg, expected_bg);
            assert_ne!(buffer[(x, 0)].bg, Color::Reset);
        }
    }
}
