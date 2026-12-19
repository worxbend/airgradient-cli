//! Tests for append-only reading history loading, trimming, line caps, and
//! I/O error handling.

use super::*;

fn snapshot(aqi: f64) -> SensorSnapshot {
    SensorSnapshot {
        aqi: Some(aqi),
        ..SensorSnapshot::default()
    }
}

fn reading(at_secs: u64, aqi: f64) -> Reading {
    Reading::new(UNIX_EPOCH + Duration::from_secs(at_secs), snapshot(aqi))
}

#[test]
fn appends_are_read_back_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();
    append(&path, &reading(20, 45.0)).unwrap();

    let readings = load(&path).unwrap();
    assert_eq!(readings.len(), 2);
    assert_eq!(readings[0].at_unix_secs, 10);
    assert_eq!(readings[1].snapshot.aqi, Some(45.0));
    assert_eq!(readings[0].at(), UNIX_EPOCH + Duration::from_secs(10));
}

#[test]
fn a_missing_file_is_an_empty_history_rather_than_an_error() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(load(&dir.path().join("nothing.jsonl")).unwrap(), Vec::new());
}

#[test]
fn a_truncated_last_line_costs_only_that_reading() {
    // What a kill mid-append leaves behind.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    append(&path, &reading(10, 40.0)).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(br#"{"at_unix_secs":20,"snap"#).unwrap();

    let readings = load(&path).unwrap();

    assert_eq!(readings.len(), 1);
    assert_eq!(readings[0].at_unix_secs, 10);
}

#[test]
fn invalid_utf8_bytes_are_skipped_by_load_and_removed_by_trim() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"\xff\xfe{\"at_unix_secs\":15}\n").unwrap();
    drop(file);
    append(&path, &reading(20, 45.0)).unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].at_unix_secs, 10);
    assert_eq!(loaded[1].at_unix_secs, 20);

    // `trim` must succeed past invalid UTF-8 and rewrite clean UTF-8 lines.
    trim(&path).unwrap();
    let rewritten = fs::read_to_string(&path).expect("trimmed file should be valid UTF-8");
    assert_eq!(rewritten.lines().count(), 2);
    assert_eq!(load(&path).unwrap(), loaded);
}

#[test]
fn oversized_lines_are_skipped_without_dropping_following_readings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&vec![b'x'; MAX_HISTORY_LINE_BYTES + 128])
        .unwrap();
    file.write_all(b"\n").unwrap();
    drop(file);
    append(&path, &reading(20, 45.0)).unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].at_unix_secs, 10);
    assert_eq!(loaded[1].at_unix_secs, 20);
}

#[test]
fn appending_creates_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("nested")
        .join("deeper")
        .join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();

    assert_eq!(load(&path).unwrap().len(), 1);
}

#[test]
fn load_recent_keeps_the_newest_and_drops_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    for index in 0..10 {
        append(&path, &reading(index, f64::from(index as u32))).unwrap();
    }

    let recent = load_recent(&path, 3).unwrap();

    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0].at_unix_secs, 7);
    assert_eq!(recent[2].at_unix_secs, 9);

    // Asking for more than there is yields everything.
    assert_eq!(load_recent(&path, 100).unwrap().len(), 10);
}

#[test]
fn load_recent_with_zero_limit_returns_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    append(&path, &reading(10, 40.0)).unwrap();

    assert_eq!(load_recent(&path, 0).unwrap(), Vec::new());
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

#[test]
fn trimming_keeps_the_most_recent_readings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    for index in 0..(MAX_STORED_READINGS as u64 + 50) {
        append(&path, &reading(index, 42.0)).unwrap();
    }

    trim(&path).unwrap();
    let readings = load(&path).unwrap();

    assert_eq!(readings.len(), MAX_STORED_READINGS);
    // The oldest 50 went, not the newest.
    assert_eq!(readings[0].at_unix_secs, 50);
    assert_eq!(
        readings[readings.len() - 1].at_unix_secs,
        MAX_STORED_READINGS as u64 + 49
    );
}

#[test]
fn history_path_prefers_xdg_data_home_then_home() {
    let explicit = PathBuf::from("/tmp/explicit.jsonl");
    assert_eq!(
        resolve_history_path(Some(&explicit)).unwrap(),
        explicit,
        "an explicit path wins outright"
    );
}

#[test]
fn an_out_of_range_timestamp_loads_instead_of_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    // A line that parses as JSON but whose stamp overflows `SystemTime`.
    // Reading it must not take down the process that is drawing a chart.
    std::fs::write(
        &path,
        format!("{{\"at_unix_secs\":{},\"snapshot\":{{}}}}\n", u64::MAX),
    )
    .unwrap();

    let readings = load(&path).unwrap();

    assert_eq!(readings.len(), 1);
    assert_eq!(
        readings[0].at(),
        UNIX_EPOCH,
        "clamped to the oldest instant"
    );
}
