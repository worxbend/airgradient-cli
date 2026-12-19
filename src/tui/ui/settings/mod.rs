//! Full-screen draft settings: shared chrome and dispatch for [`theme`] and [`config`].
//!
//! Rendering never commits a theme or configuration draft; persistence and
//! cancellation remain in [`crate::tui::app`].

mod config;
mod theme;

pub(super) use config::render_config_editor;
pub(super) use theme::render_theme_settings;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::tui::{theme::Theme, ui::components::key_hint};

pub(super) fn settings_regions(inner: Rect) -> [Rect; 3] {
    // At very short sizes the list wins over explanatory copy.
    let heading = if inner.height >= 8 { 2 } else { 0 };
    let controls = if inner.height >= 5 { 2 } else { 0 };
    Layout::vertical([
        Constraint::Length(heading),
        Constraint::Min(1),
        Constraint::Length(controls),
    ])
    .areas(inner)
}

pub(super) fn render_controls(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    nav: &str,
    enter: &str,
) {
    let mut first = key_hint(theme, "j/k", nav);
    first.push(Span::raw("   "));
    first.extend(key_hint(theme, "Enter", enter));
    let mut second = key_hint(theme, "gg/G", "ends");
    second.push(Span::raw("   "));
    second.extend(key_hint(theme, "Esc", "cancel"));
    if area.width >= 64 {
        first.push(Span::raw("   "));
        first.extend(second);
        second = Vec::new();
    }
    frame.render_widget(
        Paragraph::new(vec![Line::from(first), Line::from(second)]).style(theme.surface_style()),
        area,
    );
}
