//! Dedicated OS thread and cancel-safe channel for crossterm terminal input.
//!
//! Racing `tokio::task::spawn_blocking(crossterm::event::poll/read)` directly
//! against `ShutdownSignal` leaves an orphaned blocking task holding
//! crossterm's `INTERNAL_EVENT_READER` lock while `disable_raw_mode()` runs
//! (and can hang `tokio::runtime::Runtime::drop` if `event::read` is in
//! flight). Running one owned `"terminal-input"` OS thread instead lets
//! `poll_event`/`read_event` stay cancel-safe over a bounded mpsc channel and
//! lets teardown stop and join (or detach on stall) the reader *before*
//! restoring raw mode.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self as std_mpsc, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use crossterm::event::{self, Event};
use tokio::sync::mpsc::{self, error::TryRecvError};

use super::{
    RuntimeError,
    event::{InputMode, RuntimeEvent},
    terminal::map_crossterm_event,
    terminal_teardown::suppress_terminal_panic_restore,
};

/// Short crossterm poll slice so teardown stop signals are observed promptly
/// without spinning the CPU.
const TERMINAL_INPUT_POLL_SLICE: Duration = Duration::from_millis(25);

/// Bounded capacity for unread terminal events ahead of the event loop.
const TERMINAL_INPUT_QUEUE_CAPACITY: usize = 64;

/// Upper bound on waiting for the `"terminal-input"` thread to exit before
/// detaching it so terminal restoration and process exit never hang.
const TERMINAL_INPUT_STOP_TIMEOUT: Duration = Duration::from_millis(250);

struct SignalOnDrop(Option<std_mpsc::Sender<()>>);

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

pub(super) struct TerminalInput {
    stop: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<io::Result<Event>>>,
    pending_event: Option<io::Result<Event>>,
    done_rx: Option<std_mpsc::Receiver<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl TerminalInput {
    pub(super) fn spawn() -> io::Result<Self> {
        Self::spawn_with(
            TERMINAL_INPUT_QUEUE_CAPACITY,
            TERMINAL_INPUT_POLL_SLICE,
            event::poll,
            event::read,
        )
    }

    pub(super) fn spawn_with<P, R>(
        capacity: usize,
        poll_slice: Duration,
        mut poll_fn: P,
        mut read_fn: R,
    ) -> io::Result<Self>
    where
        P: FnMut(Duration) -> io::Result<bool> + Send + 'static,
        R: FnMut() -> io::Result<Event> + Send + 'static,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let (event_tx, event_rx) = mpsc::channel(capacity);
        let (done_tx, done_rx) = std_mpsc::channel();

        let thread = thread::Builder::new()
            .name("terminal-input".into())
            .spawn(move || {
                // Caught worker panics must not fire the process-wide terminal
                // panic hook while the main loop still owns the live TUI.
                let _suppress = suppress_terminal_panic_restore();
                let _done = SignalOnDrop(Some(done_tx));

                while !worker_stop.load(Ordering::Acquire) {
                    match poll_fn(poll_slice) {
                        Ok(true) => {
                            if worker_stop.load(Ordering::Acquire) {
                                break;
                            }
                            if event_tx.blocking_send(read_fn()).is_err() {
                                break;
                            }
                        }
                        Ok(false) => {}
                        Err(error) => {
                            let _ = event_tx.blocking_send(Err(error));
                            break;
                        }
                    }
                }
            })?;

        Ok(Self {
            stop,
            rx: Some(event_rx),
            pending_event: None,
            done_rx: Some(done_rx),
            thread: Some(thread),
        })
    }

    /// Cancel-safe wait for at least one terminal event within `timeout`.
    ///
    /// Buffering the received event in `pending_event` ensures cancelling
    /// `poll_event` or polling again before `read_event` never loses input.
    pub(super) async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError> {
        if self.pending_event.is_some() {
            return Ok(true);
        }

        let rx = self
            .rx
            .as_mut()
            .ok_or_else(|| io::Error::other("terminal input worker stopped"))?;

        match rx.try_recv() {
            Ok(item) => {
                self.pending_event = Some(item);
                return Ok(true);
            }
            Err(TryRecvError::Disconnected) => return Err(input_worker_disconnected()),
            Err(TryRecvError::Empty) if timeout.is_zero() => return Ok(false),
            Err(TryRecvError::Empty) => {}
        }

        match tokio::time::timeout(timeout, rx.recv()).await {
            Ok(Some(item)) => {
                self.pending_event = Some(item);
                Ok(true)
            }
            Ok(None) => Err(input_worker_disconnected()),
            Err(_) => Ok(false),
        }
    }

    pub(super) async fn read_event(
        &mut self,
        mode: InputMode,
    ) -> Result<RuntimeEvent, RuntimeError> {
        if let Some(item) = self.pending_event.take() {
            return map_received_event(item, mode);
        }

        let rx = self
            .rx
            .as_mut()
            .ok_or_else(|| io::Error::other("terminal input worker stopped"))?;

        match rx.recv().await {
            Some(item) => map_received_event(item, mode),
            None => Err(input_worker_disconnected()),
        }
    }

    pub(super) fn stop(&mut self) {
        self.stop_with_timeout(TERMINAL_INPUT_STOP_TIMEOUT);
    }

    pub(super) fn stop_with_timeout(&mut self, timeout: Duration) {
        self.stop.store(true, Ordering::Release);
        // Drop the receiver before waiting so a worker blocked in
        // `blocking_send` on a full channel wakes immediately.
        self.rx = None;
        self.pending_event = None;

        let Some(handle) = self.thread.take() else {
            self.done_rx = None;
            return;
        };

        let exited = match self.done_rx.take() {
            Some(done_rx) => matches!(
                done_rx.recv_timeout(timeout),
                Ok(()) | Err(RecvTimeoutError::Disconnected)
            ),
            None => false,
        };

        if exited {
            if handle.join().is_err() {
                tracing::warn!("terminal input worker thread panicked");
            }
        } else {
            // Detach a stalled input reader rather than blocking teardown or
            // `Runtime::drop` forever.
            drop(handle);
            tracing::warn!(
                timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                "timed out waiting for terminal input worker to stop"
            );
        }
    }
}

impl Drop for TerminalInput {
    fn drop(&mut self) {
        self.stop();
    }
}

fn map_received_event(
    item: io::Result<Event>,
    mode: InputMode,
) -> Result<RuntimeEvent, RuntimeError> {
    Ok(map_crossterm_event(item?, mode))
}

fn input_worker_disconnected() -> RuntimeError {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "terminal input worker exited unexpectedly",
    )
    .into()
}
