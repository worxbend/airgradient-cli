//! Lifecycle invariants: URL switching/clearing mid-fetch, generation
//! correlation, scheduler error/discard cleanup, drop-time task cancellation,
//! off-loop history persistence, and error sanitization.

use std::collections::VecDeque;
use std::time::SystemTime;

use crate::{
    device::FetchSettings,
    history::{self, Reading},
    sensors::{SensorSnapshot, Trend},
    tui::runtime::RuntimeOptions,
};

use super::*;

fn second_url() -> DeviceUrl {
    DeviceUrl::parse("http://192.168.1.202/").expect("second test URL should parse")
}

/// Worker that yields explicitly stamped completions (or injected recv errors)
/// so scheduler generation-correlation and failure-cleanup tests can control
/// each poll deterministically.
#[derive(Default)]
struct StampedFetcher {
    calls: Vec<(FetchGeneration, DeviceUrl)>,
    ready: VecDeque<Result<FetchCompletion, RuntimeError>>,
    cancellations: usize,
}

impl MeasureFetchWorker for StampedFetcher {
    fn start_fetch(&mut self, generation: FetchGeneration, base_url: DeviceUrl) {
        self.calls.push((generation, base_url));
    }

    async fn recv_ready_fetch(&mut self) -> Result<Option<FetchCompletion>, RuntimeError> {
        match self.ready.pop_front() {
            Some(Ok(completion)) => Ok(Some(completion)),
            Some(Err(error)) => Err(error),
            None => Ok(None),
        }
    }

    async fn cancel_fetch(&mut self) -> Result<(), RuntimeError> {
        self.cancellations += 1;
        Ok(())
    }
}

#[tokio::test]
async fn switching_url_via_palette_mid_fetch_cancels_old_request_and_fetches_new_device() {
    let temp_dir = tempfile::tempdir().unwrap();
    let history_path = temp_dir.path().join("history.jsonl");
    let writer = HistoryWriter::spawn(history_path.clone());

    let url_a = configured_url();
    let url_b = second_url();
    let command = format!("url {}", url_b.as_str());

    let mut terminal = HarnessTerminal::with_events(
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain(command.chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm, RuntimeEvent::Quit]),
    );
    // First fetch stays pending across startup + OpenPalette + each typed char
    // + the pre-read poll on Confirm (count + 3 polls), then gets cancelled on
    // submit; the second fetch for `url_b` returns immediately.
    let typing_steps = command.chars().count() + 3;
    let mut fetcher = HarnessFetcher::pending_then(
        std::iter::repeat_n(None, typing_steps).chain([Some(Ok(later_successful_payload()))]),
    )
    .with_stale_after_cancel([Ok(successful_payload())]);

    let mut app = app(Some(url_a.clone()));
    app.history_path = None;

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
    .expect("runtime should switch URLs and quit cleanly");

    writer.shutdown().await;

    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(fetcher.calls, [url_a, url_b.clone()]);
    assert_eq!(app.configured_url, Some(url_b));
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(55.0),
        "only the new device's reading should land"
    );

    let stored = history::load(&history_path).expect("history should load");
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].snapshot.aqi,
        Some(55.0),
        "old device reading must not be written to history under the new URL"
    );
}

#[tokio::test]
async fn clearing_url_in_config_editor_mid_fetch_cancels_pending_request() {
    let url_a = configured_url();
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleConfigEditor,
        RuntimeEvent::Confirm,   // edit ServerUrl (row 0)
        RuntimeEvent::ClearLine, // clear it
        RuntimeEvent::Confirm,   // commit cleared URL to draft
        RuntimeEvent::NavLast,   // move to Save & Close
        RuntimeEvent::Confirm,   // save & close
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::pending_then([None, None, None, None, None, None, None]);
    let mut app = app(Some(url_a.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should cancel pending fetch when URL is cleared");

    assert_eq!(fetcher.calls, [url_a]);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(app.configured_url, None);
    assert!(!app.is_fetching);
}

#[tokio::test]
async fn switching_url_while_idle_fetches_new_device_immediately() {
    let clock = test_clock_start();
    let url_a = configured_url();
    let url_b = second_url();
    let command = format!("url {}", url_b.as_str());

    let mut terminal = HarnessTerminal::with_events(
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain(command.chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm, RuntimeEvent::Quit]),
    )
    .with_clock(clock.clone());
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    // Very long interval; without immediate URL-change refetch the second
    // device would not be polled before Quit.
    let mut app = TuiApp::new(Some(url_a.clone()), RefreshInterval::MAX);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("runtime should switch URLs while idle cleanly");

    assert_eq!(fetcher.calls, [url_a, url_b]);
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(55.0)
    );
}

#[tokio::test]
async fn stale_generation_completion_is_discarded_while_newer_fetch_stays_in_flight() {
    let url_a = configured_url();
    let url_b = second_url();
    let mut app = app(Some(url_a.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    scheduler
        .cancel_pending_fetch(&mut app, &mut fetcher)
        .await
        .expect("cancel should succeed");

    app.configured_url = Some(url_b.clone());
    scheduler.request_refresh(&mut app, &mut fetcher);

    // Inject a late completion from generation 1 while generation 2 is active.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(1),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));

    assert_eq!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("stale completion should be discarded"),
        ApplyOutcome::default(),
    );
    assert_eq!(app.current_snapshot, None);
    assert!(app.is_fetching, "generation 2 must remain in flight");

    // Now generation 2 lands and is applied cleanly.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(later_successful_payload()),
        duration: Duration::from_millis(15),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(90),
    }));

    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("matching generation should apply")
            .applied,
    );
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(55.0)
    );
    assert!(!app.is_fetching);
}

#[tokio::test]
async fn background_measure_fetcher_aborts_active_task_on_drop() {
    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _signal = DropSignal(Some(dropped_tx));
        std::future::pending::<FetchCompletion>().await
    });

    let client = FetchSettings::default()
        .build_client()
        .expect("default client should build");
    let fetcher = BackgroundMeasureFetcher::with_active_handle_for_test(client, handle);

    // Give the spawned task one poll so its DropSignal guard is live.
    tokio::task::yield_now().await;
    drop(fetcher);

    tokio::time::timeout(Duration::from_secs(1), dropped_rx)
        .await
        .expect("dropping BackgroundMeasureFetcher must abort its active task promptly")
        .expect("drop signal should be delivered");
}

#[tokio::test(flavor = "current_thread")]
async fn runtime_loop_records_history_via_background_writer_without_app_history_path() {
    let temp_dir = tempfile::tempdir().unwrap();
    let history_path = temp_dir.path().join("history.jsonl");
    let writer = HistoryWriter::spawn(history_path.clone());

    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit]);
    let mut fetcher = HarnessFetcher::new([
        Ok(successful_payload()),
        Err("device unreachable".to_owned()),
    ]);
    let mut app = app(Some(configured_url()));
    assert_eq!(app.history_path, None);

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
    .expect("runtime should finish cleanly");

    writer.shutdown().await;

    let stored = history::load(&history_path).expect("history should be readable");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].snapshot.aqi, Some(42.0));
}

#[tokio::test(flavor = "current_thread")]
async fn load_startup_state_resolves_config_and_restores_history() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");
    let history_path = temp_dir.path().join("history.jsonl");
    std::fs::write(
        &config_path,
        r#"{"server_url": "http://192.168.1.201", "refresh_interval_secs": 15, "theme": "nord"}"#,
    )
    .unwrap();
    history::append(
        &history_path,
        &Reading::new(
            SystemTime::UNIX_EPOCH + Duration::from_secs(100),
            SensorSnapshot {
                aqi: Some(33.0),
                ..SensorSnapshot::default()
            },
        ),
    )
    .unwrap();

    let options = RuntimeOptions {
        config_path,
        history_path: Some(history_path),
        record_path: None,
        url_override: None,
        refresh_override_secs: None,
        theme_override: None,
        fetch_settings: FetchSettings::default(),
    };

    let (effective, restored) = load_startup_state(&options)
        .await
        .expect("startup state should load off executor thread");

    assert_eq!(effective.configured_url, Some(configured_url()));
    assert_eq!(effective.refresh_interval.as_secs(), 15);
    assert_eq!(effective.theme.id, "nord");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].snapshot.aqi, Some(33.0));
}

#[tokio::test]
async fn fetch_scheduler_clears_tracking_state_on_recv_error() {
    let url = configured_url();
    let mut app = app(Some(url.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    // Coalesce a follow-up while the first request is in flight.
    scheduler.request_refresh(&mut app, &mut fetcher);
    assert!(app.is_fetching);
    assert_eq!(fetcher.calls.len(), 1);

    fetcher
        .ready
        .push_back(Err(RuntimeError::FetchTask("worker panicked".to_owned())));

    let error = scheduler
        .apply_ready_results(&mut app, &mut fetcher, None)
        .await
        .expect_err("recv error should propagate");
    assert!(error.to_string().contains("worker panicked"));
    assert!(
        !app.is_fetching,
        "is_fetching must be cleared on recv error"
    );

    // Because in_flight and follow_up_requested were cleared, a new refresh
    // starts immediately as generation 2 and its completion does not kick off
    // a stale generation 3 follow-up.
    scheduler.request_refresh(&mut app, &mut fetcher);
    assert_eq!(
        fetcher.calls,
        vec![
            (FetchGeneration::from_raw(1), url.clone()),
            (FetchGeneration::from_raw(2), url),
        ]
    );
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));
    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("new fetch should complete cleanly")
            .applied
    );
    assert_eq!(
        fetcher.calls.len(),
        2,
        "stale follow_up_requested must not fire after a prior recv error"
    );
}

#[tokio::test]
async fn fetch_scheduler_url_mismatch_discard_clears_coalesced_follow_up() {
    let url_a = configured_url();
    let url_b = second_url();
    let mut app = app(Some(url_a.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    scheduler.request_refresh(&mut app, &mut fetcher); // sets follow_up_requested
    app.set_configured_url(Some(url_b.clone()));

    // Generation 1 finishes for url_a after url changed to url_b -> discarded.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(1),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));
    assert!(
        !scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("URL-mismatch completion should be discarded")
            .applied
    );
    assert!(!app.is_fetching);

    // Starting and completing a fetch for url_b must not inherit the discarded
    // follow-up from url_a.
    scheduler.request_refresh(&mut app, &mut fetcher);
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(later_successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(90),
    }));
    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("url_b completion should apply")
            .applied
    );
    assert_eq!(
        fetcher.calls,
        vec![
            (FetchGeneration::from_raw(1), url_a),
            (FetchGeneration::from_raw(2), url_b),
        ],
        "coalesced follow-up from url_a must not trigger a spurious second fetch on url_b"
    );
}

#[tokio::test]
async fn switching_url_in_runtime_resets_device_state_and_prevents_cross_device_alerts() {
    let url_a = configured_url();
    let url_b = second_url();
    let command = format!("url {}", url_b.as_str());

    let mut terminal = HarnessTerminal::with_events(
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain(command.chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm, RuntimeEvent::Quit]),
    );
    // Device A reports an unhealthy reading, then user switches to Device B
    // which reports a healthy reading. No cross-device Recovered alert or Down
    // trend should be computed.
    let unhealthy_a = json!({ "aqi": 180, "rco2": 2200, "pm02": 65.0 });
    let healthy_b = json!({ "aqi": 22, "rco2": 520, "pm02": 4.0 });
    let mut fetcher = HarnessFetcher::new([Ok(unhealthy_a), Ok(healthy_b)]);
    let mut app = app(Some(url_a.clone()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should switch devices cleanly");

    assert_eq!(fetcher.calls, [url_a, url_b.clone()]);
    assert_eq!(app.configured_url, Some(url_b));
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(22.0)
    );
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.metrics().aqi().trend, Trend::Unknown);
    assert_eq!(app.current_alert(), None);
}

#[tokio::test]
async fn fetch_failure_messages_are_sanitized_before_entering_app_state() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::new([Err(
        "http error: \x1b]52;c;SGVsbG8=\x07\x1b[31mbad\r\nheader".to_owned(),
    )]);
    let mut app = app(Some(configured_url()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    let error = app.current_error.expect("error should be set");
    assert_eq!(error, "http error: bad header");
    assert!(!error.chars().any(char::is_control));
}
