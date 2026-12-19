//! The loop as it behaves when nothing goes wrong: the first fetch, and how
//! refresh deadlines are honored and reset.
//!
//! Splash handoff, alert expiry, and animation cadence live in
//! [`super::splash_and_clock`]; which key or click produces which state change
//! is [`super::input_routing`].

use super::*;

#[tokio::test]
async fn harness_drives_normal_quit_without_fetch() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(
        terminal.calls,
        [
            RuntimeCall::Enter,
            RuntimeCall::Draw,
            RuntimeCall::Poll,
            RuntimeCall::Read,
            RuntimeCall::Cleanup,
        ]
    );
    assert!(terminal.cleanup_called);
    assert!(fetcher.calls.is_empty());
}

#[tokio::test]
async fn harness_records_fetch_success_before_first_draw() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let url = configured_url();
    let mut app = app(Some(url.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(42.0)
    );
    assert_eq!(app.current_error, None);
    assert_eq!(terminal.drawn_errors, [None]);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn harness_records_fetch_failure_before_first_draw() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::new([Err("request timed out".to_owned())]);
    let mut app = app(Some(configured_url()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(app.current_snapshot, None);
    assert_eq!(app.current_error.as_deref(), Some("request timed out"));
    assert_eq!(
        terminal.drawn_errors,
        [Some("request timed out".to_owned())]
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn initial_fetch_is_started_without_blocking_quit() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::pending_then([None]);
    let url = configured_url();
    let mut app = app(Some(url.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url]);
    assert_eq!(app.current_snapshot, None);
    assert_eq!(
        terminal.calls,
        [
            RuntimeCall::Enter,
            RuntimeCall::Draw,
            RuntimeCall::Poll,
            RuntimeCall::Read,
            RuntimeCall::Cleanup,
        ]
    );
}

#[tokio::test]
async fn interval_refresh_starts_after_refresh_deadline() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock.clone());
    for _ in 0..50 {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(Duration::from_millis(100));
    }
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let url = configured_url();
    let mut app = app(Some(url.clone()));
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(55.0)
    );
    assert_eq!(
        app.previous_successful_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(42.0)
    );
}

#[tokio::test]
async fn runtime_refresh_schedule_can_shorten_without_mutating_app_interval() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock.clone());
    for _ in 0..3 {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(Duration::from_millis(100));
    }
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let url = configured_url();
    let production_interval = RefreshInterval::MIN;
    let mut app = TuiApp::new(Some(url.clone()), production_interval);
    let refresh_schedule_interval =
        runtime_refresh_schedule_interval(production_interval.as_duration(), Some("250"));

    terminal.enter().expect("terminal should enter");
    let mut fake_clock = FakeClock::new(clock);
    let mut shutdown = ShutdownSignal::never();
    let result = run_loop(
        &mut terminal,
        &mut app,
        &mut fetcher,
        &mut fake_clock,
        LoopConfig {
            initial_refresh_schedule_interval: refresh_schedule_interval,
            priming_event: None,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await;
    let cleanup_result = terminal.cleanup();

    result.expect("runtime should quit cleanly");
    cleanup_result.expect("cleanup should succeed");
    assert_eq!(refresh_schedule_interval, Duration::from_millis(250));
    assert_eq!(app.refresh_interval, production_interval);
    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(55.0)
    );
}

#[tokio::test]
async fn early_false_polls_do_not_fire_interval_refresh_early() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock.clone());
    for _ in 0..50 {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(Duration::ZERO);
    }
    let url = configured_url();
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(Some(url.clone()));
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url]);
    assert!(
        terminal
            .poll_timeouts
            .iter()
            .all(|timeout| *timeout <= FETCH_RESULT_POLL_INTERVAL)
    );
}

#[tokio::test]
async fn delayed_false_poll_handles_at_most_one_interval_deadline() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit])
        .with_clock(clock.clone())
        .poll_advance(Duration::from_secs(16));
    terminal.polls.push_back(Ok(false));
    let url = configured_url();
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let mut app = app(Some(url.clone()));
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(55.0)
    );
}

#[tokio::test]
async fn manual_refresh_resets_interval_from_event_read_time() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit])
        .with_clock(clock.clone())
        .poll_advance(Duration::from_secs(2))
        .read_advance(Duration::from_secs(3))
        .poll_advance(Duration::from_secs(4));
    terminal.polls.push_back(Ok(true));
    terminal.polls.push_back(Ok(false));
    terminal.polls.push_back(Ok(true));
    let url = configured_url();
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let mut app = app(Some(url.clone()));
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(55.0)
    );
}

#[tokio::test]
async fn manual_refresh_during_in_flight_fetch_is_coalesced() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit]);
    let mut fetcher = HarnessFetcher::pending_then([
        None,
        None,
        Some(Ok(successful_payload())),
        Some(Ok(later_successful_payload())),
    ]);
    let url = configured_url();
    let mut app = app(Some(url.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(55.0)
    );
    assert_eq!(
        app.previous_successful_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(42.0)
    );
}

#[tokio::test]
async fn refresh_interval_key_events_adjust_app_interval() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::IncreaseRefreshInterval,
        RuntimeEvent::IncreaseRefreshInterval,
        RuntimeEvent::DecreaseRefreshInterval,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(app.refresh_interval, refresh(35));
    assert!(fetcher.calls.is_empty());
    assert_eq!(
        terminal
            .calls
            .iter()
            .filter(|call| **call == RuntimeCall::Draw)
            .count(),
        4
    );
}

#[tokio::test]
async fn palette_refresh_command_changes_the_polling_cadence() {
    // `:refresh 5` must shorten the actual countdown, not just the number the
    // status line prints: the app starts on the longest interval, so the second
    // fetch can only happen if the schedule adopted the new one.
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events(
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain("refresh 5".chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm, RuntimeEvent::Quit]),
    )
    .with_clock(clock.clone());
    // One scripted `true` poll per typing event, then a single quiet poll that
    // pushes the clock past the freshly requested five seconds.
    for _ in 0..11 {
        terminal.polls.push_back(Ok(true));
        terminal.poll_advances.push_back(Duration::ZERO);
    }
    terminal.polls.push_back(Ok(false));
    terminal.poll_advances.push_back(Duration::from_secs(6));
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let url = configured_url();
    let mut app = TuiApp::new(Some(url.clone()), RefreshInterval::MAX);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(app.refresh_interval, refresh(5));
    assert_eq!(fetcher.calls, [url.clone(), url]);
}

#[tokio::test]
async fn failure_after_success_preserves_last_successful_snapshot() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit]);
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Err("refresh failed".to_owned())]);
    let url = configured_url();
    let mut app = app(Some(url.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls, [url.clone(), url]);
    assert_eq!(
        app.current_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.aqi),
        Some(42.0)
    );
    assert_eq!(app.current_error.as_deref(), Some("refresh failed"));
}

#[tokio::test(flavor = "current_thread")]
async fn current_thread_runtime_progresses_fetch_while_terminal_poll_blocks() {
    use std::sync::{atomic::Ordering, mpsc};

    let fetch_completed = Arc::new(AtomicBool::new(false));
    let (signal_tx, signal_rx) = mpsc::channel();
    let mut terminal = BlockingPollTerminal::new(signal_rx);
    let mut fetcher = YieldingFetcher::new(fetch_completed.clone(), signal_tx);
    let mut app = app(Some(configured_url()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert!(terminal.cleanup_called);
    assert_eq!(fetcher.calls.len(), 1);
    assert!(
        fetch_completed.load(Ordering::SeqCst),
        "background fetch task should progress while terminal polling is blocking"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn all_empty_200_payload_updates_live_state_without_recording_to_history_writer() {
    let temp_dir = tempfile::tempdir().unwrap();
    let history_path = temp_dir.path().join("history.jsonl");
    let writer = HistoryWriter::spawn(history_path.clone());

    let warming_up = json!({
        "wifi": -57,
        "boot": 1,
        "rco2": -1,
        "pm02": null
    });
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit]);
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload()), Ok(warming_up)]);
    let mut app = app(Some(configured_url()));

    let mut shutdown = ShutdownSignal::never();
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
    .expect("runtime should quit cleanly");

    writer.shutdown().await;

    assert_eq!(
        app.current_snapshot,
        Some(crate::sensors::SensorSnapshot::default())
    );
    let stored = crate::history::load(&history_path).expect("history should load");
    assert_eq!(
        stored.len(),
        1,
        "empty warming-up payload must not be persisted"
    );
    assert_eq!(stored[0].snapshot.aqi, Some(42.0));
}

async fn run_coalesced_follow_up_case(
    events: impl IntoIterator<Item = RuntimeEvent>,
    polls: &[(bool, u64)],
) -> usize {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events(events).with_clock(clock.clone());
    for &(ready, secs) in polls {
        terminal.polls.push_back(Ok(ready));
        terminal.poll_advances.push_back(Duration::from_secs(secs));
    }
    let mut fetcher = HarnessFetcher::pending_then([
        None,
        None,
        None,
        None,
        Some(Ok(successful_payload())),
        Some(Ok(later_successful_payload())),
    ]);
    let mut app = app(Some(configured_url()));
    app.refresh_interval = refresh(5);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("loop should exit cleanly");

    fetcher.calls.len()
}

#[tokio::test]
async fn slow_device_coalesced_follow_up_restarts_refresh_schedule() {
    // t=6s triggers due refresh while fetch 1 is still in flight (sets follow-up,
    // schedule -> 11s); t=10s fetch 1 finishes & starts coalesced fetch 2
    // (must restart schedule -> 15s); t=12s must NOT fire a 3rd fetch.
    let calls =
        run_coalesced_follow_up_case([RuntimeEvent::Quit], &[(false, 6), (false, 4), (false, 2)])
            .await;
    assert_eq!(calls, 2);
}

#[tokio::test]
async fn manual_refresh_while_busy_coalesced_follow_up_restarts_refresh_schedule() {
    // t=2s manual `r` coalesces follow-up (schedule -> 7s); t=5s fetch 1 finishes
    // & starts follow-up fetch 2 (must restart schedule -> 10s); t=8s must NOT
    // fire an early 3rd fetch.
    let calls = run_coalesced_follow_up_case(
        [RuntimeEvent::Refresh, RuntimeEvent::Quit],
        &[(true, 2), (false, 3), (false, 3)],
    )
    .await;
    assert_eq!(calls, 2);
}
