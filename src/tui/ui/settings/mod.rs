//! Full-screen draft settings: shared chrome and dispatch for [`theme`] and [`config`].
//!
//! Rendering never commits a theme or configuration draft; persistence and
//! cancellation remain in [`crate::tui::app`].

mod config;
mod theme;

#[cfg(test)]
mod tests;

pub(super) use config::render_config_editor;
pub(super) use theme::render_theme_settings;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::Paragraph,
};

use crate::tui::{theme::Theme, ui::components::key_hints};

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
    let lines = if area.width >= 64 {
        vec![Line::from(key_hints(
            theme,
            &[
                ("j/k", nav),
                ("Enter", enter),
                ("gg/G", "ends"),
                ("Esc", "cancel"),
            ],
        ))]
    } else {
        vec![
            Line::from(key_hints(theme, &[("j/k", nav), ("Enter", enter)])),
            Line::from(key_hints(theme, &[("gg/G", "ends"), ("Esc", "cancel")])),
        ]
    };
    frame.render_widget(Paragraph::new(lines).style(theme.surface_style()), area);
}
