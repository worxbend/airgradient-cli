//! Replacing a file's contents in one step.
//!
//! Shared by the two things this tool writes: the config file it shares with
//! the AirGradient desktop app, and the reading history behind the dashboard's
//! chart. Both are read by something else — the desktop app, or the next run of
//! this one — so neither can afford to be caught half-written.

use std::{
    collections::hash_map::RandomState,
    ffi::OsStr,
    fs,
    hash::BuildHasher,
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(test)]
mod tests;

/// Monotonic sequence combined with the process id so concurrent threads in
/// the same process never collide on a sibling temporary path.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Bounded retry cap when candidate temporary paths already exist.
const MAX_CREATE_ATTEMPTS: usize = 64;

/// Default mode for newly created files on Unix so config/history files are
/// never transiently world-readable before or after rename.
#[cfg(unix)]
const NEW_FILE_MODE: u32 = 0o600;

/// Replaces `path` with `contents` in a single step.
///
/// Writing straight to the destination would truncate it first and only then
/// start writing, so a crash, a full disk, or a killed process in between
/// leaves a half-written or empty file. For the config that takes down both
/// this CLI and the desktop app that shares it; for the history it costs every
/// reading ever recorded.
///
/// Instead the new content goes to an exclusively created (`O_EXCL`) sibling
/// temporary file, preserves the existing regular file's Unix permissions (or
/// defaults to `0o600` for new files), is flushed with `sync_all`, is closed,
/// is moved into place with `rename`, and (on Unix) has its parent directory
/// synced so the directory entry survives sudden power loss. Any temporary
/// file created by this call is removed if a later step fails.
///
/// Note this makes each write atomic; it does not serialize two processes
/// writing at once. Guarding a read-modify-write against a concurrent writer is
/// a separate problem — see `config::store::update_config`.
pub(crate) fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomically_with(path, contents, &TEMP_COUNTER, |seq| {
        RandomState::new().hash_one(seq)
    })
}

fn write_atomically_with(
    path: &Path,
    contents: &[u8],
    counter: &AtomicU64,
    next_nonce: impl FnMut(u64) -> u64,
) -> io::Result<()> {
    let Some(file_name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("atomic write target `{}` has no file name", path.display()),
        ));
    };

    let (guard, file) = create_temp_file(path, file_name, counter, next_nonce)?;

    write_and_sync(path, file, contents)?;

    guard.commit(path)?;
    sync_parent_dir(path)?;
    Ok(())
}

/// Flushes the parent directory entry after `rename(2)` so the replacement is
/// durable across sudden power loss on POSIX filesystems.
#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> io::Result<()> {
    let dir = fs::File::open(parent_dir_for_sync(path))?;
    match dir.sync_all() {
        Ok(()) => Ok(()),
        // Some virtual or network filesystems do not support `fsync` on a
        // directory descriptor (`EINVAL` / `EOPNOTSUPP`).
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn parent_dir_for_sync(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(not(unix))]
fn sync_parent_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Writes `contents`, applies target permissions, and flushes to disk before
/// dropping `file` so the handle is closed prior to `rename` or error cleanup.
///
/// Permissions are widened only after the payload is fully written so a
/// partially written temp file stays `0o600` on Unix.
fn write_and_sync(target: &Path, mut file: fs::File, contents: &[u8]) -> io::Result<()> {
    file.write_all(contents)?;
    apply_target_permissions(target, &file)?;
    file.sync_all()
}

fn create_temp_file(
    path: &Path,
    file_name: &OsStr,
    counter: &AtomicU64,
    mut next_nonce: impl FnMut(u64) -> u64,
) -> io::Result<(TempFileGuard, fs::File)> {
    for _ in 0..MAX_CREATE_ATTEMPTS {
        let seq = counter.fetch_add(1, Ordering::Relaxed);
        let nonce = next_nonce(seq);
        let temp_path = temp_path_for(path, file_name, seq, nonce);

        match open_exclusive_temp_file(&temp_path) {
            Ok(file) => return Ok((TempFileGuard::new(temp_path), file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "could not create a unique temporary file for {} after {MAX_CREATE_ATTEMPTS} attempts",
            path.display()
        ),
    ))
}

fn open_exclusive_temp_file(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(NEW_FILE_MODE);
    }
    options.open(path)
}

#[cfg(unix)]
fn apply_target_permissions(target: &Path, file: &fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = match fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    // Only preserve permissions from an existing regular file; a symlink's
    // target must not dictate the replacement file's mode.
    if !metadata.file_type().is_file() {
        return Ok(());
    }

    let mode = metadata.permissions().mode() & 0o777;
    if mode != NEW_FILE_MODE {
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_target_permissions(_target: &Path, _file: &fs::File) -> io::Result<()> {
    Ok(())
}

/// Removes an exclusively created temporary file unless committed via rename.
///
/// Only constructed once `create_new(true)` succeeds, so an error during open
/// (such as a pre-existing file or symlink at a candidate path) can never
/// unlink a path this call did not create.
struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    /// Atomically moves the temporary file into `target` and disarms cleanup
    /// only if the rename succeeds.
    fn commit(mut self, target: &Path) -> io::Result<()> {
        fs::rename(&self.path, target)?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A sibling path for the temporary file, in the same directory so the later
/// `rename` stays on one filesystem. Combines the process id, monotonic
/// sequence number, and per-attempt entropy nonce so neither sibling processes,
/// threads, nor predictable pre-created names collide.
fn temp_path_for(path: &Path, file_name: &OsStr, seq: u64, nonce: u64) -> PathBuf {
    let mut name = file_name.to_os_string();
    name.push(format!(".{}.{seq}.{nonce:016x}.tmp", process::id()));
    path.with_file_name(name)
}
