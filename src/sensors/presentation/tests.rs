//! Unit tests for sensor presentation rows, icons, trends, and sanitization.

use ratatui::text::Span;

use super::*;

#[test]
fn unknown_trend_displays_as_the_missing_value_placeholder() {
    // The text, JSON, and TUI renderers all go through this, so a drift
    // here would show three different placeholders for the same state.
    assert_eq!(Trend::Unknown.display_symbol(), MISSING_VALUE);
}

#[test]
fn known_trends_display_as_their_expected_symbols() {
    assert_eq!(Trend::Stable.display_symbol(), "-");
    assert_eq!(Trend::Up.display_symbol(), "up");
    assert_eq!(Trend::Down.display_symbol(), "down");
    for trend in [Trend::Stable, Trend::Up, Trend::Down] {
        assert_ne!(trend.display_symbol(), MISSING_VALUE);
    }
}

#[test]
fn builds_expected_metric_definitions() {
    let snapshot = SensorSnapshot {
        aqi: Some(42.0),
        co2: Some(612.0),
        pm25: Some(4.2),
        ..SensorSnapshot::default()
    };

    let built = metrics(&snapshot, None);

    // Ties the compile-time length to the list actually built. Without
    // this the two could drift apart silently: a cursor bounded by a
    // stale `LEN` would simply stop reaching the last rows.
    assert_eq!(built.len(), Metrics::LEN);
    assert_eq!(Metrics::LEN, 10);
    assert_eq!(built.aqi().label, "AQI");
    assert_eq!(built.aqi().formatted_value.as_deref(), Some("42"));

    let pm25 = built.by_key("pm25").expect("pm25 is one of the rows");
    assert_eq!(pm25.label, "PM2.5");
    assert_eq!(pm25.unit, "ug/m3");
    assert_eq!(built.get(MetricId::Pm25), pm25);
    assert_eq!(built.get(MetricId::Pm1).formatted_value, None);

    // AQI leads the list, which is what `aqi()` promises callers.
    assert_eq!(built.iter().next().map(|m| m.key), Some("aqi"));
}

#[test]
fn metric_id_lookup_matches_specs_and_by_key_for_every_variant() {
    let built = metrics(&SensorSnapshot::default(), None);
    let expected = [
        (MetricId::Aqi, "aqi"),
        (MetricId::Co2, "co2"),
        (MetricId::Pm25, "pm25"),
        (MetricId::Pm1, "pm1"),
        (MetricId::Pm10, "pm10"),
        (MetricId::Pm03Count, "pm03_count"),
        (MetricId::Tvoc, "tvoc"),
        (MetricId::Nox, "nox"),
        (MetricId::TemperatureC, "temperature_c"),
        (MetricId::Humidity, "humidity"),
    ];

    assert_eq!(MetricId::ALL.len(), expected.len());
    for (position, (id, expected_key)) in expected.into_iter().enumerate() {
        assert_eq!(MetricId::ALL[position], id);
        assert_eq!(id.key(), expected_key);
        let row = built.get(id);
        assert_eq!(row.key, expected_key);
        assert_eq!(built.by_key(expected_key), Some(row));
    }
}

#[test]
fn calculates_trends_against_previous_snapshot() {
    let current = SensorSnapshot {
        aqi: Some(50.0),
        co2: Some(750.0),
        pm25: Some(10.0),
        humidity: None,
        ..SensorSnapshot::default()
    };
    let previous = SensorSnapshot {
        aqi: Some(50.0),
        co2: Some(800.0),
        pm25: Some(9.0),
        humidity: Some(45.0),
        ..SensorSnapshot::default()
    };

    let built = metrics(&current, Some(&previous));

    assert_eq!(built.aqi().trend, Trend::Stable);
    assert_eq!(built.get(MetricId::Co2).trend, Trend::Down);
    assert_eq!(built.get(MetricId::Pm25).trend, Trend::Up);
    assert_eq!(built.get(MetricId::Humidity).trend, Trend::Unknown);
}

#[test]
fn non_finite_readings_are_treated_as_missing_in_metrics_series_and_trends() {
    let baseline = SensorSnapshot {
        aqi: Some(40.0),
        co2: Some(700.0),
        pm25: Some(8.0),
        ..SensorSnapshot::default()
    };

    for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let poisoned = SensorSnapshot {
            aqi: Some(non_finite),
            co2: Some(non_finite),
            pm25: Some(non_finite),
            ..SensorSnapshot::default()
        };

        let built = metrics(&poisoned, Some(&baseline));
        for id in [MetricId::Aqi, MetricId::Co2, MetricId::Pm25] {
            let row = built.get(id);
            assert_eq!(row.value, None, "{id:?} kept non-finite value {non_finite}");
            assert_eq!(row.formatted_value, None);
            assert_eq!(row.display_value(), MISSING_VALUE);
            assert_eq!(row.status, Status::Unknown);
            assert_eq!(row.trend, Trend::Unknown);
        }

        // Non-finite previous reading must not fabricate a trend either.
        let with_bad_prev = metrics(&baseline, Some(&poisoned));
        assert_eq!(with_bad_prev.aqi().trend, Trend::Unknown);
        assert_eq!(with_bad_prev.get(MetricId::Co2).trend, Trend::Unknown);

        assert_eq!(
            series([&baseline, &poisoned], "co2"),
            vec![Some(700.0), None]
        );
    }

    // Even two finite values whose subtraction overflows to infinity must yield
    // Trend::Unknown rather than falling through to Trend::Down.
    assert_eq!(trend(Some(f64::MAX), Some(-f64::MAX)), Trend::Unknown);
    assert_eq!(trend(Some(-f64::MAX), Some(f64::MAX)), Trend::Unknown);
    assert_eq!(trend(Some(f64::NAN), Some(1.0)), Trend::Unknown);
}

/// Emoji-capable BMP symbols that terminals with emoji fallback fonts widen to
/// two cells even when `unicode-width` reports width 1.
fn is_bmp_emoji_capable(ch: char) -> bool {
    matches!(
        ch,
        '\u{25AA}'..='\u{25AB}'
            | '\u{25B6}'
            | '\u{25C0}'
            | '\u{25FB}'..='\u{25FE}'
            | '\u{2600}'..='\u{2604}'
            | '\u{260E}'
            | '\u{2611}'
            | '\u{2614}'..='\u{2615}'
            | '\u{2618}'
            | '\u{261D}'
            | '\u{2620}'
            | '\u{2622}'..='\u{2623}'
            | '\u{2626}'
            | '\u{262A}'
            | '\u{262E}'..='\u{262F}'
            | '\u{2638}'..='\u{263A}'
            | '\u{2640}'
            | '\u{2642}'
            | '\u{2648}'..='\u{2653}'
            | '\u{265F}'..='\u{2660}'
            | '\u{2663}'
            | '\u{2665}'..='\u{2666}'
            | '\u{2668}'
            | '\u{267B}'
            | '\u{267E}'..='\u{267F}'
            | '\u{2692}'..='\u{2697}'
            | '\u{2699}'
            | '\u{269B}'..='\u{269C}'
            | '\u{26A0}'..='\u{26A1}'
            | '\u{26A7}'
            | '\u{26AA}'..='\u{26AB}'
            | '\u{26B0}'..='\u{26B1}'
            | '\u{26BD}'..='\u{26BE}'
            | '\u{26C4}'..='\u{26C5}'
            | '\u{26C8}'
            | '\u{26CE}'..='\u{26CF}'
            | '\u{26D1}'
            | '\u{26D3}'..='\u{26D4}'
            | '\u{26E9}'..='\u{26EA}'
            | '\u{26F0}'..='\u{26F5}'
            | '\u{26F7}'..='\u{26FA}'
            | '\u{26FD}'
            | '\u{2702}'
            | '\u{2705}'
            | '\u{2708}'..='\u{270D}'
            | '\u{270F}'
            | '\u{2712}'
            | '\u{2714}'
            | '\u{2716}'
            | '\u{271D}'
            | '\u{2721}'
            | '\u{2728}'
            | '\u{2733}'..='\u{2734}'
            | '\u{2744}'
            | '\u{2747}'
            | '\u{274C}'
            | '\u{274E}'
            | '\u{2753}'..='\u{2755}'
            | '\u{2757}'
            | '\u{2763}'..='\u{2764}'
            | '\u{2795}'..='\u{2797}'
            | '\u{27A1}'
            | '\u{27B0}'
            | '\u{27BF}'
    )
}

#[test]
fn plain_icons_are_single_width_non_pua_non_emoji_bmp_characters() {
    let built = metrics(&SensorSnapshot::default(), None);

    for row in built.iter() {
        let plain = row.icon.plain;
        let mut chars = plain.chars();
        let ch = chars
            .next()
            .expect("every metric has a non-empty plain icon");
        assert!(
            chars.next().is_none(),
            "{} plain icon `{plain}` must be a single character",
            row.key
        );
        assert!(
            u32::from(ch) <= 0xFFFF,
            "{} plain icon U+{:X} must be in the BMP",
            row.key,
            u32::from(ch)
        );
        assert!(
            !('\u{E000}'..='\u{F8FF}').contains(&ch),
            "{} plain icon U+{:X} must not be in the Private Use Area",
            row.key,
            u32::from(ch)
        );
        assert!(
            !is_bmp_emoji_capable(ch),
            "{} plain icon U+{:X} must not be an emoji-capable codepoint",
            row.key,
            u32::from(ch)
        );
        assert_eq!(
            Span::raw(plain).width(),
            1,
            "{} plain icon `{plain}` must occupy exactly 1 cell",
            row.key
        );
    }
}

#[test]
fn metric_id_from_key_from_index_and_metrics_slice_index_round_trip() {
    let snapshot = SensorSnapshot {
        aqi: Some(42.0),
        co2: Some(612.0),
        temperature_c: Some(21.5),
        ..SensorSnapshot::default()
    };
    let built = metrics(&snapshot, None);

    assert_eq!(built.as_slice().len(), Metrics::LEN);
    for (index, id) in MetricId::ALL.into_iter().enumerate() {
        assert_eq!(MetricId::from_index(index), Some(id));
        assert_eq!(MetricId::from_key(id.key()), Some(id));
        assert_eq!(&built[id], &built.as_slice()[index]);
        assert_eq!(metric_for(&snapshot, None, id), built[id]);
    }

    assert_eq!(MetricId::from_index(Metrics::LEN), None);
    assert_eq!(MetricId::from_key("unknown_metric"), None);

    let via_into_iter: Vec<&str> = (&built).into_iter().map(|metric| metric.key).collect();
    let via_slice: Vec<&str> = built.as_slice().iter().map(|metric| metric.key).collect();
    assert_eq!(via_into_iter, via_slice);
}

#[test]
fn series_for_and_presentation_enforce_domain_bounds_while_keeping_valid_high_values() {
    let invalid = SensorSnapshot {
        aqi: Some(-1.0),
        co2: Some(-500.0),
        pm25: Some(-10.0),
        temperature_c: Some(-100.0),
        humidity: Some(150.0),
        ..SensorSnapshot::default()
    };
    let extreme_valid = SensorSnapshot {
        co2: Some(3500.0),
        temperature_c: Some(55.0),
        ..SensorSnapshot::default()
    };

    let built_invalid = metrics(&invalid, None);
    for id in [
        MetricId::Aqi,
        MetricId::Co2,
        MetricId::Pm25,
        MetricId::TemperatureC,
        MetricId::Humidity,
    ] {
        assert_eq!(built_invalid[id].value, None);
        assert_eq!(built_invalid[id].display_value(), MISSING_VALUE);
        assert_eq!(built_invalid[id].status, Status::Unknown);
    }

    let built_valid = metrics(&extreme_valid, None);
    assert_eq!(built_valid[MetricId::Co2].value, Some(3500.0));
    assert_eq!(built_valid[MetricId::Co2].status, Status::VeryUnhealthy);
    assert_eq!(built_valid[MetricId::TemperatureC].value, Some(55.0));
    assert_eq!(built_valid[MetricId::TemperatureC].status, Status::Elevated);

    assert_eq!(
        series_for([&invalid, &extreme_valid], MetricId::Co2),
        vec![None, Some(3500.0)]
    );
    assert_eq!(
        series([&invalid, &extreme_valid], "temperature_c"),
        vec![None, Some(55.0)]
    );
    assert_eq!(series([&invalid, &extreme_valid], "does_not_exist"), vec![]);
}

#[test]
fn format_reading_guards_non_finite_and_normalizes_negative_zero() {
    let snapshot = SensorSnapshot {
        aqi: Some(-0.0),
        temperature_c: Some(-0.04),
        humidity: Some(-0.0),
        ..SensorSnapshot::default()
    };
    let built = metrics(&snapshot, None);

    assert_eq!(built[MetricId::Aqi].display_value(), "0");
    assert_eq!(built[MetricId::TemperatureC].display_value(), "0.0");
    assert_eq!(built[MetricId::Humidity].display_value(), "0.0");

    let temp = &built[MetricId::TemperatureC];
    for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(temp.format_reading(non_finite), MISSING_VALUE);
    }
    assert_eq!(temp.format_reading(-0.0), "0.0");
    assert_eq!(temp.format_reading(-0.04), "0.0");
    assert_eq!(temp.format_reading(-0.06), "-0.1");
    assert_eq!(temp.format_reading(-40.0), "-40.0");
    assert_eq!(built[MetricId::Aqi].format_reading(-0.4), "0");
}

#[test]
fn reading_text_formats_present_and_missing_values_with_or_without_units() {
    let populated = metrics(
        &SensorSnapshot {
            aqi: Some(42.0),
            co2: Some(612.0),
            temperature_c: Some(21.8),
            ..SensorSnapshot::default()
        },
        None,
    );
    assert_eq!(populated[MetricId::Aqi].reading_text(), "42");
    assert_eq!(populated[MetricId::Co2].reading_text(), "612 ppm");
    assert_eq!(populated[MetricId::TemperatureC].reading_text(), "21.8 C");

    let empty = metrics(&SensorSnapshot::default(), None);
    assert_eq!(empty[MetricId::Aqi].reading_text(), "--");
    assert_eq!(empty[MetricId::Co2].reading_text(), "-- ppm");
    assert_eq!(empty[MetricId::TemperatureC].reading_text(), "-- C");
}

#[test]
fn trend_deadband_matches_stable_epsilon_boundary() {
    assert_eq!(trend(Some(10.0 + 0.049), Some(10.0)), Trend::Stable);
    assert_eq!(trend(Some(10.0 - 0.049), Some(10.0)), Trend::Stable);
    assert_eq!(
        trend(Some(10.0 + TREND_STABLE_EPSILON), Some(10.0)),
        Trend::Up
    );
    assert_eq!(
        trend(Some(10.0 - TREND_STABLE_EPSILON), Some(10.0)),
        Trend::Down
    );
}
