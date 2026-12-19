use airgradient_cli::sensors::parse_snapshot;
use serde_json::{Value, json};

fn fixture(name: &str) -> Value {
    let contents = match name {
        "current_airgradient_payload" => include_str!("fixtures/current_airgradient_payload.json"),
        "nested_conflicting_payload" => include_str!("fixtures/nested_conflicting_payload.json"),
        "alternate_field_names_payload" => {
            include_str!("fixtures/alternate_field_names_payload.json")
        }
        "missing_values_payload" => include_str!("fixtures/missing_values_payload.json"),
        "compensated_fallback_payload" => {
            include_str!("fixtures/compensated_fallback_payload.json")
        }
        "firmware_3_7_payload" => include_str!("fixtures/firmware_3_7_payload.json"),
        _ => unreachable!("unknown fixture {name}"),
    };

    serde_json::from_str(contents).expect("fixture should be valid JSON")
}

#[test]
fn parses_current_airgradient_style_fixture() {
    let snapshot = parse_snapshot(&fixture("current_airgradient_payload"));

    assert_eq!(snapshot.co2, Some(612.0));
    assert_eq!(snapshot.pm25, Some(7.4));
    assert_eq!(snapshot.pm1, Some(4.2));
    assert_eq!(snapshot.pm10, Some(11.8));
    assert_eq!(snapshot.pm03_count, Some(1234.0));
    assert_eq!(snapshot.temperature_c, Some(22.6));
    assert_eq!(snapshot.humidity, Some(48.1));
    assert_eq!(snapshot.tvoc, Some(83.0));
    assert_eq!(snapshot.nox, Some(2.0));
}

#[test]
fn reports_what_a_current_firmware_monitor_shows_on_its_own_display() {
    // A full `/measures/current` body from firmware 3.7. The payload carries
    // three different PM2.5-shaped numbers — `pm02` (raw mass), `pm02Standard`
    // (a different particle basis), and `pm02Count` (a particle count) — plus
    // the corrected `pm02Compensated` that the monitor's display and the
    // AirGradient dashboard show. Only the last one is the reading to report.
    let snapshot = parse_snapshot(&fixture("firmware_3_7_payload"));

    assert_eq!(snapshot.pm25, Some(5.1));
    assert_eq!(snapshot.pm1, Some(4.2));
    assert_eq!(snapshot.pm10, Some(11.8));
    assert_eq!(snapshot.co2, Some(612.0));
    assert_eq!(snapshot.pm03_count, Some(1234.0));
    assert_eq!(snapshot.temperature_c, Some(22.6));
    assert_eq!(snapshot.humidity, Some(48.1));
    assert_eq!(snapshot.tvoc, Some(83.0));
    assert_eq!(snapshot.nox, Some(2.0));
    // US AQI for 5.1 ug/m3, the same basis the monitor uses.
    assert_eq!(snapshot.aqi, Some(28.0));
}

#[test]
fn top_level_values_win_over_nested_conflicting_values() {
    let snapshot = parse_snapshot(&fixture("nested_conflicting_payload"));

    assert_eq!(snapshot.co2, Some(610.0));
    assert_eq!(snapshot.pm25, Some(8.2));
    assert_eq!(snapshot.temperature_c, Some(22.4));
    assert_eq!(snapshot.humidity, Some(47.5));
    assert_eq!(snapshot.tvoc, Some(301.0));
    assert_eq!(snapshot.nox, Some(45.0));
}

#[test]
fn parses_common_alternate_field_names_and_numeric_strings() {
    let snapshot = parse_snapshot(&fixture("alternate_field_names_payload"));

    assert_eq!(snapshot.aqi, Some(58.0));
    assert_eq!(snapshot.co2, Some(805.0));
    assert_eq!(snapshot.pm25, Some(12.3));
    assert_eq!(snapshot.pm1, Some(5.5));
    assert_eq!(snapshot.pm10, Some(18.6));
    assert_eq!(snapshot.pm03_count, Some(1500.0));
    assert_eq!(snapshot.temperature_c, Some(21.5));
    assert_eq!(snapshot.humidity, Some(44.2));
    assert_eq!(snapshot.tvoc, Some(91.0));
    assert_eq!(snapshot.nox, Some(3.0));
}

#[test]
fn missing_and_invalid_fixture_values_remain_missing() {
    let snapshot = parse_snapshot(&fixture("missing_values_payload"));

    assert_eq!(snapshot.co2, Some(0.0));
    assert_eq!(snapshot.aqi, None);
    assert_eq!(snapshot.pm25, None);
    assert_eq!(snapshot.pm1, None);
    assert_eq!(snapshot.pm10, None);
    assert_eq!(snapshot.pm03_count, None);
    assert_eq!(snapshot.temperature_c, None);
    assert_eq!(snapshot.humidity, None);
    assert_eq!(snapshot.tvoc, None);
    assert_eq!(snapshot.nox, None);
}

#[test]
fn invalid_compensated_temperature_and_humidity_fall_back_to_raw_values() {
    let snapshot = parse_snapshot(&fixture("compensated_fallback_payload"));

    assert_eq!(snapshot.temperature_c, Some(19.8));
    assert_eq!(snapshot.humidity, Some(42.4));
}

#[test]
fn invalid_top_level_pm25_uses_later_valid_alternate_candidate() {
    let snapshot = parse_snapshot(&json!({
        "pm02": 1_000.1,
        "pm2_5": 12.3
    }));

    assert_eq!(snapshot.pm25, Some(12.3));
    assert_eq!(snapshot.aqi, Some(57.0));
}

#[test]
fn invalid_top_level_pm25_uses_later_valid_nested_candidate() {
    let snapshot = parse_snapshot(&json!({
        "pm02": 1_000.1,
        "device": {
            "measurements": {
                "pm02": 8.2
            }
        }
    }));

    assert_eq!(snapshot.pm25, Some(8.2));
    assert_eq!(snapshot.aqi, Some(46.0));
}

#[test]
fn invalid_top_level_co2_uses_later_valid_nested_candidate() {
    let snapshot = parse_snapshot(&json!({
        "rco2": 40_000.1,
        "device": {
            "measurements": {
                "co2": 805.0
            }
        }
    }));

    assert_eq!(snapshot.co2, Some(805.0));
}

#[test]
fn invalid_top_level_aqi_uses_later_valid_alternate_candidate() {
    let snapshot = parse_snapshot(&json!({
        "aqi": 500.1,
        "usAqi": 42.0,
        "pm02": 35.4
    }));

    assert_eq!(snapshot.aqi, Some(42.0));
}

#[test]
fn invalid_top_level_aqi_uses_later_valid_nested_candidate() {
    let snapshot = parse_snapshot(&json!({
        "aqi": 500.1,
        "pm02": 35.4,
        "device": {
            "measurements": {
                "aqi": 37.0
            }
        }
    }));

    assert_eq!(snapshot.aqi, Some(37.0));
}

#[test]
fn valid_higher_priority_top_level_candidates_still_win() {
    let snapshot = parse_snapshot(&json!({
        "rco2": 610.0,
        "co2": 805.0,
        "pm02": 7.4,
        "pm2_5": 12.3,
        "device": {
            "measurements": {
                "co2": 1200.0,
                "pm02": 44.0,
                "aqi": 91.0
            }
        },
        "aqi": 42.0
    }));

    assert_eq!(snapshot.co2, Some(610.0));
    assert_eq!(snapshot.pm25, Some(7.4));
    assert_eq!(snapshot.aqi, Some(42.0));
}

#[test]
fn valid_explicit_aqi_still_wins_over_calculated_pm25_aqi() {
    let snapshot = parse_snapshot(&json!({
        "aqi": 42.0,
        "pm02": 35.4
    }));

    assert_eq!(snapshot.pm25, Some(35.4));
    assert_eq!(snapshot.aqi, Some(42.0));
}

#[test]
fn top_level_raw_readings_beat_nested_compensated_while_same_level_compensated_wins() {
    let top_level_raw = parse_snapshot(&json!({
        "pm02": 8.2,
        "atmp": 22.4,
        "rhum": 47.5,
        "device": {
            "measurements": {
                "pm02Compensated": 35.4,
                "atmpCompensated": 30.5,
                "rhumCompensated": 77.7
            }
        }
    }));

    assert_eq!(top_level_raw.pm25, Some(8.2));
    assert_eq!(top_level_raw.temperature_c, Some(22.4));
    assert_eq!(top_level_raw.humidity, Some(47.5));

    let same_level_compensated = parse_snapshot(&json!({
        "pm02": 8.2,
        "pm02Compensated": 5.1,
        "atmp": 22.4,
        "atmpCompensated": 21.8,
        "rhum": 47.5,
        "rhumCompensated": 49.0,
        "device": {
            "measurements": {
                "pm02Compensated": 35.4
            }
        }
    }));

    assert_eq!(same_level_compensated.pm25, Some(5.1));
    assert_eq!(same_level_compensated.temperature_c, Some(21.8));
    assert_eq!(same_level_compensated.humidity, Some(49.0));
}
