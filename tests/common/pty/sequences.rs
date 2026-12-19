//! Terminal escape-sequence scanning and teardown assertions for PTY tests.
//!
//! Verifies alternate-screen entry, mouse-capture disablement, alternate-screen
//! exit, and cursor restoration order on captured PTY output. Does not spawn
//! processes or own PTY handles.

pub const ENTER_ALT_SCREEN: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT_SCREEN: &[u8] = b"\x1b[?1049l";
const SHOW_CURSOR: &[u8] = b"\x1b[?25h";
const DISABLE_MOUSE_CAPTURE: &[u8] = b"\x1b[?1000l";

/// Byte offsets bounding the alternate-screen session inside captured PTY output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AltScreenBounds {
    pub enter: usize,
    pub leave: usize,
}

fn require_sequence(output: &[u8], sequence: &[u8], name: &str) -> usize {
    find_subslice(output, sequence).unwrap_or_else(|| {
        panic!(
            "TUI output missing {name} sequence; output:\n{}",
            String::from_utf8_lossy(output)
        )
    })
}

pub fn assert_terminal_lifecycle_sequences(output: &[u8]) -> AltScreenBounds {
    let enter_pos = require_sequence(output, ENTER_ALT_SCREEN, "EnterAlternateScreen");
    let disable_mouse_pos = require_sequence(output, DISABLE_MOUSE_CAPTURE, "DisableMouseCapture");
    let leave_pos = require_sequence(output, LEAVE_ALT_SCREEN, "LeaveAlternateScreen");
    assert!(
        enter_pos < disable_mouse_pos && disable_mouse_pos < leave_pos,
        "expected EnterAlternateScreen ({enter_pos}) < DisableMouseCapture ({disable_mouse_pos}) < LeaveAlternateScreen ({leave_pos})"
    );
    let _ = require_sequence(
        &output[leave_pos..],
        SHOW_CURSOR,
        "ShowCursor after LeaveAlternateScreen",
    );

    AltScreenBounds {
        enter: enter_pos,
        leave: leave_pos,
    }
}

pub(super) fn has_subslice_since(haystack: &[u8], start_offset: usize, needle: &[u8]) -> bool {
    haystack
        .get(start_offset..)
        .is_some_and(|tail| find_subslice(tail, needle).is_some())
}

pub fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
