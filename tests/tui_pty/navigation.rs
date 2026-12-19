//! Real-PTY navigation, exit, signal teardown, and resize tests for `--tui`.
//!
//! Covers keyboard view transitions, modal motions, leader menu routing,
//! `SIGTERM` clean terminal restore, and `SIGWINCH` viewport recovery.

use airgradient_cli::tui::theme;
use portable_pty::PtySize;
use tempfile::tempdir;

use crate::{
    EXIT_TIMEOUT, READY_TIMEOUT, assert_pty_run_exited_cleanly,
    common::pty::{PtyRunResult, PtyTui},
    drive_tui_in_pty, path_str, send_and_expect, wait_for_alt_screen,
};

#[test]
fn tui_exits_when_q_is_pressed_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_when_escape_is_pressed_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        tui.write_all(b"\x1b");
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_when_quit_command_is_submitted_via_palette_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b":", b"COMMAND / Type a command", "command palette");
        tui.write_all(b"quit\r");
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn tui_exits_after_opening_and_closing_theme_settings_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b"t", b"APPEARANCE", "theme settings");
        send_and_expect(tui, b"q", b"Air Quality", "dashboard after closing themes");
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn theme_picker_motions_and_close_return_control_to_dashboard_in_pty() {
    let total = theme::ALL.len();
    let end_counter = format!(" {total} / {total} ");
    let prev_counter = format!(" {} / {total} ", total - 1);

    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b"t", b"APPEARANCE", "theme settings");
        send_and_expect(tui, b"G", end_counter.as_bytes(), "last theme selection");
        send_and_expect(
            tui,
            b"k",
            prev_counter.as_bytes(),
            "previous theme selection",
        );
        send_and_expect(tui, b"q", b"Air Quality", "dashboard after closing themes");
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn history_view_motions_and_close_return_control_to_dashboard_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b"h", b"Recorded readings", "history view");
        send_and_expect(tui, b"j", b"> CO2", "CO2 metric selection in history");
        send_and_expect(tui, b"k", b"> AQI", "AQI metric selection in history");
        send_and_expect(tui, b"G", b"> Humidity", "last metric selection in history");
        send_and_expect(tui, b"q", b"Air Quality", "dashboard after closing history");
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn config_editor_motions_and_close_return_control_to_dashboard_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b"c", b"> Server URL", "config editor initial row");
        send_and_expect(
            tui,
            b"j",
            b"> Refresh interval",
            "refresh row selection in config editor",
        );
        send_and_expect(
            tui,
            b"G",
            b"> [ Save & Close ]",
            "last row selection in config editor",
        );
        send_and_expect(
            tui,
            b"gg",
            b"> Server URL",
            "first row selection in config editor",
        );
        send_and_expect(tui, b"q", b"Air Quality", "dashboard after closing config");
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn leader_menu_routes_to_history_and_returns_control_to_dashboard_in_pty() {
    let result = drive_tui_in_pty(|tui| {
        send_and_expect(tui, b" ", b"<space> / COMMANDS", "leader command deck");
        send_and_expect(
            tui,
            b"h",
            b"Recorded readings",
            "history view opened via leader",
        );
        send_and_expect(tui, b"q", b"Air Quality", "dashboard after closing history");
        tui.press_q();
    });
    let _ = assert_pty_run_exited_cleanly(result);
}

#[cfg(unix)]
#[test]
fn sigterm_exits_cleanly_and_restores_terminal_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let result = match PtyTui::spawn_or_skip(&args, "starting SIGTERM teardown PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Air Quality", READY_TIMEOUT),
                "TUI did not render dashboard before SIGTERM; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            let pid = tui.child_pid().expect("Unix PTY child must expose a PID");
            // SAFETY: `pid` is the live child process owned by `tui` and has
            // not been waited on yet; sending SIGTERM exercises the runtime's
            // graceful signal shutdown path.
            let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            assert_eq!(rc, 0, "libc::kill(SIGTERM) failed for child PID {pid}");
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    let _ = assert_pty_run_exited_cleanly(result);
}

#[test]
fn sigwinch_resize_from_too_small_to_dashboard_renders_air_quality_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let too_small = PtySize {
        rows: 12,
        cols: 30,
        pixel_width: 0,
        pixel_height: 0,
    };

    let result = match PtyTui::spawn_or_skip_with_size(
        &args,
        too_small,
        "starting SIGWINCH resize PTY test",
    ) {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Terminal too small", READY_TIMEOUT),
                "narrow 30x12 PTY did not render size guard; output:\n{}",
                String::from_utf8_lossy(tui.output())
            );
            let before_resize = tui.output().len();
            tui.resize(28, 80);
            assert!(
                tui.wait_for_output_since(before_resize, b"Air Quality", READY_TIMEOUT),
                "resizing PTY from 30x12 to 80x28 did not render dashboard; new output:\n{}",
                String::from_utf8_lossy(&tui.output()[before_resize..])
            );
            tui.press_q();
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    let _ = assert_pty_run_exited_cleanly(result);
}
