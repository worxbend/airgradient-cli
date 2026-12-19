//! What the loop does when the terminal or a fetch fails: cancellation of
//! in-flight work, error context that survives unwinding, and cleanup.

use std::{error::Error as StdError, io};

use super::*;

#[tokio::test]
async fn quit_while_fetch_is_pending_requests_cancellation() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = HarnessFetcher::pending_then([None]);
    let mut app = app(Some(configured_url()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls.len(), 1);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(terminal.calls.last(), Some(&RuntimeCall::Cleanup));
    assert_eq!(app.current_snapshot, None);
    assert!(!app.is_fetching);
}

#[tokio::test]
async fn quit_while_spawned_fetch_is_pending_observes_cancellation() {
    let mut terminal = HarnessTerminal::with_quit();
    let mut fetcher = SpawnedPendingFetcher::default();
    let mut app = app(Some(configured_url()));

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("runtime should quit cleanly");

    assert_eq!(fetcher.calls.len(), 1);
    assert!(fetcher.active_handle.is_none());
    assert!(fetcher.cancellation_observed);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn draw_failure_cancels_pending_fetch() {
    let mut terminal = HarnessTerminal::with_quit().fail_draw("draw failed");
    let mut fetcher = HarnessFetcher::pending_then([None]);
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("draw failure should be returned");

    assert_eq!(terminal_error_message(&error), "draw failed");
    assert_eq!(fetcher.calls.len(), 1);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(app.current_snapshot, None);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn draw_failure_retains_panicked_fetch_context_from_cancellation() {
    let mut terminal = HarnessTerminal::with_quit().fail_draw("draw failed");
    let mut fetcher = HarnessFetcher::pending_then([None]).fail_cancel("fetch task exploded");
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("draw failure should retain fetch cancellation context");

    assert_eq!(terminal_error_message(&error), "draw failed");
    assert_eq!(
        secondary_error_message(&error).as_deref(),
        Some("background fetch task failed: fetch task exploded")
    );
    assert_eq!(fetcher.canceled_fetches, 1);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn poll_failure_cancels_pending_fetch() {
    let mut terminal = HarnessTerminal::with_events([]).fail_poll("poll failed");
    let mut fetcher = HarnessFetcher::pending_then([None]);
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("poll failure should be returned");

    assert_eq!(terminal_error_message(&error), "poll failed");
    assert_eq!(fetcher.calls.len(), 1);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(app.current_snapshot, None);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn poll_failure_retains_fetch_cancellation_failure_context() {
    let mut terminal = HarnessTerminal::with_events([]).fail_poll("poll failed");
    let mut fetcher = HarnessFetcher::pending_then([None]).fail_cancel("fetch cancellation failed");
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("poll failure should retain fetch cancellation context");

    assert_eq!(terminal_error_message(&error), "poll failed");
    assert_eq!(
        secondary_error_message(&error).as_deref(),
        Some("background fetch task failed: fetch cancellation failed")
    );
    assert_eq!(fetcher.canceled_fetches, 1);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn read_failure_cancels_pending_fetch() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).fail_read("read failed");
    let mut fetcher = HarnessFetcher::pending_then([None]);
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("read failure should be returned");

    assert_eq!(terminal_error_message(&error), "read failed");
    assert_eq!(fetcher.calls.len(), 1);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(app.current_snapshot, None);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn read_failure_retains_fetch_cancellation_failure_context() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).fail_read("read failed");
    let mut fetcher = HarnessFetcher::pending_then([None]).fail_cancel("fetch cancellation failed");
    let mut app = app(Some(configured_url()));

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("read failure should retain fetch cancellation context");

    assert_eq!(terminal_error_message(&error), "read failed");
    assert_eq!(
        secondary_error_message(&error).as_deref(),
        Some("background fetch task failed: fetch cancellation failed")
    );
    assert_eq!(fetcher.canceled_fetches, 1);
    assert!(!app.is_fetching);
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_runs_after_draw_failure() {
    let mut terminal = HarnessTerminal::with_quit().fail_draw("draw failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("draw failure should be returned");

    assert_eq!(terminal_error_message(&error), "draw failed");
    assert_eq!(
        terminal.calls,
        [RuntimeCall::Enter, RuntimeCall::Draw, RuntimeCall::Cleanup]
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_failure_context_is_retained_after_draw_failure() {
    let mut terminal = HarnessTerminal::with_quit()
        .fail_draw("draw failed")
        .fail_cleanup("cleanup failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("draw failure should be returned with cleanup context");

    assert_eq!(terminal_error_message(&error), "draw failed");
    assert_eq!(
        cleanup_error_message(&error).as_deref(),
        Some("cleanup failed")
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_runs_after_poll_failure() {
    let mut terminal = HarnessTerminal::with_events([]).fail_poll("poll failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("poll failure should be returned");

    assert_eq!(terminal_error_message(&error), "poll failed");
    assert_eq!(
        terminal.calls,
        [
            RuntimeCall::Enter,
            RuntimeCall::Draw,
            RuntimeCall::Poll,
            RuntimeCall::Cleanup,
        ]
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_failure_context_is_retained_after_poll_failure() {
    let mut terminal = HarnessTerminal::with_events([])
        .fail_poll("poll failed")
        .fail_cleanup("cleanup failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("poll failure should be returned with cleanup context");

    assert_eq!(terminal_error_message(&error), "poll failed");
    assert_eq!(
        cleanup_error_message(&error).as_deref(),
        Some("cleanup failed")
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_runs_after_read_failure() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit]).fail_read("read failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("read failure should be returned");

    assert_eq!(terminal_error_message(&error), "read failed");
    assert_eq!(
        terminal.calls,
        [
            RuntimeCall::Enter,
            RuntimeCall::Draw,
            RuntimeCall::Poll,
            RuntimeCall::Read,
            RuntimeCall::Cleanup,
        ]
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_failure_context_is_retained_after_read_failure() {
    let mut terminal = HarnessTerminal::with_events([RuntimeEvent::Quit])
        .fail_read("read failed")
        .fail_cleanup("cleanup failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("read failure should be returned with cleanup context");

    assert_eq!(terminal_error_message(&error), "read failed");
    assert_eq!(
        cleanup_error_message(&error).as_deref(),
        Some("cleanup failed")
    );
    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn cleanup_failure_is_returned_after_clean_loop() {
    let mut terminal = HarnessTerminal::with_quit().fail_cleanup("cleanup failed");
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    let error = run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect_err("cleanup failure should be returned");

    assert_eq!(terminal_error_message(&error), "cleanup failed");
    assert!(terminal.cleanup_called);
}

#[test]
fn secondary_cleanup_and_nested_errors_preserve_primary_error_source_chain() {
    fn root_cause_message(error: &dyn StdError) -> String {
        let mut current = error;
        while let Some(source) = current.source() {
            current = source;
        }
        current.to_string()
    }

    let secondary = RuntimeError::with_secondary_failure(
        RuntimeError::Terminal(io::Error::other("primary draw io")),
        RuntimeError::FetchTask("cancel boom".to_owned()),
    );
    assert_eq!(root_cause_message(&secondary), "primary draw io");

    let cleanup = RuntimeError::with_cleanup_failure(
        RuntimeError::Terminal(io::Error::other("primary poll io")),
        RuntimeError::Terminal(io::Error::other("cleanup io")),
    );
    assert_eq!(root_cause_message(&cleanup), "primary poll io");

    let nested = RuntimeError::with_cleanup_failure(
        RuntimeError::with_secondary_failure(
            RuntimeError::Terminal(io::Error::other("primary read io")),
            RuntimeError::FetchTask("cancel boom".to_owned()),
        ),
        RuntimeError::Terminal(io::Error::other("cleanup io")),
    );
    assert_eq!(root_cause_message(&nested), "primary read io");
    let cli_error = crate::cli::CliError::from(nested);
    assert_eq!(root_cause_message(&cli_error), "primary read io");
}
