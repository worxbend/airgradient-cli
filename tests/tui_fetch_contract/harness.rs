//! Temp config builder and PTY execution helpers for `tui_fetch_contract`.
//!
//! Re-exports the shared RAII [`TestServer`] from `tests/common` and keeps PTY
//! lifecycle assertions and ANSI normalization out of the test cases in
//! [`super`].

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use tempfile::TempDir;

pub use crate::common::http_server::{ServerResponse, TestServer};
use crate::common::pty::{
    AltScreenBounds, PtyExitOutput, PtyRunResult, PtyTui, assert_terminal_lifecycle_sequences,
    report_conditional_skip,
};

const NON_TTY_ERROR: &str = "TUI requires an interactive terminal";
const PTY_SKIP_PREFIX: &str = "conditional PTY fetch contract coverage skipped";
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(4);
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);
pub const INTERVAL_REFRESH_TIMEOUT: Duration = Duration::from_secs(4);
pub const NO_EARLY_INTERVAL_REFRESH_OBSERVATION: Duration = Duration::from_millis(350);
pub const TEST_REFRESH_INTERVAL_MS: &str = "250";
pub const PRODUCTION_REFRESH_SECS: &str = "3600";

pub fn assert_completed_cleanly(result: PtyRunResult) -> Option<(Vec<u8>, AltScreenBounds)> {
    match result {
        PtyRunResult::Skipped(reason) => {
            report_conditional_skip(
                PTY_SKIP_PREFIX,
                &reason,
                "Runtime harness tests cover TUI fetch lifecycle behavior without a platform PTY.",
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
            assert!(
                !output.is_empty(),
                "completed PTY run produced empty output"
            );
            let bounds = assert_terminal_lifecycle_sequences(&output);
            Some((output, bounds))
        }
    }
}

pub fn run_tui_until(args: &[&str], exercise: impl FnOnce(&mut PtyTui)) -> PtyRunResult {
    let mut tui = match PtyTui::spawn_or_skip(args, "starting TUI fetch contract test") {
        Ok(tui) => tui,
        Err(reason) => return PtyRunResult::Skipped(reason),
    };

    exercise(&mut tui);
    PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
}

pub fn run_tui_until_with_env(
    args: &[&str],
    env_vars: &[(&str, &str)],
    exercise: impl FnOnce(&mut PtyTui),
) -> PtyRunResult {
    let mut tui =
        match PtyTui::spawn_or_skip_with_env(args, env_vars, "starting TUI fetch contract test") {
            Ok(tui) => tui,
            Err(reason) => return PtyRunResult::Skipped(reason),
        };

    exercise(&mut tui);
    PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
}

/// Strips ANSI CSI escape sequences (`ESC [ ... final_byte`) so assertions can
/// match adjacent rendered spans like `AQI --` without breaking on SGR color
/// switches between styled cells.
pub fn strip_ansi_csi(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut stripped = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        stripped.push(ch);
    }
    stripped
}

pub struct TestConfig {
    _dir: TempDir,
    path: PathBuf,
}

impl TestConfig {
    pub fn missing() -> Self {
        let dir = tempfile::tempdir().expect("temp config dir should be created");
        let path = dir.path().join("missing-config.json");
        Self { _dir: dir, path }
    }

    pub fn with_server_url_and_refresh(
        server_url: &str,
        refresh_interval_secs: u64,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            serde_json::json!({
                "server_url": server_url,
                "refresh_interval_secs": refresh_interval_secs,
                "notifications_enabled": true,
                "start_minimized": false
            })
            .to_string(),
        )?;
        Ok(Self { _dir: dir, path })
    }

    pub fn path_str(&self) -> &str {
        path_str(&self.path)
    }
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
