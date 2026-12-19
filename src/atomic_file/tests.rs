//! Tests for [`crate::atomic_file`]: atomic replacement, temp-file cleanup,
//! concurrent same-process writes, symlink safety, permission preservation,
//! retry bounds, and parent-directory durability syncing.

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

#[cfg(unix)]
#[test]
fn bare_relative_filename_resolves_parent_dir_to_dot_and_syncs() {
    let bare = Path::new("config.json");
    assert_eq!(parent_dir_for_sync(bare), Path::new("."));
    assert_eq!(
        parent_dir_for_sync(Path::new("dir/config.json")),
        Path::new("dir")
    );
    assert_eq!(
        parent_dir_for_sync(Path::new("/config.json")),
        Path::new("/")
    );

    sync_parent_dir(bare).expect("syncing current directory for a bare filename should succeed");
    let sibling = deterministic_temp_path(bare, 7);
    assert_eq!(sibling.parent(), Some(Path::new("")));
}

#[test]
fn temp_file_guard_unlinks_uncommitted_file_and_commits_disarmed() {
    let dir = tempfile::tempdir().unwrap();

    let uncommitted = dir.path().join("uncommitted.tmp");
    fs::write(&uncommitted, b"scratch").unwrap();
    {
        let _guard = TempFileGuard::new(uncommitted.clone());
    }
    assert!(!uncommitted.exists());

    let staged = dir.path().join("staged.tmp");
    let target = dir.path().join("final.json");
    fs::write(&staged, b"committed").unwrap();
    TempFileGuard::new(staged.clone()).commit(&target).unwrap();
    assert!(!staged.exists());
    assert_eq!(fs::read_to_string(&target).unwrap(), "committed");
}
