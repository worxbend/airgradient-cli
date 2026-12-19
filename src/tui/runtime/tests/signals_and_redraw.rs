//! Runtime tests for termination signals, startup diagnostic routing, and
//! post-reconciliation / idle redraw hygiene.

use std::future;

use crate::{
    history,
    tui::app::{PaletteMessage, PaletteMessageKind},
};

use super::*;

/// Terminal fake whose `poll_event` or `read_event` stays pending until
/// cancelled by `ShutdownSignal`, proving termination signals interrupt
/// blocking terminal I/O and still drive full teardown.
struct PendingInputTerminal {
    park_on_read: bool,
    trigger: Option<ShutdownTrigger>,
    draws: usize,
    cleanup_called: bool,
}

impl PendingInputTerminal {
    fn parking_poll(trigger: ShutdownTrigger) -> Self {
        Self {
            park_on_read: false,
            trigger: Some(trigger),
            draws: 0,
            cleanup_called: false,
        }
    }

    fn parking_read(trigger: ShutdownTrigger) -> Self {
        Self {
            park_on_read: true,
            trigger: Some(trigger),
            draws: 0,
            cleanup_called: false,
        }
    }
}

impl TerminalRuntime for PendingInputTerminal {
    fn enter(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn draw(&mut self, _app: &TuiApp) -> Result<(), RuntimeError> {
        self.draws += 1;
        Ok(())
    }

    async fn poll_event(&mut self, _timeout: Duration) -> Result<bool, RuntimeError> {
        if self.park_on_read {
            return Ok(true);
        }
        if let Some(trigger) = self.trigger.take() {
            trigger.trigger();
        }
        future::pending().await
    }

    async fn read_event(&mut self, _mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        if let Some(trigger) = self.trigger.take() {
            trigger.trigger();
        }
        future::pending().await
    }

    fn cleanup(&mut self) -> Result<(), RuntimeError> {
        self.cleanup_called = true;
        Ok(())
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unix_shutdown_signal_installs_cleanly_and_starts_untriggered() {
    let mut signal = ShutdownSignal::install();
    assert!(!signal.is_triggered().await);
}

#[tokio::test]
async fn shutdown_signal_during_splash_skips_fetch_and_restores_terminal() {
    let (trigger, mut shutdown) = ShutdownSignal::manual();
    let mut terminal = PendingInputTerminal::parking_poll(trigger);
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(Some(configured_url()));

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: true,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await
    .expect("signal during splash should exit cleanly");

    assert_eq!(app.splash_frame, None);
    assert_eq!(terminal.draws, 1, "only the first splash frame should draw");
    assert!(
        fetcher.calls.is_empty(),
        "signal during splash must not start an initial HTTP fetch"
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn shutdown_signal_while_poll_blocks_cancels_fetch_flushes_history_and_cleans_up() {
    let temp_dir = tempfile::tempdir().unwrap();
    let history_path = temp_dir.path().join("history.jsonl");
    let writer = HistoryWriter::spawn(history_path.clone());

    let (trigger, mut shutdown) = ShutdownSignal::manual();
    let mut terminal = PendingInputTerminal::parking_poll(trigger);
    let mut fetcher = SpawnedPendingFetcher::default();
    let mut app = app(Some(configured_url()));

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: false,
            history_writer: Some(&writer),
            shutdown: &mut shutdown,
        },
    )
    .await
    .expect("signal during poll_event should exit cleanly");

    writer.shutdown().await;

    assert_eq!(fetcher.calls.len(), 1);
    assert!(fetcher.cancellation_observed);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
    assert!(history::load(&history_path).unwrap_or_default().is_empty());
}

#[tokio::test]
async fn shutdown_signal_while_read_blocks_cancels_fetch_and_restores_terminal() {
    let (trigger, mut shutdown) = ShutdownSignal::manual();
    let mut terminal = PendingInputTerminal::parking_read(trigger);
    let mut fetcher = SpawnedPendingFetcher::default();
    let mut app = app(Some(configured_url()));

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: false,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await
    .expect("signal during read_event should exit cleanly");

    assert_eq!(fetcher.calls.len(), 1);
    assert!(fetcher.cancellation_observed);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn dropping_shutdown_trigger_without_firing_does_not_terminate_loop() {
    let (trigger, mut shutdown) = ShutdownSignal::manual();
    drop(trigger);

    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit]);
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let mut app = app(Some(configured_url()));

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: false,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await
    .expect("dropping unused trigger must not abort the loop");

    assert_eq!(fetcher.calls.len(), 2);
}

#[tokio::test]
async fn startup_diagnostic_on_configured_tui_survives_first_fetch_without_retrying_error() {
    let mut terminal = HarnessTerminal::with_quit();
    // Stay pending on initial draw so we can observe the fetching frame, then
    // complete on the first loop tick before Quit.
    let mut fetcher = HarnessFetcher::pending_then([None, Some(Ok(successful_payload()))]);
    let mut app = app(Some(configured_url()));
    apply_startup_diagnostic(&mut app, Some("unknown theme `drakula`".to_owned()));

    assert_eq!(app.current_error, None);
    assert_eq!(
        app.palette_message,
        Some(PaletteMessage {
            text: "unknown theme `drakula`".to_owned(),
            kind: PaletteMessageKind::Error,
        })
    );

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should complete initial fetch and quit cleanly");

    assert!(
        terminal.drawn_errors.iter().all(Option::is_none),
        "startup diagnostic on configured TUI must never set current_error / Retrying After Error: {:?}",
        terminal.drawn_errors
    );
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(42.0)
    );
    assert_eq!(
        app.palette_message.as_ref().map(|msg| msg.text.as_str()),
        Some("unknown theme `drakula`"),
        "startup diagnostic must survive the initial successful fetch"
    );
}

#[test]
fn startup_diagnostic_on_unconfigured_tui_routes_to_current_error() {
    let mut app = app(None);
    apply_startup_diagnostic(&mut app, Some("invalid device URL".to_owned()));

    assert_eq!(app.current_error.as_deref(), Some("invalid device URL"));
    assert_eq!(app.palette_message, None);
}

#[tokio::test]
async fn clearing_url_mid_fetch_draws_once_reconciled_without_transient_fetching_frame() {
    let url_a = configured_url();
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleConfigEditor,
        RuntimeEvent::Confirm,   // edit ServerUrl
        RuntimeEvent::ClearLine, // clear it
        RuntimeEvent::Confirm,   // commit cleared URL to draft
        RuntimeEvent::NavLast,   // move to Save & Close
        RuntimeEvent::Confirm,   // save & close
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::pending_then([None, None, None, None, None, None, None]);
    let mut app = app(Some(url_a));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("clearing URL mid-fetch should reconcile cleanly");

    assert!(
        !terminal
            .drawn_states
            .iter()
            .any(|(url, is_fetching)| url.is_none() && *is_fetching),
        "never draw transient configured_url == None with is_fetching == true: {:?}",
        terminal.drawn_states
    );
    // 1 initial draw + 6 config-editor events (Confirm Save & Close draws ONCE,
    // not once before reconciliation and once after).
    assert_eq!(terminal.drawn_states.len(), 7);
    assert_eq!(terminal.drawn_states.last(), Some(&(None, false)));
}

#[tokio::test]
async fn switching_url_via_palette_draws_once_after_reconciliation() {
    let url_a = configured_url();
    let url_b = DeviceUrl::parse("http://192.168.1.202/").expect("second URL should parse");
    let command = format!("url {}", url_b.as_str());

    let mut terminal = HarnessTerminal::with_events(
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain(command.chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm, RuntimeEvent::Quit]),
    );
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let mut app = app(Some(url_a));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("URL switch should reconcile cleanly");

    // 1 initial draw + 1 OpenPalette + N PaletteChar + 1 single reconciled
    // Confirm draw (not 2 draws on Confirm).
    let expected_draws = 1 + 1 + command.chars().count() + 1;
    assert_eq!(terminal.drawn_states.len(), expected_draws);
    assert_eq!(terminal.drawn_states.last(), Some(&(Some(url_b), false)));
}

#[tokio::test]
async fn unconfigured_idle_dashboard_skips_redraws_when_refresh_deadlines_pass() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock.clone());
    // Push the clock past multiple 5s refresh deadlines while unconfigured.
    for _ in 0..4 {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(Duration::from_secs(6));
    }
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("idle unconfigured loop should exit cleanly");

    let draw_calls = terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(
        draw_calls, 1,
        "unconfigured dashboard must not redraw when refresh deadlines pass with no URL"
    );
}
