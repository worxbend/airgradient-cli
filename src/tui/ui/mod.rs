//! Frame rendering for the TUI.
//!
//! This module owns only the top-level dispatch: which screen the current
//! [`TuiApp`] state maps to, shared layout spacing, and how the dashboard
//! screen's vertical bands are sized. Every surface delegates to a sibling
//! module:
//!
//! - [`status_line`] — the top bar and fetch spinner
//! - [`dashboard`] / [`air_monitor`] / [`air_monitor_card`] — compact and wide metric layouts
//! - [`chrome`] — error panel and footer
//! - [`command_palette`] / [`leader`] / [`toast`] — floating overlays and alerts
//! - [`chart`] / [`gauge`] / [`history`] — history plot, banded gauge, and sparkline
//! - [`settings`] — the full-screen theme picker and config editor
//! - [`splash`] — the startup animation
//! - [`components`] / [`format`] / [`gradient`] / [`hit`] — shared visual primitives, copy, and hit-testing

mod air_monitor;
mod air_monitor_card;
mod chart;
mod chrome;
mod command_palette;
mod components;
mod dashboard;
mod format;
mod gauge;
mod gradient;
mod history;
mod hit;
mod leader;
mod settings;
mod splash;
mod status_line;
mod toast;

pub use super::{MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH};
pub use hit::{HitMap, HitTarget};

use std::time::SystemTime;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

use crate::tui::{
    app::{TuiApp, View},
    theme::Theme,
};

/// Terminal width at or above which the wide "Air Monitor" showcase layout
/// replaces the compact one. The showcase rows need roughly this much width
/// before the metric cards stop truncating their labels.
pub(super) const ADVANCED_LAYOUT_WIDTH: u16 = 112;

/// Terminal height the showcase dashboard needs for its fixed row stack
/// (URL line, hero row, gas row, PM row, and the spacers between them).
pub(super) const ADVANCED_LAYOUT_HEIGHT: u16 = 28;

/// The gap, in cells, between neighbouring widgets and around the edge of the
/// screen.
///
/// Every panel is drawn inside its own border, so without a gap two panels
/// share a seam and read as one box with a line through it. One cell of empty
/// background between them is what separates them into distinct widgets.
pub(super) const WIDGET_GAP: u16 = 1;

/// The horizontal gap `area` can afford: a gutter between side-by-side
/// widgets, or a margin at the edge of the screen.
///
/// Space spent on gaps is space not spent on readings, and a terminal at the
/// documented 36x20 minimum needs every cell it has, so narrow areas get
/// none. Note this asks about the area being divided, not the whole screen —
/// a widget only takes a gutter it can pay for itself.
pub(super) fn widget_gap(area: Rect) -> u16 {
    if area.width >= GAP_MIN_WIDTH {
        WIDGET_GAP
    } else {
        0
    }
}

/// The vertical gap `area` can afford between stacked widgets.
///
/// Separate from [`widget_gap`] because the two are not equally affordable: a
/// column of background costs a little truncation, while a row of background
/// costs a whole line of a reading, and terminals are far shorter than they
/// are wide.
pub(super) fn vertical_gap(area: Rect) -> u16 {
    if area.height >= GAP_MIN_HEIGHT {
        widget_gap(area)
    } else {
        0
    }
}

/// Insets a full-screen view so it does not sit flush against the terminal
/// edge, matching the margin the dashboard gets from [`widget_gap`].
pub(super) fn screen_inset(area: Rect) -> Rect {
    let horizontal = widget_gap(area);
    let vertical = vertical_gap(area);

    Rect {
        x: area.x.saturating_add(horizontal),
        y: area.y.saturating_add(vertical),
        width: area.width.saturating_sub(horizontal * 2),
        height: area.height.saturating_sub(vertical * 2),
    }
}

const GAP_MIN_WIDTH: u16 = 60;
const GAP_MIN_HEIGHT: u16 = 24;

/// Extra height the dashboard needs before it can also afford a gap *above and
/// below* each band, on top of the side margins [`widget_gap`] grants.
///
/// Vertical room is the scarcer of the two: the showcase layout's row stack
/// already fills a 40-row terminal, so rows are only given away where losing
/// four of them does not start clipping cards.
const VERTICAL_GAP_MIN_HEIGHT: u16 = 44;

/// Rows the status line occupies: one line of text inside its border.
const STATUS_LINE_HEIGHT: u16 = 3;

/// Rows the footer occupies: one line of key hints inside its border.
const FOOTER_HEIGHT: u16 = 3;

/// Rows the error panel takes when there is an error to show: a bordered block
/// around the message and the hint beneath it.
const ERROR_PANEL_HEIGHT: u16 = 5;

/// Renders one frame of whatever screen the app is currently showing.
///
/// Screens are mutually exclusive and checked in priority order: splash wins
/// over everything, then the full-screen settings views, then the size guard,
/// and finally the dashboard with its optional error and palette bands.
pub fn draw(frame: &mut Frame<'_>, app: &TuiApp) {
    draw_with_hits(frame, app, &mut HitMap::default());
}

/// Draws a frame and records where the clickable things ended up.
///
/// The production runtime uses this so mouse clicks can be resolved against
/// the frame the user is actually looking at; callers that do not handle mouse
/// input can use [`draw`] and ignore the map.
pub fn draw_with_hits(frame: &mut Frame<'_>, app: &TuiApp, hits: &mut HitMap) {
    draw_with_hits_at(frame, app, hits, SystemTime::now());
}

/// Render with one explicit clock instant, for reproducible previews and tests.
/// Production callers use draw_with_hits; no model or scheduling state changes.
pub fn draw_with_hits_at(frame: &mut Frame<'_>, app: &TuiApp, hits: &mut HitMap, now: SystemTime) {
    hits.clear();

    let area = frame.area();

    // A terminal can report a zero-sized viewport — during a resize, or from a
    // PTY whose window size was never set. Every renderer below assumes it has
    // at least one cell to draw into, and ratatui panics on a write outside
    // the buffer, so there is nothing to do but return.
    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = app.theme;

    // Every screen paints an opaque, theme-colored backdrop first so
    // nothing is ever terminal-transparent.
    frame.render_widget(Paragraph::new("").style(theme.page_style()), area);

    if let Some(frame_no) = app.splash_frame {
        splash::render_splash(frame, area, theme, frame_no);
        return;
    }

    match app.view {
        View::ThemeSettings => settings::render_theme_settings(frame, area, app, hits),
        View::ConfigEditor => settings::render_config_editor(frame, area, app, hits),
        View::History => chart::render_history(frame, area, app, hits, now),
        View::CommandPalette | View::Dashboard => {
            if area.width < MIN_TERMINAL_WIDTH || area.height < MIN_TERMINAL_HEIGHT {
                render_terminal_too_small(frame, area, theme);
                return;
            }

            render_dashboard_screen(frame, area, app, now);

            // Drawn last so the which-key popup sits above the dashboard.
            if app.leader_pending && app.view == View::Dashboard {
                leader::render_leader_popup(frame, area, app);
            }
        }
    }

    // The alert reaches every screen, because the point of it is that it finds
    // you while you are looking at something else — including the theme picker
    // or the chart.
    toast::render_alert(frame, area, app, hits);
}

/// Dashboard bands keep their geometry while dialogs float above the readings.
///
/// Fixed chrome heights (status, optional error panel, and footer) are
/// satisfied before the dashboard absorbs the remaining rows via
/// `Constraint::Fill(1)`. Using `Constraint::Min` here outweighs
/// `Constraint::Length` in ratatui 0.30 and crushes a 3-row chrome band at
/// 36x20 when an error panel is active (`3 + 10 + 5 + 3 = 21 > 20`).
fn render_dashboard_screen(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, now: SystemTime) {
    let has_error = app.current_error.is_some();
    let side_gap = widget_gap(area);
    let band_gap = if area.height >= VERTICAL_GAP_MIN_HEIGHT {
        side_gap
    } else {
        0
    };
    let [
        status_area,
        _,
        dashboard_area,
        _,
        error_area,
        _,
        footer_area,
    ] = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(side_gap)
        .vertical_margin(band_gap)
        .constraints([
            Constraint::Length(STATUS_LINE_HEIGHT),
            Constraint::Length(band_gap),
            Constraint::Fill(1),
            Constraint::Length(if has_error { band_gap } else { 0 }),
            Constraint::Length(if has_error { ERROR_PANEL_HEIGHT } else { 0 }),
            Constraint::Length(band_gap),
            Constraint::Length(FOOTER_HEIGHT),
        ])
        .areas(area);

    status_line::render_status_line(frame, status_area, app, now);
    dashboard::render_dashboard(frame, dashboard_area, app);
    if let Some(error) = app.current_error.as_deref() {
        chrome::render_error(frame, error_area, app, error);
    }
    chrome::render_footer(frame, footer_area, app);
    if app.view == View::CommandPalette {
        command_palette::render(frame, area, app);
    }
}

fn render_terminal_too_small(frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let lines = vec![
        Line::from(Span::styled("Terminal too small", theme.error_style())),
        Line::from(Span::styled(
            format!("Minimum {}x{}", MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT),
            theme.muted_style(),
        )),
    ];

    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.surface_style())
            .wrap(Wrap { trim: true }),
        area,
    );
}
