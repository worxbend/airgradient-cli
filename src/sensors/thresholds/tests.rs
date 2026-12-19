//! Unit tests for status ordering, scale classification bounds, and gauge
//! breakpoint consistency.

use super::*;

#[test]
fn concerning_starts_at_elevated_and_unknown_is_never_concerning() {
    assert!(!Status::Unknown.is_concerning());
    assert!(!Status::Good.is_concerning());
    assert!(!Status::Moderate.is_concerning());
    assert!(Status::Elevated.is_concerning());
    assert!(Status::Unhealthy.is_concerning());
    assert!(Status::VeryUnhealthy.is_concerning());
}

#[test]
fn rank_orders_the_scale_with_unknown_at_the_bottom() {
    assert!(Status::Unknown.rank() < Status::Good.rank());
    assert!(Status::Good.rank() < Status::Moderate.rank());
    assert!(Status::Moderate.rank() < Status::Elevated.rank());
    assert!(Status::Elevated.rank() < Status::Unhealthy.rank());
    assert!(Status::Unhealthy.rank() < Status::VeryUnhealthy.rank());
}

#[test]
fn classifies_aqi_boundaries() {
    assert_eq!(AQI.classify(None), Status::Unknown);
    assert_eq!(AQI.classify(Some(50.0)), Status::Good);
    assert_eq!(AQI.classify(Some(51.0)), Status::Moderate);
    assert_eq!(AQI.classify(Some(101.0)), Status::Elevated);
    assert_eq!(AQI.classify(Some(151.0)), Status::Unhealthy);
    assert_eq!(AQI.classify(Some(201.0)), Status::VeryUnhealthy);
}

#[test]
fn classifies_humidity_and_temperature_boundaries() {
    assert_eq!(TEMPERATURE.classify(Some(22.0)), Status::Good);
    assert_eq!(TEMPERATURE.classify(Some(17.0)), Status::Moderate);
    assert_eq!(TEMPERATURE.classify(Some(31.0)), Status::Elevated);
    assert_eq!(HUMIDITY.classify(Some(45.0)), Status::Good);
    assert_eq!(HUMIDITY.classify(Some(25.0)), Status::Moderate);
    assert_eq!(HUMIDITY.classify(Some(85.0)), Status::Unhealthy);
}

#[test]
fn gauge_maxima_track_the_breakpoints_they_are_derived_from() {
    // The dashboard reads these off the metric; nothing else may restate
    // them. A metric whose gauge fills before its worst status begins would
    // show a full bar next to an "Elevated" colour.
    for (scale, breakpoints) in [
        (CO2, CO2_BREAKPOINTS),
        (PM25, PM25_BREAKPOINTS),
        (PM1, PM25_BREAKPOINTS),
        (PM10, PM10_BREAKPOINTS),
        (PARTICLE_COUNT, PARTICLE_COUNT_BREAKPOINTS),
        (TVOC, TVOC_BREAKPOINTS),
        (NOX, NOX_BREAKPOINTS),
    ] {
        let worst_begins_at = breakpoints[breakpoints.len() - 1].0;
        assert_eq!(scale.max(), worst_begins_at);
        assert_eq!(scale.classify(Some(worst_begins_at)), Status::Unhealthy);
    }
}

#[test]
fn aqi_and_comfort_gauges_use_their_full_range_not_a_breakpoint() {
    // Deliberate exceptions, called out so a future edit does not "fix"
    // them into the derived rule above.
    assert_eq!(AQI.max(), 500.0);
    assert_eq!(TEMPERATURE.max(), 40.0);
    assert_eq!(HUMIDITY.max(), 100.0);
}

#[test]
fn every_banded_scale_changes_band_exactly_at_its_own_breakpoints() {
    // The gauge marks ticks at `breakpoints()` and colours cells by
    // `classify()`. This is the assertion that those two agree, for every
    // banded scale rather than a sampled few: a scale whose classifier
    // switched anywhere other than its own table would draw a colour
    // change away from the tick marking it.
    for scale in [AQI, CO2, PM25, PM1, PM10, PARTICLE_COUNT, TVOC, NOX] {
        for (band_ends_at, status) in scale.breakpoints() {
            assert_eq!(
                scale.classify(Some(*band_ends_at)),
                *status,
                "the band ending at {band_ends_at} should still be {status:?}"
            );

            let just_past = band_ends_at + f64::EPSILON.max(band_ends_at.abs() * 1e-9);
            assert!(
                scale.classify(Some(just_past)).rank() > status.rank(),
                "just past {band_ends_at} should be worse than {status:?}"
            );
        }
    }

    // The comfort scales carry no table for a gauge to draw ticks from.
    assert!(TEMPERATURE.breakpoints().is_empty());
    assert!(HUMIDITY.breakpoints().is_empty());
    assert_eq!(HUMIDITY.classify(None), Status::Unknown);
}

#[test]
fn classifies_all_metric_families() {
    assert_eq!(CO2.classify(Some(801.0)), Status::Moderate);
    assert_eq!(PM25.classify(Some(55.5)), Status::Unhealthy);
    assert_eq!(PM10.classify(Some(355.0)), Status::VeryUnhealthy);
    assert_eq!(PARTICLE_COUNT.classify(Some(1001.0)), Status::Elevated);
    assert_eq!(TVOC.classify(Some(401.0)), Status::VeryUnhealthy);
    assert_eq!(NOX.classify(Some(21.0)), Status::Elevated);
    assert_eq!(PM1.classify(Some(55.5)), Status::Unhealthy);
}

#[test]
fn hazard_and_min_bounds_distinguish_comfort_scales_from_hazards() {
    for scale in [AQI, CO2, PM25, PM1, PM10, PARTICLE_COUNT, TVOC, NOX] {
        assert!(scale.is_hazard());
        assert_eq!(scale.min(), 0.0);
    }

    assert!(!TEMPERATURE.is_hazard());
    assert_eq!(TEMPERATURE.min(), -40.0);
    assert!(!HUMIDITY.is_hazard());
    assert_eq!(HUMIDITY.min(), 0.0);
}

#[test]
fn status_all_lists_every_variant_in_ascending_rank_order() {
    assert_eq!(Status::ALL.len(), 6);
    assert_eq!(Status::ALL[0], Status::Unknown);
    assert_eq!(Status::ALL[5], Status::VeryUnhealthy);
    for pair in Status::ALL.windows(2) {
        assert!(pair[0].rank() < pair[1].rank());
    }
}

#[test]
fn classify_rejects_negative_sentinels_out_of_bounds_comfort_and_non_finite() {
    for scale in [AQI, CO2, PM25, PM1, PM10, PARTICLE_COUNT, TVOC, NOX] {
        for bad in [
            -0.1,
            -1.0,
            -500.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(scale.classify(Some(bad)), Status::Unknown);
        }
        assert_eq!(scale.classify(Some(0.0)), Status::Good);
        assert_eq!(scale.classify(Some(-0.0)), Status::Good);
    }

    for bad_temp in [
        -40.1,
        -100.0,
        85.1,
        200.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert_eq!(TEMPERATURE.classify(Some(bad_temp)), Status::Unknown);
    }
    for bad_hum in [
        -0.1,
        -20.0,
        100.1,
        150.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert_eq!(HUMIDITY.classify(Some(bad_hum)), Status::Unknown);
    }
}

#[test]
fn classify_keeps_valid_readings_above_gauge_ceiling_and_at_sensor_edges() {
    assert_eq!(CO2.classify(Some(2500.0)), Status::VeryUnhealthy);
    assert_eq!(CO2.classify(Some(40_000.0)), Status::VeryUnhealthy);
    assert_eq!(AQI.classify(Some(500.0)), Status::VeryUnhealthy);
    assert_eq!(TEMPERATURE.classify(Some(-40.0)), Status::Elevated);
    assert_eq!(TEMPERATURE.classify(Some(45.0)), Status::Elevated);
    assert_eq!(TEMPERATURE.classify(Some(85.0)), Status::Elevated);
    assert_eq!(HUMIDITY.classify(Some(0.0)), Status::Unhealthy);
    assert_eq!(HUMIDITY.classify(Some(100.0)), Status::Unhealthy);
}

#[test]
fn classify_rejects_values_above_valid_max_for_every_scale() {
    let expected = [
        (AQI, AQI_BOUNDS.1, Status::VeryUnhealthy),
        (CO2, CO2_BOUNDS.1, Status::VeryUnhealthy),
        (PM25, PM_MASS_BOUNDS.1, Status::VeryUnhealthy),
        (PM1, PM_MASS_BOUNDS.1, Status::VeryUnhealthy),
        (PM10, PM_MASS_BOUNDS.1, Status::VeryUnhealthy),
        (PARTICLE_COUNT, PM03_COUNT_BOUNDS.1, Status::VeryUnhealthy),
        (TVOC, TVOC_BOUNDS.1, Status::VeryUnhealthy),
        (NOX, NOX_BOUNDS.1, Status::VeryUnhealthy),
        (TEMPERATURE, TEMPERATURE_BOUNDS.1, Status::Elevated),
        (HUMIDITY, HUMIDITY_BOUNDS.1, Status::Unhealthy),
    ];

    for (scale, valid_max, status_at_edge) in expected {
        assert_eq!(scale.valid_max(), valid_max);
        assert_eq!(scale.classify(Some(valid_max)), status_at_edge);
        assert_eq!(scale.classify(Some(valid_max + 0.1)), Status::Unknown);
        assert_eq!(scale.classify(Some(f64::MAX)), Status::Unknown);
    }
}

#[test]
fn comfort_scale_equality_compares_band_definitions() {
    let altered = Scale {
        kind: ScaleKind::Comfort {
            good: (20.0, 24.0),
            moderate: (16.0, 30.0),
            outside: Status::Elevated,
        },
        min: TEMPERATURE.min(),
        max: TEMPERATURE.max(),
        valid_max: TEMPERATURE.valid_max(),
    };
    assert_ne!(TEMPERATURE, altered);
}
