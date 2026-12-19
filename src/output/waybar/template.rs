//! Parsing and expansion for `--waybar-format` templates.
//!
//! Owns placeholder syntax (`{metric}`, escaped `{{` / `}}`) and alias-to-
//! [`MetricId`] resolution so [`WaybarTemplate`] values are valid by
//! construction. JSON envelope serialization, default full-reading layout, and
//! stale/offline fallbacks live in [`super`].

use std::iter::Peekable;
use std::str::Chars;

use crate::sensors::{MetricId, Metrics};

pub(super) const KNOWN_PLACEHOLDERS: &str =
    "aqi, co2, pm25, pm2p5, pm1, pm10, pm03, tvoc, nox, temp, humidity";

/// Alias paired with the typed metric it resolves to.
pub(super) const PLACEHOLDERS: &[(&str, MetricId)] = &[
    ("aqi", MetricId::Aqi),
    ("co2", MetricId::Co2),
    ("pm25", MetricId::Pm25),
    ("pm2p5", MetricId::Pm25),
    ("pm2.5", MetricId::Pm25),
    ("pm1", MetricId::Pm1),
    ("pm1.0", MetricId::Pm1),
    ("pm10", MetricId::Pm10),
    ("pm03", MetricId::Pm03Count),
    ("pm03_count", MetricId::Pm03Count),
    ("tvoc", MetricId::Tvoc),
    ("nox", MetricId::Nox),
    ("temp", MetricId::TemperatureC),
    ("temperature", MetricId::TemperatureC),
    ("temperature_c", MetricId::TemperatureC),
    ("humidity", MetricId::Humidity),
];

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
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
/// Built only via [`WaybarTemplate::parse`], so holding one proves every
/// placeholder is closed and maps to a known [`MetricId`].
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

    pub(super) fn referenced_metrics(&self) -> &[MetricId] {
        &self.metrics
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
    PLACEHOLDERS
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, id)| *id)
        .ok_or_else(|| WaybarFormatError::UnknownPlaceholder(name.to_owned()))
}
