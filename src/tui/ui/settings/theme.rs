//! Theme picker and live palette preview.
//!
//! Owns the theme list, swatch rendering, and specimen preview pane. Does *not*
//! persist theme choices or manage preview rollback; see [`crate::tui::app`].

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Padding, Paragraph},
};

use super::{render_controls, settings_regions};
use crate::{
    sensors::Status,
    tui::{
        app::TuiApp,
        theme::{self, Theme, VisualState},
        ui::{
            components::{key_hint, meter, panel, section, status_badge},
            hit::{HitMap, HitTarget, ScrollWindow},
            screen_inset, widget_gap,
        },
    },
};

pub(in crate::tui::ui) fn render_theme_settings(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    hits: &mut HitMap,
) {
    let theme = app.theme;
    let area = screen_inset(area);
    let outer = panel(theme, "Themes", VisualState::Focused).padding(Padding::horizontal(1));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);
    let [heading, content, controls] = settings_regions(inner);
    frame.render_widget(
        Paragraph::new(section(theme, "APPEARANCE", "Live preview")),
        heading,
    );
    render_controls(frame, controls, theme, "preview", "apply");

    // Keep the names readable before spending columns on a second panel.
    if content.width < 72 {
        render_theme_list(frame, content, app, hits);
    } else {
        let [list, preview] = Layout::default()
            .direction(Direction::Horizontal)
            .spacing(widget_gap(content))
            .constraints([Constraint::Length(38), Constraint::Min(30)])
            .areas(content);
        render_theme_list(frame, list, app, hits);
        render_theme_preview(frame, preview, theme);
    }
}

fn render_theme_list(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, hits: &mut HitMap) {
    let theme = app.theme;
    let selected = app.theme_cursor();
    let block = panel(theme, "Themes", VisualState::Focused)
        .padding(Padding::horizontal(1))
        .title_bottom(Line::from(Span::styled(
            format!(" {} / {} ", selected + 1, theme::ALL.len()),
            theme.muted_style(),
        )));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let window = ScrollWindow::new(inner, theme::ALL.len(), selected, 1);

    for (index, rect) in window.rows() {
        let candidate = &theme::ALL[index];
        let is_selected = index == selected;
        let style = if is_selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };
        let swatch = if theme.nerd_icons { "█" } else { "#" };
        let mut spans = vec![Span::styled(if is_selected { "> " } else { "  " }, style)];
        // Never sacrifice a name for decoration on tiny terminals.
        if inner.width >= 24 {
            for color in [
                candidate.accent,
                candidate.success,
                candidate.warning,
                candidate.danger,
            ] {
                spans.push(Span::styled(swatch, Style::default().fg(color)));
            }
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(candidate.label, style));
        frame.render_widget(Paragraph::new(Line::from(spans)).style(style), rect);
    }
    hits.push_window(window, 1, HitTarget::ThemeRow);
}

/// A small dashboard specimen rather than a palette of unexplained colours.
fn render_theme_preview(frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let block = panel(
        theme,
        &format!("Preview: {}", theme.label),
        VisualState::Normal,
    )
    .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        section(theme, "AirGradient", "AIR MONITOR"),
        Line::raw(""),
        Line::from(vec![
            Span::styled("AQI 42  ", theme.value_style()),
            status_badge(theme, Status::Good),
        ]),
        meter(
            theme,
            42.0 / 500.0,
            inner.width.min(32),
            VisualState::Success,
        ),
        Line::from(Span::styled(
            "Latest air quality reading.",
            theme.muted_style(),
        )),
        Line::raw(""),
        section(theme, "STATUS", "Colour with meaning"),
        Line::from(vec![
            status_badge(theme, Status::Good),
            Span::raw(" "),
            status_badge(theme, Status::Moderate),
        ]),
        Line::from(vec![
            status_badge(theme, Status::Unhealthy),
            Span::raw(" "),
            status_badge(theme, Status::Unknown),
        ]),
        Line::raw(""),
        section(theme, "INTERACTION", "Focus and selection"),
        Line::from(Span::styled(" > selected row ", theme.selected_style())),
        Line::from(vec![
            Span::styled("label text  ", theme.label_style()),
            Span::styled("value text", theme.value_style()),
        ]),
        Line::from(Span::styled("muted text", theme.muted_style())),
        Line::raw(""),
        Line::from(key_hint(theme, "Enter", "apply this theme")),
        Line::from(Span::styled(
            "Esc restores your previous theme.",
            theme.muted_style(),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).style(theme.surface_style()), inner);
}
