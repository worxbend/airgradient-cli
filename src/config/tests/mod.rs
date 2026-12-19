//! Tests for config defaults, path precedence, refresh bounds, typed
//! persistence helpers, and the read/write round trip.

mod concurrency;
mod lossy;
mod read_limits;
mod setter_warnings;
mod version;

use std::{ffi::OsStr, fs};

use super::*;

#[test]
fn default_values_match_desktop_contract() {
    let config = Config::default();

    assert_eq!(config.server_url, None);
    assert_eq!(config.refresh_interval.as_secs(), 30);
    assert!(config.notifications_enabled);
    assert!(!config.start_minimized);
    assert_eq!(config.theme, "default");

    let from_empty_json: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(from_empty_json, config);
}

#[test]
fn path_resolution_prefers_explicit_override() {
    let override_path = Path::new("/tmp/custom-airgradient.json");
    let resolved = resolve_config_path_from(
        Some(override_path),
        Some(OsStr::new("/tmp/xdg")),
        Some(OsStr::new("/tmp/home")),
    )
    .unwrap();

    assert_eq!(resolved, override_path);
}

#[test]
fn path_resolution_uses_xdg_config_home() {
    let resolved = resolve_config_path_from(
        None,
        Some(OsStr::new("/tmp/xdg")),
        Some(OsStr::new("/tmp/home")),
    )
    .unwrap();

    assert_eq!(
        resolved,
        PathBuf::from("/tmp/xdg/airgradient-desktop/config.json")
    );
}

#[test]
fn path_resolution_falls_back_to_home_config() {
    let resolved = resolve_config_path_from(None, None, Some(OsStr::new("/tmp/home"))).unwrap();

    assert_eq!(
        resolved,
        PathBuf::from("/tmp/home/.config/airgradient-desktop/config.json")
    );
}

#[test]
fn path_resolution_filters_empty_env_vars_and_errors_when_unavailable() {
    let fallback_to_home =
        resolve_config_path_from(None, Some(OsStr::new("")), Some(OsStr::new("/tmp/home")))
            .unwrap();
    assert_eq!(
        fallback_to_home,
        PathBuf::from("/tmp/home/.config/airgradient-desktop/config.json")
    );

    let both_empty = resolve_config_path_from(None, Some(OsStr::new("")), Some(OsStr::new("")));
    assert!(
        matches!(both_empty, Err(ConfigError::ConfigDirectoryUnavailable)),
        "{both_empty:?}"
    );

    let both_missing = resolve_config_path_from(None, None, None);
    assert!(
        matches!(both_missing, Err(ConfigError::ConfigDirectoryUnavailable)),
        "{both_missing:?}"
    );
}

#[test]
fn path_resolution_ignores_relative_xdg_config_home_and_keeps_explicit_relative_override() {
    for relative in [".", "config", "./xdg", "../xdg"] {
        let resolved = resolve_config_path_from(
            None,
            Some(OsStr::new(relative)),
            Some(OsStr::new("/tmp/home")),
        )
        .unwrap();
        assert_eq!(
            resolved,
            PathBuf::from("/tmp/home/.config/airgradient-desktop/config.json"),
            "relative XDG_CONFIG_HOME={relative:?} must fall back to HOME"
        );

        let without_home = resolve_config_path_from(None, Some(OsStr::new(relative)), None);
        assert!(
            matches!(without_home, Err(ConfigError::ConfigDirectoryUnavailable)),
            "relative XDG_CONFIG_HOME={relative:?} without HOME must fail: {without_home:?}"
        );
    }

    let explicit_relative = Path::new("./custom/config.json");
    let resolved = resolve_config_path_from(
        Some(explicit_relative),
        Some(OsStr::new("/tmp/xdg")),
        Some(OsStr::new("/tmp/home")),
    )
    .unwrap();
    assert_eq!(resolved, explicit_relative);
}

#[test]
fn redacted_for_display_masks_credentials_without_mutating_other_fields() {
    let original = Config {
        server_url: Some("http://admin:p?ss@192.168.1.201".to_owned()),
        refresh_interval: RefreshInterval::from_secs(60).unwrap(),
        notifications_enabled: false,
        start_minimized: true,
        theme: "nord".to_owned(),
    };

    let redacted = original.redacted_for_display();

    assert_eq!(
        redacted.server_url.as_deref(),
        Some("http://***@192.168.1.201")
    );
    assert_eq!(redacted.refresh_interval, original.refresh_interval);
    assert_eq!(
        redacted.notifications_enabled,
        original.notifications_enabled
    );
    assert_eq!(redacted.start_minimized, original.start_minimized);
    assert_eq!(redacted.theme, original.theme);
    assert_eq!(
        original.server_url.as_deref(),
        Some("http://admin:p?ss@192.168.1.201")
    );

    let unset = Config::default();
    assert_eq!(unset.redacted_for_display(), unset);
}

#[test]
fn config_device_url_parses_optional_and_rejects_invalid_values() {
    let empty_cases = [None, Some(""), Some("   \t\n")];
    for raw in empty_cases {
        let cfg = Config {
            server_url: raw.map(str::to_owned),
            ..Config::default()
        };
        assert_eq!(cfg.device_url().unwrap(), None, "raw={raw:?}");
    }

    let valid = Config {
        server_url: Some("192.168.1.201/measures/current".to_owned()),
        ..Config::default()
    };
    assert_eq!(
        valid.device_url().unwrap().as_ref().map(DeviceUrl::as_str),
        Some("http://192.168.1.201/")
    );

    for bad in ["ftp://192.168.1.201", "http://user:pass@192.168.1.201"] {
        let cfg = Config {
            server_url: Some(bad.to_owned()),
            ..Config::default()
        };
        assert!(cfg.device_url().is_err(), "expected error for {bad}");
    }
}

#[test]
fn refresh_interval_bounds_are_enforced() {
    assert!(RefreshInterval::from_secs(MIN_REFRESH_INTERVAL_SECS).is_ok());
    assert!(RefreshInterval::from_secs(DEFAULT_REFRESH_INTERVAL_SECS).is_ok());
    assert!(RefreshInterval::from_secs(MAX_REFRESH_INTERVAL_SECS).is_ok());

    // The bound is now the type's, and `ConfigError` reports it verbatim
    // rather than restating the range in a second message.
    let too_short = set_refresh_interval(
        &std::env::temp_dir().join("airgradient-cli-nonexistent/config.json"),
        MIN_REFRESH_INTERVAL_SECS - 1,
    );
    assert!(matches!(
        too_short,
        Err(ConfigError::RefreshIntervalOutOfRange(_))
    ));
    assert!(
        too_short
            .unwrap_err()
            .to_string()
            .contains("must be between")
    );
}

#[test]
fn read_config_rejects_out_of_bounds_refresh_interval() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    fs::write(
        &path,
        r#"{"server_url":null,"refresh_interval_secs":1,"notifications_enabled":true,"start_minimized":false}"#,
    )
    .unwrap();

    // The bound is enforced while deserializing, so an out-of-range interval
    // surfaces as a parse failure — carrying the range in its message, which
    // is the part the user needs.
    let error = read_config(&path).expect_err("1s is below the minimum");

    assert!(matches!(error, ConfigError::Parse { .. }), "{error:?}");
    assert!(
        std::error::Error::source(&error)
            .is_some_and(|source| source.to_string().contains("must be between")),
        "{error:?}"
    );
}

#[test]
fn read_missing_config_returns_defaults() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("missing.json");

    assert_eq!(read_config(&path).unwrap(), Config::default());
}

#[test]
fn read_write_json_round_trip() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("nested").join("config.json");
    let config = Config {
        server_url: Some("http://192.168.1.201".to_owned()),
        refresh_interval: RefreshInterval::from_secs(60).unwrap(),
        notifications_enabled: false,
        start_minimized: true,
        theme: "nord".to_owned(),
    };

    write_config(&path, &config).unwrap();

    let contents = fs::read_to_string(&path).unwrap();
    let json: serde_json::Value = serde_json::from_str(&contents).unwrap();
    assert_eq!(json["server_url"], "http://192.168.1.201");
    assert_eq!(json["refresh_interval_secs"], 60);
    assert_eq!(json["notifications_enabled"], false);
    assert_eq!(json["start_minimized"], true);
    assert_eq!(json["theme"], "nord");
    assert_eq!(read_config(&path).unwrap(), config);
}

#[test]
fn set_url_normalizes_with_device_boundary_before_persisting() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");

    let config = set_url(&path, "192.168.1.201/sensors").unwrap().config;

    assert_eq!(config.server_url.as_deref(), Some("http://192.168.1.201/"));
    assert_eq!(
        read_config(&path).unwrap().server_url.as_deref(),
        Some("http://192.168.1.201/")
    );
}

#[test]
fn typed_persistence_helpers_store_validated_values_and_preserve_unknown_keys() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    fs::write(
        &path,
        r#"{"desktop_only": "kept", "start_minimized": true}"#,
    )
    .unwrap();

    let url = DeviceUrl::parse("192.168.1.202/extra").unwrap();
    let interval = RefreshInterval::from_secs(75).unwrap();

    set_device_url(&path, &url).unwrap();
    set_refresh(&path, interval).unwrap();

    let saved = read_config(&path).unwrap();
    assert_eq!(saved.server_url.as_deref(), Some("http://192.168.1.202/"));
    assert_eq!(saved.refresh_interval, interval);
    assert!(saved.start_minimized);

    let new_url = DeviceUrl::parse("https://monitor.local:8443").unwrap();
    let new_interval = RefreshInterval::from_secs(45).unwrap();
    set_session_settings(&path, Some(&new_url), new_interval, "dracula").unwrap();

    let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["desktop_only"], "kept");
    assert_eq!(raw["server_url"], "https://monitor.local:8443/");
    assert_eq!(raw["refresh_interval_secs"], 45);
    assert_eq!(raw["theme"], "dracula");
    assert_eq!(raw["start_minimized"], true);
}

#[test]
fn set_refresh_interval_persists_valid_value() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");

    let config = set_refresh_interval(&path, 120).unwrap().config;

    assert_eq!(config.refresh_interval.as_secs(), 120);
    assert_eq!(read_config(&path).unwrap().refresh_interval.as_secs(), 120);
}

#[test]
fn set_theme_persists_any_id_without_validation() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");

    let config = set_theme(&path, "dracula").unwrap().config;

    assert_eq!(config.theme, "dracula");
    assert_eq!(read_config(&path).unwrap().theme, "dracula");
}

#[test]
fn set_theme_preserves_other_fields() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_refresh_interval(&path, 90).unwrap();

    let config = set_theme(&path, "gruvbox").unwrap().config;

    assert_eq!(config.theme, "gruvbox");
    assert_eq!(config.refresh_interval.as_secs(), 90);
}

#[test]
fn write_leaves_no_temporary_file_behind() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");

    set_refresh_interval(&path, 60).unwrap();

    let leftovers: Vec<_> = fs::read_dir(temp_dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name != "config.json")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn saving_a_session_without_a_url_leaves_the_stored_one_alone() {
    // `:save` in a TUI started without a URL used to write null over whatever
    // the desktop app had stored. The session has nothing to say about that
    // field, so it must not speak for it.
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_url(&path, "192.168.1.10").unwrap();

    set_session(&path, None, RefreshInterval::from_secs(60).unwrap(), "nord").unwrap();

    let saved = read_config(&path).unwrap();
    assert_eq!(saved.server_url.as_deref(), Some("http://192.168.1.10/"));
    assert_eq!(saved.refresh_interval.as_secs(), 60);
    assert_eq!(saved.theme, "nord");
}

#[test]
fn saving_a_session_with_a_url_normalizes_and_stores_it() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_url(&path, "192.168.1.10").unwrap();

    set_session(
        &path,
        Some("192.168.1.55/ignored?debug=1"),
        RefreshInterval::from_secs(60).unwrap(),
        "nord",
    )
    .unwrap();

    assert_eq!(
        read_config(&path).unwrap().server_url.as_deref(),
        Some("http://192.168.1.55/")
    );
}

#[test]
fn set_session_rejects_credentials_and_invalid_urls_without_modifying_disk() {
    let temp_dir = tempfile::tempdir().unwrap();
    let existing = temp_dir.path().join("existing.json");
    set_url(&existing, "192.168.1.10").unwrap();
    let before = fs::read_to_string(&existing).unwrap();

    let missing = temp_dir.path().join("missing.json");

    for bad_url in [
        "http://admin:hunter2@192.168.1.55",
        "ftp://192.168.1.55",
        "http://192.168.1.55:99999",
        "   ",
    ] {
        let existing_err = set_session(
            &existing,
            Some(bad_url),
            RefreshInterval::from_secs(60).unwrap(),
            "nord",
        );
        assert!(
            matches!(existing_err, Err(ConfigError::UrlNormalization(_))),
            "bad_url={bad_url}: {existing_err:?}"
        );
        assert_eq!(
            fs::read_to_string(&existing).unwrap(),
            before,
            "failed set_session must not modify existing config"
        );

        let missing_err = set_session(
            &missing,
            Some(bad_url),
            RefreshInterval::from_secs(60).unwrap(),
            "nord",
        );
        assert!(
            matches!(missing_err, Err(ConfigError::UrlNormalization(_))),
            "bad_url={bad_url}: {missing_err:?}"
        );
        assert!(
            !missing.exists(),
            "failed set_session must not create a missing config file"
        );
    }
}
