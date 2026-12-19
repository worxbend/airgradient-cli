//! Interactive pseudo-terminal smoke and view-navigation tests for `--tui`.
//!
//! Drives the real `airgradient-cli` binary through a PTY, waiting for each
//! view's rendered markers before sending motions or quit keys so broken
//! bindings cannot pass by falling through to the dashboard's `q` handler.
//! Also hosts the single copy of `common::pty::error_classification` unit tests
//! so they execute once across the workspace.

mod common;

use std::{
    fs,
    io::{self, Read, Write},
    net::TcpListener,
    path::Path,
    thread,
    time::Duration,
};

use airgradient_cli::tui::theme;
use common::pty::{
    AltScreenBounds, ENTER_ALT_SCREEN, PtyRunResult, PtyTui, assert_terminal_lifecycle_sequences,
    compiled_binary_path, find_subslice, report_conditional_skip,
};
use portable_pty::CommandBuilder;
use tempfile::tempdir;

const NON_TTY_ERROR: &str = "TUI requires an interactive terminal";
const PTY_SKIP_PREFIX: &str = "conditional PTY smoke coverage skipped";
const READY_TIMEOUT: Duration = Duration::from_secs(2);
const EXIT_TIMEOUT: Duration = Duration::from_secs(2);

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
fn mono_theme_emits_no_rgb_sgr_or_non_tty_glyphs_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = [
        "--config",
        path_str(&config_path),
        "--tui",
        "--theme",
        "mono",
    ];
    let result = match PtyTui::spawn_or_skip(&args, "starting --theme mono PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Air Quality", READY_TIMEOUT),
                "mono TUI did not render dashboard"
            );
            send_and_expect(&mut tui, b"h", b"Recorded readings", "mono history view");
            send_and_expect(
                &mut tui,
                b"q",
                b"Air Quality",
                "mono dashboard after history",
            );
            send_and_expect(&mut tui, b"c", b"> Server URL", "mono config editor");
            send_and_expect(
                &mut tui,
                b"q",
                b"Air Quality",
                "mono dashboard after config",
            );
            tui.press_q();
            tui.wait_for_exit(EXIT_TIMEOUT)
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if let Some((output, bounds)) = assert_pty_run_exited_cleanly(result) {
        let alt_bytes = &output[bounds.enter..bounds.leave];
        for rgb_sgr in [b"\x1b[38;2;".as_slice(), b"\x1b[48;2;".as_slice()] {
            assert!(
                find_subslice(alt_bytes, rgb_sgr).is_none(),
                "--theme mono leaked 24-bit RGB SGR sequence {:?}",
                String::from_utf8_lossy(rgb_sgr)
            );
        }
        let alt_text = String::from_utf8_lossy(alt_bytes);
        for ch in alt_text.chars() {
            assert!(
                !matches!(
                    ch,
                    '\u{e000}'..='\u{f8ff}'
                        | '\u{f0000}'..='\u{fffff}'
                        | '\u{100000}'..='\u{10ffff}'
                        | '\u{2580}'..='\u{259f}'
                        | '\u{2800}'..='\u{28ff}'
                ),
                "--theme mono leaked non-TTY glyph {ch:?} (U+{:04X}) in PTY output",
                ch as u32
            );
        }
    }
}

#[test]
fn palette_refresh_command_persists_interval_to_config_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let result = match PtyTui::spawn_or_skip(&args, "starting palette persistence PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            send_and_expect(
                &mut tui,
                b":",
                b"COMMAND / Type a command",
                "command palette",
            );
            send_and_expect(
                &mut tui,
                b"refresh 45\r",
                b"refresh interval set: 45s",
                "palette refresh confirmation",
            );
            tui.press_q();
            tui.wait_for_exit(EXIT_TIMEOUT)
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if assert_pty_run_exited_cleanly(result).is_some() {
        let raw = fs::read_to_string(&config_path)
            .expect("palette :refresh 45 should persist config.json on disk");
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).expect("persisted config should be valid JSON");
        assert_eq!(
            parsed["refresh_interval_secs"], 45,
            "unexpected config:\n{raw}"
        );
    }
}

const FORBIDDEN_ALT_SCREEN_TRACING: &[&str] = &[
    " TRACE ",
    " DEBUG ",
    " INFO ",
    " WARN ",
    " ERROR ",
    "reqwest::",
    "hyper_util::",
    "hyper::",
];

fn with_single_reading_server<T>(body: impl FnOnce(String) -> T) -> T {
    let listener = TcpListener::bind("127.0.0.1:0").expect("local server should bind");
    let addr = listener.local_addr().expect("addr should resolve");
    let server = thread::spawn(move || serve_single_reading(listener));
    let result = body(format!("http://{addr}"));
    // Unblock the single-request server thread if the PTY run skipped.
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
    result
}

fn assert_no_tracing_on_alt_screen(output: &[u8], bounds: AltScreenBounds, context: &str) {
    let alt_screen = String::from_utf8_lossy(&output[bounds.enter..bounds.leave]);
    for forbidden in FORBIDDEN_ALT_SCREEN_TRACING {
        assert!(
            !alt_screen.contains(forbidden),
            "{context} leaked tracing token {forbidden:?} onto the alternate screen:\n{alt_screen}"
        );
    }
}

fn wait_for_co2_and_quit(mut tui: PtyTui, context: &str) -> PtyRunResult {
    wait_for_alt_screen(&mut tui);
    assert!(
        tui.wait_for_output(b"612", Duration::from_secs(4)),
        "TUI did not render fetched CO2 reading ({context}); output:\n{}",
        String::from_utf8_lossy(tui.output())
    );
    tui.press_q();
    tui.wait_for_exit(EXIT_TIMEOUT)
}

#[cfg(unix)]
#[test]
fn very_verbose_tui_writes_plain_tracing_to_redirected_stderr_log_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let log_path = tempdir.path().join("stderr.log");
    let binary = compiled_binary_path().expect("compiled binary path should resolve");

    let result = with_single_reading_server(|url| {
        let mut command = CommandBuilder::new("sh");
        command.args([
            "-c",
            "exec \"$1\" -vv --config \"$2\" --tui --url \"$3\" --refresh 3600 2>\"$4\"",
            "_",
            path_str(&binary),
            path_str(&config_path),
            &url,
            path_str(&log_path),
        ]);
        match PtyTui::spawn_command_or_skip(command, &[], "starting -vv redirected-stderr PTY test")
        {
            Ok(tui) => wait_for_co2_and_quit(tui, "redirected stderr"),
            Err(reason) => PtyRunResult::Skipped(reason),
        }
    });

    if let Some((output, bounds)) = assert_pty_run_exited_cleanly(result) {
        assert_no_tracing_on_alt_screen(&output, bounds, "redirected -vv --tui");
        let log = fs::read_to_string(&log_path).expect("redirected stderr log should exist");
        assert!(
            log.contains(" TRACE ") || log.contains(" DEBUG "),
            "redirected -vv --tui stderr log missing tracing records:\n{log}"
        );
        assert!(
            !log.contains('\x1b'),
            "redirected -vv --tui stderr log should not emit ANSI escapes:\n{log}"
        );
    }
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

#[test]
fn very_verbose_tui_emits_no_tracing_logs_on_alternate_screen() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");

    let result = with_single_reading_server(|url| {
        let args = [
            "-vv",
            "--config",
            path_str(&config_path),
            "--tui",
            "--url",
            &url,
            "--refresh",
            "3600",
        ];
        match PtyTui::spawn_or_skip(&args, "starting -vv --tui clean-screen test") {
            Ok(tui) => wait_for_co2_and_quit(tui, "-vv clean screen"),
            Err(reason) => PtyRunResult::Skipped(reason),
        }
    });

    if let Some((output, bounds)) = assert_pty_run_exited_cleanly(result) {
        assert_no_tracing_on_alt_screen(&output, bounds, "-vv --tui");
    }
}

fn serve_single_reading(listener: TcpListener) {
    let Ok((mut stream, _)) = listener.accept() else {
        return;
    };
    let mut request = [0; 1024];
    let _ = stream.read(&mut request);
    let body = r#"{"rco2":612,"pm02":7.4,"atmpCompensated":21.8}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn drive_tui_in_pty(exercise: impl FnOnce(&mut PtyTui)) -> PtyRunResult {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let mut tui = match PtyTui::spawn_or_skip(&args, "starting TUI smoke test") {
        Ok(tui) => tui,
        Err(reason) => return PtyRunResult::Skipped(reason),
    };

    wait_for_alt_screen(&mut tui);
    exercise(&mut tui);
    tui.wait_for_exit(EXIT_TIMEOUT)
}

fn wait_for_alt_screen(tui: &mut PtyTui) {
    assert!(
        tui.wait_for_output(ENTER_ALT_SCREEN, READY_TIMEOUT),
        "TUI did not enter alternate screen within {:?}; output:\n{}",
        READY_TIMEOUT,
        String::from_utf8_lossy(tui.output())
    );
}

fn send_and_expect(tui: &mut PtyTui, input: &[u8], marker: &[u8], context: &str) {
    let offset = tui.output().len();
    tui.write_all(input);
    assert!(
        tui.wait_for_output_since(offset, marker, READY_TIMEOUT),
        "expected {context} marker {:?} after sending {:?}; new output:\n{}",
        String::from_utf8_lossy(marker),
        String::from_utf8_lossy(input),
        String::from_utf8_lossy(&tui.output()[offset..])
    );
}

fn assert_pty_run_exited_cleanly(result: PtyRunResult) -> Option<(Vec<u8>, AltScreenBounds)> {
    match result {
        PtyRunResult::Skipped(reason) => {
            report_conditional_skip(
                PTY_SKIP_PREFIX,
                &reason,
                "Runtime harness tests cover TUI shutdown behavior without a platform PTY.",
            );
            None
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
            let bounds = assert_terminal_lifecycle_sequences(&output);
            Some((output, bounds))
        }
    }
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}

mod error_classification_tests {
    use super::common::pty::{
        PtyRunResult, PtySpawnError, PtyUnavailable,
        error_classification::{
            closed_pty_eio_raw_os_error, is_closed_pty_error,
            is_closed_pty_raw_os_error_with_mapping,
        },
    };
    use super::io;

    #[test]
    fn closed_pty_error_classification_accepts_expected_terminal_close_errors() {
        for kind in [
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::ConnectionReset,
        ] {
            let error = io::Error::new(kind, "terminal closed");

            assert!(
                is_closed_pty_error(&error),
                "{kind:?} should be treated as an expected closed-PTY read"
            );
        }
    }

    #[test]
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "solaris"
    ))]
    fn closed_pty_eio_mapping_is_available_for_supported_targets() {
        let mapped_error = closed_pty_eio_raw_os_error()
            .expect("supported Unix-like targets should expose libc::EIO");

        assert_eq!(mapped_error, libc::EIO);
        assert_eq!(
            io::Error::from_raw_os_error(libc::EIO).raw_os_error(),
            Some(libc::EIO)
        );
    }

    #[test]
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "solaris"
    ))]
    fn closed_pty_error_classification_accepts_supported_unix_eio() {
        let error = io::Error::from_raw_os_error(libc::EIO);

        assert!(
            is_closed_pty_error(&error),
            "supported Unix libc::EIO should be treated as an expected closed-PTY read"
        );
    }

    #[test]
    fn closed_pty_error_classification_rejects_windows_access_denied_semantics() {
        const WINDOWS_ERROR_ACCESS_DENIED_RAW_OS_ERROR: i32 = 5;

        assert!(
            !is_closed_pty_raw_os_error_with_mapping(
                Some(WINDOWS_ERROR_ACCESS_DENIED_RAW_OS_ERROR),
                None
            ),
            "raw OS error 5 should not be suppressed without a supported PTY EIO mapping"
        );
    }

    #[test]
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "illumos",
        target_os = "solaris"
    )))]
    fn closed_pty_error_classification_rejects_raw_error_5_without_supported_mapping() {
        const WINDOWS_ERROR_ACCESS_DENIED_RAW_OS_ERROR: i32 = 5;

        let error = io::Error::from_raw_os_error(WINDOWS_ERROR_ACCESS_DENIED_RAW_OS_ERROR);

        assert!(
            !is_closed_pty_error(&error),
            "raw OS error 5 should not be suppressed without a supported PTY EIO mapping"
        );
    }

    #[test]
    fn closed_pty_error_classification_rejects_unexpected_read_errors() {
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::InvalidData,
            io::ErrorKind::TimedOut,
        ] {
            let error = io::Error::new(kind, "unexpected reader failure");

            assert!(
                !is_closed_pty_error(&error),
                "{kind:?} should be retained as an unexpected PTY read error"
            );
        }
    }

    #[test]
    fn spawn_error_display_distinguishes_unavailable_from_infrastructure() {
        let unavailable = PtySpawnError::Unavailable(PtyUnavailable::new("openpty failed"));
        let infrastructure = PtySpawnError::Infrastructure("missing binary path".to_string());

        assert_eq!(
            unavailable.to_string(),
            "PTY support unavailable: openpty failed"
        );
        assert_eq!(
            infrastructure.to_string(),
            "PTY test infrastructure error: missing binary path"
        );
    }

    #[test]
    fn spawn_error_variants_support_branching_without_string_matching() {
        let unavailable = PtySpawnError::Unavailable(PtyUnavailable::new("openpty failed"));
        let infrastructure = PtySpawnError::Infrastructure("missing binary path".to_string());

        assert!(matches!(unavailable, PtySpawnError::Unavailable(_)));
        assert!(matches!(infrastructure, PtySpawnError::Infrastructure(_)));
    }

    #[test]
    fn skipped_run_result_only_carries_unavailable_pty_support() {
        let result = PtyRunResult::Skipped(PtyUnavailable::new("openpty failed"));

        match result {
            PtyRunResult::Skipped(reason) => {
                assert_eq!(
                    reason.to_string(),
                    "PTY support unavailable: openpty failed"
                );
            }
            PtyRunResult::Completed { .. } => {
                panic!("test constructed a skipped PTY result");
            }
        }
    }
}
