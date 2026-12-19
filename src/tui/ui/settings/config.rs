//! Full-screen configuration draft editor.
//!
//! Owns laying out config fields, inline text editing input, validation error
//! feedback, and contextual field help. Sanitizes untrusted draft/error text
//! before painting. Does *not* validate or write config files; see
//! [`crate::tui::app`].

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::{Padding, Paragraph, Wrap},
};

use super::{render_controls, settings_regions};
use crate::{
    device_url::redact_userinfo,
    terminal_text::sanitize_terminal_text,
    tui::{
        app::{ConfigField, TuiApp},
        theme::{Theme, VisualState},
        ui::{
            components::{badge, key_hints, panel, render_input, section},
            hit::{HitMap, HitTarget, ScrollWindow},
            screen_inset,
        },
    },
};

/// Column width reserved for config field labels, so values line up.
const CONFIG_LABEL_WIDTH: usize = 22;

/// Below this form width, labels and values stack onto two rows.
const STACKED_FIELD_WIDTH: u16 = 48;

/// Inner heights below this drop the decorative heading while an error is
/// active so both the selected field and the error fit on 6-10 row terminals.
const COMPACT_ERROR_HEADING_MIN_HEIGHT: u16 = 10;

/// Maximum rows reserved for wrapped validation or save errors.
const MAX_ERROR_ROWS: u16 = 3;

fn config_regions(inner: Rect, has_error: bool) -> [Rect; 3] {
    if has_error && inner.height < COMPACT_ERROR_HEADING_MIN_HEIGHT {
        let controls = if inner.height >= 5 { 2 } else { 0 };
        return Layout::vertical([
            Constraint::Length(0),
            Constraint::Min(1),
            Constraint::Length(controls),
        ])
        .areas(inner);
    }

    settings_regions(inner)
}

pub(in crate::tui::ui) fn render_config_editor(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &TuiApp,
    hits: &mut HitMap,
) {
    let theme = app.theme;
    let area = screen_inset(area);
    let outer = panel(theme, "Config", VisualState::Focused).padding(Padding::horizontal(1));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let has_error = app.config_editor_error.is_some();
    let [heading, content, controls] = config_regions(inner, has_error);
    if heading.height > 0 {
        frame.render_widget(
            Paragraph::new(section(theme, "PREFERENCES", "Unsaved draft")),
            heading,
        );
    }
    if app.config_editor_editing.is_some() {
        let keys = key_hints(theme, &[("Enter", "confirm"), ("Esc", "cancel edit")]);
        frame.render_widget(Paragraph::new(Line::from(keys)), controls);
    } else {
        render_controls(frame, controls, theme, "navigate", "edit/toggle");
    }

    let form = if content.width >= 90 {
        let [form, help] = Layout::horizontal([Constraint::Min(54), Constraint::Length(32)])
            .spacing(1)
            .areas(content);
        render_config_help(frame, help, app);
        form
    } else {
        content
    };
    let min_field_rows = if form.width < STACKED_FIELD_WIDTH {
        2
    } else {
        1
    };
    let error_height = if has_error {
        form.height
            .saturating_sub(min_field_rows)
            .min(MAX_ERROR_ROWS)
    } else {
        0
    };
    let [fields, error] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(error_height)]).areas(form);
    render_config_fields(frame, fields, app, hits);
    if error.height > 0
        && let Some(message) = &app.config_editor_error
    {
        let safe_message = sanitize_terminal_text(message);
        frame.render_widget(
            Paragraph::new(format!("error: {safe_message}"))
                .style(theme.state_style(VisualState::Error))
                .wrap(Wrap { trim: true }),
            error,
        );
    }
}

fn render_config_fields(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, hits: &mut HitMap) {
    let stacked = area.width < STACKED_FIELD_WIDTH;
    let row_height = if stacked || area.height >= (ConfigField::ALL.len() * 2) as u16 {
        2
    } else {
        1
    };
    let painted_height = if stacked { row_height } else { 1 };
    let window = ScrollWindow::new(
        area,
        ConfigField::ALL.len(),
        app.config_field_cursor(),
        row_height,
    );

    for (index, rect) in window.rows() {
        let field = ConfigField::ALL[index];
        let selected = index == app.config_field_cursor();
        let editing = selected && app.config_editor_editing.is_some();
        let style = if selected {
            app.theme.selected_style()
        } else {
            app.theme.raised_style()
        };
        let label_style = if selected {
            style
        } else {
            app.theme.label_style()
        };
        let value_style = if selected {
            style
        } else {
            app.theme.value_style()
        };
        let label = config_field_label(field);
        let cursor = Span::styled(if selected { "> " } else { "  " }, style);
        // Values never wrap: click rectangles are exactly the rendered rows.
        let painted = Rect {
            height: painted_height,
            ..rect
        };
        if editing {
            // Omit `value` from the base paragraph while editing so `render_input`
            // owns the input cells exclusively without double-rendering prefixes.
            let lines = if stacked {
                vec![
                    Line::from(vec![cursor, Span::styled(label, label_style)]),
                    Line::raw(""),
                ]
            } else {
                vec![Line::from(vec![
                    cursor,
                    Span::styled(format!("{label:<CONFIG_LABEL_WIDTH$}"), label_style),
                ])]
            };
            frame.render_widget(Paragraph::new(lines).style(style), painted);
            let offset = if stacked {
                0
            } else {
                CONFIG_LABEL_WIDTH as u16 + 2
            };
            let value_area = Rect::new(
                painted.x + offset,
                painted.y + u16::from(stacked),
                painted.width.saturating_sub(offset),
                1,
            );
            let value = config_field_display_value(app, field, true);
            render_input(frame, value_area, Line::from(value), value_style);
        } else {
            let value = config_field_display_value(app, field, false);
            let lines = if stacked {
                vec![
                    Line::from(vec![cursor, Span::styled(label, label_style)]),
                    Line::from(Span::styled(value, value_style)),
                ]
            } else {
                vec![Line::from(vec![
                    cursor,
                    Span::styled(format!("{label:<CONFIG_LABEL_WIDTH$}"), label_style),
                    Span::styled(value, value_style),
                ])]
            };
            frame.render_widget(Paragraph::new(lines).style(style), painted);
        }
    }
    hits.push_window(window, painted_height, HitTarget::ConfigRow);
}

fn render_config_help(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = app.theme;
    let block = panel(theme, "Field guide", VisualState::Normal).padding(Padding::horizontal(1));
    let text = match app.config_editor_field() {
        ConfigField::ServerUrl => "Device address on your network. Include http:// or https://.",
        ConfigField::RefreshInterval => {
            "Seconds between automatic readings. The current draft does not change the running monitor until saved."
        }
        ConfigField::NotificationsEnabled => {
            "Enable or disable desktop notifications in the saved configuration."
        }
        ConfigField::StartMinimized => "Choose whether the desktop app starts minimized.",
        ConfigField::Theme => {
            "Open the theme gallery. Preview colours live, then confirm your choice."
        }
        ConfigField::SaveAndClose => {
            "Validate and save this draft, then return to the monitor. Esc discards unsaved changes."
        }
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(badge(
                theme,
                if app.config_editor_editing.is_some() {
                    "EDITING"
                } else {
                    "DRAFT"
                },
                VisualState::Info,
            )),
            Line::raw(""),
            Line::from(Span::styled(
                config_field_label(app.config_editor_field()),
                theme.value_style(),
            )),
            Line::raw(""),
            Line::from(text),
            Line::raw(""),
            Line::from(Span::styled(
                "Changes stay local until Save & Close.",
                theme.muted_style(),
            )),
        ])
        .style(theme.surface_style())
        .wrap(Wrap { trim: true })
        .block(block),
        area,
    );
}

fn config_field_label(field: ConfigField) -> &'static str {
    match field {
        ConfigField::ServerUrl => "Server URL",
        ConfigField::RefreshInterval => "Refresh interval (s)",
        ConfigField::NotificationsEnabled => "Notifications enabled",
        ConfigField::StartMinimized => "Start minimized",
        ConfigField::Theme => "Theme",
        ConfigField::SaveAndClose => "[ Save & Close ]",
    }
}

/// Editing values remain model-owned; the appended cursor is presentation only.
fn config_field_display_value(app: &TuiApp, field: ConfigField, editing: bool) -> String {
    if editing {
        let buffer = sanitize_terminal_text(app.config_editor_editing.as_deref().unwrap_or(""));
        let cursor = if app.theme.nerd_icons { "█" } else { "_" };
        return format!("{buffer}{cursor}");
    }
    match field {
        ConfigField::ServerUrl => app
            .config_draft
            .server_url
            .as_deref()
            .map(|url| sanitize_terminal_text(&redact_userinfo(url)).into_owned())
            .unwrap_or_else(|| "(none)".to_string()),
        ConfigField::RefreshInterval => app.config_draft.refresh_interval.to_string(),
        ConfigField::NotificationsEnabled => {
            bool_label(app.config_draft.notifications_enabled).to_string()
        }
        ConfigField::StartMinimized => bool_label(app.config_draft.start_minimized).to_string(),
        ConfigField::Theme => Theme::by_id(&app.config_draft.theme).label.to_string(),
        ConfigField::SaveAndClose => String::new(),
    }
}

fn bool_label(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}
