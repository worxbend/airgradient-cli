//! Theme-driven air-quality notifications.
//!
//! The third-party toaster fixes its border colors and leaves the underlying
//! dashboard visible. This renderer uses the same raised panel and severity
//! tokens as the rest of the cockpit. The app's alert queue and expiry are
//! deliberately untouched: drawing is a pure projection of the current alert.

use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Clear, Paragraph, Wrap},
};

use crate::{
    terminal_text::sanitize_terminal_text,
    tui::{
        app::{AirAlert, AlertKind, TuiApp},
        theme::{Theme, VisualState},
        ui::{components, hit::HitMap},
    },
};

struct Notification<'a> {
    theme: Theme,
    label: &'a str,
    message: &'a str,
    state: VisualState,
}

pub(super) fn render_alert(frame: &mut Frame<'_>, area: Rect, app: &TuiApp, hits: &mut HitMap) {
    let Some(alert) = app.current_alert() else {
        return;
    };
    let (state, label) = alert_presentation(alert);
    render_notification(
        frame,
        area,
        Notification {
            theme: app.theme,
            label,
            message: &alert.message,
            state,
        },
        hits,
    );
}

/// A reusable, stateless notification surface; severity is textual as well as
/// colored, so a monochrome terminal retains the meaning of an alert.
fn render_notification(
    frame: &mut Frame<'_>,
    area: Rect,
    notification: Notification<'_>,
    hits: &mut HitMap,
) {
    if area.is_empty() {
        return;
    }
    let Notification {
        theme,
        label,
        message,
        state,
    } = notification;
    let message = sanitize_terminal_text(message);
    let margin = u16::from(area.width >= 36 && area.height >= 10);
    let width = (Line::raw(message.as_ref())
        .width()
        .saturating_add(4)
        .clamp(30, 58) as u16)
        .min(area.width.saturating_sub(margin * 2));
    let height = 7.min(area.height.saturating_sub(margin * 2));
    let popup = Rect::new(
        area.right().saturating_sub(width + margin),
        area.bottom().saturating_sub(height + margin),
        width,
        height,
    );

    hits.block(popup);
    if width < 8 || height < 4 {
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Paragraph::new(message.as_ref())
                .style(theme.raised_style().patch(theme.state_style(state)))
                .wrap(Wrap { trim: true }),
            popup,
        );
        return;
    }

    let inner = components::dialog(
        frame,
        popup,
        components::Dialog {
            theme,
            title: "AIR QUALITY",
            state,
        },
    );
    frame.render_widget(
        Paragraph::new(Line::from(components::badge(
            theme,
            label.to_owned(),
            state,
        )))
        .style(theme.raised_style()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    // Give long messages every available row on a short terminal. Normal
    // sizes leave a quiet line between the severity badge and the reading.
    let gap = u16::from(inner.height >= 5);
    let message_area = Rect::new(
        inner.x,
        inner.y + 1 + gap,
        inner.width,
        inner.height.saturating_sub(1 + gap),
    );
    frame.render_widget(
        Paragraph::new(message.as_ref())
            .style(theme.raised_style())
            .wrap(Wrap { trim: true }),
        message_area,
    );
}

fn alert_presentation(alert: &AirAlert) -> (VisualState, &'static str) {
    use crate::sensors::Status;

    match alert.kind {
        AlertKind::Recovered => (VisualState::Success, "RECOVERED"),
        AlertKind::Worsened => match alert.status {
            Status::Unhealthy | Status::VeryUnhealthy => (VisualState::Error, "UNHEALTHY"),
            _ => (VisualState::Warning, "ATTENTION"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sensors::Status, tui::theme};
    use ratatui::{Terminal, backend::TestBackend, style::Color};
    use std::time::UNIX_EPOCH;

    fn alert(kind: AlertKind, status: Status) -> AirAlert {
        AirAlert {
            metric_key: "pm25",
            kind,
            status,
            message: "PM2.5 is Unhealthy — 58.2 ug/m3".to_string(),
            raised_at: UNIX_EPOCH,
        }
    }

    #[test]
    fn severity_matches_the_existing_alert_contract() {
        for status in [Status::Unhealthy, Status::VeryUnhealthy] {
            assert_eq!(
                alert_presentation(&alert(AlertKind::Worsened, status)).0,
                VisualState::Error
            );
        }
        assert_eq!(
            alert_presentation(&alert(AlertKind::Worsened, Status::Elevated)).0,
            VisualState::Warning
        );
        assert_eq!(
            alert_presentation(&alert(AlertKind::Recovered, Status::Good)).0,
            VisualState::Success
        );
    }

    #[test]
    fn notifications_clear_underlying_text_and_use_theme_surfaces() {
        for theme in theme::ALL {
            for state in [
                VisualState::Warning,
                VisualState::Error,
                VisualState::Success,
            ] {
                let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
                terminal
                    .draw(|frame| {
                        frame.render_widget(
                            Paragraph::new(vec![Line::raw("X".repeat(80)); 24])
                                .style(theme.page_style()),
                            frame.area(),
                        );
                        let mut hits = HitMap::default();
                        render_notification(
                            frame,
                            frame.area(),
                            Notification {
                                theme: *theme,
                                label: "NOTICE",
                                message: "PM2.5 is Unhealthy - 58.2 ug/m3",
                                state,
                            },
                            &mut hits,
                        );
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                // The right-hand padding of the popup is cleared and repainted.
                assert_eq!(buffer[(77, 19)].symbol(), " ");
                assert_eq!(buffer[(77, 19)].bg, theme.surface_hi());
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
                    }
                }
            }
        }
    }

    #[test]
    fn messages_wrap_and_tiny_notifications_do_not_panic() {
        for (width, height) in [(1, 1), (7, 3), (18, 5), (36, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut hits = HitMap::default();
            terminal
                .draw(|frame| {
                    render_notification(
                        frame,
                        frame.area(),
                        Notification {
                            theme: Theme::default_theme(),
                            label: "RECOVERED",
                            message: "CO2 back to Good - 420 ppm",
                            state: VisualState::Success,
                        },
                        &mut hits,
                    )
                })
                .unwrap();
            if width >= 36 {
                let buffer = terminal.backend().buffer();
                let text = (0..height)
                    .map(|y| {
                        (0..width)
                            .map(|x| buffer[(x, y)].symbol())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("RECOVERED"));
                assert!(text.contains("420 ppm"));
            }
        }
    }

    #[test]
    fn notification_strips_ansi_and_osc_escape_sequences() {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        let mut hits = HitMap::default();
        terminal
            .draw(|frame| {
                render_notification(
                    frame,
                    frame.area(),
                    Notification {
                        theme: Theme::default_theme(),
                        label: "ATTENTION",
                        message: "CO2 \x1b]52;c;c3Bvb2Y=\x07\x1b[31mhigh\x1b[0m\r\nnow",
                        state: VisualState::Warning,
                    },
                    &mut hits,
                );
            })
            .expect("render");
        let buffer = terminal.backend().buffer();
        let text: String = (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("CO2 high now"), "{text}");
        assert!(!text.contains('\x1b'));
        assert!(!text.contains("c3Bvb2Y="));
    }

    #[test]
    fn tiny_viewport_clears_underlay_preserves_backgrounds_and_occludes_hits() {
        use crate::tui::ui::hit::HitTarget;

        for theme in theme::ALL {
            let mut terminal = Terminal::new(TestBackend::new(7, 3)).expect("terminal");
            let mut hits = HitMap::default();
            terminal
                .draw(|frame| {
                    frame.render_widget(
                        Paragraph::new(vec![Line::raw("X".repeat(7)); 3]).style(theme.page_style()),
                        frame.area(),
                    );
                    hits.push(frame.area(), HitTarget::ThemeRow(0));
                    render_notification(
                        frame,
                        frame.area(),
                        Notification {
                            theme: *theme,
                            label: "UNHEALTHY",
                            message: "CO2 high",
                            state: VisualState::Error,
                        },
                        &mut hits,
                    );
                })
                .expect("render");

            let buffer = terminal.backend().buffer();
            for y in 0..3 {
                for x in 0..7 {
                    let cell = &buffer[(x, y)];
                    assert_ne!(cell.symbol(), "X", "underlay leaked in {}", theme.id);
                    assert_eq!(cell.bg, theme.surface_hi(), "theme {}", theme.id);
                    assert!(theme.is_background(cell.bg), "theme {}", theme.id);
                    assert_eq!(
                        hits.hit(x, y),
                        None,
                        "tiny toast must occlude ({x}, {y}) in {}",
                        theme.id
                    );
                    if theme.id == "mono" {
                        assert!(!matches!(cell.fg, Color::Rgb(..)));
                        assert!(!matches!(cell.bg, Color::Rgb(..)));
                    }
                }
            }
        }
    }

    #[test]
    fn render_alert_dispatches_none_and_some_alerts() {
        use std::time::Duration;

        use crate::{
            refresh_interval::RefreshInterval, sensors::SensorSnapshot, tui::ui::hit::HitTarget,
        };

        let mut app = TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
        let mut hits = HitMap::default();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new(vec![Line::raw(".".repeat(80)); 24])
                        .style(app.theme.page_style()),
                    frame.area(),
                );
                hits.push(frame.area(), HitTarget::ThemeRow(0));
                render_alert(frame, frame.area(), &app, &mut hits);
            })
            .expect("render without alert");
        let idle_buf = terminal.backend().buffer();
        assert_eq!(idle_buf[(70, 20)].symbol(), ".");
        assert_eq!(hits.hit(70, 20), Some(HitTarget::ThemeRow(0)));

        // Transition Good -> Unhealthy to queue a live alert.
        let t0 = UNIX_EPOCH + Duration::from_secs(10);
        let t1 = UNIX_EPOCH + Duration::from_secs(40);
        app.finish_fetch_success(
            SensorSnapshot {
                pm25: Some(5.0),
                ..SensorSnapshot::default()
            },
            Duration::from_millis(20),
            t0,
        );
        app.finish_fetch_success(
            SensorSnapshot {
                pm25: Some(60.0),
                ..SensorSnapshot::default()
            },
            Duration::from_millis(20),
            t1,
        );
        assert!(app.current_alert().is_some());

        hits.clear();
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new(vec![Line::raw(".".repeat(80)); 24])
                        .style(app.theme.page_style()),
                    frame.area(),
                );
                hits.push(frame.area(), HitTarget::ThemeRow(0));
                render_alert(frame, frame.area(), &app, &mut hits);
            })
            .expect("render with alert");
        let active_buf = terminal.backend().buffer();
        let output: String = (0..24)
            .map(|y| {
                (0..80)
                    .map(|x| active_buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(output.contains("AIR QUALITY"), "{output}");
        assert!(output.contains("UNHEALTHY"), "{output}");
        assert_eq!(hits.hit(70, 20), None, "popup should occlude bottom-right");
        assert_eq!(hits.hit(0, 0), Some(HitTarget::ThemeRow(0)));
    }
}
