//! The `--json` renderer.
//!
//! This output is a contract with whatever is parsing it, so the shape is
//! defined by explicit structs rather than assembled ad hoc: a field that
//! disappears or gets renamed here breaks somebody's script.

use std::borrow::Cow;

use serde::Serialize;
use serde_json::Value;

use crate::output::OutputMetadata;
use crate::sensors::{Metric, SensorSnapshot, metrics};
use crate::terminal_text::escape_json_control_chars;

#[derive(Debug, Serialize)]
struct JsonOutput<'a> {
    device_url: Option<&'a str>,
    last_update: Option<&'a str>,
    fetch_duration_ms: Option<u64>,
    snapshot: SensorSnapshot,
    metrics: Vec<JsonMetric>,
}

#[derive(Debug, Serialize)]
struct JsonMetric {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    value: Option<f64>,
    formatted_value: Option<String>,
    status: crate::sensors::Status,
    status_label: &'static str,
    trend: crate::sensors::Trend,
}

fn build_output<'a>(
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
    metadata: OutputMetadata<'a>,
) -> JsonOutput<'a> {
    let sanitized = snapshot.sanitized();
    let rows = metrics(&sanitized, previous);

    JsonOutput {
        device_url: metadata.device_url,
        last_update: metadata.last_update,
        fetch_duration_ms: metadata
            .fetch_duration
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
        snapshot: sanitized,
        metrics: rows.iter().map(JsonMetric::from).collect(),
    }
}

pub fn render_value(
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
    metadata: OutputMetadata<'_>,
) -> Value {
    let output = build_output(snapshot, previous, metadata);
    serde_json::to_value(output).expect("normalized sensor output is serializable")
}

pub fn render_pretty(
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
    metadata: OutputMetadata<'_>,
) -> serde_json::Result<String> {
    let output = build_output(snapshot, previous, metadata);
    let raw = serde_json::to_string_pretty(&output)?;
    Ok(match escape_json_control_chars(&raw) {
        Cow::Borrowed(_) => raw,
        Cow::Owned(escaped) => escaped,
    })
}

impl From<&Metric> for JsonMetric {
    fn from(metric: &Metric) -> Self {
        Self {
            key: metric.key,
            label: metric.label,
            unit: metric.unit,
            value: metric.value,
            formatted_value: metric.formatted_value.clone(),
            status: metric.status,
            status_label: metric.status.label(),
            trend: metric.trend,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_missing_values_as_null() {
        let output = render_value(
            &SensorSnapshot::default(),
            None,
            OutputMetadata {
                device_url: Some("http://192.168.1.201"),
                last_update: Some("2026-06-21T12:00:00Z"),
                fetch_duration: Some(std::time::Duration::from_millis(42)),
            },
        );

        assert_eq!(output["device_url"], "http://192.168.1.201");
        assert_eq!(output["last_update"], "2026-06-21T12:00:00Z");
        assert_eq!(output["fetch_duration_ms"], 42);
        assert_eq!(output["snapshot"]["aqi"], Value::Null);
        assert_eq!(output["snapshot"]["pm25"], Value::Null);
        assert_eq!(output["metrics"][0]["key"], "aqi");
        assert_eq!(output["metrics"][0]["value"], Value::Null);
        assert_eq!(output["metrics"][0]["formatted_value"], Value::Null);
    }

    #[test]
    fn renders_same_metric_set_with_status_and_trend() {
        let current = SensorSnapshot {
            aqi: Some(42.0),
            co2: Some(650.0),
            ..SensorSnapshot::default()
        };
        let previous = SensorSnapshot {
            aqi: Some(45.0),
            co2: Some(650.0),
            ..SensorSnapshot::default()
        };

        let output = render_value(&current, Some(&previous), OutputMetadata::default());

        assert_eq!(output["metrics"].as_array().unwrap().len(), 10);
        assert_eq!(
            output["metrics"][0],
            json!({
                "key": "aqi",
                "label": "AQI",
                "unit": "",
                "value": 42.0,
                "formatted_value": "42",
                "status": "good",
                "status_label": "Good",
                "trend": "down"
            })
        );
        assert_eq!(output["metrics"][1]["trend"], "stable");
    }

    #[test]
    fn renders_non_finite_values_as_null_with_unknown_status_and_trend() {
        let previous = SensorSnapshot {
            aqi: Some(42.0),
            co2: Some(650.0),
            ..SensorSnapshot::default()
        };

        for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let current = SensorSnapshot {
                aqi: Some(non_finite),
                co2: Some(non_finite),
                ..SensorSnapshot::default()
            };

            let output = render_value(&current, Some(&previous), OutputMetadata::default());

            for index in [0, 1] {
                assert_eq!(output["metrics"][index]["value"], Value::Null);
                assert_eq!(output["metrics"][index]["formatted_value"], Value::Null);
                assert_eq!(output["metrics"][index]["status"], "unknown");
                assert_eq!(output["metrics"][index]["trend"], "unknown");
            }
        }
    }

    #[test]
    fn handles_duration_max_without_panicking_in_value_and_pretty_renderers() {
        let metadata = OutputMetadata {
            device_url: Some("http://192.168.1.201"),
            last_update: Some("2026-06-21T12:00:00Z"),
            fetch_duration: Some(std::time::Duration::MAX),
        };
        let snapshot = SensorSnapshot {
            aqi: Some(42.0),
            ..SensorSnapshot::default()
        };

        let value = render_value(&snapshot, None, metadata);
        assert_eq!(value["fetch_duration_ms"], json!(u64::MAX));

        let pretty = render_pretty(&snapshot, None, metadata).expect("pretty JSON should succeed");
        let parsed: Value =
            serde_json::from_str(&pretty).expect("pretty output must be valid JSON");
        assert_eq!(parsed, value);
    }

    #[test]
    fn snapshot_and_metrics_agree_on_non_finite_out_of_range_and_signed_zero_values() {
        let raw = SensorSnapshot {
            aqi: Some(-1.0),
            co2: Some(50_000.0),
            pm25: Some(f64::NAN),
            pm1: Some(f64::INFINITY),
            pm10: Some(f64::NEG_INFINITY),
            pm03_count: Some(2_000_000.0),
            tvoc: Some(501.0),
            nox: Some(-0.0),
            temperature_c: Some(120.0),
            humidity: Some(45.5),
        };

        let value = render_value(&raw, None, OutputMetadata::default());
        let pretty = render_pretty(&raw, None, OutputMetadata::default())
            .expect("sanitized snapshot should serialize cleanly");
        let parsed: Value =
            serde_json::from_str(&pretty).expect("pretty output must be valid JSON");
        assert_eq!(parsed, value);
        assert!(!pretty.contains("-0.0"), "{pretty}");

        let snapshot_obj = value["snapshot"].as_object().expect("snapshot object");
        let metric_rows = value["metrics"].as_array().expect("metrics array");
        assert_eq!(metric_rows.len(), snapshot_obj.len());

        for row in metric_rows {
            let key = row["key"].as_str().expect("metric key");
            assert_eq!(
                snapshot_obj.get(key),
                Some(&row["value"]),
                "snapshot.{key} must match metrics[{key}].value"
            );
        }

        assert_eq!(value["snapshot"]["aqi"], Value::Null);
        assert_eq!(value["snapshot"]["co2"], Value::Null);
        assert_eq!(value["snapshot"]["pm25"], Value::Null);
        assert_eq!(value["snapshot"]["pm1"], Value::Null);
        assert_eq!(value["snapshot"]["pm10"], Value::Null);
        assert_eq!(value["snapshot"]["pm03_count"], Value::Null);
        assert_eq!(value["snapshot"]["tvoc"], Value::Null);
        assert_eq!(value["snapshot"]["nox"], json!(0.0));
        assert_eq!(value["snapshot"]["temperature_c"], Value::Null);
        assert_eq!(value["snapshot"]["humidity"], json!(45.5));
    }

    #[test]
    fn render_pretty_escapes_del_and_c1_control_bytes_losslessly() {
        let device_url = "http://192.168.1.201/\u{009d}52;c;SGVsbG8=\u{009c}\u{009b}31m\u{007f}";
        let last_update = "2026-06-21T12:00:00Z\u{0080}\u{0085}\u{009f}";
        let metadata = OutputMetadata {
            device_url: Some(device_url),
            last_update: Some(last_update),
            fetch_duration: Some(std::time::Duration::from_millis(12)),
        };
        let snapshot = SensorSnapshot {
            aqi: Some(42.0),
            ..SensorSnapshot::default()
        };

        let pretty = render_pretty(&snapshot, None, metadata).expect("pretty JSON should render");
        assert!(
            !pretty
                .chars()
                .any(|ch| matches!(ch, '\u{007f}'..='\u{009f}')),
            "raw DEL/C1 control byte leaked into pretty JSON: {pretty:?}"
        );
        for escape in [
            "\\u007f", "\\u0080", "\\u0085", "\\u009b", "\\u009c", "\\u009d", "\\u009f",
        ] {
            assert!(
                pretty.contains(escape),
                "missing escape {escape} in {pretty}"
            );
        }

        let parsed: Value =
            serde_json::from_str(&pretty).expect("escaped pretty JSON must remain valid");
        let expected = render_value(&snapshot, None, metadata);
        assert_eq!(parsed, expected);
        assert_eq!(parsed["device_url"], device_url);
        assert_eq!(parsed["last_update"], last_update);
    }
}
