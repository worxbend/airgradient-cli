//! What each event does to the model, one handler per view.
//!
//! Pure state transitions: no clock, no network, no terminal. The loop that
//! decides *when* to call these — and that owns the fetch, the refresh
//! schedule and the screen — lives in [`super::event_loop`].
//!
//! Keeping the two apart is what lets the view bindings be read and changed
//! without stepping through async code, and what lets them be reasoned about
//! as plain functions of `(event, app)`.

use crate::tui::{
    app::{PaletteOutcome, TuiApp, View},
    runtime::event::ViewEvent,
};

/// What the loop should do after applying an event to the app model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EventOutcome {
    /// App state changed — redraw and keep going.
    Redraw,
    /// The key was not bound in this view; nothing to repaint.
    Unchanged,
    Quit,
}

/// Applies the events that only move view state around — no clock, no network.
///
/// Events that mean the same thing everywhere are handled once, up front; the
/// rest are dispatched to the one view that binds them. Organising it this way
/// round matters: this used to be a match on the *event* with a nested match on
/// `app.view` inside eleven of its arms, so adding a view meant finding and
/// editing all eleven.
pub(super) fn apply_view_event(event: ViewEvent, app: &mut TuiApp) -> EventOutcome {
    if let Some(outcome) = apply_global_event(event, app) {
        return outcome;
    }

    match app.view {
        View::ThemeSettings => apply_theme_settings_event(event, app),
        View::ConfigEditor => apply_config_editor_event(event, app),
        View::CommandPalette => apply_command_palette_event(event, app),
        View::History => apply_history_event(event, app),
        View::Dashboard => EventOutcome::Unchanged,
    }
}

/// The events that mean the same thing in every view. `None` hands the event
/// to the active view handler below.
fn apply_global_event(event: ViewEvent, app: &mut TuiApp) -> Option<EventOutcome> {
    match event {
        ViewEvent::OpenPalette => {
            app.open_command_palette();
            Some(EventOutcome::Redraw)
        }
        ViewEvent::ToggleThemeSettings => {
            if app.view == View::ThemeSettings {
                app.close_theme_settings();
            } else {
                app.open_theme_settings();
            }
            Some(EventOutcome::Redraw)
        }
        ViewEvent::ToggleConfigEditor => {
            if app.view == View::ConfigEditor {
                app.close_config_editor();
            } else {
                app.open_config_editor();
            }
            Some(EventOutcome::Redraw)
        }
        ViewEvent::ToggleHistory => {
            if app.view == View::History {
                app.close_history();
            } else {
                app.open_history();
            }
            Some(EventOutcome::Redraw)
        }
        ViewEvent::ToggleLeader => {
            app.toggle_leader();
            Some(EventOutcome::Redraw)
        }
        ViewEvent::Escape if app.leader_pending => {
            app.cancel_leader();
            Some(EventOutcome::Redraw)
        }
        ViewEvent::Escape
        | ViewEvent::NavUp
        | ViewEvent::NavDown
        | ViewEvent::NavFirst
        | ViewEvent::NavLast
        | ViewEvent::NavHalfPage(_)
        | ViewEvent::Confirm
        | ViewEvent::PaletteChar(_)
        | ViewEvent::PaletteBackspace
        | ViewEvent::DeleteWordBefore
        | ViewEvent::ClearLine => None,
    }
}

fn apply_theme_settings_event(event: ViewEvent, app: &mut TuiApp) -> EventOutcome {
    match event {
        ViewEvent::Escape => app.close_theme_settings(),
        ViewEvent::NavUp => app.theme_cursor_up(),
        ViewEvent::NavDown => app.theme_cursor_down(),
        ViewEvent::NavFirst => app.theme_cursor_first(),
        ViewEvent::NavLast => app.theme_cursor_last(),
        ViewEvent::NavHalfPage(direction) => app.theme_cursor_half_page(direction.as_sign()),
        ViewEvent::Confirm => app.confirm_theme_settings(),
        _ => return EventOutcome::Unchanged,
    }

    EventOutcome::Redraw
}

fn apply_config_editor_event(event: ViewEvent, app: &mut TuiApp) -> EventOutcome {
    match event {
        ViewEvent::Escape if app.config_editor_editing.is_some() => {
            app.config_editor_cancel_edit();
        }
        ViewEvent::Escape => app.close_config_editor(),
        ViewEvent::NavUp => app.config_editor_nav_up(),
        ViewEvent::NavDown => app.config_editor_nav_down(),
        ViewEvent::NavFirst => app.config_editor_nav_first(),
        ViewEvent::NavLast => app.config_editor_nav_last(),
        ViewEvent::NavHalfPage(direction) => app.config_editor_half_page(direction.as_sign()),
        ViewEvent::Confirm => app.config_editor_confirm(),
        ViewEvent::PaletteChar(c) => app.config_editor_push_char(c),
        ViewEvent::PaletteBackspace => app.config_editor_backspace(),
        ViewEvent::DeleteWordBefore => app.config_editor_delete_word(),
        ViewEvent::ClearLine => app.config_editor_clear_line(),
        _ => return EventOutcome::Unchanged,
    }

    EventOutcome::Redraw
}

/// The chart binds the same motions as the other modal views; here they move
/// between metrics rather than between rows of a list.
fn apply_history_event(event: ViewEvent, app: &mut TuiApp) -> EventOutcome {
    match event {
        ViewEvent::Escape => app.close_history(),
        ViewEvent::NavUp => app.history_previous_metric(),
        ViewEvent::NavDown => app.history_next_metric(),
        ViewEvent::NavFirst => app.history_first_metric(),
        ViewEvent::NavLast => app.history_last_metric(),
        ViewEvent::NavHalfPage(direction) => app.history_half_page(direction.as_sign()),
        _ => return EventOutcome::Unchanged,
    }

    EventOutcome::Redraw
}

fn apply_command_palette_event(event: ViewEvent, app: &mut TuiApp) -> EventOutcome {
    match event {
        ViewEvent::Escape => app.close_command_palette(),
        ViewEvent::Confirm => {
            if app.palette_submit() == PaletteOutcome::Quit {
                return EventOutcome::Quit;
            }
        }
        ViewEvent::PaletteChar(c) => app.palette_push_char(c),
        ViewEvent::PaletteBackspace => app.palette_backspace(),
        ViewEvent::DeleteWordBefore => app.palette_delete_word(),
        ViewEvent::ClearLine => app.palette_clear_line(),
        _ => return EventOutcome::Unchanged,
    }

    EventOutcome::Redraw
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::refresh_interval::RefreshInterval;

    use super::*;

    fn test_app() -> TuiApp {
        TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)))
    }

    #[test]
    fn escape_dispatches_per_view_and_is_unchanged_on_idle_dashboard() {
        let mut app = test_app();
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Unchanged
        );

        app.toggle_leader();
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert!(!app.leader_pending);

        app.open_theme_settings();
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert_eq!(app.view, View::Dashboard);

        app.open_history();
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert_eq!(app.view, View::Dashboard);

        app.open_command_palette();
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert_eq!(app.view, View::Dashboard);

        app.open_config_editor();
        app.config_editor_confirm();
        assert!(app.config_editor_editing.is_some());
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert!(app.config_editor_editing.is_none());
        assert_eq!(app.view, View::ConfigEditor);
        assert_eq!(
            apply_view_event(ViewEvent::Escape, &mut app),
            EventOutcome::Redraw
        );
        assert_eq!(app.view, View::Dashboard);
    }
}
