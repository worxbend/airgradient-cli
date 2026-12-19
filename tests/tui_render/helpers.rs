//! Shared `TestBackend` rendering helpers, fixture snapshots, and region
//! assertions for the `tui_render` integration test suite.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use airgradient_cli::{
    device_url::DeviceUrl,
    history::Reading,
    refresh_interval::RefreshInterval,
    sensors::SensorSnapshot,
    tui::{app::TuiApp, ui},
};
use ratatui::{Terminal, backend::TestBackend};

pub struct Rendered {
    pub output: String,
    pub lines: Vec<String>,
}

pub fn fixed_now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

pub fn refresh(seconds: u64) -> RefreshInterval {
    RefreshInterval::clamping(Duration::from_secs(seconds))
}

pub fn render(app: &TuiApp) -> Rendered {
    render_at(app, 100, 40)
}

pub fn render_at(app: &TuiApp, width: u16, height: u16) -> Rendered {
    let (lines, _) = render_with_hits(app, width, height);
    let mut output = String::new();
    for line in &lines {
        output.push_str(line);
        output.push('\n');
    }
    Rendered { output, lines }
}

/// Renders and returns both the visible text lines and the click zones the
/// renderer recorded for that same frame.
pub fn render_with_hits(app: &TuiApp, width: u16, height: u16) -> (Vec<String>, ui::HitMap) {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal should be created");
    let mut hits = ui::HitMap::default();

    terminal
        .draw(|frame| ui::draw_with_hits_at(frame, app, &mut hits, fixed_now()))
        .expect("dashboard should render");

    let buffer = terminal.backend().buffer();
    let mut lines = Vec::new();
    for row in 0..height {
        let mut line = String::new();
        for column in 0..width {
            line.push_str(buffer[(column, row)].symbol());
        }
        lines.push(line);
    }

    (lines, hits)
}

pub fn app(configured_url: Option<DeviceUrl>) -> TuiApp {
    TuiApp::new(configured_url, refresh(30))
}

pub fn device_url() -> DeviceUrl {
    DeviceUrl::parse("http://192.168.1.201/").expect("url should parse")
}

pub fn populated_snapshot() -> SensorSnapshot {
    SensorSnapshot {
        aqi: Some(42.0),
        co2: Some(612.0),
        pm25: Some(7.4),
        pm1: Some(4.1),
        pm10: Some(9.8),
        pm03_count: Some(1234.0),
        tvoc: Some(82.0),
        nox: Some(3.0),
        temperature_c: Some(22.6),
        humidity: Some(48.1),
    }
}

pub fn snapshot_with_aqi(aqi: f64) -> SensorSnapshot {
    SensorSnapshot {
        aqi: Some(aqi),
        ..populated_snapshot()
    }
}

/// A run of readings ending now, so the chart has a line to draw.
pub fn app_with_recorded_history(count: u64) -> TuiApp {
    let mut app = app(Some(device_url()));
    let now = fixed_now();
    let readings: Vec<Reading> = (0..count)
        .map(|index| {
            let step = index as f64;
            Reading::new(
                now - Duration::from_secs((count - 1 - index) * 30),
                SensorSnapshot {
                    aqi: Some(30.0 + step),
                    co2: Some(600.0 + step * 5.0),
                    pm25: Some(6.0 + step / 10.0),
                    ..SensorSnapshot::default()
                },
            )
        })
        .collect();
    app.restore_history(readings);
    app.current_snapshot = Some(populated_snapshot());
    app
}

pub fn assert_nonblank(rendered: &Rendered) {
    assert!(
        rendered
            .output
            .chars()
            .any(|character| !character.is_whitespace()),
        "rendered buffer should not be blank"
    );
}

pub fn assert_any_line_contains(rendered: &Rendered, expected: &str) {
    assert!(
        rendered.lines.iter().any(|line| line.contains(expected)),
        "expected a rendered line to contain {expected:?}\n{}",
        rendered.output
    );
}

fn region_text(rendered: &Rendered, x: usize, y: usize, width: usize, height: usize) -> String {
    let mut text = String::new();
    for line in rendered.lines.iter().skip(y).take(height) {
        let segment = line.chars().skip(x).take(width).collect::<String>();
        text.push_str(&segment);
        text.push('\n');
    }
    text
}

pub fn assert_region_contains(
    rendered: &Rendered,
    name: &str,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    expected: &str,
) {
    let text = region_text(rendered, x, y, width, height);
    assert!(
        text.contains(expected),
        "expected {name} region to contain {expected:?}\nregion:\n{text}\nfull render:\n{}",
        rendered.output
    );
}

pub fn assert_region_excludes(
    rendered: &Rendered,
    name: &str,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    unexpected: &str,
) {
    let text = region_text(rendered, x, y, width, height);
    assert!(
        !text.contains(unexpected),
        "expected {name} region to exclude {unexpected:?}\nregion:\n{text}\nfull render:\n{}",
        rendered.output
    );
}
