//! Unit tests for the full-screen settings views (`theme`, `config`, and
//! shared layout/control chrome).
//!
//! Kept in a sibling test module so `config.rs` stays under 300 lines while
//! every settings surface and responsive breakpoint stays directly testable.

use std::time::Duration;

use ratatui::{Terminal, backend::TestBackend, layout::Rect, style::Color};

use super::{render_config_editor, render_controls, render_theme_settings, settings_regions};
use crate::{
    refresh_interval::RefreshInterval,
    tui::{
        app::TuiApp,
        theme::{self, Theme},
        ui::hit::{HitMap, HitTarget},
    },
};

fn test_app() -> TuiApp {
    TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)))
}

fn buffer_text(buffer: &ratatui::buffer::Buffer, width: u16, height: u16) -> String {
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_config_screen(app: &TuiApp, width: u16, height: u16) -> (String, HitMap) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    let mut hits = HitMap::default();
    terminal
        .draw(|frame| render_config_editor(frame, frame.area(), app, &mut hits))
        .expect("render");
    (
        buffer_text(terminal.backend().buffer(), width, height),
        hits,
    )
}

fn render_theme_screen(app: &TuiApp, width: u16, height: u16) -> (String, HitMap) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    let mut hits = HitMap::default();
    terminal
        .draw(|frame| render_theme_settings(frame, frame.area(), app, &mut hits))
        .expect("render");
    (
        buffer_text(terminal.backend().buffer(), width, height),
        hits,
    )
}

#[test]
fn settings_regions_drops_heading_and_controls_at_height_breakpoints() {
    let [h8, c8, k8] = settings_regions(Rect::new(0, 0, 80, 8));
    assert_eq!((h8.height, c8.height, k8.height), (2, 4, 2));

    let [h7, c7, k7] = settings_regions(Rect::new(0, 0, 80, 7));
    assert_eq!((h7.height, c7.height, k7.height), (0, 5, 2));

    let [h5, c5, k5] = settings_regions(Rect::new(0, 0, 80, 5));
    assert_eq!((h5.height, c5.height, k5.height), (0, 3, 2));

    let [h4, c4, k4] = settings_regions(Rect::new(0, 0, 80, 4));
    assert_eq!((h4.height, c4.height, k4.height), (0, 4, 0));
}

#[test]
fn render_controls_switches_from_single_row_at_64_to_two_rows_below_64() {
    let theme = Theme::default_theme();
    let render_rows = |width: u16| -> (String, String) {
        let mut terminal = Terminal::new(TestBackend::new(width, 2)).expect("terminal");
        terminal
            .draw(|frame| render_controls(frame, frame.area(), theme, "preview", "apply"))
            .expect("render");
        let buf = terminal.backend().buffer();
        let row = |y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (row(0), row(1))
    };

    let (wide_top, wide_bottom) = render_rows(64);
    for expected in ["j/k preview", "Enter apply", "gg/G ends", "Esc cancel"] {
        assert!(wide_top.contains(expected), "{wide_top:?}");
    }
    assert!(wide_bottom.trim().is_empty(), "{wide_bottom:?}");

    let (narrow_top, narrow_bottom) = render_rows(63);
    assert!(narrow_top.contains("j/k preview"), "{narrow_top:?}");
    assert!(narrow_top.contains("Enter apply"), "{narrow_top:?}");
    assert!(!narrow_top.contains("Esc cancel"), "{narrow_top:?}");
    assert!(narrow_bottom.contains("gg/G ends"), "{narrow_bottom:?}");
    assert!(narrow_bottom.contains("Esc cancel"), "{narrow_bottom:?}");
}

#[test]
fn theme_settings_hides_preview_below_72_and_shows_specimen_at_72_or_wider() {
    let mut app = test_app();
    app.open_theme_settings();

    // At width >= 60: screen_inset takes 2 cols and outer block+padding takes 4 -> content = width - 6.
    let (narrow, narrow_hits) = render_theme_screen(&app, 77, 28);
    assert!(!narrow.contains("Preview:"), "{narrow}");
    assert!(narrow.contains(theme::ALL[0].label), "{narrow}");
    assert!(
        (0..28).any(|y| (0..77).any(|x| narrow_hits.hit(x, y) == Some(HitTarget::ThemeRow(0)))),
        "theme row 0 must remain clickable without preview pane"
    );

    let (wide, wide_hits) = render_theme_screen(&app, 78, 28);
    assert!(
        wide.contains(&format!("Preview: {}", app.theme.label)),
        "{wide}"
    );
    for expected in [
        "AirGradient",
        "AQI 42",
        "Latest air quality reading.",
        "STATUS",
        "INTERACTION",
        "Enter apply this theme",
        "Esc restores your previous",
    ] {
        assert!(wide.contains(expected), "missing {expected:?}:\n{wide}");
    }
    assert!(
        (0..28).any(|y| (0..78).any(|x| wide_hits.hit(x, y) == Some(HitTarget::ThemeRow(0)))),
        "theme row 0 must remain clickable beside preview pane"
    );
}

#[test]
fn theme_list_suppresses_swatches_below_inner_width_24_and_uses_ascii_in_mono() {
    // At width < 60: screen_inset is 0, outer block+padding is 4, inner list block+padding is 4 -> inner = width - 8.
    let mut app = test_app();
    app.open_theme_settings();

    let (cramped, _) = render_theme_screen(&app, 31, 16);
    assert!(!cramped.contains('█'), "{cramped}");
    assert!(cramped.contains(theme::ALL[0].label), "{cramped}");

    let (with_swatches, _) = render_theme_screen(&app, 32, 16);
    assert!(with_swatches.contains("████"), "{with_swatches}");

    app.theme = Theme::by_id("mono");
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("terminal");
    let mut hits = HitMap::default();
    terminal
        .draw(|frame| render_theme_settings(frame, frame.area(), &app, &mut hits))
        .expect("render");
    let buffer = terminal.backend().buffer();
    let mono_output = buffer_text(buffer, 80, 24);
    assert!(mono_output.contains("####"), "{mono_output}");
    assert!(!mono_output.contains('█'), "{mono_output}");
    for y in 0..24 {
        for x in 0..80 {
            let cell = &buffer[(x, y)];
            assert!(app.theme.is_background(cell.bg), "bg {:?}", cell.bg);
            assert!(!matches!(cell.bg, Color::Rgb(..)));
            // Preview pane (right of the 38-col theme list) renders only the
            // active mono theme and must emit no RGB foregrounds.
            if x >= 42 {
                assert!(
                    !matches!(cell.fg, Color::Rgb(..)),
                    "mono preview leaked RGB fg at ({x}, {y}): {:?}",
                    cell.fg
                );
            }
            assert!(
                cell.symbol()
                    .chars()
                    .all(|ch| !('\u{e000}'..='\u{f8ff}').contains(&ch)),
                "mono theme settings emitted PUA glyph {:?}",
                cell.symbol()
            );
        }
    }
}

#[test]
fn config_editor_shows_field_guide_and_draft_vs_editing_badges_at_width_90_plus() {
    let mut app = test_app();
    app.open_config_editor();

    // At width >= 60: content.width = area.width - 6.
    let (narrow, _) = render_config_screen(&app, 95, 24);
    assert!(!narrow.contains("Field guide"), "{narrow}");

    let (wide_draft, _) = render_config_screen(&app, 96, 24);
    assert!(wide_draft.contains("Field guide"), "{wide_draft}");
    assert!(wide_draft.contains("DRAFT"), "{wide_draft}");
    assert!(!wide_draft.contains("EDITING"), "{wide_draft}");
    assert!(
        wide_draft.contains("Device address on your"),
        "{wide_draft}"
    );
    assert!(
        wide_draft.contains("Changes stay local until"),
        "{wide_draft}"
    );
    assert!(wide_draft.contains("Save & Close."), "{wide_draft}");

    // Entering inline text edit flips badge to EDITING and updates footer controls.
    app.config_editor_confirm();
    let (wide_editing, _) = render_config_screen(&app, 96, 24);
    assert!(wide_editing.contains("EDITING"), "{wide_editing}");
    assert!(wide_editing.contains("Enter confirm"), "{wide_editing}");
    assert!(wide_editing.contains("Esc cancel edit"), "{wide_editing}");

    // Cancelling edit and moving to Save & Close updates the field guide copy.
    app.config_editor_cancel_edit();
    app.config_editor_nav_last();
    let (save_guide, _) = render_config_screen(&app, 96, 24);
    assert!(save_guide.contains("DRAFT"), "{save_guide}");
    assert!(
        save_guide.contains("Validate and save this"),
        "{save_guide}"
    );
}

#[test]
fn config_editor_sanitizes_untrusted_draft_url_editing_buffer_and_error() {
    let mut app = test_app();
    app.open_config_editor();
    app.config_draft.server_url = Some("http://bad\x1b]52;c;c3Bvb2Y=\x07host\r\n".to_string());
    app.config_editor_error = Some("\x1b[31mfailed\x1b[0m\tbad".to_string());

    let (output, _) = render_config_screen(&app, 100, 30);

    assert!(output.contains("http://badhost"), "{output}");
    assert!(output.contains("error: failed bad"), "{output}");
    assert!(!output.contains('\x1b'));
    assert!(!output.contains("c3Bvb2Y="));
}

#[test]
fn short_terminals_keep_error_and_clickable_active_row_visible() {
    let mut app = test_app();
    app.open_config_editor();
    app.config_editor_error = Some("config file changed on disk — press Save again".to_string());

    for (width, height) in [(36, 10), (80, 10), (36, 7), (80, 6)] {
        let (output, hits) = render_config_screen(&app, width, height);
        assert!(
            output.contains("error: config file changed"),
            "error hidden at {width}x{height}:\n{output}"
        );
        let clickable = (0..height)
            .any(|y| (0..width).any(|x| hits.hit(x, y) == Some(HitTarget::ConfigRow(0))));
        assert!(
            clickable,
            "active ConfigRow(0) lost hit target at {width}x{height}:\n{output}"
        );
    }
}

#[test]
fn credentialed_config_url_is_redacted_in_display_and_edit_buffer() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let path = temp_dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"server_url":"http://admin:topsecret@192.168.1.50","refresh_interval_secs":30}"#,
    )
    .expect("write config");

    let mut app = test_app();
    app.config_path = Some(path);
    app.open_config_editor();

    let (display_output, _) = render_config_screen(&app, 100, 24);
    assert!(
        display_output.contains("http://***@192.168.1.50"),
        "{display_output}"
    );
    assert!(!display_output.contains("topsecret"), "{display_output}");

    // Pressing Enter seeds the edit buffer from the draft; credentials must
    // stay redacted there too.
    app.config_editor_confirm();
    assert_eq!(
        app.config_editor_editing.as_deref(),
        Some("http://***@192.168.1.50")
    );
    let (edit_output, _) = render_config_screen(&app, 100, 24);
    assert!(
        edit_output.contains("http://***@192.168.1.50"),
        "{edit_output}"
    );
    assert!(!edit_output.contains("topsecret"), "{edit_output}");
}

#[test]
fn editing_wide_unicode_overflow_leaves_no_ghost_glyphs_or_dirty_continuations() {
    for theme in [Theme::default_theme(), Theme::by_id("mono")] {
        let mut app = test_app();
        app.theme = theme;
        app.open_config_editor();
        app.config_editor_editing = Some(format!("http://example.com/{}", "界".repeat(20)));

        // Width 60 gives an even value_area width (30), so 14 wide CJK chars
        // (28 cols) + 1-col cursor stop 1 cell short of the right edge.
        let mut terminal = Terminal::new(TestBackend::new(60, 24)).expect("terminal");
        let mut hits = HitMap::default();
        let mut frame_buffer = None;
        terminal
            .draw(|frame| {
                render_config_editor(frame, frame.area(), &app, &mut hits);
                frame_buffer = Some(frame.buffer_mut().clone());
            })
            .expect("render");
        // Inspect the rendered frame buffer directly: `TestBackend` diffs
        // skip wide-char continuation cells, whereas Ratatui requires the
        // frame buffer itself to keep continuation cells blank and themed.
        let buffer = frame_buffer.expect("captured frame buffer");
        let flushed = terminal.backend().buffer();
        let cursor_glyph = if theme.nerd_icons { "█" } else { "_" };

        let edit_y = (0..24)
            .find(|&y| {
                let row: String = (0..60).map(|x| buffer[(x, y)].symbol()).collect();
                row.contains("Server URL")
            })
            .expect("Server URL row must be rendered");
        let value_start = (0..60)
            .find(|&x| buffer[(x, edit_y)].symbol() == "界")
            .expect("wide CJK tail must be rendered");
        let cursor_x = (value_start..60)
            .find(|&x| buffer[(x, edit_y)].symbol() == cursor_glyph)
            .expect("edit cursor must be visible");

        let expected_bg = theme.selected_style().bg.expect("selected bg");
        // Every wide character's continuation cell must be blank, never a
        // leftover byte from the ASCII prefix.
        let mut x = value_start;
        while x < cursor_x {
            assert_eq!(buffer[(x, edit_y)].symbol(), "界", "theme {}", theme.id);
            assert_eq!(buffer[(x + 1, edit_y)].symbol(), " ", "theme {}", theme.id);
            assert_eq!(buffer[(x, edit_y)].bg, expected_bg, "theme {}", theme.id);
            assert_eq!(
                buffer[(x + 1, edit_y)].bg,
                expected_bg,
                "theme {}",
                theme.id
            );
            x += 2;
        }
        // The trailing cell past the cursor inside the field must be blank
        // with the selected background in both the frame and flushed buffers.
        for trailing in [
            &buffer[(cursor_x + 1, edit_y)],
            &flushed[(cursor_x + 1, edit_y)],
        ] {
            assert_eq!(
                trailing.symbol(),
                " ",
                "ghost glyph after cursor in theme {}",
                theme.id
            );
            assert_eq!(trailing.bg, expected_bg, "theme {}", theme.id);
            assert!(theme.is_background(trailing.bg));
        }
    }
}
