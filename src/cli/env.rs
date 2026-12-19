//! Process environment reads for CLI runtime settings.
//!
//! Keeps environment variable access behind pure helpers ([`HistoryPaths::from_env`],
//! [`fetch_settings_from`], and [`no_color_env_from`]) so unit tests exercise
//! the exact decision logic without mutating process-wide environment variables.

use std::{env, ffi::OsStr, num::NonZeroU64, path::PathBuf, time::Duration};

use crate::{device, history};

use super::CliError;

/// Set to anything to stop fetches from appending to `history.jsonl`.
const NO_HISTORY_ENV: &str = "AIRGRADIENT_CLI_NO_HISTORY";

/// Optional HTTP request timeout override in milliseconds.
const FETCH_TIMEOUT_ENV: &str = "AIRGRADIENT_CLI_FETCH_TIMEOUT_MS";

/// Standard `NO_COLOR` convention (`https://no-color.org/`): any non-empty
/// value disables ANSI color; an unset or empty variable has no effect.
const NO_COLOR_ENV: &str = "NO_COLOR";

/// Reading-history paths resolved once per CLI invocation.
///
/// `read` and `record` stay distinct because `AIRGRADIENT_CLI_NO_HISTORY`
/// disables appending new entries while still allowing trends, TUI charts, and
/// Waybar stale fallback to read existing history. Missing data directories
/// resolve to `None` rather than failing a command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct HistoryPaths {
    pub read: Option<PathBuf>,
    pub record: Option<PathBuf>,
}

impl HistoryPaths {
    pub(super) fn resolve() -> Self {
        Self::from_env(
            history::resolve_history_path(None).ok(),
            env::var_os(NO_HISTORY_ENV).as_deref(),
        )
    }

    pub(super) fn from_env(
        history_path: Option<PathBuf>,
        no_history_opt_out: Option<&OsStr>,
    ) -> Self {
        let record = if no_history_opt_out.is_some() {
            None
        } else {
            history_path.clone()
        };
        Self {
            read: history_path,
            record,
        }
    }
}

pub(super) fn fetch_settings() -> Result<device::FetchSettings, CliError> {
    let timeout_override = env::var_os(FETCH_TIMEOUT_ENV);
    fetch_settings_from(timeout_override.as_deref())
}

pub(super) fn fetch_settings_from(
    timeout_override: Option<&OsStr>,
) -> Result<device::FetchSettings, CliError> {
    let Some(raw) = timeout_override else {
        return Ok(device::FetchSettings::default());
    };

    let Some(value) = raw.to_str() else {
        return Err(CliError::NonUtf8FetchTimeoutOverride {
            value: raw.to_string_lossy().into_owned(),
        });
    };

    let millis =
        value
            .parse::<NonZeroU64>()
            .map_err(|source| CliError::InvalidFetchTimeoutOverride {
                value: value.to_owned(),
                source,
            })?;

    let settings = device::FetchSettings::try_new(Duration::from_millis(millis.get()))
        .expect("NonZeroU64 milliseconds always produces a positive Duration");
    Ok(settings)
}

pub(super) fn no_color_env() -> bool {
    no_color_env_from(env::var_os(NO_COLOR_ENV).as_deref())
}

pub(super) fn no_color_env_from(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}
