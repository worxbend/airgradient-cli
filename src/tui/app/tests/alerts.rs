//! When the air is judged to have gone bad, and when it is judged to be back.

use super::*;
use crate::tui::app::AlertKind;
use std::time::UNIX_EPOCH;

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

/// A snapshot with one CO2 reading, which is enough to drive every band.
fn co2(ppm: f64) -> SensorSnapshot {
    SensorSnapshot {
        co2: Some(ppm),
        ..SensorSnapshot::default()
    }
}

/// Feeds readings in order and returns the app afterwards.
fn after_readings(values: [f64; 2]) -> TuiApp {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(co2(values[0]), Duration::from_millis(50), at(100));
    app.finish_fetch_success(co2(values[1]), Duration::from_millis(50), at(130));
    app
}

#[test]
fn the_first_reading_of_a_session_never_alerts() {
    // Otherwise every launch in a stuffy room opens with a wall of toasts for
    // conditions the user already knows about.
    let mut app = app_with_refresh(refresh(30));

    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(100));

    assert!(app.current_alert().is_none());
}

#[test]
fn crossing_into_a_concerning_band_raises_an_alert() {
    // 800 is Good, 1800 is Unhealthy.
    let app = after_readings([800.0, 1800.0]);

    let alert = app.current_alert().expect("crossing up should alert");
    assert_eq!(alert.metric_key, "co2");
    assert_eq!(alert.kind, AlertKind::Worsened);
    assert_eq!(alert.status, Status::Unhealthy);
    assert!(alert.message.contains("CO2"), "{}", alert.message);
    assert!(alert.message.contains("1800 ppm"), "{}", alert.message);
}

#[test]
fn staying_in_a_bad_band_does_not_alert_again() {
    // The whole point of edge-triggering: an alert every thirty seconds for a
    // condition that has not changed is one nobody reads.
    let mut app = after_readings([800.0, 1800.0]);
    assert!(app.current_alert().is_some());
    app.dismiss_alerts();

    app.finish_fetch_success(co2(1850.0), Duration::from_millis(50), at(160));

    assert!(app.current_alert().is_none());
}

#[test]
fn getting_worse_within_the_concerning_bands_alerts_again() {
    // Elevated to Unhealthy is news, even though both are already concerning.
    let mut app = after_readings([800.0, 1200.0]);
    app.dismiss_alerts();

    app.finish_fetch_success(co2(2500.0), Duration::from_millis(50), at(160));

    let alert = app.current_alert().expect("worsening further should alert");
    assert_eq!(alert.status, Status::VeryUnhealthy);
}

#[test]
fn improving_within_the_good_bands_does_not_alert() {
    let app = after_readings([900.0, 700.0]);

    assert!(app.current_alert().is_none());
}

#[test]
fn partial_improvement_within_concerning_bands_does_not_alert() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(co2(2500.0), Duration::from_millis(50), at(100));

    // VeryUnhealthy -> Unhealthy stays concerning, so stay silent.
    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(130));
    assert!(app.current_alert().is_none());

    // Unhealthy -> Elevated also stays concerning, so stay silent.
    app.finish_fetch_success(co2(1200.0), Duration::from_millis(50), at(160));
    assert!(app.current_alert().is_none());

    // Exiting concerning bands into Moderate finally announces recovery.
    app.finish_fetch_success(co2(900.0), Duration::from_millis(50), at(190));
    let alert = app
        .current_alert()
        .expect("exiting concerning bands recovers");
    assert_eq!(alert.kind, AlertKind::Recovered);
    assert_eq!(alert.status, Status::Moderate);
}

#[test]
fn dismiss_alerts_returns_whether_any_alert_was_cleared() {
    let mut app = app_with_refresh(refresh(30));
    assert!(!app.dismiss_alerts());

    app.finish_fetch_success(co2(800.0), Duration::from_millis(50), at(100));
    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(130));
    assert!(app.current_alert().is_some());

    assert!(app.dismiss_alerts());
    assert!(app.current_alert().is_none());
    assert!(!app.dismiss_alerts());
}

#[test]
fn coming_back_out_of_a_concerning_band_announces_the_recovery() {
    let mut app = after_readings([800.0, 1800.0]);
    app.dismiss_alerts();

    app.finish_fetch_success(co2(700.0), Duration::from_millis(50), at(160));

    let alert = app.current_alert().expect("recovery should be announced");
    assert_eq!(alert.kind, AlertKind::Recovered);
    assert_eq!(alert.status, Status::Good);
    assert!(alert.message.contains("back to Good"), "{}", alert.message);
}

#[test]
fn a_sensor_dropping_out_or_returning_is_not_an_air_quality_change() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(100));
    app.dismiss_alerts();

    // The device stops reporting CO2 entirely.
    app.finish_fetch_success(
        SensorSnapshot::default(),
        Duration::from_millis(50),
        at(130),
    );
    assert!(
        app.current_alert().is_none(),
        "dropping out is not recovery"
    );

    // And starts again, still bad.
    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(160));
    assert!(
        app.current_alert().is_none(),
        "returning is not a worsening"
    );
}

#[test]
fn an_alert_expires_on_its_own_after_its_time_is_up() {
    let mut app = after_readings([800.0, 1800.0]);
    let raised_at = app.current_alert().expect("an alert").raised_at;

    // Still showing 1 ms before the 6s expiry boundary.
    assert!(!app.expire_due_alerts(raised_at + Duration::from_millis(5_999)));
    assert!(app.current_alert().is_some());

    // Gone at the exact 6s boundary, and the loop is told to repaint.
    assert!(app.expire_due_alerts(raised_at + Duration::from_millis(6_000)));
    assert!(app.current_alert().is_none());
    // Nothing left to expire, so nothing to repaint for.
    assert!(!app.expire_due_alerts(raised_at + Duration::from_secs(60)));
}

#[test]
fn several_metrics_turning_at_once_queue_up_worst_first() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(
        SensorSnapshot {
            co2: Some(700.0),
            pm25: Some(5.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(100),
    );

    app.finish_fetch_success(
        SensorSnapshot {
            // Elevated.
            co2: Some(1200.0),
            // Very unhealthy — the worse news, so it leads.
            pm25: Some(200.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(130),
    );

    let first = app.current_alert().expect("an alert").clone();
    assert_eq!(first.metric_key, "pm25");
    assert_eq!(first.status, Status::VeryUnhealthy);

    // The next one follows once the first has had its time.
    let promoted_at = first.raised_at + Duration::from_secs(30);
    app.expire_due_alerts(promoted_at);
    let second = app.current_alert().expect("a second alert").clone();
    assert_eq!(second.metric_key, "co2");

    // And it gets a full display window of its own, measured from the moment
    // it was promoted rather than from when the fetch queued it. Both alerts
    // were stamped by the same fetch, so without restamping this one would
    // arrive already expired and disappear on the very next tick.
    assert!(!app.expire_due_alerts(promoted_at + Duration::from_millis(5_999)));
    assert!(app.current_alert().is_some());

    assert!(app.expire_due_alerts(promoted_at + Duration::from_millis(6_000)));
    assert!(app.current_alert().is_none());
}

#[test]
fn simultaneous_mixed_transitions_cap_at_four_with_worsened_before_recovered() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(250.0),  // VeryUnhealthy -> will recover to Good
            co2: Some(700.0),  // Good -> will worsen to Unhealthy
            pm25: Some(5.0),   // Good -> will worsen to VeryUnhealthy
            pm10: Some(300.0), // Unhealthy -> will recover to Moderate
            tvoc: Some(50.0),  // Good -> will worsen to Elevated
            nox: Some(40.0),   // Elevated -> will recover to Good
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(100),
    );

    // Six simultaneous transitions: 3 Worsened + 3 Recovered.
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(30.0),   // Recovered (Good) — dropped past cap of 4
            co2: Some(1800.0), // Worsened (Unhealthy) — #2
            pm25: Some(200.0), // Worsened (VeryUnhealthy) — #1
            pm10: Some(100.0), // Recovered (Moderate) — #4
            tvoc: Some(250.0), // Worsened (Elevated) — #3
            nox: Some(1.0),    // Recovered (Good) — dropped past cap of 4
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(130),
    );

    let expected = [
        ("pm25", AlertKind::Worsened, Status::VeryUnhealthy),
        ("co2", AlertKind::Worsened, Status::Unhealthy),
        ("tvoc", AlertKind::Worsened, Status::Elevated),
        ("pm10", AlertKind::Recovered, Status::Moderate),
    ];

    let mut now = at(130);
    for (metric_key, kind, status) in expected {
        let alert = app.current_alert().expect("queued alert should be present");
        assert_eq!(
            (alert.metric_key, alert.kind, alert.status),
            (metric_key, kind, status)
        );
        assert!(!app.expire_due_alerts(now + Duration::from_millis(5_999)));
        now += Duration::from_millis(6_000);
        assert!(app.expire_due_alerts(now));
    }

    assert!(
        app.current_alert().is_none(),
        "queue must truncate at MAX_QUEUED_ALERTS (4)"
    );
}

#[test]
fn backward_clock_jump_reanchors_alert_and_expires_after_normal_window() {
    let mut app = app_with_refresh(refresh(30));
    app.finish_fetch_success(co2(800.0), Duration::from_millis(50), at(10_000));
    app.finish_fetch_success(co2(1800.0), Duration::from_millis(50), at(10_030));
    assert!(app.is_animating());

    // Simulate a 1-hour backward NTP step: keep the alert visible rather than
    // flashing it away, and re-anchor its timestamp to the new clock.
    let jumped = at(6_430);
    assert!(!app.expire_due_alerts(jumped));
    let reanchored = app.current_alert().expect("alert should stay visible");
    assert_eq!(reanchored.raised_at, jumped);
    assert!(app.is_animating());

    // Still visible 1 ms before ALERT_DURATION elapses from the re-anchor.
    assert!(!app.expire_due_alerts(jumped + Duration::from_millis(5_999)));
    assert!(app.current_alert().is_some());

    // Expires cleanly at the exact 6s boundary, stopping the animation loop.
    assert!(app.expire_due_alerts(jumped + Duration::from_millis(6_000)));
    assert!(app.current_alert().is_none());
    assert!(!app.is_animating());
}

#[test]
fn higher_severity_hazards_displace_lower_priority_waiting_alerts() {
    let mut app = app_with_refresh(refresh(30));

    // Baseline: 3 concerning metrics (that will recover) + 4 Good metrics.
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(120.0),  // Elevated -> will recover
            pm10: Some(300.0), // Unhealthy -> will recover
            nox: Some(40.0),   // Elevated -> will recover
            tvoc: Some(50.0),  // Good -> will worsen to Elevated
            co2: Some(700.0),  // Good -> later worsens to Unhealthy
            pm25: Some(5.0),   // Good -> later worsens to VeryUnhealthy
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(100),
    );

    // First transition fills all 4 slots:
    // front = tvoc Elevated (active), waiting = [aqi Recovered, pm10 Recovered, nox Recovered].
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(30.0),   // Recovered (Good)
            pm10: Some(100.0), // Recovered (Moderate)
            nox: Some(1.0),    // Recovered (Good)
            tvoc: Some(250.0), // Worsened (Elevated) — active front
            co2: Some(700.0),
            pm25: Some(5.0),
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(130),
    );

    let active_front = app.current_alert().expect("front alert").clone();
    assert_eq!(active_front.metric_key, "tvoc");
    assert_eq!(active_front.status, Status::Elevated);

    // Second refresh before the front expires raises VeryUnhealthy (pm25) and
    // Unhealthy (co2). The active front stays undisturbed, while the two new
    // hazards displace the lowest-priority waiting recoveries.
    app.finish_fetch_success(
        SensorSnapshot {
            aqi: Some(30.0),
            pm10: Some(100.0),
            nox: Some(1.0),
            tvoc: Some(250.0),
            co2: Some(1800.0), // Worsened (Unhealthy)
            pm25: Some(200.0), // Worsened (VeryUnhealthy)
            ..SensorSnapshot::default()
        },
        Duration::from_millis(50),
        at(132),
    );

    // Front alert did not flicker or get restamped.
    assert_eq!(app.current_alert(), Some(&active_front));

    let expected = [
        ("tvoc", AlertKind::Worsened, Status::Elevated),
        ("pm25", AlertKind::Worsened, Status::VeryUnhealthy),
        ("co2", AlertKind::Worsened, Status::Unhealthy),
        ("pm10", AlertKind::Recovered, Status::Moderate),
    ];

    let mut now = at(130);
    for (metric_key, kind, status) in expected {
        let alert = app.current_alert().expect("queued alert should be present");
        assert_eq!(
            (alert.metric_key, alert.kind, alert.status),
            (metric_key, kind, status)
        );
        now += Duration::from_secs(6);
        assert!(app.expire_due_alerts(now));
    }

    assert!(app.current_alert().is_none());
}
