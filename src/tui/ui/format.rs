//! Value formatting shared by every TUI surface.
//!
//! Rendering modules stay layout-only by delegating "how does this read as
//! text" questions here, so a phrasing change lands in one place instead of
//! being duplicated across the compact and showcase layouts.

use std::time::{Duration, SystemTime};

use ratatui::text::Span;

use crate::tui::app::{AcquisitionState, TuiApp};

/// The configured device URL without its trailing slash, or a prompt to set
/// one. Shared by the status bar and the showcase server-URL line.
pub(super) fn configured_url_text(app: &TuiApp) -> String {
    app.configured_url
        .as_ref()
        .map(|url| url.as_str().trim_end_matches('/').to_string())
        .unwrap_or_else(|| "no device URL configured".to_string())
}

/// One-line explanation of what the AQI reading currently represents.
pub(super) fn aqi_message(app: &TuiApp) -> &'static str {
    match app.acquisition_state() {
        AcquisitionState::Unconfigured => {
            "Set a device URL with config set-url or pass a URL override."
        }
        AcquisitionState::WaitingForFirstFetch => "Waiting for the first successful reading.",
        AcquisitionState::FetchingInitial => "Fetching the first air quality reading.",
        AcquisitionState::RetryingInitial => {
            "Retrying after a fetch failure; waiting for first successful reading."
        }
        AcquisitionState::FailedNoData => "Fetch failed; no successful reading yet.",
        AcquisitionState::Loaded => "Latest air quality reading.",
        AcquisitionState::Refreshing => "Refreshing; showing the latest successful reading.",
        AcquisitionState::RetryingStale => {
            "Retrying after a fetch failure; showing the latest successful reading."
        }
        AcquisitionState::FailedStale => "Fetch failed; showing the last successful reading.",
    }
}

/// One-line acquisition summary shown in the wide-terminal footer title.
pub(super) fn footer_status(app: &TuiApp) -> &'static str {
    match app.acquisition_state() {
        AcquisitionState::Unconfigured | AcquisitionState::WaitingForFirstFetch => {
            "Waiting for measurements."
        }
        AcquisitionState::FetchingInitial | AcquisitionState::Refreshing => {
            "Fetching measurements…"
        }
        AcquisitionState::RetryingInitial | AcquisitionState::FailedNoData => {
            "No successful measurements yet."
        }
        AcquisitionState::RetryingStale | AcquisitionState::FailedStale => {
            "Last successful measurements retained."
        }
        AcquisitionState::Loaded => "Latest measurements loaded.",
    }
}

pub(super) fn fetch_status(app: &TuiApp, now: SystemTime) -> Span<'static> {
    let theme = app.theme;
    match app.acquisition_state() {
        AcquisitionState::Unconfigured => Span::styled("missing config", theme.error_style()),
        AcquisitionState::WaitingForFirstFetch => {
            Span::styled("waiting for first fetch", theme.muted_style())
        }
        AcquisitionState::FetchingInitial => Span::styled("fetching", theme.muted_style()),
        AcquisitionState::Refreshing => Span::styled("refreshing", theme.muted_style()),
        AcquisitionState::RetryingInitial => Span::styled("retrying", theme.error_style()),
        AcquisitionState::RetryingStale => Span::styled(
            failure_status_with_last_age("retrying", app.last_success_at, now),
            theme.error_style(),
        ),
        AcquisitionState::FailedNoData => Span::styled("fetch failed", theme.error_style()),
        AcquisitionState::FailedStale => Span::styled(
            failure_status_with_last_age("fetch failed", app.last_success_at, now),
            theme.error_style(),
        ),
        AcquisitionState::Loaded => {
            let mut text = match app.last_success_at {
                Some(last_success_at) => {
                    format!("updated {}", format_system_time_delta(last_success_at, now))
                }
                None => "updated".to_string(),
            };
            if let Some(fetch_duration) = app.last_fetch_duration {
                text.push_str(&format!(" in {}", format_duration(fetch_duration)));
            }
            Span::styled(text, theme.muted_style())
        }
    }
}

/// How long ago `time` was, in human units. A `time` in the future (clock
/// skew, or a reading stamped between frames) reads as "just now" rather than
/// producing a negative duration.
pub(super) fn format_system_time_delta(time: SystemTime, now: SystemTime) -> String {
    match now.duration_since(time) {
        Ok(elapsed) => format!("{} ago", format_duration(elapsed)),
        Err(_) => "just now".to_string(),
    }
}

/// Coarse human duration: sub-second values keep milliseconds, everything
/// else drops to the two largest non-zero units so the status bar stays a
/// fixed, glanceable width.
///
/// Deliberately not `output::text::format_fetch_latency`, which keeps two
/// decimals because its output is scraped and compared between runs. This one
/// is read at a glance, so 1.20s and 1.80s both printing as "1s" is the point.
/// The two agree below a second, where both print whole milliseconds.
pub(super) fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds == 0 {
        return format!("{}ms", duration.as_millis());
    }

    if seconds < 60 {
        return format!("{seconds}s");
    }

    let minutes = seconds / 60;
    let remaining_seconds = seconds % 60;
    if minutes < 60 {
        return format_two_units(minutes, 'm', remaining_seconds, 's');
    }

    format_two_units(minutes / 60, 'h', minutes % 60, 'm')
}

fn failure_status_with_last_age(
    prefix: &'static str,
    last_success_at: Option<SystemTime>,
    now: SystemTime,
) -> String {
    match last_success_at {
        Some(time) => format!("{prefix} (last {})", format_system_time_delta(time, now)),
        None => prefix.to_string(),
    }
}

fn format_two_units(major: u64, major_unit: char, minor: u64, minor_unit: char) -> String {
    if minor == 0 {
        format!("{major}{major_unit}")
    } else {
        format!("{major}{major_unit} {minor}{minor_unit}")
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;
    use crate::{
        device_url::DeviceUrl, refresh_interval::RefreshInterval, sensors::SensorSnapshot,
    };

    fn test_app(configured: bool) -> TuiApp {
        let url = configured.then(|| DeviceUrl::parse("http://192.168.1.201").expect("url"));
        TuiApp::new(url, RefreshInterval::clamping(Duration::from_secs(30)))
    }

    fn fixed_now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    }

    #[test]
    fn aqi_message_covers_all_acquisition_and_stale_failure_states() {
        assert_eq!(
            aqi_message(&test_app(false)),
            "Set a device URL with config set-url or pass a URL override."
        );

        let mut app = test_app(true);
        assert_eq!(
            aqi_message(&app),
            "Waiting for the first successful reading."
        );

        app.is_fetching = true;
        assert_eq!(aqi_message(&app), "Fetching the first air quality reading.");

        app.current_error = Some("timeout".to_string());
        assert_eq!(
            aqi_message(&app),
            "Retrying after a fetch failure; waiting for first successful reading."
        );

        app.is_fetching = false;
        assert_eq!(
            aqi_message(&app),
            "Fetch failed; no successful reading yet."
        );

        app.current_snapshot = Some(SensorSnapshot::default());
        assert_eq!(
            aqi_message(&app),
            "Fetch failed; showing the last successful reading."
        );

        app.is_fetching = true;
        assert_eq!(
            aqi_message(&app),
            "Retrying after a fetch failure; showing the latest successful reading."
        );

        app.current_error = None;
        assert_eq!(
            aqi_message(&app),
            "Refreshing; showing the latest successful reading."
        );

        app.is_fetching = false;
        assert_eq!(aqi_message(&app), "Latest air quality reading.");
    }

    #[test]
    fn fetch_status_surfaces_last_success_age_on_failure_and_retry() {
        let now = fixed_now();
        let last_ok = now - Duration::from_secs(90);

        let unconfigured = test_app(false);
        assert_eq!(fetch_status(&unconfigured, now).content, "missing config");

        let mut app = test_app(true);
        assert_eq!(fetch_status(&app, now).content, "waiting for first fetch");

        app.is_fetching = true;
        assert_eq!(fetch_status(&app, now).content, "fetching");

        app.current_error = Some("timeout".to_string());
        assert_eq!(fetch_status(&app, now).content, "retrying");

        app.is_fetching = false;
        assert_eq!(fetch_status(&app, now).content, "fetch failed");

        app.current_snapshot = Some(SensorSnapshot::default());
        app.last_success_at = Some(last_ok);
        app.last_fetch_duration = Some(Duration::from_millis(125));
        assert_eq!(
            fetch_status(&app, now).content,
            "fetch failed (last 1m 30s ago)"
        );

        app.is_fetching = true;
        assert_eq!(
            fetch_status(&app, now).content,
            "retrying (last 1m 30s ago)"
        );

        app.current_error = None;
        assert_eq!(fetch_status(&app, now).content, "refreshing");

        app.is_fetching = false;
        assert_eq!(
            fetch_status(&app, now).content,
            "updated 1m 30s ago in 125ms"
        );

        // Loaded snapshot without a timestamp stays aligned with Loaded rather
        // than drifting back to "waiting for first fetch".
        app.last_success_at = None;
        app.last_fetch_duration = None;
        assert_eq!(fetch_status(&app, now).content, "updated");
        assert_eq!(aqi_message(&app), "Latest air quality reading.");
        assert_eq!(footer_status(&app), "Latest measurements loaded.");
    }

    #[test]
    fn format_duration_and_future_system_time_delta_cover_boundaries() {
        assert_eq!(format_duration(Duration::from_millis(0)), "0ms");
        assert_eq!(format_duration(Duration::from_millis(450)), "450ms");
        assert_eq!(format_duration(Duration::from_secs(1)), "1s");
        assert_eq!(format_duration(Duration::from_secs(59)), "59s");
        assert_eq!(format_duration(Duration::from_secs(60)), "1m");
        assert_eq!(format_duration(Duration::from_secs(125)), "2m 5s");
        assert_eq!(format_duration(Duration::from_secs(3600)), "1h");
        assert_eq!(format_duration(Duration::from_secs(3665)), "1h 1m");

        let now = fixed_now();
        assert_eq!(
            format_system_time_delta(now - Duration::from_secs(42), now),
            "42s ago"
        );
        assert_eq!(format_system_time_delta(now, now), "0ms ago");
        assert_eq!(
            format_system_time_delta(now + Duration::from_secs(10), now),
            "just now"
        );
    }
}
