//! Render-buffer contracts, shared with the headless synthetic preview gallery.
#[allow(dead_code)]
#[path = "../examples/tui_preview.rs"]
mod preview;

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use airgradient_cli::{
    device_url::DeviceUrl,
    refresh_interval::RefreshInterval,
    tui::{
        app::{PaletteMessageKind, PaletteOutcome, TuiApp, View},
        theme, ui,
    },
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::Buffer,
    style::{Color, Modifier},
};

fn assert_backgrounds(buffer: &Buffer, candidate: theme::Theme, scene: &str) {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            assert!(
                candidate.is_background(cell.bg),
                "{} / {scene} / {}x{} / ({x},{y}) {:?}: unapproved background {:?}",
                candidate.id,
                buffer.area.width,
                buffer.area.height,
                cell.symbol(),
                cell.bg
            );
            if candidate.id == "mono" {
                assert_eq!(
                    cell.bg,
                    Color::Reset,
                    "mono / {scene} / {}x{} / ({x},{y}) {:?}: expected Color::Reset bg, got {:?}",
                    buffer.area.width,
                    buffer.area.height,
                    cell.symbol(),
                    cell.bg
                );
            }
        }
    }
}

struct AlertOverlayCase {
    label: &'static str,
    open_view: fn(&mut TuiApp),
    allow_swatch_rgb: bool,
}

fn alert_overlay_views() -> [AlertOverlayCase; 4] {
    [
        AlertOverlayCase {
            label: "alert over themes",
            open_view: TuiApp::open_theme_settings,
            allow_swatch_rgb: true,
        },
        AlertOverlayCase {
            label: "alert over config",
            open_view: TuiApp::open_config_editor,
            allow_swatch_rgb: false,
        },
        AlertOverlayCase {
            label: "alert over history",
            open_view: TuiApp::open_history,
            allow_swatch_rgb: false,
        },
        AlertOverlayCase {
            label: "alert over palette",
            open_view: TuiApp::open_command_palette,
            allow_swatch_rgb: false,
        },
    ]
}

fn extra_modal_and_error_states(candidate: theme::Theme) -> Vec<(&'static str, TuiApp)> {
    let url = DeviceUrl::parse("http://synthetic.invalid/").expect("fixture URL");
    let refresh = RefreshInterval::clamping(Duration::from_secs(30));

    let mut config_editing = preview::fixture(candidate, "wide");
    config_editing.open_config_editor();
    config_editing.config_editor_confirm();

    let mut config_error = preview::fixture(candidate, "wide");
    config_error.open_config_editor();
    config_error.config_editor_error =
        Some("Refresh interval must be between 5 and 3600 seconds".into());

    let mut retrying_with_snapshot = preview::fixture(candidate, "error");
    retrying_with_snapshot.is_fetching = true;
    retrying_with_snapshot.animation_frame = 2;

    let mut retrying_without_snapshot = TuiApp::new(Some(url.clone()), refresh);
    retrying_without_snapshot.theme = candidate;
    retrying_without_snapshot
        .finish_fetch_failure("Synthetic fixture: 503", Duration::from_secs(1));
    retrying_without_snapshot.is_fetching = true;
    retrying_without_snapshot.animation_frame = 2;

    let mut empty_history = TuiApp::new(Some(url), refresh);
    empty_history.theme = candidate;
    empty_history.open_history();

    vec![
        ("config editing", config_editing),
        ("config error", config_error),
        ("retrying after error", retrying_with_snapshot),
        ("retrying without snapshot", retrying_without_snapshot),
        ("empty history", empty_history),
    ]
}

#[test]
fn every_theme_view_and_overlay_uses_only_semantic_backgrounds() {
    for &candidate in theme::ALL {
        for scene in preview::SCENES {
            for (width, height) in [(36, 20), (60, 24), (100, 40), (144, 46)] {
                let app = preview::fixture(candidate, scene);
                let (buffer, _) = preview::render(&app, width, height).unwrap();
                assert_backgrounds(&buffer, candidate, scene);
            }
        }
        // Alerts must be opaque and theme-safe above every full-screen view too.
        for case in alert_overlay_views() {
            let mut app = preview::fixture(candidate, "alerts");
            (case.open_view)(&mut app);
            for (width, height) in [(36, 20), (100, 40)] {
                let (buffer, _) = preview::render(&app, width, height).unwrap();
                assert_backgrounds(&buffer, candidate, case.label);
            }
        }
        for (label, app) in extra_modal_and_error_states(candidate) {
            for (width, height) in [(36, 20), (60, 24), (100, 40), (144, 46)] {
                let (buffer, _) = preview::render(&app, width, height).unwrap();
                assert_backgrounds(&buffer, candidate, label);
            }
        }
    }
}

#[test]
fn zero_and_tiny_resize_frames_are_safe_in_every_theme_and_scene() {
    for &candidate in theme::ALL {
        for scene in preview::SCENES {
            let app = preview::fixture(candidate, scene);
            for (width, height) in [(0, 0), (0, 10), (10, 0), (1, 1), (8, 3), (24, 8)] {
                let (buffer, hits) = preview::render(&app, width, height).unwrap();
                assert_eq!(
                    buffer.content.len(),
                    usize::from(width) * usize::from(height)
                );
                assert_backgrounds(&buffer, candidate, scene);
                assert_eq!(hits.hit(width, height), None, "out-of-bounds hit");
            }
        }
    }
}

#[test]
fn selected_last_theme_is_visible_and_clickable_at_its_rendered_label() {
    for &origin in theme::ALL {
        for (width, height) in [(36, 20), (60, 12), (100, 10), (144, 46)] {
            let mut app = preview::fixture(origin, "themes");
            app.theme_cursor_last();
            let last = theme::ALL.len() - 1;
            let candidate = theme::ALL[last];
            let (buffer, hits) = preview::render(&app, width, height).unwrap();
            let mut found = false;
            for y in 0..height {
                for x in 0..width {
                    // Search visible glyphs first: a stale hit zone alone is not proof.
                    let suffix: String = (x..width)
                        .map(|column| buffer[(column, y)].symbol())
                        .collect();
                    if suffix.starts_with(candidate.label)
                        && hits.hit(x, y) == Some(ui::HitTarget::ThemeRow(last))
                    {
                        assert_eq!(buffer[(x, y)].bg, candidate.selected_style().bg.unwrap());
                        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
                        found = true;
                    }
                }
            }
            assert!(found, "last theme absent at {width}x{height}");
            assert_eq!(app.theme_cursor(), last);
            assert!(app.config_path.is_none());
        }
    }
}

#[test]
fn long_unicode_palette_keeps_tail_and_cursor_visible() {
    for &candidate in theme::ALL {
        for (width, height) in [(36, 20), (60, 24), (144, 46)] {
            let mut app = preview::fixture(candidate, "palette");
            app.palette_input = format!("url {}TAIL", "界e\u{301}🧪".repeat(64));
            let (buffer, _) = preview::render(&app, width, height).unwrap();
            let cursor = if candidate.nerd_icons { "▎" } else { "_" };
            let expected = format!("TAIL{cursor}");
            assert!(
                preview::text(&buffer).contains(&expected),
                "{} lost Unicode tail/cursor at {width}x{height}:\n{}",
                candidate.id,
                preview::text(&buffer)
            );
        }
    }
}

#[test]
fn submitted_commands_show_success_and_error_feedback_without_config_io() {
    for &candidate in theme::ALL {
        for (command, kind, color) in [
            ("refresh 60", PaletteMessageKind::Success, candidate.success),
            ("save", PaletteMessageKind::Error, candidate.danger),
        ] {
            let mut app = preview::fixture(candidate, "palette");
            assert!(app.config_path.is_none() && app.history_path.is_none());
            app.palette_input = command.into();
            assert_eq!(app.palette_submit(), PaletteOutcome::Continue);
            assert_eq!(app.view, View::Dashboard);
            let message = app.palette_message.as_ref().unwrap();
            assert_eq!(message.kind, kind);
            for (width, height) in [(60, 24), (100, 40), (144, 46)] {
                let (buffer, _) = preview::render(&app, width, height).unwrap();
                assert!(
                    preview::text(&buffer).contains(&message.text),
                    "feedback missing:\n{}",
                    preview::text(&buffer)
                );
                assert!(
                    buffer
                        .content
                        .iter()
                        .any(|cell| cell.fg == color
                            && cell.symbol().chars().any(char::is_alphabetic))
                );
            }
            assert!(app.config_path.is_none() && app.history_path.is_none());
        }
    }
}

fn render_at(app: &TuiApp, width: u16, height: u16, now: SystemTime) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut hits = ui::HitMap::default();
    terminal
        .draw(|frame| ui::draw_with_hits_at(frame, app, &mut hits, now))
        .unwrap();
    terminal.backend().buffer().clone()
}

#[test]
fn synthetic_preview_buffers_do_not_drift_with_wall_clock() {
    let candidate = theme::Theme::default_theme();
    let t0 = preview::acquisition_time();
    let t1 = t0 + Duration::from_secs(65);

    for &scene in preview::SCENES {
        let app = preview::fixture(candidate, scene);
        let via_preview = preview::render(&app, 144, 46).unwrap().0;
        let at_t0 = render_at(&app, 144, 46, t0);
        let at_t1 = render_at(&app, 144, 46, t1);
        assert_eq!(via_preview, at_t0, "{scene} must use acquisition_time()");

        match scene {
            "themes" | "config" | "splash" => {
                assert_eq!(at_t1, at_t0, "static scene {scene} drifted with clock");
            }
            "history" => {
                assert_ne!(at_t1, at_t0, "history should advance with clock");
                assert!(preview::text(&at_t0).contains("23m 30s ago"));
                assert!(preview::text(&at_t1).contains("24m 35s ago"));
            }
            "wide" | "compact" | "palette" | "help" | "alerts" | "recovery" | "error"
            | "feedback" => {
                assert_ne!(at_t1, at_t0, "scene {scene} should advance with clock");
                assert!(
                    preview::text(&at_t1).contains("1m 5s ago"),
                    "{scene} missed 1m 5s ago:\n{}",
                    preview::text(&at_t1)
                );
            }
            other => panic!("unclassified preview scene {other:?}"),
        }
    }
}

#[test]
fn html_export_preserves_cell_styles_and_escapes_fixture_text() {
    use ratatui::{layout::Rect, style::Color};
    let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
    buffer[(0, 0)]
        .set_symbol("<")
        .set_fg(Color::Rgb(1, 2, 3))
        .set_bg(Color::Rgb(4, 5, 6));
    buffer[(0, 0)].modifier = Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED;
    buffer[(1, 0)].set_symbol("&");
    let html = preview::buffer_html(&buffer);
    for expected in [
        "&lt;",
        "&amp;",
        "#010203",
        "#040506",
        "font-weight:bold",
        "font-style:italic",
        "text-decoration:underline",
        "data-bg=\"Reset\"",
        "var(--terminal-bg)",
    ] {
        assert!(html.contains(expected), "HTML lost {expected}");
    }
}

fn is_pua(ch: char) -> bool {
    matches!(ch, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{fffff}' | '\u{100000}'..='\u{10ffff}')
}

fn is_block_element(ch: char) -> bool {
    ('\u{2580}'..='\u{259f}').contains(&ch)
}

fn is_braille(ch: char) -> bool {
    ('\u{2800}'..='\u{28ff}').contains(&ch)
}

fn assert_mono_tty_safe(buffer: &Buffer, label: &str, allow_swatch_rgb: bool) {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            let symbol = cell.symbol();
            assert_eq!(
                cell.bg,
                Color::Reset,
                "mono / {label} / {}x{} / ({x},{y}) {symbol:?}: expected Color::Reset bg, got {:?}",
                buffer.area.width,
                buffer.area.height,
                cell.bg
            );
            let is_allowed_swatch = allow_swatch_rgb && symbol == "#";
            if !is_allowed_swatch {
                assert!(
                    !matches!(cell.fg, Color::Rgb(..)),
                    "mono / {label} / {}x{} / ({x},{y}) {symbol:?}: leaked 24-bit RGB fg {:?}",
                    buffer.area.width,
                    buffer.area.height,
                    cell.fg
                );
            }
            assert!(
                !symbol.chars().any(is_pua),
                "mono / {label} / {}x{} / ({x},{y}) emitted PUA glyph {symbol:?}",
                buffer.area.width,
                buffer.area.height
            );
            assert!(
                !symbol.chars().any(is_block_element),
                "mono / {label} / {}x{} / ({x},{y}) emitted Block Element {symbol:?}",
                buffer.area.width,
                buffer.area.height
            );
            assert!(
                !symbol.chars().any(is_braille),
                "mono / {label} / {}x{} / ({x},{y}) emitted Braille glyph {symbol:?}",
                buffer.area.width,
                buffer.area.height
            );
        }
    }
}

#[test]
fn mono_theme_emits_zero_pua_block_braille_or_rgb_across_all_scenes_and_states() {
    let mono = theme::Theme::by_id("mono");
    assert_eq!(preview::SCENES.len(), 12);

    for scene in preview::SCENES {
        let app = preview::fixture(mono, scene);
        let allow_swatch_rgb = *scene == "themes";
        for (width, height) in [(36, 20), (60, 24), (100, 40), (144, 46)] {
            let (buffer, _) = preview::render(&app, width, height).unwrap();
            assert_mono_tty_safe(&buffer, scene, allow_swatch_rgb);
        }
    }

    for case in alert_overlay_views() {
        let mut app = preview::fixture(mono, "alerts");
        (case.open_view)(&mut app);
        for (width, height) in [(36, 20), (100, 40)] {
            let (buffer, _) = preview::render(&app, width, height).unwrap();
            assert_mono_tty_safe(&buffer, case.label, case.allow_swatch_rgb);
        }
    }

    for (label, app) in extra_modal_and_error_states(mono) {
        for (width, height) in [(36, 20), (60, 24), (100, 40), (144, 46)] {
            let (buffer, _) = preview::render(&app, width, height).unwrap();
            assert_mono_tty_safe(&buffer, label, false);
        }
    }
}

#[test]
fn extra_modal_and_error_states_render_expected_indicators() {
    let candidate = theme::Theme::default_theme();
    let expected = [
        ("config editing", "█"),
        ("config error", "error:"),
        ("retrying after error", "Retrying After Error"),
        ("retrying without snapshot", "Retrying After Error"),
        ("empty history", "No readings recorded for this metric yet."),
    ];

    for ((label, app), (expected_label, needle)) in extra_modal_and_error_states(candidate)
        .into_iter()
        .zip(expected)
    {
        assert_eq!(label, expected_label);
        let (buffer, _) = preview::render(&app, 100, 40).unwrap();
        let rendered = preview::text(&buffer);
        assert!(
            rendered.contains(needle),
            "{label} missing expected text {needle:?}:\n{rendered}"
        );
    }
}

#[test]
fn active_fetch_spinner_advances_in_compact_and_wide_layouts() {
    for candidate in [theme::Theme::by_id("mono"), theme::Theme::default_theme()] {
        for (width, height) in [(60, 24), (144, 46)] {
            let frames: Vec<Buffer> = (0..4)
                .map(|frame_no| {
                    let mut fetching = preview::fixture(candidate, "compact");
                    fetching.is_fetching = true;
                    fetching.animation_frame = frame_no;
                    let (buffer, _) = preview::render(&fetching, width, height).unwrap();
                    assert_backgrounds(&buffer, candidate, "active fetch spinner");
                    if candidate.id == "mono" {
                        assert_mono_tty_safe(&buffer, &format!("fetching frame {frame_no}"), false);
                    }
                    buffer
                })
                .collect();

            // Locate the spinner cell on the status bar (top 4 rows) as the cell
            // whose rendered glyph advances across consecutive animation frames.
            let changing_cells: Vec<(u16, u16)> = (0..4u16)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let first = frames[0][(x, y)].symbol();
                    frames[1..].iter().any(|buf| buf[(x, y)].symbol() != first)
                })
                .collect();
            assert_eq!(
                changing_cells.len(),
                1,
                "{} / {width}x{height} expected one advancing spinner cell, found {changing_cells:?}",
                candidate.id
            );

            let pos = changing_cells[0];
            let glyphs: Vec<&str> = frames.iter().map(|buf| buf[pos].symbol()).collect();
            if candidate.nerd_icons {
                assert!(
                    glyphs.iter().all(|g| g.chars().any(is_braille)),
                    "{} / {width}x{height} expected Braille spinner glyphs, got {glyphs:?}",
                    candidate.id
                );
                let unique: HashSet<&str> = glyphs.iter().copied().collect();
                assert_eq!(
                    unique.len(),
                    4,
                    "{} / {width}x{height} spinner did not advance across frames: {glyphs:?}",
                    candidate.id
                );
            } else {
                assert_eq!(
                    glyphs,
                    vec!["-", "\\", "|", "/"],
                    "mono / {width}x{height} ASCII spinner did not cycle cleanly"
                );
            }
        }
    }
}
