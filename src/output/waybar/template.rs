//! Parsing and expansion for `--waybar-format` templates.
//!
//! Owns placeholder syntax (`{metric}`, escaped `{{` / `}}`) and alias-to-
//! [`MetricId`] resolution so [`WaybarTemplate`] values are valid by
//! construction. JSON envelope serialization, default full-reading layout, and
//! stale/offline fallbacks live in [`super`].

use std::iter::Peekable;
use std::str::{Chars, FromStr};

use crate::sensors::{MetricId, Metrics};

pub(super) const KNOWN_PLACEHOLDERS: &str =
    "aqi, co2, pm25, pm2p5, pm1, pm10, pm03, tvoc, nox, temp, humidity";

/// Accepted `--waybar-format` placeholder names for each [`MetricId`].
///
/// Exhaustive over [`MetricId`] so adding a new metric fails to compile until
/// its Waybar placeholder aliases are registered.
pub(super) const fn aliases_for(id: MetricId) -> &'static [&'static str] {
    match id {
        MetricId::Aqi => &["aqi"],
        MetricId::Co2 => &["co2"],
        MetricId::Pm25 => &["pm25", "pm2p5", "pm2.5"],
        MetricId::Pm1 => &["pm1", "pm1.0"],
        MetricId::Pm10 => &["pm10"],
        MetricId::Pm03Count => &["pm03", "pm03_count"],
        MetricId::Tvoc => &["tvoc"],
        MetricId::Nox => &["nox"],
        MetricId::TemperatureC => &["temp", "temperature", "temperature_c"],
        MetricId::Humidity => &["humidity"],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WaybarFormatError {
    #[error(
        "unknown waybar placeholder `{{{0}}}`. Known placeholders: {known}",
        known = KNOWN_PLACEHOLDERS
    )]
    UnknownPlaceholder(String),
    #[error("waybar format has an unmatched `{{` or `}}`")]
    UnclosedPlaceholder,
}

/// A validated `--waybar-format` template ready to render against any reading.
///
/// Built only via [`WaybarTemplate::parse`] (or [`FromStr`] / [`TryFrom`]), so
/// holding one proves every placeholder is closed and maps to a known
/// [`MetricId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaybarTemplate {
    parts: Vec<TemplatePart>,
    metrics: Vec<MetricId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplatePart {
    Literal(String),
    Metric(MetricId),
}

impl WaybarTemplate {
    /// Parses and validates a `--waybar-format` template string.
    pub fn parse(template: &str) -> Result<Self, WaybarFormatError> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut metrics = Vec::new();
        let mut chars = template.chars().peekable();

        while let Some(ch) = chars.next() {
            match ch {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    literal.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    literal.push('}');
                }
                '{' => {
                    push_literal(&mut parts, &mut literal);
                    let id = read_placeholder_key(&mut chars)?;
                    if !metrics.contains(&id) {
                        metrics.push(id);
                    }
                    parts.push(TemplatePart::Metric(id));
                }
                '}' => return Err(WaybarFormatError::UnclosedPlaceholder),
                other => literal.push(other),
            }
        }

        push_literal(&mut parts, &mut literal);
        Ok(Self { parts, metrics })
    }

    pub(super) fn render_text(&self, rows: &Metrics) -> String {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                TemplatePart::Literal(literal) => text.push_str(literal),
                TemplatePart::Metric(id) => text.push_str(&rows.get(*id).reading_text()),
            }
        }
        text
    }

    /// Unique metrics referenced by this template, in first-seen order.
    pub fn referenced_metrics(&self) -> &[MetricId] {
        &self.metrics
    }
}

impl FromStr for WaybarTemplate {
    type Err = WaybarFormatError;

    fn from_str(template: &str) -> Result<Self, Self::Err> {
        Self::parse(template)
    }
}

impl TryFrom<&str> for WaybarTemplate {
    type Error = WaybarFormatError;

    fn try_from(template: &str) -> Result<Self, Self::Error> {
        Self::parse(template)
    }
}

fn push_literal(parts: &mut Vec<TemplatePart>, literal: &mut String) {
    if !literal.is_empty() {
        parts.push(TemplatePart::Literal(std::mem::take(literal)));
    }
}

fn read_placeholder_key(chars: &mut Peekable<Chars<'_>>) -> Result<MetricId, WaybarFormatError> {
    let mut name = String::new();
    for next in chars.by_ref() {
        match next {
            '}' => return resolve_placeholder(&name),
            '{' => return Err(WaybarFormatError::UnclosedPlaceholder),
            other => name.push(other),
        }
    }
    Err(WaybarFormatError::UnclosedPlaceholder)
}

fn resolve_placeholder(name: &str) -> Result<MetricId, WaybarFormatError> {
    MetricId::ALL
        .into_iter()
        .find(|&id| aliases_for(id).contains(&name))
        .ok_or_else(|| WaybarFormatError::UnknownPlaceholder(name.to_owned()))
}
