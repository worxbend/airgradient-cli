//! Waybar `custom` module JSON for one reading.
//!
//! The bar asks for `return-type: json`, so stdout is one compact object and
//! nothing else. Waybar 0.16 fills only `text`, `alt`, `icon`, and
//! `percentage` in its own `format`. Metric placeholders are expanded by
//! [`template`], into `text`, before Waybar sees them. Status comes from the
//! metric rows [`crate::sensors::metrics`] already classified. Comfort scales
//! choose the CSS class only when the template names no hazard metric. This
//! module does not record history and it does not decide whether a failed
//! fetch exits 0; the command layer does.

mod template;
#[cfg(test)]
mod tests;

use std::{borrow::Cow, time::SystemTime};

use serde::Serialize;

use crate::output::OutputMetadata;
use crate::sensors::{Metric, MetricId, Metrics, SensorSnapshot, Status, metrics};
use crate::terminal_text::escape_json_control_chars;

pub use template::{WaybarFormatError, WaybarTemplate};

const METRIC_SEPARATOR: &str = " · ";
const STALE_SUFFIX: &str = " · stale";
const STALE_CLASS: &str = "stale";
const OFFLINE_TEXT: &str = "offline";
const OFFLINE_CLASS: &str = "error";

/// Context attached to a cached reading when the latest fetch failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaleContext<'a> {
    pub error: &'a str,
    pub age: &'a str,
}

#[derive(Serialize)]
struct WaybarOutput {
    text: String,
    tooltip: String,
    class: WaybarClass,
    #[serde(skip_serializing_if = "Option::is_none")]
    percentage: Option<i64>,
}

/// A live reading is one class. A stale one is the hazard class plus `stale`,
/// because Waybar applies every entry. `error` is not a sensor status.
#[derive(Serialize)]
#[serde(untagged)]
enum WaybarClass {
    Status(Status),
    Offline(&'static str),
    Stale((Status, &'static str)),
}

struct BarView {
    text: String,
    class: Status,
    percentage: Option<i64>,
}

/// Render a live reading using the default full-reading layout.
///
/// To customize the bar text with a pre-validated [`WaybarTemplate`], use
/// [`render_live_with_template`].
pub fn render_live(snapshot: &SensorSnapshot, metadata: OutputMetadata<'_>) -> String {
    render_live_with_template(snapshot, metadata, None)
}

/// Render a live reading using a pre-validated [`WaybarTemplate`], or the
/// default full reading line when `template` is `None`.
pub fn render_live_with_template(
    snapshot: &SensorSnapshot,
    metadata: OutputMetadata<'_>,
    template: Option<&WaybarTemplate>,
) -> String {
    let rows = metrics(snapshot, None);
    let view = bar_view(&rows, template);
    encode(&WaybarOutput {
        text: view.text,
        tooltip: live_tooltip(metadata.device_url, &rows),
        class: WaybarClass::Status(view.class),
        percentage: view.percentage,
    })
}

/// Parse `template` (a `--waybar-format` string, or `None` for the default full
/// reading line) and render a live reading.
///
/// Prefer parsing once with [`WaybarTemplate::parse`] and calling
/// [`render_live_with_template`] when rendering repeatedly or separating format
/// validation from I/O.
pub fn render_live_formatted(
    snapshot: &SensorSnapshot,
    metadata: OutputMetadata<'_>,
    template: Option<&str>,
) -> Result<String, WaybarFormatError> {
    let parsed = template.map(WaybarTemplate::parse).transpose()?;
    Ok(render_live_with_template(
        snapshot,
        metadata,
        parsed.as_ref(),
    ))
}

/// Render the offline Waybar JSON payload when neither a live nor a cached
/// reading is available.
pub fn render_offline(error: &str) -> String {
    encode(&WaybarOutput {
        text: OFFLINE_TEXT.to_owned(),
        tooltip: error.to_owned(),
        class: WaybarClass::Offline(OFFLINE_CLASS),
        percentage: None,
    })
}

/// Render a cached stale reading using the default full-reading layout.
///
/// Prefer [`render_stale_with_template`] with [`StaleContext`] and a
/// pre-validated [`WaybarTemplate`] when customizing the bar text.
pub fn render_stale(
    snapshot: &SensorSnapshot,
    metadata: OutputMetadata<'_>,
    error: &str,
    age: &str,
) -> String {
    render_stale_with_template(snapshot, metadata, StaleContext { error, age }, None)
}

/// Render a cached stale reading using a pre-validated [`WaybarTemplate`], or
/// the default full reading line when `template` is `None`.
pub fn render_stale_with_template(
    snapshot: &SensorSnapshot,
    metadata: OutputMetadata<'_>,
    stale: StaleContext<'_>,
    template: Option<&WaybarTemplate>,
) -> String {
    let rows = metrics(snapshot, None);
    let view = bar_view(&rows, template);
    let mut text = view.text;
    if text.is_empty() {
        text.push_str(STALE_CLASS);
    } else {
        text.push_str(STALE_SUFFIX);
    }
    encode(&WaybarOutput {
        text,
        tooltip: stale_tooltip(stale, metadata.device_url, &rows),
        class: WaybarClass::Stale((view.class, STALE_CLASS)),
        percentage: view.percentage,
    })
}

/// Parse `template` (a `--waybar-format` string, or `None` for the default full
/// reading line) and render a cached stale reading.
///
/// Prefer parsing once with [`WaybarTemplate::parse`] and calling
/// [`render_stale_with_template`] with [`StaleContext`] so format errors are
/// caught before fallback rendering runs.
pub fn render_stale_formatted(
    snapshot: &SensorSnapshot,
    metadata: OutputMetadata<'_>,
    error: &str,
    age: &str,
    template: Option<&str>,
) -> Result<String, WaybarFormatError> {
    let parsed = template.map(WaybarTemplate::parse).transpose()?;
    Ok(render_stale_with_template(
        snapshot,
        metadata,
        StaleContext { error, age },
        parsed.as_ref(),
    ))
}

/// Validate a `--waybar-format` string without keeping the parsed template.
///
/// Prefer [`WaybarTemplate::parse`] when the template will also be rendered so
/// it is not parsed twice.
pub fn parse_format(template: &str) -> Result<(), WaybarFormatError> {
    WaybarTemplate::parse(template).map(|_| ())
}

fn bar_view(rows: &Metrics, template: Option<&WaybarTemplate>) -> BarView {
    let Some(template) = template else {
        return BarView {
            text: bar_text(rows),
            class: hazard_status(rows),
            percentage: aqi_percentage(rows),
        };
    };

    let referenced = template.referenced_metrics();
    BarView {
        text: template.render_text(rows),
        class: status_for(rows, referenced),
        percentage: percentage_for(rows, referenced),
    }
}

/// Worst status among the named metrics. A hazard metric in the template keeps
/// temperature and humidity from painting the bar. A template that names only
/// those two uses their comfort status, so a temperature-only module can still
/// be colored.
fn status_for(rows: &Metrics, ids: &[MetricId]) -> Status {
    let has_hazard = ids.iter().any(|id| rows.get(*id).scale.is_hazard());
    worst_status(
        ids.iter()
            .map(|id| rows.get(*id))
            .filter(|metric| !has_hazard || metric.scale.is_hazard()),
    )
}

/// Worst hazard status across all metrics. Comfort scales are excluded so a
/// warm room does not set the bar colour.
fn hazard_status(rows: &Metrics) -> Status {
    worst_status(rows.iter().filter(|metric| metric.scale.is_hazard()))
}

fn worst_status<'a>(metrics: impl Iterator<Item = &'a Metric>) -> Status {
    metrics
        .map(|metric| metric.status)
        .max_by_key(|status| status.rank())
        .unwrap_or(Status::Unknown)
}

fn percentage_for(rows: &Metrics, ids: &[MetricId]) -> Option<i64> {
    if ids.contains(&MetricId::Aqi) {
        aqi_percentage(rows)
    } else {
        None
    }
}

/// How old a cached reading is, formatted for [`StaleContext::age`] and the
/// stale Waybar tooltip.
///
/// One unit, on purpose: the tooltip also lists every metric, so the age line
/// stays short. A stamp in the future (clock step) reads as `"just now"` rather
/// than a negative age, and the `stale` class still says it is not a new fetch.
pub fn format_reading_age(reading_at: SystemTime, now: SystemTime) -> String {
    let Ok(elapsed) = now.duration_since(reading_at) else {
        return "just now".to_string();
    };

    let seconds = elapsed.as_secs();
    let body = if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 60 * 60 {
        format!("{}m", seconds / 60)
    } else if seconds < 24 * 60 * 60 {
        format!("{}h", seconds / 3_600)
    } else {
        format!("{}d", seconds / 86_400)
    };
    format!("{body} ago")
}

fn encode(output: &WaybarOutput) -> String {
    let raw = serde_json::to_string(output).expect("waybar output is serializable");
    match escape_json_control_chars(&raw) {
        Cow::Borrowed(_) => raw,
        Cow::Owned(escaped) => escaped,
    }
}

fn bar_text(rows: &Metrics) -> String {
    rows.iter()
        .map(|metric| format!("{} {}", metric.label, metric.reading_text()))
        .collect::<Vec<_>>()
        .join(METRIC_SEPARATOR)
}

fn live_tooltip(device_url: Option<&str>, rows: &Metrics) -> String {
    let mut lines = Vec::new();
    if let Some(device_url) = device_url {
        lines.push(device_url.to_owned());
    }
    lines.extend(metric_lines(rows));
    lines.join("\n")
}

fn stale_tooltip(stale: StaleContext<'_>, device_url: Option<&str>, rows: &Metrics) -> String {
    let mut lines = vec![stale.error.to_owned(), stale.age.to_owned()];
    if let Some(device_url) = device_url {
        lines.push(device_url.to_owned());
    }
    lines.extend(metric_lines(rows));
    lines.join("\n")
}

fn metric_lines(rows: &Metrics) -> impl Iterator<Item = String> + '_ {
    rows.iter().map(|metric| {
        format!(
            "{} {} {}",
            metric.label,
            metric.reading_text(),
            metric.status.label()
        )
    })
}

fn aqi_percentage(rows: &Metrics) -> Option<i64> {
    let metric = rows.aqi();
    let aqi = metric.value?;
    if !(0.0..=metric.scale.max()).contains(&aqi) {
        return None;
    }
    // Match `format!("{value:.0}")` (round-half-to-even) so `percentage` never
    // disagrees with the rounded AQI printed in `text` and `tooltip`.
    Some(aqi.round_ties_even() as i64)
}
