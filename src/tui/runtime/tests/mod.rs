//! Shared test harness and fakes for the runtime's three seams.
//!
//! The session runner and event loop are written against [`TerminalRuntime`],
//! [`MeasureFetchWorker`], and [`RuntimeClock`], so every test here drives
//! them with scripted in-memory doubles: no real terminal, no network, and a
//! [`FakeClock`] the test advances itself.
//!
//! The fakes live in [`terminal_fakes`] and [`fetch_fakes`]. The test cases
//! live in child modules grouped by what they exercise:
//!
//! - [`schedule`] — refresh-interval policy and schedule overrides
//! - [`loop_flow`] — happy-path polling, refresh cadence, and coalescing
//! - [`splash_and_clock`] — splash handoff, alert expiry, and animation cadence
//! - [`input_routing`] — vim key sequences, leader popup, and hit-map clicks
//! - [`keymap`] — per-mode key and mouse lookup tables
//! - [`config_io`] — off-loop interactive config reads, writes, and races
//! - [`lifecycle`] — URL switching/clearing, startup state, history writer, and `RuntimeOptions`
//! - [`fetch_scheduler`] — generation correlation, discard cleanup, and task abort on drop
//! - [`signals_and_redraw`] — shutdown signals, startup diagnostic routing, and redraw hygiene
//! - [`failure_paths`] — terminal/fetch I/O failures, cancellation, and error chains
//! - [`terminal`] — TTY checks, double-enter guard, setup rollback, and cleanup ordering
//! - [`terminal_safety`] — OS input-reader thread, panic-restore suppression, and partial retry

mod config_io;
mod failure_paths;
mod fetch_fakes;
mod fetch_scheduler;
mod input_routing;
mod keymap;
mod lifecycle;
mod loop_flow;
mod schedule;
mod signals_and_redraw;
mod splash_and_clock;
mod terminal;
mod terminal_fakes;
mod terminal_safety;

use fetch_fakes::*;
use terminal_fakes::*;

use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant, SystemTime},
};

use crate::{
    device_url::DeviceUrl,
    refresh_interval::{MIN_SECS as MIN_REFRESH_INTERVAL_SECS, RefreshInterval},
};
use serde_json::{Value, json};

use crate::tui::{app::TuiApp, theme};

use super::{
    AdapterRunOptions, RuntimeError, apply_startup_diagnostic,
    config_io::ConfigIo,
    effective_config::runtime_refresh_schedule_interval,
    event::{InputMode, RuntimeEvent},
    event_loop::{ANIMATION_FRAME_INTERVAL, FETCH_RESULT_POLL_INTERVAL, LoopAdapters},
    fetch::{
        ApplyOutcome, BackgroundMeasureFetcher, FetchCompletion, FetchGeneration, FetchScheduler,
        MeasureFetchWorker, SuppressPanicRestoreFuture, observe_fetch_handle,
    },
    history_writer::HistoryWriter,
    is_interactive_terminal, load_startup_state, run_session, run_with_adapters,
    schedule::RuntimeClock,
    signals::ShutdownSignal,
    splash::{SPLASH_FRAME_INTERVAL, run_splash},
    terminal::TerminalRuntime,
    terminal_input::TerminalInput,
    terminal_teardown::{
        SetupGuard, TerminalCleanupStep, TerminalState, is_terminal_panic_restore_suppressed,
        restore_terminal_state_for_panic, rollback_terminal_setup, run_cleanup_steps,
        suppress_terminal_panic_restore, sync_terminal_state_to, take_terminal_state_from,
        terminal_cleanup_steps, terminal_state_from,
    },
};

#[derive(Debug)]
struct FakeClock {
    now: Rc<Cell<Instant>>,
    origin_instant: Instant,
    origin_system: SystemTime,
}

impl FakeClock {
    fn new(now: Rc<Cell<Instant>>) -> Self {
        let origin_instant = now.get();
        Self {
            now,
            origin_instant,
            // Matches `HarnessFetcher`'s default completion timestamp so alert
            // lifetimes start cleanly at elapsed = 0 in harness tests.
            origin_system: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
        }
    }
}

impl RuntimeClock for FakeClock {
    fn now(&mut self) -> Instant {
        self.now.get()
    }

    fn system_now(&mut self) -> SystemTime {
        self.origin_system
            + self
                .now
                .get()
                .saturating_duration_since(self.origin_instant)
    }
}

fn test_clock_start() -> Rc<Cell<Instant>> {
    Rc::new(Cell::new(Instant::now()))
}

async fn run_with_harness_clock<T, F>(
    terminal: &mut T,
    app: &mut TuiApp,
    fetcher: &mut F,
    clock: Rc<Cell<Instant>>,
) -> Result<(), RuntimeError>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
{
    let mut clock = FakeClock::new(clock);
    let mut shutdown = ShutdownSignal::never();
    let refresh_schedule_interval = app.refresh_interval.as_duration();
    run_session(
        app,
        LoopAdapters {
            terminal,
            fetcher,
            clock: &mut clock,
        },
        AdapterRunOptions::new(refresh_schedule_interval, &mut shutdown),
    )
    .await
}

fn app(configured_url: Option<DeviceUrl>) -> TuiApp {
    TuiApp::new(configured_url, refresh(30))
}

/// A refresh interval for tests, clamped rather than rejected so a case can
/// name an out-of-range number and still get a value to hand to the model.
fn refresh(seconds: u64) -> RefreshInterval {
    RefreshInterval::clamping(Duration::from_secs(seconds))
}

fn configured_url() -> DeviceUrl {
    DeviceUrl::parse("http://192.168.1.201/").expect("test URL should parse")
}

fn second_url() -> DeviceUrl {
    DeviceUrl::parse("http://192.168.1.202/").expect("second test URL should parse")
}

fn successful_payload() -> Value {
    json!({
        "aqi": 42,
        "rco2": 612,
        "pm02": 7.4
    })
}

fn later_successful_payload() -> Value {
    json!({
        "aqi": 55,
        "rco2": 650,
        "pm02": 8.1
    })
}

fn terminal_error_message(error: &RuntimeError) -> String {
    match error {
        RuntimeError::Terminal(error) => error.to_string(),
        RuntimeError::Device(error) => error.to_string(),
        RuntimeError::DeviceUrl(error) => error.to_string(),
        RuntimeError::NonInteractiveTerminal => error.to_string(),
        RuntimeError::FetchTask(message) => message.clone(),
        RuntimeError::Secondary { primary, .. } => terminal_error_message(primary),
        RuntimeError::Cleanup { primary, .. } => terminal_error_message(primary),
    }
}

fn secondary_error_message(error: &RuntimeError) -> Option<String> {
    match error {
        RuntimeError::Secondary { secondary, .. } => Some(secondary.to_string()),
        RuntimeError::Cleanup { primary, .. } => secondary_error_message(primary),
        _ => None,
    }
}

fn cleanup_error_message(error: &RuntimeError) -> Option<String> {
    match error {
        RuntimeError::Cleanup { cleanup, .. } => Some(cleanup.to_string()),
        _ => None,
    }
}
