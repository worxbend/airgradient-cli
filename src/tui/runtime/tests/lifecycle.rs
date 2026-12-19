//! Lifecycle invariants: URL switching/clearing mid-fetch, generation
//! correlation, drop-time task cancellation, off-loop history persistence,
//! resize redraws, splash non-input handling, and error sanitization.

use std::collections::VecDeque;
use std::time::SystemTime;

use crate::{
    device::FetchSettings,
    history::{self, Reading},
    sensors::SensorSnapshot,
    tui::{app::View, runtime::RuntimeOptions},
};

use super::*;

fn second_url() -> DeviceUrl {
    DeviceUrl::parse("http://192.168.1.202/").expect("second test URL should parse")
}

/// Worker that yields explicitly stamped completions so generation-correlation
/// tests can inject stale completions alongside an active newer fetch.
#[derive(Default)]
struct StampedFetcher {
    calls: Vec<(u64, DeviceUrl)>,
    ready: VecDeque<FetchCompletion>,
    cancellations: usize,
}

impl MeasureFetchWorker for StampedFetcher {
    fn start_fetch(&mut self, generation: u64, base_url: DeviceUrl) {
        self.calls.push((generation, base_url));
    }

    async fn recv_ready_fetch(&mut self) -> Result<Option<FetchCompletion>, RuntimeError> {
        Ok(self.ready.pop_front())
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
    // First fetch stays pending while the user types `:url <url_b>`, then gets
    // cancelled on submit; the second fetch for `url_b` returns immediately.
    let typing_steps = command.chars().count() + 2;
    let mut fetcher = HarnessFetcher::pending_then(
        std::iter::repeat_n(None, typing_steps).chain([Some(Ok(later_successful_payload()))]),
    )
    .with_stale_after_cancel([Ok(successful_payload())]);

    let mut app = app(Some(url_a.clone()));
    app.history_path = None;

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: false,
            history_writer: Some(&writer),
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
    fetcher.ready.push_back(FetchCompletion {
        generation: 1,
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    });

    assert!(
        !scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("stale completion should be discarded"),
    );
    assert_eq!(app.current_snapshot, None);
    assert!(app.is_fetching, "generation 2 must remain in flight");

    // Now generation 2 lands and is applied cleanly.
    fetcher.ready.push_back(FetchCompletion {
        generation: 2,
        result: Ok(later_successful_payload()),
        duration: Duration::from_millis(15),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(90),
    });

    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("matching generation should apply"),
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
        .client()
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

    run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval: Duration::from_secs(30),
            show_splash: false,
            history_writer: Some(&writer),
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
async fn idle_resize_redraws_without_mutating_state_or_clearing_pending_g() {
    let mut idle_terminal =
        HarnessTerminal::with_events([RuntimeEvent::Resize, RuntimeEvent::Quit]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut idle_app = app(None);

    run_with_adapters(&mut idle_terminal, &mut idle_app, &mut fetcher)
        .await
        .expect("idle resize loop should finish cleanly");

    let idle_draws = idle_terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(idle_draws, 2, "initial draw plus resize redraw");
    assert_eq!(idle_app.view, View::Dashboard);

    // A resize between the two `g` presses of `gg` must redraw without
    // cancelling the pending `g` prefix.
    let mut prefix_terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        RuntimeEvent::GPrefix,
        RuntimeEvent::Resize,
        RuntimeEvent::GPrefix,
        RuntimeEvent::Quit,
    ]);
    let mut prefix_app = app(None);

    run_with_adapters(&mut prefix_terminal, &mut prefix_app, &mut fetcher)
        .await
        .expect("resize during gg should finish cleanly");

    assert_eq!(
        prefix_app.theme_cursor(),
        0,
        "Resize must not clear pending_g before the second g arrives"
    );
}

#[tokio::test]
async fn run_splash_ignores_non_input_events_and_redraws_on_resize() {
    let mut ignored_terminal = HarnessTerminal::with_events([RuntimeEvent::Ignored]);
    let mut ignored_app = app(None);
    let priming = run_splash(&mut ignored_terminal, &mut ignored_app)
        .await
        .expect("splash with Ignored event should succeed");
    assert_eq!(priming, None);
    let ignored_draws = ignored_terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(ignored_draws as u64, theme::SPLASH_TOTAL_FRAMES);

    let mut resize_terminal = HarnessTerminal::with_events([RuntimeEvent::Resize]);
    let mut resize_app = app(None);
    let priming = run_splash(&mut resize_terminal, &mut resize_app)
        .await
        .expect("splash with Resize event should succeed");
    assert_eq!(priming, None);
    let resize_draws = resize_terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(resize_draws as u64, theme::SPLASH_TOTAL_FRAMES + 1);

    let mut mixed_terminal = HarnessTerminal::with_events([
        RuntimeEvent::Ignored,
        RuntimeEvent::Resize,
        RuntimeEvent::Quit,
    ]);
    let mut mixed_app = app(None);
    let priming = run_splash(&mut mixed_terminal, &mut mixed_app)
        .await
        .expect("splash with mixed events should break on Quit");
    assert_eq!(priming, Some(RuntimeEvent::Quit));
    let mixed_draws = mixed_terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(
        mixed_draws, 2,
        "frame 0 draw plus resize redraw before Quit"
    );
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
