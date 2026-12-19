//! Low-level file safety, append framing, and bounded line reading for
//! [`crate::history`].
//!
//! This module owns opening regular history files without following symlinks
//! or blocking on FIFOs/device nodes, separating appends after crash-truncated
//! lines lacking a trailing newline, and reading raw JSONL lines under a
//! strict memory cap. It does *not* own reading schemas, JSON parsing, path
//! resolution, or trim policy.

use std::{
    fs,
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    path::Path,
};

use super::HistoryError;

/// Upper bound on a single JSONL line buffered during load.
///
/// A serialized [`super::Reading`] is a few hundred bytes; capping line reads
/// keeps a corrupted file with missing newlines from allocating unbounded
/// memory.
pub(super) const MAX_HISTORY_LINE_BYTES: usize = 64 * 1024;

/// Mode for newly created history files on Unix, matching `atomic_file`'s
/// default so neither initial appends nor post-trim rewrites create a
/// world-readable file.
#[cfg(unix)]
const HISTORY_FILE_MODE: u32 = 0o600;

pub(super) enum LineRead {
    Eof,
    Line,
    TooLong,
}

struct AppendHandle {
    file: fs::File,
    readable: bool,
}

pub(super) fn ensure_parent_dir(path: &Path) -> Result<(), HistoryError> {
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

pub(super) fn append_line(path: &Path, line: &[u8]) -> io::Result<u64> {
    let mut handle = open_history_for_append(path)?;
    if handle.readable && needs_leading_newline(&mut handle.file)? {
        let mut separated = Vec::with_capacity(1 + line.len());
        separated.push(b'\n');
        separated.extend_from_slice(line);
        handle.file.write_all(&separated)?;
    } else {
        handle.file.write_all(line)?;
    }
    handle.file.metadata().map(|metadata| metadata.len())
}

pub(super) fn open_history_file(path: &Path) -> Result<Option<fs::File>, HistoryError> {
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

/// Reads raw bytes up to the next `\n` (or EOF) without requiring UTF-8,
/// discarding any line that exceeds [`MAX_HISTORY_LINE_BYTES`].
pub(super) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> io::Result<LineRead> {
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

/// Checks whether a non-empty history file lacks a trailing `\n` (for example
/// after a crash-truncated write) so the next appended record does not fuse
/// onto the corrupt fragment.
fn needs_leading_newline(file: &mut fs::File) -> io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }

    file.seek(SeekFrom::End(-1))?;
    let mut last_byte = [0u8; 1];
    match file.read_exact(&mut last_byte) {
        Ok(()) => Ok(last_byte[0] != b'\n'),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn open_history_for_append(path: &Path) -> io::Result<AppendHandle> {
    #[cfg(not(unix))]
    reject_symlink(path)?;

    let mut read_append = base_append_options();
    read_append.read(true);

    let (file, readable) = match read_append.open(path) {
        Ok(file) => (file, true),
        // A write-only file (`0o200`) still permits appending even though its
        // trailing byte cannot be inspected for crash-truncation recovery.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let file = base_append_options()
                .open(path)
                .map_err(|err| map_open_error(err, path))?;
            (file, false)
        }
        Err(error) => return Err(map_open_error(error, path)),
    };

    verify_regular_file(&file, path)?;
    Ok(AppendHandle { file, readable })
}

fn base_append_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    configure_unix_open(&mut options, Some(HISTORY_FILE_MODE));
    options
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

fn finish_line(buf: &[u8], oversized: bool) -> LineRead {
    if oversized {
        LineRead::TooLong
    } else if buf.is_empty() {
        LineRead::Eof
    } else {
        LineRead::Line
    }
}
