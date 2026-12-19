//! Disk loading, saving, concurrent-modification guards, error reporting, and
//! lossy-URL live-state preservation for the config editor.

use super::*;

#[test]
fn config_editor_save_persists_draft_and_applies_live_state() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());

    app.open_config_editor();
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);
    replace_field(&mut app, ConfigField::ServerUrl, "192.168.1.50");

    // Seeded refresh buffer ("30") edited via backspace.
    select_field(&mut app, ConfigField::RefreshInterval);
    app.config_editor_confirm();
    app.config_editor_backspace();
    app.config_editor_backspace();
    type_text(&mut app, "45");
    app.config_editor_confirm();

    save_and_close(&mut app);

    assert_eq!(app.view, View::Dashboard);
    assert_eq!(
        app.configured_url.as_ref().map(DeviceUrl::as_str),
        Some("http://192.168.1.50/")
    );
    assert_eq!(app.refresh_interval, refresh(45));

    let persisted = config::read_config(&path).unwrap();
    assert_eq!(
        persisted.server_url.as_deref(),
        Some("http://192.168.1.50/")
    );
    assert_eq!(persisted.refresh_interval.as_secs(), 45);
}

#[test]
fn config_editor_esc_discards_draft() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    config::set_refresh_interval(&path, 90).unwrap();

    app.open_config_editor();
    app.config_editor_confirm();
    type_text(&mut app, "192.168.1.99");
    app.config_editor_cancel_edit();
    app.close_config_editor();

    assert_eq!(app.view, View::Dashboard);
    assert_eq!(app.configured_url, None);
    assert_eq!(
        config::read_config(&path)
            .unwrap()
            .refresh_interval
            .as_secs(),
        90
    );
}

#[test]
fn a_malformed_field_does_not_reset_the_settings_next_to_it() {
    // Only the malformed field may fall back; neighbouring desktop keys must
    // survive Save & Close intact.
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{
            "server_url": "http://192.168.1.7/",
            "refresh_interval_secs": "not a number",
            "notifications_enabled": false,
            "start_minimized": true,
            "desktop_only_key": "kept"
        }"#,
    )
    .unwrap();

    let mut app = app_with_refresh(refresh(30));
    app.config_path = Some(path.clone());
    app.open_config_editor();

    assert!(!app.config_draft.notifications_enabled);
    assert!(app.config_draft.start_minimized);
    assert_eq!(
        app.config_draft.server_url.as_deref(),
        Some("http://192.168.1.7/")
    );
    assert_eq!(
        app.config_draft.refresh_interval.as_secs(),
        config::DEFAULT_REFRESH_INTERVAL_SECS
    );
    assert!(
        app.config_editor_error
            .as_deref()
            .is_some_and(|error| error.contains("refresh_interval_secs")),
        "{:?}",
        app.config_editor_error
    );

    save_and_close(&mut app);

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(written["notifications_enabled"], false);
    assert_eq!(written["start_minimized"], true);
    assert_eq!(written["desktop_only_key"], "kept");
}

#[test]
fn a_save_whose_file_changed_underneath_it_reports_rather_than_clobbers() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());

    app.open_config_editor();
    replace_field(&mut app, ConfigField::ServerUrl, "192.168.1.50");

    std::fs::write(
        &path,
        r#"{"server_url":"http://192.168.1.9/","refresh_interval_secs":30,
            "notifications_enabled":true,"start_minimized":false,"theme":"nord"}"#,
    )
    .unwrap();

    save_and_close(&mut app);

    assert_eq!(app.view, View::ConfigEditor);
    let reported = app
        .config_editor_error
        .as_deref()
        .expect("a refused save explains itself");
    assert!(reported.contains("changed"), "{reported}");

    let persisted = config::read_config(&path).unwrap();
    assert!(persisted.notifications_enabled);
    assert_eq!(persisted.server_url.as_deref(), Some("http://192.168.1.9/"));

    // Pressing Save again confirms the overwrite against the re-armed version.
    app.config_editor_confirm();

    assert_eq!(app.view, View::Dashboard);
    let persisted = config::read_config(&path).unwrap();
    assert_eq!(
        persisted.server_url.as_deref(),
        Some("http://192.168.1.50/")
    );
}

#[test]
fn save_detects_concurrent_deletion_and_second_save_recreates_file() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    config::set_refresh_interval(&path, 30).unwrap();

    app.open_config_editor();
    replace_field(&mut app, ConfigField::RefreshInterval, "45");
    std::fs::remove_file(&path).unwrap();

    save_and_close(&mut app);

    assert_eq!(app.view, View::ConfigEditor);
    assert!(!path.exists());
    assert!(
        app.config_editor_error
            .as_deref()
            .is_some_and(|msg| msg.contains("changed")),
        "{:?}",
        app.config_editor_error
    );

    app.config_editor_confirm();

    assert_eq!(app.view, View::Dashboard);
    assert_eq!(
        config::read_config(&path).unwrap().refresh_interval,
        refresh(45)
    );
}

#[test]
fn open_config_editor_surfaces_parse_error_and_non_object_json_error() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    app.refresh_interval = refresh(45);

    for (raw, expected) in [("{not valid json", "line 1"), ("[]", "JSON object")] {
        std::fs::write(&path, raw).unwrap();
        app.open_config_editor();

        assert_eq!(app.view, View::ConfigEditor);
        assert_eq!(app.config_draft.refresh_interval, refresh(45));
        let error = app
            .config_editor_error
            .as_deref()
            .expect("broken config should surface in config_editor_error");
        assert!(error.contains(&path.display().to_string()), "{error}");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn non_concurrent_save_errors_keep_config_editor_open() {
    let temp_dir = tempfile::tempdir().unwrap();
    let corrupt_path = temp_dir.path().join("corrupt.json");
    std::fs::write(&corrupt_path, "{corrupt").unwrap();
    let dir_path = temp_dir.path().join("as-dir");
    std::fs::create_dir(&dir_path).unwrap();

    for (path, expected_fragment) in [(&corrupt_path, "line 1"), (&dir_path, "as-dir")] {
        let mut app = app_with_refresh(refresh(30));
        app.config_path = Some(path.clone());
        app.open_config_editor();
        save_and_close(&mut app);

        assert_eq!(app.view, View::ConfigEditor);
        let error = app
            .config_editor_error
            .as_deref()
            .expect("non-concurrent save error should be reported");
        assert!(error.contains(expected_fragment), "{error}");
        assert!(!error.contains("changed on disk"), "{error}");
    }
}

#[test]
fn saving_lossy_bad_url_draft_preserves_live_configured_url() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"server_url":"ftp://192.168.1.9","refresh_interval_secs":30,"theme":"airgradient"}"#,
    )
    .unwrap();

    let mut app = app_with_url();
    app.config_path = Some(path.clone());
    app.open_config_editor();
    assert_eq!(
        app.config_draft.server_url.as_deref(),
        Some("ftp://192.168.1.9")
    );
    assert!(app.config_editor_error.is_some());

    // Edit an unrelated field and save without touching the lossy bad URL.
    replace_field(&mut app, ConfigField::RefreshInterval, "45");
    save_and_close(&mut app);

    assert_eq!(app.view, View::Dashboard);
    assert_eq!(app.refresh_interval, refresh(45));
    assert_eq!(
        app.configured_url.as_ref().map(DeviceUrl::as_str),
        Some("http://192.168.1.201/"),
        "a lossy unparseable URL in the file must not clear the working live URL"
    );
}

#[test]
fn config_editor_save_detects_concurrent_repair_after_initial_parse_error() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    std::fs::write(&path, "{not valid json").unwrap();

    app.open_config_editor();
    assert!(app.config_editor_error.is_some());

    std::fs::write(
        &path,
        r#"{"server_url":"http://192.168.1.9/","refresh_interval_secs":60,"theme":"nord"}"#,
    )
    .unwrap();

    save_and_close(&mut app);

    assert_eq!(app.view, View::ConfigEditor);
    assert!(
        app.config_editor_error
            .as_deref()
            .is_some_and(|msg| msg.contains("changed")),
        "{:?}",
        app.config_editor_error
    );
    assert_eq!(
        config::read_config(&path).unwrap().server_url.as_deref(),
        Some("http://192.168.1.9/")
    );
}

#[test]
fn open_config_editor_sanitizes_control_sequences_in_loaded_warnings() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    // Unterminated OSC 52 in server_url must be stripped without swallowing
    // the subsequent refresh_interval_secs warning or leaking control bytes.
    std::fs::write(
        &path,
        "{\
            \"server_url\": \"ftp://\\u001b]52;c;SGVsbG8=\\u0007\\u001b[31m192.168.1.9\\u009b1m\\u001b]52;c;unterminated\",\
            \"refresh_interval_secs\": \"bad\"\
        }",
    )
    .unwrap();

    app.open_config_editor();

    let error = app
        .config_editor_error
        .as_deref()
        .expect("malformed fields should produce a warning");
    assert!(!error.chars().any(char::is_control), "{error:?}");
    assert!(!error.contains("SGVsbG8="), "{error:?}");
    assert!(!error.contains("unterminated"), "{error:?}");
    assert!(error.contains("refresh_interval_secs"), "{error:?}");
}
