//! Real-PTY tracing isolation tests for `-vv --tui`.
//!
//! Verifies that verbose tracing never leaks onto the alternate screen and
//! writes plain (non-ANSI) records when stderr is redirected to a log file.
//! Uses the shared RAII [`TestServer`] so panics cannot leak server threads.

use std::{fs, time::Duration};

use portable_pty::CommandBuilder;
use tempfile::tempdir;

use crate::{
    EXIT_TIMEOUT, assert_pty_run_exited_cleanly,
    common::{
        http_server::{ServerResponse, TestServer},
        pty::{AltScreenBounds, PtyRunResult, PtyTui, compiled_binary_path},
    },
    path_str, wait_for_alt_screen,
};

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
    PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
}

#[cfg(unix)]
#[test]
fn very_verbose_tui_writes_plain_tracing_to_redirected_stderr_log_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let log_path = tempdir.path().join("stderr.log");
    let binary = compiled_binary_path().expect("compiled binary path should resolve");
    let server = TestServer::start(ServerResponse::Success).expect("local server should start");
    let url = server.uri();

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
    let result = match PtyTui::spawn_command_or_skip(
        command,
        &[],
        "starting -vv redirected-stderr PTY test",
    ) {
        Ok(tui) => wait_for_co2_and_quit(tui, "redirected stderr"),
        Err(reason) => PtyRunResult::Skipped(reason),
    };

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
fn very_verbose_tui_emits_no_tracing_logs_on_alternate_screen() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let server = TestServer::start(ServerResponse::Success).expect("local server should start");
    let url = server.uri();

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
    let result = match PtyTui::spawn_or_skip(&args, "starting -vv --tui clean-screen test") {
        Ok(tui) => wait_for_co2_and_quit(tui, "-vv clean screen"),
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if let Some((output, bounds)) = assert_pty_run_exited_cleanly(result) {
        assert_no_tracing_on_alt_screen(&output, bounds, "-vv --tui");
    }
}
