//! Unit tests for Waybar live, stale, and offline JSON rendering.
//!
//! Template parsing, placeholder exhaustiveness, and templated rendering live
//! in [`template`].

mod template;

use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::*;

fn parse(rendered: &str) -> Value {
    serde_json::from_str(rendered).expect("waybar output should be JSON")
}

fn full_snapshot() -> SensorSnapshot {
    SensorSnapshot {
        aqi: Some(42.0),
        co2: Some(2500.0),
        pm25: Some(7.4),
        pm1: Some(1.2),
        pm10: Some(8.0),
        pm03_count: Some(100.0),
        tvoc: Some(50.0),
        nox: Some(1.0),
        temperature_c: Some(22.0),
        humidity: Some(45.0),
    }
}

#[test]
fn renders_a_full_reading_as_one_compact_object() {
    let rendered = render_live(
        &full_snapshot(),
        OutputMetadata {
            device_url: Some("http://monitor.local/"),
            ..OutputMetadata::default()
        },
    );
    let output = parse(&rendered);

    assert_eq!(
        output["text"],
        "AQI 42 · CO2 2500 ppm · PM2.5 7.4 ug/m3 · PM1.0 1.2 ug/m3 · PM10 8.0 ug/m3 · PM0.3 count 100 count/dL · TVOC 50 index · NOx 1 index · Temperature 22.0 C · Humidity 45.0 %"
    );
    assert_eq!(output["class"], "very_unhealthy");
    assert!(output["class"].is_string());
    assert_eq!(output["percentage"], 42);
    assert_eq!(
        output["tooltip"],
        "http://monitor.local/\nAQI 42 Good\nCO2 2500 ppm Very unhealthy\nPM2.5 7.4 ug/m3 Good\nPM1.0 1.2 ug/m3 Good\nPM10 8.0 ug/m3 Good\nPM0.3 count 100 count/dL Good\nTVOC 50 index Good\nNOx 1 index Good\nTemperature 22.0 C Good\nHumidity 45.0 % Good"
    );
    assert!(
        rendered
            .chars()
            .all(|ch| !('\u{e000}'..='\u{f8ff}').contains(&ch)),
        "waybar text must not use Nerd Font private-use icons"
    );
    assert!(!rendered.contains('↑') && !rendered.contains('↓'));
}

#[test]
fn a_missing_sensor_stays_the_missing_token() {
    let output = parse(&render_live(
        &SensorSnapshot {
            aqi: Some(10.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));

    let text = output["text"].as_str().expect("text");
    assert!(text.contains("PM2.5 -- ug/m3"), "{text}");
    assert!(text.contains("AQI 10"), "{text}");
    assert!(!text.contains("PM2.5 0"), "{text}");
    assert_eq!(output["percentage"], 10);
}

#[test]
fn comfort_does_not_set_the_class() {
    let output = parse(&render_live(
        &SensorSnapshot {
            aqi: Some(42.0),
            temperature_c: Some(40.0),
            humidity: Some(5.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));

    assert_eq!(output["class"], "good");
    let text = output["text"].as_str().expect("text");
    assert!(text.contains("Temperature 40.0 C"), "{text}");
    assert!(text.contains("Humidity 5.0 %"), "{text}");
}

#[test]
fn percentage_is_omitted_and_text_is_missing_token_for_non_finite_readings() {
    let missing = parse(&render_live(
        &SensorSnapshot {
            aqi: None,
            pm25: Some(7.4),
            co2: Some(900.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));
    assert!(missing.get("percentage").is_none());
    assert_eq!(missing["class"], "moderate");
    let text = missing["text"].as_str().expect("text");
    assert!(text.contains("AQI --"), "{text}");
    assert!(!text.contains("AQI 0"), "{text}");

    for reading in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let output = parse(&render_live(
            &SensorSnapshot {
                aqi: Some(reading),
                co2: Some(reading),
                ..SensorSnapshot::default()
            },
            OutputMetadata::default(),
        ));
        assert!(
            output.get("percentage").is_none(),
            "non-finite AQI must not become a percentage, got {output}"
        );
        let text = output["text"].as_str().expect("text");
        assert!(text.contains("AQI --"), "{text}");
        assert!(text.contains("CO2 -- ppm"), "{text}");
        assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
        assert_eq!(output["class"], "unknown");
    }
}

#[test]
fn percentage_rounds_ties_to_even_matching_formatted_aqi_text() {
    for (aqi, expected) in [(0.5, 0), (42.5, 42), (43.5, 44), (42.6, 43), (50.5, 50)] {
        let snapshot = SensorSnapshot {
            aqi: Some(aqi),
            ..SensorSnapshot::default()
        };
        let output = parse(&render_live(&snapshot, OutputMetadata::default()));
        assert_eq!(output["percentage"], expected, "for AQI {aqi}");

        let expected_text = format!("AQI {expected}");
        let text = output["text"].as_str().expect("text");
        assert!(
            text.starts_with(&expected_text),
            "text should start with `{expected_text}` for AQI {aqi}, got `{text}`"
        );
        let tooltip = output["tooltip"].as_str().expect("tooltip");
        assert!(
            tooltip.starts_with(&expected_text),
            "tooltip should start with `{expected_text}` for AQI {aqi}, got `{tooltip}`"
        );
    }
}

#[test]
fn offline_has_no_invented_readings() {
    let output = parse(&render_offline("device down"));
    assert_eq!(
        output,
        json!({
            "text": "offline",
            "tooltip": "device down",
            "class": "error"
        })
    );
}

#[test]
fn stale_reading_keeps_the_old_numbers_and_marks_them() {
    let output = parse(&render_stale(
        &SensorSnapshot {
            aqi: Some(80.0),
            co2: Some(2100.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata {
            device_url: Some("http://monitor.local/"),
            ..OutputMetadata::default()
        },
        "device down",
        "2m ago",
    ));

    let text = output["text"].as_str().expect("text");
    assert!(text.contains("AQI 80"), "{text}");
    assert!(text.contains("CO2 2100 ppm"), "{text}");
    assert!(text.ends_with(" · stale"), "{text}");
    assert_eq!(output["class"], json!(["very_unhealthy", "stale"]));
    assert_eq!(output["percentage"], 80);
    let tooltip = output["tooltip"].as_str().expect("tooltip");
    assert!(
        tooltip.starts_with("device down\n2m ago\nhttp://monitor.local/\n"),
        "{tooltip}"
    );
    assert!(!tooltip.to_ascii_lowercase().contains("success"));
}

#[test]
fn reading_age_uses_one_coarse_unit_and_clamps_the_future() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let age = |seconds_ago: u64| format_reading_age(now - Duration::from_secs(seconds_ago), now);

    assert_eq!(age(0), "0s ago");
    assert_eq!(age(59), "59s ago");
    assert_eq!(age(60), "1m ago");
    assert_eq!(age(3_599), "59m ago");
    assert_eq!(age(3_600), "1h ago");
    assert_eq!(age(86_400), "1d ago");
    assert_eq!(
        format_reading_age(now + Duration::from_secs(1), now),
        "just now"
    );
}

#[test]
fn signed_zero_and_out_of_range_sentinels_render_cleanly_in_waybar() {
    let signed_zero = parse(&render_live(
        &SensorSnapshot {
            aqi: Some(-0.0),
            temperature_c: Some(-0.04),
            humidity: Some(-0.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));
    let text = signed_zero["text"].as_str().expect("text");
    assert!(text.contains("AQI 0"), "{text}");
    assert!(text.contains("Temperature 0.0 C"), "{text}");
    assert!(text.contains("Humidity 0.0 %"), "{text}");
    assert!(!text.contains("-0"), "{text}");
    assert_eq!(signed_zero["percentage"], 0);
    assert_eq!(signed_zero["class"], "good");

    let sentinel = parse(&render_live(
        &SensorSnapshot {
            aqi: Some(-1.0),
            co2: Some(-500.0),
            pm25: Some(-10.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));
    let sentinel_text = sentinel["text"].as_str().expect("text");
    assert!(sentinel_text.contains("AQI --"), "{sentinel_text}");
    assert!(sentinel_text.contains("CO2 -- ppm"), "{sentinel_text}");
    assert!(sentinel_text.contains("PM2.5 -- ug/m3"), "{sentinel_text}");
    assert_eq!(sentinel["class"], "unknown");
    assert!(sentinel.get("percentage").is_none());
}

#[test]
fn out_of_domain_aqi_omits_percentage_renders_missing_and_classifies_unknown() {
    for invalid_aqi in [-0.01, -1.0, -500.0, f64::MIN, 500.01, 501.0, 1e20, f64::MAX] {
        let snapshot = SensorSnapshot {
            aqi: Some(invalid_aqi),
            ..SensorSnapshot::default()
        };

        let full = parse(&render_live(&snapshot, OutputMetadata::default()));
        assert!(
            full.get("percentage").is_none(),
            "AQI {invalid_aqi} must omit percentage, got {full}"
        );
        assert!(
            full["text"].as_str().expect("text").contains("AQI --"),
            "AQI {invalid_aqi} must render missing token, got {full}"
        );
        assert_eq!(full["class"], "unknown", "for AQI {invalid_aqi}");
    }

    let max_valid = parse(&render_live(
        &SensorSnapshot {
            aqi: Some(500.0),
            ..SensorSnapshot::default()
        },
        OutputMetadata::default(),
    ));
    assert_eq!(max_valid["percentage"], 500);
    assert!(
        max_valid["text"]
            .as_str()
            .expect("text")
            .contains("AQI 500")
    );
    assert_eq!(max_valid["class"], "very_unhealthy");
}

#[test]
fn waybar_encoder_escapes_del_and_c1_control_bytes_losslessly() {
    let payload = "http://monitor.local/\u{009d}52;c;SGVsbG8=\u{009c}\u{009b}31m\u{007f}\u{0080}";
    let age = "2m\u{0085}ago\u{007f}";
    let error = "down \u{009b}2J\u{007f}";
    let assert_escaped = |raw: &str| {
        assert!(
            !raw.chars().any(|ch| matches!(ch, '\u{007f}'..='\u{009f}')),
            "raw DEL/C1 control byte leaked into Waybar JSON: {raw:?}"
        );
    };

    let live_raw = render_live(
        &full_snapshot(),
        OutputMetadata {
            device_url: Some(payload),
            ..OutputMetadata::default()
        },
    );
    assert_escaped(&live_raw);
    let live = parse(&live_raw);
    assert!(
        live["tooltip"]
            .as_str()
            .expect("tooltip")
            .starts_with(payload),
        "live tooltip should round-trip losslessly"
    );

    let stale_raw = render_stale(
        &full_snapshot(),
        OutputMetadata {
            device_url: Some(payload),
            ..OutputMetadata::default()
        },
        error,
        age,
    );
    assert_escaped(&stale_raw);
    let stale = parse(&stale_raw);
    let stale_tooltip = stale["tooltip"].as_str().expect("stale tooltip");
    assert!(stale_tooltip.starts_with(&format!("{error}\n{age}\n{payload}\n")));

    let offline_raw = render_offline(error);
    assert_escaped(&offline_raw);
    let offline = parse(&offline_raw);
    assert_eq!(offline["tooltip"], error);
}
