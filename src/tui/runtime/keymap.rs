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
        InputMode::TextEntry => text_entry_key(key.code, ctrl, alt),
        InputMode::Leader => leader_key(key.code, ctrl, alt),
        InputMode::ModalNav => modal_nav_key(key.code, ctrl, alt),
        InputMode::Splash => match normal_key(key.code, ctrl, alt) {
            RuntimeEvent::Ignored => RuntimeEvent::DismissSplash,
            event => event,
        },
        InputMode::Normal => normal_key(key.code, ctrl, alt),
    }
}

/// Vim's insert-mode line editing: only printable, unmodified (or shifted)
/// characters are content, and only explicit control chords act. Rejecting
/// control characters and Control/Alt chords keeps raw escape bytes
/// (`\x1b`, `\x9b`, `\r`, `\n`, `\x07`) out of editable text buffers.
fn text_entry_key(code: KeyCode, ctrl: bool, alt: bool) -> RuntimeEvent {
    match code {
        KeyCode::Esc => RuntimeEvent::Escape,
        KeyCode::Enter => RuntimeEvent::Confirm,
        KeyCode::Backspace => RuntimeEvent::PaletteBackspace,
        KeyCode::Char('w') if ctrl && !alt => RuntimeEvent::DeleteWordBefore,
        KeyCode::Char('u') if ctrl && !alt => RuntimeEvent::ClearLine,
        KeyCode::Char('c') if ctrl && !alt => RuntimeEvent::Escape,
        KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => RuntimeEvent::PaletteChar(c),
        _ => RuntimeEvent::Ignored,
    }
}

/// The which-key popup owns the next key, whatever it is.
fn leader_key(code: KeyCode, ctrl: bool, alt: bool) -> RuntimeEvent {
    match code {
        KeyCode::Esc => RuntimeEvent::Escape,
        KeyCode::Char(' ') if !ctrl && !alt => RuntimeEvent::ToggleLeader,
        KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => RuntimeEvent::LeaderKey(c),
        _ => RuntimeEvent::Escape,
    }
}

fn modal_nav_key(code: KeyCode, ctrl: bool, alt: bool) -> RuntimeEvent {
    match code {
        KeyCode::Char('d') if ctrl && !alt => RuntimeEvent::NavHalfPage(ScrollDirection::Down),
        KeyCode::Char('u') if ctrl && !alt => RuntimeEvent::NavHalfPage(ScrollDirection::Up),
        KeyCode::Char('c') if ctrl && !alt => RuntimeEvent::Escape,
        _ if ctrl || alt => RuntimeEvent::Ignored,
        // `h` closes as well as `q`/`c`/`t`/Esc — `h` is vim's "back out"
        // direction, and every modal toggle key (`F2`/`t`/`c`/`h`) closes
        // its modal for parity.
        KeyCode::Esc | KeyCode::F(2) | KeyCode::Char('q' | 'c' | 'C' | 'h' | 'H' | 't' | 'T') => {
            RuntimeEvent::Escape
        }
        KeyCode::Up | KeyCode::Char('k') => RuntimeEvent::NavUp,
        KeyCode::Down | KeyCode::Char('j') => RuntimeEvent::NavDown,
        // `g` is a prefix; the event loop pairs it with the next one.
        KeyCode::Char('g') => RuntimeEvent::GPrefix,
        KeyCode::Char('G') | KeyCode::End => RuntimeEvent::NavLast,
        KeyCode::Home => RuntimeEvent::NavFirst,
        KeyCode::PageDown => RuntimeEvent::NavHalfPage(ScrollDirection::Down),
        KeyCode::PageUp => RuntimeEvent::NavHalfPage(ScrollDirection::Up),
        // `l`/`Right` enters, matching vim tree/file pickers.
        KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => RuntimeEvent::Confirm,
        _ => RuntimeEvent::Ignored,
    }
}

fn normal_key(code: KeyCode, ctrl: bool, alt: bool) -> RuntimeEvent {
    match code {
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
