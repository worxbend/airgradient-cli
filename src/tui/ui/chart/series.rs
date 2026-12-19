//! Pure time-series geometry and status-band segmentation for the history chart.
//!
//! Owns translating recorded [`Reading`] snapshots into plottable `(age, value)`
//! points, computing padded axis bounds with per-metric floors, and splitting a
//! line into consecutive status-coloured segments. Does *not* own Ratatui widget
//! layout or hit-testing; see [`super`].

use std::time::{Duration, SystemTime};

use ratatui::text::Span;

use crate::{
    history::Reading,
    sensors::{Metric, MetricId, Status},
    tui::{app::TuiApp, theme::Theme, ui::format::format_duration},
};

/// Fraction of the value range left as headroom above and below the line, so
/// it never runs along the frame.
const AXIS_PADDING: f64 = 0.08;

/// Splits a run of points into consecutive segments of one status band each.
///
/// Each segment repeats the point that ends the previous one, so the coloured
/// lines meet rather than leaving a one-point hole where the band changes.
pub(super) fn split_into_bands(
    points: &[(f64, f64)],
    metric: &Metric,
) -> Vec<(Status, Vec<(f64, f64)>)> {
    let mut bands: Vec<(Status, Vec<(f64, f64)>)> = Vec::new();

    for &point in points {
        let status = metric.scale.classify(Some(point.1));

        match bands.last_mut() {
            Some((current, segment)) if *current == status => segment.push(point),
            Some((_, previous)) => {
                // Start the new band at the previous point so the two segments
                // share an edge.
                let joint = previous.last().copied();
                let mut segment = Vec::new();
                segment.extend(joint);
                segment.push(point);
                bands.push((status, segment));
            }
            None => bands.push((status, vec![point])),
        }
    }

    bands
}

/// The recorded readings as `(seconds ago, value)` points, oldest first.
///
/// x is negative seconds from now, so the newest reading sits at the right-hand
/// edge at 0 and the axis reads as "how long ago". Readings the device did not
/// report are dropped rather than plotted as zero — the line then joins across
/// the gap, which is honest about there being no measurement rather than
/// inventing a plunge to the floor.
pub(super) fn plot_points(app: &TuiApp, metric_id: MetricId, now: SystemTime) -> Vec<(f64, f64)> {
    let values = app.metric_history_for(metric_id);

    app.reading_history()
        .zip(values)
        .filter_map(|(reading, value)| {
            let value = value.filter(|v| v.is_finite())?;
            Some((seconds_ago(now, reading), value))
        })
        .collect()
}

fn seconds_ago(now: SystemTime, reading: &Reading) -> f64 {
    // A reading stamped in the future (clock skew, or one taken between
    // frames) reads as "now" rather than as a point off the right of the axis.
    now.duration_since(reading.at())
        .map(|elapsed| -elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// The axis ranges for a set of points.
pub(super) struct PlotBounds {
    pub(super) x_min: f64,
    pub(super) x_max: f64,
    pub(super) y_min: f64,
    pub(super) y_max: f64,
}

impl PlotBounds {
    /// Computes axis bounds padded around finite `points`, clamping the lower y
    /// bound at `floor` (`Scale::min()`) so non-negative metrics stay above zero
    /// while sub-zero temperature series plot accurately without inversion.
    ///
    /// Returns `None` if no finite points exist or if the resulting bounds
    /// cannot form finite, strictly ascending ranges.
    pub(super) fn of(points: &[(f64, f64)], floor: f64) -> Option<Self> {
        let mut finite = points
            .iter()
            .copied()
            .filter(|(x, y)| x.is_finite() && y.is_finite());
        let first = finite.next()?;
        let (mut x_min, mut x_max) = (first.0, first.0);
        let (mut y_min, mut y_max) = (first.1, first.1);

        for (x, y) in finite {
            x_min = x_min.min(x);
            x_max = x_max.max(x);
            y_min = y_min.min(y);
            y_max = y_max.max(y);
        }

        let (padded_min, padded_max) = padded_y_bounds(y_min, y_max, floor);

        // A chart of one instant still needs a non-zero width to render into.
        // Expanding backward keeps `x_max` anchored to the newest reading so
        // live windows stay at "now" and stale windows never invent future ages.
        let (x_min, x_max) = if x_max - x_min < 1.0 {
            (x_max - 1.0, x_max)
        } else {
            (x_min, x_max)
        };

        if !(x_min.is_finite()
            && x_max.is_finite()
            && padded_min.is_finite()
            && padded_max.is_finite()
            && x_min < x_max
            && padded_min < padded_max)
        {
            return None;
        }

        Some(Self {
            x_min,
            x_max,
            y_min: padded_min,
            y_max: padded_max,
        })
    }

    /// Oldest, midpoint, and newest ages across `[x_min, x_max]`.
    pub(super) fn x_labels(&self, theme: Theme) -> Vec<Span<'static>> {
        let oldest = safe_age(self.x_min);
        let midpoint = safe_age(self.x_min / 2.0 + self.x_max / 2.0);
        let newest = if self.x_max.abs() < 1.0 {
            "now".to_string()
        } else {
            format!("{} ago", format_duration(safe_age(self.x_max)))
        };

        vec![
            Span::styled(
                format!("{} ago", format_duration(oldest)),
                theme.muted_style(),
            ),
            Span::styled(
                format!("{} ago", format_duration(midpoint)),
                theme.muted_style(),
            ),
            Span::styled(newest, theme.value_style()),
        ]
    }

    /// Low, middle, and high of the plotted range.
    pub(super) fn y_labels(&self, theme: Theme, metric: &Metric) -> Vec<Span<'static>> {
        let middle = self.y_min / 2.0 + self.y_max / 2.0;

        vec![
            Span::styled(metric.format_reading(self.y_min), theme.muted_style()),
            Span::styled(metric.format_reading(middle), theme.muted_style()),
            Span::styled(metric.format_reading(self.y_max), theme.value_style()),
        ]
    }
}

fn padded_y_bounds(y_min: f64, y_max: f64, floor: f64) -> (f64, f64) {
    // Half-span avoids `y_max - y_min` overflowing to infinity on extreme
    // finite ranges such as -1e308..1e308.
    let half_span = y_max / 2.0 - y_min / 2.0;
    let padding = if half_span.abs() < f64::EPSILON {
        // A flat reading has no range of its own, so one is invented around
        // it — otherwise the line would sit exactly on an axis bound, and a
        // zero span would make every point land in the same cell.
        (y_max.abs() * 0.1).max(1.0)
    } else {
        half_span * (2.0 * AXIS_PADDING)
    };

    // Never raise the floor above the lowest actual point, so out-of-range
    // readings still produce valid ascending bounds (`y_min < y_max`).
    let effective_floor = if floor.is_finite() {
        floor.min(y_min)
    } else {
        y_min
    };
    let padded_min = (y_min - padding).max(-f64::MAX).max(effective_floor);
    let padded_max = (y_max + padding).min(f64::MAX).max(padded_min + 1.0);
    (padded_min, padded_max)
}

fn safe_age(seconds_ago: f64) -> Duration {
    Duration::try_from_secs_f64(seconds_ago.abs()).unwrap_or(Duration::MAX)
}
