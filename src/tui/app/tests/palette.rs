//! The `:` command palette: each verb it accepts, what it persists, and the
//! line-editing keys.

use super::*;

fn submit_palette(app: &mut TuiApp, command: &str) -> PaletteOutcome {
    app.open_command_palette();
    for c in command.chars() {
        app.palette_push_char(c);
    }
    app.palette_submit()
}

#[test]
fn palette_submit_sets_url_and_persists() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());

    app.open_command_palette();
    for c in "url 192.168.1.201".chars() {
        app.palette_push_char(c);
    }
    let outcome = app.palette_submit();

    assert_eq!(outcome, PaletteOutcome::Continue);
    assert_eq!(
        app.configured_url.as_ref().map(|u| u.to_string()),
        Some("http://192.168.1.201/".to_string())
    );
    assert_eq!(
        config::read_config(&path).unwrap().server_url.as_deref(),
        Some("http://192.168.1.201/")
    );
}

#[test]
fn palette_submit_rejects_out_of_range_refresh_interval() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    for c in "refresh 1".chars() {
        app.palette_push_char(c);
    }

    app.palette_submit();

    assert_eq!(app.refresh_interval, refresh(30));
    assert_eq!(
        app.palette_message.as_ref().map(|message| message.kind),
        Some(PaletteMessageKind::Error)
    );
}

#[test]
fn palette_submit_quit_returns_quit_outcome() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    app.palette_push_char('q');

    assert_eq!(app.palette_submit(), PaletteOutcome::Quit);
}

#[test]
fn palette_submit_unknown_command_shows_error_and_stays() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    for c in "bogus".chars() {
        app.palette_push_char(c);
    }

    let outcome = app.palette_submit();

    assert_eq!(outcome, PaletteOutcome::Continue);
    assert_eq!(
        app.palette_message.as_ref().map(|message| message.kind),
        Some(PaletteMessageKind::Error)
    );
}

#[test]
fn ctrl_w_deletes_the_word_before_the_cursor() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    for c in "url 192.168.1.201".chars() {
        app.palette_push_char(c);
    }

    app.palette_delete_word();
    assert_eq!(app.palette_input, "url ");

    app.palette_delete_word();
    assert_eq!(app.palette_input, "");

    // Deleting from an empty line is a no-op, not a panic.
    app.palette_delete_word();
    assert_eq!(app.palette_input, "");
}

#[test]
fn ctrl_u_clears_the_whole_palette_line() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    for c in "theme nord".chars() {
        app.palette_push_char(c);
    }

    app.palette_clear_line();

    assert_eq!(app.palette_input, "");
}

// -- Leader / which-key -------------------------------------------------

#[test]
fn palette_rejects_an_unknown_theme_without_touching_the_stored_one() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    let stored = theme::ALL[1];
    config::set_theme(&path, stored.id).unwrap();
    app.theme = stored;

    app.open_command_palette();
    for c in "theme drakula".chars() {
        app.palette_push_char(c);
    }
    app.palette_submit();

    let message = app.palette_message.clone().expect("message should be set");
    assert!(
        message.text.contains("unknown theme: drakula"),
        "{}",
        message.text
    );
    assert_eq!(message.kind, PaletteMessageKind::Error);
    assert_eq!(app.theme.id, stored.id);
    assert_eq!(config::read_config(&path).unwrap().theme, stored.id);
}

#[test]
fn palette_save_writes_the_live_session_to_the_config_file() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    app.configured_url = Some(DeviceUrl::parse("http://192.168.1.77/").unwrap());
    app.refresh_interval = refresh(45);
    app.theme = theme::ALL[1];

    app.open_command_palette();
    for c in "save".chars() {
        app.palette_push_char(c);
    }
    app.palette_submit();

    let message = app.palette_message.clone().expect("message should be set");
    assert_eq!(
        message.kind,
        PaletteMessageKind::Success,
        "{}",
        message.text
    );
    let saved = config::read_config(&path).unwrap();
    assert_eq!(saved.server_url.as_deref(), Some("http://192.168.1.77/"));
    assert_eq!(saved.refresh_interval.as_secs(), 45);
    assert_eq!(saved.theme, theme::ALL[1].id);
}

#[test]
fn palette_save_reports_when_there_is_no_config_file() {
    let mut app = app_with_refresh(refresh(30));

    app.open_command_palette();
    for c in "save".chars() {
        app.palette_push_char(c);
    }
    app.palette_submit();

    let message = app.palette_message.clone().expect("message should be set");
    assert_eq!(message.kind, PaletteMessageKind::Error, "{}", message.text);
    assert!(message.text.contains("no config file"), "{}", message.text);
}

#[test]
fn palette_reports_persistence_errors_without_emitting_fake_success() {
    let temp_dir = tempfile::tempdir().unwrap();
    let corrupt_path = temp_dir.path().join("corrupt.json");
    std::fs::write(&corrupt_path, "{corrupt").unwrap();
    let unwritable_path = temp_dir.path().join("as-dir");
    std::fs::create_dir(&unwritable_path).unwrap();

    for (path, expected_cause) in [(&corrupt_path, "line 1"), (&unwritable_path, "as-dir")] {
        let mut app = app_with_refresh(refresh(30));
        app.config_path = Some(path.clone());

        for command in ["url 192.168.1.201", "refresh 45", "theme nord"] {
            app.open_command_palette();
            for c in command.chars() {
                app.palette_push_char(c);
            }
            assert_eq!(app.palette_submit(), PaletteOutcome::Continue);

            let message = app.palette_message.clone().expect("message should be set");
            assert_eq!(
                message.kind,
                PaletteMessageKind::Error,
                "{command}: {}",
                message.text
            );
            assert!(
                message.text.contains("applied for this session"),
                "{command}: {}",
                message.text
            );
            assert!(
                message.text.contains(expected_cause),
                "{command}: {}",
                message.text
            );
        }

        // Live session state was still applied despite the disk failure.
        assert_eq!(
            app.configured_url.as_ref().map(DeviceUrl::as_str),
            Some("http://192.168.1.201/")
        );
        assert_eq!(app.refresh_interval, refresh(45));
        assert_eq!(app.theme.id, "nord");
    }
}

#[test]
fn palette_invalid_url_includes_root_cause_without_double_wrapping() {
    let mut app = app_with_refresh(refresh(30));

    app.open_command_palette();
    for c in "url http://192.168.1.201:99999".chars() {
        app.palette_push_char(c);
    }
    app.palette_submit();

    let message = app.palette_message.clone().expect("message should be set");
    assert_eq!(message.kind, PaletteMessageKind::Error);
    assert!(
        !message.text.starts_with("invalid url:"),
        "redundant prefix: {}",
        message.text
    );
    assert!(
        message.text.contains("invalid device URL"),
        "{}",
        message.text
    );
    assert!(
        message.text.contains("invalid port number"),
        "{}",
        message.text
    );
}

#[test]
fn palette_save_surfaces_full_error_chain() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    std::fs::write(&path, "{broken").unwrap();

    app.open_command_palette();
    for c in "save".chars() {
        app.palette_push_char(c);
    }
    app.palette_submit();

    let message = app.palette_message.clone().expect("message should be set");
    assert_eq!(message.kind, PaletteMessageKind::Error);
    assert!(
        message.text.contains("could not save config:"),
        "{}",
        message.text
    );
    assert!(message.text.contains("line 1"), "{}", message.text);
}

#[test]
fn format_error_chain_joins_sources_without_duplicating_transparent_wrappers() {
    let url_error = DeviceUrl::parse("http://192.168.1.201:99999").unwrap_err();
    let wrapped: config::ConfigError = url_error.into();
    let formatted = crate::terminal_text::format_error_chain(&wrapped);

    assert!(formatted.contains("invalid device URL"), "{formatted}");
    assert!(formatted.contains("invalid port number"), "{formatted}");
    assert_eq!(
        formatted.matches("invalid device URL").count(),
        1,
        "transparent wrapper should not duplicate message: {formatted}"
    );
}

#[test]
fn palette_save_without_configured_url_preserves_stored_url_and_unknown_keys() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    std::fs::write(
        &path,
        r#"{
            "server_url": "http://192.168.1.9/",
            "refresh_interval_secs": 30,
            "theme": "airgradient",
            "desktop_only_key": "keep-me"
        }"#,
    )
    .unwrap();

    assert_eq!(app.configured_url, None);
    app.refresh_interval = refresh(45);
    app.theme = theme::Theme::by_id("nord");

    assert_eq!(submit_palette(&mut app, "save"), PaletteOutcome::Continue);
    let message = app.palette_message.as_ref().expect("message should be set");
    assert_eq!(
        message.kind,
        PaletteMessageKind::Success,
        "{}",
        message.text
    );

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["server_url"], "http://192.168.1.9/");
    assert_eq!(saved["desktop_only_key"], "keep-me");
    assert_eq!(saved["refresh_interval_secs"], 45);
    assert_eq!(saved["theme"], "nord");
}

#[test]
fn palette_opens_config_settings_and_themes_views_and_returns_to_dashboard() {
    let mut app = app_with_refresh(refresh(30));

    for verb in ["config", "settings"] {
        assert_eq!(submit_palette(&mut app, verb), PaletteOutcome::Continue);
        assert_eq!(
            app.view,
            View::ConfigEditor,
            "{verb} should open ConfigEditor"
        );
        assert!(app.palette_input.is_empty());
        app.close_config_editor();
        assert_eq!(app.view, View::Dashboard);
    }

    assert_eq!(submit_palette(&mut app, "themes"), PaletteOutcome::Continue);
    assert_eq!(app.view, View::ThemeSettings);
    assert_eq!(app.theme_settings_return, View::Dashboard);
    app.close_theme_settings();
    assert_eq!(app.view, View::Dashboard);
}

#[test]
fn palette_refresh_and_theme_verbs_apply_and_persist_successfully() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());

    assert_eq!(
        submit_palette(&mut app, "refresh 45"),
        PaletteOutcome::Continue
    );
    assert_eq!(app.refresh_interval, refresh(45));
    let refresh_msg = app.palette_message.as_ref().expect("refresh message");
    assert_eq!(
        refresh_msg.kind,
        PaletteMessageKind::Success,
        "{}",
        refresh_msg.text
    );
    assert!(refresh_msg.text.contains("45s"), "{}", refresh_msg.text);
    assert_eq!(
        config::read_config(&path).unwrap().refresh_interval,
        refresh(45)
    );

    assert_eq!(
        submit_palette(&mut app, "theme nord"),
        PaletteOutcome::Continue
    );
    assert_eq!(app.theme.id, "nord");
    let theme_msg = app.palette_message.as_ref().expect("theme message");
    assert_eq!(
        theme_msg.kind,
        PaletteMessageKind::Success,
        "{}",
        theme_msg.text
    );
    assert!(
        theme_msg.text.contains(app.theme.label),
        "{}",
        theme_msg.text
    );
    assert_eq!(config::read_config(&path).unwrap().theme, "nord");
}

#[test]
fn palette_close_backspace_and_ctrl_w_handle_trailing_whitespace_and_utf8() {
    let mut app = app_with_refresh(refresh(30));

    app.open_command_palette();
    for c in "theme café".chars() {
        app.palette_push_char(c);
    }
    app.palette_backspace();
    assert_eq!(app.palette_input, "theme caf");

    app.close_command_palette();
    assert_eq!(app.view, View::Dashboard);
    assert!(app.palette_input.is_empty());

    // Backspace on an empty buffer is a safe no-op.
    app.palette_backspace();
    assert!(app.palette_input.is_empty());

    // Ctrl-W strips trailing whitespace before deleting the preceding word,
    // including multi-byte UTF-8 characters.
    app.open_command_palette();
    for c in "theme café   ".chars() {
        app.palette_push_char(c);
    }
    app.palette_delete_word();
    assert_eq!(app.palette_input, "theme ");

    app.palette_input.push_str("日本語\t ");
    app.palette_delete_word();
    assert_eq!(app.palette_input, "theme ");

    app.palette_delete_word();
    assert_eq!(app.palette_input, "");
}

#[test]
fn palette_messages_sanitize_escape_sequences_at_the_model_boundary() {
    let success =
        PaletteMessage::success("saved \x1b]52;c;SGVsbG8=\x07\x1b[32mok\u{009b}0m\r\n\x7f");
    assert_eq!(success.text, "saved ok  ");
    assert!(!success.text.chars().any(char::is_control));

    let error = PaletteMessage::error("bad \u{009d}0;title\u{009c}\x1b[31mboom\x00");
    assert_eq!(error.text, "bad boom ");
    assert!(!error.text.chars().any(char::is_control));

    let temp_dir = tempfile::tempdir().unwrap();
    let escape_path = temp_dir
        .path()
        .join("cfg\x1b]52;c;SGVsbG8=\x07\x1b[31m.json");
    let mut app = app_with_refresh(refresh(30));
    app.config_path = Some(escape_path);
    assert_eq!(submit_palette(&mut app, "save"), PaletteOutcome::Continue);
    let saved_msg = app.palette_message.as_ref().expect("save message");
    assert_eq!(saved_msg.kind, PaletteMessageKind::Success);
    assert!(
        !saved_msg.text.chars().any(char::is_control),
        "{:?}",
        saved_msg.text
    );
    assert!(!saved_msg.text.contains("SGVsbG8="), "{:?}", saved_msg.text);

    app.open_command_palette();
    app.palette_input = "theme http://admin:hunter2@host\x1b]52;c;SGVsbG8=\x07".to_owned();
    assert_eq!(app.palette_submit(), PaletteOutcome::Continue);
    let theme_msg = app.palette_message.as_ref().expect("theme error");
    assert_eq!(theme_msg.kind, PaletteMessageKind::Error);
    assert!(!theme_msg.text.contains("hunter2"), "{:?}", theme_msg.text);
    assert!(!theme_msg.text.contains("SGVsbG8="), "{:?}", theme_msg.text);
    assert!(
        !theme_msg.text.chars().any(char::is_control),
        "{:?}",
        theme_msg.text
    );
}

#[test]
fn palette_push_char_ignores_control_characters() {
    let mut app = app_with_refresh(refresh(30));
    app.open_command_palette();
    for ch in ['\x1b', '\x00', '\x07', '\n', '\r', '\t', '\x7f', '\u{009b}'] {
        app.palette_push_char(ch);
    }
    assert!(app.palette_input.is_empty());

    for ch in "url \x1b[31m192.168.1.5\u{009d}".chars() {
        app.palette_push_char(ch);
    }
    assert_eq!(app.palette_input, "url [31m192.168.1.5");
}
