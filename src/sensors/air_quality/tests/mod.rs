//! Unit tests for AirGradient payload parsing, alias precedence, and key
//! matching.

mod aqi_and_bounds;

use super::*;

use serde_json::json;

#[test]
fn parses_current_airgradient_sample_fields() {
    let payload = json!({
        "rco2": 612,
        "pm02": 7.4,
        "pm01": 4.2,
        "pm10": 11.8,
        "pm003Count": 1234,
        "atmpCompensated": 22.6,
        "rhumCompensated": 48.1,
        "tvocIndex": 83,
        "noxIndex": 2
    });

    let snapshot = parse_snapshot(&payload);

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
fn searches_nested_values_and_parses_numeric_strings() {
    let payload = json!({
        "device": {
            "measurements": {
                "co2": "805",
                "pm2_5": "12.3",
                "temperature": "21.5"
            }
        }
    });

    let snapshot = parse_snapshot(&payload);

    assert_eq!(snapshot.co2, Some(805.0));
    assert_eq!(snapshot.pm25, Some(12.3));
    assert_eq!(snapshot.temperature_c, Some(21.5));
}

#[test]
fn preserves_missing_values_as_none() {
    let snapshot = parse_snapshot(&json!({ "rco2": 0 }));

    assert_eq!(snapshot.co2, Some(0.0));
    assert_eq!(snapshot.pm25, None);
    assert_eq!(snapshot.humidity, None);
}

#[test]
fn prefers_compensated_temperature_and_humidity() {
    let snapshot = parse_snapshot(&json!({
        "atmp": 19.0,
        "atmpCompensated": 20.5,
        "rhum": 39.0,
        "rhumCompensated": 44.0
    }));

    assert_eq!(snapshot.temperature_c, Some(20.5));
    assert_eq!(snapshot.humidity, Some(44.0));
}

#[test]
fn prefers_compensated_particulate_readings() {
    // What the monitor's own display and the AirGradient dashboard show is the
    // corrected value, so a dashboard reading the raw one disagrees with the
    // device standing next to it.
    let snapshot = parse_snapshot(&json!({
        "pm01": 4.2,
        "pm01Compensated": 3.8,
        "pm02": 7.4,
        "pm02Compensated": 5.1,
        "pm10": 11.8,
        "pm10Compensated": 10.2
    }));

    assert_eq!(snapshot.pm25, Some(5.1));
    assert_eq!(snapshot.pm1, Some(3.8));
    assert_eq!(snapshot.pm10, Some(10.2));
}

#[test]
fn derives_aqi_from_the_compensated_pm25_reading() {
    let snapshot = parse_snapshot(&json!({ "pm02": 35.5, "pm02Compensated": 9.0 }));

    assert_eq!(snapshot.pm25, Some(9.0));
    assert_eq!(snapshot.aqi, Some(50.0));
}

#[test]
fn honors_the_firmware_switch_for_uncompensated_display() {
    let snapshot = parse_snapshot(&json!({
        "pm02": 7.4,
        "pm02Compensated": 5.1,
        "monitorDisplayCompensatedValues": false
    }));

    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn accepts_the_display_switch_as_a_string() {
    let snapshot = parse_snapshot(&json!({
        "pm02": 7.4,
        "pm02Compensated": 5.1,
        "monitorDisplayCompensatedValues": "false"
    }));

    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn falls_back_to_the_raw_reading_when_the_compensated_one_is_out_of_range() {
    let snapshot = parse_snapshot(&json!({ "pm02": 7.4, "pm02Compensated": 1_000.1 }));

    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn top_level_raw_readings_beat_nested_compensated_fields() {
    let payload = json!({
        "pm01": 4.2,
        "pm02": 7.4,
        "pm02Compensated": 1_000.1,
        "pm10": 11.8,
        "atmp": 21.5,
        "rhum": 46.0,
        "nested": {
            "pm01Compensated": 99.0,
            "pm02Compensated": 88.0,
            "pm10Compensated": 77.0,
            "atmpCompensated": 33.0,
            "rhumCompensated": 80.0
        }
    });

    let snapshot = parse_snapshot(&payload);

    assert_eq!(snapshot.pm1, Some(4.2));
    assert_eq!(snapshot.pm25, Some(7.4));
    assert_eq!(snapshot.pm10, Some(11.8));
    assert_eq!(snapshot.temperature_c, Some(21.5));
    assert_eq!(snapshot.humidity, Some(46.0));
}

#[test]
fn nested_compensated_still_beats_nested_raw_when_top_level_is_absent() {
    let payload = json!({
        "device": {
            "measurements": {
                "pm02": 12.0,
                "pm02Compensated": 6.5,
                "atmp": 20.0,
                "atmpCompensated": 22.1,
                "rhum": 41.0,
                "rhumCompensated": 45.2
            }
        }
    });

    let snapshot = parse_snapshot(&payload);

    assert_eq!(snapshot.pm25, Some(6.5));
    assert_eq!(snapshot.temperature_c, Some(22.1));
    assert_eq!(snapshot.humidity, Some(45.2));
}

#[test]
fn does_not_mistake_neighboring_particulate_fields_for_the_reading() {
    // A real payload also carries `pm02Standard` (a different particle-count
    // basis) and `pm02Count`. Neither is the mass concentration this reports.
    let snapshot = parse_snapshot(&json!({
        "pm02Standard": 99.0,
        "pm02Count": 4321.0,
        "pm02": 7.4
    }));

    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn find_bool_skips_null_or_invalid_sibling_key_variant_for_valid_sibling() {
    let with_null_sibling = json!({
        "monitor_display_compensated_values": null,
        "monitorDisplayCompensatedValues": false,
        "pm02": 7.4,
        "pm02Compensated": 5.1
    });
    assert_eq!(parse_snapshot(&with_null_sibling).pm25, Some(7.4));

    let with_invalid_string_sibling = json!({
        "monitor_display_compensated_values": "maybe",
        "monitorDisplayCompensatedValues": "FALSE",
        "pm02": 7.4,
        "pm02Compensated": 5.1
    });
    assert_eq!(parse_snapshot(&with_invalid_string_sibling).pm25, Some(7.4));
}

#[test]
fn prefers_exact_canonical_keys_over_ascii_earlier_fuzzy_siblings() {
    // Uppercase and punctuation variants (`CO2`, `PM02`, `pm-02`,
    // `MONITOR_DISPLAY_COMPENSATED_VALUES`) sort ahead of lowercase canonical
    // keys in `serde_json::Map`'s `BTreeMap`. Exact keys must still win.
    let payload = json!({
        "CO2": 1999,
        "co2": 612,
        "PM02": 55.0,
        "pm-02": 44.0,
        "pm02": 7.4,
        "pm02Compensated": 5.1,
        "MONITOR_DISPLAY_COMPENSATED_VALUES": true,
        "monitorDisplayCompensatedValues": false
    });

    let snapshot = parse_snapshot(&payload);

    assert_eq!(snapshot.co2, Some(612.0));
    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn falls_back_to_fuzzy_sibling_when_exact_canonical_key_is_invalid() {
    let payload = json!({
        "co2": 50_000.0,
        "CO2": 612,
        "pm02": "NaN",
        "PM02": 7.4,
        "pm02Compensated": 5.1,
        "monitorDisplayCompensatedValues": "not-a-bool",
        "MONITOR_DISPLAY_COMPENSATED_VALUES": false
    });

    let snapshot = parse_snapshot(&payload);

    assert_eq!(snapshot.co2, Some(612.0));
    assert_eq!(snapshot.pm25, Some(7.4));
}

#[test]
fn tvoc_and_nox_prefer_explicit_index_aliases_over_bare_keys_in_mixed_payloads() {
    // Mixed payloads can carry raw/ppb `tvoc` alongside an explicit Sensirion
    // VOC index; thresholds classify the 0-500 index scale, so explicit index
    // aliases must take precedence over bare `tvoc` and `nox`.
    assert_eq!(
        parse_snapshot(&json!({ "tvoc": 420, "vocIndex": 83 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "tvoc": 420, "voc_index": 83 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "tvoc": 420, "tvoc_index": 83 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "tvoc": 420, "tvocIndex": 83 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "nox": 150, "nox_index": 2 })).nox,
        Some(2.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "nox": 150, "noxIndex": 2 })).nox,
        Some(2.0)
    );
}

#[test]
fn tvoc_and_nox_preserve_bare_key_fallback_when_index_is_absent_or_invalid() {
    assert_eq!(parse_snapshot(&json!({ "tvoc": 140 })).tvoc, Some(140.0));
    assert_eq!(parse_snapshot(&json!({ "nox": 15 })).nox, Some(15.0));
    assert_eq!(
        parse_snapshot(&json!({ "tvoc": 140, "vocIndex": 501 })).tvoc,
        Some(140.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "nox": 15, "nox_index": -1 })).nox,
        Some(15.0)
    );
}

#[test]
fn exact_canonical_aliases_beat_fuzzy_siblings_and_preserve_declared_precedence() {
    // Uppercase `TVOC_INDEX` / `NOX_INDEX` sort ahead of lowercase keys and
    // fuzzy-match earlier aliases (`tvocIndex` / `noxIndex`); checking all
    // exact keys in the group first lets canonical `tvoc_index` / `nox_index`
    // win instead of being shadowed.
    assert_eq!(
        parse_snapshot(&json!({ "TVOC_INDEX": 420, "tvoc_index": 83 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "NOX_INDEX": 150, "nox_index": 2 })).nox,
        Some(2.0)
    );

    // Declared precedence puts `pm25` ahead of `pm2.5`, even though `pm2_5`
    // precedes `pm25` and fuzzy-matches `pm2.5`.
    assert_eq!(
        parse_snapshot(&json!({ "pm25": 7.4, "pm2.5": 99.0 })).pm25,
        Some(7.4)
    );

    // Mixed index/bare payloads: exact index wins over fuzzy index and bare,
    // fuzzy index in the higher-priority group beats bare, and invalid fuzzy
    // index still falls back to bare.
    assert_eq!(
        parse_snapshot(&json!({ "TVOC_INDEX": 420, "tvoc_index": 83, "tvoc": 99 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "TVOC_INDEX": 83, "tvoc": 420 })).tvoc,
        Some(83.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "NOX_INDEX": 12, "nox": 150 })).nox,
        Some(12.0)
    );
    assert_eq!(
        parse_snapshot(&json!({ "TVOC_INDEX": 501, "tvoc": 140 })).tvoc,
        Some(140.0)
    );
}

#[test]
fn fuzzy_key_matching_rejects_unit_operator_and_non_ascii_suffixes() {
    let polluted = json!({
        "temp_\u{2109}": 72.0,
        "temperature_\u{2109}": 72.0,
        "co2_%": 0.04,
        "pm02_\u{0394}": 3.0,
        "co2_\u{00b1}": 50,
        "humidity_\u{ff05}": 45.0,
        "nox_µg": 12.0
    });

    assert_eq!(parse_snapshot(&polluted), SensorSnapshot::default());

    // Benign ASCII separators and casing remain accepted.
    assert_eq!(parse_snapshot(&json!({ "pm_02": 7.4 })).pm25, Some(7.4));
    assert_eq!(parse_snapshot(&json!({ "PM 02": 8.1 })).pm25, Some(8.1));
    assert_eq!(parse_snapshot(&json!({ "pm-02": 6.3 })).pm25, Some(6.3));
    assert_eq!(parse_snapshot(&json!({ "pm2.5": 9.2 })).pm25, Some(9.2));
    assert_eq!(
        parse_snapshot(&json!({
            "pm02": 7.4,
            "pm02Compensated": 5.1,
            "MONITOR_DISPLAY_COMPENSATED_VALUES": false
        }))
        .pm25,
        Some(7.4)
    );
}

#[test]
fn breadth_first_nested_lookup_prefers_shallower_objects_and_preserves_array_order() {
    let multi_branch = json!({
        "channels": {
            "1": {
                "pm02": 12.0
            }
        },
        "measurements": {
            "pm02Compensated": 5.1,
            "pm02": 7.4
        }
    });
    assert_eq!(parse_snapshot(&multi_branch).pm25, Some(5.1));

    let array_order = json!({
        "items": [
            { "pm02": 6.2 },
            { "pm02": 19.0 }
        ]
    });
    assert_eq!(parse_snapshot(&array_order).pm25, Some(6.2));

    let shallower_in_array = json!({
        "a": [
            { "deep": { "pm02": 99.0 } },
            { "pm02": 7.4 }
        ]
    });
    assert_eq!(parse_snapshot(&shallower_in_array).pm25, Some(7.4));
}
