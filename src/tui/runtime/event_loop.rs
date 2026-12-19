//! The draw/poll/refresh loop, and the events that drive it.
//!
//! The loop never blocks on either input or the network: it polls the
//! terminal with a short timeout, applies any finished fetch, and redraws
//! only when something actually changed.

use std::time::{Duration, Instant};

use crate::{
    device_url::DeviceUrl,
    refresh_interval::RefreshInterval,
    tui::{
        app::{LeaderAction, TuiApp},
        runtime::{
            RuntimeError,
            event::{InputMode, RuntimeEvent, apply_hit, input_mode},
            fetch::{FetchScheduler, MeasureFetchWorker},
            history_writer::HistoryWriter,
            schedule::{RefreshSchedule, RuntimeClock},
            terminal::TerminalRuntime,
            view_events::{EventOutcome, apply_view_event},
        },
        theme,
    },
};

/// Upper bound on how long the loop waits for input before checking whether a
/// background fetch finished. Also the granularity at which a fetch result can
/// appear on screen.
pub(super) const FETCH_RESULT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Cadence for active UI animations (fetch spinner, alert pulse) while
/// [`TuiApp::is_animating`] holds.
pub(super) const ANIMATION_FRAME_INTERVAL: Duration = Duration::from_millis(100);

pub(super) const SPLASH_FRAME_INTERVAL: Duration = Duration::from_millis(50);

/// Startup options threaded into [`run_loop`].
pub(super) struct LoopConfig<'a> {
    pub(super) initial_refresh_schedule_interval: Duration,
    pub(super) priming_event: Option<RuntimeEvent>,
    pub(super) history_writer: Option<&'a HistoryWriter>,
}

/// Shows the startup splash for a fixed number of frames using the app's
/// already-resolved theme. Any real user keypress skips it immediately: bound
/// Normal-mode keys (such as `q`/`Esc`/`t`/`c`/`h`) are returned so the caller
/// can feed them into the main loop as a priming event, while unbound keys
/// (`DismissSplash`) skip cleanly with `Ok(None)`.
///
/// Non-input events (`Ignored` such as focus/key-release/mouse events, and
/// `Resize`) do not abort the splash; resizes trigger an immediate redraw.
pub(super) async fn run_splash<T, C>(
    terminal: &mut T,
    app: &mut TuiApp,
    clock: &mut C,
) -> Result<Option<RuntimeEvent>, RuntimeError>
where
    T: TerminalRuntime,
    C: RuntimeClock,
{
    let mut priming_event = None;

    for frame in 0..theme::SPLASH_TOTAL_FRAMES {
        app.splash_frame = Some(frame);
        terminal.draw(app)?;

        match poll_splash_frame(terminal, app, clock).await? {
            SplashPoll::Continue => {}
            SplashPoll::Skip(event) => {
                priming_event = event;
                break;
            }
        }
    }

    app.splash_frame = None;
    Ok(priming_event)
}

enum SplashPoll {
    Continue,
    Skip(Option<RuntimeEvent>),
}

async fn poll_splash_frame<T, C>(
    terminal: &mut T,
    app: &TuiApp,
    clock: &mut C,
) -> Result<SplashPoll, RuntimeError>
where
    T: TerminalRuntime,
    C: RuntimeClock,
{
    let frame_deadline = clock.now() + SPLASH_FRAME_INTERVAL;

    loop {
        let remaining = frame_deadline.saturating_duration_since(clock.now());
        if !terminal.poll_event(remaining).await? {
            return Ok(SplashPoll::Continue);
        }

        match terminal.read_event(InputMode::Splash).await? {
            RuntimeEvent::Ignored => {}
            RuntimeEvent::Resize => terminal.draw(app)?,
            RuntimeEvent::DismissSplash => return Ok(SplashPoll::Skip(None)),
            event => return Ok(SplashPoll::Skip(Some(event))),
        }

        if clock.now() >= frame_deadline {
            return Ok(SplashPoll::Continue);
        }
    }
}

/// Drives the TUI until the user quits or a terminal/fetch call fails.
///
/// However the loop ends, any in-flight fetch is cancelled on the way out; if
/// that cancellation also fails, both errors are reported together rather
/// than the later one replacing the one that actually ended the loop.
pub(super) async fn run_loop<T, F, C>(
    terminal: &mut T,
    app: &mut TuiApp,
    fetcher: &mut F,
    clock: &mut C,
    config: LoopConfig<'_>,
) -> Result<(), RuntimeError>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
    C: RuntimeClock,
{
    let mut loop_context = LoopContext::new(
        terminal,
        app,
        fetcher,
        clock,
        config.initial_refresh_schedule_interval,
        config.history_writer,
    );
    let result = loop_context.drive(config.priming_event).await;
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
    fetch_scheduler: FetchScheduler,
    schedule: RefreshSchedule,
    next_animation_at: Option<Instant>,
    history_writer: Option<&'a HistoryWriter>,
}

impl<'a, T, F, C> LoopContext<'a, T, F, C>
where
    T: TerminalRuntime,
    F: MeasureFetchWorker,
    C: RuntimeClock,
{
    fn new(
        terminal: &'a mut T,
        app: &'a mut TuiApp,
        fetcher: &'a mut F,
        clock: &'a mut C,
        initial_refresh_schedule_interval: Duration,
        history_writer: Option<&'a HistoryWriter>,
    ) -> Self {
        let next_at = clock.now() + initial_refresh_schedule_interval;

        Self {
            terminal,
            app,
            fetcher,
            clock,
            fetch_scheduler: FetchScheduler::default(),
            schedule: RefreshSchedule {
                interval: initial_refresh_schedule_interval,
                next_at,
            },
            next_animation_at: None,
            history_writer,
        }
    }

    async fn drive(&mut self, priming_event: Option<RuntimeEvent>) -> Result<(), RuntimeError> {
        let mut pending_priming = priming_event;

        self.start_refresh_if_configured().await?;
        self.draw()?;

        // The interval and URL the scheduler was last told about. Compared
        // against, rather than assigned from, `app` every iteration, because
        // the schedule interval is allowed to differ at startup (tests hand
        // the loop a short schedule interval while the app displays the
        // configured one).
        let mut scheduled_app_interval = self.app.refresh_interval;
        let mut scheduled_url = self.app.configured_url.clone();

        loop {
            let mut needs_redraw = false;

            if self
                .fetch_scheduler
                .apply_ready_results(self.app, self.fetcher, self.history_writer)
                .await?
            {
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

            if needs_redraw {
                self.draw()?;
            }

            let poll_timeout = self.next_poll_timeout();

            // A splash-priming event (see `run_splash`) is consumed exactly
            // once, ahead of any real polling, so a keypress that skipped
            // the splash still takes effect on this very first iteration.
            let ready_event = if let Some(event) = pending_priming.take() {
                Some(event)
            } else if self.terminal.poll_event(poll_timeout).await? {
                Some(self.terminal.read_event(input_mode(self.app)).await?)
            } else {
                None
            };

            if let Some(event) = ready_event {
                if self.handle_event(event).await? {
                    break;
                }

                self.reconcile_config_changes(&mut scheduled_app_interval, &mut scheduled_url)
                    .await?;
            }

            self.refresh_if_due().await?;
        }

        Ok(())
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
    async fn reconcile_config_changes(
        &mut self,
        scheduled_app_interval: &mut RefreshInterval,
        scheduled_url: &mut Option<DeviceUrl>,
    ) -> Result<(), RuntimeError> {
        if self.app.refresh_interval != *scheduled_app_interval {
            *scheduled_app_interval = self.app.refresh_interval;
            self.schedule.interval = scheduled_app_interval.as_duration();
            let now = self.clock.now();
            self.schedule.restart_from(now);
        }

        if self.app.configured_url != *scheduled_url {
            self.cancel_pending_fetch().await?;
            self.app.clear_live_device_state();
            *scheduled_url = self.app.configured_url.clone();
            let now = self.clock.now();
            self.schedule.restart_from(now);
            if scheduled_url.is_some() {
                self.start_refresh_if_configured().await?;
            }
            self.draw()?;
        }

        Ok(())
    }

    fn draw(&mut self) -> Result<(), RuntimeError> {
        self.terminal.draw(self.app)
    }

    /// Applies one event, returning whether the loop should quit.
    ///
    /// A leader sequence resolves to one of the events below before anything
    /// else happens, so the rest of this function never sees a `LeaderKey` and
    /// the two do not have to call each other.
    async fn handle_event(&mut self, event: RuntimeEvent) -> Result<bool, RuntimeError> {
        let event = match event {
            RuntimeEvent::LeaderKey(key) => match self.app.resolve_leader(key) {
                LeaderAction::Quit => return Ok(true),
                // An unbound key just closes the popup, which already happened
                // when the sequence resolved — so only the repaint is left.
                LeaderAction::Dismiss => {
                    self.app.pending_g = false;
                    self.draw()?;
                    return Ok(false);
                }
                action => leader_event(action),
            },
            other => other,
        };

        // The three timing-sensitive events restart the refresh countdown from
        // the moment the key was handled, so a manual refresh or an interval
        // change does not leave a stale deadline that fires again immediately.
        match event {
            RuntimeEvent::Refresh => {
                self.app.pending_g = false;
                let now = self.clock.now();
                self.start_refresh_if_configured().await?;
                self.schedule.restart_from(now);
                self.draw()?;
            }
            RuntimeEvent::IncreaseRefreshInterval | RuntimeEvent::DecreaseRefreshInterval => {
                self.app.pending_g = false;
                let now = self.clock.now();
                if event == RuntimeEvent::IncreaseRefreshInterval {
                    self.app.increase_refresh_interval();
                } else {
                    self.app.decrease_refresh_interval();
                }
                // The new interval is adopted by `drive`, which watches
                // `app.refresh_interval` after every event. Restarting here
                // still matters for the case where the interval did not move
                // because it was already at its minimum or maximum.
                self.schedule.restart_from(now);
                self.draw()?;
            }
            RuntimeEvent::MouseClick(column, row) => {
                self.app.pending_g = false;
                match self.terminal.hit_test(column, row) {
                    Some(target) if apply_hit(self.app, target) => self.draw()?,
                    // A click on empty space is not an error, just nothing.
                    _ => {}
                }
            }
            RuntimeEvent::LeaderKey(_) => unreachable!("resolved above"),
            view_event => match apply_view_event(view_event, self.app) {
                EventOutcome::Quit => return Ok(true),
                EventOutcome::Redraw => self.draw()?,
                EventOutcome::Unchanged => {}
            },
        }

        Ok(false)
    }

    /// Fires the periodic refresh once its deadline has passed, and restarts
    /// the countdown. A no-op before the deadline, so it is safe to call every
    /// iteration.
    async fn refresh_if_due(&mut self) -> Result<(), RuntimeError> {
        let now = self.clock.now();
        if now < self.schedule.next_at {
            return Ok(());
        }

        self.start_refresh_if_configured().await?;
        self.schedule.restart_from(now);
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
        self.fetch_scheduler
            .apply_ready_results(self.app, self.fetcher, self.history_writer)
            .await?;
        Ok(())
    }

    async fn cancel_pending_fetch(&mut self) -> Result<(), RuntimeError> {
        self.fetch_scheduler
            .cancel_pending_fetch(self.app, self.fetcher)
            .await
    }
}

/// The event a resolved leader sequence stands for.
fn leader_event(action: LeaderAction) -> RuntimeEvent {
    match action {
        LeaderAction::Refresh => RuntimeEvent::Refresh,
        LeaderAction::OpenThemes => RuntimeEvent::ToggleThemeSettings,
        LeaderAction::OpenConfig => RuntimeEvent::ToggleConfigEditor,
        LeaderAction::OpenHistory => RuntimeEvent::ToggleHistory,
        LeaderAction::OpenPalette => RuntimeEvent::OpenPalette,
        LeaderAction::LongerInterval => RuntimeEvent::IncreaseRefreshInterval,
        LeaderAction::ShorterInterval => RuntimeEvent::DecreaseRefreshInterval,
        // Both handled before this is reached — they need the loop, not an
        // event.
        LeaderAction::Quit | LeaderAction::Dismiss => RuntimeEvent::Ignored,
    }
}
