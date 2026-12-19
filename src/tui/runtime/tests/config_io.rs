//! Deterministic runtime tests for off-loop interactive config I/O (`ConfigIo`).
//!
//! Verifies that Config Editor reads/saves, `ConcurrentModification`
//! re-arming, command-palette mutations, and Theme Settings confirmations run
//! off the Tokio `current_thread` event-loop thread and yield cleanly to
//! `ShutdownSignal`.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc as std_mpsc,
    },
    thread::{self, ThreadId},
    time::Duration,
};

use crate::{
    config,
    tui::app::{ConfigOp, PaletteMessageKind, View},
};

use super::*;

#[tokio::test(flavor = "current_thread")]
async fn deferred_config_editor_open_edit_save_runs_off_event_loop_thread() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");
    std::fs::write(
        &config_path,
        r#"{
            "server_url": "http://192.168.1.201/",
            "refresh_interval_secs": 30,
            "notifications_enabled": false,
            "start_minimized": true,
            "theme": "nord",
            "desktop_only": "preserved"
        }"#,
    )
    .unwrap();

    let loop_thread = thread::current().id();
    let worker_threads: Arc<Mutex<Vec<ThreadId>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&worker_threads);
    let config_io = ConfigIo::with_before_op_hook(config_path.clone(), move |_op| {
        recorded.lock().unwrap().push(thread::current().id());
    });

    let new_url = "192.168.1.202";
    let mut terminal = HarnessTerminal::with_events(
        [
            RuntimeEvent::ToggleConfigEditor, // LoadEditorDraft off-loop
            RuntimeEvent::Confirm,            // begin editing ServerUrl
            RuntimeEvent::ClearLine,
        ]
        .into_iter()
        .chain(new_url.chars().map(RuntimeEvent::PaletteChar))
        .chain([
            RuntimeEvent::Confirm, // commit ServerUrl to draft
            RuntimeEvent::NavLast, // Save & Close
            RuntimeEvent::Confirm, // SaveEditorDraft off-loop
            RuntimeEvent::Quit,
        ]),
    );
    let mut fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let mut app = app(Some(configured_url()));
    app.config_path = None;
    app.enable_deferred_config_io();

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
            .with_config_io(Some(&config_io)),
    )
    .await
    .expect("off-loop config editor save should complete cleanly");

    assert_eq!(app.config_path, None);
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(
        app.configured_url.as_ref().map(DeviceUrl::as_str),
        Some("http://192.168.1.202/")
    );
    assert_eq!(app.theme.id, "nord");
    // Reconciling the newly saved URL must immediately trigger a fetch for it.
    assert_eq!(fetcher.calls.len(), 2);
    assert_eq!(fetcher.calls[1].as_str(), "http://192.168.1.202/");

    let threads = worker_threads.lock().unwrap();
    assert_eq!(
        threads.len(),
        2,
        "expected LoadEditorDraft + SaveEditorDraft"
    );
    assert!(
        threads.iter().all(|id| *id != loop_thread),
        "config I/O must run off the Tokio current_thread event loop"
    );

    let persisted: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(persisted["server_url"], "http://192.168.1.202/");
    assert_eq!(persisted["notifications_enabled"], false);
    assert_eq!(persisted["start_minimized"], true);
    assert_eq!(persisted["desktop_only"], "preserved");
}

#[tokio::test(flavor = "current_thread")]
async fn deferred_config_editor_save_handles_concurrent_modification_and_rearms() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");
    std::fs::write(
        &config_path,
        r#"{"server_url": "http://192.168.1.201/", "refresh_interval_secs": 30, "theme": "airgradient"}"#,
    )
    .unwrap();

    let save_attempts = Arc::new(AtomicUsize::new(0));
    let attempts_in_hook = Arc::clone(&save_attempts);
    let hook_path = config_path.clone();
    let config_io = ConfigIo::with_before_op_hook(config_path.clone(), move |op| {
        if matches!(op, ConfigOp::SaveEditorDraft { .. })
            && attempts_in_hook.fetch_add(1, Ordering::AcqRel) == 0
        {
            // Simulate the desktop app modifying `config.json` while the user
            // had the TUI config editor open.
            std::fs::write(
                &hook_path,
                r#"{"server_url": "http://192.168.1.99/", "refresh_interval_secs": 60, "theme": "dracula"}"#,
            )
            .unwrap();
        }
    });

    let new_url = "192.168.1.50";
    let mut terminal = HarnessTerminal::with_events(
        [
            RuntimeEvent::ToggleConfigEditor,
            RuntimeEvent::Confirm, // edit ServerUrl
            RuntimeEvent::ClearLine,
        ]
        .into_iter()
        .chain(new_url.chars().map(RuntimeEvent::PaletteChar))
        .chain([
            RuntimeEvent::Confirm, // commit ServerUrl
            RuntimeEvent::NavLast, // Save & Close
            RuntimeEvent::Confirm, // first Save -> ConcurrentModification!
            RuntimeEvent::Confirm, // second Save -> overwrites after re-arm!
            RuntimeEvent::Quit,
        ]),
    );
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(None);
    app.enable_deferred_config_io();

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
            .with_config_io(Some(&config_io)),
    )
    .await
    .expect("second save after concurrent modification should succeed");

    assert_eq!(save_attempts.load(Ordering::Acquire), 2);
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(
        app.configured_url.as_ref().map(DeviceUrl::as_str),
        Some("http://192.168.1.50/")
    );
    let persisted = config::read_config(&config_path).unwrap();
    assert_eq!(
        persisted.server_url.as_deref(),
        Some("http://192.168.1.50/")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn deferred_concurrent_modification_keeps_editor_open_with_rearmed_error() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");
    std::fs::write(
        &config_path,
        r#"{"server_url": "http://192.168.1.201/", "refresh_interval_secs": 30}"#,
    )
    .unwrap();

    let hook_path = config_path.clone();
    let config_io = ConfigIo::with_before_op_hook(config_path.clone(), move |op| {
        if matches!(op, ConfigOp::SaveEditorDraft { .. }) {
            std::fs::write(
                &hook_path,
                r#"{"server_url": "http://192.168.1.99/", "refresh_interval_secs": 60}"#,
            )
            .unwrap();
        }
    });

    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleConfigEditor,
        RuntimeEvent::NavLast, // Save & Close
        RuntimeEvent::Confirm, // refused due to concurrent modification
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    app.enable_deferred_config_io();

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
            .with_config_io(Some(&config_io)),
    )
    .await
    .expect("loop should exit cleanly after concurrent modification refusal");

    assert_eq!(app.view, View::ConfigEditor);
    assert!(
        app.config_editor_error
            .as_deref()
            .is_some_and(|msg| msg.contains("changed on disk")),
        "unexpected editor error: {:?}",
        app.config_editor_error
    );
    assert_eq!(
        config::read_config(&config_path)
            .unwrap()
            .server_url
            .as_deref(),
        Some("http://192.168.1.99/"),
        "refused save must not clobber external change"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn deferred_palette_commands_and_theme_picker_persist_off_loop() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");
    let config_io = ConfigIo::new(config_path.clone());

    fn palette_cmd(cmd: &str) -> Vec<RuntimeEvent> {
        [RuntimeEvent::OpenPalette]
            .into_iter()
            .chain(cmd.chars().map(RuntimeEvent::PaletteChar))
            .chain([RuntimeEvent::Confirm])
            .collect()
    }

    let events = palette_cmd("url 192.168.1.201")
        .into_iter()
        .chain(palette_cmd("refresh 45"))
        .chain(palette_cmd("theme dracula"))
        .chain(palette_cmd("save"))
        .chain([
            RuntimeEvent::ToggleThemeSettings,
            RuntimeEvent::NavFirst,
            RuntimeEvent::Confirm,
            RuntimeEvent::Quit,
        ]);

    let mut terminal = HarnessTerminal::with_events(events);
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(None);
    app.enable_deferred_config_io();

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
            .with_config_io(Some(&config_io)),
    )
    .await
    .expect("deferred palette and theme picker writes should succeed");

    let persisted = config::read_config(&config_path).unwrap();
    assert_eq!(
        persisted.server_url.as_deref(),
        Some("http://192.168.1.201/")
    );
    assert_eq!(persisted.refresh_interval.as_secs(), 45);
    assert_eq!(persisted.theme, theme::ALL[0].id);
    assert_eq!(
        app.palette_message.as_ref().map(|msg| msg.kind),
        Some(PaletteMessageKind::Success)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_signal_interrupts_blocked_config_io_and_restores_terminal() {
    let temp_dir = tempfile::tempdir().unwrap();
    let config_path = temp_dir.path().join("config.json");

    let (trigger, mut shutdown) = ShutdownSignal::manual();
    let (release_tx, release_rx) = std_mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);

    let config_io = ConfigIo::with_before_op_hook(config_path, move |_op| {
        trigger.trigger();
        let _ = release_rx.lock().unwrap().recv();
    });

    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::ToggleConfigEditor]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    app.enable_deferred_config_io();

    let mut clock = FakeClock::new(test_clock_start());
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        run_session(
            &mut app,
            LoopAdapters {
                terminal: &mut terminal,
                fetcher: &mut fetcher,
                clock: &mut clock,
            },
            AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown)
                .with_config_io(Some(&config_io)),
        ),
    )
    .await
    .expect("ShutdownSignal must interrupt blocked ConfigIo promptly");

    result.expect("signal-interrupted ConfigIo should exit cleanly");
    assert!(
        terminal.cleanup_called,
        "terminal cleanup must still run when ShutdownSignal interrupts ConfigIo"
    );

    let _ = release_tx.send(());
}

#[tokio::test(flavor = "current_thread")]
async fn deferred_persistence_failures_surface_session_feedback_without_losing_live_changes() {
    let temp_dir = tempfile::tempdir().unwrap();
    let unwritable_path = temp_dir.path().join("as-dir");
    std::fs::create_dir(&unwritable_path).unwrap();
    let config_io = ConfigIo::new(unwritable_path);

    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::Confirm,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    let initial_theme = app.theme;
    app.enable_deferred_config_io();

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
            .with_config_io(Some(&config_io)),
    )
    .await
    .expect("persistence error must not abort the runtime loop");

    assert_ne!(app.theme.id, initial_theme.id);
    let message = app
        .palette_message
        .as_ref()
        .expect("persistence failure should surface in palette_message");
    assert_eq!(message.kind, PaletteMessageKind::Error);
    assert!(
        message.text.contains("for this session, failed to persist"),
        "{}",
        message.text
    );
}
