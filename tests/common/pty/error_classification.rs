//! Platform-aware classification of expected closed-PTY read errors.
//!
//! When a child process exits and its PTY slave closes, reading the master
//! produces EOF on some platforms and `EIO` on supported Unix kernels. Other
//! read errors (such as permission failures or Windows `ERROR_ACCESS_DENIED`,
//! which also uses raw code 5) must stay fatal so real test-harness bugs are
//! never hidden.

use std::io;

pub fn is_closed_pty_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    ) || is_closed_pty_raw_os_error(error.raw_os_error())
}

fn is_closed_pty_raw_os_error(raw_os_error: Option<i32>) -> bool {
    // Reading from a PTY master after the slave closes can report EIO on
    // supported Unix targets. Keep this target-scoped: on Windows, raw OS
    // error 5 means ERROR_ACCESS_DENIED and must not be classified as an
    // expected PTY close.
    is_closed_pty_raw_os_error_with_mapping(raw_os_error, closed_pty_eio_raw_os_error())
}

pub fn is_closed_pty_raw_os_error_with_mapping(
    raw_os_error: Option<i32>,
    closed_pty_eio: Option<i32>,
) -> bool {
    raw_os_error.is_some() && raw_os_error == closed_pty_eio
}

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
pub fn closed_pty_eio_raw_os_error() -> Option<i32> {
    Some(libc::EIO)
}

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
pub fn closed_pty_eio_raw_os_error() -> Option<i32> {
    None
}
