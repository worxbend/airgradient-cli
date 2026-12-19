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
/// and is then moved into place with `rename`, which is atomic on the same
/// filesystem: a reader sees either the old file or the new one, never a
/// partial one. Any temporary file created by this call is removed if a later
/// step fails.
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

    fs::rename(guard.path(), path)?;
    guard.disarm();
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

/// Removes an exclusively created temporary file unless disarmed after rename.
///
/// Only constructed once `create_new(true)` succeeds, so an error during open
/// (such as a pre-existing file or symlink at a candidate path) can never
/// unlink a path this call did not create.
struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("guard path is present until disarmed")
    }

    fn disarm(mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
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

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn deterministic_temp_path(path: &Path, seq: u64) -> PathBuf {
        temp_path_for(path, path.file_name().unwrap(), seq, 0)
    }

    fn write_atomically_deterministic(
        path: &Path,
        contents: &[u8],
        counter: &AtomicU64,
    ) -> io::Result<()> {
        write_atomically_with(path, contents, counter, |_| 0)
    }

    #[test]
    fn replaces_existing_contents_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("thing.json");
        fs::write(&path, b"old").unwrap();

        write_atomically(&path, b"new").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "thing.json")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_failed_write_leaves_the_original_alone_and_cleans_up_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file should be: `rename` fails, leaving the
        // directory intact and cleaning up the temporary file via `Drop`.
        let path = dir.path().join("occupied");
        fs::create_dir(&path).unwrap();

        assert!(write_atomically(&path, b"new").is_err());
        assert!(path.is_dir());
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "occupied")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn concurrent_same_process_writes_do_not_collide_or_leave_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.json");
        let payloads: Vec<String> = (0..8)
            .map(|worker| format!(r#"{{"worker":{worker},"pad":"{}"}}"#, "x".repeat(256)))
            .collect();

        thread::scope(|scope| {
            for payload in &payloads {
                let target = path.clone();
                scope.spawn(move || {
                    for _ in 0..20 {
                        write_atomically(&target, payload.as_bytes()).unwrap();
                    }
                });
            }
        });

        let final_contents = fs::read_to_string(&path).unwrap();
        assert!(
            payloads.contains(&final_contents),
            "unexpected content: {final_contents}"
        );
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "shared.json")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[cfg(unix)]
    #[test]
    fn skips_preexisting_symlinks_without_following_or_unlinking_them() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let sentinel = dir.path().join("sentinel.txt");
        fs::write(&sentinel, b"untouched").unwrap();

        // Occupy slots 0 (live symlink) and 1 (dangling symlink) to prove
        // `O_EXCL` refuses both and never unlinks paths it did not create.
        let live_link = deterministic_temp_path(&path, 0);
        let dangling_link = deterministic_temp_path(&path, 1);
        symlink(&sentinel, &live_link).unwrap();
        symlink(dir.path().join("missing-target"), &dangling_link).unwrap();

        let counter = AtomicU64::new(0);
        write_atomically_deterministic(&path, b"fresh-config", &counter).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh-config");
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "untouched");
        assert!(
            fs::symlink_metadata(&live_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(
            fs::symlink_metadata(&dangling_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!deterministic_temp_path(&path, 2).exists());
    }

    #[cfg(unix)]
    #[test]
    fn defaults_new_files_to_0600_and_preserves_existing_regular_file_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();

        // New file defaults to 0o600.
        let new_file = dir.path().join("new.json");
        write_atomically(&new_file, b"secret").unwrap();
        assert_eq!(
            fs::metadata(&new_file).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Existing 0o600 file stays 0o600 rather than widening to umask default.
        let restricted = dir.path().join("restricted.json");
        fs::write(&restricted, b"old").unwrap();
        fs::set_permissions(&restricted, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomically(&restricted, b"new").unwrap();
        assert_eq!(
            fs::metadata(&restricted).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // Existing non-default mode (0o640) is preserved across atomic replacement.
        let group_readable = dir.path().join("group.json");
        fs::write(&group_readable, b"old").unwrap();
        fs::set_permissions(&group_readable, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomically(&group_readable, b"new").unwrap();
        assert_eq!(
            fs::metadata(&group_readable).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_destination_symlink_uses_0600_and_leaves_target_untouched() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.json");
        let destination = dir.path().join("config.json");
        fs::write(&target, b"target-data").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&target, &destination).unwrap();

        write_atomically(&destination, b"replacement").unwrap();

        let destination_meta = fs::symlink_metadata(&destination).unwrap();
        assert!(destination_meta.file_type().is_file());
        assert_eq!(destination_meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_to_string(&destination).unwrap(), "replacement");

        let target_meta = fs::symlink_metadata(&target).unwrap();
        assert_eq!(target_meta.permissions().mode() & 0o777, 0o644);
        assert_eq!(fs::read_to_string(&target).unwrap(), "target-data");
    }

    #[test]
    fn exhausting_temp_file_retry_cap_returns_already_exists_and_preserves_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();

        for seq in 0..MAX_CREATE_ATTEMPTS as u64 {
            fs::write(deterministic_temp_path(&path, seq), b"occupied").unwrap();
        }

        let counter = AtomicU64::new(0);
        let error = write_atomically_deterministic(&path, b"new", &counter)
            .expect_err("all candidate temp paths are occupied");

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            error
                .to_string()
                .contains(&format!("{MAX_CREATE_ATTEMPTS} attempts")),
            "{error}"
        );
        assert_eq!(counter.load(Ordering::Relaxed), MAX_CREATE_ATTEMPTS as u64);
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
    }

    #[test]
    fn nonexistent_parent_directory_fails_immediately_with_not_found_after_one_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-dir").join("config.json");
        let counter = AtomicU64::new(0);

        let error = write_atomically_deterministic(&path, b"new", &counter)
            .expect_err("missing parent directory should fail fast");

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn pathless_targets_are_rejected_without_creating_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("nested");
        fs::create_dir(&nested).unwrap();

        let parent_traversal = nested.join("..");
        for target in [
            Path::new(""),
            Path::new("/"),
            Path::new("."),
            Path::new(".."),
            parent_traversal.as_path(),
        ] {
            let counter = AtomicU64::new(0);
            let error = write_atomically_deterministic(target, b"payload", &counter)
                .expect_err("pathless target must be rejected");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{target:?}");
            assert_eq!(counter.load(Ordering::Relaxed), 0, "{target:?}");
        }

        let dir_entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(dir_entries, vec!["nested"]);
        assert!(fs::read_dir(&nested).unwrap().next().is_none());
    }

    #[test]
    fn production_writes_mix_entropy_past_predictable_slots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        for seq in 0..MAX_CREATE_ATTEMPTS as u64 {
            fs::write(deterministic_temp_path(&path, seq), b"occupied").unwrap();
        }

        write_atomically(&path, b"fresh").unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh");
    }
}
