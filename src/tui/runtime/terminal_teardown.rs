//! Terminal state tracking, ordered teardown, RAII setup rollback, and the
//! terminal-restoring panic hook.
//!
//! Kept separate from [`super::terminal`] so teardown ordering and panic-safe
//! state mirroring can be reasoned about and tested without touching the
//! crossterm/ratatui runtime adapter.

use std::{
    cell::Cell,
    io,
    sync::{
        Once,
        atomic::{AtomicU8, Ordering},
    },
};

use crossterm::{
    cursor::Show,
    event::DisableMouseCapture,
    execute,
    terminal::{LeaveAlternateScreen, disable_raw_mode},
};

use super::RuntimeError;

const FLAG_RAW_MODE: u8 = 1 << 0;
const FLAG_ALTERNATE_SCREEN: u8 = 1 << 1;
const FLAG_MOUSE_CAPTURE: u8 = 1 << 2;
const FLAG_CURSOR_RESTORE: u8 = 1 << 3;

/// Process-wide mirror of the active [`TerminalState`] so the panic hook can
/// restore raw mode and leave the alternate screen *before* the default panic
/// hook prints the panic message to stderr.
static ACTIVE_TERMINAL_STATE: AtomicU8 = AtomicU8::new(0);
static PANIC_HOOK_INSTALLED: Once = Once::new();

thread_local! {
    /// Suppresses terminal teardown in the process-wide panic hook while a
    /// caught background worker (history writer, fetch task, input thread,
    /// config I/O worker) is running on the current thread.
    static SUPPRESS_TERMINAL_PANIC_RESTORE: Cell<bool> = const { Cell::new(false) };
}

/// RAII guard that suppresses panic-hook terminal teardown for the duration of
/// caught background worker execution on the current thread.
pub(super) struct PanicRestoreSuppressionGuard {
    previous: bool,
}

impl Drop for PanicRestoreSuppressionGuard {
    fn drop(&mut self) {
        SUPPRESS_TERMINAL_PANIC_RESTORE.with(|flag| flag.set(self.previous));
    }
}

pub(super) fn suppress_terminal_panic_restore() -> PanicRestoreSuppressionGuard {
    let previous = SUPPRESS_TERMINAL_PANIC_RESTORE.with(|flag| flag.replace(true));
    PanicRestoreSuppressionGuard { previous }
}

pub(super) fn is_terminal_panic_restore_suppressed() -> bool {
    SUPPRESS_TERMINAL_PANIC_RESTORE.with(Cell::get)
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

    pub(super) const fn to_bits(self) -> u8 {
        let mut bits = 0;
        if self.raw_mode {
            bits |= FLAG_RAW_MODE;
        }
        if self.alternate_screen {
            bits |= FLAG_ALTERNATE_SCREEN;
        }
        if self.mouse_capture {
            bits |= FLAG_MOUSE_CAPTURE;
        }
        if self.cursor_restore_needed {
            bits |= FLAG_CURSOR_RESTORE;
        }
        bits
    }

    pub(super) const fn from_bits(bits: u8) -> Self {
        Self {
            raw_mode: bits & FLAG_RAW_MODE != 0,
            alternate_screen: bits & FLAG_ALTERNATE_SCREEN != 0,
            mouse_capture: bits & FLAG_MOUSE_CAPTURE != 0,
            cursor_restore_needed: bits & FLAG_CURSOR_RESTORE != 0,
        }
    }

    pub(super) const fn intersect(self, other: Self) -> Self {
        Self::from_bits(self.to_bits() & other.to_bits())
    }
}

/// Installs a one-time panic hook that restores the terminal before delegating
/// to the previous hook, so panic diagnostics print cleanly on the normal
/// screen instead of stair-stepping in raw mode and being erased by
/// `LeaveAlternateScreen` during stack unwind.
pub(super) fn install_panic_hook() {
    PANIC_HOOK_INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_active_terminal_for_panic();
            previous(info);
        }));
    });
}

fn restore_active_terminal_for_panic() {
    let mut stdout = io::stdout();
    restore_terminal_state_for_panic(&ACTIVE_TERMINAL_STATE, |step| {
        execute_cleanup_step(&mut stdout, step)
    });
}

/// Restores terminal state during a panic unless suppressed on a caught
/// background worker thread. Any step that fails has its flag written back to
/// `slot` so stack-unwind `Drop` handlers retry only the remaining steps.
pub(super) fn restore_terminal_state_for_panic(
    slot: &AtomicU8,
    execute_step: impl FnMut(TerminalCleanupStep) -> io::Result<()>,
) {
    if is_terminal_panic_restore_suppressed() {
        return;
    }

    let mut state = take_terminal_state_from(slot);
    if state == TerminalState::NONE {
        return;
    }

    let _ = run_cleanup_steps(&mut state, execute_step);
    if state != TerminalState::NONE {
        slot.fetch_or(state.to_bits(), Ordering::AcqRel);
    }
}

pub(super) fn sync_active_terminal_state(state: TerminalState) {
    sync_terminal_state_to(&ACTIVE_TERMINAL_STATE, state);
}

pub(super) fn active_terminal_state() -> TerminalState {
    terminal_state_from(&ACTIVE_TERMINAL_STATE)
}

pub(super) fn terminal_state_from(slot: &AtomicU8) -> TerminalState {
    TerminalState::from_bits(slot.load(Ordering::Acquire))
}

pub(super) fn sync_terminal_state_to(slot: &AtomicU8, state: TerminalState) {
    slot.store(state.to_bits(), Ordering::Release);
}

pub(super) fn take_terminal_state_from(slot: &AtomicU8) -> TerminalState {
    TerminalState::from_bits(slot.swap(0, Ordering::AcqRel))
}

/// Unwinds partial terminal setup against `slot`, intersecting with still-armed
/// flags during panic unwind so steps already undone by the panic hook are not
/// repeated while failed steps are retried.
pub(super) fn rollback_terminal_setup(
    slot: &AtomicU8,
    mut state: TerminalState,
    panicking: bool,
    execute_step: impl FnMut(TerminalCleanupStep) -> io::Result<()>,
) {
    if panicking {
        state = state.intersect(terminal_state_from(slot));
        if state == TerminalState::NONE {
            return;
        }
    }

    let _ = run_cleanup_steps(&mut state, execute_step);
    sync_terminal_state_to(slot, state);
}

pub(super) fn rollback_active_terminal_setup(state: TerminalState, panicking: bool) {
    let mut stdout = io::stdout();
    rollback_terminal_setup(&ACTIVE_TERMINAL_STATE, state, panicking, |step| {
        execute_cleanup_step(&mut stdout, step)
    });
}

/// Unwinds partial terminal setup on early return or panic unless disarmed
/// when ownership moves into [`super::terminal::TerminalSession`].
pub(super) struct SetupGuard<F: FnMut(TerminalState)> {
    pub(super) state: TerminalState,
    cleanup: F,
}

impl<F: FnMut(TerminalState)> SetupGuard<F> {
    pub(super) fn new(state: TerminalState, cleanup: F) -> Self {
        Self { state, cleanup }
    }

    pub(super) fn disarm(mut self) -> TerminalState {
        std::mem::replace(&mut self.state, TerminalState::NONE)
    }
}

impl<F: FnMut(TerminalState)> Drop for SetupGuard<F> {
    fn drop(&mut self) {
        if self.state != TerminalState::NONE {
            (self.cleanup)(self.state);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TerminalCleanupStep {
    DisableMouseCapture,
    LeaveAlternateScreen,
    ShowCursor,
    DisableRawMode,
}

/// Stack-allocated sequence of up to 4 [`TerminalCleanupStep`] values so
/// terminal teardown (including the panic hook and `Drop` unwind) never
/// allocates.
#[derive(Debug, Clone, Copy)]
pub(super) struct CleanupSteps {
    steps: [TerminalCleanupStep; 4],
    len: usize,
}

impl CleanupSteps {
    const fn new() -> Self {
        Self {
            steps: [TerminalCleanupStep::DisableRawMode; 4],
            len: 0,
        }
    }

    fn push(&mut self, step: TerminalCleanupStep) {
        debug_assert!(self.len < self.steps.len());
        self.steps[self.len] = step;
        self.len += 1;
    }

    pub(super) fn as_slice(&self) -> &[TerminalCleanupStep] {
        &self.steps[..self.len]
    }
}

impl std::ops::Deref for CleanupSteps {
    type Target = [TerminalCleanupStep];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl PartialEq for CleanupSteps {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for CleanupSteps {}

impl<const N: usize> PartialEq<[TerminalCleanupStep; N]> for CleanupSteps {
    fn eq(&self, other: &[TerminalCleanupStep; N]) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl IntoIterator for CleanupSteps {
    type Item = TerminalCleanupStep;
    type IntoIter = std::iter::Take<std::array::IntoIter<TerminalCleanupStep, 4>>;

    fn into_iter(self) -> Self::IntoIter {
        self.steps.into_iter().take(self.len)
    }
}

/// The teardown steps for a given amount of setup, in the order they must
/// run: leave the alternate screen and show the cursor *before* leaving raw
/// mode, so the cursor is restored on the screen the user is returning to.
pub(super) fn terminal_cleanup_steps(state: TerminalState) -> CleanupSteps {
    let mut steps = CleanupSteps::new();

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

pub(super) fn execute_cleanup_step<W: io::Write>(
    writer: &mut W,
    step: TerminalCleanupStep,
) -> io::Result<()> {
    match step {
        TerminalCleanupStep::DisableMouseCapture => execute!(writer, DisableMouseCapture),
        TerminalCleanupStep::LeaveAlternateScreen => execute!(writer, LeaveAlternateScreen),
        TerminalCleanupStep::ShowCursor => execute!(writer, Show),
        TerminalCleanupStep::DisableRawMode => disable_raw_mode(),
    }
}
