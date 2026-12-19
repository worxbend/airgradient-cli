//! The config editor's draft editing, validation, motions, and embedded theme
//! picker round-trips.
//!
//! Disk loading, saving, and concurrent-modification guards live in
//! [`persistence`].

mod persistence;

use super::*;

fn type_text(app: &mut TuiApp, text: &str) {
    for c in text.chars() {
        app.config_editor_push_char(c);
    }
}

fn select_field(app: &mut TuiApp, target: ConfigField) {
    app.config_editor_nav_first();
    for _ in 0..ConfigField::ALL.len() {
        if app.config_editor_field() == target {
            return;
        }
        app.config_editor_nav_down();
    }
    panic!("config field {target:?} not found");
}

fn replace_field(app: &mut TuiApp, field: ConfigField, value: &str) {
    select_field(app, field);
    app.config_editor_confirm();
    app.config_editor_clear_line();
    type_text(app, value);
    app.config_editor_confirm();
}

fn save_and_close(app: &mut TuiApp) {
    app.config_editor_nav_last();
    assert_eq!(app.config_editor_field(), ConfigField::SaveAndClose);
    app.config_editor_confirm();
}

#[test]
fn config_editor_toggles_booleans_immediately() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    select_field(&mut app, ConfigField::NotificationsEnabled);

    let before = app.config_draft.notifications_enabled;
    app.config_editor_confirm();
    assert_eq!(app.config_draft.notifications_enabled, !before);
}

// -- Rejected & validated edits -----------------------------------------

#[test]
fn a_rejected_value_stays_in_the_buffer_to_be_corrected() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_editor_confirm(); // begin editing the server URL

    type_text(&mut app, "ftp://192.168.1.4");
    app.config_editor_confirm(); // rejected: unsupported scheme

    assert_eq!(
        app.config_editor_editing.as_deref(),
        Some("ftp://192.168.1.4"),
        "a rejected value must not be thrown away"
    );
    assert!(app.config_editor_error.is_some());
    assert_eq!(app.config_draft.server_url, None);
}

#[test]
fn a_rejected_interval_stays_in_the_buffer_and_an_accepted_one_clears_it() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();

    replace_field(&mut app, ConfigField::RefreshInterval, "99999");
    assert_eq!(app.config_editor_editing.as_deref(), Some("99999"));
    assert!(app.config_editor_error.is_some());

    app.config_editor_clear_line();
    type_text(&mut app, "45");
    app.config_editor_confirm();

    assert_eq!(app.config_editor_editing, None);
    assert_eq!(app.config_editor_error, None);
    assert_eq!(app.config_draft.refresh_interval.as_secs(), 45);
}

#[test]
fn refresh_interval_accepts_trimmed_input_and_rejects_non_numeric_with_bounds() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();

    replace_field(&mut app, ConfigField::RefreshInterval, "  45  ");
    assert_eq!(app.config_editor_editing, None);
    assert_eq!(app.config_editor_error, None);
    assert_eq!(app.config_draft.refresh_interval, refresh(45));

    replace_field(&mut app, ConfigField::RefreshInterval, "abc");
    assert_eq!(app.config_editor_editing.as_deref(), Some("abc"));
    assert_eq!(app.config_draft.refresh_interval, refresh(45));
    let error = app
        .config_editor_error
        .as_deref()
        .expect("non-numeric refresh should be rejected");
    assert!(error.contains("abc"), "{error}");
    assert!(error.contains("between 5 and 3600"), "{error}");
}

#[test]
fn clearing_the_url_field_is_accepted_rather_than_rejected() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_draft.server_url = Some("http://192.168.1.4/".to_string());

    app.config_editor_confirm(); // begin editing
    app.config_editor_clear_line();
    app.config_editor_confirm(); // an empty URL means "no device configured"

    assert_eq!(app.config_editor_editing, None);
    assert_eq!(app.config_editor_error, None);
    assert_eq!(app.config_draft.server_url, None);
}

#[test]
fn invalid_url_in_config_editor_includes_parse_cause() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_editor_confirm();

    type_text(&mut app, "http://192.168.1.1:99999");
    app.config_editor_confirm();

    let error = app
        .config_editor_error
        .as_deref()
        .expect("invalid port should be reported");
    assert!(error.contains("invalid device URL"), "{error}");
    assert!(error.contains("invalid port number"), "{error}");
}

// -- Motions, chords & mouse selection ----------------------------------

#[test]
fn config_editor_motions_jump_to_the_ends_of_the_field_list() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();

    app.config_editor_nav_last();
    assert_eq!(app.config_editor_field(), ConfigField::SaveAndClose);

    app.config_editor_nav_first();
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);
}

#[test]
fn config_editor_half_page_moves_by_half_field_list_and_clamps() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);

    app.config_editor_half_page(1);
    assert_eq!(app.config_editor_field(), ConfigField::StartMinimized);

    app.config_editor_half_page(1);
    assert_eq!(app.config_editor_field(), ConfigField::SaveAndClose);

    app.config_editor_half_page(1);
    assert_eq!(app.config_editor_field(), ConfigField::SaveAndClose);

    app.config_editor_half_page(-1);
    assert_eq!(app.config_editor_field(), ConfigField::NotificationsEnabled);

    app.config_editor_half_page(-1);
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);

    app.config_editor_half_page(-1);
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);
}

#[test]
fn config_editor_delete_word_erases_trailing_word_and_ignores_idle_mode() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();

    // Outside edit mode, delete-word is a safe no-op.
    app.config_editor_delete_word();
    assert_eq!(app.config_editor_editing, None);

    app.config_editor_confirm();
    type_text(&mut app, "http://192.168.1.50 extra  ");

    app.config_editor_delete_word();
    assert_eq!(
        app.config_editor_editing.as_deref(),
        Some("http://192.168.1.50 ")
    );

    app.config_editor_delete_word();
    assert_eq!(app.config_editor_editing.as_deref(), Some(""));

    app.config_editor_delete_word();
    assert_eq!(app.config_editor_editing.as_deref(), Some(""));
}

#[test]
fn clicking_a_config_row_is_ignored_while_a_field_is_being_edited() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_editor_confirm(); // start editing the server URL
    assert!(app.config_editor_editing.is_some());

    app.select_config_field_index(4);

    // The click must not retarget the buffer the user is typing into.
    assert_eq!(app.config_editor_field(), ConfigField::ServerUrl);
}

// -- Embedded theme picker ----------------------------------------------

#[test]
fn esc_in_config_editor_restores_original_live_theme_after_embedded_theme_pick() {
    let mut app = app_with_refresh(refresh(30));
    let original = theme::ALL[0];
    let picked = theme::ALL[2];
    app.theme = original;

    app.open_config_editor();
    select_field(&mut app, ConfigField::Theme);

    app.config_editor_confirm();
    assert_eq!(app.view, View::ThemeSettings);
    app.select_theme_index(2);
    app.confirm_theme_settings();
    assert_eq!(app.view, View::ConfigEditor);
    assert_eq!(app.theme.id, picked.id);
    assert_eq!(app.config_draft.theme, picked.id);

    // Re-opening the picker from ConfigEditor starts on the draft theme, and
    // cancelling the picker returns to that draft theme preview.
    app.config_editor_confirm();
    assert_eq!(app.theme_cursor(), 2);
    app.select_theme_index(3);
    app.close_theme_settings();
    assert_eq!(app.view, View::ConfigEditor);
    assert_eq!(app.theme.id, picked.id);

    // Cancelling the config editor restores the original live theme.
    app.close_config_editor();
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(app.theme.id, original.id);
}

#[test]
fn opening_theme_picker_from_config_editor_starts_at_draft_theme() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    let stored = theme::ALL[3];
    config::set_theme(&path, stored.id).unwrap();
    app.theme = theme::ALL[0];

    app.open_config_editor();
    select_field(&mut app, ConfigField::Theme);
    app.config_editor_confirm();

    assert_eq!(app.view, View::ThemeSettings);
    assert_eq!(app.theme_cursor(), stored.index());
    assert_eq!(app.theme.id, stored.id);

    app.close_theme_settings();
    assert_eq!(app.theme.id, theme::ALL[0].id);
}

#[test]
fn theme_chosen_inside_the_config_editor_survives_save_and_close() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());
    config::set_theme(&path, theme::ALL[0].id).unwrap();
    let chosen = theme::ALL[1];

    app.open_config_editor();
    select_field(&mut app, ConfigField::Theme);
    app.config_editor_confirm();
    assert_eq!(app.view, View::ThemeSettings);
    app.select_theme_index(1);
    app.confirm_theme_settings();
    assert_eq!(app.view, View::ConfigEditor);

    save_and_close(&mut app);

    assert_eq!(app.theme.id, chosen.id);
    assert_eq!(config::read_config(&path).unwrap().theme, chosen.id);
}

#[test]
fn escape_laden_stored_server_url_sanitizes_on_edit_and_can_be_repaired() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_draft.server_url = Some(
        "http://admin:hunter2@192.168.1.9\x1b]52;c;SGVsbG8=\x07\x1b[31m\u{009b}1m/".to_owned(),
    );

    app.config_editor_confirm();
    let seeded = app
        .config_editor_editing
        .as_deref()
        .expect("edit buffer should open");
    assert_eq!(seeded, "http://***@192.168.1.9/");
    assert!(!seeded.contains("hunter2"), "{seeded:?}");
    assert!(!seeded.contains("SGVsbG8="), "{seeded:?}");
    assert!(!seeded.chars().any(char::is_control), "{seeded:?}");

    // Backspace deletes visible characters immediately and the user can repair the URL.
    app.config_editor_backspace();
    assert_eq!(
        app.config_editor_editing.as_deref(),
        Some("http://***@192.168.1.9")
    );
    app.config_editor_clear_line();
    type_text(&mut app, "http://192.168.1.9");
    app.config_editor_confirm();

    assert_eq!(app.config_editor_editing, None);
    assert_eq!(app.config_editor_error, None);
    assert_eq!(
        app.config_draft.server_url.as_deref(),
        Some("http://192.168.1.9/")
    );
}

#[test]
fn config_editor_push_char_ignores_control_characters() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();
    app.config_editor_confirm();

    for ch in ['\x1b', '\x00', '\x07', '\n', '\r', '\t', '\x7f', '\u{009b}'] {
        app.config_editor_push_char(ch);
    }
    assert_eq!(app.config_editor_editing.as_deref(), Some(""));

    type_text(&mut app, "http://192.168.1.5");
    app.config_editor_push_char('\x1b');
    app.config_editor_push_char('\u{009d}');
    assert_eq!(
        app.config_editor_editing.as_deref(),
        Some("http://192.168.1.5")
    );
}

#[test]
fn refresh_interval_error_redacts_embedded_credentials_and_strips_control_sequences() {
    let mut app = app_with_refresh(refresh(30));
    app.open_config_editor();

    replace_field(
        &mut app,
        ConfigField::RefreshInterval,
        "http://admin:hunter2@192.168.1.201",
    );
    let error = app
        .config_editor_error
        .as_deref()
        .expect("credentialed URL in refresh field must be rejected");
    assert!(!error.contains("hunter2"), "{error}");
    assert!(!error.contains("admin"), "{error}");
    assert!(error.contains("http://***@192.168.1.201"), "{error}");
    assert!(error.contains("between 5 and 3600"), "{error}");

    // Even if control sequences reach the buffer directly, the formatted error
    // redacts credentials before stripping escapes.
    app.config_editor_editing =
        Some("http://admin:hunter2\x1b]52;c;unterminated@192.168.1.201".to_owned());
    app.config_editor_confirm();
    let error = app
        .config_editor_error
        .as_deref()
        .expect("escape-laden credentialed input must be rejected");
    assert!(!error.contains("hunter2"), "{error}");
    assert!(!error.chars().any(char::is_control), "{error:?}");
}
