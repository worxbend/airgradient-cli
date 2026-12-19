//! Owns the TUI process lifecycle: resolve configuration, take over the
//! terminal, run the event loop, and restore the terminal on the way out.
//!
//! The pieces are split so each has one reason to change:
//!
//! - [`effective_config`] — merging config file, CLI overrides, and defaults
//! - [`terminal`] — the crossterm/ratatui adapter and event translation
//! - [`terminal_teardown`] — teardown ordering, setup rollback, and panic hook
//! - [`signals`] — Unix termination signal handling and shutdown seam
//! - [`event`] — what a keypress means in the currently active mode
//! - [`fetch`] — scheduling background measurement fetches
//! - [`history_writer`] — off-loop bounded persistence for reading history
//! - [`schedule`] — when the next automatic refresh is due
//! - [`splash`] — the startup splash animation and input priming
//! - [`event_loop`] — the draw/poll/refresh loop that drives them
//!
//! Everything below the top-level [`run`] is written against the
//! [`terminal::TerminalRuntime`] and [`fetch::MeasureFetchWorker`] traits, so
//! the loop is tested with in-memory fakes and no real terminal.

mod effective_config;
mod event;
mod event_loop;
mod fetch;
mod history_writer;
mod keymap;
mod schedule;
mod signals;
mod splash;
mod terminal;
mod terminal_teardown;
mod view_events;

#[cfg(test)]
mod tests;

use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    time::Duration,
};

use thiserror::Error;

use crate::{
    device::{self, FetchSettings},
    device_url::DeviceUrlError,
    history::{self, Reading},
    tui::app::{MAX_READING_HISTORY, PaletteMessage, TuiApp},
};

use effective_config::{EffectiveConfig, runtime_refresh_schedule_interval};
use event::RuntimeEvent;
use event_loop::{LoopConfig, run_loop};
use fetch::{BackgroundMeasureFetcher, MeasureFetchWorker};
use history_writer::HistoryWriter;
use schedule::SystemClock;
use signals::ShutdownSignal;
use splash::run_splash;
use terminal::{CrosstermRuntime, TerminalRuntime};

pub use effective_config::TUI_TEST_REFRESH_INTERVAL_MS_ENV;

#[derive(Debug, Clone)]
pub struct RuntimeOptions {
    pub config_path: PathBuf,
    /// Where previously recorded readings are read from, so the chart opens
    /// with a shape. `None` when no data directory could be resolved.
    pub history_path: Option<PathBuf>,
    /// Where new readings are recorded, or `None` to record nothing.
    ///
    /// Separate from [`Self::history_path`] because reading and writing are
    /// different permissions: a session that must not add to the history can
    /// still draw the history that is already there.
    pub record_path: Option<PathBuf>,
    pub url_override: Option<String>,
    pub refresh_override_secs: Option<u64>,
    pub theme_override: Option<String>,
    pub fetch_settings: FetchSettings,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Device(#[from] device::DeviceError),

    #[error(transparent)]
    DeviceUrl(#[from] DeviceUrlError),

    #[error("terminal I/O failed")]
    Terminal(#[from] io::Error),

    #[error("TUI requires an interactive terminal")]
    NonInteractiveTerminal,

    #[error("background fetch task failed: {0}")]
    FetchTask(String),

    /// A failure that happened while already unwinding from another one, so
    /// neither message is lost when diagnosing a shutdown.
    #[error("{primary} (secondary runtime error: {secondary})")]
    Secondary {
        #[source]
        primary: Box<RuntimeError>,
        secondary: Box<RuntimeError>,
    },

    #[error("{primary} (terminal cleanup also failed: {cleanup})")]
    Cleanup {
        #[source]
        primary: Box<RuntimeError>,
        cleanup: io::Error,
    },
}

impl RuntimeError {
    pub(super) fn with_secondary_failure(primary: RuntimeError, secondary: RuntimeError) -> Self {
        RuntimeError::Secondary {
            primary: Box::new(primary),
            secondary: Box::new(secondary),
        }
    }

    /// Flattens a cleanup failure into an `io::Error` so the `Cleanup` variant
    /// stays a leaf: cleanup errors are always reported alongside the primary
    /// failure, never as the head of another error chain.
    fn with_cleanup_failure(primary: RuntimeError, cleanup: RuntimeError) -> Self {
        let cleanup = match cleanup {
            RuntimeError::Terminal(error) => error,
            RuntimeError::FetchTask(message) => io::Error::other(message),
            other => io::Error::other(other.to_string()),
        };

        RuntimeError::Cleanup {
            primary: Box::new(primary),
            cleanup,
        }
    }
}

pub async fn run(options: RuntimeOptions) -> Result<(), RuntimeError> {
    ensure_interactive_terminal()?;

    let (effective_config, restored_history) = load_startup_state(&options).await?;
    let fetch_client = options.fetch_settings.build_client()?;
    let mut app = TuiApp::new(
        effective_config.configured_url,
        effective_config.refresh_interval,
    );
    app.theme = effective_config.theme;
    app.config_path = Some(options.config_path.clone());
    // Live history persistence runs off the event-loop task through
    // `HistoryWriter` below rather than synchronously inside `TuiApp`.
    app.history_path = None;

    if !restored_history.is_empty() {
        app.restore_history(restored_history);
    }

    let refresh_schedule_interval = runtime_refresh_schedule_interval(
        app.refresh_interval.as_duration(),
        env::var(TUI_TEST_REFRESH_INTERVAL_MS_ENV).ok().as_deref(),
    );

    apply_startup_diagnostic(&mut app, effective_config.current_error);

    let mut shutdown = ShutdownSignal::install();
    let history_writer = options.record_path.clone().map(HistoryWriter::spawn);
    let mut terminal = CrosstermRuntime::default();
    let mut fetcher = BackgroundMeasureFetcher::new(fetch_client);

    let result = run_with_adapters_with_refresh_interval(
        &mut terminal,
        &mut app,
        &mut fetcher,
        AdapterRunOptions {
            refresh_schedule_interval,
            show_splash: true,
            history_writer: history_writer.as_ref(),
            shutdown: &mut shutdown,
        },
    )
    .await;

    if let Some(writer) = history_writer {
        writer.shutdown().await;
    }

    result
}

/// Routes startup resolution diagnostics to the surface that fits the session.
///
/// An unconfigured TUI has no initial fetch, so `app.current_error` displays
/// the error panel cleanly. A configured TUI immediately starts fetching:
/// putting CLI/config warnings into `app.current_error` would render
/// `"Retrying After Error"` during the initial fetch and vanish the moment
/// `finish_fetch_success` clears `current_error`, so route them into
/// `app.palette_message` instead.
pub(super) fn apply_startup_diagnostic(app: &mut TuiApp, diagnostic: Option<String>) {
    let Some(message) = diagnostic else {
        return;
    };

    if app.configured_url.is_none() {
        app.current_error = Some(message);
    } else {
        app.palette_message = Some(PaletteMessage::error(message));
    }
}

/// Runs startup disk reads (`config.json` and `history.jsonl`) off the Tokio
/// executor thread so slow filesystems never stall async tasks.
async fn load_startup_state(
    options: &RuntimeOptions,
) -> Result<(EffectiveConfig, Vec<Reading>), RuntimeError> {
    let startup_options = options.clone();
    tokio::task::spawn_blocking(move || {
        let effective_config = EffectiveConfig::resolve(&startup_options);
        // Best-effort: an unreadable history costs the chart, not the dashboard.
        let restored_history = startup_options
            .history_path
            .as_deref()
            .and_then(|path| {
                history::load_recent(path, MAX_READING_HISTORY)
                    .inspect_err(|error| {
                        tracing::warn!(
                            path = %path.display(),
                            error = %error,
                            "failed to load startup reading history"
                        );
                    })
                    .ok()
            })
            .unwrap_or_default();
        (effective_config, restored_history)
    })
    .await
    .map_err(|error| io::Error::other(format!("startup I/O task failed: {error}")).into())
}

/// Both stdin and stdout must be TTYs: crossterm reads raw-mode input from
/// stdin and draws the alternate screen to stdout. Stderr is intentionally not
/// required so `airgradient-cli --tui -vv 2>debug.log` can capture diagnostics
/// without blocking launch (see `src/main.rs`).
const fn is_interactive_terminal(stdin_is_tty: bool, stdout_is_tty: bool) -> bool {
    stdin_is_tty && stdout_is_tty
}

fn ensure_interactive_terminal() -> Result<(), RuntimeError> {
    if is_interactive_terminal(io::stdin().is_terminal(), io::stdout().is_terminal()) {
        Ok(())
    } else {
        Err(RuntimeError::NonInteractiveTerminal)
    }
}

struct AdapterRunOptions<'a> {
    refresh_schedule_interval: Duration,
    show_splash: bool,
    history_writer: Option<&'a HistoryWriter>,
    shutdown: &'a mut ShutdownSignal,
}

#[cfg(test)]
async fn run_with_adapters<T, F>(
    terminal: &mut T,
    app: &mut TuiApp,
    fetcher: &mut F,
) -> Result<(), RuntimeError>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
{
    let refresh_schedule_interval = app.refresh_interval.as_duration();
    let mut shutdown = ShutdownSignal::never();
    run_with_adapters_with_refresh_interval(
        terminal,
        app,
        fetcher,
        AdapterRunOptions {
            refresh_schedule_interval,
            show_splash: false,
            history_writer: None,
            shutdown: &mut shutdown,
        },
    )
    .await
}

/// Runs the loop between terminal setup and teardown. Cleanup runs even when
/// the loop failed, and a cleanup failure never masks the original error —
/// see [`RuntimeError::with_cleanup_failure`].
async fn run_with_adapters_with_refresh_interval<T, F>(
    terminal: &mut T,
    app: &mut TuiApp,
    fetcher: &mut F,
    options: AdapterRunOptions<'_>,
) -> Result<(), RuntimeError>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
{
    terminal.enter()?;

    // The splash is inside the same result as the loop, not returned with `?`
    // ahead of it. Once `enter` succeeds the terminal is in raw mode on the
    // alternate screen with mouse capture on, so any early return from here to
    // `cleanup` would hand the user back a terminal in that state.
    let mut clock = SystemClock;
    let splash_result: Result<Option<RuntimeEvent>, RuntimeError> = if options.show_splash {
        run_splash(terminal, app, &mut clock, options.shutdown).await
    } else {
        Ok(None)
    };
    let result = match splash_result {
        Ok(priming_event) => {
            run_loop(
                terminal,
                app,
                fetcher,
                &mut clock,
                LoopConfig {
                    initial_refresh_schedule_interval: options.refresh_schedule_interval,
                    priming_event,
                    history_writer: options.history_writer,
                    shutdown: options.shutdown,
                },
            )
            .await
        }
        Err(error) => Err(error),
    };
    let cleanup_result = terminal.cleanup();

    match (result, cleanup_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(()), Err(cleanup)) => Err(cleanup),
        (Err(primary), Err(cleanup)) => Err(RuntimeError::with_cleanup_failure(primary, cleanup)),
    }
}
