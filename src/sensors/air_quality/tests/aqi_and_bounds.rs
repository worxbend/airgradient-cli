//! Unit tests for US EPA 2024 PM2.5 AQI conversion, sensor domain bounds, and
//! snapshot serialization parity.

use super::*;

use serde_json::{Value, json};

#[test]
fn us_aqi_from_pm25_pins_all_epa_2024_breakpoints_truncation_and_edges() {
    let cases = [
        // Band 1: 0.0..=9.0 -> 0..=50
        (0.0, 0.0),
        (5.1, 28.0),
        (9.0, 50.0),
        (9.09, 50.0),
        // Band 2: 9.1..=35.4 -> 51..=100
        (9.1, 51.0),
        (12.1, 57.0),
        (35.4, 100.0),
        (35.49, 100.0),
        // Band 3: 35.5..=55.4 -> 101..=150
        (35.5, 101.0),
        (45.5, 126.0),
        (55.4, 150.0),
        (55.49, 150.0),
        // Band 4: 55.5..=125.4 -> 151..=200
        (55.5, 151.0),
        (125.4, 200.0),
        (125.49, 200.0),
        // Band 5: 125.5..=225.4 -> 201..=300
        (125.5, 201.0),
        (175.5, 251.0),
        (225.4, 300.0),
        (225.49, 300.0),
        // Band 6: 225.5..=325.4 -> 301..=500
        (225.5, 301.0),
        (275.5, 401.0),
        (325.4, 500.0),
        (325.49, 500.0),
        // Capped past 325.4
        (325.5, 500.0),
        (500.0, 500.0),
        (1_000.0, 500.0),
        (f64::MAX, 500.0),
        // Negative and non-finite inputs floor to 0.0
        (-0.0, 0.0),
        (-0.1, 0.0),
        (-100.0, 0.0),
        (f64::NAN, 0.0),
        (f64::INFINITY, 0.0),
        (f64::NEG_INFINITY, 0.0),
    ];

    for (pm25, expected_aqi) in cases {
        let actual = us_aqi_from_pm25(pm25);
        assert_eq!(actual, expected_aqi, "pm25={pm25:?}");
        if expected_aqi == 0.0 {
            assert!(
                actual.is_sign_positive(),
                "expected +0.0 for pm25={pm25:?}, got {actual:?}"
            );
        }
    }
}

#[test]
fn computes_aqi_from_pm25_when_explicit_aqi_is_missing() {
    let snapshot = parse_snapshot(&json!({ "pm02": 12.1 }));

    assert_eq!(snapshot.aqi, Some(57.0));
}

#[test]
fn treats_negative_pm25_as_missing_without_aqi_fallback() {
    let snapshot = parse_snapshot(&json!({ "pm02": -1.0 }));

    assert_eq!(snapshot.pm25, None);
    assert_eq!(snapshot.aqi, None);
}

#[test]
fn treats_negative_particulate_values_and_strings_as_missing() {
    for payload in [
        json!({
            "pm01": -1.0,
            "pm10": -1.0,
            "pm003Count": -1.0
        }),
        json!({
            "pm02": "-1.0",
            "pm01": "-2.0",
            "pm10": "-3.0",
            "pm003Count": "-4.0"
        }),
    ] {
        let snapshot = parse_snapshot(&payload);
        assert_eq!(snapshot.pm25, None);
        assert_eq!(snapshot.aqi, None);
        assert_eq!(snapshot.pm1, None);
        assert_eq!(snapshot.pm10, None);
        assert_eq!(snapshot.pm03_count, None);
    }
}

#[test]
fn keeps_zero_particulate_values_valid() {
    let snapshot = parse_snapshot(&json!({
        "pm02": 0.0,
        "pm01": 0.0,
        "pm10": 0.0,
        "pm003Count": 0.0
    }));

    assert_eq!(snapshot.pm25, Some(0.0));
    assert_eq!(snapshot.aqi, Some(0.0));
    assert_eq!(snapshot.pm1, Some(0.0));
    assert_eq!(snapshot.pm10, Some(0.0));
    assert_eq!(snapshot.pm03_count, Some(0.0));
}

#[test]
fn ignores_non_finite_numeric_strings() {
    let snapshot = parse_snapshot(&json!({
        "pm02": "NaN",
        "pm01": "inf",
        "pm10": "-inf",
        "pm003Count": "Infinity",
        "aqi": "NaN",
        "co2": "inf"
    }));

    assert_eq!(snapshot.pm25, None);
    assert_eq!(snapshot.aqi, None);
    assert_eq!(snapshot.pm1, None);
    assert_eq!(snapshot.pm10, None);
    assert_eq!(snapshot.pm03_count, None);
    assert_eq!(snapshot.co2, None);
}

#[test]
fn explicit_aqi_and_pm25_fallback_respect_domain_bounds() {
    assert_eq!(
        parse_snapshot(&json!({ "aqi": 42, "pm02": 35.4 })).aqi,
        Some(42.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "aqi": -1.0, "pm02": 12.1 })).aqi,
        Some(57.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "aqi": 501.0, "pm02": 12.1 })).aqi,
        Some(57.0)
    );

    let explicit_over_invalid_pm25 = parse_snapshot(&json!({ "aqi": 42.0, "pm02": 1001.0 }));
    assert_eq!(explicit_over_invalid_pm25.aqi, Some(42.0));
    assert_eq!(explicit_over_invalid_pm25.pm25, None);

    let both_invalid = parse_snapshot(&json!({ "aqi": 501.0, "pm02": 1001.0 }));
    assert_eq!(both_invalid.aqi, None);
    assert_eq!(both_invalid.pm25, None);
}

#[test]
fn treats_out_of_range_non_particulate_values_as_missing() {
    assert_eq!(parse_snapshot(&json!({ "co2": -1.0 })).co2, None);
    assert_eq!(parse_snapshot(&json!({ "rhum": -0.1 })).humidity, None);
    assert_eq!(parse_snapshot(&json!({ "rhum": 100.1 })).humidity, None);
    assert_eq!(parse_snapshot(&json!({ "tvocIndex": -1.0 })).tvoc, None);
    assert_eq!(parse_snapshot(&json!({ "noxIndex": -1.0 })).nox, None);
}

#[test]
fn treats_absurdly_high_numbers_and_numeric_strings_as_missing() {
    for payload in [
        json!({
            "co2": 40_000.1,
            "pm02": 1_000.1,
            "pm01": 1_000.1,
            "pm10": 1_000.1,
            "pm003Count": 1_000_000.1,
            "tvocIndex": 500.1,
            "noxIndex": 500.1,
            "atmp": 85.1,
            "rhum": 100.1,
            "aqi": 500.1
        }),
        json!({
            "co2": "40000.1",
            "pm02": "1000.1",
            "pm01": "1000.1",
            "pm10": "1000.1",
            "pm003Count": "1000000.1",
            "tvocIndex": "500.1",
            "noxIndex": "500.1",
            "atmp": "85.1",
            "rhum": "100.1",
            "aqi": "500.1"
        }),
    ] {
        let snapshot = parse_snapshot(&payload);
        assert_eq!(snapshot, SensorSnapshot::default());
    }
}

#[test]
fn keeps_sensor_values_at_domain_upper_bounds_valid() {
    let snapshot = parse_snapshot(&json!({
        "co2": 40_000.0,
        "pm02": 1_000.0,
        "pm01": 1_000.0,
        "pm10": 1_000.0,
        "pm003Count": 1_000_000.0,
        "tvocIndex": 500.0,
        "noxIndex": 500.0,
        "atmp": 85.0,
        "rhum": 100.0,
        "aqi": 500.0
    }));

    assert_eq!(snapshot.co2, Some(40_000.0));
    assert_eq!(snapshot.pm25, Some(1_000.0));
    assert_eq!(snapshot.aqi, Some(500.0));
    assert_eq!(snapshot.pm1, Some(1_000.0));
    assert_eq!(snapshot.pm10, Some(1_000.0));
    assert_eq!(snapshot.pm03_count, Some(1_000_000.0));
    assert_eq!(snapshot.tvoc, Some(500.0));
    assert_eq!(snapshot.nox, Some(500.0));
    assert_eq!(snapshot.temperature_c, Some(85.0));
    assert_eq!(snapshot.humidity, Some(100.0));
}

#[test]
fn parses_and_canonicalizes_negative_zero_payloads_to_positive_zero() {
    let snapshot = parse_snapshot(&json!({
        "aqi": -0.0,
        "co2": "-0.0",
        "pm02": -0.0,
        "atmp": "-0.0",
        "rhum": -0.0
    }));

    for value in [
        snapshot.aqi,
        snapshot.co2,
        snapshot.pm25,
        snapshot.temperature_c,
        snapshot.humidity,
    ] {
        let number = value.expect("zero reading is valid");
        assert_eq!(number, 0.0);
        assert!(number.is_sign_positive(), "expected +0.0, got {number:?}");
    }
}

#[test]
fn sanitized_serialize_and_deserialize_enforce_domain_bounds_and_canonicalize_zero() {
    let raw = SensorSnapshot {
        aqi: Some(-1.0),
        co2: Some(3500.0),
        pm25: Some(-0.0),
        pm1: Some(1_000.1),
        pm10: Some(f64::NAN),
        pm03_count: Some(-5.0),
        tvoc: Some(501.0),
        nox: Some(f64::INFINITY),
        temperature_c: Some(55.0),
        humidity: Some(100.1),
    };

    let clean = raw.sanitized();
    assert_eq!(clean.aqi, None);
    assert_eq!(clean.co2, Some(3500.0));
    assert_eq!(clean.pm25, Some(0.0));
    assert!(clean.pm25.unwrap().is_sign_positive());
    assert_eq!(clean.pm1, None);
    assert_eq!(clean.pm10, None);
    assert_eq!(clean.pm03_count, None);
    assert_eq!(clean.tvoc, None);
    assert_eq!(clean.nox, None);
    assert_eq!(clean.temperature_c, Some(55.0));
    assert_eq!(clean.humidity, None);

    let encoded = serde_json::to_string(&raw).expect("sanitized snapshot serializes");
    assert!(!encoded.contains("-0.0"), "{encoded}");
    let encoded_value: Value = serde_json::from_str(&encoded).expect("valid JSON");
    assert_eq!(encoded_value["aqi"], Value::Null);
    assert_eq!(encoded_value["co2"], json!(3500.0));
    assert_eq!(encoded_value["pm25"], json!(0.0));
    assert_eq!(encoded_value["pm1"], Value::Null);
    assert_eq!(encoded_value["pm10"], Value::Null);
    assert_eq!(encoded_value["pm03_count"], Value::Null);
    assert_eq!(encoded_value["tvoc"], Value::Null);
    assert_eq!(encoded_value["nox"], Value::Null);
    assert_eq!(encoded_value["temperature_c"], json!(55.0));
    assert_eq!(encoded_value["humidity"], Value::Null);

    let round_tripped: SensorSnapshot =
        serde_json::from_str(&encoded).expect("serialized snapshot round-trips");
    assert_eq!(round_tripped, clean);
    assert!(round_tripped.pm25.unwrap().is_sign_positive());

    let deserialized: SensorSnapshot = serde_json::from_value(json!({
        "aqi": -50.0,
        "co2": 3500.0,
        "pm25": -0.0,
        "pm1": 1001.0,
        "pm10": 12.5,
        "pm03_count": -1.0,
        "tvoc": 500.0,
        "nox": -0.5,
        "temperature_c": -100.0,
        "humidity": -20.0
    }))
    .expect("snapshot deserializes");

    assert_eq!(deserialized.aqi, None);
    assert_eq!(deserialized.co2, Some(3500.0));
    assert_eq!(deserialized.pm25, Some(0.0));
    assert!(deserialized.pm25.unwrap().is_sign_positive());
    assert_eq!(deserialized.pm1, None);
    assert_eq!(deserialized.pm10, Some(12.5));
    assert_eq!(deserialized.pm03_count, None);
    assert_eq!(deserialized.tvoc, Some(500.0));
    assert_eq!(deserialized.nox, None);
    assert_eq!(deserialized.temperature_c, None);
    assert_eq!(deserialized.humidity, None);
}

#[test]
fn has_any_reading_ignores_empty_and_all_invalid_snapshots_and_detects_every_field() {
    assert!(!SensorSnapshot::default().has_any_reading());

    let all_invalid = SensorSnapshot {
        aqi: Some(501.0),
        co2: Some(-1.0),
        pm25: Some(f64::NAN),
        pm1: Some(1_000.1),
        pm10: Some(f64::INFINITY),
        pm03_count: Some(-0.1),
        tvoc: Some(500.1),
        nox: Some(f64::NEG_INFINITY),
        temperature_c: Some(-40.1),
        humidity: Some(100.1),
    };
    assert!(!all_invalid.has_any_reading());

    let single_field_snapshots = [
        SensorSnapshot {
            aqi: Some(0.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            co2: Some(612.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            pm25: Some(-0.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            pm1: Some(4.2),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            pm10: Some(11.8),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            pm03_count: Some(1234.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            tvoc: Some(83.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            nox: Some(1.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            temperature_c: Some(-40.0),
            ..SensorSnapshot::default()
        },
        SensorSnapshot {
            humidity: Some(100.0),
            ..SensorSnapshot::default()
        },
    ];

    for snapshot in single_field_snapshots {
        assert!(
            snapshot.has_any_reading(),
            "expected valid reading in {snapshot:?}"
        );
    }
}

#[test]
fn us_aqi_from_pm25_matches_pm25_and_aqi_threshold_classification_across_domain() {
    use crate::sensors::thresholds;

    for tenths in 0_u32..=10_000 {
        let pm25 = f64::from(tenths) / 10.0;
        let derived_aqi = us_aqi_from_pm25(pm25);
        assert_eq!(
            thresholds::AQI.classify(Some(derived_aqi)),
            thresholds::PM25.classify(Some(pm25)),
            "pm25={pm25}, derived_aqi={derived_aqi}"
        );
    }
}
