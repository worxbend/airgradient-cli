//! Injectable I/O, environment, clock, and fetch seams for CLI execution.
//!
//! Keeps [`super::run`] wired to process stdio, environment variables, system
//! time, and [`crate::fetch_snapshot`] while allowing in-process orchestration
//! tests to drive `fetch`, `config`, and `themes` deterministically without
//! mutating process globals or spawning real HTTP servers.

use std::{
    error::Error,
    future::Future,
    io::Write,
    time::{Duration, Instant, SystemTime},
};

use crate::{
    device::{DeviceError, FetchSettings},
    device_url::DeviceUrl,
    sensors::SensorSnapshot,
    terminal_text::sanitize_terminal_text,
};

use super::{
    CliError,
    env::{self, HistoryPaths},
    write_error, write_stdout_line_to, write_stdout_to,
};

/// Injectable stdout/stderr writers and terminal capability for CLI commands.
pub(super) struct CliIo<'a> {
    stdout: &'a mut (dyn Write + Send),
    stderr: &'a mut (dyn Write + Send),
    stdout_is_tty: bool,
}

impl<'a> CliIo<'a> {
    pub(super) fn new(
        stdout: &'a mut (dyn Write + Send),
        stderr: &'a mut (dyn Write + Send),
        stdout_is_tty: bool,
    ) -> Self {
        Self {
            stdout,
            stderr,
            stdout_is_tty,
        }
    }

    pub(super) fn stdout_is_tty(&self) -> bool {
        self.stdout_is_tty
    }

    pub(super) fn write_stdout(&mut self, content: &str) -> Result<(), CliError> {
        write_stdout_to(&mut self.stdout, content)
    }

    pub(super) fn write_stdout_line(&mut self, content: &str) -> Result<(), CliError> {
        write_stdout_line_to(&mut self.stdout, content)
    }

    pub(super) fn write_warning(&mut self, warning: &str) {
        let _ = writeln!(self.stderr, "warning: {}", sanitize_terminal_text(warning));
    }

    pub(super) fn write_error(&mut self, error: &dyn Error, verbose: u8) {
        let _ = write_error(&mut self.stderr, error, verbose);
    }
}

/// Resolved process environment inputs for a one-shot fetch invocation.
pub(super) struct CliEnv {
    pub history_paths: HistoryPaths,
    pub no_color: bool,
    fetch_settings: Result<FetchSettings, CliError>,
}

impl CliEnv {
    pub(super) fn from_process() -> Self {
        Self {
            history_paths: HistoryPaths::resolve(),
            no_color: env::no_color_env(),
            fetch_settings: env::fetch_settings(),
        }
    }

    #[cfg(test)]
    pub(super) fn new(
        history_paths: HistoryPaths,
        no_color: bool,
        fetch_settings: Result<FetchSettings, CliError>,
    ) -> Self {
        Self {
            history_paths,
            no_color,
            fetch_settings,
        }
    }

    pub(super) fn take_fetch_settings(&mut self) -> Result<FetchSettings, CliError> {
        std::mem::replace(&mut self.fetch_settings, Ok(FetchSettings::default()))
    }
}

/// Snapshot and elapsed latency returned by a [`SnapshotFetcher`].
pub(super) struct FetchedSnapshot {
    pub snapshot: SensorSnapshot,
    pub duration: Duration,
}

/// Seam for fetching one normalized sensor snapshot from a resolved device URL.
pub(super) trait SnapshotFetcher {
    fn fetch(
        &mut self,
        settings: FetchSettings,
        device_url: &DeviceUrl,
    ) -> impl Future<Output = Result<FetchedSnapshot, DeviceError>> + Send;
}

/// Production [`SnapshotFetcher`] backed by [`crate::fetch_snapshot`].
pub(super) struct LiveSnapshotFetcher;

impl SnapshotFetcher for LiveSnapshotFetcher {
    async fn fetch(
        &mut self,
        settings: FetchSettings,
        device_url: &DeviceUrl,
    ) -> Result<FetchedSnapshot, DeviceError> {
        let client = settings.build_client()?;
        let started = Instant::now();
        let snapshot = crate::fetch_snapshot(&client, device_url).await?;
        Ok(FetchedSnapshot {
            snapshot,
            duration: started.elapsed(),
        })
    }
}

/// Execution context for one-shot fetch orchestration.
pub(super) struct CliContext<'a, C, F> {
    pub io: CliIo<'a>,
    pub env: CliEnv,
    clock: C,
    pub fetcher: F,
}

impl<'a, C, F> CliContext<'a, C, F>
where
    C: FnMut() -> SystemTime,
{
    pub(super) fn new(io: CliIo<'a>, env: CliEnv, clock: C, fetcher: F) -> Self {
        Self {
            io,
            env,
            clock,
            fetcher,
        }
    }

    pub(super) fn now(&mut self) -> SystemTime {
        (self.clock)()
    }
}
