//! Direct unit tests for [`FetchScheduler`], [`BackgroundMeasureFetcher`], and
//! [`observe_fetch_handle`]: generation correlation, stale-completion discard,
//! error tracking cleanup, and drop-time task cancellation.

use std::time::SystemTime;

use crate::device::FetchSettings;

use super::*;

#[tokio::test]
async fn stale_generation_completion_is_discarded_while_newer_fetch_stays_in_flight() {
    let url_a = configured_url();
    let url_b = second_url();
    let mut app = app(Some(url_a.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    scheduler
        .cancel_pending_fetch(&mut app, &mut fetcher)
        .await
        .expect("cancel should succeed");

    app.configured_url = Some(url_b.clone());
    scheduler.request_refresh(&mut app, &mut fetcher);

    // Inject a late completion from generation 1 while generation 2 is active.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(1),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));

    assert_eq!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("stale completion should be discarded"),
        ApplyOutcome::default(),
    );
    assert_eq!(app.current_snapshot, None);
    assert!(app.is_fetching, "generation 2 must remain in flight");

    // Now generation 2 lands and is applied cleanly.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(later_successful_payload()),
        duration: Duration::from_millis(15),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(90),
    }));

    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("matching generation should apply")
            .applied,
    );
    assert_eq!(
        app.current_snapshot.as_ref().and_then(|s| s.aqi),
        Some(55.0)
    );
    assert!(!app.is_fetching);
}

#[tokio::test]
async fn stale_completion_after_cancellation_does_not_mutate_app() {
    let url = configured_url();
    let mut app = app(Some(url.clone()));
    let mut fetcher =
        HarnessFetcher::pending_then([None]).with_stale_after_cancel([Ok(successful_payload())]);
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    scheduler
        .cancel_pending_fetch(&mut app, &mut fetcher)
        .await
        .expect("cancellation should be observed");

    assert!(
        !scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("stale completion drain should not fail")
            .applied
    );
    assert_eq!(fetcher.calls, [url]);
    assert_eq!(fetcher.canceled_fetches, 1);
    assert_eq!(app.current_snapshot, None);
    assert_eq!(app.current_error, None);
    assert!(!app.is_fetching);
}

#[tokio::test]
async fn fetch_scheduler_clears_tracking_state_on_recv_error() {
    let url = configured_url();
    let mut app = app(Some(url.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    // Coalesce a follow-up while the first request is in flight.
    scheduler.request_refresh(&mut app, &mut fetcher);
    assert!(app.is_fetching);
    assert_eq!(fetcher.calls.len(), 1);

    fetcher
        .ready
        .push_back(Err(RuntimeError::FetchTask("worker panicked".to_owned())));

    let error = scheduler
        .apply_ready_results(&mut app, &mut fetcher, None)
        .await
        .expect_err("recv error should propagate");
    assert!(error.to_string().contains("worker panicked"));
    assert!(
        !app.is_fetching,
        "is_fetching must be cleared on recv error"
    );

    // Because in_flight and follow_up_requested were cleared, a new refresh
    // starts immediately as generation 2 and its completion does not kick off
    // a stale generation 3 follow-up.
    scheduler.request_refresh(&mut app, &mut fetcher);
    assert_eq!(
        fetcher.calls,
        vec![
            (FetchGeneration::from_raw(1), url.clone()),
            (FetchGeneration::from_raw(2), url),
        ]
    );
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));
    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("new fetch should complete cleanly")
            .applied
    );
    assert_eq!(
        fetcher.calls.len(),
        2,
        "stale follow_up_requested must not fire after a prior recv error"
    );
}

#[tokio::test]
async fn fetch_scheduler_url_mismatch_discard_clears_coalesced_follow_up() {
    let url_a = configured_url();
    let url_b = second_url();
    let mut app = app(Some(url_a.clone()));
    let mut fetcher = StampedFetcher::default();
    let mut scheduler = FetchScheduler::default();

    scheduler.request_refresh(&mut app, &mut fetcher);
    scheduler.request_refresh(&mut app, &mut fetcher); // sets follow_up_requested
    app.set_configured_url(Some(url_b.clone()));

    // Generation 1 finishes for url_a after url changed to url_b -> discarded.
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(1),
        result: Ok(successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    }));
    assert!(
        !scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("URL-mismatch completion should be discarded")
            .applied
    );
    assert!(!app.is_fetching);

    // Starting and completing a fetch for url_b must not inherit the discarded
    // follow-up from url_a.
    scheduler.request_refresh(&mut app, &mut fetcher);
    fetcher.ready.push_back(Ok(FetchCompletion {
        generation: FetchGeneration::from_raw(2),
        result: Ok(later_successful_payload()),
        duration: Duration::from_millis(10),
        completed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(90),
    }));
    assert!(
        scheduler
            .apply_ready_results(&mut app, &mut fetcher, None)
            .await
            .expect("url_b completion should apply")
            .applied
    );
    assert_eq!(
        fetcher.calls,
        vec![
            (FetchGeneration::from_raw(1), url_a),
            (FetchGeneration::from_raw(2), url_b),
        ],
        "coalesced follow-up from url_a must not trigger a spurious second fetch on url_b"
    );
}

#[tokio::test]
async fn background_measure_fetcher_aborts_active_task_on_drop() {
    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let _signal = DropSignal(Some(dropped_tx));
        std::future::pending::<FetchCompletion>().await
    });

    let client = FetchSettings::default()
        .build_client()
        .expect("default client should build");
    let fetcher = BackgroundMeasureFetcher::with_active_handle_for_test(client, handle);

    // Give the spawned task one poll so its DropSignal guard is live.
    tokio::task::yield_now().await;
    drop(fetcher);

    tokio::time::timeout(Duration::from_secs(1), dropped_rx)
        .await
        .expect("dropping BackgroundMeasureFetcher must abort its active task promptly")
        .expect("drop signal should be delivered");
}

#[tokio::test]
async fn panicked_fetch_task_is_returned_as_runtime_error_when_observed() {
    let handle = tokio::spawn(async {
        panic!("fetch task exploded");
    });

    let error = observe_fetch_handle(handle)
        .await
        .expect_err("panicked fetch task should be surfaced");

    assert!(terminal_error_message(&error).contains("fetch task exploded"));
}
