//! Shared render helpers and buffer-geometry queries for `tui_settings_history`.
//!
//! Renders `TuiApp` frames at a fixed clock instant and inspects Ratatui cell
//! buffers and hit maps by terminal column index rather than UTF-8 char counts.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use airgradient_cli::{
    history::Reading,
    refresh_interval::RefreshInterval,
    sensors::SensorSnapshot,
    tui::{app::TuiApp, ui},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

pub fn fixed_now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

pub fn app() -> TuiApp {
    TuiApp::new(None, RefreshInterval::clamping(Duration::from_secs(30)))
}

pub fn with_history() -> TuiApp {
    let mut app = app();
    let now = fixed_now();
    app.restore_history(
        (0..20)
            .map(|index| {
                Reading::new(
                    now - Duration::from_secs((20 - index) * 30),
                    SensorSnapshot {
                        aqi: Some(30.0 + index as f64),
                        ..SensorSnapshot::default()
                    },
                )
            })
            .collect::<Vec<_>>(),
    );
    app.current_snapshot = Some(SensorSnapshot {
        aqi: Some(42.0),
        ..SensorSnapshot::default()
    });
    app.open_history();
    app
}

pub fn trigger_alert(app: &mut TuiApp) {
    let now = fixed_now();
    for (co2, age_secs) in [(600.0, 30), (2200.0, 0)] {
        app.finish_fetch_success(
            SensorSnapshot {
                co2: Some(co2),
                ..SensorSnapshot::default()
            },
            Duration::from_millis(50),
            now - Duration::from_secs(age_secs),
        );
    }
    assert!(app.current_alert().is_some(), "alert should be active");
}

pub fn render(app: &TuiApp, width: u16, height: u16) -> (Buffer, ui::HitMap) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut hits = ui::HitMap::default();
    terminal
        .draw(|frame| ui::draw_with_hits_at(frame, app, &mut hits, fixed_now()))
        .unwrap();
    (terminal.backend().buffer().clone(), hits)
}

pub fn row_hit_bounds(
    width: u16,
    y: u16,
    hits: &ui::HitMap,
    target: ui::HitTarget,
) -> Option<(u16, u16)> {
    let matching: Vec<u16> = (0..width)
        .filter(|&x| hits.hit(x, y) == Some(target))
        .collect();
    let first = *matching.first()?;
    let last = *matching.last()?;
    assert_eq!(
        matching.len(),
        usize::from(last - first + 1),
        "hit zone for {target:?} on row {y} has interior gaps: {matching:?}"
    );
    if first > 0 {
        assert_eq!(hits.hit(first - 1, y), None, "left bound leaked on row {y}");
    }
    if last + 1 < width {
        assert_eq!(hits.hit(last + 1, y), None, "right bound leaked on row {y}");
    }
    Some((first, last))
}

/// Locates a rounded box (`╭…╮` / `╰…╯`) containing `title_needle` by scanning
/// terminal cell columns directly so wide or combining glyphs earlier on the
/// row cannot shift the returned column coordinates.
pub fn find_box_rect(buffer: &Buffer, title_needle: &str) -> (u16, u16, u16, u16) {
    let (top, title_col) = (0..buffer.area.height)
        .find_map(|y| find_needle_col(buffer, y, title_needle).map(|x| (y, x)))
        .unwrap_or_else(|| panic!("box title {title_needle:?} not rendered"));
    let left = (0..=title_col)
        .rev()
        .find(|&x| buffer[(x, top)].symbol() == "╭")
        .expect("box top-left corner");
    let right = (title_col..buffer.area.width)
        .find(|&x| buffer[(x, top)].symbol() == "╮")
        .expect("box top-right corner");
    let bottom = ((top + 1)..buffer.area.height)
        .find(|&y| buffer[(left, y)].symbol() == "╰" && buffer[(right, y)].symbol() == "╯")
        .expect("box bottom corners");
    (left, top, right, bottom)
}

fn find_needle_col(buffer: &Buffer, y: u16, needle: &str) -> Option<u16> {
    (0..buffer.area.width).find(|&x| {
        let suffix: String = (x..buffer.area.width)
            .map(|col| buffer[(col, y)].symbol())
            .collect();
        suffix.starts_with(needle)
    })
}

pub fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

pub fn target_cell(
    buffer: &Buffer,
    hits: &ui::HitMap,
    target: ui::HitTarget,
) -> Option<(u16, u16)> {
    (0..buffer.area.height).find_map(|y| {
        (0..buffer.area.width)
            .find(|&x| hits.hit(x, y) == Some(target))
            .map(|x| (x, y))
    })
}
