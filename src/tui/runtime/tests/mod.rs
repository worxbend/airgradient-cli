//! Shared fakes for the runtime's two seams.
//!
//! The event loop is written against [`TerminalRuntime`] and
//! [`MeasureFetchWorker`], so every test here drives it with scripted
//! in-memory doubles: no real terminal, no network, and a clock the test
//! advances itself. That is what keeps these tests fast and deterministic
//! instead of sleeping through real refresh intervals.
//!
//! The test cases themselves live in the child modules, grouped by what they
//! exercise: [`schedule`] (interval policy), [`loop_flow`] (the happy path
//! and refresh timing), [`input_routing`] (keys, leader sequences, and
//! clicks), and [`failure_paths`] (I/O failures, cancellation, and terminal
//! cleanup).

mod failure_paths;
mod fetch_fakes;
mod input_routing;
mod lifecycle;
mod loop_flow;
mod schedule;
mod signals_and_redraw;
mod splash_and_clock;
mod terminal;
mod terminal_fakes;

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
    effective_config::runtime_refresh_schedule_interval,
    event::{InputMode, RuntimeEvent},
    event_loop::{ANIMATION_FRAME_INTERVAL, FETCH_RESULT_POLL_INTERVAL, LoopConfig, run_loop},
    fetch::{
        ApplyOutcome, BackgroundMeasureFetcher, FetchCompletion, FetchGeneration, FetchScheduler,
        MeasureFetchWorker, observe_fetch_handle,
    },
    history_writer::HistoryWriter,
    is_interactive_terminal, load_startup_state, run_with_adapters,
    run_with_adapters_with_refresh_interval,
    schedule::RuntimeClock,
    signals::{ShutdownSignal, ShutdownTrigger},
    splash::{SPLASH_FRAME_INTERVAL, run_splash},
    terminal::{
        TerminalCleanupStep, TerminalRuntime, TerminalState, run_cleanup_steps,
        sync_terminal_state_to, take_terminal_state_from, terminal_cleanup_steps,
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
    terminal.enter()?;

    let mut clock = FakeClock::new(clock);
    let mut shutdown = ShutdownSignal::never();
    let refresh_schedule_interval = app.refresh_interval.as_duration();
    let result = run_loop(
        terminal,
        app,
        fetcher,
        &mut clock,
        LoopConfig {
            initial_refresh_schedule_interval: refresh_schedule_interval,
            priming_event: None,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await;
    let cleanup_result = terminal.cleanup();

    match (result, cleanup_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(()), Err(cleanup)) => Err(cleanup),
        (Err(primary), Err(cleanup)) => Err(RuntimeError::with_cleanup_failure(primary, cleanup)),
    }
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
