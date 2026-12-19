//! Shared in-process harness and fetch doubles for CLI unit tests.
//!
//! Captures stdout and stderr into `Vec<u8>` buffers, injects a deterministic
//! clock and resolved [`HistoryPaths`], and replaces live HTTP fetches with
//! [`StubFetcher`] so orchestration tests run without process-wide env mutation
//! or network sockets.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    device::{DeviceError, FetchSettings},
    device_url::DeviceUrl,
    sensors::SensorSnapshot,
};

use super::super::{
    CliError,
    context::{CliContext, CliEnv, CliIo, FetchedSnapshot, SnapshotFetcher},
    env::HistoryPaths,
    fetch::run_fetch,
    resolve::{FetchAction, OneShotFormat},
};

pub(super) struct StubFetcher<F>(F);

impl<F> StubFetcher<F>
where
    F: FnMut(FetchSettings, &DeviceUrl) -> Result<FetchedSnapshot, DeviceError> + Send,
{
    pub(super) fn new(f: F) -> Self {
        Self(f)
    }
}

impl<F> SnapshotFetcher for StubFetcher<F>
where
    F: FnMut(FetchSettings, &DeviceUrl) -> Result<FetchedSnapshot, DeviceError> + Send,
{
    async fn fetch(
        &mut self,
        settings: FetchSettings,
        device_url: &DeviceUrl,
    ) -> Result<FetchedSnapshot, DeviceError> {
        (self.0)(settings, device_url)
    }
}

pub(super) struct CapturedOutput {
    pub stdout: String,
    pub stderr: String,
    pub outcome: Result<(), CliError>,
}

pub(super) struct FetchEnvBuilder {
    pub history_paths: HistoryPaths,
    pub no_color: bool,
    pub stdout_is_tty: bool,
    pub fetch_settings: Result<FetchSettings, CliError>,
    pub now: SystemTime,
}

impl Default for FetchEnvBuilder {
    fn default() -> Self {
        Self {
            history_paths: HistoryPaths::default(),
            no_color: false,
            stdout_is_tty: false,
            fetch_settings: Ok(FetchSettings::default()),
            now: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        }
    }
}

impl FetchEnvBuilder {
    pub(super) fn with_history(mut self, read: Option<PathBuf>, record: Option<PathBuf>) -> Self {
        self.history_paths = HistoryPaths { read, record };
        self
    }

    pub(super) fn with_tty(mut self, stdout_is_tty: bool) -> Self {
        self.stdout_is_tty = stdout_is_tty;
        self
    }

    pub(super) fn with_no_color_env(mut self, no_color: bool) -> Self {
        self.no_color = no_color;
        self
    }

    pub(super) fn with_fetch_settings(
        mut self,
        fetch_settings: Result<FetchSettings, CliError>,
    ) -> Self {
        self.fetch_settings = fetch_settings;
        self
    }

    pub(super) fn with_now(mut self, now: SystemTime) -> Self {
        self.now = now;
        self
    }

    pub(super) async fn run_with_fetcher<F>(self, action: FetchAction, fetcher: F) -> CapturedOutput
    where
        F: SnapshotFetcher,
    {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let now = self.now;
        let outcome = {
            let io = CliIo::new(&mut stdout, &mut stderr, self.stdout_is_tty);
            let env = CliEnv::new(self.history_paths, self.no_color, self.fetch_settings);
            let mut ctx = CliContext::new(io, env, move || now, fetcher);
            run_fetch(action, &mut ctx).await
        };

        CapturedOutput {
            stdout: String::from_utf8(stdout).expect("stdout must be valid UTF-8"),
            stderr: String::from_utf8(stderr).expect("stderr must be valid UTF-8"),
            outcome,
        }
    }
}

pub(super) fn fetch_action(
    url_override: Option<&str>,
    config_path: Option<PathBuf>,
    format: OneShotFormat,
) -> FetchAction {
    FetchAction {
        url_override: url_override.map(str::to_owned),
        config_path,
        format,
        verbose: 0,
    }
}

pub(super) fn ok_snapshot(
    snapshot: SensorSnapshot,
    duration_ms: u64,
) -> StubFetcher<impl FnMut(FetchSettings, &DeviceUrl) -> Result<FetchedSnapshot, DeviceError> + Send>
{
    StubFetcher::new(move |_, _| {
        Ok(FetchedSnapshot {
            snapshot: snapshot.clone(),
            duration: Duration::from_millis(duration_ms),
        })
    })
}

pub(super) fn unreachable_fetcher()
-> StubFetcher<impl FnMut(FetchSettings, &DeviceUrl) -> Result<FetchedSnapshot, DeviceError> + Send>
{
    StubFetcher::new(|_, url| {
        panic!("fetcher should not have been called for {url}");
    })
}
