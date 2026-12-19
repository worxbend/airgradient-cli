//! Session lifecycle invariants: URL switching/clearing mid-fetch, startup
//! state loading, off-loop history persistence, error sanitization, and
//! [`RuntimeOptions`] construction.

use std::{path::PathBuf, time::SystemTime};

use crate::{
    device::FetchSettings,
    history::{self, Reading},
    sensors::{SensorSnapshot, Trend},
    tui::runtime::RuntimeOptions,
};

use super::*;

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
    let mut clock = FakeClock::new(test_clock_start());
    run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown)
            .with_history_writer(Some(&writer)),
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
    let mut clock = FakeClock::new(test_clock_start());
    run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown)
            .with_history_writer(Some(&writer)),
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

    let options = RuntimeOptions::new(config_path).with_history_paths(history_path, None);

    let (effective, restored) = load_startup_state(&options)
        .await
        .expect("startup state should load off executor thread");

    assert_eq!(effective.configured_url, Some(configured_url()));
    assert_eq!(effective.refresh_interval.as_secs(), 15);
    assert_eq!(effective.theme.id, "nord");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].snapshot.aqi, Some(33.0));
}

#[test]
fn runtime_options_builder_populates_defaults_and_overrides() {
    let defaults = RuntimeOptions::new("/tmp/config.json");
    assert_eq!(defaults.config_path, PathBuf::from("/tmp/config.json"));
    assert_eq!(defaults.history_path, None);
    assert_eq!(defaults.record_path, None);
    assert_eq!(defaults.url_override, None);
    assert_eq!(defaults.refresh_override_secs, None);
    assert_eq!(defaults.theme_override, None);
    assert_eq!(defaults.fetch_settings, FetchSettings::default());

    let custom_fetch = FetchSettings::new(Duration::from_secs(12));
    let configured = RuntimeOptions::new("/tmp/config.json")
        .with_history_paths(
            PathBuf::from("/tmp/read.jsonl"),
            PathBuf::from("/tmp/write.jsonl"),
        )
        .with_url_override("http://192.168.1.201".to_owned())
        .with_refresh_override_secs(45)
        .with_theme_override("nord".to_owned())
        .with_fetch_settings(custom_fetch);

    assert_eq!(
        configured.history_path,
        Some(PathBuf::from("/tmp/read.jsonl"))
    );
    assert_eq!(
        configured.record_path,
        Some(PathBuf::from("/tmp/write.jsonl"))
    );
    assert_eq!(
        configured.url_override.as_deref(),
        Some("http://192.168.1.201")
    );
    assert_eq!(configured.refresh_override_secs, Some(45));
    assert_eq!(configured.theme_override.as_deref(), Some("nord"));
    assert_eq!(configured.fetch_settings, custom_fetch);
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
