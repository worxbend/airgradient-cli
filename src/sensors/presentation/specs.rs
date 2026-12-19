//! Fixed per-metric specifications: keys, labels, units, icons, and scales.
//!
//! Kept in a sibling table so [`super`] stays focused on public metric types,
//! formatting, and series extraction, while every renderer and series lookup
//! reads from one authoritative table ordered by [`super::MetricId`].

use super::Icons;
use crate::sensors::{
    air_quality::{self, SensorSnapshot},
    thresholds::{self, Scale},
};

/// One metric's fixed definition: everything about it that does not depend on
/// a particular reading.
///
/// The `read` and `scale` fields are what make this a table rather than ten
/// hand-written blocks — this is the only place in presentation that maps a
/// metric row to its [`SensorSnapshot`] field, while physical domain bounds
/// live once on [`Scale`].
pub(super) struct MetricSpec {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) unit: &'static str,
    /// Decimal places to format a reading to. Counts (CO2 ppm, particle
    /// counts, index values) are whole numbers; masses and temperatures are
    /// not.
    pub(super) decimals: usize,
    /// Nerd Font glyph for this reading, and the plain-Unicode stand-in for
    /// terminals without a patched font. See [`super::Metric::icon`].
    pub(super) icons: Icons,
    pub(super) scale: Scale,
    read: fn(&SensorSnapshot) -> Option<f64>,
}

impl MetricSpec {
    /// Reads and sanitizes this metric's value from `snapshot` using the
    /// physical domain bounds owned by [`Scale`].
    pub(super) fn read_sanitized(&self, snapshot: &SensorSnapshot) -> Option<f64> {
        air_quality::sanitize_bound(
            (self.read)(snapshot),
            (self.scale.min(), self.scale.valid_max()),
        )
    }
}

/// Every metric this tool reports, in the order every renderer shows them.
///
/// Row positions match [`super::MetricId::index`] (AQI first). Plain stand-in
/// glyphs are single-width, non-emoji East-Asian-Neutral BMP symbols so
/// columns never shift in `mono` mode or on narrow terminals.
pub(super) const SPECS: [MetricSpec; 10] = [
    MetricSpec {
        key: "aqi",
        icons: Icons {
            nerd: "\u{f0599}",
            plain: "◒",
        },
        label: "AQI",
        unit: "",
        decimals: 0,
        scale: thresholds::AQI,
        read: |snapshot| snapshot.aqi,
    },
    MetricSpec {
        key: "co2",
        icons: Icons {
            nerd: "\u{f07e4}",
            plain: "◌",
        },
        label: "CO2",
        unit: "ppm",
        decimals: 0,
        scale: thresholds::CO2,
        read: |snapshot| snapshot.co2,
    },
    MetricSpec {
        key: "pm25",
        icons: Icons {
            nerd: "\u{f0d77}",
            plain: "✣",
        },
        label: "PM2.5",
        unit: "ug/m3",
        decimals: 1,
        scale: thresholds::PM25,
        read: |snapshot| snapshot.pm25,
    },
    MetricSpec {
        key: "pm1",
        icons: Icons {
            nerd: "\u{f0d77}",
            plain: "✣",
        },
        label: "PM1.0",
        unit: "ug/m3",
        decimals: 1,
        scale: thresholds::PM1,
        read: |snapshot| snapshot.pm1,
    },
    MetricSpec {
        key: "pm10",
        icons: Icons {
            nerd: "\u{f0d77}",
            plain: "✣",
        },
        label: "PM10",
        unit: "ug/m3",
        decimals: 1,
        scale: thresholds::PM10,
        read: |snapshot| snapshot.pm10,
    },
    MetricSpec {
        key: "pm03_count",
        icons: Icons {
            nerd: "\u{f0d77}",
            plain: "✣",
        },
        label: "PM0.3 count",
        unit: "count/dL",
        decimals: 0,
        scale: thresholds::PARTICLE_COUNT,
        read: |snapshot| snapshot.pm03_count,
    },
    MetricSpec {
        key: "tvoc",
        icons: Icons {
            nerd: "\u{f0093}",
            plain: "❖",
        },
        label: "TVOC",
        unit: "index",
        decimals: 0,
        scale: thresholds::TVOC,
        read: |snapshot| snapshot.tvoc,
    },
    MetricSpec {
        key: "nox",
        icons: Icons {
            nerd: "\u{f0e9a}",
            plain: "≋",
        },
        label: "NOx",
        unit: "index",
        decimals: 0,
        scale: thresholds::NOX,
        read: |snapshot| snapshot.nox,
    },
    MetricSpec {
        key: "temperature_c",
        icons: Icons {
            nerd: "\u{f050f}",
            plain: "▵",
        },
        label: "Temperature",
        unit: "C",
        decimals: 1,
        scale: thresholds::TEMPERATURE,
        read: |snapshot| snapshot.temperature_c,
    },
    MetricSpec {
        key: "humidity",
        icons: Icons {
            nerd: "\u{f058e}",
            plain: "♢",
        },
        label: "Humidity",
        unit: "%",
        decimals: 1,
        scale: thresholds::HUMIDITY,
        read: |snapshot| snapshot.humidity,
    },
];
