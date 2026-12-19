//! Terminal lifecycle tests: TTY checks, double-enter protection, RAII setup
//! rollback on errors and panics, and crossterm event filtering.

use std::{cell::RefCell, panic::AssertUnwindSafe};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

use crate::tui::runtime::terminal::{CrosstermRuntime, SetupGuard, map_crossterm_event};

use super::*;

#[test]
fn interactive_terminal_requires_both_stdin_and_stdout_ttys() {
    assert!(is_interactive_terminal(true, true));
    assert!(!is_interactive_terminal(true, false));
    assert!(!is_interactive_terminal(false, true));
    assert!(!is_interactive_terminal(false, false));
}

#[test]
fn crossterm_runtime_rejects_double_enter_without_dropping_existing_session() {
    let mut runtime = CrosstermRuntime::with_inactive_session_for_test();

    let error = runtime
        .enter()
        .expect_err("entering twice must be rejected before clobbering active session");
    assert!(
        matches!(
            error,
            RuntimeError::Terminal(ref io_err) if io_err.to_string().contains("already initialized")
        ),
        "unexpected error: {error}"
    );
    assert!(runtime.has_session());
}

#[test]
fn setup_guard_rolls_back_on_error_and_panic_and_skips_when_disarmed() {
    let rolled_back = RefCell::new(Vec::new());
    {
        let mut guard = SetupGuard::new(
            TerminalState {
                raw_mode: true,
                cursor_restore_needed: true,
                ..TerminalState::NONE
            },
            |state| rolled_back.borrow_mut().push(terminal_cleanup_steps(state)),
        );
        guard.state.alternate_screen = true;
    }
    assert_eq!(
        rolled_back.borrow().as_slice(),
        &[terminal_cleanup_steps(TerminalState {
            raw_mode: true,
            alternate_screen: true,
            mouse_capture: false,
            cursor_restore_needed: true,
        })]
    );

    let panic_rolled_back = RefCell::new(Vec::new());
    let panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut guard = SetupGuard::new(
            TerminalState {
                raw_mode: true,
                cursor_restore_needed: true,
                ..TerminalState::NONE
            },
            |state| {
                panic_rolled_back
                    .borrow_mut()
                    .push(terminal_cleanup_steps(state))
            },
        );
        guard.state.alternate_screen = true;
        guard.state.mouse_capture = true;
        panic!("simulated terminal setup panic");
    }));
    assert!(panicked.is_err());
    assert_eq!(
        panic_rolled_back.borrow().as_slice(),
        &[terminal_cleanup_steps(TerminalState {
            raw_mode: true,
            alternate_screen: true,
            mouse_capture: true,
            cursor_restore_needed: true,
        })]
    );

    let disarmed_calls = RefCell::new(0usize);
    let handed_off = {
        let guard = SetupGuard::new(
            TerminalState {
                raw_mode: true,
                alternate_screen: true,
                mouse_capture: true,
                cursor_restore_needed: true,
            },
            |_| *disarmed_calls.borrow_mut() += 1,
        );
        guard.disarm()
    };
    assert_eq!(*disarmed_calls.borrow(), 0);
    assert!(handed_off.raw_mode && handed_off.alternate_screen && handed_off.mouse_capture);
}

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
