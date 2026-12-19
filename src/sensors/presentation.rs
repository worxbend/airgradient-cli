//! The metric rows every renderer draws.
//!
//! Owns the order the metrics appear in, their labels and units, the
//! placeholder for a missing reading, and the trend against the previous
//! snapshot — so the text, JSON, and TUI outputs cannot disagree about any of
//! it. It does not decide what a value *means*; that is [`super::thresholds`].

use serde::{Deserialize, Serialize};

mod specs;
#[cfg(test)]
mod tests;

use self::specs::{MetricSpec, SPECS};
use super::air_quality::SensorSnapshot;
use super::thresholds::{Scale, Status};

/// What every renderer shows in place of a reading the device did not report.
///
/// Defined once here, next to the metrics it applies to, so the text, JSON,
/// and TUI outputs cannot drift into using different placeholders for the
/// same absent value.
pub const MISSING_VALUE: &str = "--";

/// A metric's two glyphs: the Nerd Font one, and a plain-Unicode stand-in.
///
/// Nerd Font icons live in the Private Use Area, so a terminal without a
/// patched font draws them as an empty box. Every surface that shows an icon
/// also shows the metric's label, so the glyph never carries meaning on its
/// own — but a row of tofu still looks broken, which is what the fallback is
/// for. Which one is used is the theme's call: see `Theme::nerd_icons`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Icons {
    /// Nerd Font v3 glyph (Material Design Icons range).
    pub nerd: &'static str,
    /// Plain-Unicode stand-in, safe in any terminal.
    pub plain: &'static str,
}

impl Icons {
    pub const fn pick(self, nerd_fonts_available: bool) -> &'static str {
        if nerd_fonts_available {
            self.nerd
        } else {
            self.plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trend {
    Unknown,
    Stable,
    Up,
    Down,
}

impl Trend {
    /// The trend as shown to a user. An unknown trend has no symbol of its
    /// own — there is nothing to compare against yet — so it reads as the
    /// missing-value placeholder rather than as an empty cell.
    pub const fn display_symbol(self) -> &'static str {
        match self {
            Self::Unknown => MISSING_VALUE,
            Self::Stable => "-",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metric {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub value: Option<f64>,
    pub formatted_value: Option<String>,
    pub status: Status,
    pub trend: Trend,
    /// The glyphs standing for this reading; pick one with [`Icons::pick`].
    pub icon: Icons,
    /// How this reading is judged and how far its gauge runs, carried here so
    /// a renderer never has to look a metric's scale up by its key.
    pub scale: Scale,
    /// Decimal places this metric is written with. Carried for the same reason
    /// as `scale`: a renderer formatting a value that is *not* the current
    /// reading — an axis label, a bound — needs the metric's precision, and the
    /// only alternative was inferring it from `formatted_value`, which says
    /// nothing when the device is not reporting this metric.
    pub decimals: usize,
}

impl Metric {
    /// This reading as text, or [`MISSING_VALUE`] when the device did not
    /// report it.
    pub fn display_value(&self) -> &str {
        self.formatted_value.as_deref().unwrap_or(MISSING_VALUE)
    }

    /// This reading with its unit — e.g., `"612 ppm"`, `"21.8 C"`, `"--"`
    /// (unitless AQI when missing), or `"-- ppm"` (missing with a unit) —
    /// phrased once here so Waybar output, alert toasts, and the chart summary
    /// cannot word the same reading differently.
    ///
    /// A metric with no unit (the AQI) is just its value, with no trailing
    /// space to trim.
    pub fn reading_text(&self) -> String {
        if self.unit.is_empty() {
            self.display_value().to_string()
        } else {
            format!("{} {}", self.display_value(), self.unit)
        }
    }

    /// Writes `value` with this metric's precision.
    ///
    /// For values that are not the current reading — axis labels, bounds —
    /// which is why it takes one rather than using `formatted_value`.
    pub fn format_reading(&self, value: f64) -> String {
        format_value(value, self.decimals)
    }
}

/// Stable typed identifier for each metric row reported by [`Metrics`].
///
/// Use this instead of stringly-typed keys whenever the metric is known at
/// compile time so lookups through [`Metrics::get`] are infallible and a key
/// rename cannot leave a stale string behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum MetricId {
    Aqi,
    Co2,
    Pm25,
    Pm1,
    Pm10,
    Pm03Count,
    Tvoc,
    Nox,
    TemperatureC,
    Humidity,
}

impl MetricId {
    /// Every metric identifier in display order — AQI first.
    pub const ALL: [Self; 10] = [
        Self::Aqi,
        Self::Co2,
        Self::Pm25,
        Self::Pm1,
        Self::Pm10,
        Self::Pm03Count,
        Self::Tvoc,
        Self::Nox,
        Self::TemperatureC,
        Self::Humidity,
    ];

    /// The wire/JSON key for this metric, matching [`Metric::key`].
    pub const fn key(self) -> &'static str {
        SPECS[self.index()].key
    }

    /// Resolves a wire/JSON metric key back to its typed identifier.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.key() == key)
    }

    /// Resolves a display-order row index (`0..Metrics::LEN`) to its typed
    /// identifier.
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < Self::ALL.len() {
            Some(Self::ALL[index])
        } else {
            None
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

// Compile-time guard tying `MetricId` discriminants, `MetricId::ALL`, and
// `SPECS` together so reordering any one list fails compilation instead of
// serving one sensor's value and scale under another metric's identity.
const _: () = {
    assert!(
        SPECS[0].id.index() == MetricId::Aqi.index(),
        "AQI must remain the first metric row"
    );
    let mut index = 0;
    while index < MetricId::ALL.len() {
        assert!(
            MetricId::ALL[index].index() == index,
            "MetricId::ALL must match MetricId discriminant order"
        );
        assert!(
            SPECS[index].id.index() == index,
            "SPECS order must match MetricId::ALL"
        );
        index += 1;
    }
};

/// The metric rows for one reading, with every known metric reachable by
/// [`MetricId`] without a fallible lookup.
///
/// The roster is fixed: this is always every row in `SPECS`, in that order,
/// whatever the device reported. A reading the device did not send is a `None`
/// value on its own row, never a missing row -- so the dashboard's list of
/// metrics does not reshuffle itself when a sensor drops out.
#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    rows: [Metric; Metrics::LEN],
}

impl Metrics {
    /// How many rows there are, known without building any.
    ///
    /// Cursor bounds are the main caller: moving a selection needs the length
    /// of the list, not its contents, and building ten `Metric`s -- each with
    /// its reading formatted into a fresh `String` -- to read a number that
    /// cannot change was the cost of every keypress and every frame.
    pub const LEN: usize = SPECS.len();

    /// The AQI row, which always exists.
    pub fn aqi(&self) -> &Metric {
        self.get(MetricId::Aqi)
    }

    /// Look up any known metric infallibly by its typed identifier.
    pub fn get(&self, id: MetricId) -> &Metric {
        &self.rows[id.index()]
    }

    /// All metric rows as a contiguous slice in display order — AQI first.
    pub fn as_slice(&self) -> &[Metric] {
        &self.rows
    }

    /// Every row, in display order — AQI first.
    pub fn iter(&self) -> std::slice::Iter<'_, Metric> {
        self.rows.iter()
    }

    pub fn by_key(&self, key: &str) -> Option<&Metric> {
        MetricId::from_key(key).map(|id| self.get(id))
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Always false -- see the type's own doc. Present because clippy warns on
    /// a `len` without an `is_empty` beside it.
    pub fn is_empty(&self) -> bool {
        false
    }
}

impl std::ops::Index<MetricId> for Metrics {
    type Output = Metric;

    fn index(&self, id: MetricId) -> &Self::Output {
        self.get(id)
    }
}

impl<'a> IntoIterator for &'a Metrics {
    type Item = &'a Metric;
    type IntoIter = std::slice::Iter<'a, Metric>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

pub fn metrics(snapshot: &SensorSnapshot, previous: Option<&SensorSnapshot>) -> Metrics {
    let rows = std::array::from_fn(|index| metric(&SPECS[index], snapshot, previous));
    Metrics { rows }
}

/// Builds a single metric row without formatting the other nine.
pub fn metric_for(
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
    id: MetricId,
) -> Metric {
    metric(&SPECS[id.index()], snapshot, previous)
}

/// One typed metric's value across a run of readings, oldest first.
///
/// A reading the device did not report (or an out-of-range / non-finite float)
/// stays `None` rather than becoming a zero, so a graph can leave a gap where
/// a sensor dropped out instead of drawing a plunge to the floor that never
/// happened.
pub fn series_for<'a>(
    snapshots: impl IntoIterator<Item = &'a SensorSnapshot>,
    id: MetricId,
) -> Vec<Option<f64>> {
    let spec = &SPECS[id.index()];
    snapshots
        .into_iter()
        .map(|snapshot| spec.read_sanitized(snapshot))
        .collect()
}

/// One metric's value by wire key across a run of readings, oldest first.
///
/// An unknown key yields an empty series rather than panicking so callers
/// passing untrusted keys degrade cleanly.
pub fn series<'a>(
    snapshots: impl IntoIterator<Item = &'a SensorSnapshot>,
    key: &str,
) -> Vec<Option<f64>> {
    let Some(id) = MetricId::from_key(key) else {
        return Vec::new();
    };
    series_for(snapshots, id)
}

fn metric(
    spec: &MetricSpec,
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
) -> Metric {
    let value = spec.read_sanitized(snapshot);
    let previous = previous.and_then(|prev| spec.read_sanitized(prev));

    Metric {
        key: spec.key,
        label: spec.label,
        unit: spec.unit,
        value,
        formatted_value: value.map(|value| format_value(value, spec.decimals)),
        status: spec.scale.classify(value),
        trend: trend(value, previous),
        icon: spec.icons,
        scale: spec.scale,
        decimals: spec.decimals,
    }
}

fn format_value(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return MISSING_VALUE.to_owned();
    }

    let formatted = format!("{value:.decimals$}");
    if let Some(unsigned) = formatted.strip_prefix('-')
        && unsigned.bytes().all(|byte| byte == b'0' || byte == b'.')
    {
        return unsigned.to_owned();
    }

    formatted
}

/// Deadband below which two consecutive readings are reported as
/// [`Trend::Stable`].
///
/// Half of the smallest displayed precision step (`0.1` for 1-decimal metrics
/// such as PM2.5, temperature, and humidity), so sub-display jitter that still
/// formats identically does not flicker the trend indicator.
const TREND_STABLE_EPSILON: f64 = 0.05;

fn trend(value: Option<f64>, previous: Option<f64>) -> Trend {
    let (Some(value), Some(previous)) = (value, previous) else {
        return Trend::Unknown;
    };

    let delta = value - previous;
    if !delta.is_finite() {
        return Trend::Unknown;
    }
    if delta.abs() < TREND_STABLE_EPSILON {
        Trend::Stable
    } else if delta > 0.0 {
        Trend::Up
    } else {
        Trend::Down
    }
}
