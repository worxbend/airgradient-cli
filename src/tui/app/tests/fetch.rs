//! Fetch lifecycle: what a success or a failure does to the current and
//! previous snapshots, the pending flag, and the recorded error — plus the
//! refresh-interval bounds.

use super::*;

#[test]
fn success_records_current_snapshot_and_fetch_metadata() {
    let mut app = app_with_refresh(refresh(30));
    let success_at = SystemTime::UNIX_EPOCH + Duration::from_secs(42);
    let current = snapshot(42.0, 612.0);

    app.begin_fetch();
    app.finish_fetch_success(current.clone(), Duration::from_millis(128), success_at);

    assert_eq!(app.current_snapshot, Some(current));
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.last_fetch_duration, Some(Duration::from_millis(128)));
    assert_eq!(app.last_success_at, Some(success_at));
    assert_eq!(app.current_error, None);
    assert!(!app.is_fetching);
}

#[test]
fn failure_preserves_successful_snapshots_and_records_error() {
    let mut app = app_with_refresh(refresh(30));
    let first = snapshot(40.0, 600.0);
    let second = snapshot(45.0, 625.0);
    app.finish_fetch_success(
        first.clone(),
        Duration::from_millis(90),
        SystemTime::UNIX_EPOCH,
    );
    app.finish_fetch_success(
        second.clone(),
        Duration::from_millis(100),
        SystemTime::UNIX_EPOCH + Duration::from_secs(30),
    );

    app.begin_fetch();
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));

    assert_eq!(app.current_snapshot, Some(second));
    assert_eq!(app.previous_successful_snapshot, Some(first));
    assert_eq!(app.last_fetch_duration, Some(Duration::from_millis(250)));
    assert_eq!(app.current_error.as_deref(), Some("request timed out"));
    assert!(!app.is_fetching);
}

#[test]
fn trend_baseline_is_available_after_two_successes() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(
        snapshot(40.0, 650.0),
        Duration::from_millis(50),
        SystemTime::UNIX_EPOCH,
    );
    app.finish_fetch_success(
        snapshot(55.0, 620.0),
        Duration::from_millis(60),
        SystemTime::UNIX_EPOCH + Duration::from_secs(30),
    );

    assert_eq!(
        app.trend_baseline().and_then(|snapshot| snapshot.aqi),
        Some(40.0)
    );
    let metrics = app.metrics();
    assert_eq!(metrics.aqi().trend, Trend::Up);
    assert_eq!(
        metrics.by_key("co2").map(|metric| metric.trend),
        Some(Trend::Down)
    );
}

#[test]
fn refresh_interval_is_clamped_and_adjusted_within_bounds() {
    let mut low = app_with_refresh(refresh(1));
    assert_eq!(low.refresh_interval, RefreshInterval::MIN);
    low.decrease_refresh_interval();
    assert_eq!(low.refresh_interval, RefreshInterval::MIN);
    low.increase_refresh_interval();
    assert_eq!(low.refresh_interval, refresh(10));

    let mut high = app_with_refresh(refresh(4_000));
    assert_eq!(high.refresh_interval, RefreshInterval::MAX);
    high.increase_refresh_interval();
    assert_eq!(high.refresh_interval, RefreshInterval::MAX);
    high.decrease_refresh_interval();
    assert_eq!(
        high.refresh_interval,
        refresh(MAX_REFRESH_INTERVAL_SECS - 5)
    );
}

#[test]
fn begin_fetch_only_sets_pending_when_url_is_configured() {
    let mut missing_url = TuiApp::new(None, refresh(30));
    missing_url.begin_fetch();
    assert!(!missing_url.is_fetching);

    let mut configured = app_with_url();
    configured.begin_fetch();
    assert!(configured.is_fetching);
}

#[test]
fn finish_fetch_success_and_failure_clear_pending_state() {
    let mut success = app_with_url();
    success.begin_fetch();
    assert!(success.is_fetching);
    success.finish_fetch_success(
        snapshot(42.0, 612.0),
        Duration::from_millis(128),
        SystemTime::UNIX_EPOCH,
    );
    assert!(!success.is_fetching);

    let mut failure = app_with_url();
    failure.begin_fetch();
    assert!(failure.is_fetching);
    failure.finish_fetch_failure("request timed out", Duration::from_millis(250));
    assert!(!failure.is_fetching);
}

#[test]
fn retry_preserves_previous_error_until_a_new_result_arrives() {
    let mut app = app_with_url();
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));

    app.begin_fetch();

    assert!(app.is_fetching);
    assert_eq!(app.current_error.as_deref(), Some("request timed out"));

    app.finish_fetch_success(
        snapshot(42.0, 612.0),
        Duration::from_millis(128),
        SystemTime::UNIX_EPOCH,
    );

    assert!(!app.is_fetching);
    assert_eq!(app.current_error, None);
}

#[test]
fn failure_after_retry_replaces_previous_error_and_retains_last_success() {
    let mut app = app_with_url();
    let successful = snapshot(42.0, 612.0);
    app.finish_fetch_success(
        successful.clone(),
        Duration::from_millis(128),
        SystemTime::UNIX_EPOCH,
    );
    app.finish_fetch_failure("request timed out", Duration::from_millis(250));

    app.begin_fetch();
    app.finish_fetch_failure("connection refused", Duration::from_millis(75));

    assert_eq!(app.current_snapshot, Some(successful));
    assert_eq!(app.current_error.as_deref(), Some("connection refused"));
    assert_eq!(app.last_fetch_duration, Some(Duration::from_millis(75)));
    assert!(!app.is_fetching);
}

#[test]
fn set_configured_url_clears_stale_device_state_while_preserving_history() {
    let mut app = app_with_url();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(40);
    app.finish_fetch_success(snapshot(20.0, 500.0), Duration::from_millis(50), t0);
    app.finish_fetch_success(snapshot(180.0, 2200.0), Duration::from_millis(60), t1);
    app.finish_fetch_failure("stale timeout", Duration::from_millis(200));

    assert!(app.current_alert().is_some());
    assert_eq!(app.reading_history().len(), 2);

    let next_url = DeviceUrl::parse("http://192.168.1.202/").expect("second url should parse");
    app.set_configured_url(Some(next_url.clone()));

    assert_eq!(app.configured_url, Some(next_url));
    assert_eq!(app.current_snapshot, None);
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.last_fetch_duration, None);
    assert_eq!(app.last_success_at, None);
    assert_eq!(app.current_error, None);
    assert_eq!(app.current_alert(), None);
    assert_eq!(
        app.reading_history().len(),
        2,
        "reading_history is preserved across device switches"
    );
}

#[test]
fn set_configured_url_with_unchanged_url_preserves_live_state() {
    let mut app = app_with_url();
    let same_url = app.configured_url.clone();
    let reading = snapshot(42.0, 612.0);
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    app.finish_fetch_success(reading.clone(), Duration::from_millis(50), t0);

    app.set_configured_url(same_url);

    assert_eq!(app.current_snapshot, Some(reading));
    assert_eq!(app.last_fetch_duration, Some(Duration::from_millis(50)));
    assert_eq!(app.last_success_at, Some(t0));
}

#[test]
fn palette_url_switch_resets_state_and_prevents_cross_device_trends_and_alerts() {
    let mut app = app_with_url();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(40);
    let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(70);
    app.finish_fetch_success(snapshot(20.0, 500.0), Duration::from_millis(40), t0);
    app.finish_fetch_success(snapshot(180.0, 2200.0), Duration::from_millis(45), t1);
    assert!(app.current_alert().is_some());

    app.open_command_palette();
    for c in "url http://192.168.1.202".chars() {
        app.palette_push_char(c);
    }
    assert_eq!(app.palette_submit(), PaletteOutcome::Continue);

    assert_eq!(app.current_snapshot, None);
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.current_alert(), None);

    // First reading from the new monitor must not compare against the old
    // monitor to compute a Down trend or a Recovered alert.
    app.finish_fetch_success(snapshot(25.0, 520.0), Duration::from_millis(30), t2);
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.metrics().aqi().trend, Trend::Unknown);
    assert_eq!(app.current_alert(), None);
}

#[test]
fn config_editor_clear_url_resets_stale_snapshot_error_and_alerts() {
    let mut app = app_with_url();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
    let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(40);
    app.finish_fetch_success(snapshot(20.0, 500.0), Duration::from_millis(40), t0);
    app.finish_fetch_success(snapshot(180.0, 2200.0), Duration::from_millis(45), t1);
    app.finish_fetch_failure("unreachable", Duration::from_millis(120));

    app.open_config_editor();
    app.config_editor_confirm(); // edit ServerUrl
    app.config_editor_clear_line();
    app.config_editor_confirm(); // commit None
    app.config_editor_nav_last(); // Save & Close
    app.config_editor_confirm();

    assert_eq!(app.configured_url, None);
    assert_eq!(app.current_snapshot, None);
    assert_eq!(app.previous_successful_snapshot, None);
    assert_eq!(app.last_fetch_duration, None);
    assert_eq!(app.last_success_at, None);
    assert_eq!(app.current_error, None);
    assert_eq!(app.current_alert(), None);
}

#[test]
fn finish_fetch_failure_sanitizes_terminal_escape_sequences() {
    let mut app = app_with_url();
    app.finish_fetch_failure(
        "device \x1b]52;c;SGVsbG8=\x07\x1b[31merror\u{009b}0m\r\n\u{007f}line2",
        Duration::from_millis(40),
    );

    let error = app
        .current_error
        .as_deref()
        .expect("fetch error should be recorded");
    assert_eq!(error, "device error  line2");
    assert!(!error.chars().any(char::is_control), "{error:?}");
    assert!(!error.contains("SGVsbG8="), "{error:?}");
}

#[test]
fn acquisition_state_maps_every_lifecycle_combination() {
    let mut unconfigured = TuiApp::new(None, refresh(30));
    assert_eq!(
        unconfigured.acquisition_state(),
        AcquisitionState::Unconfigured
    );
    unconfigured.is_fetching = true;
    unconfigured.current_error = Some("stale".to_string());
    assert_eq!(
        unconfigured.acquisition_state(),
        AcquisitionState::Unconfigured
    );

    let mut app = app_with_url();
    assert_eq!(
        app.acquisition_state(),
        AcquisitionState::WaitingForFirstFetch
    );

    app.begin_fetch();
    assert_eq!(app.acquisition_state(), AcquisitionState::FetchingInitial);

    app.finish_fetch_failure("timeout", Duration::from_millis(50));
    assert_eq!(app.acquisition_state(), AcquisitionState::FailedNoData);

    app.begin_fetch();
    assert_eq!(app.acquisition_state(), AcquisitionState::RetryingInitial);

    app.finish_fetch_success(
        snapshot(42.0, 612.0),
        Duration::from_millis(80),
        SystemTime::UNIX_EPOCH,
    );
    assert_eq!(app.acquisition_state(), AcquisitionState::Loaded);

    app.begin_fetch();
    assert_eq!(app.acquisition_state(), AcquisitionState::Refreshing);

    app.finish_fetch_failure("offline", Duration::from_millis(90));
    assert_eq!(app.acquisition_state(), AcquisitionState::FailedStale);

    app.begin_fetch();
    assert_eq!(app.acquisition_state(), AcquisitionState::RetryingStale);
}

#[test]
fn acquisition_state_is_fetching_matches_only_active_fetch_variants() {
    for state in [
        AcquisitionState::FetchingInitial,
        AcquisitionState::RetryingInitial,
        AcquisitionState::Refreshing,
        AcquisitionState::RetryingStale,
    ] {
        assert!(state.is_fetching(), "{state:?} should report fetching");
    }

    for state in [
        AcquisitionState::Unconfigured,
        AcquisitionState::WaitingForFirstFetch,
        AcquisitionState::FailedNoData,
        AcquisitionState::Loaded,
        AcquisitionState::FailedStale,
    ] {
        assert!(!state.is_fetching(), "{state:?} should not report fetching");
    }
}

#[test]
fn set_configured_url_clears_is_fetching_and_unconfigured_never_animates() {
    let mut app = app_with_url();
    app.begin_fetch();
    assert!(app.is_fetching);
    assert!(app.is_animating());

    // Clearing the URL stops in-flight fetching and animation immediately.
    app.set_configured_url(None);
    assert!(!app.is_fetching);
    assert_eq!(app.acquisition_state(), AcquisitionState::Unconfigured);
    assert!(!app.is_animating());

    // Even if `is_fetching` is mutated directly while unconfigured,
    // `AcquisitionState::Unconfigured` prevents animation.
    app.is_fetching = true;
    assert!(!app.acquisition_state().is_fetching());
    assert!(!app.is_animating());

    // Switching between two devices while a fetch is in flight also resets `is_fetching`.
    let mut switching = app_with_url();
    switching.begin_fetch();
    assert!(switching.is_fetching);
    let next_url = DeviceUrl::parse("http://192.168.1.202/").expect("second url");
    switching.set_configured_url(Some(next_url));
    assert!(!switching.is_fetching);
    assert!(!switching.is_animating());
}
