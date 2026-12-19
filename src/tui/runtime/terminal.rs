//! The crossterm/ratatui terminal adapter, plus the key-to-event mapping.
//!
//! [`TerminalRuntime`] is the seam the event loop is written against;
//! [`CrosstermRuntime`] is the only production implementation, and
//! [`TerminalSession`] owns the raw-mode/alternate-screen state that must be
//! undone in the right order no matter how the process leaves the loop.

use std::{
    io::{self, Stdout},
    time::Duration,
};

use crossterm::{
    cursor::Show,
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::tui::app::TuiApp;

use super::{
    RuntimeError,
    event::{InputMode, RuntimeEvent},
    keymap,
};
use crate::tui::ui::{HitMap, HitTarget};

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
        self.session = Some(TerminalSession::enter()?);
        Ok(())
    }

    fn draw(&mut self, app: &TuiApp) -> Result<(), RuntimeError> {
        self.session_mut()?.draw(app)
    }

    async fn poll_event(&mut self, timeout: Duration) -> Result<bool, RuntimeError> {
        blocking_terminal_call(move || event::poll(timeout)).await
    }

    async fn read_event(&mut self, mode: InputMode) -> Result<RuntimeEvent, RuntimeError> {
        Ok(map_crossterm_event(
            blocking_terminal_call(event::read).await?,
            mode,
        ))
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
        // Key *release* events also arrive on some terminals; acting on
        // both would fire every shortcut twice.
        Event::Key(key) if key.kind == KeyEventKind::Press => keymap::key_event(key, mode),
        Event::Mouse(mouse) => keymap::mouse_event(mouse, mode),
        Event::Resize(_, _) => RuntimeEvent::Resize,
        _ => RuntimeEvent::Ignored,
    }
}

/// Runs a blocking crossterm call off the async executor. `event::poll` and
/// `event::read` park the thread, which would stall the fetch tasks sharing a
/// current-thread runtime.
pub(super) async fn blocking_terminal_call<T>(
    call: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, RuntimeError>
where
    T: Send + 'static,
{
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|error| io::Error::other(format!("terminal task failed: {error}")))?
        .map_err(RuntimeError::from)
}

impl CrosstermRuntime {
    fn session_mut(&mut self) -> Result<&mut TerminalSession, RuntimeError> {
        self.session
            .as_mut()
            .ok_or_else(|| io::Error::other("terminal session was not initialized").into())
    }
}

/// Which terminal modifications this process turned on, and therefore owes the
/// user back.
///
/// Each flag is cleared only once its undo actually succeeded, so a partial
/// teardown never claims to have restored more than it did.
///
/// One named struct rather than four `bool` parameters in a row: the teardown
/// steps depend on all four, and transposing two of them at a call site
/// compiles cleanly while producing a restore that leaves the shell in raw
/// mode, leaves the cursor hidden, or writes mouse-capture escapes onto the
/// user's shell after the alternate screen has already been left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct TerminalState {
    pub(super) raw_mode: bool,
    pub(super) alternate_screen: bool,
    pub(super) mouse_capture: bool,
    pub(super) cursor_restore_needed: bool,
}

impl TerminalState {
    /// Nothing entered yet — what a session starts from and ends at.
    pub(super) const NONE: Self = Self {
        raw_mode: false,
        alternate_screen: false,
        mouse_capture: false,
        cursor_restore_needed: false,
    };
}

/// The terminal for the duration of a dashboard session: raw mode, the
/// alternate screen and mouse capture, plus the obligation to put all three
/// back. [`Self::restore`] is idempotent through [`TerminalState`], so the
/// `Drop` impl can run it again after an explicit teardown or a panic.
struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    state: TerminalState,
    /// Click targets from the most recent frame, used to resolve mouse
    /// coordinates back to the row the user clicked.
    hits: HitMap,
}

impl TerminalSession {
    /// Enters raw mode and the alternate screen, unwinding whatever already
    /// succeeded if a later step fails — otherwise a failed launch would exit
    /// leaving the user's shell in raw mode.
    fn enter() -> Result<Self, RuntimeError> {
        enable_raw_mode()?;
        let mut state = TerminalState {
            raw_mode: true,
            cursor_restore_needed: true,
            ..TerminalState::NONE
        };

        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            cleanup_failed_terminal_setup(&mut stdout, state);
            return Err(error.into());
        }
        state.alternate_screen = true;

        // Mouse capture is best-effort: a terminal that refuses it still gets
        // a fully keyboard-driven TUI, which is worse than nothing only if we
        // aborted the launch over it.
        state.mouse_capture = execute!(stdout, EnableMouseCapture).is_ok();

        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(error) => {
                let mut stdout = io::stdout();
                cleanup_failed_terminal_setup(&mut stdout, state);
                return Err(error.into());
            }
        };

        Ok(Self {
            terminal,
            state,
            hits: HitMap::default(),
        })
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
        let terminal = &mut self.terminal;
        run_cleanup_steps(&mut self.state, |step| match step {
            TerminalCleanupStep::DisableMouseCapture => {
                execute!(terminal.backend_mut(), DisableMouseCapture)
            }
            TerminalCleanupStep::LeaveAlternateScreen => {
                execute!(terminal.backend_mut(), LeaveAlternateScreen)
            }
            TerminalCleanupStep::ShowCursor => terminal.show_cursor(),
            TerminalCleanupStep::DisableRawMode => disable_raw_mode(),
        })
    }
}

/// Runs each required teardown step against `state`, clearing each flag only
/// when its undo succeeds so a follow-up restore (such as `Drop`) retries any
/// step that failed.
pub(super) fn run_cleanup_steps(
    state: &mut TerminalState,
    mut execute_step: impl FnMut(TerminalCleanupStep) -> io::Result<()>,
) -> Result<(), RuntimeError> {
    let mut first_error = None;

    for step in terminal_cleanup_steps(*state) {
        if let Err(error) = execute_step(step) {
            first_error.get_or_insert(error);
            continue;
        }
        match step {
            TerminalCleanupStep::DisableMouseCapture => state.mouse_capture = false,
            TerminalCleanupStep::LeaveAlternateScreen => state.alternate_screen = false,
            TerminalCleanupStep::ShowCursor => state.cursor_restore_needed = false,
            TerminalCleanupStep::DisableRawMode => state.raw_mode = false,
        }
    }

    match first_error {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalCleanupStep {
    DisableMouseCapture,
    LeaveAlternateScreen,
    ShowCursor,
    DisableRawMode,
}

/// The teardown steps for a given amount of setup, in the order they must
/// run: leave the alternate screen and show the cursor *before* leaving raw
/// mode, so the cursor is restored on the screen the user is returning to.
pub(super) fn terminal_cleanup_steps(state: TerminalState) -> Vec<TerminalCleanupStep> {
    let mut steps = Vec::new();

    // Mouse capture goes first: it is written to the alternate screen, so
    // releasing it after leaving would emit the escape sequence onto the
    // user's restored shell instead.
    if state.mouse_capture {
        steps.push(TerminalCleanupStep::DisableMouseCapture);
    }

    if state.alternate_screen {
        steps.push(TerminalCleanupStep::LeaveAlternateScreen);
    }

    if state.cursor_restore_needed {
        steps.push(TerminalCleanupStep::ShowCursor);
    }

    if state.raw_mode {
        steps.push(TerminalCleanupStep::DisableRawMode);
    }

    steps
}

/// Best-effort teardown for a setup that never completed. Errors are dropped
/// deliberately: the caller is already returning the failure that caused this,
/// and a cleanup error on top of it would bury the useful one.
fn cleanup_failed_terminal_setup<W: io::Write>(writer: &mut W, state: TerminalState) {
    for step in terminal_cleanup_steps(state) {
        match step {
            TerminalCleanupStep::DisableMouseCapture => {
                let _ = execute!(writer, DisableMouseCapture);
            }
            TerminalCleanupStep::LeaveAlternateScreen => {
                let _ = execute!(writer, LeaveAlternateScreen);
            }
            TerminalCleanupStep::ShowCursor => {
                let _ = execute!(writer, Show);
            }
            TerminalCleanupStep::DisableRawMode => {
                let _ = disable_raw_mode();
            }
        }
    }
}

/// Last line of defense: a panic unwinding past the runtime still restores
/// the terminal, because `restore` is idempotent through its own flags.
impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyEventState, KeyModifiers};

    use super::*;

    #[test]
    fn map_crossterm_event_maps_resize_to_redraw_in_every_mode() {
        for mode in [
            InputMode::Splash,
            InputMode::Normal,
            InputMode::Leader,
            InputMode::ModalNav,
            InputMode::TextEntry,
        ] {
            assert_eq!(
                map_crossterm_event(Event::Resize(120, 40), mode),
                RuntimeEvent::Resize
            );
        }
    }

    #[test]
    fn map_crossterm_event_ignores_key_release_and_focus_events() {
        let release = KeyEvent {
            code: KeyCode::Char('q'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Release,
            state: KeyEventState::NONE,
        };
        assert_eq!(
            map_crossterm_event(Event::Key(release), InputMode::Normal),
            RuntimeEvent::Ignored
        );
        assert_eq!(
            map_crossterm_event(Event::FocusGained, InputMode::Normal),
            RuntimeEvent::Ignored
        );
        assert_eq!(
            map_crossterm_event(Event::FocusLost, InputMode::Normal),
            RuntimeEvent::Ignored
        );
        assert_eq!(
            map_crossterm_event(Event::Key(release), InputMode::Splash),
            RuntimeEvent::Ignored
        );
        assert_eq!(
            map_crossterm_event(Event::FocusGained, InputMode::Splash),
            RuntimeEvent::Ignored
        );
        assert_eq!(
            map_crossterm_event(Event::FocusLost, InputMode::Splash),
            RuntimeEvent::Ignored
        );
    }
}
