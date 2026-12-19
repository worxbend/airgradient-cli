mod common;

use std::{path::Path, time::Duration};

use common::pty::{PtyRunResult, PtyTui, find_subslice, report_conditional_skip};
use tempfile::tempdir;

const NON_TTY_ERROR: &str = "TUI requires an interactive terminal";
const PTY_SKIP_PREFIX: &str = "conditional PTY smoke coverage skipped";
const READY_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);
const ENTER_ALT_SCREEN: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT_SCREEN: &[u8] = b"\x1b[?1049l";
const SHOW_CURSOR: &[u8] = b"\x1b[?25h";
const DISABLE_MOUSE_CAPTURE: &[u8] = b"\x1b[?1000l";

#[test]
fn tui_exits_when_q_is_pressed_in_pty() {
    let result = run_tui_in_pty(b"q");
    assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_when_escape_is_pressed_in_pty() {
    let result = run_tui_in_pty(b"\x1b");
    assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_when_quit_command_is_submitted_via_palette_in_pty() {
    let result = run_tui_in_pty(b":quit\r");
    assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_after_opening_and_closing_theme_settings_in_pty() {
    // 't' opens the theme picker, 'q' closes it (Esc-equivalent while a
    // modal view is open), and the final 'q' quits — verifying the theme
    // toggle key doesn't leave the dashboard's quit key stuck.
    let result = run_tui_in_pty(b"tqq");
    assert_pty_run_exited_cleanly(result);
}

#[test]
fn redesigned_views_preserve_keyboard_navigation_and_return_to_dashboard_in_pty() {
    // End selection/scroll, history motions, draft cancellation, and leader
    // routing must all return ownership of q to the dashboard.
    for input in [b"tGkqq".as_slice(), b"hjkGqq", b"cjkqq", b" hqq"] {
        assert_pty_run_exited_cleanly(run_tui_in_pty(input));
    }
}

fn assert_pty_run_exited_cleanly(result: PtyRunResult) {
    match result {
        PtyRunResult::Skipped(reason) => {
            report_conditional_skip(
                PTY_SKIP_PREFIX,
                &reason,
                "Runtime harness tests cover TUI shutdown behavior without a platform PTY.",
            );
        }
        PtyRunResult::Completed { status, output } => {
            assert!(
                status.success(),
                "TUI exited unsuccessfully: {status}; output:\n{}",
                String::from_utf8_lossy(&output)
            );
            assert!(
                !String::from_utf8_lossy(&output).contains(NON_TTY_ERROR),
                "TUI reported non-interactive terminal inside a PTY; output:\n{}",
                String::from_utf8_lossy(&output)
            );
            assert_terminal_lifecycle_sequences(&output);
        }
    }
}

fn assert_terminal_lifecycle_sequences(output: &[u8]) {
    let enter_pos = find_subslice(output, ENTER_ALT_SCREEN).unwrap_or_else(|| {
        panic!(
            "TUI output missing EnterAlternateScreen sequence; output:\n{}",
            String::from_utf8_lossy(output)
        )
    });
    let disable_mouse_pos = find_subslice(output, DISABLE_MOUSE_CAPTURE).unwrap_or_else(|| {
        panic!(
            "TUI output missing DisableMouseCapture sequence; output:\n{}",
            String::from_utf8_lossy(output)
        )
    });
    let leave_pos = find_subslice(output, LEAVE_ALT_SCREEN).unwrap_or_else(|| {
        panic!(
            "TUI output missing LeaveAlternateScreen sequence; output:\n{}",
            String::from_utf8_lossy(output)
        )
    });
    assert!(
        enter_pos < disable_mouse_pos && disable_mouse_pos < leave_pos,
        "expected EnterAlternateScreen ({enter_pos}) < DisableMouseCapture ({disable_mouse_pos}) < LeaveAlternateScreen ({leave_pos})"
    );
    assert!(
        find_subslice(&output[leave_pos..], SHOW_CURSOR).is_some(),
        "TUI output missing ShowCursor sequence after LeaveAlternateScreen; output:\n{}",
        String::from_utf8_lossy(output)
    );
}

fn run_tui_in_pty(input: &[u8]) -> PtyRunResult {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let mut tui = match PtyTui::spawn_or_skip(&args, "starting TUI smoke test") {
        Ok(tui) => tui,
        Err(reason) => return PtyRunResult::Skipped(reason),
    };

    assert!(
        tui.wait_for_output(ENTER_ALT_SCREEN, READY_TIMEOUT),
        "TUI did not enter alternate screen within {:?}; output:\n{}",
        READY_TIMEOUT,
        String::from_utf8_lossy(tui.output())
    );
    match input {
        b"q" => tui.press_q(),
        b"\x1b" => tui.press_escape(),
        bytes => tui.write_all(bytes),
    };

    tui.wait_for_exit(EXIT_TIMEOUT)
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
