//! In-process orchestration tests for CLI reading-history persistence:
//! trend baseline ordering, `AIRGRADIENT_CLI_NO_HISTORY` read-only opt-out,
//! empty-snapshot filtering, and storage-error resilience.

use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;
use tempfile::tempdir;

use crate::{history, sensors::SensorSnapshot};

use super::{
    super::resolve::OneShotFormat,
    harness::{FetchEnvBuilder, fetch_action, ok_snapshot},
};

fn co2_trend_from_json(stdout: &str) -> String {
    let json: Value = serde_json::from_str(stdout).expect("valid JSON");
    json["metrics"]
        .as_array()
        .expect("metrics")
        .iter()
        .find(|metric| metric["key"] == "co2")
        .expect("co2 metric")["trend"]
        .as_str()
        .expect("trend string")
        .to_owned()
}

#[tokio::test]
async fn run_fetch_separates_history_query_from_append_and_honors_read_only_opt_out() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("history.jsonl");
    let t1 = UNIX_EPOCH + Duration::from_secs(1_700_000_100);
    let t2 = UNIX_EPOCH + Duration::from_secs(1_700_000_200);
    let t3 = UNIX_EPOCH + Duration::from_secs(1_700_000_300);

    let first = SensorSnapshot {
        co2: Some(500.0),
        ..SensorSnapshot::default()
    };
    let second = SensorSnapshot {
        co2: Some(650.0),
        ..SensorSnapshot::default()
    };
    let third = SensorSnapshot {
        co2: Some(720.0),
        ..SensorSnapshot::default()
    };

    let run1 = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), Some(path.clone()))
        .with_now(t1)
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(first, 10),
        )
        .await;
    run1.outcome.expect("first fetch should succeed");
    assert_eq!(co2_trend_from_json(&run1.stdout), "unknown");

    let run2 = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), Some(path.clone()))
        .with_now(t2)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: true },
            ),
            ok_snapshot(second, 10),
        )
        .await;
    run2.outcome.expect("second fetch should succeed");
    assert!(
        run2.stdout.contains("up"),
        "expected rising trend:\n{}",
        run2.stdout
    );

    let run3 = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), Some(path.clone()))
        .with_now(t3)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Waybar { template: None },
            ),
            ok_snapshot(third, 10),
        )
        .await;
    run3.outcome.expect("waybar fetch should succeed");

    let stored = history::load(&path).expect("history should load");
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[0].at(), t1);
    assert_eq!(stored[1].at(), t2);
    assert_eq!(stored[2].at(), t3);
    assert_eq!(stored[2].snapshot.co2, Some(720.0));

    // Read-only opt-out (`record = None`) still reads prior trends without
    // appending new entries.
    let fourth = SensorSnapshot {
        co2: Some(810.0),
        ..SensorSnapshot::default()
    };
    let read_only_json = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), None)
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(fourth.clone(), 10),
        )
        .await;
    read_only_json
        .outcome
        .expect("read-only json should succeed");
    assert_eq!(co2_trend_from_json(&read_only_json.stdout), "up");

    let read_only_text = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), None)
        .run_with_fetcher(
            fetch_action(
                Some("http://192.168.1.201"),
                None,
                OneShotFormat::Text { no_color: true },
            ),
            ok_snapshot(fourth.clone(), 10),
        )
        .await;
    read_only_text
        .outcome
        .expect("read-only text should succeed");
    assert!(read_only_text.stdout.contains("up"));

    assert_eq!(
        history::load(&path)
            .expect("history should remain unchanged")
            .len(),
        3
    );

    // Opt-out with a non-existent history file must not create parent dirs.
    let missing_dir = dir.path().join("uncreated-dir");
    let missing_file = missing_dir.join("history.jsonl");
    let missing_run = FetchEnvBuilder::default()
        .with_history(Some(missing_file), None)
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(fourth.clone(), 10),
        )
        .await;
    missing_run.outcome.expect("missing history should succeed");
    assert_eq!(co2_trend_from_json(&missing_run.stdout), "unknown");
    assert!(!missing_dir.exists());

    // Unwritable path (a directory) is tolerated for both read and append.
    let unwritable = FetchEnvBuilder::default()
        .with_history(
            Some(dir.path().to_path_buf()),
            Some(dir.path().to_path_buf()),
        )
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(fourth, 10),
        )
        .await;
    unwritable
        .outcome
        .expect("unwritable history path must never fail a fetch");
    assert_eq!(co2_trend_from_json(&unwritable.stdout), "unknown");
}

#[tokio::test]
async fn run_fetch_skips_empty_snapshots_and_ignores_trailing_empty_history_lines() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("history.jsonl");
    let valid = SensorSnapshot {
        co2: Some(612.0),
        ..SensorSnapshot::default()
    };
    let all_empty = SensorSnapshot::default();
    let all_invalid = SensorSnapshot {
        aqi: Some(-1.0),
        co2: Some(50_000.0),
        ..SensorSnapshot::default()
    };

    let first = FetchEnvBuilder::default()
        .with_history(Some(path.clone()), Some(path.clone()))
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(valid, 10),
        )
        .await;
    first.outcome.expect("valid fetch should succeed");

    for empty in [&all_empty, &all_invalid] {
        let run = FetchEnvBuilder::default()
            .with_history(Some(path.clone()), Some(path.clone()))
            .run_with_fetcher(
                fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
                ok_snapshot(empty.clone(), 10),
            )
            .await;
        run.outcome
            .expect("empty snapshot fetch should still succeed");
    }
    assert_eq!(history::load(&path).expect("history loads").len(), 1);

    // Pre-existing empty line at the tail must not shadow the last good entry.
    history::append(
        &path,
        &history::Reading::new(UNIX_EPOCH + Duration::from_secs(200), all_empty),
    )
    .expect("empty entry appends");

    let higher = SensorSnapshot {
        co2: Some(800.0),
        ..SensorSnapshot::default()
    };
    let next = FetchEnvBuilder::default()
        .with_history(Some(path), None)
        .run_with_fetcher(
            fetch_action(Some("http://192.168.1.201"), None, OneShotFormat::Json),
            ok_snapshot(higher, 10),
        )
        .await;
    next.outcome.expect("subsequent fetch should succeed");
    assert_eq!(co2_trend_from_json(&next.stdout), "up");
}
