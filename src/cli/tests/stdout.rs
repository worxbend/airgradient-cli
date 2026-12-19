//! Unit tests for CLI stdout writing helpers: normal output, `BrokenPipe`
//! tolerance, and non-`BrokenPipe` write/flush error propagation.

use std::{
    error::Error,
    io::{self, Write},
};

use super::super::{CliError, write_stdout_line_to, write_stdout_to};

struct FailingWriter {
    fail_on_write: Option<io::ErrorKind>,
    fail_on_flush: Option<io::ErrorKind>,
    buffer: Vec<u8>,
}

impl FailingWriter {
    fn failing_write(kind: io::ErrorKind) -> Self {
        Self {
            fail_on_write: Some(kind),
            fail_on_flush: None,
            buffer: Vec::new(),
        }
    }

    fn failing_flush(kind: io::ErrorKind) -> Self {
        Self {
            fail_on_write: None,
            fail_on_flush: Some(kind),
            buffer: Vec::new(),
        }
    }
}

impl Write for FailingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(kind) = self.fail_on_write {
            return Err(io::Error::new(kind, "injected write failure"));
        }
        self.buffer.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(kind) = self.fail_on_flush {
            return Err(io::Error::new(kind, "injected flush failure"));
        }
        Ok(())
    }
}

#[test]
fn write_stdout_helpers_emit_expected_bytes() {
    let mut raw = Vec::new();
    write_stdout_to(&mut raw, "hello").expect("write_stdout_to succeeds");
    assert_eq!(raw, b"hello");

    let mut line = Vec::new();
    write_stdout_line_to(&mut line, "hello").expect("write_stdout_line_to succeeds");
    assert_eq!(line, b"hello\n");
}

#[test]
fn write_stdout_helpers_ignore_broken_pipe_on_write_and_flush() {
    let mut write_pipe = FailingWriter::failing_write(io::ErrorKind::BrokenPipe);
    write_stdout_to(&mut write_pipe, "payload").expect("BrokenPipe on write must return Ok");

    let mut line_write_pipe = FailingWriter::failing_write(io::ErrorKind::BrokenPipe);
    write_stdout_line_to(&mut line_write_pipe, "payload")
        .expect("BrokenPipe on line write must return Ok");

    let mut flush_pipe = FailingWriter::failing_flush(io::ErrorKind::BrokenPipe);
    write_stdout_to(&mut flush_pipe, "payload").expect("BrokenPipe on flush must return Ok");

    let mut line_flush_pipe = FailingWriter::failing_flush(io::ErrorKind::BrokenPipe);
    write_stdout_line_to(&mut line_flush_pipe, "payload")
        .expect("BrokenPipe on line flush must return Ok");
}

#[test]
fn write_stdout_helpers_surface_non_broken_pipe_errors_as_cli_error_stdout() {
    let mut write_err_writer = FailingWriter::failing_write(io::ErrorKind::PermissionDenied);
    let write_err = write_stdout_to(&mut write_err_writer, "payload")
        .expect_err("non-BrokenPipe write error must fail");
    assert!(
        matches!(
            write_err,
            CliError::Stdout(ref source) if source.kind() == io::ErrorKind::PermissionDenied
        ),
        "{write_err:?}"
    );
    assert_eq!(write_err.to_string(), "failed to write output to stdout");
    assert!(write_err.source().is_some());

    let mut flush_err_writer = FailingWriter::failing_flush(io::ErrorKind::WriteZero);
    let flush_err = write_stdout_line_to(&mut flush_err_writer, "payload")
        .expect_err("non-BrokenPipe flush error must fail");
    assert!(
        matches!(
            flush_err,
            CliError::Stdout(ref source) if source.kind() == io::ErrorKind::WriteZero
        ),
        "{flush_err:?}"
    );
}
