//! The human-readable one-shot renderer.
//!
//! Colour is a caller's decision, not this module's: `no_color` is passed in
//! because whether the output is a terminal or a pipe is known further up.

use comfy_table::{Table, presets::ASCII_FULL};
use owo_colors::{OwoColorize, colors::css::Orange};

use crate::output::OutputMetadata;
use crate::sensors::{Metric, Metrics, SensorSnapshot, Status, metrics};
use crate::terminal_text::sanitize_terminal_text;

pub fn render(
    snapshot: &SensorSnapshot,
    previous: Option<&SensorSnapshot>,
    metadata: OutputMetadata<'_>,
    no_color: bool,
) -> String {
    let metrics = metrics(snapshot, previous);

    let mut output = String::new();
    output.push_str(&render_header(metadata));
    output.push('\n');
    output.push_str(&render_aqi_line(metrics.aqi(), no_color));
    output.push_str("\n\n");
    output.push_str(&render_metric_table(&metrics, no_color));
    output.push('\n');
    output
}

fn render_header(metadata: OutputMetadata<'_>) -> String {
    let mut parts = Vec::new();

    if let Some(device_url) = metadata.device_url {
        parts.push(format!("Device: {}", sanitize_terminal_text(device_url)));
    }

    if let Some(last_update) = metadata.last_update {
        parts.push(format!("Updated: {}", sanitize_terminal_text(last_update)));
    }

    if let Some(fetch_duration) = metadata.fetch_duration {
        parts.push(format!("Fetch: {}", format_fetch_latency(fetch_duration)));
    }

    if parts.is_empty() {
        "AirGradient".to_string()
    } else {
        parts.join(" | ")
    }
}

fn render_aqi_line(metric: &Metric, no_color: bool) -> String {
    let value = metric.display_value();
    let status = metric.status.label();
    let line = format!("AQI {value} - {status}");
    colorize_status(&line, metric.status, no_color)
}

fn render_metric_table(metrics: &Metrics, no_color: bool) -> String {
    let mut table = Table::new();
    table
        .load_preset(ASCII_FULL)
        .set_header(["Metric", "Value", "Unit", "Status", "Trend"]);

    for metric in metrics.iter() {
        table.add_row([
            metric.label.to_string(),
            metric.display_value().to_string(),
            metric.unit.to_string(),
            colorize_status(metric.status.label(), metric.status, no_color),
            metric.trend.display_symbol().to_string(),
        ]);
    }

    table.to_string()
}

fn colorize_status(text: &str, status: Status, no_color: bool) -> String {
    if no_color {
        return text.to_string();
    }

    match status {
        Status::Unknown => text.bright_black().to_string(),
        Status::Good => text.green().to_string(),
        Status::Moderate => text.yellow().to_string(),
        Status::Elevated => text.fg::<Orange>().to_string(),
        Status::Unhealthy => text.red().to_string(),
        Status::VeryUnhealthy => text.magenta().to_string(),
    }
}

/// Fetch latency at two-decimal precision.
///
/// Deliberately not the TUI's `ui::format::format_duration`, which rounds to
/// whole units for a status bar read at a glance. This output is scraped and
/// compared between runs, so a 1.20s and a 1.80s fetch must not both print as
/// "1s". The two agree below a second, where both print whole milliseconds.
fn format_fetch_latency(duration: std::time::Duration) -> String {
    let millis = duration.as_millis();
    if millis < 1_000 {
        format!("{millis}ms")
    } else {
        format!("{:.2}s", duration.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_missing_values_as_dashes() {
        let output = render(
            &SensorSnapshot::default(),
            None,
            OutputMetadata {
                device_url: Some("http://192.168.1.201"),
                last_update: Some("2026-06-21T12:00:00Z"),
                fetch_duration: Some(std::time::Duration::from_millis(42)),
            },
            true,
        );

        assert!(output.contains("Device: http://192.168.1.201"));
        assert!(output.contains("Updated: 2026-06-21T12:00:00Z"));
        assert!(output.contains("Fetch: 42ms"));
        assert!(output.contains("AQI -- - Unknown"));
        assert!(output.lines().any(|line| line.contains("| AQI")
            && line.contains("| --")
            && line.contains("| Unknown")));
    }

    #[test]
    fn no_color_suppresses_ansi_escapes() {
        let snapshot = SensorSnapshot {
            aqi: Some(42.0),
            ..SensorSnapshot::default()
        };

        let output = render(&snapshot, None, OutputMetadata::default(), true);

        assert!(!output.contains("\u{1b}["));
    }

    #[test]
    fn color_output_uses_ansi_escapes() {
        let snapshot = SensorSnapshot {
            aqi: Some(42.0),
            ..SensorSnapshot::default()
        };

        let output = render(&snapshot, None, OutputMetadata::default(), false);

        assert!(output.contains("\u{1b}["));
    }

    #[test]
    fn renders_non_finite_values_as_dashes_never_nan_or_inf() {
        let previous = SensorSnapshot {
            aqi: Some(42.0),
            co2: Some(650.0),
            ..SensorSnapshot::default()
        };

        for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let current = SensorSnapshot {
                aqi: Some(non_finite),
                co2: Some(non_finite),
                ..SensorSnapshot::default()
            };

            let output = render(&current, Some(&previous), OutputMetadata::default(), true);

            assert!(output.contains("AQI -- - Unknown"), "{output}");
            assert!(
                !output.contains("NaN") && !output.contains("inf"),
                "{output}"
            );
            assert!(!output.contains("| down"), "{output}");
        }
    }

    #[test]
    fn sanitizes_metadata_escapes_and_newlines_without_breaking_color_output() {
        let snapshot = SensorSnapshot {
            aqi: Some(42.0),
            ..SensorSnapshot::default()
        };
        let metadata = OutputMetadata {
            device_url: Some(
                "http://192.168.1.201\x1b[31m/red\x1b[0m\x1b]52;c;SGVsbG8=\x07\r\ninjected",
            ),
            last_update: Some(
                "2026-06-21T12:00:00Z\u{009b}2J\x1b]8;;https://evil.example\x1b\\link\x1b]8;;\x1b\\\nnext",
            ),
            fetch_duration: Some(std::time::Duration::from_millis(12)),
        };

        let plain = render(&snapshot, None, metadata, true);
        let plain_header = plain.lines().next().expect("header line");
        assert_eq!(
            plain_header,
            "Device: http://192.168.1.201/red injected | Updated: 2026-06-21T12:00:00Zlink next | Fetch: 12ms"
        );
        assert!(!plain.contains('\x1b'));
        assert!(!plain.contains('\u{009b}'));
        assert!(!plain.contains("SGVsbG8="));
        assert!(!plain.contains("https://evil.example"));

        let colored = render(&snapshot, None, metadata, false);
        let colored_header = colored.lines().next().expect("header line");
        assert_eq!(colored_header, plain_header);
        assert!(!colored_header.contains('\x1b'));
        assert!(!colored_header.contains('\u{009b}'));
        assert!(colored.contains("\x1b["), "status styling must stay intact");
        assert!(!colored.contains("SGVsbG8="));
        assert!(!colored.contains("https://evil.example"));
    }
}
