//! The recorded reading history behind the dashboard's chart.
//!
//! Every successful fetch appends one line here, so the chart has a shape to
//! draw the moment the dashboard opens instead of starting blank and filling in
//! over the next quarter of an hour. That is the whole reason this is on disk:
//! a trend is the one thing a live-only dashboard cannot show you.
//!
//! # Shape
//!
//! One JSON object per line ([JSON Lines]), oldest first. That format is chosen
//! for what appending costs: a new reading is a single `write` to the end of
//! the file, with no read of what is already there and nothing to rewrite. A
//! JSON array would mean parsing and re-serializing the whole history every
//! five seconds.
//!
//! It also fails well. A line truncated by a kill or a full disk costs that one
//! reading — [`load`] skips lines it cannot parse and keeps the rest — where a
//! single malformed array takes the lot.
//!
//! # Bounds
//!
//! The file is capped (see [`MAX_STORED_READINGS`]) and trimmed to the most
//! recent readings when it grows past [`TRIM_THRESHOLD_BYTES`]. Checking the
//! size is a `stat`; the trim itself is rare, and rewrites through
//! [`crate::atomic_file`] so an interrupted trim cannot cost the history.
//!
//! [JSON Lines]: https://jsonlines.org/

use std::{
    collections::VecDeque,
    env,
    ffi::OsStr,
    io::BufReader,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod io;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{atomic_file, sensors::SensorSnapshot};

#[cfg(test)]
use io::MAX_HISTORY_LINE_BYTES;
use io::{LineRead, append_line, ensure_parent_dir, open_history_file, read_bounded_line};

/// How many readings survive a trim.
///
/// At the default 30-second refresh this is about seventeen hours. It is a cap
/// on a local file of a few hundred kilobytes, not a retention policy -- the
/// dashboard only ever replays the newest [`MAX_READING_HISTORY`] of them, and
/// the rest are there for whatever wants to read the file later.
///
/// [`MAX_READING_HISTORY`]: crate::tui::app::MAX_READING_HISTORY
pub const MAX_STORED_READINGS: usize = 2000;

/// File size at which a trim is considered. Comfortably more than
/// [`MAX_STORED_READINGS`] lines, so trimming is occasional rather than
/// something every append pays for.
const TRIM_THRESHOLD_BYTES: u64 = 1024 * 1024;

/// Estimated serialized byte length of one JSONL reading line, used to
/// preallocate the rewrite buffer in [`trim`] without repeated growth.
const ESTIMATED_READING_LINE_BYTES: usize = 256;

const HISTORY_DIR_NAME: &str = "airgradient-cli";
const HISTORY_FILE_NAME: &str = "history.jsonl";

/// One recorded reading: what the device reported, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Seconds since the Unix epoch. Stored as a bare number rather than a
    /// formatted timestamp so a line stays small and unambiguous — no time
    /// zone, no format to parse differently later.
    pub at_unix_secs: u64,
    pub snapshot: SensorSnapshot,
}

impl Reading {
    pub fn new(at: SystemTime, snapshot: SensorSnapshot) -> Self {
        Self {
            // A clock before the epoch is not worth an error path: it can only
            // come from a badly mis-set system clock, and the chart's x axis
            // treats it as "the oldest thing I have".
            at_unix_secs: at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
            snapshot,
        }
    }

    pub fn at(&self) -> SystemTime {
        // A stamp too large for the platform's `SystemTime` reads as "the
        // oldest thing I have", the same rule `new` applies to a pre-epoch
        // clock, so both ends of the range degrade the same way. Adding it
        // unchecked would panic on a line that parsed perfectly well.
        UNIX_EPOCH
            .checked_add(Duration::from_secs(self.at_unix_secs))
            .unwrap_or(UNIX_EPOCH)
    }
}

#[derive(Debug, Error)]
pub enum HistoryError {
    #[error("unable to resolve a history directory because neither XDG_DATA_HOME nor HOME is set")]
    DirectoryUnavailable,
    #[error("failed to create history directory {path}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to read reading history from {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to record a reading to {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to serialize a reading")]
    Serialize(#[source] serde_json::Error),
}

/// Where the history file lives: `$XDG_DATA_HOME/airgradient-cli/history.jsonl`,
/// else `~/.local/share/...`.
///
/// Data, not configuration, so this is deliberately not next to `config.json`
/// and deliberately not in the directory shared with the desktop app: nothing
/// else reads it, and a settings file the user might hand-edit should not have
/// thousands of readings appended to it.
pub fn resolve_history_path(explicit: Option<&Path>) -> Result<PathBuf, HistoryError> {
    let xdg_data_home = env::var_os("XDG_DATA_HOME");
    let home = env::var_os("HOME");
    resolve_history_path_from(explicit, xdg_data_home.as_deref(), home.as_deref())
}

/// Path resolution with the environment passed in, so precedence, empty/relative
/// XDG handling, and fallback rules are testable without mutating process-wide
/// env vars.
fn resolve_history_path_from(
    explicit: Option<&Path>,
    xdg_data_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, HistoryError> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }

    // Per the XDG Base Directory Specification, empty or relative
    // XDG_DATA_HOME values are invalid and must be ignored.
    if let Some(data_home) = xdg_data_home
        .filter(|value| !value.is_empty())
        .map(Path::new)
        .filter(|path| path.is_absolute())
    {
        return Ok(data_home.join(HISTORY_DIR_NAME).join(HISTORY_FILE_NAME));
    }

    if let Some(home) = home.filter(|value| !value.is_empty()) {
        return Ok(Path::new(home)
            .join(".local")
            .join("share")
            .join(HISTORY_DIR_NAME)
            .join(HISTORY_FILE_NAME));
    }

    Err(HistoryError::DirectoryUnavailable)
}

/// Records one reading, creating the file and its directory if needed.
pub fn append(path: &Path, reading: &Reading) -> Result<(), HistoryError> {
    append_with_trim_threshold(path, reading, TRIM_THRESHOLD_BYTES)
}

fn append_with_trim_threshold(
    path: &Path,
    reading: &Reading,
    trim_threshold_bytes: u64,
) -> Result<(), HistoryError> {
    ensure_parent_dir(path)?;

    let mut line = serde_json::to_string(reading).map_err(HistoryError::Serialize)?;
    line.push('\n');

    let size = append_line(path, line.as_bytes()).map_err(|source| HistoryError::Write {
        path: path.to_path_buf(),
        source,
    })?;

    if size > trim_threshold_bytes {
        trim(path)?;
    }

    Ok(())
}

/// Every recorded reading, oldest first.
///
/// Lines that do not parse — including lines with invalid UTF-8 from a
/// crash-truncated write — are skipped rather than failing the load: losing
/// the chart or blocking [`trim`] over one corrupt line would be a poor trade.
/// A missing file is an empty history, not an error — that is simply the first
/// run. Genuine I/O errors (such as `PermissionDenied` or reading a directory)
/// are propagated.
pub fn load(path: &Path) -> Result<Vec<Reading>, HistoryError> {
    let mut readings = Vec::new();
    visit_readings(path, |reading| readings.push(reading))?;
    Ok(readings)
}

/// The most recent `limit` readings, oldest first.
///
/// Streams the file while keeping at most `limit` readings in memory.
pub fn load_recent(path: &Path, limit: usize) -> Result<Vec<Reading>, HistoryError> {
    if limit == 0 {
        return Ok(Vec::new());
    }

    let mut recent = VecDeque::with_capacity(limit.min(MAX_STORED_READINGS));
    visit_readings(path, |reading| {
        if recent.len() == limit {
            recent.pop_front();
        }
        recent.push_back(reading);
    })?;

    Ok(Vec::from(recent))
}

/// The most recent reading that contains at least one valid sensor value.
///
/// Streams the file in O(1) memory, skipping readings whose sanitized snapshot
/// has no populated sensor fields so pre-existing empty lines cannot shadow the
/// last known good reading for trends or Waybar stale fallback.
pub fn load_latest_non_empty(path: &Path) -> Result<Option<Reading>, HistoryError> {
    let mut latest = None;
    visit_readings(path, |reading| {
        if reading.snapshot.has_any_reading() {
            latest = Some(reading);
        }
    })?;
    Ok(latest)
}

fn visit_readings(path: &Path, mut on_reading: impl FnMut(Reading)) -> Result<(), HistoryError> {
    let Some(file) = open_history_file(path)? else {
        return Ok(());
    };

    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        match read_bounded_line(&mut reader, &mut line).map_err(|source| HistoryError::Read {
            path: path.to_path_buf(),
            source,
        })? {
            LineRead::Eof => break,
            LineRead::TooLong => continue,
            LineRead::Line => {
                if let Ok(reading) = serde_json::from_slice::<Reading>(&line) {
                    on_reading(reading);
                }
            }
        }
    }

    Ok(())
}

/// Rewrites the file with only the most recent [`MAX_STORED_READINGS`].
fn trim(path: &Path) -> Result<(), HistoryError> {
    let readings = load_recent(path, MAX_STORED_READINGS)?;

    let mut contents =
        Vec::with_capacity(readings.len().saturating_mul(ESTIMATED_READING_LINE_BYTES));
    for reading in &readings {
        serde_json::to_writer(&mut contents, reading).map_err(HistoryError::Serialize)?;
        contents.push(b'\n');
    }

    atomic_file::write_atomically(path, &contents).map_err(|source| HistoryError::Write {
        path: path.to_path_buf(),
        source,
    })
}
