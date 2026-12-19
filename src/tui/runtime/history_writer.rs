//! Off-loop, bounded single-writer persistence for TUI reading history.
//!
//! Appending to `history.jsonl` can trigger a rewrite and `fsync` when the
//! file crosses the trim threshold. Running that on the Tokio event-loop
//! thread would stall input and rendering, and running it on
//! `tokio::task::spawn_blocking` would cause Tokio's `Runtime::drop` to block
//! process exit indefinitely if the filesystem hangs — defeating
//! [`SHUTDOWN_FLUSH_TIMEOUT`]. Instead, one dedicated named OS thread drains
//! a bounded channel and can be detached on shutdown timeout.

use std::{path::PathBuf, thread, time::Duration};

use tokio::sync::{
    mpsc::{self, error::TrySendError},
    oneshot,
};

use crate::history::{self, Reading};

use super::terminal_teardown::suppress_terminal_panic_restore;

/// Maximum readings buffered ahead of the background writer before new
/// snapshots are dropped rather than stalling the interactive UI.
pub(super) const HISTORY_QUEUE_CAPACITY: usize = 64;

/// Upper bound on waiting for buffered readings to flush when the TUI exits.
const SHUTDOWN_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct HistoryWriter {
    // Field order is load-bearing: Rust drops struct fields in declaration
    // order, so `sender` drops before `done_rx` and `thread`. That closes the
    // channel and lets the worker thread drain queued readings and exit
    // cleanly even if a caller drops `HistoryWriter` without awaiting
    // `shutdown`.
    sender: mpsc::Sender<Reading>,
    done_rx: oneshot::Receiver<()>,
    thread: Option<thread::JoinHandle<()>>,
}

impl HistoryWriter {
    pub(super) fn spawn(path: PathBuf) -> Self {
        Self::spawn_worker(HISTORY_QUEUE_CAPACITY, move |mut receiver| {
            while let Some(reading) = receiver.blocking_recv() {
                if let Err(error) = history::append(&path, &reading) {
                    tracing::warn!(
                        path = %path.display(),
                        error = %error,
                        "failed to persist reading history entry"
                    );
                }
            }
        })
    }

    pub(super) fn spawn_worker(
        capacity: usize,
        work: impl FnOnce(mpsc::Receiver<Reading>) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel::<Reading>(capacity);
        let (done_tx, done_rx) = oneshot::channel::<()>();

        let thread = match thread::Builder::new()
            .name("history-writer".into())
            .spawn(move || {
                // Caught worker panics must not fire the process-wide terminal
                // panic hook while the main loop still owns the live TUI.
                let _suppress = suppress_terminal_panic_restore();
                work(receiver);
                let _ = done_tx.send(());
            }) {
            Ok(handle) => Some(handle),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "failed to spawn history persistence worker thread"
                );
                None
            }
        };

        Self {
            sender,
            done_rx,
            thread,
        }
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
        // Dropping the sender closes the channel so the worker thread drains
        // already-queued entries and exits its receive loop.
        let Self {
            sender,
            done_rx,
            thread,
        } = self;
        drop(sender);

        match tokio::time::timeout(timeout, done_rx).await {
            Ok(Ok(())) | Ok(Err(_)) => join_worker(thread),
            Err(_) => {
                // Detach the stalled OS thread rather than joining it so a
                // hung filesystem never blocks process exit or `Runtime::drop`.
                drop(thread);
                tracing::warn!(
                    timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                    "timed out waiting for history persistence worker to flush"
                );
            }
        }
    }
}

fn join_worker(thread: Option<thread::JoinHandle<()>>) {
    if let Some(handle) = thread
        && handle.join().is_err()
    {
        tracing::warn!("history persistence worker thread panicked");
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
        let (_done_tx, done_rx) = oneshot::channel::<()>();
        let writer = HistoryWriter {
            sender,
            done_rx,
            thread: None,
        };

        writer.record(reading(100, 10.0));
        // Second send hits capacity 1 and must return immediately without blocking.
        writer.record(reading(200, 20.0));
    }

    #[tokio::test]
    async fn dropping_writer_without_shutdown_closes_channel_for_worker() {
        let (drained_tx, drained_rx) = oneshot::channel::<usize>();
        let writer = HistoryWriter::spawn_worker(2, move |mut receiver| {
            let mut count = 0;
            while receiver.blocking_recv().is_some() {
                count += 1;
            }
            let _ = drained_tx.send(count);
        });
        writer.record(reading(100, 15.0));

        drop(writer);

        let drained = tokio::time::timeout(Duration::from_secs(1), drained_rx)
            .await
            .expect("dropping HistoryWriter must close channel so worker exits")
            .expect("worker should report drained count");
        assert_eq!(drained, 1);
    }

    #[tokio::test]
    async fn shutdown_with_timeout_returns_when_worker_is_stalled() {
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer = HistoryWriter::spawn_worker(1, move |mut receiver| {
            let _ = receiver.blocking_recv();
            let _ = release_rx.recv();
        });
        writer.record(reading(100, 10.0));

        writer
            .shutdown_with_timeout(Duration::from_millis(25))
            .await;
        let _ = release_tx.send(());
    }

    #[test]
    fn tokio_runtime_drops_promptly_while_history_worker_remains_stalled() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .expect("test tokio runtime should build");

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        runtime.block_on(async {
            let writer = HistoryWriter::spawn_worker(1, move |mut receiver| {
                let _ = receiver.blocking_recv();
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
            });
            writer.record(reading(100, 10.0));
            entered_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("worker thread should receive reading and enter stall");

            writer
                .shutdown_with_timeout(Duration::from_millis(25))
                .await;
        });

        // Drop the Tokio runtime while the OS worker thread is *still* stalled
        // on `release_rx.recv()`. With `spawn_blocking` this would hang forever.
        let (dropped_tx, dropped_rx) = std::sync::mpsc::channel::<()>();
        let drop_thread = thread::spawn(move || {
            drop(runtime);
            let _ = dropped_tx.send(());
        });

        dropped_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("Tokio Runtime::drop must not block on a detached stalled history worker");
        drop_thread.join().expect("drop helper thread should join");

        // Unblock the detached worker thread so it exits cleanly before test end.
        let _ = release_tx.send(());
    }
}
