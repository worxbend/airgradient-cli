//! Parsing a device measurement payload into a normalized snapshot.
//!
//! AirGradient firmware revisions and the local vs. cloud endpoints spell the
//! same reading differently, so every field is looked up through a list of
//! accepted key spellings and bounded to a physically plausible range. An
//! out-of-range or unparseable value becomes `None` rather than failing the
//! whole payload — one bad sensor must not blank the entire dashboard.
//!
//! Where the firmware reports a reading twice — the raw sensor output and the
//! corrected `…Compensated` value — the corrected one is what the monitor's
//! own display and the AirGradient dashboard show, so it is what this reports.
//! See [`preferred_value`] and [`display_shows_compensated_particulates`].

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const AQI_KEYS: &[&str] = &[
    "aqi",
    "pm02Aqi",
    "pm25Aqi",
    "pm2_5Aqi",
    "pm2_5_aqi",
    "usAqi",
    "us_aqi",
];
const CO2_KEYS: &[&str] = &["rco2", "co2", "co2Ppm", "co2_ppm"];
/// Corrected particulate readings, added in firmware 3.1.4.
///
/// AirGradient applies a correction algorithm to the raw sensor output, and
/// that corrected number is what the monitor's own display and the AirGradient
/// dashboard show. Only `pm02Compensated` is documented today; the PM1 and
/// PM10 spellings are listed for firmware that reports them, and cost nothing
/// when it does not.
const PM25_COMPENSATED_KEYS: &[&str] = &["pm02Compensated", "pm25Compensated", "pm2_5Compensated"];
const PM1_COMPENSATED_KEYS: &[&str] = &["pm01Compensated", "pm1Compensated"];
const PM10_COMPENSATED_KEYS: &[&str] = &["pm10Compensated"];

const PM25_KEYS: &[&str] = &["pm02", "pm2_5", "pm25", "pm2.5", "pm2_5_ugm3"];
const PM1_KEYS: &[&str] = &["pm01", "pm1", "pm1_0", "pm1.0", "pm1_0_ugm3"];
const PM10_KEYS: &[&str] = &["pm10", "pm10_0", "pm10.0", "pm10_ugm3"];

/// The firmware's own switch for whether the monitor's display shows corrected
/// particulate values. Absent on firmware that predates it.
const DISPLAY_COMPENSATED_KEY: &str = "monitorDisplayCompensatedValues";
const PM03_COUNT_KEYS: &[&str] = &[
    "pm003Count",
    "pm03Count",
    "pm0_3Count",
    "pm0.3Count",
    "pm003_count",
    "pm0_3_count",
];
const TEMPERATURE_COMPENSATED_KEYS: &[&str] = &[
    "atmpCompensated",
    "temperatureCompensated",
    "temperature_compensated",
    "tempCompensated",
];
const TEMPERATURE_KEYS: &[&str] = &[
    "atmp",
    "temperature",
    "temperatureC",
    "temperature_c",
    "temp",
];
const HUMIDITY_COMPENSATED_KEYS: &[&str] = &[
    "rhumCompensated",
    "humidityCompensated",
    "humidity_compensated",
];
const HUMIDITY_KEYS: &[&str] = &["rhum", "humidity", "relativeHumidity", "relative_humidity"];
const TVOC_KEYS: &[&str] = &["tvocIndex", "tvoc", "vocIndex", "voc_index", "tvoc_index"];
const NOX_KEYS: &[&str] = &["noxIndex", "nox", "nox_index"];

// Parser domain limits reject impossible transport/glitch values before they reach
// shared presentation. The caps intentionally sit above normal threshold ranges.
pub(super) const AQI_BOUNDS: (f64, f64) = (0.0, 500.0);
pub(super) const CO2_BOUNDS: (f64, f64) = (0.0, 40_000.0);
pub(super) const TVOC_BOUNDS: (f64, f64) = (0.0, 500.0);
pub(super) const NOX_BOUNDS: (f64, f64) = (0.0, 500.0);
pub(super) const PM_MASS_BOUNDS: (f64, f64) = (0.0, 1_000.0);
pub(super) const PM03_COUNT_BOUNDS: (f64, f64) = (0.0, 1_000_000.0);
pub(super) const TEMPERATURE_BOUNDS: (f64, f64) = (-40.0, 85.0);
pub(super) const HUMIDITY_BOUNDS: (f64, f64) = (0.0, 100.0);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SensorSnapshot {
    pub aqi: Option<f64>,
    pub co2: Option<f64>,
    pub pm25: Option<f64>,
    pub pm1: Option<f64>,
    pub pm10: Option<f64>,
    pub pm03_count: Option<f64>,
    pub tvoc: Option<f64>,
    pub nox: Option<f64>,
    pub temperature_c: Option<f64>,
    pub humidity: Option<f64>,
}

/// Wire shape for [`SensorSnapshot`] serialization and deserialization so
/// every emitted, persisted, or externally supplied snapshot passes through
/// [`SensorSnapshot::sanitized`].
#[derive(Serialize, Deserialize)]
struct RawSensorSnapshot {
    aqi: Option<f64>,
    co2: Option<f64>,
    pm25: Option<f64>,
    pm1: Option<f64>,
    pm10: Option<f64>,
    pm03_count: Option<f64>,
    tvoc: Option<f64>,
    nox: Option<f64>,
    temperature_c: Option<f64>,
    humidity: Option<f64>,
}

impl From<SensorSnapshot> for RawSensorSnapshot {
    fn from(snapshot: SensorSnapshot) -> Self {
        Self {
            aqi: snapshot.aqi,
            co2: snapshot.co2,
            pm25: snapshot.pm25,
            pm1: snapshot.pm1,
            pm10: snapshot.pm10,
            pm03_count: snapshot.pm03_count,
            tvoc: snapshot.tvoc,
            nox: snapshot.nox,
            temperature_c: snapshot.temperature_c,
            humidity: snapshot.humidity,
        }
    }
}

impl Serialize for SensorSnapshot {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        RawSensorSnapshot::from(self.sanitized()).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SensorSnapshot {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawSensorSnapshot::deserialize(deserializer)?;
        Ok(Self {
            aqi: raw.aqi,
            co2: raw.co2,
            pm25: raw.pm25,
            pm1: raw.pm1,
            pm10: raw.pm10,
            pm03_count: raw.pm03_count,
            tvoc: raw.tvoc,
            nox: raw.nox,
            temperature_c: raw.temperature_c,
            humidity: raw.humidity,
        }
        .sanitized())
    }
}

impl SensorSnapshot {
    /// Returns a copy with every field validated against the physical sensor
    /// domain bounds: non-finite or out-of-range values become `None`, and
    /// negative zero (`-0.0`) is canonicalized to `0.0`.
    pub fn sanitized(&self) -> Self {
        Self {
            aqi: sanitize_bound(self.aqi, AQI_BOUNDS),
            co2: sanitize_bound(self.co2, CO2_BOUNDS),
            pm25: sanitize_bound(self.pm25, PM_MASS_BOUNDS),
            pm1: sanitize_bound(self.pm1, PM_MASS_BOUNDS),
            pm10: sanitize_bound(self.pm10, PM_MASS_BOUNDS),
            pm03_count: sanitize_bound(self.pm03_count, PM03_COUNT_BOUNDS),
            tvoc: sanitize_bound(self.tvoc, TVOC_BOUNDS),
            nox: sanitize_bound(self.nox, NOX_BOUNDS),
            temperature_c: sanitize_bound(self.temperature_c, TEMPERATURE_BOUNDS),
            humidity: sanitize_bound(self.humidity, HUMIDITY_BOUNDS),
        }
    }

    pub fn from_airgradient_payload(payload: &Value) -> Self {
        let corrected_particulates = display_shows_compensated_particulates(payload);
        // The one reading whose source is a runtime choice, so the switch is
        // read here rather than passed down into a helper as a flag.
        let particulate = |compensated_keys, raw_keys| {
            if corrected_particulates {
                preferred_value(payload, compensated_keys, raw_keys, PM_MASS_BOUNDS)
            } else {
                find_bounded_number(payload, raw_keys, PM_MASS_BOUNDS)
            }
        };

        let pm25 = particulate(PM25_COMPENSATED_KEYS, PM25_KEYS);
        let explicit_aqi = find_bounded_number(payload, AQI_KEYS, AQI_BOUNDS);

        Self {
            aqi: explicit_aqi.or_else(|| pm25.map(us_aqi_from_pm25)),
            co2: find_bounded_number(payload, CO2_KEYS, CO2_BOUNDS),
            pm25,
            pm1: particulate(PM1_COMPENSATED_KEYS, PM1_KEYS),
            pm10: particulate(PM10_COMPENSATED_KEYS, PM10_KEYS),
            pm03_count: find_bounded_number(payload, PM03_COUNT_KEYS, PM03_COUNT_BOUNDS),
            tvoc: find_bounded_number(payload, TVOC_KEYS, TVOC_BOUNDS),
            nox: find_bounded_number(payload, NOX_KEYS, NOX_BOUNDS),
            // Temperature and humidity always prefer the corrected reading:
            // the firmware's display switch is documented as covering the
            // particulate values only.
            temperature_c: preferred_value(
                payload,
                TEMPERATURE_COMPENSATED_KEYS,
                TEMPERATURE_KEYS,
                TEMPERATURE_BOUNDS,
            ),
            humidity: preferred_value(
                payload,
                HUMIDITY_COMPENSATED_KEYS,
                HUMIDITY_KEYS,
                HUMIDITY_BOUNDS,
            ),
        }
    }
}

pub(super) fn sanitize_bound(value: Option<f64>, bounds: (f64, f64)) -> Option<f64> {
    let (min, max) = bounds;
    value
        .filter(|v| v.is_finite() && (min..=max).contains(v))
        .map(canonicalize_zero)
}

fn canonicalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

/// Reads a measurement the firmware reports twice — raw and corrected —
/// preferring the corrected one at each object level before descending.
///
/// Checking both groups at the current level keeps a valid top-level raw
/// reading ahead of a stale or nested compensated value, while still letting a
/// same-level corrected reading win — and falling back to the same-level raw
/// reading when the corrected value is out of range.
///
/// A caller that wants the raw reading regardless asks
/// [`find_bounded_number`] for it directly; that is a different question, not
/// a mode of this one.
fn preferred_value(
    payload: &Value,
    compensated_keys: &[&str],
    raw_keys: &[&str],
    bounds: (f64, f64),
) -> Option<f64> {
    find_bounded_number_in_groups(payload, &[compensated_keys, raw_keys], bounds)
}

/// Whether to report the corrected particulate readings, mirroring what the
/// monitor itself is showing.
///
/// The device applies a correction algorithm to the raw particulate sensor
/// output, and `monitorDisplayCompensatedValues` says whether its own display
/// uses the result. Following that switch is the whole point: a dashboard that
/// disagrees with the number on the monitor standing next to it is worse than
/// one that is arguably less accurate. Firmware that does not report the
/// switch at all gets the corrected values, which is what the AirGradient
/// dashboard and app show.
fn display_shows_compensated_particulates(payload: &Value) -> bool {
    find_bool(payload, DISPLAY_COMPENSATED_KEY).unwrap_or(true)
}

/// Finds a boolean anywhere in the payload, accepting the `"true"`/`"false"`
/// strings some firmware revisions emit for the same field.
fn find_bool(value: &Value, wanted: &str) -> Option<bool> {
    match value {
        Value::Object(map) => find_bool_in_map(map, wanted).or_else(|| {
            map.values()
                .filter(|child| matches!(child, Value::Object(_) | Value::Array(_)))
                .find_map(|child| find_bool(child, wanted))
        }),
        Value::Array(items) => items.iter().find_map(|child| find_bool(child, wanted)),
        _ => None,
    }
}

/// Prefers the exact canonical key before fuzzy siblings so ASCII-earlier
/// variants (such as uppercase keys in `serde_json::Map`'s `BTreeMap`) cannot
/// shadow the canonical field.
fn find_bool_in_map(map: &serde_json::Map<String, Value>, wanted: &str) -> Option<bool> {
    if let Some(found) = map.get(wanted).and_then(value_as_bool) {
        return Some(found);
    }

    map.iter()
        .filter(|(key, _)| key.as_str() != wanted && keys_match(wanted, key))
        .find_map(|(_, found)| value_as_bool(found))
}

fn value_as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("true") {
                Some(true)
            } else if trimmed.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn parse_snapshot(payload: &Value) -> SensorSnapshot {
    SensorSnapshot::from_airgradient_payload(payload)
}

pub fn us_aqi_from_pm25(pm25: f64) -> f64 {
    if !pm25.is_finite() || pm25 < 0.0 {
        return 0.0;
    }

    let truncated = (pm25 * 10.0).floor() / 10.0;
    let breakpoints = [
        (0.0, 9.0, 0.0, 50.0),
        (9.1, 35.4, 51.0, 100.0),
        (35.5, 55.4, 101.0, 150.0),
        (55.5, 125.4, 151.0, 200.0),
        (125.5, 225.4, 201.0, 300.0),
        (225.5, 325.4, 301.0, 500.0),
    ];

    for (c_low, c_high, i_low, i_high) in breakpoints {
        if (c_low..=c_high).contains(&truncated) {
            return (((i_high - i_low) / (c_high - c_low)) * (truncated - c_low) + i_low).round();
        }
    }

    500.0
}

/// Finds the first number in `value` reachable under any of `keys` and within
/// `bounds.0..=bounds.1`, searching nested objects and arrays.
fn find_bounded_number(value: &Value, keys: &[&str], bounds: (f64, f64)) -> Option<f64> {
    find_bounded_number_in_groups(value, &[keys], bounds)
}

/// Searches `key_groups` in priority order at each object level before
/// descending into nested objects or arrays.
fn find_bounded_number_in_groups(
    value: &Value,
    key_groups: &[&[&str]],
    bounds: (f64, f64),
) -> Option<f64> {
    match value {
        Value::Object(map) => key_groups
            .iter()
            .flat_map(|group| group.iter().copied())
            .find_map(|wanted| find_bounded_number_in_map(map, wanted, bounds))
            .or_else(|| {
                map.values().find_map(|child| {
                    matches!(child, Value::Object(_) | Value::Array(_))
                        .then(|| find_bounded_number_in_groups(child, key_groups, bounds))
                        .flatten()
                })
            }),
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_bounded_number_in_groups(child, key_groups, bounds)),
        _ => None,
    }
}

/// Prefers the exact canonical key before fuzzy siblings so ASCII-earlier
/// variants (uppercase or punctuation spellings) cannot shadow it.
fn find_bounded_number_in_map(
    map: &serde_json::Map<String, Value>,
    wanted: &str,
    bounds: (f64, f64),
) -> Option<f64> {
    let (min, max) = bounds;
    let parse_in_bounds =
        |value: &Value| value_as_number(value).filter(|number| (min..=max).contains(number));

    if let Some(found) = map.get(wanted).and_then(parse_in_bounds) {
        return Some(found);
    }

    map.iter()
        .filter(|(key, _)| key.as_str() != wanted && keys_match(wanted, key))
        .find_map(|(_, value)| parse_in_bounds(value))
}

fn value_as_number(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    parsed
        .filter(|value| value.is_finite())
        .map(canonicalize_zero)
}

/// Compares a wanted key against a payload key without heap allocation.
///
/// Both the ASCII-alphanumeric lowercase stream and the ordered digit runs
/// must match, so `pm02` matches `pm_02` and `PM 02` without matching `pm2`
/// or `pm025`.
fn keys_match(expected: &str, actual: &str) -> bool {
    actual.eq_ignore_ascii_case(expected)
        || (normalized_bytes(expected).eq(normalized_bytes(actual))
            && NumericRuns::new(expected).eq(NumericRuns::new(actual)))
}

fn normalized_bytes(key: &str) -> impl Iterator<Item = u8> + '_ {
    key.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| byte.to_ascii_lowercase())
}

/// Yields consecutive ASCII digit runs from a key slice with zero allocation.
struct NumericRuns<'a> {
    rest: &'a str,
}

impl<'a> NumericRuns<'a> {
    fn new(key: &'a str) -> Self {
        Self { rest: key }
    }
}

impl<'a> Iterator for NumericRuns<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.rest.as_bytes();
        let start = bytes.iter().position(u8::is_ascii_digit)?;
        let after_start = &bytes[start..];
        let len = after_start
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(after_start.len());
        let run = &self.rest[start..start + len];
        self.rest = &self.rest[start + len..];
        Some(run)
    }
}
