//! Per-mode key and mouse lookup-table tests for [`super::super::keymap`].

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::tui::runtime::{
    event::{InputMode, RuntimeEvent, ScrollDirection},
    keymap::{key_event, mouse_event},
};

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

#[test]
fn text_entry_rejects_control_characters_and_escape_bytes() {
    for forbidden in [
        '\x1b', '\u{009b}', '\r', '\n', '\x07', '\0', '\x7f', '\u{0085}',
    ] {
        assert_eq!(
            key_event(
                press(KeyCode::Char(forbidden), KeyModifiers::NONE),
                InputMode::TextEntry
            ),
            RuntimeEvent::Ignored,
            "control char {forbidden:?} must not enter text buffers"
        );
    }
}

#[test]
fn text_entry_rejects_unbound_control_and_alt_chords_while_keeping_editing_chords() {
    assert_eq!(
        key_event(
            press(KeyCode::Char('a'), KeyModifiers::CONTROL),
            InputMode::TextEntry
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('a'), KeyModifiers::ALT),
            InputMode::TextEntry
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(
                KeyCode::Char('w'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            InputMode::TextEntry,
        ),
        RuntimeEvent::Ignored
    );

    assert_eq!(
        key_event(
            press(KeyCode::Char('w'), KeyModifiers::CONTROL),
            InputMode::TextEntry
        ),
        RuntimeEvent::DeleteWordBefore
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('u'), KeyModifiers::CONTROL),
            InputMode::TextEntry
        ),
        RuntimeEvent::ClearLine
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            InputMode::TextEntry
        ),
        RuntimeEvent::Escape
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('A'), KeyModifiers::SHIFT),
            InputMode::TextEntry
        ),
        RuntimeEvent::PaletteChar('A')
    );
}

#[test]
fn normal_and_modal_nav_ignore_control_and_alt_on_non_chord_keys() {
    assert_eq!(
        key_event(
            press(KeyCode::Char('q'), KeyModifiers::CONTROL),
            InputMode::Normal
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('r'), KeyModifiers::ALT),
            InputMode::Normal
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            InputMode::Normal,
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            InputMode::Normal
        ),
        RuntimeEvent::Quit
    );

    assert_eq!(
        key_event(
            press(KeyCode::Char('q'), KeyModifiers::CONTROL),
            InputMode::ModalNav
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('j'), KeyModifiers::ALT),
            InputMode::ModalNav
        ),
        RuntimeEvent::Ignored
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('d'), KeyModifiers::CONTROL),
            InputMode::ModalNav
        ),
        RuntimeEvent::NavHalfPage(ScrollDirection::Down)
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('u'), KeyModifiers::CONTROL),
            InputMode::ModalNav
        ),
        RuntimeEvent::NavHalfPage(ScrollDirection::Up)
    );
    assert_eq!(
        key_event(
            press(KeyCode::PageDown, KeyModifiers::NONE),
            InputMode::ModalNav
        ),
        RuntimeEvent::NavHalfPage(ScrollDirection::Down)
    );
    assert_eq!(
        key_event(
            press(KeyCode::PageUp, KeyModifiers::NONE),
            InputMode::ModalNav
        ),
        RuntimeEvent::NavHalfPage(ScrollDirection::Up)
    );
    assert_eq!(ScrollDirection::Up.as_sign(), -1);
    assert_eq!(ScrollDirection::Down.as_sign(), 1);
    assert_eq!(
        key_event(
            press(KeyCode::Char('G'), KeyModifiers::SHIFT),
            InputMode::ModalNav
        ),
        RuntimeEvent::NavLast
    );
}

#[test]
fn leader_mode_dismisses_on_control_and_alt_keys_instead_of_emitting_leader_key() {
    assert_eq!(
        key_event(
            press(KeyCode::Char('\x1b'), KeyModifiers::NONE),
            InputMode::Leader
        ),
        RuntimeEvent::Escape
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('t'), KeyModifiers::CONTROL),
            InputMode::Leader
        ),
        RuntimeEvent::Escape
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('t'), KeyModifiers::ALT),
            InputMode::Leader
        ),
        RuntimeEvent::Escape
    );
    assert_eq!(
        key_event(
            press(KeyCode::Char('t'), KeyModifiers::NONE),
            InputMode::Leader
        ),
        RuntimeEvent::LeaderKey('t')
    );
}

#[test]
fn modal_nav_closes_on_t_and_uppercase_t_for_toggle_parity() {
    for code in [
        KeyCode::Char('t'),
        KeyCode::Char('T'),
        KeyCode::F(2),
        KeyCode::Char('c'),
        KeyCode::Char('h'),
    ] {
        assert_eq!(
            key_event(press(code, KeyModifiers::NONE), InputMode::ModalNav),
            RuntimeEvent::Escape,
            "{code:?} should close active modal in ModalNav"
        );
    }
    assert_eq!(
        key_event(
            press(KeyCode::Char('t'), KeyModifiers::CONTROL),
            InputMode::ModalNav
        ),
        RuntimeEvent::Ignored
    );
}

#[test]
fn splash_mode_preserves_normal_bindings_and_maps_other_keys_to_dismiss() {
    for (key, expected) in [
        (
            press(KeyCode::Char('q'), KeyModifiers::NONE),
            RuntimeEvent::Quit,
        ),
        (press(KeyCode::Esc, KeyModifiers::NONE), RuntimeEvent::Quit),
        (
            press(KeyCode::Char('c'), KeyModifiers::CONTROL),
            RuntimeEvent::Quit,
        ),
        (
            press(KeyCode::Char(':'), KeyModifiers::NONE),
            RuntimeEvent::OpenPalette,
        ),
        (
            press(KeyCode::Char('t'), KeyModifiers::NONE),
            RuntimeEvent::ToggleThemeSettings,
        ),
        (
            press(KeyCode::Char('c'), KeyModifiers::NONE),
            RuntimeEvent::ToggleConfigEditor,
        ),
        (
            press(KeyCode::Char('h'), KeyModifiers::NONE),
            RuntimeEvent::ToggleHistory,
        ),
    ] {
        assert_eq!(
            key_event(key, InputMode::Splash),
            expected,
            "Normal binding {key:?} should prime main loop from splash"
        );
    }

    for unbound in [
        press(KeyCode::Enter, KeyModifiers::NONE),
        press(KeyCode::Tab, KeyModifiers::NONE),
        press(KeyCode::Left, KeyModifiers::NONE),
        press(KeyCode::Char('a'), KeyModifiers::NONE),
        press(KeyCode::Char('z'), KeyModifiers::NONE),
    ] {
        assert_eq!(
            key_event(unbound, InputMode::Splash),
            RuntimeEvent::DismissSplash,
            "unbound key {unbound:?} should dismiss splash"
        );
    }
}

#[test]
fn splash_mode_ignores_mouse_scroll_and_clicks() {
    for kind in [
        MouseEventKind::ScrollUp,
        MouseEventKind::ScrollDown,
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Moved,
    ] {
        let mouse = MouseEvent {
            kind,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            mouse_event(mouse, InputMode::Splash),
            RuntimeEvent::Ignored,
            "mouse {kind:?} must not abort splash"
        );
    }
}
