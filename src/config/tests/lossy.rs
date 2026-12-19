//! Table-driven coverage of every tolerant-repair branch in [`crate::config::lossy`].

use std::fs;

use serde_json::{Map, Value, json};

use super::super::{
    lossy::{config_from_object_lossy, display_config_from_object},
    *,
};

fn json_object(value: Value) -> Map<String, Value> {
    value
        .as_object()
        .cloned()
        .expect("test case must be an object")
}

#[test]
fn stored_url_with_credentials_is_redacted_in_display_warnings() {
    let temp_dir = tempfile::tempdir().unwrap();

    for (raw_url, secret, expected_masked) in [
        (
            "http://admin:hunter2@192.168.1.201",
            "hunter2",
            "***@192.168.1.201",
        ),
        ("http://admin:p/ass@:::", "p/ass", "***@:::"),
    ] {
        let path = temp_dir.path().join("config.json");
        fs::write(&path, format!(r#"{{"server_url": "{raw_url}"}}"#)).unwrap();

        let display = read_display_config(&path).unwrap();

        assert_eq!(display.config.server_url.as_deref(), Some(raw_url));
        assert_eq!(display.warnings.len(), 1, "{:?}", display.warnings);
        assert!(
            !display.warnings[0].contains(secret),
            "warning leaked credential: {}",
            display.warnings[0]
        );
        assert!(
            display.warnings[0].contains(expected_masked),
            "warning missing masked host: {}",
            display.warnings[0]
        );
    }
}

#[test]
fn lossy_server_url_repair_matrix() {
    struct Case {
        name: &'static str,
        input: Value,
        display_url: Option<&'static str>,
        lossy_url: Option<&'static str>,
        display_warning_substr: Option<&'static str>,
        lossy_warning_substr: Option<&'static str>,
    }

    let cases = [
        Case {
            name: "absent",
            input: json!({}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: None,
            lossy_warning_substr: None,
        },
        Case {
            name: "null",
            input: json!({"server_url": null}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: None,
            lossy_warning_substr: None,
        },
        Case {
            name: "whitespace-only kept as-is without warning",
            input: json!({"server_url": "   "}),
            display_url: Some("   "),
            lossy_url: Some("   "),
            display_warning_substr: None,
            lossy_warning_substr: None,
        },
        Case {
            name: "unnormalized valid url normalizes only for display",
            input: json!({"server_url": "192.168.1.201/extra"}),
            display_url: Some("http://192.168.1.201/"),
            lossy_url: Some("192.168.1.201/extra"),
            display_warning_substr: None,
            lossy_warning_substr: None,
        },
        Case {
            name: "unsupported scheme preserved with display warning only",
            input: json!({"server_url": "ftp://192.168.1.201"}),
            display_url: Some("ftp://192.168.1.201"),
            lossy_url: Some("ftp://192.168.1.201"),
            display_warning_substr: Some("could not be normalized"),
            lossy_warning_substr: None,
        },
        Case {
            name: "boolean falls back to null",
            input: json!({"server_url": true}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: Some("got boolean"),
            lossy_warning_substr: Some("got boolean"),
        },
        Case {
            name: "number falls back to null",
            input: json!({"server_url": 123}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: Some("got number"),
            lossy_warning_substr: Some("got number"),
        },
        Case {
            name: "array falls back to null",
            input: json!({"server_url": []}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: Some("got array"),
            lossy_warning_substr: Some("got array"),
        },
        Case {
            name: "object falls back to null",
            input: json!({"server_url": {}}),
            display_url: None,
            lossy_url: None,
            display_warning_substr: Some("got object"),
            lossy_warning_substr: Some("got object"),
        },
    ];

    for case in cases {
        let object = json_object(case.input);
        let display = display_config_from_object(&object);
        let (lossy_cfg, lossy_warnings) =
            config_from_object_lossy(&object, OverwrittenFields::default());

        assert_eq!(
            display.config.server_url.as_deref(),
            case.display_url,
            "display url case={}",
            case.name
        );
        assert_eq!(
            lossy_cfg.server_url.as_deref(),
            case.lossy_url,
            "lossy url case={}",
            case.name
        );

        match case.display_warning_substr {
            Some(substr) => assert!(
                display.warnings.iter().any(|w| w.contains(substr)),
                "case={} expected display warning containing {substr:?}, got {:?}",
                case.name,
                display.warnings
            ),
            None => assert!(
                display.warnings.is_empty(),
                "case={} unexpected display warnings: {:?}",
                case.name,
                display.warnings
            ),
        }

        match case.lossy_warning_substr {
            Some(substr) => assert!(
                lossy_warnings.iter().any(|w| w.contains(substr)),
                "case={} expected lossy warning containing {substr:?}, got {:?}",
                case.name,
                lossy_warnings
            ),
            None => assert!(
                lossy_warnings.is_empty(),
                "case={} unexpected lossy warnings: {:?}",
                case.name,
                lossy_warnings
            ),
        }
    }
}

#[test]
fn lossy_refresh_interval_repair_matrix() {
    let cases = [
        ("absent", json!({}), DEFAULT_REFRESH_INTERVAL_SECS, None),
        (
            "min bound",
            json!({"refresh_interval_secs": MIN_REFRESH_INTERVAL_SECS}),
            MIN_REFRESH_INTERVAL_SECS,
            None,
        ),
        (
            "max bound",
            json!({"refresh_interval_secs": MAX_REFRESH_INTERVAL_SECS}),
            MAX_REFRESH_INTERVAL_SECS,
            None,
        ),
        (
            "below min",
            json!({"refresh_interval_secs": MIN_REFRESH_INTERVAL_SECS - 1}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got 4"),
        ),
        (
            "above max",
            json!({"refresh_interval_secs": MAX_REFRESH_INTERVAL_SECS + 1}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got 3601"),
        ),
        (
            "negative integer",
            json!({"refresh_interval_secs": -5}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got -5"),
        ),
        (
            "floating point",
            json!({"refresh_interval_secs": 30.5}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got 30.5"),
        ),
        (
            "null",
            json!({"refresh_interval_secs": null}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got null"),
        ),
        (
            "boolean",
            json!({"refresh_interval_secs": false}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got boolean"),
        ),
        (
            "string",
            json!({"refresh_interval_secs": "30"}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got string"),
        ),
        (
            "array",
            json!({"refresh_interval_secs": [30]}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got array"),
        ),
        (
            "object",
            json!({"refresh_interval_secs": {"secs": 30}}),
            DEFAULT_REFRESH_INTERVAL_SECS,
            Some("got object"),
        ),
    ];

    for (name, input, expected_secs, expected_warning) in cases {
        let display = display_config_from_object(&json_object(input));
        assert_eq!(
            display.config.refresh_interval.as_secs(),
            expected_secs,
            "case={name}"
        );
        match expected_warning {
            Some(substr) => assert!(
                display
                    .warnings
                    .iter()
                    .any(|w| w.contains("refresh_interval_secs") && w.contains(substr)),
                "case={name}: {:?}",
                display.warnings
            ),
            None => assert!(
                display.warnings.is_empty(),
                "case={name}: {:?}",
                display.warnings
            ),
        }
    }
}

#[test]
fn lossy_boolean_fields_repair_matrix() {
    let invalid_values = [
        ("null", json!(null)),
        ("number", json!(1)),
        ("string", json!("true")),
        ("array", json!([])),
        ("object", json!({})),
    ];

    // Valid values and absent defaults.
    let defaults = display_config_from_object(&json_object(json!({})));
    assert!(defaults.config.notifications_enabled);
    assert!(!defaults.config.start_minimized);
    assert!(defaults.warnings.is_empty());

    let flipped = display_config_from_object(&json_object(json!({
        "notifications_enabled": false,
        "start_minimized": true
    })));
    assert!(!flipped.config.notifications_enabled);
    assert!(flipped.config.start_minimized);
    assert!(flipped.warnings.is_empty());

    for (type_name, bad_value) in invalid_values {
        let display = display_config_from_object(&json_object(json!({
            "notifications_enabled": bad_value,
            "start_minimized": bad_value
        })));
        assert!(
            display.config.notifications_enabled,
            "notifications_enabled default for {type_name}"
        );
        assert!(
            !display.config.start_minimized,
            "start_minimized default for {type_name}"
        );
        assert_eq!(display.warnings.len(), 2, "{:?}", display.warnings);
        assert!(
            display
                .warnings
                .iter()
                .any(|w| w.contains("notifications_enabled") && w.contains(type_name)),
            "{:?}",
            display.warnings
        );
        assert!(
            display
                .warnings
                .iter()
                .any(|w| w.contains("start_minimized") && w.contains(type_name)),
            "{:?}",
            display.warnings
        );
    }
}

#[test]
fn lossy_theme_repair_matrix() {
    let cases = [
        ("absent", json!({}), "default", None),
        ("null", json!({"theme": null}), "default", None),
        ("known string", json!({"theme": "nord"}), "nord", None),
        (
            "unknown future string",
            json!({"theme": "future-theme"}),
            "future-theme",
            None,
        ),
        (
            "boolean",
            json!({"theme": true}),
            "default",
            Some("got boolean"),
        ),
        (
            "number",
            json!({"theme": 42}),
            "default",
            Some("got number"),
        ),
        (
            "array",
            json!({"theme": ["nord"]}),
            "default",
            Some("got array"),
        ),
        (
            "object",
            json!({"theme": {"id": "nord"}}),
            "default",
            Some("got object"),
        ),
    ];

    for (name, input, expected_theme, expected_warning) in cases {
        let display = display_config_from_object(&json_object(input));
        assert_eq!(display.config.theme, expected_theme, "case={name}");
        match expected_warning {
            Some(substr) => assert!(
                display
                    .warnings
                    .iter()
                    .any(|w| w.contains("theme") && w.contains(substr)),
                "case={name}: {:?}",
                display.warnings
            ),
            None => assert!(
                display.warnings.is_empty(),
                "case={name}: {:?}",
                display.warnings
            ),
        }
    }
}

#[test]
fn setters_suppress_default_warnings_for_overwritten_fields_only() {
    let temp_dir = tempfile::tempdir().unwrap();

    // Repairing a malformed refresh interval must not emit "using 30".
    let refresh_path = temp_dir.path().join("refresh.json");
    fs::write(&refresh_path, r#"{"refresh_interval_secs": 99999}"#).unwrap();
    let updated = set_refresh_interval(&refresh_path, 45).unwrap();
    assert_eq!(updated.config.refresh_interval.as_secs(), 45);
    assert!(updated.warnings.is_empty(), "{:?}", updated.warnings);

    // Side-effect repairs to unrelated fields are still reported.
    let mixed_path = temp_dir.path().join("mixed.json");
    fs::write(
        &mixed_path,
        r#"{"refresh_interval_secs": 99999, "theme": 42, "server_url": 123}"#,
    )
    .unwrap();
    let updated = set_refresh_interval(&mixed_path, 45).unwrap();
    assert!(
        !updated
            .warnings
            .iter()
            .any(|w| w.contains("refresh_interval_secs")),
        "{:?}",
        updated.warnings
    );
    assert!(updated.warnings.iter().any(|w| w.contains("theme")));
    assert!(updated.warnings.iter().any(|w| w.contains("server_url")));

    // set_url and set_theme suppress only their own field's warning.
    let url_path = temp_dir.path().join("url.json");
    fs::write(&url_path, r#"{"server_url": 123}"#).unwrap();
    assert!(
        set_url(&url_path, "192.168.1.201")
            .unwrap()
            .warnings
            .is_empty()
    );

    let theme_path = temp_dir.path().join("theme.json");
    fs::write(&theme_path, r#"{"theme": 42}"#).unwrap();
    assert!(set_theme(&theme_path, "nord").unwrap().warnings.is_empty());

    // set_session_settings suppresses `server_url` only when `url.is_some()`.
    let session_no_url = temp_dir.path().join("session-no-url.json");
    fs::write(
        &session_no_url,
        r#"{"server_url": 123, "refresh_interval_secs": 99999, "theme": 42}"#,
    )
    .unwrap();
    let no_url_update = set_session_settings(
        &session_no_url,
        None,
        RefreshInterval::from_secs(60).unwrap(),
        "nord",
    )
    .unwrap();
    assert_eq!(
        no_url_update.warnings.len(),
        1,
        "{:?}",
        no_url_update.warnings
    );
    assert!(no_url_update.warnings[0].contains("server_url"));

    let session_with_url = temp_dir.path().join("session-with-url.json");
    fs::write(
        &session_with_url,
        r#"{"server_url": 123, "refresh_interval_secs": 99999, "theme": 42, "notifications_enabled": "yes"}"#,
    )
    .unwrap();
    let url = DeviceUrl::parse("192.168.1.201").unwrap();
    let with_url_update = set_session_settings(
        &session_with_url,
        Some(&url),
        RefreshInterval::from_secs(60).unwrap(),
        "nord",
    )
    .unwrap();
    assert_eq!(
        with_url_update.warnings.len(),
        1,
        "{:?}",
        with_url_update.warnings
    );
    assert!(with_url_update.warnings[0].contains("notifications_enabled"));
}
