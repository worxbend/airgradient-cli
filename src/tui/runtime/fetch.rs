//! Background measurement fetching and the policy that schedules it.
//!
//! [`FetchScheduler`] holds the policy (at most one request in flight, with a
//! single coalesced follow-up and generation correlation so stale completions
//! are discarded) and [`MeasureFetchWorker`] is the transport seam the event
//! loop is tested against.

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime},
};

use serde_json::Value;
use tokio::task::JoinHandle;

use crate::{
    device::DeviceClient,
    device_url::DeviceUrl,
    history::Reading,
    sensors,
    terminal_text::{format_error_chain, sanitize_terminal_text},
    tui::app::TuiApp,
};

use super::{
    RuntimeError, history_writer::HistoryWriter, terminal_teardown::suppress_terminal_panic_restore,
};

/// Monotonic correlation token stamped on every started fetch so completions
/// from a cancelled or superseded request can never land under a newer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FetchGeneration(u64);

impl FetchGeneration {
    pub(super) const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    #[cfg(test)]
    pub(super) const fn from_raw(value: u64) -> Self {
        Self(value)
    }
}

#[derive(Debug, Clone)]
struct InFlightFetch {
    generation: FetchGeneration,
    base_url: DeviceUrl,
    follow_up_requested: bool,
}

/// Tracks the one in-flight fetch and whether another was asked for while it
/// was running.
///
/// Only one request is ever in flight: a device on a slow LAN can take longer
/// to answer than the refresh interval, and overlapping requests would let an
/// older response land after a newer one and show a stale reading. Each started
/// fetch is stamped with a monotonic generation and target URL so a completion
/// from a cancelled or superseded device can never land under a newer target.
///
/// Storing `follow_up_requested` inside `InFlightFetch` makes a pending
/// follow-up without an active fetch unrepresentable by construction.
#[derive(Debug, Default)]
pub(super) struct FetchScheduler {
    in_flight: Option<InFlightFetch>,
    last_generation: FetchGeneration,
}

/// Result of draining ready background fetch completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ApplyOutcome {
    /// Whether at least one matching completion updated `app` (requiring a redraw).
    pub(super) applied: bool,
    /// Whether a coalesced follow-up fetch was kicked off, so the caller can
    /// restart its periodic refresh schedule from now.
    pub(super) started_follow_up: bool,
}

impl FetchScheduler {
    /// Starts a fetch, or — if one is already running — records that exactly
    /// one more should follow. Repeated requests while busy collapse into that
    /// single follow-up rather than queueing up.
    pub(super) fn request_refresh<F>(&mut self, app: &mut TuiApp, fetcher: &mut F)
    where
        F: MeasureFetchWorker,
    {
        let Some(configured_url) = app.configured_url.as_ref() else {
            return;
        };

        if let Some(active) = self.in_flight.as_mut() {
            active.follow_up_requested = true;
            return;
        }

        let generation = self.last_generation.next();
        self.last_generation = generation;
        fetcher.start_fetch(generation, configured_url.clone());
        self.in_flight = Some(InFlightFetch {
            generation,
            base_url: configured_url.clone(),
            follow_up_requested: false,
        });
        app.begin_fetch();
    }

    /// Drains any finished fetch into the app model, returning whether
    /// anything was applied and whether a coalesced follow-up fetch started.
    ///
    /// Completions with no matching in-flight generation — or whose target URL
    /// no longer matches `app.configured_url` — are discarded so a slow answer
    /// from a cancelled or previous device cannot resurrect dismissed state or
    /// pollute the reading history.
    pub(super) async fn apply_ready_results<F>(
        &mut self,
        app: &mut TuiApp,
        fetcher: &mut F,
        history_writer: Option<&HistoryWriter>,
    ) -> Result<ApplyOutcome, RuntimeError>
    where
        F: MeasureFetchWorker,
    {
        if self.in_flight.is_none() {
            while fetcher.recv_ready_fetch().await?.is_some() {}
            return Ok(ApplyOutcome::default());
        }

        let mut outcome = ApplyOutcome::default();

        loop {
            let completion = match fetcher.recv_ready_fetch().await {
                Ok(Some(completion)) => completion,
                Ok(None) => break,
                Err(error) => {
                    // The worker has already observed/terminated the handle, so
                    // drop local tracking before propagating the error.
                    self.in_flight = None;
                    app.is_fetching = false;
                    return Err(error);
                }
            };

            let Some(active) = self
                .in_flight
                .take_if(|active| active.generation == completion.generation)
            else {
                continue;
            };

            if app.configured_url.as_ref() != Some(&active.base_url) {
                app.is_fetching = false;
                continue;
            }

            outcome.applied = true;
            apply_completion(app, completion, history_writer);

            if active.follow_up_requested {
                self.request_refresh(app, fetcher);
                outcome.started_follow_up = true;
            }
        }

        Ok(outcome)
    }

    /// Aborts any in-flight fetch on shutdown or URL change. The scheduler and
    /// the app's fetching flag are cleared even when the abort itself fails, so
    /// a failed cancellation cannot leave the UI reporting a fetch that will
    /// never land.
    pub(super) async fn cancel_pending_fetch<F>(
        &mut self,
        app: &mut TuiApp,
        fetcher: &mut F,
    ) -> Result<(), RuntimeError>
    where
        F: MeasureFetchWorker,
    {
        let cancel_result = if self.in_flight.is_some() {
            fetcher.cancel_fetch().await
        } else {
            Ok(())
        };

        self.in_flight = None;
        app.is_fetching = false;
        cancel_result
    }
}

fn apply_completion(
    app: &mut TuiApp,
    completion: FetchCompletion,
    history_writer: Option<&HistoryWriter>,
) {
    match completion.result {
        Ok(payload) => {
            let snapshot = sensors::parse_snapshot(&payload);
            if snapshot.has_any_reading()
                && let Some(writer) = history_writer
            {
                writer.record(Reading::new(completion.completed_at, snapshot.clone()));
            }
            app.finish_fetch_success(snapshot, completion.duration, completion.completed_at);
        }
        Err(error) => {
            app.finish_fetch_failure(sanitize_terminal_text(&error), completion.duration);
        }
    }
}

#[derive(Debug)]
pub(super) struct FetchCompletion {
    pub(super) generation: FetchGeneration,
    pub(super) result: Result<Value, String>,
    pub(super) duration: Duration,
    pub(super) completed_at: SystemTime,
}

/// The seam between the event loop and the network.
///
/// `recv_ready_fetch` is non-blocking by contract — it returns `None` rather
/// than awaiting a result, because the loop also has to keep polling the
/// terminal for input while a fetch is outstanding.
pub(super) trait MeasureFetchWorker {
    fn start_fetch(&mut self, generation: FetchGeneration, base_url: DeviceUrl);
    async fn recv_ready_fetch(&mut self) -> Result<Option<FetchCompletion>, RuntimeError>;
    async fn cancel_fetch(&mut self) -> Result<(), RuntimeError>;
}

pub(super) struct BackgroundMeasureFetcher {
    client: DeviceClient,
    active_handle: Option<JoinHandle<FetchCompletion>>,
}

impl BackgroundMeasureFetcher {
    pub(super) fn new(client: DeviceClient) -> Self {
        Self {
            client,
            active_handle: None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_active_handle_for_test(
        client: DeviceClient,
        handle: JoinHandle<FetchCompletion>,
    ) -> Self {
        Self {
            client,
            active_handle: Some(handle),
        }
    }
}

impl Drop for BackgroundMeasureFetcher {
    fn drop(&mut self) {
        if let Some(handle) = self.active_handle.take() {
            handle.abort();
        }
    }
}

/// Wraps a spawned background fetch future so panic-hook terminal restoration
/// is suppressed only while polling the caught fetch task — never across the
/// event-loop thread's own code on a `current_thread` runtime.
pub(super) struct SuppressPanicRestoreFuture<F>(Pin<Box<F>>);

impl<F> SuppressPanicRestoreFuture<F> {
    pub(super) fn new(future: F) -> Self {
        Self(Box::pin(future))
    }
}

impl<F: Future> Future for SuppressPanicRestoreFuture<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let _suppress = suppress_terminal_panic_restore();
        self.0.as_mut().poll(cx)
    }
}

impl MeasureFetchWorker for BackgroundMeasureFetcher {
    fn start_fetch(&mut self, generation: FetchGeneration, base_url: DeviceUrl) {
        if let Some(handle) = self.active_handle.take() {
            handle.abort();
        }

        let client = self.client.clone();

        self.active_handle = Some(tokio::spawn(SuppressPanicRestoreFuture::new(async move {
            let started = Instant::now();
            let result = client
                .fetch_current_measures(&base_url)
                .await
                .map_err(|error| format_error_chain(&error));
            FetchCompletion {
                generation,
                result,
                duration: started.elapsed(),
                completed_at: SystemTime::now(),
            }
        })));
    }

    async fn recv_ready_fetch(&mut self) -> Result<Option<FetchCompletion>, RuntimeError> {
        // Readiness is polled rather than awaited so an unfinished fetch never
        // blocks the loop, and the handle is taken in the same step that finds
        // it ready — leaving no window in which it is known-finished but still
        // owned by `self`.
        let Some(handle) = self.active_handle.take_if(|handle| handle.is_finished()) else {
            return Ok(None);
        };

        observe_fetch_handle(handle).await.map(Some)
    }

    async fn cancel_fetch(&mut self) -> Result<(), RuntimeError> {
        if let Some(handle) = self.active_handle.take() {
            handle.abort();
            match handle.await {
                Ok(_) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => return Err(RuntimeError::FetchTask(error.to_string())),
            }
        }

        Ok(())
    }
}

/// Turns a join failure into a runtime error, distinguishing a cancelled task
/// from a panicked one so a panic inside the fetch is not silently reported as
/// an ordinary cancellation.
pub(super) async fn observe_fetch_handle(
    handle: JoinHandle<FetchCompletion>,
) -> Result<FetchCompletion, RuntimeError> {
    handle.await.map_err(|error| {
        RuntimeError::FetchTask(if error.is_cancelled() {
            "fetch task was cancelled".to_owned()
        } else {
            error.to_string()
        })
    })
}
