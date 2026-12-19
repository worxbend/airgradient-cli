//! Unit tests for the shared PTY error classification and HTTP test harness.
//!
//! Hosted in one integration-test crate so these checks run once per workspace
//! test run rather than once per crate that includes `tests/common`.

use std::{
    io::{self, Write},
    net::{Shutdown, TcpStream},
    time::Duration,
};

use crate::common::{
    http_server::{ServerResponse, TestServer},
    pty::{
        PtyRunResult, PtySpawnError, PtyUnavailable,
        error_classification::{
            closed_pty_eio_raw_os_error, is_closed_pty_error,
            is_closed_pty_raw_os_error_with_mapping,
        },
    },
};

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
    let mapped_error =
        closed_pty_eio_raw_os_error().expect("supported Unix-like targets should expose libc::EIO");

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
        PtyRunResult::Completed(_) => {
            panic!("test constructed a skipped PTY result");
        }
    }
}

#[test]
fn test_server_ignores_empty_eof_connections_without_recording_empty_path() {
    let server = TestServer::start(ServerResponse::Success).expect("local server should start");
    let empty_stream = TcpStream::connect(server.addr()).expect("TCP connect should succeed");
    drop(empty_stream);

    // Send a real follow-up request on the single-threaded accept loop as a
    // happens-before barrier so the closed EOF connection is guaranteed to have
    // been accepted and ignored before asserting on recorded paths.
    let mut probe_stream =
        TcpStream::connect(server.addr()).expect("follow-up TCP connect should succeed");
    probe_stream
        .write_all(b"GET /measures/current HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .expect("probe request should write");
    probe_stream.flush().expect("probe request should flush");
    let _ = probe_stream.shutdown(Shutdown::Write);

    assert!(
        server.wait_for_current_count(1, Duration::from_secs(2)),
        "follow-up request was not observed; recorded paths: {:?}",
        server.paths()
    );
    assert_eq!(
        server.paths(),
        vec!["/measures/current".to_owned()],
        "EOF connection should not record an empty path before the follow-up request"
    );
    assert_eq!(server.current_count(), 1);
}
