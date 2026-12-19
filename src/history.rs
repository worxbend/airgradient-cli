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
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{atomic_file, sensors::SensorSnapshot};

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

/// Upper bound on a single JSONL line buffered during load.
///
/// A serialized [`Reading`] is a few hundred bytes; capping line reads keeps a
/// corrupted file with missing newlines from allocating unbounded memory.
const MAX_HISTORY_LINE_BYTES: usize = 64 * 1024;

const HISTORY_DIR_NAME: &str = "airgradient-cli";
const HISTORY_FILE_NAME: &str = "history.jsonl";

/// Mode for newly created history files on Unix, matching `atomic_file`'s
/// default so neither initial appends nor post-trim rewrites create a
/// world-readable file.
#[cfg(unix)]
const HISTORY_FILE_MODE: u32 = 0o600;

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

fn ensure_parent_dir(path: &Path) -> Result<(), HistoryError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| HistoryError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

fn append_line(path: &Path, line: &[u8]) -> io::Result<u64> {
    let mut file = open_history_for_append(path)?;
    file.write_all(line)?;
    file.metadata().map(|metadata| metadata.len())
}

fn open_history_for_append(path: &Path) -> io::Result<fs::File> {
    #[cfg(not(unix))]
    reject_symlink(path)?;

    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    configure_unix_open(&mut options, Some(HISTORY_FILE_MODE));

    let file = options
        .open(path)
        .map_err(|error| map_open_error(error, path))?;
    verify_regular_file(&file, path)?;
    Ok(file)
}

#[cfg(unix)]
fn configure_unix_open(options: &mut fs::OpenOptions, mode: Option<u32>) {
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(mode) = mode {
        options.mode(mode);
    }
    // `O_NOFOLLOW` closes the lstat-to-open symlink race atomically;
    // `O_NONBLOCK` keeps a FIFO at the history path from blocking `open`
    // before `fstat` rejects non-regular files.
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
}

#[cfg(unix)]
fn map_open_error(error: io::Error, path: &Path) -> io::Error {
    match error.raw_os_error() {
        Some(libc::ELOOP) => io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("history path {} must not be a symlink", path.display()),
        ),
        Some(libc::ENXIO) => io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("history path {} must be a regular file", path.display()),
        ),
        _ => error,
    }
}

#[cfg(not(unix))]
fn map_open_error(error: io::Error, _path: &Path) -> io::Error {
    error
}

/// Verifies on the opened descriptor (`fstat`) that the path is a regular file,
/// rejecting FIFOs, device nodes (such as `/dev/zero`), sockets, and
/// directories before any read or write occurs.
fn verify_regular_file(file: &fs::File, path: &Path) -> io::Result<()> {
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("history path {} must be a regular file", path.display()),
        ));
    }
    Ok(())
}

/// Refuses symlinks at the destination on non-Unix targets lacking `O_NOFOLLOW`.
#[cfg(not(unix))]
fn reject_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("history path {} must not be a symlink", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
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

    Ok(recent.into_iter().collect())
}

fn open_history_file(path: &Path) -> Result<Option<fs::File>, HistoryError> {
    let map_read_error = |source| HistoryError::Read {
        path: path.to_path_buf(),
        source,
    };

    #[cfg(not(unix))]
    reject_symlink(path).map_err(map_read_error)?;

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    configure_unix_open(&mut options, None);

    let file = match options.open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(map_read_error(map_open_error(source, path))),
    };

    verify_regular_file(&file, path).map_err(map_read_error)?;
    Ok(Some(file))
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

enum LineRead {
    Eof,
    Line,
    TooLong,
}

/// Reads raw bytes up to the next `\n` (or EOF) without requiring UTF-8,
/// discarding any line that exceeds [`MAX_HISTORY_LINE_BYTES`].
fn read_bounded_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> io::Result<LineRead> {
    buf.clear();
    let mut oversized = false;

    loop {
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(finish_line(buf, oversized));
        }

        let newline_pos = available.iter().position(|&byte| byte == b'\n');
        let chunk = match newline_pos {
            Some(pos) => &available[..=pos],
            None => available,
        };
        let consume_len = chunk.len();

        if !oversized && buf.len().saturating_add(consume_len) > MAX_HISTORY_LINE_BYTES {
            oversized = true;
            buf.clear();
        } else if !oversized {
            buf.extend_from_slice(chunk);
        }

        reader.consume(consume_len);
        if newline_pos.is_some() {
            return Ok(if oversized {
                LineRead::TooLong
            } else {
                LineRead::Line
            });
        }
    }
}

fn finish_line(buf: &[u8], oversized: bool) -> LineRead {
    if oversized {
        LineRead::TooLong
    } else if buf.is_empty() {
        LineRead::Eof
    } else {
        LineRead::Line
    }
}

/// Rewrites the file with only the most recent [`MAX_STORED_READINGS`].
fn trim(path: &Path) -> Result<(), HistoryError> {
    let readings = load_recent(path, MAX_STORED_READINGS)?;

    let mut contents = String::new();
    for reading in &readings {
        contents.push_str(&serde_json::to_string(reading).map_err(HistoryError::Serialize)?);
        contents.push('\n');
    }

    atomic_file::write_atomically(path, contents.as_bytes()).map_err(|source| HistoryError::Write {
        path: path.to_path_buf(),
        source,
    })
}
