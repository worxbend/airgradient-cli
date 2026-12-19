//! Shared PTY harness for interactive TUI integration tests.
//!
//! Spawns the compiled `airgradient-cli` binary inside a pseudo-terminal,
//! streams output without blocking the child, waits on rendered markers, and
//! verifies alternate-screen/mouse/cursor teardown sequences. Unit tests for
//! [`error_classification`] live in `tests/tui_pty/error_classification.rs` so
//! they execute once rather than once per integration-test crate that includes
//! `mod common`.

pub mod error_classification;
mod sequences;
mod types;

#[allow(unused_imports)]
pub use self::{
    sequences::{
        AltScreenBounds, ENTER_ALT_SCREEN, assert_terminal_lifecycle_sequences, find_subslice,
    },
    types::{
        PtyExitOutput, PtyRunResult, PtySpawnError, PtyUnavailable, compiled_binary_path,
        report_conditional_skip,
    },
};

use std::{
    io::{self, Read, Write},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use portable_pty::{Child, CommandBuilder, ExitStatus, MasterPty, PtySize, native_pty_system};

use self::{
    error_classification::is_closed_pty_error, sequences::has_subslice_since, types::PtyReadError,
};

const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

/// Default PTY geometry: 80x28 keeps the compact layout (< 112 cols) while
/// giving the metric grid 3 full unclipped 4-row cards (including 1-row
/// gutters) so AQI, CO2, and PM2.5 values all render.
pub const DEFAULT_PTY_SIZE: PtySize = PtySize {
    rows: 28,
    cols: 80,
    pixel_width: 0,
    pixel_height: 0,
};

pub struct PtyTui {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    output_rx: mpsc::Receiver<PtyOutputEvent>,
    output: Vec<u8>,
    output_read_error: Option<PtyReadError>,
    exited: bool,
}

impl PtyTui {
    pub fn spawn_with_env(args: &[&str], env_vars: &[(&str, &str)]) -> Result<Self, PtySpawnError> {
        Self::spawn_with_env_and_size(args, env_vars, DEFAULT_PTY_SIZE)
    }

    pub fn spawn_with_env_and_size(
        args: &[&str],
        env_vars: &[(&str, &str)],
        size: PtySize,
    ) -> Result<Self, PtySpawnError> {
        let binary = compiled_binary_path()?;
        let mut command = CommandBuilder::new(&binary);
        command.args(args);
        Self::spawn_command_with_size(command, env_vars, size)
    }

    #[allow(dead_code)]
    pub fn spawn_command(
        command: CommandBuilder,
        env_vars: &[(&str, &str)],
    ) -> Result<Self, PtySpawnError> {
        Self::spawn_command_with_size(command, env_vars, DEFAULT_PTY_SIZE)
    }

    pub fn spawn_command_with_size(
        mut command: CommandBuilder,
        env_vars: &[(&str, &str)],
        size: PtySize,
    ) -> Result<Self, PtySpawnError> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(size).map_err(|error| {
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

        // Spawn the reader thread only after the child process exists so a
        // spawn failure never leaks a blocked reader thread.
        let (output_tx, output_rx) = mpsc::channel();
        thread::spawn(move || read_pty_output(reader, output_tx));

        Ok(Self {
            child,
            master: pair.master,
            writer,
            output_rx,
            output: Vec::new(),
            output_read_error: None,
            exited: false,
        })
    }

    pub fn spawn_or_skip(args: &[&str], context: &str) -> Result<Self, PtyUnavailable> {
        Self::spawn_or_skip_with_env(args, &[], context)
    }

    #[allow(dead_code)]
    pub fn spawn_or_skip_with_size(
        args: &[&str],
        size: PtySize,
        context: &str,
    ) -> Result<Self, PtyUnavailable> {
        unwrap_spawn_or_skip(Self::spawn_with_env_and_size(args, &[], size), context)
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

    #[allow(dead_code)]
    pub fn resize(&self, rows: u16, cols: u16) {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("PTY resize should succeed");
    }

    #[allow(dead_code)]
    pub fn child_pid(&self) -> Option<u32> {
        self.child.process_id()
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

    pub fn wait_for_exit(mut self, timeout: Duration) -> PtyExitOutput {
        let started = Instant::now();

        loop {
            self.drain_output();

            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exited = true;
                    self.drain_output_for(OUTPUT_DRAIN_TIMEOUT);
                    self.panic_on_output_read_error(Some(&status));
                    return PtyExitOutput {
                        status,
                        output: std::mem::take(&mut self.output),
                    };
                }
                Ok(None) if self.output_read_error.is_some() => {
                    let _ = self.child.kill();
                    let child_status = self.child.wait();
                    self.exited = child_status.is_ok();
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
                    self.exited = child_status.is_ok();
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
        if self.exited {
            return;
        }
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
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
