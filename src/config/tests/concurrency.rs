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
    let result = update_config(&path, OverwrittenFields::default(), |config| {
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
    let result = update_config(&path, OverwrittenFields::default(), |config| {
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
    let create_race = update_config(&created_path, OverwrittenFields::default(), |config| {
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
    let delete_race = update_config(&deleted_path, OverwrittenFields::default(), |config| {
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
                update_config(&path, OverwrittenFields::default(), |_| {}),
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
fn same_length_in_place_overwrite_triggers_concurrent_modification() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    let first = r#"{"server_url":"http://192.168.1.10/","theme":"nord"}"#;
    let second = r#"{"server_url":"http://192.168.1.10/","theme":"mono"}"#;
    let third = r#"{"server_url":"http://192.168.1.10/","theme":"dark"}"#;
    assert_eq!(first.len(), second.len());
    assert_eq!(second.len(), third.len());

    fs::write(&path, first).unwrap();

    // In-place `O_TRUNC` overwrite with the exact same byte length keeps
    // `(dev, ino, len)` identical and typically completes within one coarse
    // timestamp tick; the content digest still catches it.
    let update_race = update_config(&path, OverwrittenFields::default(), |config| {
        config.refresh_interval = RefreshInterval::from_secs(60).unwrap();
        fs::write(&path, second).unwrap();
    });
    assert!(
        matches!(update_race, Err(ConfigError::ConcurrentModification { .. })),
        "{update_race:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), second);

    let (expected, _) = read_display_config_with_version(&path).unwrap();
    fs::write(&path, third).unwrap();
    let unchanged_race = write_config_if_unchanged(&path, &Config::default(), &expected);
    assert!(
        matches!(
            unchanged_race,
            Err(ConfigError::ConcurrentModification { .. })
        ),
        "{unchanged_race:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), third);
}

#[cfg(unix)]
#[test]
fn unix_fifo_is_rejected_without_blocking_and_regular_file_symlinks_remain_readable() {
    use std::{ffi::CString, os::unix::fs::symlink};

    let temp_dir = tempfile::tempdir().unwrap();
    let fifo = temp_dir.path().join("config.fifo");
    let c_path = CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());

    for result in [
        read_config(&fifo).map(|_| ()),
        read_display_config(&fifo).map(|_| ()),
        read_server_url(&fifo).map(|_| ()),
        write_config(&fifo, &Config::default()),
        update_config(&fifo, OverwrittenFields::default(), |_| {}).map(|_| ()),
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

    // Dotfile-manager symlinks to regular files must continue to work.
    let target = temp_dir.path().join("dotfiles-config.json");
    let link = temp_dir.path().join("config.json");
    fs::write(
        &target,
        r#"{"server_url":"http://192.168.1.201/","theme":"nord"}"#,
    )
    .unwrap();
    symlink(&target, &link).unwrap();

    assert_eq!(read_config(&link).unwrap().theme, "nord");
    assert_eq!(
        read_server_url(&link).unwrap().as_deref(),
        Some("http://192.168.1.201/")
    );
    let (_, display) = read_display_config_with_version(&link).unwrap();
    assert_eq!(display.config.theme, "nord");
}

#[cfg(unix)]
#[test]
fn update_config_propagates_permission_denied_instead_of_concurrent_modification() {
    use std::os::unix::fs::PermissionsExt;

    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let temp_dir = tempfile::tempdir().unwrap();
    let dir = temp_dir.path().join("restricted");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("config.json");
    fs::write(&path, r#"{"theme":"nord"}"#).unwrap();

    let missing_version = config_version(&temp_dir.path().join("absent.json"));
    let present_version = config_version(&path);

    let result = update_config(&path, OverwrittenFields::default(), |config| {
        config.theme = "mono".to_owned();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    });
    let unreadable_version = config_version(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    assert!(
        matches!(
            result,
            Err(ConfigError::Read { ref source, .. })
                if source.kind() == std::io::ErrorKind::PermissionDenied
        ),
        "{result:?}"
    );
    assert_ne!(unreadable_version, missing_version);
    assert_ne!(unreadable_version, present_version);
}

#[cfg(unix)]
#[test]
fn missing_to_dangling_symlink_triggers_concurrent_modification() {
    use std::os::unix::fs::symlink;

    let temp_dir = tempfile::tempdir().unwrap();
    let missing_target = temp_dir.path().join("never-exists.json");

    let update_path = temp_dir.path().join("update-link.json");
    let update_race = update_config(&update_path, OverwrittenFields::default(), |config| {
        config.theme = "nord".to_owned();
        symlink(&missing_target, &update_path).unwrap();
    });
    assert!(
        matches!(update_race, Err(ConfigError::ConcurrentModification { .. })),
        "{update_race:?}"
    );
    assert!(
        fs::symlink_metadata(&update_path)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let write_path = temp_dir.path().join("write-link.json");
    let (before_missing, _) = read_display_config_with_version(&write_path).unwrap();
    symlink(&missing_target, &write_path).unwrap();

    let write_race = write_config_if_unchanged(&write_path, &Config::default(), &before_missing);
    assert!(
        matches!(write_race, Err(ConfigError::ConcurrentModification { .. })),
        "{write_race:?}"
    );
    assert!(
        fs::symlink_metadata(&write_path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
