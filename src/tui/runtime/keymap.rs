//! Which `RuntimeEvent` a keypress or click means, per [`InputMode`].
//!
//! A lookup table and nothing else: it owns no terminal state, opens nothing
//! and restores nothing. Changing a key binding is a frequent edit, and this
//! keeps it out of [`super::terminal`], whose raw-mode and alternate-screen
//! teardown runs in a carefully chosen order that nobody should have to scroll
//! past to rename a shortcut.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::event::{InputMode, RuntimeEvent, ScrollDirection};

/// Maps a keypress to a runtime event for the currently active input mode.
///
/// The same key means different things per mode by design — in
/// [`InputMode::TextEntry`] every printable character is content, so the
/// dashboard shortcuts (`q`, `t`, `c`, …) must not be reachable there.
pub(super) fn key_event(key: KeyEvent, mode: InputMode) -> RuntimeEvent {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    match mode {
        // Vim's insert-mode line editing: only printable, unmodified (or
        // shifted) characters are content, and only explicit control chords act.
        // Rejecting control characters and Control/Alt chords keeps raw escape
        // bytes (\x1b, \x9b, \r, \n, \x07) out of editable text buffers.
        InputMode::TextEntry => match key.code {
            KeyCode::Esc => RuntimeEvent::Escape,
            KeyCode::Enter => RuntimeEvent::Confirm,
            KeyCode::Backspace => RuntimeEvent::PaletteBackspace,
            KeyCode::Char('w') if ctrl && !alt => RuntimeEvent::DeleteWordBefore,
            KeyCode::Char('u') if ctrl && !alt => RuntimeEvent::ClearLine,
            KeyCode::Char('c') if ctrl && !alt => RuntimeEvent::Escape,
            KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => RuntimeEvent::PaletteChar(c),
            _ => RuntimeEvent::Ignored,
        },
        // The which-key popup owns the next key, whatever it is.
        InputMode::Leader => match key.code {
            KeyCode::Esc => RuntimeEvent::Escape,
            KeyCode::Char(' ') if !ctrl && !alt => RuntimeEvent::ToggleLeader,
            KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => RuntimeEvent::LeaderKey(c),
            _ => RuntimeEvent::Escape,
        },
        InputMode::ModalNav => match key.code {
            KeyCode::Char('d') if ctrl && !alt => RuntimeEvent::NavHalfPage(ScrollDirection::Down),
            KeyCode::Char('u') if ctrl && !alt => RuntimeEvent::NavHalfPage(ScrollDirection::Up),
            KeyCode::Char('c') if ctrl && !alt => RuntimeEvent::Escape,
            _ if ctrl || alt => RuntimeEvent::Ignored,
            // `h` closes as well as `q`/`c`/`t`/Esc — `h` is vim's "back out"
            // direction, and every modal toggle key (`F2`/`t`/`c`/`h`) closes
            // its modal for parity.
            KeyCode::Esc
            | KeyCode::F(2)
            | KeyCode::Char('q' | 'c' | 'C' | 'h' | 'H' | 't' | 'T') => RuntimeEvent::Escape,
            KeyCode::Up | KeyCode::Char('k') => RuntimeEvent::NavUp,
            KeyCode::Down | KeyCode::Char('j') => RuntimeEvent::NavDown,
            // `g` is a prefix; the event loop pairs it with the next one.
            KeyCode::Char('g') => RuntimeEvent::GPrefix,
            KeyCode::Char('G') => RuntimeEvent::NavLast,
            KeyCode::Home => RuntimeEvent::NavFirst,
            KeyCode::End => RuntimeEvent::NavLast,
            KeyCode::PageDown => RuntimeEvent::NavHalfPage(ScrollDirection::Down),
            KeyCode::PageUp => RuntimeEvent::NavHalfPage(ScrollDirection::Up),
            // `l`/`Right` enters, matching vim tree/file pickers.
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => RuntimeEvent::Confirm,
            _ => RuntimeEvent::Ignored,
        },
        InputMode::Splash => match key_event(key, InputMode::Normal) {
            RuntimeEvent::Ignored => RuntimeEvent::DismissSplash,
            event => event,
        },
        InputMode::Normal => match key.code {
            KeyCode::Char('c') if ctrl && !alt => RuntimeEvent::Quit,
            _ if ctrl || alt => RuntimeEvent::Ignored,
            KeyCode::Char(' ') => RuntimeEvent::ToggleLeader,
            KeyCode::Char('q') | KeyCode::Esc => RuntimeEvent::Quit,
            KeyCode::Char('r' | 'R') => RuntimeEvent::Refresh,
            KeyCode::Char('+' | '=') => RuntimeEvent::IncreaseRefreshInterval,
            KeyCode::Char('-' | '_') => RuntimeEvent::DecreaseRefreshInterval,
            KeyCode::Char(':') => RuntimeEvent::OpenPalette,
            KeyCode::Char('t' | 'T') | KeyCode::F(2) => RuntimeEvent::ToggleThemeSettings,
            KeyCode::Char('c' | 'C') => RuntimeEvent::ToggleConfigEditor,
            KeyCode::Char('h' | 'H') => RuntimeEvent::ToggleHistory,
            _ => RuntimeEvent::Ignored,
        },
    }
}

/// Maps a mouse action to a runtime event.
///
/// The wheel scrolls the active list, and a left click selects what it landed
/// on. Text entry ignores the mouse entirely: there is no cursor to move
/// within the line, so a click there would only be able to do something
/// surprising.
pub(super) fn mouse_event(mouse: MouseEvent, mode: InputMode) -> RuntimeEvent {
    match mode {
        InputMode::Splash | InputMode::TextEntry | InputMode::Leader => RuntimeEvent::Ignored,
        InputMode::Normal | InputMode::ModalNav => match mouse.kind {
            MouseEventKind::ScrollUp => RuntimeEvent::NavUp,
            MouseEventKind::ScrollDown => RuntimeEvent::NavDown,
            MouseEventKind::Down(MouseButton::Left) => {
                RuntimeEvent::MouseClick(mouse.column, mouse.row)
            }
            _ => RuntimeEvent::Ignored,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
