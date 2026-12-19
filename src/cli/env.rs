//! Process environment reads for CLI runtime settings.
//!
//! Keeps environment variable access behind pure helpers ([`recording_path_from`],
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

/// Where the reading history lives, for *reading* it.
///
/// `None` when no data directory can be resolved. Deliberately not an error: a
/// machine with neither `XDG_DATA_HOME` nor `HOME` set can still fetch and
/// display readings, and refusing to start the dashboard over a missing chart
/// would be the wrong trade.
pub(super) fn history_path() -> Option<PathBuf> {
    history::resolve_history_path(None).ok()
}

/// Where new readings are recorded, or `None` to record nothing.
///
/// The same file as [`history_path`], minus callers that opted out via
/// `AIRGRADIENT_CLI_NO_HISTORY`. Deliberately does *not* gate reading so
/// replaying an existing history still works read-only.
pub(super) fn recording_path() -> Option<PathBuf> {
    recording_path_from(history_path(), env::var_os(NO_HISTORY_ENV).as_deref())
}

pub(super) fn recording_path_from(
    history_path: Option<PathBuf>,
    no_history_opt_out: Option<&OsStr>,
) -> Option<PathBuf> {
    if no_history_opt_out.is_some() {
        return None;
    }

    history_path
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
