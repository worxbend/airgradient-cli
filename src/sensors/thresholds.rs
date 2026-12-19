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

/// Validated inclusive `[min, max]` physical range for a sensor reading.
///
/// Enforcing finiteness and `min <= max` at construction keeps domain bounds
/// from travelling as unchecked `(f64, f64)` tuples across parsing,
/// classification, and presentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DomainBounds {
    min: f64,
    max: f64,
}

impl DomainBounds {
    pub(super) const fn new(min: f64, max: f64) -> Self {
        assert!(min.is_finite(), "domain bounds require a finite min");
        assert!(max.is_finite(), "domain bounds require a finite max");
        assert!(min <= max, "domain bounds require min <= max");
        Self { min, max }
    }

    pub(super) const fn min(self) -> f64 {
        self.min
    }

    pub(super) const fn max(self) -> f64 {
        self.max
    }

    pub(super) fn contains(self, value: f64) -> bool {
        value.is_finite() && (self.min..=self.max).contains(&value)
    }

    /// Rejects non-finite or out-of-range values and canonicalizes `-0.0` to
    /// `0.0` so parsed, serialized, and presented readings follow one rule.
    pub(super) fn sanitize(self, value: Option<f64>) -> Option<f64> {
        value
            .filter(|&reading| self.contains(reading))
            .map(|reading| if reading == 0.0 { 0.0 } else { reading })
    }
}

// Physical sensor domain limits reject impossible transport/glitch values
// before they reach shared presentation. The caps sit above normal hazard
// thresholds so genuinely extreme events remain visible instead of vanishing.
pub(super) const AQI_BOUNDS: DomainBounds = DomainBounds::new(0.0, 500.0);
pub(super) const CO2_BOUNDS: DomainBounds = DomainBounds::new(0.0, 40_000.0);
pub(super) const TVOC_BOUNDS: DomainBounds = DomainBounds::new(0.0, 500.0);
pub(super) const NOX_BOUNDS: DomainBounds = DomainBounds::new(0.0, 500.0);
pub(super) const PM_MASS_BOUNDS: DomainBounds = DomainBounds::new(0.0, 1_000.0);
pub(super) const PM03_COUNT_BOUNDS: DomainBounds = DomainBounds::new(0.0, 1_000_000.0);
pub(super) const TEMPERATURE_BOUNDS: DomainBounds = DomainBounds::new(-40.0, 85.0);
pub(super) const HUMIDITY_BOUNDS: DomainBounds = DomainBounds::new(0.0, 100.0);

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
    bounds: DomainBounds,
    max: f64,
}

impl Scale {
    /// A hazard scale: judged by its own breakpoints, with the gauge filling
    /// where the worst status begins.
    const fn banded(breakpoints: &'static [(f64, Status)], bounds: DomainBounds) -> Self {
        Self::banded_to(worst_status_begins_at(breakpoints), breakpoints, bounds)
    }

    /// A hazard scale whose gauge runs to `max` rather than to its last
    /// breakpoint. Only AQI needs this; see [`AQI_SCALE_MAX`].
    const fn banded_to(
        max: f64,
        breakpoints: &'static [(f64, Status)],
        bounds: DomainBounds,
    ) -> Self {
        assert_gauge_max(max, bounds);
        validate_breakpoints(breakpoints, max, bounds);
        Self {
            kind: ScaleKind::Banded(breakpoints),
            bounds,
            max,
        }
    }

    /// A comfort scale with nested `good` inside `moderate` bands around an
    /// ideal middle and an `outside` status beyond `moderate`.
    const fn comfort(
        good: (f64, f64),
        moderate: (f64, f64),
        outside: Status,
        max: f64,
        bounds: DomainBounds,
    ) -> Self {
        assert_gauge_max(max, bounds);
        assert!(
            good.0.is_finite() && good.1.is_finite() && good.0 <= good.1,
            "comfort good band must be finite and ordered"
        );
        assert!(
            moderate.0.is_finite() && moderate.1.is_finite() && moderate.0 <= moderate.1,
            "comfort moderate band must be finite and ordered"
        );
        assert!(
            bounds.min() <= moderate.0
                && moderate.0 <= good.0
                && good.1 <= moderate.1
                && moderate.1 <= bounds.max(),
            "comfort bands must nest within domain bounds"
        );
        assert!(
            outside.rank() >= Status::Moderate.rank(),
            "comfort outside status must be at least Moderate"
        );
        Self {
            kind: ScaleKind::Comfort {
                good,
                moderate,
                outside,
            },
            bounds,
            max,
        }
    }

    /// Sanitizes `value` against this scale's physical domain bounds,
    /// rejecting non-finite or out-of-range readings and canonicalizing `-0.0`
    /// to `0.0`.
    pub(super) fn sanitize(self, value: Option<f64>) -> Option<f64> {
        self.bounds.sanitize(value)
    }

    /// Classifies `value` against this scale.
    ///
    /// Non-finite values and readings outside [`Self::min`]..=[`Self::valid_max`]
    /// classify as [`Status::Unknown`]. Hazard readings between the gauge
    /// ceiling [`Self::max`] and [`Self::valid_max`] remain valid and classify
    /// as [`Status::VeryUnhealthy`].
    pub fn classify(self, value: Option<f64>) -> Status {
        let Some(value) = self.sanitize(value) else {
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
        self.bounds.min()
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
        self.bounds.max()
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

const fn assert_gauge_max(max: f64, bounds: DomainBounds) {
    assert!(max.is_finite(), "gauge ceiling must be finite");
    assert!(
        bounds.min() <= max && max <= bounds.max(),
        "gauge ceiling must lie within domain bounds"
    );
}

const fn validate_breakpoints(breakpoints: &[(f64, Status)], max: f64, bounds: DomainBounds) {
    assert!(
        !breakpoints.is_empty(),
        "banded scale requires at least one breakpoint"
    );
    let mut index = 0;
    while index < breakpoints.len() {
        let (threshold, status) = breakpoints[index];
        assert!(threshold.is_finite(), "breakpoint threshold must be finite");
        assert!(
            bounds.min() <= threshold && threshold <= max,
            "breakpoint threshold must lie within [min, max]"
        );
        assert!(
            status.rank() > Status::Unknown.rank() && status.rank() < Status::VeryUnhealthy.rank(),
            "breakpoint status must sit between Unknown and VeryUnhealthy"
        );
        if index > 0 {
            let (prev_threshold, prev_status) = breakpoints[index - 1];
            assert!(
                prev_threshold < threshold,
                "breakpoints must be strictly ascending"
            );
            assert!(
                prev_status.rank() < status.rank(),
                "breakpoint statuses must increase in severity"
            );
        }
        index += 1;
    }
}

/// US EPA AQI categories (40 CFR Part 58, Appendix G): Good (0-50), Moderate
/// (51-100), Unhealthy for Sensitive Groups / Elevated (101-150), Unhealthy
/// (151-200), and Very Unhealthy / Hazardous (>200).
const AQI_BREAKPOINTS: [(f64, Status); 4] = [
    (50.0, Status::Good),
    (100.0, Status::Moderate),
    (150.0, Status::Elevated),
    (200.0, Status::Unhealthy),
];

/// Indoor CO2 ventilation bands (ASHRAE 62.1 / DIN 1946-6 hygiene guidance):
/// <=800 ppm well-ventilated, <=1000 acceptable, <=1500 elevated, <=2000 poor,
/// >2000 very poor.
const CO2_BREAKPOINTS: [(f64, Status); 4] = [
    (800.0, Status::Good),
    (1000.0, Status::Moderate),
    (1500.0, Status::Elevated),
    (2000.0, Status::Unhealthy),
];

/// US EPA PM2.5 AQI breakpoints (revised May 6, 2024; 40 CFR Part 58,
/// Appendix G), which lowered the Good ceiling from 12.0 to 9.0 ug/m3 and the
/// Unhealthy ceiling to 125.4 ug/m3.
const PM25_BREAKPOINTS: [(f64, Status); 4] = [
    (9.0, Status::Good),
    (35.4, Status::Moderate),
    (55.4, Status::Elevated),
    (125.4, Status::Unhealthy),
];

/// US EPA PM10 AQI breakpoints (40 CFR Part 58, Appendix G): <=54 Good,
/// <=154 Moderate, <=254 Elevated (USG), <=354 Unhealthy, >354 Very Unhealthy.
const PM10_BREAKPOINTS: [(f64, Status); 4] = [
    (54.0, Status::Good),
    (154.0, Status::Moderate),
    (254.0, Status::Elevated),
    (354.0, Status::Unhealthy),
];

/// Plantower PMS5003 0.3 um particle count (`pm003Count`, particles per 0.1 L)
/// indoor cleanliness tiers; no regulatory EPA/WHO standard exists for raw
/// 0.3 um counts.
const PARTICLE_COUNT_BREAKPOINTS: [(f64, Status); 4] = [
    (500.0, Status::Good),
    (1000.0, Status::Moderate),
    (2000.0, Status::Elevated),
    (5000.0, Status::Unhealthy),
];

/// Sensirion SGP41 VOC Index (0-500 Gas Index Algorithm): 100 is the rolling
/// 24-hour ambient baseline, with 200/300/400 marking progressively stronger
/// VOC events above baseline.
const TVOC_BREAKPOINTS: [(f64, Status); 4] = [
    (100.0, Status::Good),
    (200.0, Status::Moderate),
    (300.0, Status::Elevated),
    (400.0, Status::Unhealthy),
];

/// Sensirion SGP41 NOx Index (0-500 Gas Index Algorithm): unlike VOC (baseline
/// 100), NOx uses 1 as its clean ambient baseline, so any reading >1 reflects
/// detectable oxidizing gases (e.g., cooking or combustion).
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

/// Indoor thermal comfort (WHO / ASHRAE 55 residential band: 18-26 C ideal,
/// 16-30 C acceptable); physical domain -40..85 C matches the Sensirion SHT4x
/// sensor operating range.
pub const TEMPERATURE: Scale = Scale::comfort(
    (18.0, 26.0),
    (16.0, 30.0),
    Status::Elevated,
    TEMPERATURE_SCALE_MAX,
    TEMPERATURE_BOUNDS,
);

/// Indoor relative humidity comfort (US EPA / ASHRAE 30-60% RH target to curb
/// mold and dry-air irritation; 20-80% acceptable, Unhealthy outside).
pub const HUMIDITY: Scale = Scale::comfort(
    (30.0, 60.0),
    (20.0, 80.0),
    Status::Unhealthy,
    HUMIDITY_BOUNDS.max(),
    HUMIDITY_BOUNDS,
);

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
