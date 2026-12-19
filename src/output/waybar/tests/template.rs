//! Unit tests for `--waybar-format` template parsing, placeholder coverage,
//! and templated live/stale Waybar rendering.

use serde_json::json;

use super::{full_snapshot, parse};
use crate::output::OutputMetadata;
use crate::output::waybar::template::{KNOWN_PLACEHOLDERS, aliases_for};
use crate::output::waybar::{
    StaleContext, WaybarFormatError, WaybarTemplate, parse_format, render_live_formatted,
    render_live_with_template, render_stale_formatted, render_stale_with_template,
};
use crate::sensors::{MetricId, SensorSnapshot};

#[test]
fn a_template_prints_only_the_named_metrics_and_colors_from_those() {
    let output = parse(
        &render_live_formatted(&full_snapshot(), OutputMetadata::default(), Some("{aqi}"))
            .expect("aqi is a known placeholder"),
    );

    assert_eq!(output["text"], "42");
    assert_eq!(output["class"], "good");
    assert_eq!(output["percentage"], 42);

    let mixed = parse(
        &render_live_formatted(
            &full_snapshot(),
            OutputMetadata::default(),
            Some("{temp} {pm2p5}"),
        )
        .expect("temp and pm2p5 are known placeholders"),
    );
    assert_eq!(mixed["text"], "22.0 C 7.4 ug/m3");
    assert_eq!(mixed["class"], "good");
    assert!(mixed.get("percentage").is_none());
}

#[test]
fn validated_template_and_stale_context_render_infallibly() {
    let template = WaybarTemplate::parse("{aqi} / {co2}").expect("valid template");

    let live = parse(&render_live_with_template(
        &full_snapshot(),
        OutputMetadata::default(),
        Some(&template),
    ));
    assert_eq!(live["text"], "42 / 2500 ppm");
    assert_eq!(live["class"], "very_unhealthy");
    assert_eq!(live["percentage"], 42);

    let stale = parse(&render_stale_with_template(
        &full_snapshot(),
        OutputMetadata::default(),
        StaleContext {
            error: "device down",
            age: "2m ago",
        },
        Some(&template),
    ));
    assert_eq!(stale["text"], "42 / 2500 ppm · stale");
    assert_eq!(stale["class"], json!(["very_unhealthy", "stale"]));
}

#[test]
fn a_template_keeps_a_missing_sensor_as_the_missing_token() {
    let output = parse(
        &render_live_formatted(
            &SensorSnapshot {
                aqi: Some(10.0),
                ..SensorSnapshot::default()
            },
            OutputMetadata::default(),
            Some("PM {pm2p5}"),
        )
        .expect("pm2p5 is a known placeholder"),
    );

    assert_eq!(output["text"], "PM -- ug/m3");
    assert!(output.get("percentage").is_none());

    for invalid_aqi in [-0.01, -1.0, -500.0, f64::MIN, 500.01, 501.0, 1e20, f64::MAX] {
        let snapshot = SensorSnapshot {
            aqi: Some(invalid_aqi),
            ..SensorSnapshot::default()
        };
        let templated = parse(
            &render_live_formatted(&snapshot, OutputMetadata::default(), Some("{aqi}"))
                .expect("aqi is a known placeholder"),
        );
        assert!(
            templated.get("percentage").is_none(),
            "for AQI {invalid_aqi}"
        );
        assert_eq!(templated["text"], "--", "for AQI {invalid_aqi}");
        assert_eq!(templated["class"], "unknown", "for AQI {invalid_aqi}");
    }
}

#[test]
fn a_comfort_only_template_uses_the_comfort_status() {
    let temperature = parse(
        &render_live_formatted(
            &SensorSnapshot {
                aqi: Some(42.0),
                temperature_c: Some(40.0),
                ..SensorSnapshot::default()
            },
            OutputMetadata::default(),
            Some("{temp}"),
        )
        .expect("temp is a known placeholder"),
    );
    assert_eq!(temperature["text"], "40.0 C");
    assert_eq!(temperature["class"], "elevated");

    let mixed = parse(
        &render_live_formatted(
            &SensorSnapshot {
                aqi: Some(42.0),
                temperature_c: Some(40.0),
                ..SensorSnapshot::default()
            },
            OutputMetadata::default(),
            Some("{aqi} {temp}"),
        )
        .expect("aqi and temp are known placeholders"),
    );
    assert_eq!(mixed["class"], "good");
    assert_eq!(mixed["percentage"], 42);
}

#[test]
fn a_template_on_a_stale_reading_drops_the_metrics_it_does_not_name() {
    let output = parse(
        &render_stale_formatted(
            &SensorSnapshot {
                aqi: Some(80.0),
                co2: Some(2100.0),
                ..SensorSnapshot::default()
            },
            OutputMetadata::default(),
            "device down",
            "2m ago",
            Some("{aqi}"),
        )
        .expect("aqi is a known placeholder"),
    );

    assert_eq!(output["text"], "80 · stale");
    assert_eq!(output["class"], json!(["moderate", "stale"]));
    assert_eq!(output["percentage"], 80);
}

#[test]
fn empty_stale_template_omits_leading_separator() {
    let empty = WaybarTemplate::parse("").expect("empty template is valid");
    let stale_typed = parse(&render_stale_with_template(
        &full_snapshot(),
        OutputMetadata::default(),
        StaleContext {
            error: "device down",
            age: "2m ago",
        },
        Some(&empty),
    ));
    assert_eq!(stale_typed["text"], "stale");
    assert_eq!(stale_typed["class"], json!(["unknown", "stale"]));
    assert!(stale_typed.get("percentage").is_none());

    let stale_formatted = parse(
        &render_stale_formatted(
            &full_snapshot(),
            OutputMetadata::default(),
            "device down",
            "2m ago",
            Some(""),
        )
        .expect("empty template is valid"),
    );
    assert_eq!(stale_formatted, stale_typed);
}

#[test]
fn unknown_unclosed_and_nested_placeholders_are_rejected_with_exact_messages() {
    let unknown = parse_format("{nope}").expect_err("unknown placeholder must fail");
    assert_eq!(
        unknown,
        WaybarFormatError::UnknownPlaceholder("nope".to_owned())
    );
    assert_eq!(
        unknown.to_string(),
        format!("unknown waybar placeholder `{{nope}}`. Known placeholders: {KNOWN_PLACEHOLDERS}")
    );

    for bad in ["{aqi", "aqi}", "{aqi {co2}", "{aqi{", "{{{aqi"] {
        let err = parse_format(bad).expect_err("malformed braces must fail");
        assert_eq!(err, WaybarFormatError::UnclosedPlaceholder, "for `{bad}`");
        assert_eq!(err.to_string(), "waybar format has an unmatched `{` or `}`");
    }

    let escaped =
        render_live_formatted(&full_snapshot(), OutputMetadata::default(), Some("{{aqi}}"))
            .expect("escaped braces are literal");
    assert!(
        escaped.contains("\"text\":\"{aqi}\""),
        "escaped braces should stay literal, got {escaped}"
    );
}

#[test]
fn every_metric_id_alias_and_advertised_name_resolves_cleanly() {
    let snapshot = full_snapshot();
    let advertised: Vec<&str> = KNOWN_PLACEHOLDERS.split(", ").collect();

    for id in MetricId::ALL {
        let canonical = WaybarTemplate::parse(&format!("{{{}}}", id.key()))
            .unwrap_or_else(|err| panic!("metric key `{}` must parse: {err}", id.key()));
        assert_eq!(canonical.referenced_metrics(), &[id]);

        let aliases = aliases_for(id);
        assert!(
            aliases.iter().any(|alias| advertised.contains(alias)),
            "metric `{}` has no alias advertised in KNOWN_PLACEHOLDERS",
            id.key()
        );

        for &alias in aliases {
            let template =
                WaybarTemplate::parse(&format!("{{{alias}}}")).expect("alias must parse");
            assert_eq!(template.referenced_metrics(), &[id]);
            let output = parse(&render_live_with_template(
                &snapshot,
                OutputMetadata::default(),
                Some(&template),
            ));
            assert!(output["text"].is_string());
        }
    }

    for name in advertised {
        WaybarTemplate::parse(&format!("{{{name}}}"))
            .unwrap_or_else(|err| panic!("advertised placeholder `{name}` failed: {err}"));
    }
}

#[test]
fn template_supports_from_str_try_from_referenced_metrics_and_clonable_errors() {
    let via_parse = WaybarTemplate::parse("{co2} / {aqi} / {co2}").expect("valid template");
    let via_from_str: WaybarTemplate = "{co2} / {aqi} / {co2}".parse().expect("FromStr parses");
    let via_try_from = WaybarTemplate::try_from("{co2} / {aqi} / {co2}").expect("TryFrom parses");

    assert_eq!(via_from_str, via_parse);
    assert_eq!(via_try_from, via_parse);
    assert_eq!(
        via_parse.referenced_metrics(),
        &[MetricId::Co2, MetricId::Aqi]
    );

    let literal_only: WaybarTemplate = "plain text".parse().expect("literal template");
    assert!(literal_only.referenced_metrics().is_empty());

    let unknown_from_str = "{nope}"
        .parse::<WaybarTemplate>()
        .expect_err("FromStr rejects unknown");
    let unknown_try_from = WaybarTemplate::try_from("{nope}").expect_err("TryFrom rejects unknown");
    assert_eq!(unknown_from_str, unknown_try_from);
    assert_eq!(unknown_from_str.clone(), unknown_from_str);

    let unclosed = WaybarTemplate::try_from("{aqi").expect_err("TryFrom rejects unclosed");
    assert_eq!(unclosed.clone(), WaybarFormatError::UnclosedPlaceholder);
}

#[test]
fn template_literals_with_del_and_c1_controls_are_escaped_losslessly() {
    let prefix = "\u{009d}52;c;SGVsbG8=\u{009c}\u{009b}31m\u{007f}\u{0080}";
    let template = format!("{prefix}{{aqi}}");

    let live_raw =
        render_live_formatted(&full_snapshot(), OutputMetadata::default(), Some(&template))
            .expect("template should parse");
    assert!(
        !live_raw
            .chars()
            .any(|ch| matches!(ch, '\u{007f}'..='\u{009f}')),
        "raw DEL/C1 bytes leaked into templated live Waybar JSON: {live_raw:?}"
    );
    assert!(live_raw.contains("\\u009d") && live_raw.contains("\\u007f"));
    let live = parse(&live_raw);
    assert_eq!(live["text"], format!("{prefix}42"));

    let stale_raw = render_stale_formatted(
        &full_snapshot(),
        OutputMetadata::default(),
        "down",
        "1m ago",
        Some(&template),
    )
    .expect("template should parse");
    assert!(
        !stale_raw
            .chars()
            .any(|ch| matches!(ch, '\u{007f}'..='\u{009f}')),
        "raw DEL/C1 bytes leaked into templated stale Waybar JSON: {stale_raw:?}"
    );
    let stale = parse(&stale_raw);
    assert_eq!(stale["text"], format!("{prefix}42 · stale"));
}
