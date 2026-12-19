//! The crossterm/ratatui terminal adapter and raw-mode session owner.
//!
//! [`TerminalRuntime`] is the seam the event loop is written against;
//! [`CrosstermRuntime`] is the only production implementation, and
//! [`TerminalSession`] owns the raw-mode/alternate-screen/mouse-capture
//! session plus hit-map updates on draw. Key and mouse bindings live in
//! [`super::keymap`], the dedicated OS input-reader thread lives in
//! [`super::terminal_input`], and teardown step ordering, RAII setup rollback,
//! and the panic hook live in [`super::terminal_teardown`].

use std::{
    io::{self, Stdout},
    time::Duration,
};

use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::tui::{
    app::TuiApp,
    ui::{HitMap, HitTarget},
};

use super::{
    RuntimeError,
    event::{InputMode, RuntimeEvent},
    keymap,
    terminal_input::TerminalInput,
    terminal_teardown::{
        SetupGuard, TerminalCleanupStep, TerminalState, active_terminal_state, install_panic_hook,
        rollback_active_terminal_setup, run_cleanup_steps, sync_active_terminal_state,
    },
};

pub(super) trait TerminalRuntime {
    fn enter(&mut self) -> Result<(), RuntimeError>;
    fn draw(&mut self, app: &TuiApp) -> Result<(), RuntimeError>;
    async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError>;
    async fn read_event(&mut self, mode: InputMode) -> Result<RuntimeEvent, RuntimeError>;
    fn cleanup(&mut self) -> Result<(), RuntimeError>;

    /// What was drawn at a terminal cell, for resolving a mouse click.
    ///
    /// Defaults to "nothing": an implementation that never renders — every
    /// test fake — has no geometry to test against, and a click that resolves
    /// to nothing is correctly a no-op.
    fn hit_test(&self, _column: u16, _row: u16) -> Option<HitTarget> {
        None
    }
}

#[derive(Default)]
pub(super) struct CrosstermRuntime {
    session: Option<TerminalSession>,
}

impl TerminalRuntime for CrosstermRuntime {
    fn enter(&mut self) -> Result<(), RuntimeError> {
        if self.session.is_some() {
            return Err(io::Error::other("terminal session already initialized").into());
        }
        self.session = Some(TerminalSession::enter()?);
        Ok(())
    }

    fn draw(&mut self, app: &TuiApp) -> Result<(), RuntimeError> {
        self.session_mut()?.draw(app)
    }

    async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError> {
        self.session_mut()?.poll_event(timeout).await
    }

    async fn read_event(&mut self, mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        self.session_mut()?.read_event(mode).await
    }

    fn cleanup(&mut self) -> Result<(), RuntimeError> {
        match self.session.as_mut() {
            Some(session) => session.restore(),
            None => Ok(()),
        }
    }

    fn hit_test(&self, column: u16, row: u16) -> Option<HitTarget> {
        self.session
            .as_ref()
            .and_then(|session| session.hits.hit(column, row))
    }
}

/// Translates a crossterm event into the loop's input vocabulary.
pub(super) fn map_crossterm_event(event: Event, mode: InputMode) -> RuntimeEvent {
    match event {
        // Enhanced-keyboard terminals (Kitty / CSI-u) and Windows console emit
        // explicit Press, Repeat, and Release events; accept Repeat so held
        // Backspace and navigation keys keep working while still ignoring
        // Release so shortcuts never fire twice.
        Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            keymap::key_event(key, mode)
        }
        Event::Mouse(mouse) => keymap::mouse_event(mouse, mode),
        Event::Resize(_, _) => RuntimeEvent::Resize,
        _ => RuntimeEvent::Ignored,
    }
}

impl CrosstermRuntime {
    fn session_mut(&mut self) -> Result<&mut TerminalSession, RuntimeError> {
        self.session
            .as_mut()
            .ok_or_else(|| io::Error::other("terminal session was not initialized").into())
    }

    #[cfg(test)]
    pub(super) fn with_inactive_session_for_test() -> Self {
        Self {
            session: Some(TerminalSession::inactive_for_test()),
        }
    }

    #[cfg(test)]
    pub(super) fn has_session(&self) -> bool {
        self.session.is_some()
    }
}

/// The terminal for the duration of a dashboard session: raw mode, the
/// alternate screen and mouse capture, plus the obligation to put all three
/// back. [`Self::restore`] is idempotent through [`TerminalState`], so the
/// `Drop` impl can run it again after an explicit teardown or a panic.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    state: TerminalState,
    /// Dedicated input-reader thread stopped *before* `disable_raw_mode()` so
    /// crossterm's reader lock never races with termios restoration.
    input: Option<TerminalInput>,
    /// Click targets from the most recent frame, used to resolve mouse
    /// coordinates back to the row the user clicked.
    hits: HitMap,
}

impl TerminalSession {
    #[cfg(test)]
    fn inactive_for_test() -> Self {
        use ratatui::{TerminalOptions, Viewport, layout::Rect};

        let terminal = Terminal::with_options(
            CrosstermBackend::new(io::stdout()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
            },
        )
        .expect("fixed viewport terminal should not require a TTY");

        Self {
            terminal,
            state: TerminalState::NONE,
            input: None,
            hits: HitMap::default(),
        }
    }

    /// Enters raw mode and the alternate screen, unwinding whatever already
    /// succeeded if a later step fails or panics — otherwise a failed launch
    /// would exit leaving the user's shell in raw mode.
    fn enter() -> Result<Self, RuntimeError> {
        install_panic_hook();
        enable_raw_mode()?;
        let initial_state = TerminalState {
            raw_mode: true,
            cursor_restore_needed: true,
            ..TerminalState::NONE
        };
        sync_active_terminal_state(initial_state);

        let mut guard = SetupGuard::new(initial_state, |state| {
            rollback_active_terminal_setup(state, std::thread::panicking());
        });

        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        guard.state.alternate_screen = true;
        sync_active_terminal_state(guard.state);

        // Mouse capture is best-effort: a terminal that refuses it still gets
        // a fully keyboard-driven TUI, which is worse than nothing only if we
        // aborted the launch over it.
        guard.state.mouse_capture = execute!(stdout, EnableMouseCapture).is_ok();
        sync_active_terminal_state(guard.state);

        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        let input = TerminalInput::spawn()?;
        let state = guard.disarm();

        Ok(Self {
            terminal,
            state,
            input: Some(input),
            hits: HitMap::default(),
        })
    }

    async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError> {
        self.input_mut()?.poll_event(timeout).await
    }

    async fn read_event(&mut self, mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        self.input_mut()?.read_event(mode).await
    }

    fn input_mut(&mut self) -> Result<&mut TerminalInput, RuntimeError> {
        self.input
            .as_mut()
            .ok_or_else(|| io::Error::other("terminal input worker was not initialized").into())
    }

    fn stop_input(&mut self) {
        if let Some(mut input) = self.input.take() {
            input.stop();
        }
    }

    fn draw(&mut self, app: &TuiApp) -> Result<(), RuntimeError> {
        let hits = &mut self.hits;
        self.terminal
            .draw(|frame| crate::tui::ui::draw_with_hits(frame, app, hits))?;
        Ok(())
    }

    /// Runs every applicable cleanup step even if an earlier one failed, and
    /// reports the first error. Stopping at the first failure would strand the
    /// terminal in a worse state than finishing the teardown.
    fn restore(&mut self) -> Result<(), RuntimeError> {
        // Stop the input thread before `disable_raw_mode()` so crossterm's
        // internal event reader never races with termios restoration.
        self.stop_input();
        if self.state == TerminalState::NONE {
            return Ok(());
        }
        let terminal = &mut self.terminal;
        let result = run_cleanup_steps(&mut self.state, |step| match step {
            TerminalCleanupStep::DisableMouseCapture => {
                execute!(terminal.backend_mut(), DisableMouseCapture)
            }
            TerminalCleanupStep::LeaveAlternateScreen => {
                execute!(terminal.backend_mut(), LeaveAlternateScreen)
            }
            TerminalCleanupStep::ShowCursor => terminal.show_cursor(),
            TerminalCleanupStep::DisableRawMode => disable_raw_mode(),
        });
        sync_active_terminal_state(self.state);
        result
    }
}

/// Last line of defense: a panic unwinding past the runtime still restores
/// any terminal step the panic hook did not already undo, because `restore`
/// is idempotent through its own flags.
impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.stop_input();
        if self.state == TerminalState::NONE {
            return;
        }
        if std::thread::panicking() {
            self.state = self.state.intersect(active_terminal_state());
            if self.state == TerminalState::NONE {
                return;
            }
        }
        let _ = self.restore();
    }
}
