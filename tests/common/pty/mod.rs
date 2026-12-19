//! Shared PTY harness for interactive TUI integration tests.
//!
//! Spawns the compiled `airgradient-cli` binary inside a pseudo-terminal,
//! streams output without blocking the child, waits on rendered markers, and
//! verifies alternate-screen/mouse/cursor teardown sequences. Unit tests for
//! [`error_classification`] live in `tests/tui_pty.rs` so they execute once
//! rather than once per integration-test crate that includes `mod common`.

pub mod error_classification;

use std::{
    fmt, fs,
    io::{self, Read, Write},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize, native_pty_system};

use self::error_classification::is_closed_pty_error;

const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);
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

pub enum PtyRunResult {
    Skipped(PtyUnavailable),
    Completed { status: ExitStatus, output: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyUnavailable {
    detail: String,
}

impl PtyUnavailable {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

impl fmt::Display for PtyUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PTY support unavailable: {}", self.detail)
    }
}

impl std::error::Error for PtyUnavailable {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtySpawnError {
    Unavailable(PtyUnavailable),
    Infrastructure(String),
}

impl fmt::Display for PtySpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(formatter, "{reason}"),
            Self::Infrastructure(detail) => {
                write!(formatter, "PTY test infrastructure error: {detail}")
            }
        }
    }
}

impl std::error::Error for PtySpawnError {}

pub struct PtyTui {
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    output_rx: mpsc::Receiver<PtyOutputEvent>,
    output: Vec<u8>,
    output_read_error: Option<PtyReadError>,
}

impl PtyTui {
    pub fn spawn_with_env(args: &[&str], env_vars: &[(&str, &str)]) -> Result<Self, PtySpawnError> {
        let binary = compiled_binary_path()?;
        let mut command = CommandBuilder::new(&binary);
        command.args(args);
        Self::spawn_command(command, env_vars)
    }

    pub fn spawn_command(
        mut command: CommandBuilder,
        env_vars: &[(&str, &str)],
    ) -> Result<Self, PtySpawnError> {
        let pty_system = native_pty_system();
        // 80x28 keeps the compact layout (< 112 cols) while giving the metric
        // grid 3 full unclipped 4-row cards (including 1-row gutters) so AQI,
        // CO2, and PM2.5 values all render.
        let pair = pty_system
            .openpty(PtySize {
                rows: 28,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| {
                PtySpawnError::Unavailable(PtyUnavailable::new(format!(
                    "failed to open a pseudo-terminal for TUI integration tests: {error}"
                )))
            })?;

        let reader = pair.master.try_clone_reader().map_err(|error| {
            PtySpawnError::Infrastructure(format!("failed to clone PTY reader: {error}"))
        })?;
        let writer = pair.master.take_writer().map_err(|error| {
            PtySpawnError::Infrastructure(format!("failed to open PTY writer: {error}"))
        })?;

        let (output_tx, output_rx) = mpsc::channel();
        thread::spawn(move || read_pty_output(reader, output_tx));

        command.env("TERM", "xterm-256color");
        command.env("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS", "1000");
        // Keep test runs from polluting `~/.local/share/airgradient-cli/history.jsonl`.
        command.env("AIRGRADIENT_CLI_NO_HISTORY", "1");
        for (name, value) in env_vars {
            command.env(name, value);
        }

        let child = pair.slave.spawn_command(command).map_err(|error| {
            PtySpawnError::Infrastructure(format!("failed to spawn command in PTY: {error}"))
        })?;
        drop(pair.slave);

        Ok(Self {
            child,
            writer,
            output_rx,
            output: Vec::new(),
            output_read_error: None,
        })
    }

    pub fn spawn_or_skip(args: &[&str], context: &str) -> Result<Self, PtyUnavailable> {
        Self::spawn_or_skip_with_env(args, &[], context)
    }

    pub fn spawn_or_skip_with_env(
        args: &[&str],
        env_vars: &[(&str, &str)],
        context: &str,
    ) -> Result<Self, PtyUnavailable> {
        unwrap_spawn_or_skip(Self::spawn_with_env(args, env_vars), context)
    }

    #[allow(dead_code)]
    pub fn spawn_command_or_skip(
        command: CommandBuilder,
        env_vars: &[(&str, &str)],
        context: &str,
    ) -> Result<Self, PtyUnavailable> {
        unwrap_spawn_or_skip(Self::spawn_command(command, env_vars), context)
    }

    pub fn press_q(&mut self) {
        self.write_all(b"q");
    }

    pub fn write_all(&mut self, bytes: &[u8]) {
        self.writer
            .write_all(bytes)
            .expect("input should be written to PTY");
        self.writer.flush().expect("input should be flushed to PTY");
    }

    /// Waits until `needle` appears anywhere in the captured PTY output.
    pub fn wait_for_output(&mut self, needle: &[u8], timeout: Duration) -> bool {
        self.wait_for_output_since(0, needle, timeout)
    }

    /// Waits until `needle` appears in the captured PTY output at or after
    /// `start_offset`, returning `false` if `timeout` elapses or the reader
    /// closes first.
    pub fn wait_for_output_since(
        &mut self,
        start_offset: usize,
        needle: &[u8],
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;

        loop {
            self.drain_output();
            if self.output_read_error.is_some() {
                self.panic_on_output_read_error(None);
            }
            if has_subslice_since(&self.output, start_offset, needle) {
                return true;
            }

            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            match self
                .output_rx
                .recv_timeout(remaining.min(Duration::from_millis(25)))
            {
                Ok(event) => self.record_output_event(event),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.drain_output();
                    return has_subslice_since(&self.output, start_offset, needle);
                }
            }
        }
    }

    pub fn output(&self) -> &[u8] {
        &self.output
    }

    pub fn wait_for_exit(&mut self, timeout: Duration) -> PtyRunResult {
        let started = Instant::now();

        loop {
            self.drain_output();

            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.drain_output_for(OUTPUT_DRAIN_TIMEOUT);
                    self.panic_on_output_read_error(Some(&status));
                    return PtyRunResult::Completed {
                        status,
                        output: self.output.clone(),
                    };
                }
                Ok(None) if self.output_read_error.is_some() => {
                    let _ = self.child.kill();
                    let child_status = self.child.wait();
                    self.drain_output_for(OUTPUT_DRAIN_TIMEOUT);
                    self.panic_on_output_read_error_with_child_status(format_cleanup_child_status(
                        child_status.as_ref(),
                    ));
                }
                Ok(None) if started.elapsed() < timeout => {
                    thread::sleep(Duration::from_millis(25));
                }
                Ok(None) => {
                    let _ = self.child.kill();
                    let child_status = self.child.wait();
                    self.drain_output_for(OUTPUT_DRAIN_TIMEOUT);
                    let read_error = self.output_read_error.as_ref().map(|error| {
                        format!(
                            "\nPTY output reader failed before timeout cleanup completed: {error}"
                        )
                    });
                    let child_status = format_cleanup_child_status(child_status.as_ref());
                    panic!(
                        "TUI process did not exit within {:?}; child status after cleanup: {}; output:\n{}{}",
                        timeout,
                        child_status,
                        String::from_utf8_lossy(&self.output),
                        read_error.as_deref().unwrap_or("")
                    );
                }
                Err(error) => panic!(
                    "failed to poll TUI child status: {error}; output read error: {}; output:\n{}",
                    self.output_read_error
                        .as_ref()
                        .map_or_else(|| "none".to_string(), ToString::to_string),
                    String::from_utf8_lossy(&self.output)
                ),
            }
        }
    }

    fn drain_output(&mut self) {
        while let Ok(event) = self.output_rx.try_recv() {
            self.record_output_event(event);
        }
    }

    fn drain_output_for(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;

        while Instant::now() < deadline {
            match self.output_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(event) => self.record_output_event(event),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        self.drain_output();
    }

    fn record_output_event(&mut self, event: PtyOutputEvent) {
        match event {
            PtyOutputEvent::Chunk(chunk) => self.output.extend_from_slice(&chunk),
            PtyOutputEvent::ReadError(error) => {
                self.output_read_error.get_or_insert(error);
            }
        }
    }

    fn panic_on_output_read_error(&self, child_status: Option<&ExitStatus>) {
        if self.output_read_error.is_some() {
            self.panic_on_output_read_error_with_child_status(format_child_status(child_status));
        }
    }

    fn panic_on_output_read_error_with_child_status(&self, child_status: String) -> ! {
        let read_error = self
            .output_read_error
            .as_ref()
            .expect("read error should be present before panicking");
        panic!(
            "PTY output reader failed unexpectedly: {read_error}; child status: {}; output:\n{}",
            child_status,
            String::from_utf8_lossy(&self.output)
        );
    }
}

impl Drop for PtyTui {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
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

pub fn report_conditional_skip(prefix: &str, reason: &dyn fmt::Display, coverage: &str) {
    eprintln!("{prefix}: {reason}. {coverage}");
}

fn has_subslice_since(haystack: &[u8], start_offset: usize, needle: &[u8]) -> bool {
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

fn unwrap_spawn_or_skip(
    result: Result<PtyTui, PtySpawnError>,
    context: &str,
) -> Result<PtyTui, PtyUnavailable> {
    match result {
        Ok(tui) => Ok(tui),
        Err(PtySpawnError::Unavailable(reason)) => Err(reason),
        Err(PtySpawnError::Infrastructure(reason)) => {
            panic!("PTY test infrastructure failed while {context}: {reason}")
        }
    }
}

pub fn compiled_binary_path() -> Result<PathBuf, PtySpawnError> {
    let Some(binary) = std::env::var_os("CARGO_BIN_EXE_airgradient-cli") else {
        return Err(PtySpawnError::Infrastructure(
            "CARGO_BIN_EXE_airgradient-cli is not set; run this helper from Cargo integration tests so Cargo provides the compiled binary path".to_string(),
        ));
    };

    if binary.is_empty() {
        return Err(PtySpawnError::Infrastructure(
            "CARGO_BIN_EXE_airgradient-cli is set to an empty path".to_string(),
        ));
    }

    let binary = PathBuf::from(binary);
    let metadata = fs::metadata(&binary).map_err(|error| {
        PtySpawnError::Infrastructure(format!(
            "CARGO_BIN_EXE_airgradient-cli points to {}, but it could not be inspected: {error}",
            binary.display()
        ))
    })?;

    if !metadata.is_file() {
        return Err(PtySpawnError::Infrastructure(format!(
            "CARGO_BIN_EXE_airgradient-cli points to {}, but that path is not a file",
            binary.display()
        )));
    }

    Ok(binary)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PtyReadError {
    kind: io::ErrorKind,
    raw_os_error: Option<i32>,
    message: String,
}

impl From<io::Error> for PtyReadError {
    fn from(error: io::Error) -> Self {
        Self {
            kind: error.kind(),
            raw_os_error: error.raw_os_error(),
            message: error.to_string(),
        }
    }
}

impl fmt::Display for PtyReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.raw_os_error {
            Some(raw_os_error) => write!(
                formatter,
                "{} (kind: {:?}, raw OS error: {})",
                self.message, self.kind, raw_os_error
            ),
            None => write!(formatter, "{} (kind: {:?})", self.message, self.kind),
        }
    }
}

enum PtyOutputEvent {
    Chunk(Vec<u8>),
    ReadError(PtyReadError),
}

fn read_pty_output(mut reader: Box<dyn Read + Send>, output_tx: mpsc::Sender<PtyOutputEvent>) {
    let mut buffer = [0; 4096];

    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(bytes_read) => {
                if output_tx
                    .send(PtyOutputEvent::Chunk(buffer[..bytes_read].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
            Err(error) if is_closed_pty_error(&error) => break,
            Err(error) => {
                let _ = output_tx.send(PtyOutputEvent::ReadError(error.into()));
                break;
            }
        }
    }
}

fn format_child_status(child_status: Option<&ExitStatus>) -> String {
    child_status.map_or_else(|| "unavailable".to_string(), ToString::to_string)
}

fn format_cleanup_child_status(child_status: Result<&ExitStatus, &io::Error>) -> String {
    match child_status {
        Ok(status) => status.to_string(),
        Err(error) => format!("unavailable after cleanup failed: {error}"),
    }
}
