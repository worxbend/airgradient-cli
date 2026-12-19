//! Process termination signal handling for the TUI runtime.
//!
//! Owns registering Unix termination signals (`SIGTERM`, `SIGHUP`, `SIGINT`)
//! and exposing a cancel-safe, latched [`ShutdownSignal`] seam that the splash
//! screen and event loop race against blocking terminal input. Terminal
//! restoration, fetch cancellation, and history flushing stay in the caller so
//! signal-driven exits follow the exact same teardown path as pressing `q`.

use std::future;

#[cfg(test)]
use tokio::sync::watch;

/// Latched, cancel-safe shutdown trigger raced against terminal input polls.
pub(super) struct ShutdownSignal {
    inner: ShutdownSignalInner,
}

enum ShutdownSignalInner {
    #[cfg(unix)]
    Unix(UnixSignals),
    #[cfg(test)]
    Manual(watch::Receiver<bool>),
    #[cfg(any(not(unix), test))]
    Never,
}

#[cfg(unix)]
struct UnixSignals {
    sigterm: Option<tokio::signal::unix::Signal>,
    sighup: Option<tokio::signal::unix::Signal>,
    sigint: Option<tokio::signal::unix::Signal>,
    triggered: bool,
}

#[cfg(unix)]
impl UnixSignals {
    fn install() -> Self {
        Self {
            sigterm: register_unix_signal(tokio::signal::unix::SignalKind::terminate(), "SIGTERM"),
            sighup: register_unix_signal(tokio::signal::unix::SignalKind::hangup(), "SIGHUP"),
            sigint: register_unix_signal(tokio::signal::unix::SignalKind::interrupt(), "SIGINT"),
            triggered: false,
        }
    }

    async fn wait(&mut self) {
        if self.triggered {
            return;
        }

        tokio::select! {
            () = recv_optional(&mut self.sigterm) => {}
            () = recv_optional(&mut self.sighup) => {}
            () = recv_optional(&mut self.sigint) => {}
        }

        self.triggered = true;
    }
}

#[cfg(unix)]
fn register_unix_signal(
    kind: tokio::signal::unix::SignalKind,
    name: &'static str,
) -> Option<tokio::signal::unix::Signal> {
    match tokio::signal::unix::signal(kind) {
        Ok(stream) => Some(stream),
        Err(error) => {
            tracing::warn!(
                signal = name,
                error = %error,
                "failed to register Unix termination signal handler"
            );
            None
        }
    }
}

#[cfg(unix)]
async fn recv_optional(signal: &mut Option<tokio::signal::unix::Signal>) {
    match signal {
        Some(stream) => {
            // `recv` returns `None` only when the signal driver has shut down;
            // stay pending rather than fabricating a spurious termination.
            if stream.recv().await.is_none() {
                future::pending::<()>().await;
            }
        }
        None => future::pending::<()>().await,
    }
}

impl ShutdownSignal {
    /// Installs OS termination signal handlers (`SIGTERM`, `SIGHUP`, `SIGINT`
    /// on Unix). Registration failures log a warning rather than blocking TUI
    /// launch.
    pub(super) fn install() -> Self {
        #[cfg(unix)]
        {
            Self {
                inner: ShutdownSignalInner::Unix(UnixSignals::install()),
            }
        }
        #[cfg(not(unix))]
        {
            Self::never()
        }
    }

    #[cfg(any(not(unix), test))]
    pub(super) fn never() -> Self {
        Self {
            inner: ShutdownSignalInner::Never,
        }
    }

    #[cfg(test)]
    pub(super) fn manual() -> (ShutdownTrigger, Self) {
        let (tx, rx) = watch::channel(false);
        (
            ShutdownTrigger { tx },
            Self {
                inner: ShutdownSignalInner::Manual(rx),
            },
        )
    }

    /// Resolves once a termination signal has been received. Safe to drop and
    /// re-poll across `tokio::select!` iterations without losing a signal.
    pub(super) async fn wait(&mut self) {
        match &mut self.inner {
            #[cfg(unix)]
            ShutdownSignalInner::Unix(unix) => unix.wait().await,
            #[cfg(test)]
            ShutdownSignalInner::Manual(rx) => wait_manual(rx).await,
            #[cfg(any(not(unix), test))]
            ShutdownSignalInner::Never => future::pending::<()>().await,
        }
    }

    /// Returns whether a termination signal is already pending without waiting.
    pub(super) async fn is_triggered(&mut self) -> bool {
        tokio::select! {
            biased;
            () = self.wait() => true,
            () = future::ready(()) => false,
        }
    }
}

#[cfg(test)]
async fn wait_manual(rx: &mut watch::Receiver<bool>) {
    // Dropping the sender without calling `trigger` must never masquerade as
    // a termination signal.
    if rx.wait_for(|&triggered| triggered).await.is_err() {
        future::pending::<()>().await;
    }
}

#[cfg(test)]
#[derive(Clone)]
pub(super) struct ShutdownTrigger {
    tx: watch::Sender<bool>,
}

#[cfg(test)]
impl ShutdownTrigger {
    pub(super) fn trigger(&self) {
        let _ = self.tx.send(true);
    }
}
