//! Deterministic splash timing, alert expiration, and animation cadence tests.
//!
//! Every deadline here is driven through [`FakeClock`] so splash frames,
//! 6-second alert lifetimes, and 100ms spinner ticks run instantaneously and
//! deterministically without sleeping.

use super::*;
use crate::{sensors::SensorSnapshot, tui::SPLASH_TOTAL_FRAMES};

#[tokio::test]
async fn run_splash_draws_every_frame_and_returns_none_when_no_key_arrives() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_events([]).with_clock(clock_cell);
    let mut app = app(None);

    let mut shutdown = ShutdownSignal::never();
    let priming = run_splash(&mut terminal, &mut app, &mut clock, &mut shutdown)
        .await
        .expect("splash should not error without a terminal failure");

    assert_eq!(priming, None);
    assert_eq!(app.splash_frame, None);
    assert_eq!(terminal.draw_count() as u64, SPLASH_TOTAL_FRAMES);
}

#[tokio::test]
async fn run_splash_skips_immediately_and_returns_the_triggering_key() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock_cell);
    let mut app = app(None);

    let mut shutdown = ShutdownSignal::never();
    let priming = run_splash(&mut terminal, &mut app, &mut clock, &mut shutdown)
        .await
        .expect("splash should not error without a terminal failure");

    assert_eq!(priming, Some(RuntimeEvent::Quit));
    assert_eq!(app.splash_frame, None);
    assert_eq!(terminal.read_modes, vec![InputMode::Splash]);
    assert_eq!(terminal.draw_count(), 1);
}

#[tokio::test]
async fn run_splash_dismisses_cleanly_on_unbound_key_with_splash_mode() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal =
        HarnessTerminal::with_events([RuntimeEvent::DismissSplash]).with_clock(clock_cell);
    let mut app = app(None);

    let mut shutdown = ShutdownSignal::never();
    let priming = run_splash(&mut terminal, &mut app, &mut clock, &mut shutdown)
        .await
        .expect("DismissSplash should end splash without error");

    assert_eq!(priming, None);
    assert_eq!(app.splash_frame, None);
    assert_eq!(terminal.read_modes, vec![InputMode::Splash]);
    assert_eq!(terminal.draw_count(), 1);
}

#[tokio::test]
async fn run_splash_ignores_non_input_events_and_redraws_on_resize() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut ignored_terminal =
        HarnessTerminal::with_events([RuntimeEvent::Ignored]).with_clock(clock_cell);
    let mut ignored_app = app(None);
    let mut shutdown = ShutdownSignal::never();
    let priming = run_splash(
        &mut ignored_terminal,
        &mut ignored_app,
        &mut clock,
        &mut shutdown,
    )
    .await
    .expect("splash with Ignored event should succeed");
    assert_eq!(priming, None);
    assert_eq!(ignored_terminal.draw_count() as u64, SPLASH_TOTAL_FRAMES);

    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut resize_terminal =
        HarnessTerminal::with_events([RuntimeEvent::Resize]).with_clock(clock_cell);
    let mut resize_app = app(None);
    let priming = run_splash(
        &mut resize_terminal,
        &mut resize_app,
        &mut clock,
        &mut shutdown,
    )
    .await
    .expect("splash with Resize event should succeed");
    assert_eq!(priming, None);
    assert_eq!(resize_terminal.draw_count() as u64, SPLASH_TOTAL_FRAMES + 1);

    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut mixed_terminal = HarnessTerminal::with_events([
        RuntimeEvent::Ignored,
        RuntimeEvent::Resize,
        RuntimeEvent::Quit,
    ])
    .with_clock(clock_cell);
    let mut mixed_app = app(None);
    let priming = run_splash(
        &mut mixed_terminal,
        &mut mixed_app,
        &mut clock,
        &mut shutdown,
    )
    .await
    .expect("splash with mixed events should break on Quit");
    assert_eq!(priming, Some(RuntimeEvent::Quit));
    assert_eq!(
        mixed_terminal.draw_count(),
        2,
        "frame 0 draw plus resize redraw before Quit"
    );
}

#[tokio::test]
async fn run_splash_advances_frame_when_ignored_events_pass_frame_deadline() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    // Frame 0 sees two Ignored events taking 20ms then 30ms (= 50ms frame
    // deadline), so frame 0 ends without another poll; frame 1 immediately
    // sees DismissSplash.
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::Ignored,
        RuntimeEvent::Ignored,
        RuntimeEvent::DismissSplash,
    ])
    .with_clock(clock_cell)
    .read_advance(Duration::from_millis(20))
    .read_advance(Duration::from_millis(30));
    let mut app = app(None);

    let mut shutdown = ShutdownSignal::never();
    let priming = run_splash(&mut terminal, &mut app, &mut clock, &mut shutdown)
        .await
        .expect("splash should advance past frame 0 at deadline");

    assert_eq!(priming, None);
    assert_eq!(
        terminal.poll_timeouts,
        vec![
            SPLASH_FRAME_INTERVAL,
            Duration::from_millis(30),
            SPLASH_FRAME_INTERVAL,
        ]
    );
    assert_eq!(terminal.draw_count(), 2, "frame 0 and frame 1 draws");
}

#[tokio::test]
async fn session_with_injected_clock_completes_splash_then_runs_initial_fetch() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock_cell);
    // Drive every splash frame via false polls advancing the injected clock,
    // then hand Quit to the main loop once the dashboard opens.
    for _ in 0..SPLASH_TOTAL_FRAMES {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(SPLASH_FRAME_INTERVAL);
    }
    let url = configured_url();
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(Some(url.clone()));
    let refresh_interval = app.refresh_interval.as_duration();
    let mut shutdown = ShutdownSignal::never();

    run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(refresh_interval, &mut shutdown).with_splash(true),
    )
    .await
    .expect("session should transition cleanly from splash into event loop");

    assert_eq!(app.splash_frame, None);
    assert_eq!(fetcher.calls, [url]);
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(42.0)
    );
    assert_eq!(
        terminal.draw_count() as u64,
        SPLASH_TOTAL_FRAMES + 1,
        "all splash frames plus the initial dashboard draw"
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn splash_priming_event_is_honored_as_first_loop_event() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock_cell);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    let refresh_interval = app.refresh_interval.as_duration();
    let mut shutdown = ShutdownSignal::never();

    run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(refresh_interval, &mut shutdown).with_splash(true),
    )
    .await
    .expect("runtime should quit cleanly via the priming event");

    assert_eq!(app.splash_frame, None);
    assert_eq!(
        terminal.draw_count(),
        1,
        "splash-priming Quit must exit without flashing a dashboard frame"
    );
}

#[tokio::test]
async fn splash_priming_quit_with_configured_url_skips_initial_fetch_and_dashboard_flash() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock_cell);
    let mut fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut app = app(Some(configured_url()));
    let refresh_interval = app.refresh_interval.as_duration();
    let mut shutdown = ShutdownSignal::never();

    run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(refresh_interval, &mut shutdown).with_splash(true),
    )
    .await
    .expect("splash Quit should exit cleanly");

    assert!(
        fetcher.calls.is_empty(),
        "splash Quit must not launch an unwanted HTTP fetch"
    );
    assert_eq!(terminal.draw_count(), 1);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn splash_priming_refresh_fires_only_one_fetch_and_modal_keys_still_prime() {
    let refresh_clock_cell = test_clock_start();
    let mut refresh_clock = FakeClock::new(refresh_clock_cell.clone());
    let mut refresh_terminal =
        HarnessTerminal::with_events([RuntimeEvent::Refresh, RuntimeEvent::Quit])
            .with_clock(refresh_clock_cell);
    let mut refresh_fetcher =
        HarnessFetcher::new([Ok(successful_payload()), Ok(later_successful_payload())]);
    let url = configured_url();
    let mut refresh_app = app(Some(url.clone()));
    let mut shutdown = ShutdownSignal::never();

    run_session(
        &mut refresh_app,
        LoopAdapters {
            terminal: &mut refresh_terminal,
            fetcher: &mut refresh_fetcher,
            clock: &mut refresh_clock,
        },
        AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown).with_splash(true),
    )
    .await
    .expect("splash Refresh should complete cleanly");

    assert_eq!(
        refresh_fetcher.calls,
        std::slice::from_ref(&url),
        "splash Refresh must be satisfied once by the initial fetch"
    );
    assert_eq!(
        refresh_app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(42.0)
    );

    let modal_clock_cell = test_clock_start();
    let mut modal_clock = FakeClock::new(modal_clock_cell.clone());
    let mut modal_terminal =
        HarnessTerminal::with_events([RuntimeEvent::ToggleThemeSettings, RuntimeEvent::Quit])
            .with_clock(modal_clock_cell);
    let mut modal_fetcher = HarnessFetcher::new([Ok(successful_payload())]);
    let mut modal_app = app(Some(url.clone()));

    run_session(
        &mut modal_app,
        LoopAdapters {
            terminal: &mut modal_terminal,
            fetcher: &mut modal_fetcher,
            clock: &mut modal_clock,
        },
        AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown).with_splash(true),
    )
    .await
    .expect("splash modal priming key should open modal cleanly");

    assert_eq!(modal_fetcher.calls, [url]);
    assert_eq!(modal_app.view, crate::tui::app::View::ThemeSettings);
}

#[tokio::test]
async fn splash_failure_still_restores_the_terminal() {
    let clock_cell = test_clock_start();
    let mut clock = FakeClock::new(clock_cell.clone());
    let mut terminal = HarnessTerminal::with_quit()
        .with_clock(clock_cell)
        .fail_draw("splash draw failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    let mut shutdown = ShutdownSignal::never();

    let error = run_session(
        &mut app,
        LoopAdapters {
            terminal: &mut terminal,
            fetcher: &mut fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(Duration::from_secs(30), &mut shutdown).with_splash(true),
    )
    .await
    .expect_err("splash draw failure should be returned");

    assert_eq!(terminal_error_message(&error), "splash draw failed");
    assert!(terminal.cleanup_called);
    assert!(fetcher.calls.is_empty());
}

#[tokio::test]
async fn runtime_expires_and_promotes_alerts_using_injected_system_clock() {
    let clock = test_clock_start();
    // Seed two alerts at `FakeClock`'s initial system time (UNIX_EPOCH + 60s)
    // by transitioning from healthy to unhealthy on both AQI and CO2.
    let mut app = app(None);
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(60);
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(25.0),
            co2: Some(500.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(10),
        t0,
    );
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(180.0),
            co2: Some(2200.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(10),
        t0,
    );
    let first_metric = app
        .current_alert()
        .expect("first alert should be queued")
        .metric_key;

    // Advance 5s (still showing first alert), then +1s (expires first and
    // promotes second, restamped to t0+6s), then quit to inspect promoted alert.
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit])
        .with_clock(clock.clone())
        .poll_advance(Duration::from_secs(5))
        .poll_advance(Duration::from_secs(1));
    terminal.polls.push_back(Ok(false));
    terminal.polls.push_back(Ok(false));
    let mut fetcher = HarnessFetcher::new([]);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock.clone())
        .await
        .expect("loop should promote queued alert cleanly");

    let promoted = app
        .current_alert()
        .expect("second alert should be promoted after 6s");
    assert_ne!(promoted.metric_key, first_metric);

    // Run another 6s to verify the promoted alert also expires cleanly.
    let mut terminal2 = HarnessTerminal::with_events([RuntimeEvent::Quit])
        .with_clock(clock.clone())
        .poll_advance(Duration::from_secs(6));
    terminal2.polls.push_back(Ok(false));

    run_with_harness_clock(&mut terminal2, &mut app, &mut fetcher, clock)
        .await
        .expect("loop should expire promoted alert cleanly");

    assert_eq!(app.current_alert(), None);
}

#[tokio::test]
async fn spinner_advances_on_cadence_under_mouse_moves_and_ignores_short_polls() {
    let clock = test_clock_start();
    // Continuous Ignored events (e.g. MouseEventKind::Moved) every 40ms across
    // 220ms plus a short 10ms false poll must advance animation_frame exactly
    // twice (at 100ms and 200ms) — neither frozen nor accelerated.
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::Ignored,
        RuntimeEvent::Ignored,
        RuntimeEvent::Ignored,
        RuntimeEvent::Ignored,
        RuntimeEvent::Ignored,
        RuntimeEvent::Quit,
    ])
    .with_clock(clock.clone());
    // 40ms + 40ms + 20ms (=100ms, frame 1) + 10ms false poll (no advance) +
    // 50ms + 50ms (=210ms, frame 2)
    terminal.polls.push_back(Ok(true));
    terminal.poll_advances.push_back(Duration::from_millis(40));
    terminal.polls.push_back(Ok(true));
    terminal.poll_advances.push_back(Duration::from_millis(40));
    terminal.polls.push_back(Ok(true));
    terminal.poll_advances.push_back(Duration::from_millis(20));
    terminal.polls.push_back(Ok(false));
    terminal.poll_advances.push_back(Duration::from_millis(10));
    terminal.polls.push_back(Ok(true));
    terminal.poll_advances.push_back(Duration::from_millis(50));
    terminal.polls.push_back(Ok(true));
    terminal.poll_advances.push_back(Duration::from_millis(50));

    let mut fetcher = HarnessFetcher::pending_then([None, None, None, None, None, None, None]);
    let mut app = app(Some(configured_url()));

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("loop should advance spinner cleanly under mouse moves");

    assert_eq!(app.animation_frame, 2);
    assert!(
        terminal
            .poll_timeouts
            .iter()
            .all(|timeout| *timeout <= ANIMATION_FRAME_INTERVAL)
    );
}

#[tokio::test]
async fn idle_dashboard_performs_zero_redraws_across_poll_timeouts() {
    let clock = test_clock_start();
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).with_clock(clock.clone());
    for _ in 0..10 {
        terminal.polls.push_back(Ok(false));
        terminal.poll_advances.push_back(Duration::from_millis(100));
    }
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_harness_clock(&mut terminal, &mut app, &mut fetcher, clock)
        .await
        .expect("idle loop should exit cleanly");

    assert_eq!(app.animation_frame, 0);
    assert_eq!(
        terminal.draw_count(),
        1,
        "idle dashboard must only draw once on startup and perform zero redraws on poll timeouts"
    );
}
