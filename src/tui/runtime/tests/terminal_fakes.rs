//! Terminal doubles for the runtime event loop.
//!
//! [`HarnessTerminal`] replays a scripted list of events and can be told to
//! fail any single call, which is how the failure-path tests reach the
//! cleanup and cancellation branches without a real terminal.
//! [`BlockingPollTerminal`] parks a real thread inside `poll_event`, proving
//! the loop keeps driving fetches while input blocks. [`PendingInputTerminal`]
//! stays pending inside `poll_event` or `read_event` after firing a
//! [`ShutdownTrigger`], proving termination signals interrupt blocking input
//! and still run full teardown.

use std::{
    cell::Cell,
    collections::VecDeque,
    future, io,
    rc::Rc,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use crate::{
    device_url::DeviceUrl,
    tui::{
        app::TuiApp,
        runtime::{
            RuntimeError,
            event::{InputMode, RuntimeEvent},
            signals::ShutdownTrigger,
            terminal::TerminalRuntime,
        },
        ui::HitTarget,
    },
};

use super::test_clock_start;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeCall {
    Enter,
    Draw,
    Poll,
    Read,
    Cleanup,
}

#[derive(Debug)]
pub(super) struct HarnessTerminal {
    pub(super) events: VecDeque<RuntimeEvent>,
    pub(super) polls: VecDeque<Result<bool, io::Error>>,
    pub(super) clock: Rc<Cell<Instant>>,
    pub(super) poll_timeouts: Vec<Duration>,
    pub(super) poll_advances: VecDeque<Duration>,
    pub(super) read_advances: VecDeque<Duration>,
    pub(super) draw_error: Option<io::Error>,
    pub(super) read_error: Option<io::Error>,
    pub(super) cleanup_error: Option<io::Error>,
    pub(super) calls: Vec<RuntimeCall>,
    pub(super) read_modes: Vec<InputMode>,
    pub(super) drawn_errors: Vec<Option<String>>,
    pub(super) drawn_states: Vec<(Option<DeviceUrl>, bool)>,
    pub(super) cleanup_called: bool,
    /// What `hit_test` should report, standing in for the geometry a real
    /// render would have recorded.
    pub(super) hit: Option<HitTarget>,
}

impl HarnessTerminal {
    pub(super) fn with_events(events: impl IntoIterator<Item = RuntimeEvent>) -> Self {
        Self {
            events: events.into_iter().collect(),
            polls: VecDeque::new(),
            clock: test_clock_start(),
            poll_timeouts: Vec::new(),
            poll_advances: VecDeque::new(),
            read_advances: VecDeque::new(),
            draw_error: None,
            read_error: None,
            cleanup_error: None,
            calls: Vec::new(),
            read_modes: Vec::new(),
            drawn_errors: Vec::new(),
            drawn_states: Vec::new(),
            cleanup_called: false,
            hit: None,
        }
    }

    pub(super) fn with_hit(mut self, target: HitTarget) -> Self {
        self.hit = Some(target);
        self
    }

    pub(super) fn with_quit() -> Self {
        Self::with_events([RuntimeEvent::Quit])
    }

    pub(super) fn fail_draw(mut self, message: &'static str) -> Self {
        self.draw_error = Some(io::Error::other(message));
        self
    }

    pub(super) fn fail_poll(mut self, message: &'static str) -> Self {
        self.polls.push_back(Err(io::Error::other(message)));
        self
    }

    pub(super) fn fail_read(mut self, message: &'static str) -> Self {
        self.read_error = Some(io::Error::other(message));
        self
    }

    pub(super) fn fail_cleanup(mut self, message: &'static str) -> Self {
        self.cleanup_error = Some(io::Error::other(message));
        self
    }

    pub(super) fn with_clock(mut self, clock: Rc<Cell<Instant>>) -> Self {
        self.clock = clock;
        self
    }

    pub(super) fn poll_advance(mut self, duration: Duration) -> Self {
        self.poll_advances.push_back(duration);
        self
    }

    pub(super) fn read_advance(mut self, duration: Duration) -> Self {
        self.read_advances.push_back(duration);
        self
    }

    pub(super) fn advance_clock(&self, duration: Duration) {
        self.clock.set(self.clock.get() + duration);
    }

    pub(super) fn draw_count(&self) -> usize {
        self.calls
            .iter()
            .filter(|call| **call == RuntimeCall::Draw)
            .count()
    }
}

impl TerminalRuntime for HarnessTerminal {
    fn enter(&mut self) -> Result<(), RuntimeError> {
        self.calls.push(RuntimeCall::Enter);
        Ok(())
    }

    fn draw(&mut self, app: &TuiApp) -> Result<(), RuntimeError> {
        self.calls.push(RuntimeCall::Draw);
        self.drawn_errors.push(app.current_error.clone());
        self.drawn_states
            .push((app.configured_url.clone(), app.is_fetching));
        if let Some(error) = self.draw_error.take() {
            return Err(error.into());
        }
        Ok(())
    }

    async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError> {
        self.calls.push(RuntimeCall::Poll);
        self.poll_timeouts.push(timeout);
        if let Some(duration) = self.poll_advances.pop_front() {
            self.advance_clock(duration);
        }
        if let Some(result) = self.polls.pop_front() {
            return result.map_err(RuntimeError::from);
        }
        Ok(!self.events.is_empty())
    }

    async fn read_event(&mut self, mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        self.calls.push(RuntimeCall::Read);
        self.read_modes.push(mode);
        if let Some(duration) = self.read_advances.pop_front() {
            self.advance_clock(duration);
        }
        if let Some(error) = self.read_error.take() {
            return Err(error.into());
        }
        Ok(self.events.pop_front().unwrap_or(RuntimeEvent::Ignored))
    }

    fn hit_test(&self, _column: u16, _row: u16) -> Option<HitTarget> {
        self.hit
    }

    fn cleanup(&mut self) -> Result<(), RuntimeError> {
        self.calls.push(RuntimeCall::Cleanup);
        self.cleanup_called = true;
        match self.cleanup_error.take() {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

#[derive(Debug)]
pub(super) struct BlockingPollTerminal {
    pub(super) signal_rx: Option<Receiver<()>>,
    pub(super) cleanup_called: bool,
}

impl BlockingPollTerminal {
    pub(super) fn new(signal_rx: Receiver<()>) -> Self {
        Self {
            signal_rx: Some(signal_rx),
            cleanup_called: false,
        }
    }
}

impl TerminalRuntime for BlockingPollTerminal {
    fn enter(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn draw(&mut self, _app: &TuiApp) -> Result<(), RuntimeError> {
        Ok(())
    }

    async fn poll_event(&mut self, _timeout: Duration) -> Result<bool, RuntimeError> {
        let Some(signal_rx) = self.signal_rx.take() else {
            return Ok(true);
        };
        tokio::task::spawn_blocking(move || {
            signal_rx
                .recv_timeout(Duration::from_secs(5))
                .map(|()| true)
                .map_err(|error| {
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("timed out waiting for background fetch signal: {error}"),
                    )
                })
        })
        .await
        .map_err(|error| io::Error::other(format!("terminal task failed: {error}")))?
        .map_err(RuntimeError::from)
    }

    async fn read_event(&mut self, _mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        Ok(RuntimeEvent::Quit)
    }

    fn cleanup(&mut self) -> Result<(), RuntimeError> {
        self.cleanup_called = true;
        Ok(())
    }
}

/// Terminal fake whose `poll_event` or `read_event` stays pending until
/// cancelled by `ShutdownSignal`, proving termination signals interrupt
/// blocking terminal I/O and still drive full teardown.
pub(super) struct PendingInputTerminal {
    park_on_read: bool,
    trigger: Option<ShutdownTrigger>,
    pub(super) draws: usize,
    pub(super) cleanup_called: bool,
}

impl PendingInputTerminal {
    pub(super) fn parking_poll(trigger: ShutdownTrigger) -> Self {
        Self {
            park_on_read: false,
            trigger: Some(trigger),
            draws: 0,
            cleanup_called: false,
        }
    }

    pub(super) fn parking_read(trigger: ShutdownTrigger) -> Self {
        Self {
            park_on_read: true,
            trigger: Some(trigger),
            draws: 0,
            cleanup_called: false,
        }
    }
}

impl TerminalRuntime for PendingInputTerminal {
    fn enter(&mut self) -> Result<(), RuntimeError> {
        Ok(())
    }

    fn draw(&mut self, _app: &TuiApp) -> Result<(), RuntimeError> {
        self.draws += 1;
        Ok(())
    }

    async fn poll_event(&mut self, _timeout: Duration) -> Result<bool, RuntimeError> {
        if self.park_on_read {
            return Ok(true);
        }
        if let Some(trigger) = self.trigger.take() {
            trigger.trigger();
        }
        future::pending().await
    }

    async fn read_event(&mut self, _mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        if let Some(trigger) = self.trigger.take() {
            trigger.trigger();
        }
        future::pending().await
    }

    fn cleanup(&mut self) -> Result<(), RuntimeError> {
        self.cleanup_called = true;
        Ok(())
    }
}
