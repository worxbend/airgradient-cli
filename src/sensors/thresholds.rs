//! Where a reading falls on the good-to-unhealthy scale.
//!
//! One [`Scale`] per measurement, each with the published range it comes from
//! recorded next to it. Kept apart from presentation so that revising a
//! threshold never means touching a renderer.
//!
//! A `Scale` bundles the classifier with the value its gauge fills at, because
//! the two are the same knowledge. The dashboard used to keep its own table of
//! gauge maxima, every entry of which was a copy of a number below; revising a
//! threshold left the fill bar disagreeing with the colour beside it.

use serde::{Deserialize, Serialize};

use super::air_quality::{
    AQI_BOUNDS, CO2_BOUNDS, HUMIDITY_BOUNDS, NOX_BOUNDS, PM_MASS_BOUNDS, PM03_COUNT_BOUNDS,
    TEMPERATURE_BOUNDS, TVOC_BOUNDS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Unknown,
    Good,
    Moderate,
    Elevated,
    Unhealthy,
    VeryUnhealthy,
}

impl Status {
    /// Every status band in ascending severity order (`Unknown` first).
    pub const ALL: [Self; 6] = [
        Self::Unknown,
        Self::Good,
        Self::Moderate,
        Self::Elevated,
        Self::Unhealthy,
        Self::VeryUnhealthy,
    ];

    /// Where this sits on the good-to-unhealthy scale, for comparing two
    /// readings of the same metric.
    ///
    /// `Unknown` ranks below `Good` rather than alongside it: a sensor that
    /// stopped reporting is not a reading that improved, and nothing should
    /// alert on the transition either way.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Good => 1,
            Self::Moderate => 2,
            Self::Elevated => 3,
            Self::Unhealthy => 4,
            Self::VeryUnhealthy => 5,
        }
    }

    /// Whether a reading in this band is worth telling the user about
    /// unprompted. `Moderate` is deliberately below the line — it is the band
    /// an ordinary room sits in for much of the day, and an alert that fires
    /// every day is one nobody reads.
    pub const fn is_concerning(self) -> bool {
        self.rank() >= Self::Elevated.rank()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Good => "Good",
            Self::Moderate => "Moderate",
            Self::Elevated => "Elevated",
            Self::Unhealthy => "Unhealthy",
            Self::VeryUnhealthy => "Very unhealthy",
        }
    }
}

/// Whether a scale climbs monotonically from good to worse, or defines
/// nested comfort bands around an ideal middle.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ScaleKind {
    /// Ascending `(band_ends_at, status)` table shared by classifier and gauge.
    Banded(&'static [(f64, Status)]),
    /// Symmetric/nested comfort bands around a middle, drawn as a continuous
    /// gauge without hazard ticks.
    Comfort {
        good: (f64, f64),
        moderate: (f64, f64),
        outside: Status,
    },
}

/// How a reading is judged, and how far its gauge runs.
///
/// The two travel together so a renderer cannot pick up one without the other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    kind: ScaleKind,
    min: f64,
    max: f64,
    valid_max: f64,
}

impl Scale {
    /// A hazard scale: judged by its own breakpoints, with the gauge filling
    /// where the worst status begins.
    const fn banded(breakpoints: &'static [(f64, Status)], bounds: (f64, f64)) -> Self {
        assert!(
            !breakpoints.is_empty(),
            "banded scale requires at least one breakpoint"
        );
        Self::banded_to(worst_status_begins_at(breakpoints), breakpoints, bounds)
    }

    /// A hazard scale whose gauge runs to `max` rather than to its last
    /// breakpoint. Only AQI needs this; see [`AQI_SCALE_MAX`].
    const fn banded_to(
        max: f64,
        breakpoints: &'static [(f64, Status)],
        bounds: (f64, f64),
    ) -> Self {
        assert!(
            !breakpoints.is_empty(),
            "banded scale requires at least one breakpoint"
        );
        assert!(
            bounds.0 <= bounds.1,
            "scale domain bounds require min <= valid_max"
        );
        assert!(
            max <= bounds.1,
            "gauge ceiling must not exceed scale valid_max"
        );
        Self {
            kind: ScaleKind::Banded(breakpoints),
            min: bounds.0,
            max,
            valid_max: bounds.1,
        }
    }

    /// Classifies `value` against this scale.
    ///
    /// Non-finite values and readings outside [`Self::min`]..=[`Self::valid_max`]
    /// classify as [`Status::Unknown`]. Hazard readings between the gauge
    /// ceiling [`Self::max`] and [`Self::valid_max`] remain valid and classify
    /// as [`Status::VeryUnhealthy`].
    pub fn classify(self, value: Option<f64>) -> Status {
        let Some(value) =
            value.filter(|value| value.is_finite() && (self.min..=self.valid_max).contains(value))
        else {
            return Status::Unknown;
        };

        match self.kind {
            ScaleKind::Banded(breakpoints) => classify_banded(value, breakpoints),
            ScaleKind::Comfort {
                good,
                moderate,
                outside,
            } => {
                if (good.0..=good.1).contains(&value) {
                    Status::Good
                } else if (moderate.0..=moderate.1).contains(&value) {
                    Status::Moderate
                } else {
                    outside
                }
            }
        }
    }

    /// Whether this scale measures a hazard that climbs from good to worse,
    /// rather than a comfort range (temperature, humidity) around a middle.
    ///
    /// Callers deciding whether a metric should drive an overall air-quality
    /// class ask this instead of inspecting whether `breakpoints` is empty.
    pub const fn is_hazard(self) -> bool {
        matches!(self.kind, ScaleKind::Banded(_))
    }

    /// The lower bound of readings this scale can represent: `-40.0` for
    /// temperature (the sensor's floor) and `0.0` for every non-negative
    /// measurement.
    pub const fn min(self) -> f64 {
        self.min
    }

    /// The value at which this metric's gauge reads full. For most metrics
    /// that is where the worst status begins — past it, the gauge has nothing
    /// left to say that the colour is not already saying.
    pub const fn max(self) -> f64 {
        self.max
    }

    /// The upper bound of physically plausible readings this scale accepts.
    ///
    /// Readings above this limit classify as [`Status::Unknown`] rather than
    /// the worst hazard or comfort band. For most hazard metrics this sits
    /// well above [`Self::max`], which is where the gauge bar reads full.
    pub const fn valid_max(self) -> f64 {
        self.valid_max
    }

    /// Where this metric changes band, and what it becomes, for a gauge that
    /// marks them.
    pub const fn breakpoints(self) -> &'static [(f64, Status)] {
        match self.kind {
            ScaleKind::Banded(breakpoints) => breakpoints,
            ScaleKind::Comfort { .. } => &[],
        }
    }
}

/// The breakpoints each classifier compares against, named so the gauge maxima
/// below can be derived from them instead of restating them.
const AQI_BREAKPOINTS: [(f64, Status); 4] = [
    (50.0, Status::Good),
    (100.0, Status::Moderate),
    (150.0, Status::Elevated),
    (200.0, Status::Unhealthy),
];
const CO2_BREAKPOINTS: [(f64, Status); 4] = [
    (800.0, Status::Good),
    (1000.0, Status::Moderate),
    (1500.0, Status::Elevated),
    (2000.0, Status::Unhealthy),
];
const PM25_BREAKPOINTS: [(f64, Status); 4] = [
    (9.0, Status::Good),
    (35.4, Status::Moderate),
    (55.4, Status::Elevated),
    (125.4, Status::Unhealthy),
];
const PM10_BREAKPOINTS: [(f64, Status); 4] = [
    (54.0, Status::Good),
    (154.0, Status::Moderate),
    (254.0, Status::Elevated),
    (354.0, Status::Unhealthy),
];
const PARTICLE_COUNT_BREAKPOINTS: [(f64, Status); 4] = [
    (500.0, Status::Good),
    (1000.0, Status::Moderate),
    (2000.0, Status::Elevated),
    (5000.0, Status::Unhealthy),
];
const TVOC_BREAKPOINTS: [(f64, Status); 4] = [
    (100.0, Status::Good),
    (200.0, Status::Moderate),
    (300.0, Status::Elevated),
    (400.0, Status::Unhealthy),
];
const NOX_BREAKPOINTS: [(f64, Status); 4] = [
    (1.0, Status::Good),
    (20.0, Status::Moderate),
    (50.0, Status::Elevated),
    (100.0, Status::Unhealthy),
];

/// Where a banded gauge fills: the last breakpoint in the table.
///
/// Strictly, the worst status begins just *past* this value -- a reading equal
/// to the last breakpoint is still the second-worst band, because
/// [`classify_banded`] matches on `value <= band_ends_at`. It is the right
/// place for a gauge to read full all the same: past it the bar has nothing
/// left to say that the colour is not already saying.
const fn worst_status_begins_at(breakpoints: &'static [(f64, Status)]) -> f64 {
    assert!(
        !breakpoints.is_empty(),
        "banded scale requires at least one breakpoint"
    );
    breakpoints[breakpoints.len() - 1].0
}

/// The AQI gauge is the exception: it runs the full 0-500 index rather than
/// stopping at the last breakpoint, because the index is *defined* up to 500
/// (see `air_quality::us_aqi_from_pm25`) and readings above 200 are exactly the
/// ones a user wants to see the remaining headroom for.
const AQI_SCALE_MAX: f64 = 500.0;

/// Comfort range rather than a hazard scale: a room thermometer that fills at
/// 40C is readable, one that fills at the sensor's -40..85 range is not.
const TEMPERATURE_SCALE_MAX: f64 = 40.0;

pub const AQI: Scale = Scale::banded_to(AQI_SCALE_MAX, &AQI_BREAKPOINTS, AQI_BOUNDS);
pub const CO2: Scale = Scale::banded(&CO2_BREAKPOINTS, CO2_BOUNDS);
pub const PM25: Scale = Scale::banded(&PM25_BREAKPOINTS, PM_MASS_BOUNDS);

/// PM1.0 shares the PM2.5 breakpoints, deliberately.
///
/// Unlike PM2.5 and PM10, PM1.0 has no published EPA (or WHO) breakpoint table
/// to classify against — it is not a regulated size fraction. PM1.0 is a strict
/// subset of the particles PM2.5 measures, so a PM1.0 reading can never exceed
/// the PM2.5 reading from the same sensor, which makes the PM2.5 scale a
/// conservative stand-in: it can under-state a PM1.0 reading's severity but
/// never over-state it.
///
/// A future published PM1.0 scale is a one-line change here.
pub const PM1: Scale = Scale::banded(&PM25_BREAKPOINTS, PM_MASS_BOUNDS);

pub const PM10: Scale = Scale::banded(&PM10_BREAKPOINTS, PM_MASS_BOUNDS);
pub const PARTICLE_COUNT: Scale = Scale::banded(&PARTICLE_COUNT_BREAKPOINTS, PM03_COUNT_BOUNDS);
pub const TVOC: Scale = Scale::banded(&TVOC_BREAKPOINTS, TVOC_BOUNDS);
pub const NOX: Scale = Scale::banded(&NOX_BREAKPOINTS, NOX_BOUNDS);
pub const TEMPERATURE: Scale = Scale {
    kind: ScaleKind::Comfort {
        good: (18.0, 26.0),
        moderate: (16.0, 30.0),
        outside: Status::Elevated,
    },
    min: TEMPERATURE_BOUNDS.0,
    max: TEMPERATURE_SCALE_MAX,
    valid_max: TEMPERATURE_BOUNDS.1,
};
pub const HUMIDITY: Scale = Scale {
    kind: ScaleKind::Comfort {
        good: (30.0, 60.0),
        moderate: (20.0, 80.0),
        outside: Status::Unhealthy,
    },
    min: HUMIDITY_BOUNDS.0,
    max: HUMIDITY_BOUNDS.1,
    valid_max: HUMIDITY_BOUNDS.1,
};

fn classify_banded(value: f64, breakpoints: &[(f64, Status)]) -> Status {
    for (max, status) in breakpoints {
        if value <= *max {
            return *status;
        }
    }

    Status::VeryUnhealthy
}

#[cfg(test)]
mod tests;
