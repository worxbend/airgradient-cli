//! Tests for side-effect warning suppression when config setters overwrite
//! malformed fields on disk.

use std::fs;

use super::super::*;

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
