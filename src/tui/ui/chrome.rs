//! Dashboard controls and feedback. Input routing stays in the runtime.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Padding, Paragraph, Wrap},
};

use super::{ADVANCED_LAYOUT_WIDTH, components, format};
use crate::tui::{
    app::{AcquisitionState, PaletteMessageKind, TuiApp},
    theme::{Theme, VisualState},
};

const OPTIONAL_FOOTER_HINTS: &[(&str, &str)] = &[
    ("+/-", "interval"),
    (":", "palette"),
    ("space", "keys"),
    ("h", "history"),
    ("t", "theme"),
    ("c", "config"),
];

const QUIT_HINTS: &[(&str, &str)] = &[("q", "quit"), ("Esc", "quit")];

const ERROR_RECOVERY_HINT: &str = "r retry  ·  c configure";

pub(super) fn render_error(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, message: &str) {
    let theme = app.theme;
    let retrying = matches!(
        app.acquisition_state(),
        AcquisitionState::RetryingInitial | AcquisitionState::RetryingStale
    );
    let (title, badge_label, state, bottom_hint) = if retrying {
        ("Retrying After Error", "RETRY", VisualState::Warning, None)
    } else {
        (
            "Current Error",
            "ERROR",
            VisualState::Error,
            Some(ERROR_RECOVERY_HINT),
        )
    };

    let mut block = components::panel(theme, title, state).padding(Padding::horizontal(1));
    if let Some(hint) = bottom_hint {
        // Pin recovery hints to the bottom border so wrapped error chains never
        // push them off-screen and all inner rows stay available for error text.
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {hint} "),
            theme.muted_style(),
        )));
    }

    frame.render_widget(
        Paragraph::new(components::log_line(theme, badge_label, message, state))
            .block(block)
            .wrap(Wrap { trim: true }),
        area,
    );
}

pub(super) fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = app.theme;
    let mut block = components::block(theme).padding(Padding::horizontal(1));
    let inner_width = usize::from(block.inner(area).width);
    if area.width >= ADVANCED_LAYOUT_WIDTH {
        block = block.title(Span::styled(
            format!(" {} ", format::footer_status(app)),
            theme.muted_style(),
        ));
    }
    if let Some(message) = &app.palette_message {
        let state = match message.kind {
            PaletteMessageKind::Error => VisualState::Error,
            PaletteMessageKind::Success => VisualState::Success,
        };
        block = block.title_bottom(components::log_line(theme, "COMMAND", &message.text, state));
    }
    frame.render_widget(
        Paragraph::new(footer_hints(theme, inner_width))
            .style(theme.footer_style())
            .block(block),
        area,
    );
}

/// Packs optional shortcuts into `max_width` while always preserving refresh
/// and exit controls.
fn footer_hints(theme: Theme, max_width: usize) -> Line<'static> {
    let mut selected = vec![("r", "refresh")];
    let mut line = build_footer_line(theme, &selected);

    for &hint in OPTIONAL_FOOTER_HINTS {
        selected.push(hint);
        let candidate = build_footer_line(theme, &selected);
        if candidate.width() <= max_width {
            line = candidate;
        } else {
            selected.pop();
        }
    }

    line
}

fn build_footer_line(theme: Theme, leading: &[(&str, &str)]) -> Line<'static> {
    let mut hints = Vec::with_capacity(leading.len() + QUIT_HINTS.len());
    hints.extend_from_slice(leading);
    hints.extend_from_slice(QUIT_HINTS);
    Line::from(components::key_hints(theme, &hints))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        device_url::DeviceUrl, refresh_interval::RefreshInterval, sensors::SensorSnapshot,
    };

    fn configured_app() -> TuiApp {
        TuiApp::new(
            Some(DeviceUrl::parse("http://192.168.1.201").expect("url")),
            RefreshInterval::clamping(Duration::from_secs(30)),
        )
    }

    fn render_to_text(width: u16, height: u16, draw: impl FnOnce(&mut Frame<'_>)) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal.draw(draw).expect("render");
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

    #[test]
    fn footer_packs_optional_hints_without_losing_quit_controls() {
        let theme = Theme::default_theme();

        let narrow = footer_hints(theme, 32);
        let narrow_text: String = narrow.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(narrow_text, "r refresh   q quit   Esc quit");
        assert!(narrow.width() <= 32);

        let wide = footer_hints(theme, 120);
        let wide_text: String = wide.spans.iter().map(|s| s.content.as_ref()).collect();
        for expected in [
            "r refresh",
            "+/- interval",
            ": palette",
            "space keys",
            "h history",
            "t theme",
            "c config",
            "q quit",
            "Esc quit",
        ] {
            assert!(wide_text.contains(expected), "{wide_text:?}");
        }
    }

    #[test]
    fn wide_footer_shows_status_title_and_compact_footer_omits_it() {
        let app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        let compact = render_to_text(ADVANCED_LAYOUT_WIDTH - 1, 3, |frame| {
            render_footer(frame, frame.area(), &app);
        });
        assert!(!compact.contains("Waiting for measurements."), "{compact}");

        let wide = render_to_text(ADVANCED_LAYOUT_WIDTH, 3, |frame| {
            render_footer(frame, frame.area(), &app);
        });
        assert!(wide.contains("Waiting for measurements."), "{wide}");
    }

    #[test]
    fn footer_status_covers_all_acquisition_states() {
        let unconfigured = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        assert_eq!(
            format::footer_status(&unconfigured),
            "Waiting for measurements."
        );

        let mut app = configured_app();
        assert_eq!(format::footer_status(&app), "Waiting for measurements.");

        app.is_fetching = true;
        assert_eq!(format::footer_status(&app), "Fetching measurements…");

        app.is_fetching = false;
        app.current_snapshot = Some(SensorSnapshot::default());
        assert_eq!(format::footer_status(&app), "Latest measurements loaded.");

        app.is_fetching = true;
        assert_eq!(format::footer_status(&app), "Fetching measurements…");

        app.current_error = Some("timeout".to_string());
        assert_eq!(
            format::footer_status(&app),
            "Last successful measurements retained."
        );

        app.is_fetching = false;
        assert_eq!(
            format::footer_status(&app),
            "Last successful measurements retained."
        );

        app.current_snapshot = None;
        assert_eq!(
            format::footer_status(&app),
            "No successful measurements yet."
        );

        app.is_fetching = true;
        assert_eq!(
            format::footer_status(&app),
            "No successful measurements yet."
        );
    }

    #[test]
    fn render_error_distinguishes_idle_error_from_retrying_state() {
        let mut app = configured_app();
        app.current_error = Some("connection refused".to_string());

        let idle = render_to_text(60, 5, |frame| {
            render_error(frame, frame.area(), &app, "connection refused")
        });
        assert!(idle.contains("Current Error"), "{idle}");
        assert!(idle.contains("ERROR"), "{idle}");
        assert!(idle.contains("connection refused"), "{idle}");
        assert!(idle.contains("r retry"), "{idle}");

        app.is_fetching = true;
        let retrying = render_to_text(60, 5, |frame| {
            render_error(frame, frame.area(), &app, "connection refused")
        });
        assert!(retrying.contains("Retrying After Error"), "{retrying}");
        assert!(retrying.contains("RETRY"), "{retrying}");
        assert!(retrying.contains("connection refused"), "{retrying}");
        assert!(!retrying.contains("r retry"), "{retrying}");
    }

    #[test]
    fn render_error_pins_recovery_hints_for_long_wrapped_error_chains() {
        let long_chain = "failed to fetch http://192.168.1.201/measures/current: \
            error sending request for url (http://192.168.1.201/measures/current): \
            client error (Connect): tcp connect error: No route to host (os error 113) \
            after retrying local LAN socket";
        assert!(long_chain.len() >= 220);

        for theme in [Theme::default_theme(), Theme::by_id("mono")] {
            let mut app = configured_app();
            app.theme = theme;
            app.current_error = Some(long_chain.to_string());

            for width in [80u16, 36u16] {
                let rendered = render_to_text(width, 5, |frame| {
                    render_error(frame, frame.area(), &app, long_chain)
                });
                let rows: Vec<&str> = rendered.lines().collect();
                assert_eq!(rows.len(), 5, "{rendered}");
                assert!(rows[0].contains("Current Error"), "{rendered}");
                assert!(rows[1].contains("ERROR"), "{rendered}");
                assert!(
                    rows[4].contains("r retry") && rows[4].contains("c configure"),
                    "recovery hints clipped on {width}x5 ({}):\n{rendered}",
                    theme.id
                );
            }
        }
    }
}
