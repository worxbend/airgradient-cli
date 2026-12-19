//! Tests for concurrent-modification detection, atomic merges,
//! versioned display reads, non-object rejection, and filesystem errors.

use std::fs;

use super::super::*;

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

    let (expected, _) = read_display_config_with_version(&path).unwrap();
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

#[test]
fn update_config_detects_missing_to_created_and_existing_to_deleted_races() {
    let temp_dir = tempfile::tempdir().unwrap();

    // Missing -> created during modify callback.
    let created_path = temp_dir.path().join("created.json");
    let concurrent = r#"{"server_url":"http://192.168.1.88/","desktop_only":true}"#;
    let create_race = update_config(&created_path, |config| {
        config.theme = "nord".to_owned();
        fs::write(&created_path, concurrent).unwrap();
    });
    assert!(
        matches!(create_race, Err(ConfigError::ConcurrentModification { .. })),
        "{create_race:?}"
    );
    assert_eq!(fs::read_to_string(&created_path).unwrap(), concurrent);

    // Existing -> deleted during modify callback.
    let deleted_path = temp_dir.path().join("deleted.json");
    set_theme(&deleted_path, "nord").unwrap();
    let delete_race = update_config(&deleted_path, |config| {
        config.theme = "mono".to_owned();
        fs::remove_file(&deleted_path).unwrap();
    });
    assert!(
        matches!(delete_race, Err(ConfigError::ConcurrentModification { .. })),
        "{delete_race:?}"
    );
    assert!(
        !deleted_path.exists(),
        "failed update_config must not recreate a concurrently deleted file"
    );
}

#[test]
fn write_config_if_unchanged_detects_missing_to_created_and_existing_to_deleted_races() {
    let temp_dir = tempfile::tempdir().unwrap();

    // Missing -> created before save.
    let created_path = temp_dir.path().join("created.json");
    let (missing_version, missing_display) =
        read_display_config_with_version(&created_path).unwrap();
    assert_eq!(missing_display.config, Config::default());

    let concurrent = r#"{"server_url":"http://192.168.1.77/","desktop_only":1}"#;
    fs::write(&created_path, concurrent).unwrap();

    let create_race =
        write_config_if_unchanged(&created_path, &Config::default(), &missing_version);
    assert!(
        matches!(create_race, Err(ConfigError::ConcurrentModification { .. })),
        "{create_race:?}"
    );
    assert_eq!(fs::read_to_string(&created_path).unwrap(), concurrent);

    // Existing -> deleted before save.
    let deleted_path = temp_dir.path().join("deleted.json");
    set_theme(&deleted_path, "nord").unwrap();
    let (existing_version, _) = read_display_config_with_version(&deleted_path).unwrap();
    fs::remove_file(&deleted_path).unwrap();

    let delete_race =
        write_config_if_unchanged(&deleted_path, &Config::default(), &existing_version);
    assert!(
        matches!(delete_race, Err(ConfigError::ConcurrentModification { .. })),
        "{delete_race:?}"
    );
    assert!(
        !deleted_path.exists(),
        "failed write_config_if_unchanged must not recreate a deleted file"
    );
}

#[test]
fn write_config_if_unchanged_uncontended_create_and_merge_preserve_unknown_keys() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("nested").join("config.json");

    // Uncontended create from missing file.
    let (missing_version, display) = read_display_config_with_version(&path).unwrap();
    assert_eq!(display.config, Config::default());
    let initial = Config {
        server_url: Some("http://192.168.1.10/".to_owned()),
        theme: "nord".to_owned(),
        ..Config::default()
    };
    write_config_if_unchanged(&path, &initial, &missing_version).unwrap();
    assert_eq!(read_config(&path).unwrap(), initial);

    // Inject unknown desktop keys, then read-with-version and save an edit.
    fs::write(
        &path,
        r#"{"server_url":"http://192.168.1.10/","theme":"nord","desktop_extra":{"pinned":true}}"#,
    )
    .unwrap();
    let (version, mut display) = read_display_config_with_version(&path).unwrap();
    display.config.theme = "gruvbox".to_owned();
    display.config.refresh_interval = RefreshInterval::from_secs(120).unwrap();

    write_config_if_unchanged(&path, &display.config, &version).unwrap();

    let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["desktop_extra"], serde_json::json!({"pinned": true}));
    assert_eq!(raw["theme"], "gruvbox");
    assert_eq!(raw["refresh_interval_secs"], 120);
    assert_eq!(raw["server_url"], "http://192.168.1.10/");
}

#[test]
fn non_object_top_level_json_returns_top_level_not_object_across_store_paths() {
    let temp_dir = tempfile::tempdir().unwrap();

    for payload in ["[]", "\"hello\"", "42", "true", "null"] {
        let path = temp_dir.path().join("non-object.json");
        fs::write(&path, payload).unwrap();
        let version = config_version(&path);

        assert!(
            matches!(
                read_display_config(&path),
                Err(ConfigError::TopLevelNotObject { .. })
            ),
            "read_display_config({payload})"
        );
        assert!(
            matches!(
                read_display_config_with_version(&path),
                Err(ConfigError::TopLevelNotObject { .. })
            ),
            "read_display_config_with_version({payload})"
        );
        assert!(
            matches!(
                write_config(&path, &Config::default()),
                Err(ConfigError::TopLevelNotObject { .. })
            ),
            "write_config({payload})"
        );
        assert!(
            matches!(
                write_config_if_unchanged(&path, &Config::default(), &version),
                Err(ConfigError::TopLevelNotObject { .. })
            ),
            "write_config_if_unchanged({payload})"
        );
        assert!(
            matches!(
                update_config(&path, |_| {}),
                Err(ConfigError::TopLevelNotObject { .. })
            ),
            "update_config({payload})"
        );
    }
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

#[test]
fn config_reads_accept_exact_size_limit_and_reject_oversized_or_non_utf8_files() {
    let temp_dir = tempfile::tempdir().unwrap();
    let max_bytes = usize::try_from(MAX_CONFIG_BYTES).expect("MAX_CONFIG_BYTES fits in usize");

    let prefix = r#"{"theme":"nord","pad":""#;
    let suffix = r#""}"#;
    let exact_pad = max_bytes - prefix.len() - suffix.len();

    let exact_path = temp_dir.path().join("exact.json");
    let exact_payload = format!("{prefix}{}{suffix}", "a".repeat(exact_pad));
    assert_eq!(exact_payload.len(), max_bytes);
    fs::write(&exact_path, &exact_payload).unwrap();

    assert_eq!(read_config(&exact_path).unwrap().theme, "nord");
    assert_eq!(
        read_display_config(&exact_path).unwrap().config.theme,
        "nord"
    );

    let oversized_path = temp_dir.path().join("oversized.json");
    let oversized_payload = format!("{prefix}{}{suffix}", "a".repeat(exact_pad + 1));
    assert_eq!(oversized_payload.len(), max_bytes + 1);
    fs::write(&oversized_path, &oversized_payload).unwrap();

    for result in [
        read_config(&oversized_path).map(|_| ()),
        read_display_config(&oversized_path).map(|_| ()),
        read_server_url(&oversized_path).map(|_| ()),
        write_config(&oversized_path, &Config::default()),
    ] {
        assert!(
            matches!(
                result,
                Err(ConfigError::Read { ref source, .. })
                    if source.kind() == std::io::ErrorKind::InvalidData
            ),
            "{result:?}"
        );
    }

    let invalid_utf8 = temp_dir.path().join("invalid-utf8.json");
    fs::write(&invalid_utf8, [0xff, 0xfe, 0xfd]).unwrap();
    assert!(matches!(
        read_config(&invalid_utf8),
        Err(ConfigError::Read { ref source, .. })
            if source.kind() == std::io::ErrorKind::InvalidData
    ));

    #[cfg(unix)]
    {
        let dev_zero = Path::new("/dev/zero");
        if dev_zero.exists() {
            assert!(matches!(
                read_config(dev_zero),
                Err(ConfigError::Read { ref source, .. })
                    if source.kind() == std::io::ErrorKind::InvalidData
            ));
        }
    }
}

#[test]
fn read_server_url_tolerates_unrelated_field_drift_and_rejects_corrupt_config() {
    let temp_dir = tempfile::tempdir().unwrap();

    // Missing file and absent/null `server_url` return `Ok(None)`.
    assert_eq!(
        read_server_url(&temp_dir.path().join("missing.json")).unwrap(),
        None
    );

    let drifted = temp_dir.path().join("drifted.json");
    fs::write(
        &drifted,
        r#"{
            "server_url": "http://192.168.1.201/",
            "theme": null,
            "refresh_interval_secs": 1,
            "notifications_enabled": "yes",
            "start_minimized": []
        }"#,
    )
    .unwrap();
    assert_eq!(
        read_server_url(&drifted).unwrap().as_deref(),
        Some("http://192.168.1.201/")
    );
    // Strict `read_config` still rejects the drifted fields.
    assert!(matches!(
        read_config(&drifted),
        Err(ConfigError::Parse { .. })
    ));

    let null_url = temp_dir.path().join("null-url.json");
    fs::write(&null_url, r#"{"server_url": null, "theme": 42}"#).unwrap();
    assert_eq!(read_server_url(&null_url).unwrap(), None);

    let absent_url = temp_dir.path().join("absent-url.json");
    fs::write(&absent_url, r#"{"refresh_interval_secs": "fast"}"#).unwrap();
    assert_eq!(read_server_url(&absent_url).unwrap(), None);

    let wrong_type = temp_dir.path().join("wrong-type.json");
    fs::write(&wrong_type, r#"{"server_url": 42}"#).unwrap();
    assert!(matches!(
        read_server_url(&wrong_type),
        Err(ConfigError::Parse { .. })
    ));

    let invalid_json = temp_dir.path().join("invalid.json");
    fs::write(&invalid_json, "{ not json").unwrap();
    assert!(matches!(
        read_server_url(&invalid_json),
        Err(ConfigError::Parse { .. })
    ));

    let non_object = temp_dir.path().join("array.json");
    fs::write(&non_object, "[]").unwrap();
    assert!(matches!(
        read_server_url(&non_object),
        Err(ConfigError::TopLevelNotObject { .. })
    ));

    assert!(matches!(
        read_server_url(temp_dir.path()),
        Err(ConfigError::Read { .. })
    ));
}
