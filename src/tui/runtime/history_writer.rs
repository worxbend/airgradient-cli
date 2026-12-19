//! Off-loop, bounded single-writer persistence for TUI reading history.
//!
//! Appending to `history.jsonl` can trigger a rewrite and `fsync` when the
//! file crosses the trim threshold. Running that on the Tokio event-loop
//! thread would stall input and rendering, so the runtime hands snapshots to
//! a bounded channel drained by one dedicated `spawn_blocking` task.

use std::{path::PathBuf, time::Duration};

use tokio::{
    sync::mpsc::{self, error::TrySendError},
    task::JoinHandle,
};

use crate::history::{self, Reading};

/// Maximum readings buffered ahead of the background writer before new
/// snapshots are dropped rather than stalling the interactive UI.
pub(super) const HISTORY_QUEUE_CAPACITY: usize = 64;

/// Upper bound on waiting for buffered readings to flush when the TUI exits.
const SHUTDOWN_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct HistoryWriter {
    // Field order is load-bearing: Rust drops struct fields in declaration
    // order, so `sender` drops before `worker`. That closes the channel and
    // lets the blocking worker drain queued readings and exit cleanly even if
    // a caller drops `HistoryWriter` without awaiting `shutdown`.
    sender: mpsc::Sender<Reading>,
    worker: JoinHandle<()>,
}

impl HistoryWriter {
    pub(super) fn spawn(path: PathBuf) -> Self {
        let (sender, mut receiver) = mpsc::channel::<Reading>(HISTORY_QUEUE_CAPACITY);
        let worker = tokio::task::spawn_blocking(move || {
            while let Some(reading) = receiver.blocking_recv() {
                if let Err(error) = history::append(&path, &reading) {
                    tracing::warn!(
                        path = %path.display(),
                        error = %error,
                        "failed to persist reading history entry"
                    );
                }
            }
        });

        Self { sender, worker }
    }

    /// Enqueues one reading for background persistence without blocking.
    ///
    /// If the bounded queue is full or the worker has exited, the reading is
    /// dropped with a warning rather than stalling the event loop.
    pub(super) fn record(&self, reading: Reading) {
        match self.sender.try_send(reading) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::warn!("history persistence queue is full; dropping reading");
            }
            Err(TrySendError::Closed(_)) => {
                tracing::warn!("history persistence worker stopped; dropping reading");
            }
        }
    }

    /// Closes the queue and waits briefly for buffered readings to flush.
    pub(super) async fn shutdown(self) {
        self.shutdown_with_timeout(SHUTDOWN_FLUSH_TIMEOUT).await;
    }

    pub(super) async fn shutdown_with_timeout(self, timeout: Duration) {
        // Dropping the sender closes the channel so the blocking worker drains
        // already-queued entries and exits its receive loop.
        let Self { sender, worker } = self;
        drop(sender);

        match tokio::time::timeout(timeout, worker).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "history persistence worker task failed");
            }
            Err(_) => {
                tracing::warn!(
                    timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                    "timed out waiting for history persistence worker to flush"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use crate::sensors::SensorSnapshot;

    use super::*;

    fn reading(seconds: u64, aqi: f64) -> Reading {
        Reading::new(
            UNIX_EPOCH + Duration::from_secs(seconds),
            SensorSnapshot {
                aqi: Some(aqi),
                ..SensorSnapshot::default()
            },
        )
    }

    #[tokio::test(flavor = "current_thread")]
    async fn persists_readings_in_order_and_flushes_on_shutdown() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("history.jsonl");

        let writer = HistoryWriter::spawn(path.clone());
        writer.record(reading(100, 12.0));
        writer.record(reading(200, 34.0));
        writer.shutdown().await;

        let stored = history::load(&path).expect("history should load cleanly");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].snapshot.aqi, Some(12.0));
        assert_eq!(stored[1].snapshot.aqi, Some(34.0));
    }

    #[tokio::test]
    async fn drops_overflow_without_blocking_when_queue_is_full() {
        let (sender, _receiver) = mpsc::channel::<Reading>(1);
        let writer = HistoryWriter {
            sender,
            worker: tokio::spawn(async {}),
        };

        writer.record(reading(100, 10.0));
        // Second send hits capacity 1 and must return immediately without blocking.
        writer.record(reading(200, 20.0));
    }

    #[tokio::test]
    async fn dropping_writer_without_shutdown_closes_channel_for_worker() {
        let (sender, mut receiver) = mpsc::channel::<Reading>(2);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<usize>();
        let worker = tokio::task::spawn_blocking(move || {
            let mut count = 0;
            while receiver.blocking_recv().is_some() {
                count += 1;
            }
            let _ = done_tx.send(count);
        });
        let writer = HistoryWriter { sender, worker };
        writer.record(reading(100, 15.0));

        drop(writer);

        let drained = tokio::time::timeout(Duration::from_secs(1), done_rx)
            .await
            .expect("dropping HistoryWriter must close channel so worker exits")
            .expect("worker should report drained count");
        assert_eq!(drained, 1);
    }

    #[tokio::test]
    async fn shutdown_with_timeout_returns_when_worker_is_stalled() {
        let (sender, mut receiver) = mpsc::channel::<Reading>(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let worker = tokio::task::spawn_blocking(move || {
            let _ = receiver.blocking_recv();
            let _ = release_rx.recv();
        });
        let writer = HistoryWriter { sender, worker };
        writer.record(reading(100, 10.0));

        writer
            .shutdown_with_timeout(Duration::from_millis(25))
            .await;
        let _ = release_tx.send(());
    }
}
