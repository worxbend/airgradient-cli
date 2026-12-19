//! Tests for config defaults, path precedence, refresh bounds, the
//! read/write round trip, and tolerant parsing.

use std::fs;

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
        Some(Path::new("/tmp/xdg")),
        Some(Path::new("/tmp/home")),
    )
    .unwrap();

    assert_eq!(resolved, override_path);
}

#[test]
fn path_resolution_uses_xdg_config_home() {
    let resolved = resolve_config_path_from(
        None,
        Some(Path::new("/tmp/xdg")),
        Some(Path::new("/tmp/home")),
    )
    .unwrap();

    assert_eq!(
        resolved,
        PathBuf::from("/tmp/xdg/airgradient-desktop/config.json")
    );
}

#[test]
fn path_resolution_falls_back_to_home_config() {
    let resolved = resolve_config_path_from(None, None, Some(Path::new("/tmp/home"))).unwrap();

    assert_eq!(
        resolved,
        PathBuf::from("/tmp/home/.config/airgradient-desktop/config.json")
    );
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
fn unknown_theme_value_type_warns_and_falls_back_to_default() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    fs::write(&path, r#"{"theme": 42}"#).unwrap();

    let display = read_display_config(&path).unwrap();

    assert_eq!(display.config.theme, "default");
    assert!(display.warnings.iter().any(|w| w.contains("theme")));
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

// -- Concurrent writers -------------------------------------------------

#[test]
fn a_read_modify_write_refuses_to_overwrite_a_concurrent_change() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_url(&path, "192.168.1.10").unwrap();

    // The window this guards is between `update_config`'s read and its write,
    // so the stand-in for the desktop app writes from inside the modify step —
    // which is the only way to land in that window deterministically.
    let concurrent =
        r#"{"server_url":"http://192.168.1.99/","desktop_only":"set by the other app"}"#;
    let result = update_config(&path, |config| {
        config.theme = "nord".to_string();
        fs::write(&path, concurrent).unwrap();
    });

    assert!(
        matches!(result, Err(ConfigError::ConcurrentModification { .. })),
        "{result:?}"
    );
    // Nothing was written, so the other program's change is still intact.
    assert_eq!(fs::read_to_string(&path).unwrap(), concurrent);
}

#[test]
fn an_uncontended_read_modify_write_still_goes_through() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_url(&path, "192.168.1.10").unwrap();

    set_theme(&path, "nord").expect("an uncontended write should succeed");

    assert_eq!(read_config(&path).unwrap().theme, "nord");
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
fn saving_a_session_with_a_url_stores_it() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_url(&path, "192.168.1.10").unwrap();

    set_session(
        &path,
        Some("http://192.168.1.55/"),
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
fn same_length_atomic_overwrite_triggers_concurrent_modification() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    set_theme(&path, "nord").unwrap();

    // Atomic replacement with an identical byte count (`"nord"` -> `"mono"`)
    // often completes within the same filesystem mtime tick; Unix `(dev, ino)`
    // in `ConfigVersion` still catches the new inode.
    let result = update_config(&path, |config| {
        config.refresh_interval = RefreshInterval::from_secs(60).unwrap();
        set_theme(&path, "mono").unwrap();
    });

    assert!(
        matches!(result, Err(ConfigError::ConcurrentModification { .. })),
        "{result:?}"
    );
    assert_eq!(read_config(&path).unwrap().theme, "mono");

    let expected = config_version(&path);
    set_theme(&path, "nord").unwrap();
    let unchanged_result = write_config_if_unchanged(&path, &Config::default(), &expected);
    assert!(
        matches!(
            unchanged_result,
            Err(ConfigError::ConcurrentModification { .. })
        ),
        "{unchanged_result:?}"
    );
}

#[cfg(unix)]
#[test]
fn read_config_propagates_permission_denied_instead_of_defaults() {
    use std::os::unix::fs::PermissionsExt;

    // Root bypasses DAC permission checks on Unix, so skip when run as root.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let temp_dir = tempfile::tempdir().unwrap();
    let locked_dir = temp_dir.path().join("locked");
    fs::create_dir(&locked_dir).unwrap();
    let path = locked_dir.join("config.json");
    fs::write(&path, r#"{"theme": "nord"}"#).unwrap();

    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let strict_result = read_config(&path);
    let display_result = read_display_config(&path);
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o700)).unwrap();

    assert!(
        matches!(
            strict_result,
            Err(ConfigError::Read { ref source, .. })
                if source.kind() == std::io::ErrorKind::PermissionDenied
        ),
        "{strict_result:?}"
    );
    assert!(
        matches!(
            display_result,
            Err(ConfigError::Read { ref source, .. })
                if source.kind() == std::io::ErrorKind::PermissionDenied
        ),
        "{display_result:?}"
    );
}
