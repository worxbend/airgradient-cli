//! Tests for append-only reading history loading, trimming, line caps, path
//! resolution, and value sanitization.

mod io_safety;

use std::{
    fs,
    io::{self, Write},
};

use super::*;

pub(super) fn snapshot(aqi: f64) -> SensorSnapshot {
    SensorSnapshot {
        aqi: Some(aqi),
        ..SensorSnapshot::default()
    }
}

pub(super) fn reading(at_secs: u64, aqi: f64) -> Reading {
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
fn appending_after_crash_truncated_line_without_newline_preserves_new_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    append(&path, &reading(10, 40.0)).unwrap();

    // Simulate a crash or full disk leaving a partial record without trailing `\n`.
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(br#"{"at_unix_secs":20,"snap"#).unwrap();
    drop(file);

    // Next append must insert a newline separator instead of fusing onto the fragment.
    append(&path, &reading(30, 52.0)).unwrap();

    let readings = load(&path).unwrap();
    assert_eq!(readings.len(), 2, "{readings:?}");
    assert_eq!(readings[0].at_unix_secs, 10);
    assert_eq!(readings[1].at_unix_secs, 30);
    assert_eq!(readings[1].snapshot.aqi, Some(52.0));

    // Also recover when the entire file is a single truncated fragment without `\n`.
    let only_fragment = dir.path().join("only-fragment.jsonl");
    fs::write(&only_fragment, br#"{"at_unix_secs":1,"broken"#).unwrap();
    append(&only_fragment, &reading(99, 12.0)).unwrap();

    let recovered = load(&only_fragment).unwrap();
    assert_eq!(recovered.len(), 1, "{recovered:?}");
    assert_eq!(recovered[0].at_unix_secs, 99);
    assert_eq!(recovered[0].snapshot.aqi, Some(12.0));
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
fn oversized_lines_at_eof_without_newline_are_skipped_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    append(&path, &reading(10, 40.0)).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&vec![b'x'; MAX_HISTORY_LINE_BYTES + 128])
        .unwrap();
    drop(file);

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].at_unix_secs, 10);

    let oversized_eof = vec![b'x'; MAX_HISTORY_LINE_BYTES + 128];
    let mut cursor = io::Cursor::new(oversized_eof);
    let mut buf = Vec::new();
    assert!(matches!(
        read_bounded_line(&mut cursor, &mut buf).unwrap(),
        LineRead::TooLong
    ));
    assert!(matches!(
        read_bounded_line(&mut cursor, &mut buf).unwrap(),
        LineRead::Eof
    ));
}

#[test]
fn bare_relative_path_does_not_fail_parent_directory_creation() {
    ensure_parent_dir(Path::new("history.jsonl")).unwrap();

    // `.` has an empty `parent()` just like a bare relative filename; `append`
    // must skip `create_dir_all` and reach the open step (`Write`) rather than
    // failing with `CreateDir` on `""`.
    let result = append(Path::new("."), &reading(10, 40.0));
    assert!(
        matches!(result, Err(HistoryError::Write { .. })),
        "{result:?}"
    );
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
fn append_auto_trims_only_strictly_above_threshold_without_temp_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");

    // Seed past MAX_STORED_READINGS using a single write after initial append
    // so the file starts with the production creation mode on Unix.
    append(&path, &reading(0, 42.0)).unwrap();
    let mut seeded = String::new();
    for index in 1..(MAX_STORED_READINGS as u64 + 5) {
        seeded.push_str(&serde_json::to_string(&reading(index, 42.0)).unwrap());
        seeded.push('\n');
    }
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(seeded.as_bytes()).unwrap();
    drop(file);

    let at_threshold_reading = reading(MAX_STORED_READINGS as u64 + 5, 43.0);
    let next_line_len = (serde_json::to_string(&at_threshold_reading).unwrap().len() + 1) as u64;
    let exact_threshold = fs::metadata(&path).unwrap().len() + next_line_len;

    // Equal to threshold must NOT trigger a trim.
    append_with_trim_threshold(&path, &at_threshold_reading, exact_threshold).unwrap();
    assert_eq!(load(&path).unwrap().len(), MAX_STORED_READINGS + 6);

    // Strictly above threshold MUST trigger a trim.
    let over_threshold_reading = reading(MAX_STORED_READINGS as u64 + 6, 44.0);
    append_with_trim_threshold(&path, &over_threshold_reading, exact_threshold).unwrap();

    let readings = load(&path).unwrap();
    assert_eq!(readings.len(), MAX_STORED_READINGS);
    assert_eq!(readings[0].at_unix_secs, 7);
    assert_eq!(
        readings[readings.len() - 1].at_unix_secs,
        MAX_STORED_READINGS as u64 + 6
    );

    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != "history.jsonl")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn history_path_prefers_explicit_then_xdg_data_home_then_home() {
    let explicit = PathBuf::from("/tmp/explicit.jsonl");
    assert_eq!(
        resolve_history_path(Some(&explicit)).unwrap(),
        explicit,
        "public wrapper passes explicit path through"
    );
    assert_eq!(
        resolve_history_path_from(
            Some(&explicit),
            Some(OsStr::new("/tmp/xdg")),
            Some(OsStr::new("/tmp/home")),
        )
        .unwrap(),
        explicit
    );
    assert_eq!(
        resolve_history_path_from(Some(&explicit), None, None).unwrap(),
        explicit
    );

    // Explicit relative paths remain supported.
    let explicit_relative = PathBuf::from("./local/history.jsonl");
    assert_eq!(
        resolve_history_path_from(
            Some(&explicit_relative),
            Some(OsStr::new("/tmp/xdg")),
            Some(OsStr::new("/tmp/home")),
        )
        .unwrap(),
        explicit_relative
    );

    assert_eq!(
        resolve_history_path_from(
            None,
            Some(OsStr::new("/tmp/xdg")),
            Some(OsStr::new("/tmp/home")),
        )
        .unwrap(),
        PathBuf::from("/tmp/xdg/airgradient-cli/history.jsonl")
    );

    // Empty and relative XDG_DATA_HOME values are ignored per the XDG spec.
    for ignored in ["", ".", "data", "./xdg", "../xdg"] {
        assert_eq!(
            resolve_history_path_from(
                None,
                Some(OsStr::new(ignored)),
                Some(OsStr::new("/tmp/home")),
            )
            .unwrap(),
            PathBuf::from("/tmp/home/.local/share/airgradient-cli/history.jsonl"),
            "XDG_DATA_HOME={ignored:?} should fall back to HOME"
        );
        assert!(
            matches!(
                resolve_history_path_from(None, Some(OsStr::new(ignored)), None),
                Err(HistoryError::DirectoryUnavailable)
            ),
            "XDG_DATA_HOME={ignored:?} without HOME should fail"
        );
    }

    assert_eq!(
        resolve_history_path_from(None, None, Some(OsStr::new("/tmp/home"))).unwrap(),
        PathBuf::from("/tmp/home/.local/share/airgradient-cli/history.jsonl")
    );

    assert!(matches!(
        resolve_history_path_from(None, None, None),
        Err(HistoryError::DirectoryUnavailable)
    ));
    assert!(matches!(
        resolve_history_path_from(None, Some(OsStr::new("")), Some(OsStr::new(""))),
        Err(HistoryError::DirectoryUnavailable)
    ));
}

#[test]
fn a_pre_epoch_timestamp_clamps_to_unix_epoch() {
    let before_epoch = UNIX_EPOCH
        .checked_sub(Duration::from_secs(60))
        .expect("platform SystemTime represents 1969");
    let recorded = Reading::new(before_epoch, snapshot(35.0));

    assert_eq!(recorded.at_unix_secs, 0);
    assert_eq!(recorded.at(), UNIX_EPOCH);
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

#[test]
fn load_sanitizes_out_of_range_floats_and_negative_zero_from_jsonl() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.jsonl");
    fs::write(
        &path,
        concat!(
            r#"{"at_unix_secs":10,"snapshot":{"aqi":-10.0,"co2":50000.0,"pm25":-0.0,"pm1":-1.0,"pm10":12.5,"temperature_c":-100.0,"humidity":150.0}}"#,
            "\n",
            r#"{"at_unix_secs":20,"snapshot":{"co2":3500.0,"temperature_c":55.0,"humidity":0.0}}"#,
            "\n"
        ),
    )
    .unwrap();

    let loaded = load(&path).unwrap();
    assert_eq!(loaded.len(), 2);

    let first = &loaded[0].snapshot;
    assert_eq!(first.aqi, None);
    assert_eq!(first.co2, None);
    assert_eq!(first.pm25, Some(0.0));
    assert!(first.pm25.unwrap().is_sign_positive());
    assert_eq!(first.pm1, None);
    assert_eq!(first.pm10, Some(12.5));
    assert_eq!(first.temperature_c, None);
    assert_eq!(first.humidity, None);

    let second = &loaded[1].snapshot;
    assert_eq!(second.co2, Some(3500.0));
    assert_eq!(second.temperature_c, Some(55.0));
    assert_eq!(second.humidity, Some(0.0));

    let recent = load_recent(&path, 2).unwrap();
    assert_eq!(recent, loaded);
}

#[test]
fn load_latest_non_empty_skips_trailing_empty_and_all_invalid_readings() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.jsonl");
    assert_eq!(load_latest_non_empty(&missing).unwrap(), None);

    let only_empty = dir.path().join("only-empty.jsonl");
    fs::write(
        &only_empty,
        concat!(
            r#"{"at_unix_secs":10,"snapshot":{}}"#,
            "\n",
            r#"{"at_unix_secs":20,"snapshot":{"aqi":-1.0,"co2":50000.0,"humidity":150.0}}"#,
            "\n",
            "not valid json\n",
        ),
    )
    .unwrap();
    assert_eq!(load_latest_non_empty(&only_empty).unwrap(), None);

    let mixed = dir.path().join("mixed.jsonl");
    append(&mixed, &reading(10, 42.0)).unwrap();
    append(
        &mixed,
        &Reading::new(
            UNIX_EPOCH + Duration::from_secs(20),
            SensorSnapshot::default(),
        ),
    )
    .unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&mixed)
        .unwrap()
        .write_all(
            br#"{"at_unix_secs":30,"snapshot":{"aqi":-1.0,"co2":99999.0,"temperature_c":200.0}}"#,
        )
        .unwrap();

    let latest = load_latest_non_empty(&mixed)
        .unwrap()
        .expect("should recover last non-empty reading");
    assert_eq!(latest.at_unix_secs, 10);
    assert_eq!(latest.snapshot.aqi, Some(42.0));

    append(&mixed, &reading(40, 55.0)).unwrap();
    let newer = load_latest_non_empty(&mixed)
        .unwrap()
        .expect("newer non-empty reading should supersede older one");
    assert_eq!(newer.at_unix_secs, 40);
    assert_eq!(newer.snapshot.aqi, Some(55.0));
}
