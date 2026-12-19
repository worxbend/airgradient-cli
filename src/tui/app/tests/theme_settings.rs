//! The theme picker: live preview, cancel, confirm, and the motions and clicks
//! that move its cursor.

use super::*;

#[test]
fn theme_settings_preview_reverts_on_close_without_confirm() {
    let mut app = app_with_refresh(refresh(30));
    let original = app.theme;

    app.open_theme_settings();
    app.theme_cursor_down();
    assert_ne!(app.theme.id, original.id);

    app.close_theme_settings();
    assert_eq!(app.theme.id, original.id);
    assert_eq!(app.view, View::Dashboard);
}

#[test]
fn theme_settings_confirm_applies_and_persists() {
    let temp_dir = tempfile::tempdir().unwrap();
    let (mut app, path) = app_with_config(temp_dir.path());

    app.open_theme_settings();
    app.theme_cursor_down();
    let chosen = app.theme;
    app.confirm_theme_settings();

    assert_eq!(app.theme.id, chosen.id);
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(
        config::read_config(&path).unwrap().theme,
        chosen.id.to_string()
    );
}

#[test]
fn theme_motions_jump_to_the_ends_of_the_list() {
    let mut app = app_with_refresh(refresh(30));
    app.open_theme_settings();

    app.theme_cursor_last();
    assert_eq!(app.theme_cursor(), theme::ALL.len() - 1);
    assert_eq!(app.theme, theme::ALL[theme::ALL.len() - 1]);

    app.theme_cursor_first();
    assert_eq!(app.theme_cursor(), 0);
    assert_eq!(app.theme, theme::ALL[0]);
}

#[test]
fn theme_half_page_motions_stay_inside_the_list() {
    let mut app = app_with_refresh(refresh(30));
    app.open_theme_settings();
    app.theme_cursor_first();

    app.theme_cursor_half_page(1);
    assert_eq!(app.theme_cursor(), theme::ALL.len() / 2);

    // Repeated scrolling clamps at the end rather than wrapping or panicking.
    for _ in 0..5 {
        app.theme_cursor_half_page(1);
    }
    assert_eq!(app.theme_cursor(), theme::ALL.len() - 1);

    for _ in 0..5 {
        app.theme_cursor_half_page(-1);
    }
    assert_eq!(app.theme_cursor(), 0);
}

#[test]
fn clicking_a_theme_row_selects_and_previews_it() {
    let mut app = app_with_refresh(refresh(30));
    app.open_theme_settings();

    app.select_theme_index(3);

    assert_eq!(app.theme_cursor(), 3);
    assert_eq!(app.theme, theme::ALL[3]);
}

#[test]
fn selecting_out_of_range_clamps_instead_of_panicking() {
    let mut app = app_with_refresh(refresh(30));
    app.open_theme_settings();

    app.select_theme_index(usize::MAX);

    assert_eq!(app.theme_cursor(), theme::ALL.len() - 1);
}

#[test]
fn theme_settings_confirm_reports_persistence_error_while_keeping_session_theme() {
    let temp_dir = tempfile::tempdir().unwrap();
    let corrupt_path = temp_dir.path().join("corrupt.json");
    std::fs::write(&corrupt_path, "{broken").unwrap();
    let unwritable_path = temp_dir.path().join("dir-not-file");
    std::fs::create_dir(&unwritable_path).unwrap();

    for (path, expected_cause) in [
        (&corrupt_path, "line 1"),
        (&unwritable_path, "dir-not-file"),
    ] {
        let mut app = app_with_refresh(refresh(30));
        app.config_path = Some(path.clone());

        app.open_theme_settings();
        app.theme_cursor_down();
        let chosen = app.theme;
        app.confirm_theme_settings();

        assert_eq!(app.view, View::Dashboard);
        assert_eq!(app.theme.id, chosen.id);
        let message = app
            .palette_message
            .as_ref()
            .expect("persistence error must be reported");
        assert_eq!(message.kind, PaletteMessageKind::Error);
        assert!(message.text.contains(chosen.label), "{}", message.text);
        assert!(
            message.text.contains("for this session"),
            "{}",
            message.text
        );
        assert!(message.text.contains(expected_cause), "{}", message.text);
    }
}

#[test]
fn reentering_theme_settings_preserves_return_view_and_preview_origin() {
    let mut app = app_with_refresh(refresh(30));
    let original = theme::ALL[0];
    app.theme = original;

    app.open_theme_settings();
    app.select_theme_index(2);
    assert_eq!(app.theme.id, theme::ALL[2].id);

    app.leader_pending = true;
    app.pending_g = true;
    app.open_theme_settings();

    assert_eq!(app.view, View::ThemeSettings);
    assert_eq!(app.theme_settings_return, View::Dashboard);
    assert_eq!(app.theme.id, theme::ALL[2].id);
    assert!(!app.leader_pending);
    assert!(!app.pending_g);

    app.close_theme_settings();
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(app.theme.id, original.id);
}

#[test]
fn opening_theme_settings_from_unrelated_views_returns_to_dashboard() {
    let mut app = app_with_refresh(refresh(30));
    app.open_history();
    app.leader_pending = true;
    app.pending_g = true;

    app.open_theme_settings();
    assert_eq!(app.view, View::ThemeSettings);
    assert_eq!(app.theme_settings_return, View::Dashboard);
    assert!(!app.leader_pending);
    assert!(!app.pending_g);

    app.close_theme_settings();
    assert_eq!(app.view, View::Dashboard);

    app.open_command_palette();
    app.open_theme_settings();
    assert_eq!(app.theme_settings_return, View::Dashboard);
    app.confirm_theme_settings();
    assert_eq!(app.view, View::Dashboard);
}

#[test]
fn modal_openers_clear_pending_chords_and_unwind_uncommitted_previews() {
    let mut app = app_with_refresh(refresh(30));
    let original = theme::ALL[0];
    app.theme = original;

    // Previewing a theme, then switching directly to ConfigEditor must unwind
    // the preview before recording ConfigEditor's theme origin.
    app.open_theme_settings();
    app.select_theme_index(3);
    assert_eq!(app.theme.id, theme::ALL[3].id);
    app.leader_pending = true;
    app.pending_g = true;

    app.open_config_editor();
    assert_eq!(app.view, View::ConfigEditor);
    assert_eq!(app.theme.id, original.id);
    assert!(!app.leader_pending);
    assert!(!app.pending_g);

    // Picking a draft theme in ConfigEditor and re-entering open_config_editor
    // must keep the original live theme origin so Esc still restores it.
    app.open_theme_settings();
    app.select_theme_index(2);
    app.confirm_theme_settings();
    assert_eq!(app.view, View::ConfigEditor);
    assert_eq!(app.theme.id, theme::ALL[2].id);

    app.open_config_editor();
    app.close_config_editor();
    assert_eq!(app.view, View::Dashboard);
    assert_eq!(app.theme.id, original.id);

    // Switching from an open preview directly to CommandPalette or History
    // unwinds the preview and clears pending chords.
    app.open_theme_settings();
    app.select_theme_index(4);
    app.leader_pending = true;
    app.pending_g = true;
    app.open_command_palette();
    assert_eq!(app.view, View::CommandPalette);
    assert_eq!(app.theme.id, original.id);
    assert!(!app.leader_pending);
    assert!(!app.pending_g);

    app.open_theme_settings();
    app.select_theme_index(5);
    app.leader_pending = true;
    app.pending_g = true;
    app.open_history();
    assert_eq!(app.view, View::History);
    assert_eq!(app.theme.id, original.id);
    assert!(!app.leader_pending);
    assert!(!app.pending_g);
}
