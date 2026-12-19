//! Interactive pseudo-terminal integration tests for `--tui`.
//!
//! Drives the compiled `airgradient-cli` binary through a real PTY, waiting
//! for rendered markers before sending follow-up keys so broken bindings
//! cannot pass by falling through to the dashboard's `q` handler.

#[path = "../common/mod.rs"]
mod common;
mod error_classification;
mod navigation;
mod persistence_and_mono;
mod tracing;

use std::{path::Path, time::Duration};

use common::pty::{
    AltScreenBounds, ENTER_ALT_SCREEN, PtyExitOutput, PtyRunResult, PtyTui,
    assert_terminal_lifecycle_sequences, report_conditional_skip,
};
use tempfile::tempdir;

const NON_TTY_ERROR: &str = "TUI requires an interactive terminal";
const PTY_SKIP_PREFIX: &str = "conditional PTY smoke coverage skipped";
pub(crate) const READY_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const EXIT_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn drive_tui_in_pty(exercise: impl FnOnce(&mut PtyTui)) -> PtyRunResult {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let mut tui = match PtyTui::spawn_or_skip(&args, "starting TUI smoke test") {
        Ok(tui) => tui,
        Err(reason) => return PtyRunResult::Skipped(reason),
    };

    wait_for_alt_screen(&mut tui);
    exercise(&mut tui);
    PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
}

pub(crate) fn wait_for_alt_screen(tui: &mut PtyTui) {
    assert!(
        tui.wait_for_output(ENTER_ALT_SCREEN, READY_TIMEOUT),
        "TUI did not enter alternate screen within {:?}; output:\n{}",
        READY_TIMEOUT,
        String::from_utf8_lossy(tui.output())
    );
}

pub(crate) fn send_and_expect(tui: &mut PtyTui, input: &[u8], marker: &[u8], context: &str) {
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

pub(crate) fn assert_pty_run_exited_cleanly(
    result: PtyRunResult,
) -> Option<(Vec<u8>, AltScreenBounds)> {
    match result {
        PtyRunResult::Skipped(reason) => {
            report_conditional_skip(
                PTY_SKIP_PREFIX,
                &reason,
                "Runtime harness tests cover TUI shutdown behavior without a platform PTY.",
            );
            None
        }
        PtyRunResult::Completed(PtyExitOutput { status, output }) => {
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

pub(crate) fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
