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
//! Generic JSON traversal and fuzzy key matching live in [`lookup`].

mod lookup;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::lookup::{find_bool, find_bounded_number, find_bounded_number_in_groups};
use super::thresholds::{
    AQI_BOUNDS, CO2_BOUNDS, DomainBounds, HUMIDITY_BOUNDS, NOX_BOUNDS, PM_MASS_BOUNDS,
    PM03_COUNT_BOUNDS, TEMPERATURE_BOUNDS, TVOC_BOUNDS,
};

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
/// Sensirion SGP41 VOC Index aliases. Split into two priority groups so
/// explicit index spellings (including fuzzy case/punctuation variants) beat
/// bare `"tvoc"` in mixed payloads that carry raw/ppb `"tvoc"` alongside an
/// index reading, while still falling back to bare `"tvoc"` when no valid
/// index key is present.
const TVOC_INDEX_KEYS: &[&str] = &["tvocIndex", "tvoc_index", "vocIndex", "voc_index"];
const TVOC_BARE_KEYS: &[&str] = &["tvoc"];
/// Sensirion SGP41 NOx Index aliases; split like [`TVOC_INDEX_KEYS`] /
/// [`TVOC_BARE_KEYS`] so explicit index spellings precede bare `"nox"`.
const NOX_INDEX_KEYS: &[&str] = &["noxIndex", "nox_index"];
const NOX_BARE_KEYS: &[&str] = &["nox"];

/// US EPA PM2.5 AQI breakpoints (revised May 6, 2024; 40 CFR Part 58,
/// Appendix G).
///
/// Each tuple is `(c_low, c_high, i_low, i_high)` in ug/m3 and AQI units.
/// Per EPA calculation rules, PM2.5 is truncated (floored) to 0.1 ug/m3 before
/// linear interpolation, values above the final 325.4 ug/m3 breakpoint cap at
/// `500.0`, and negative or non-finite inputs floor to `0.0`.
const EPA_2024_PM25_AQI_BREAKPOINTS: [(f64, f64, f64, f64); 6] = [
    (0.0, 9.0, 0.0, 50.0),
    (9.1, 35.4, 51.0, 100.0),
    (35.5, 55.4, 101.0, 150.0),
    (55.5, 125.4, 151.0, 200.0),
    (125.5, 225.4, 201.0, 300.0),
    (225.5, 325.4, 301.0, 500.0),
];
const EPA_2024_AQI_CAP: f64 = 500.0;

// Compile-time guard pinning the EPA 2024 PM2.5-to-AQI table to the shared
// threshold scales so `us_aqi_from_pm25`, `thresholds::PM25`, and
// `thresholds::AQI` cannot drift apart.
const _: () = {
    let pm25_bands = super::thresholds::PM25.breakpoints();
    let aqi_bands = super::thresholds::AQI.breakpoints();
    assert!(
        pm25_bands.len() == aqi_bands.len(),
        "PM2.5 and AQI scales must have the same number of breakpoints"
    );
    assert!(
        EPA_2024_PM25_AQI_BREAKPOINTS.len() > pm25_bands.len(),
        "EPA PM2.5 AQI table must cover every PM2.5/AQI threshold band"
    );

    let mut index = 0;
    while index < pm25_bands.len() {
        let (_, c_high, _, i_high) = EPA_2024_PM25_AQI_BREAKPOINTS[index];
        assert!(
            c_high == pm25_bands[index].0,
            "EPA PM2.5 breakpoint must match thresholds::PM25"
        );
        assert!(
            i_high == aqi_bands[index].0,
            "EPA AQI breakpoint must match thresholds::AQI"
        );
        index += 1;
    }

    let (_, _, _, final_i_high) =
        EPA_2024_PM25_AQI_BREAKPOINTS[EPA_2024_PM25_AQI_BREAKPOINTS.len() - 1];
    assert!(
        final_i_high == AQI_BOUNDS.max(),
        "EPA AQI ceiling must match AQI_BOUNDS.max()"
    );
    assert!(
        EPA_2024_AQI_CAP == AQI_BOUNDS.max(),
        "us_aqi_from_pm25 cap must match AQI_BOUNDS.max()"
    );
};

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
            aqi: AQI_BOUNDS.sanitize(self.aqi),
            co2: CO2_BOUNDS.sanitize(self.co2),
            pm25: PM_MASS_BOUNDS.sanitize(self.pm25),
            pm1: PM_MASS_BOUNDS.sanitize(self.pm1),
            pm10: PM_MASS_BOUNDS.sanitize(self.pm10),
            pm03_count: PM03_COUNT_BOUNDS.sanitize(self.pm03_count),
            tvoc: TVOC_BOUNDS.sanitize(self.tvoc),
            nox: NOX_BOUNDS.sanitize(self.nox),
            temperature_c: TEMPERATURE_BOUNDS.sanitize(self.temperature_c),
            humidity: HUMIDITY_BOUNDS.sanitize(self.humidity),
        }
    }

    /// Returns `true` when at least one sensor field holds a valid, in-bounds
    /// reading after sanitization.
    ///
    /// Out-of-range and non-finite fields count as missing so downstream
    /// history and Waybar guards treat an all-invalid snapshot identically to
    /// an empty one.
    pub fn has_any_reading(&self) -> bool {
        let Self {
            aqi,
            co2,
            pm25,
            pm1,
            pm10,
            pm03_count,
            tvoc,
            nox,
            temperature_c,
            humidity,
        } = self.sanitized();
        [
            aqi,
            co2,
            pm25,
            pm1,
            pm10,
            pm03_count,
            tvoc,
            nox,
            temperature_c,
            humidity,
        ]
        .iter()
        .any(Option::is_some)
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
            tvoc: find_bounded_number_in_groups(
                payload,
                &[TVOC_INDEX_KEYS, TVOC_BARE_KEYS],
                TVOC_BOUNDS,
            ),
            nox: find_bounded_number_in_groups(
                payload,
                &[NOX_INDEX_KEYS, NOX_BARE_KEYS],
                NOX_BOUNDS,
            ),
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
    bounds: DomainBounds,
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

pub fn parse_snapshot(payload: &Value) -> SensorSnapshot {
    SensorSnapshot::from_airgradient_payload(payload)
}

/// Converts a PM2.5 mass concentration (ug/m3) to US EPA AQI using
/// [`EPA_2024_PM25_AQI_BREAKPOINTS`].
pub fn us_aqi_from_pm25(pm25: f64) -> f64 {
    if !pm25.is_finite() || pm25 < 0.0 {
        return 0.0;
    }

    let truncated = (pm25 * 10.0).floor() / 10.0;
    for (c_low, c_high, i_low, i_high) in EPA_2024_PM25_AQI_BREAKPOINTS {
        if (c_low..=c_high).contains(&truncated) {
            return (((i_high - i_low) / (c_high - c_low)) * (truncated - c_low) + i_low).round();
        }
    }

    EPA_2024_AQI_CAP
}
