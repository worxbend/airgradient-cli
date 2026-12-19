//! The draw/poll/refresh loop, and the events that drive it.
//!
//! The loop never blocks on either input or the network: it polls the
//! terminal with a short timeout (raced against process termination signals),
//! applies any finished fetch, and redraws only when something actually
//! changed.

use std::time::{Duration, Instant};

use crate::{
    device_url::DeviceUrl,
    refresh_interval::RefreshInterval,
    tui::{
        app::TuiApp,
        runtime::{
            RuntimeError,
            config_io::ConfigIo,
            event::{LoopAction, RuntimeEvent, apply_hit, input_mode, resolve_loop_action},
            fetch::{FetchScheduler, MeasureFetchWorker},
            history_writer::HistoryWriter,
            schedule::{RefreshSchedule, RuntimeClock},
            signals::ShutdownSignal,
            terminal::TerminalRuntime,
            view_events::{EventOutcome, apply_view_event},
        },
    },
};

/// Upper bound on how long the loop waits for input before checking whether a
/// background fetch finished. Also the granularity at which a fetch result can
/// appear on screen.
pub(super) const FETCH_RESULT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Cadence for active UI animations (fetch spinner, alert pulse) while
/// [`TuiApp::is_animating`] holds.
pub(super) const ANIMATION_FRAME_INTERVAL: Duration = Duration::from_millis(100);

/// External seams driven by [`run_loop`] and [`super::run_session`].
///
/// Grouping the three injected adapters keeps session and loop constructors at
/// three parameters instead of threading each trait object separately.
pub(super) struct LoopAdapters<'a, T, F, C> {
    pub(super) terminal: &'a mut T,
    pub(super) fetcher: &'a mut F,
    pub(super) clock: &'a mut C,
}

/// Startup options threaded into [`run_loop`].
pub(super) struct LoopConfig<'a> {
    pub(super) initial_refresh_schedule_interval: Duration,
    pub(super) priming_event: Option<RuntimeEvent>,
    pub(super) history_writer: Option<&'a HistoryWriter>,
    pub(super) config_io: Option<&'a ConfigIo>,
    pub(super) shutdown: &'a mut ShutdownSignal,
}

/// Drives the TUI until the user quits, a termination signal arrives, or a
/// terminal/fetch call fails.
///
/// However the loop ends, any in-flight fetch is cancelled on the way out; if
/// that cancellation also fails, both errors are reported together rather
/// than the later one replacing the one that actually ended the loop.
pub(super) async fn run_loop<T, F, C>(
    app: &mut TuiApp,
    adapters: LoopAdapters<'_, T, F, C>,
    config: LoopConfig<'_>,
) -> Result<(), RuntimeError>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
    C: RuntimeClock,
{
    let mut loop_context = LoopContext::new(app, adapters, config);
    let result = loop_context.drive().await;
    let cancel_result = loop_context.cancel_pending_fetch().await;

    match (result, cancel_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(primary), Ok(())) => Err(primary),
        (Err(primary), Err(secondary)) => {
            Err(RuntimeError::with_secondary_failure(primary, secondary))
        }
        (Ok(()), Err(error)) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepOutcome {
    Continue,
    Exit,
}

enum NextEvent {
    Event(RuntimeEvent),
    Timeout,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigDrainOutcome {
    Idle,
    Applied,
    Shutdown,
}

/// Everything one run of the loop needs to do its job.
///
/// These travel together through every step, so they are one thing rather
/// than repeated arguments on every signature. Bundling them is also what
/// lets the loop's steps be methods, which is why none of them needs
/// `#[allow(clippy::too_many_arguments)]`.
struct LoopContext<'a, T, F, C> {
    terminal: &'a mut T,
    app: &'a mut TuiApp,
    fetcher: &'a mut F,
    clock: &'a mut C,
    shutdown: &'a mut ShutdownSignal,
    priming_event: Option<RuntimeEvent>,
    fetch_scheduler: FetchScheduler,
    schedule: RefreshSchedule,
    /// The interval and URL the scheduler was last told about. Compared
    /// against, rather than assigned from, `app` every iteration, because
    /// the schedule interval is allowed to differ at startup (tests hand
    /// the loop a short schedule interval while the app displays the
    /// configured one).
    scheduled_app_interval: RefreshInterval,
    scheduled_url: Option<DeviceUrl>,
    next_animation_at: Option<Instant>,
    history_writer: Option<&'a HistoryWriter>,
    config_io: Option<&'a ConfigIo>,
}

impl<'a, T, F, C> LoopContext<'a, T, F, C>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
    C: RuntimeClock,
{
    fn new(
        app: &'a mut TuiApp,
        adapters: LoopAdapters<'a, T, F, C>,
        config: LoopConfig<'a>,
    ) -> Self {
        let next_at = adapters.clock.now() + config.initial_refresh_schedule_interval;
        let scheduled_app_interval = app.refresh_interval;
        let scheduled_url = app.configured_url.clone();

        Self {
            terminal: adapters.terminal,
            app,
            fetcher: adapters.fetcher,
            clock: adapters.clock,
            shutdown: config.shutdown,
            priming_event: config.priming_event,
            fetch_scheduler: FetchScheduler::default(),
            schedule: RefreshSchedule {
                interval: config.initial_refresh_schedule_interval,
                next_at,
            },
            scheduled_app_interval,
            scheduled_url,
            next_animation_at: None,
            history_writer: config.history_writer,
            config_io: config.config_io,
        }
    }

    async fn drive(&mut self) -> Result<(), RuntimeError> {
        if self.shutdown.is_triggered().await {
            return Ok(());
        }

        match self.priming_event {
            // A quit key or termination signal during splash exits immediately
            // without launching an initial HTTP fetch or flashing the dashboard.
            Some(RuntimeEvent::Quit) => return Ok(()),
            // A manual refresh during splash is satisfied once by the initial
            // fetch below rather than launching two back-to-back requests.
            Some(RuntimeEvent::Refresh) => self.priming_event = None,
            _ => {}
        }

        self.start_refresh_if_configured().await?;
        self.draw()?;

        while self.step().await? == StepOutcome::Continue {}

        Ok(())
    }

    async fn step(&mut self) -> Result<StepOutcome, RuntimeError> {
        if self.tick_background_state().await? {
            self.draw()?;
        }

        let poll_timeout = self.next_poll_timeout();
        match self.poll_next_event(poll_timeout).await? {
            NextEvent::Shutdown => return Ok(StepOutcome::Exit),
            NextEvent::Event(event) => {
                if self.apply_polled_event(event).await? == StepOutcome::Exit {
                    return Ok(StepOutcome::Exit);
                }
            }
            NextEvent::Timeout => {}
        }

        self.refresh_if_due().await?;
        Ok(StepOutcome::Continue)
    }

    async fn apply_polled_event(
        &mut self,
        event: RuntimeEvent,
    ) -> Result<StepOutcome, RuntimeError> {
        let mut needs_redraw = match self.handle_event(event).await? {
            EventOutcome::Quit => return Ok(StepOutcome::Exit),
            EventOutcome::Redraw => true,
            EventOutcome::Unchanged => false,
        };

        match self.execute_pending_config_ops().await? {
            ConfigDrainOutcome::Shutdown => return Ok(StepOutcome::Exit),
            ConfigDrainOutcome::Applied => needs_redraw = true,
            ConfigDrainOutcome::Idle => {}
        }

        // Reconcile URL/interval changes before drawing so the screen never
        // renders a transient pre-reconciliation frame (such as
        // `configured_url == None` with `is_fetching == true`) or double-draws
        // on URL switches.
        let reconciled = self.reconcile_config_changes().await?;
        if needs_redraw || reconciled {
            self.draw()?;
        }

        Ok(StepOutcome::Continue)
    }

    /// Drains ready fetch completions, expires due alerts, and advances active
    /// animations, returning whether any visible state changed.
    async fn tick_background_state(&mut self) -> Result<bool, RuntimeError> {
        let mut needs_redraw = false;

        let fetch_outcome = self
            .fetch_scheduler
            .apply_ready_results(self.app, self.fetcher, self.history_writer)
            .await?;
        if fetch_outcome.started_follow_up {
            let now = self.clock.now();
            self.schedule.restart_from(now);
        }
        if fetch_outcome.applied {
            needs_redraw = true;
        }

        // An alert is the one thing on screen that goes away on its own, so
        // it needs the loop to notice rather than waiting for the next
        // keypress or fetch to trigger a repaint.
        if self.app.expire_due_alerts(self.clock.system_now()) {
            needs_redraw = true;
        }

        if self.advance_animation_if_due() {
            needs_redraw = true;
        }

        Ok(needs_redraw)
    }

    /// Returns the next event to process, honoring any splash-priming event
    /// first and racing blocking terminal I/O against termination signals.
    async fn poll_next_event(&mut self, poll_timeout: Duration) -> Result<NextEvent, RuntimeError> {
        if self.shutdown.is_triggered().await {
            return Ok(NextEvent::Shutdown);
        }

        if let Some(event) = self.priming_event.take() {
            return Ok(NextEvent::Event(event));
        }

        let ready = tokio::select! {
            biased;
            () = self.shutdown.wait() => return Ok(NextEvent::Shutdown),
            polled = self.terminal.poll_event(poll_timeout) => polled?,
        };
        if !ready {
            return Ok(NextEvent::Timeout);
        }

        let mode = input_mode(self.app);
        tokio::select! {
            biased;
            () = self.shutdown.wait() => Ok(NextEvent::Shutdown),
            event = self.terminal.read_event(mode) => Ok(NextEvent::Event(event?)),
        }
    }

    /// Advances the animation frame on a fixed [`ANIMATION_FRAME_INTERVAL`]
    /// cadence while [`TuiApp::is_animating`] holds, independent of whether
    /// `poll_event` timed out or returned ignored events (such as mouse moves).
    /// When idle, disarms the deadline and performs zero redraws.
    fn advance_animation_if_due(&mut self) -> bool {
        if !self.app.is_animating() {
            self.next_animation_at = None;
            return false;
        }

        let now = self.clock.now();
        match self.next_animation_at {
            None => {
                self.next_animation_at = Some(now + ANIMATION_FRAME_INTERVAL);
                false
            }
            Some(deadline) if now >= deadline => {
                self.app.advance_animation();
                self.next_animation_at = Some(now + ANIMATION_FRAME_INTERVAL);
                true
            }
            Some(_) => false,
        }
    }

    fn next_poll_timeout(&mut self) -> Duration {
        let now = self.clock.now();
        let time_until_refresh = self.schedule.next_at.saturating_duration_since(now);
        let mut timeout = time_until_refresh.min(FETCH_RESULT_POLL_INTERVAL);
        if let Some(deadline) = self.next_animation_at {
            timeout = timeout.min(deadline.saturating_duration_since(now));
        }
        timeout
    }

    /// Adopts refresh-interval and configured-URL mutations made by any event
    /// (`+`/`-`, command palette `:refresh`/`:url`, or Config Editor Save &
    /// Close). Changing or clearing the URL cancels any in-flight request for
    /// the old device immediately, resets the schedule, and starts a fresh
    /// fetch right away when a new URL is present.
    async fn reconcile_config_changes(&mut self) -> Result<bool, RuntimeError> {
        let mut reconciled = false;

        if self.app.refresh_interval != self.scheduled_app_interval {
            self.scheduled_app_interval = self.app.refresh_interval;
            self.schedule.interval = self.scheduled_app_interval.as_duration();
            let now = self.clock.now();
            self.schedule.restart_from(now);
            reconciled = true;
        }

        if self.app.configured_url != self.scheduled_url {
            self.cancel_pending_fetch().await?;
            self.app.clear_live_device_state();
            self.scheduled_url = self.app.configured_url.clone();
            let now = self.clock.now();
            self.schedule.restart_from(now);
            if self.scheduled_url.is_some() {
                self.start_refresh_if_configured().await?;
            }
            reconciled = true;
        }

        Ok(reconciled)
    }

    fn draw(&mut self) -> Result<(), RuntimeError> {
        self.terminal.draw(self.app)
    }

    /// Applies one event, returning whether the loop should quit, redraw, or
    /// leave the screen untouched. Drawing is deferred to `apply_polled_event`
    /// so config reconciliation completes before the frame is painted.
    async fn handle_event(&mut self, event: RuntimeEvent) -> Result<EventOutcome, RuntimeError> {
        let outcome = match resolve_loop_action(event, self.app) {
            LoopAction::Quit => EventOutcome::Quit,
            LoopAction::Redraw => EventOutcome::Redraw,
            LoopAction::Noop => EventOutcome::Unchanged,
            // The timing-sensitive actions restart the refresh countdown from
            // the moment the key was handled, so a manual refresh or interval
            // change does not leave a stale deadline that fires again immediately.
            LoopAction::Refresh => {
                let now = self.clock.now();
                self.start_refresh_if_configured().await?;
                self.schedule.restart_from(now);
                EventOutcome::Redraw
            }
            LoopAction::IncreaseRefreshInterval => {
                self.adjust_refresh_interval(TuiApp::increase_refresh_interval);
                EventOutcome::Redraw
            }
            LoopAction::DecreaseRefreshInterval => {
                self.adjust_refresh_interval(TuiApp::decrease_refresh_interval);
                EventOutcome::Redraw
            }
            LoopAction::MouseClick(column, row) => {
                if let Some(target) = self.terminal.hit_test(column, row)
                    && apply_hit(self.app, target)
                {
                    EventOutcome::Redraw
                } else {
                    EventOutcome::Unchanged
                }
            }
            LoopAction::View(view_event) => apply_view_event(view_event, self.app),
        };

        Ok(outcome)
    }

    fn adjust_refresh_interval(&mut self, adjust: fn(&mut TuiApp)) {
        let now = self.clock.now();
        adjust(self.app);
        // The new interval is adopted by `drive`, which watches
        // `app.refresh_interval` after every event. Restarting here still
        // matters when the interval did not move because it was already at
        // its minimum or maximum.
        self.schedule.restart_from(now);
    }

    /// Fires the periodic refresh once its deadline has passed, and restarts
    /// the countdown. A no-op before the deadline, and skips redrawing when no
    /// device URL is configured so an idle dashboard never repaints spuriously.
    async fn refresh_if_due(&mut self) -> Result<(), RuntimeError> {
        let now = self.clock.now();
        if now < self.schedule.next_at {
            return Ok(());
        }

        self.schedule.restart_from(now);
        if self.app.configured_url.is_none() {
            return Ok(());
        }

        self.start_refresh_if_configured().await?;
        self.draw()
    }

    /// Requests a fetch and drains anything that finished immediately. Without
    /// a configured device URL there is nothing to fetch, and the refresh
    /// deadline is still restarted by the caller so the loop keeps its cadence.
    async fn start_refresh_if_configured(&mut self) -> Result<(), RuntimeError> {
        if self.app.configured_url.is_none() {
            return Ok(());
        }

        self.fetch_scheduler.request_refresh(self.app, self.fetcher);
        let outcome = self
            .fetch_scheduler
            .apply_ready_results(self.app, self.fetcher, self.history_writer)
            .await?;
        if outcome.started_follow_up {
            let now = self.clock.now();
            self.schedule.restart_from(now);
        }
        Ok(())
    }

    /// Runs any deferred config-file reads/writes recorded by the last event
    /// off the Tokio event-loop thread, racing each operation against
    /// termination signals so shutdown never stalls behind slow disk I/O.
    async fn execute_pending_config_ops(&mut self) -> Result<ConfigDrainOutcome, RuntimeError> {
        let Some(config_io) = self.config_io else {
            return Ok(ConfigDrainOutcome::Idle);
        };
        let ops = self.app.take_pending_config_ops();
        if ops.is_empty() {
            return Ok(ConfigDrainOutcome::Idle);
        }

        for op in ops {
            let result = tokio::select! {
                biased;
                () = self.shutdown.wait() => return Ok(ConfigDrainOutcome::Shutdown),
                completed = config_io.execute(op) => completed?,
            };
            self.app.apply_config_op_result(result);
        }

        Ok(ConfigDrainOutcome::Applied)
    }

    async fn cancel_pending_fetch(&mut self) -> Result<(), RuntimeError> {
        self.fetch_scheduler
            .cancel_pending_fetch(self.app, self.fetcher)
            .await
    }
}
