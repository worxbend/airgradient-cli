//! Result, error, and binary-discovery types for the shared PTY harness.
//!
//! Keeps typed spawn/exit/read outcomes separate from PTY process and thread
//! lifecycle management in [`super`].

use std::{fmt, fs, io, path::PathBuf};

use portable_pty::ExitStatus;

pub struct PtyExitOutput {
    pub status: ExitStatus,
    pub output: Vec<u8>,
}

pub enum PtyRunResult {
    Skipped(PtyUnavailable),
    Completed(PtyExitOutput),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PtyReadError {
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

pub fn report_conditional_skip(prefix: &str, reason: &dyn fmt::Display, coverage: &str) {
    eprintln!("{prefix}: {reason}. {coverage}");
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
