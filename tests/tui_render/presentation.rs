//! Presentation invariants: metric icons, TTY-safe `mono` PUA glyph absence,
//! hero gauge ticks, animation gating, wordmark gradient styling, margins, and
//! zero-sized terminal resilience.

use std::time::Duration;

use airgradient_cli::tui::{app::TuiApp, theme, ui};
use ratatui::{Terminal, backend::TestBackend};

use crate::helpers::{app, device_url, fixed_now, populated_snapshot, refresh, render_at};

#[test]
fn each_reading_carries_its_own_icon() {
    let mut app = app(Some(device_url()));
    app.current_snapshot = Some(populated_snapshot());

    let rendered = render_at(&app, 120, 44);

    let thermometer = "\u{f050f}";
    let humidity = "\u{f058e}";
    assert!(rendered.output.contains(thermometer), "{}", rendered.output);
    assert!(rendered.output.contains(humidity), "{}", rendered.output);
}

#[test]
fn the_tty_safe_theme_swaps_nerd_glyphs_for_plain_ones() {
    let mut app = app(Some(device_url()));
    app.current_snapshot = Some(populated_snapshot());
    app.theme = theme::Theme::by_id("mono");

    let rendered = render_at(&app, 120, 44);

    assert!(
        !rendered
            .output
            .chars()
            .any(|character| ('\u{e000}'..='\u{f8ff}').contains(&character)
                || ('\u{f0000}'..='\u{fffff}').contains(&character)
                || ('\u{100000}'..='\u{10ffff}').contains(&character)),
        "the mono theme drew a Private Use Area glyph\n{}",
        rendered.output
    );
}

#[test]
fn the_hero_gauge_shows_its_bands_ticks_and_scale() {
    let mut app = app(Some(device_url()));
    app.current_snapshot = Some(populated_snapshot());

    let rendered = render_at(&app, 120, 44);

    assert!(rendered.output.contains('█'), "{}", rendered.output);
    assert!(rendered.output.contains('░'), "{}", rendered.output);
    assert!(rendered.output.contains('▲'), "{}", rendered.output);
    assert!(
        rendered.lines.iter().any(|line| line.contains("500")),
        "expected the AQI scale's upper bound\n{}",
        rendered.output
    );
}

#[test]
fn an_idle_dashboard_is_a_still_picture() {
    let mut app = app(Some(device_url()));
    app.current_snapshot = Some(populated_snapshot());

    assert!(!app.is_animating());

    app.begin_fetch();
    assert!(app.is_animating(), "a fetch in flight should animate");
}

#[test]
fn the_wordmark_is_a_gradient_rather_than_one_flat_colour() {
    let app = app(Some(device_url()));

    let backend = TestBackend::new(100, 40);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let mut hits = ui::HitMap::default();
    terminal
        .draw(|frame| ui::draw_with_hits_at(frame, &app, &mut hits, fixed_now()))
        .expect("dashboard should render");

    let buffer = terminal.backend().buffer();
    let mut colours = Vec::new();
    for column in 0..100 {
        let cell = &buffer[(column, 1)];
        if "AirGradient".contains(cell.symbol()) && cell.symbol() != " " {
            colours.push(cell.fg);
        }
    }

    assert!(
        colours.len() > 3 && colours.windows(2).any(|pair| pair[0] != pair[1]),
        "expected the wordmark to be coloured along a ramp, got {colours:?}"
    );
}

#[test]
fn dashboard_widgets_are_separated_by_a_margin_and_gutters() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 100, 30);

    for (index, line) in output.lines.iter().enumerate() {
        let cells: Vec<char> = line.chars().collect();
        assert_eq!(cells.first(), Some(&' '), "row {index} touches left edge");
        assert_eq!(cells.last(), Some(&' '), "row {index} touches right edge");
    }

    assert!(output.lines.iter().any(|line| line.contains("╮ ╭")));
    assert!(!output.output.contains("╮╭"));
}

#[test]
fn minimum_terminal_spends_every_column_on_readings() {
    let mut app = app(Some(device_url()));
    app.finish_fetch_success(
        populated_snapshot(),
        Duration::from_millis(125),
        fixed_now(),
    );

    let output = render_at(&app, 36, 20);

    assert!(
        !output.lines.iter().all(|line| line.starts_with(' ')),
        "the minimum-size dashboard should not be inset; full render:\n{}",
        output.output
    );
}

#[test]
fn rendering_into_a_zero_sized_terminal_does_not_panic() {
    for (width, height) in [(0, 0), (0, 24), (80, 0), (1, 1)] {
        let backend = TestBackend::new(width.max(1), height.max(1));
        let mut terminal = Terminal::new(backend).expect("test terminal should be created");
        terminal.backend_mut().resize(width, height);

        let mut app = TuiApp::new(None, refresh(30));
        app.splash_frame = Some(3);

        let mut hits = ui::HitMap::default();
        terminal
            .draw(|frame| ui::draw_with_hits_at(frame, &app, &mut hits, fixed_now()))
            .unwrap_or_else(|error| panic!("{width}x{height} splash should render: {error}"));

        app.splash_frame = None;
        terminal
            .draw(|frame| ui::draw_with_hits_at(frame, &app, &mut hits, fixed_now()))
            .unwrap_or_else(|error| panic!("{width}x{height} dashboard should render: {error}"));
    }
}

#[test]
fn leader_popup_renders_only_on_dashboard_and_never_over_command_palette() {
    let mut app = app(Some(device_url()));
    app.leader_pending = true;

    let dashboard = render_at(&app, 100, 30);
    assert!(
        dashboard.output.contains("<space> / COMMANDS"),
        "expected leader popup on Dashboard:\n{}",
        dashboard.output
    );

    app.open_command_palette();
    assert!(!app.leader_pending);
    // Even if `leader_pending` is mutated directly while CommandPalette is
    // active, the renderer must never draw the leader popup over it.
    app.leader_pending = true;

    let palette = render_at(&app, 100, 30);
    assert!(
        palette.output.contains("COMMAND / Type a command"),
        "expected command palette:\n{}",
        palette.output
    );
    assert!(
        !palette.output.contains("<space> / COMMANDS"),
        "leader popup must not render over CommandPalette:\n{}",
        palette.output
    );
}
