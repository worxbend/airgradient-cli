//! Filesystem safety tests for [`crate::history`]: permissions, symlink
//! refusal (`O_NOFOLLOW`), non-regular file rejection (FIFOs, `/dev/zero`,
//! directories), and unreadable parent propagation.

use std::{fs, io};

use super::super::*;
use super::reading;

#[cfg(unix)]
#[test]
fn append_creates_0600_file_and_preserves_mode_across_trim() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();
    assert_eq!(
        fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    trim(&path).unwrap();
    assert_eq!(
        fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(unix)]
#[test]
fn append_falls_back_to_write_only_open_for_0200_history_file() {
    use std::os::unix::fs::PermissionsExt;

    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("write-only.jsonl");
    append(&path, &reading(10, 40.0)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();

    let append_result = append(&path, &reading(20, 45.0));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    append_result.expect("write-only file should still accept appends");
    let readings = load(&path).unwrap();
    assert_eq!(readings.len(), 2);
    assert_eq!(readings[1].at_unix_secs, 20);
}

#[cfg(unix)]
#[test]
fn append_and_load_refuse_live_and_dangling_symlinks_without_modifying_targets() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.txt");
    fs::write(&target, b"untouched").unwrap();

    let live_link = dir.path().join("live-history.jsonl");
    symlink(&target, &live_link).unwrap();
    assert_invalid_write(&live_link);
    assert_invalid_read(&live_link);
    assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");

    let missing_target = dir.path().join("never-created.txt");
    let dangling_link = dir.path().join("dangling-history.jsonl");
    symlink(&missing_target, &dangling_link).unwrap();
    assert_invalid_write(&dangling_link);
    assert_invalid_read(&dangling_link);
    assert!(!missing_target.exists());
}

#[cfg(unix)]
#[test]
fn append_and_load_refuse_fifos_and_device_nodes_without_hanging() {
    use std::ffi::CString;

    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("history.fifo");
    let c_path = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed: {}", io::Error::last_os_error());

    assert_invalid_write(&fifo);
    assert_invalid_read(&fifo);

    let dev_zero = Path::new("/dev/zero");
    if dev_zero.exists() {
        assert_invalid_write(dev_zero);
        assert_invalid_read(dev_zero);
    }
}

#[test]
fn load_reports_errors_for_directory_and_unreadable_parent() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(load(dir.path()), Err(HistoryError::Read { .. })));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        if unsafe { libc::geteuid() } == 0 {
            return;
        }

        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        let path = locked.join("history.jsonl");
        append(&path, &reading(10, 40.0)).unwrap();

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = load(&path);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();

        assert!(
            matches!(
                result,
                Err(HistoryError::Read { ref source, .. })
                    if source.kind() == io::ErrorKind::PermissionDenied
            ),
            "{result:?}"
        );
    }
}

#[cfg(unix)]
fn assert_invalid_write(path: &Path) {
    let err = append(path, &reading(10, 40.0))
        .expect_err("appending to symlink or non-regular file must be refused");
    assert!(
        matches!(
            err,
            HistoryError::Write { ref source, .. }
                if source.kind() == io::ErrorKind::InvalidInput
        ),
        "path={}: {err:?}",
        path.display()
    );
}

#[cfg(unix)]
fn assert_invalid_read(path: &Path) {
    let results = [
        load(path).map(|_| ()),
        load_recent(path, 5).map(|_| ()),
        load_latest_non_empty(path).map(|_| ()),
    ];
    for result in results {
        let err = result.expect_err("reading symlink or non-regular file must be refused");
        assert!(
            matches!(
                err,
                HistoryError::Read { ref source, .. }
                    if source.kind() == io::ErrorKind::InvalidInput
            ),
            "path={}: {err:?}",
            path.display()
        );
    }
}
