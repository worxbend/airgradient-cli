//! One-shot fetch execution, history recording, and Waybar fallback rendering.
//!
//! Waybar is the odd exit: a failed fetch still prints one compact JSON object
//! and returns `Ok(())`, because Waybar clears the module when the process
//! exits non-zero. The cause goes to stderr. Only genuine device-poll failures
//! fall back to a stale cached reading; local configuration or flag errors
//! always render `offline`. Text and JSON keep errors as `Err` so the process
//! exits 1.

use std::{
    io::{self, IsTerminal},
    path::Path,
    time::{Duration, Instant, SystemTime},
};

use crate::{
    config,
    device_url::DeviceUrl,
    history,
    output::{
        OutputMetadata,
        waybar::{self, StaleContext, WaybarTemplate},
    },
    sensors,
};

use super::{
    CliError, env,
    resolve::{FetchAction, OneShotFormat},
};

struct FetchedReading {
    snapshot: sensors::SensorSnapshot,
    previous: Option<sensors::SensorSnapshot>,
    device_url: DeviceUrl,
    fetch_duration: Duration,
}

struct FetchFailure {
    error: CliError,
    device_url: Option<DeviceUrl>,
}

impl FetchFailure {
    fn without_url(error: CliError) -> Self {
        Self {
            error,
            device_url: None,
        }
    }

    fn with_url(error: CliError, device_url: DeviceUrl) -> Self {
        Self {
            error,
            device_url: Some(device_url),
        }
    }
}

pub(super) struct CachedReading<'a> {
    pub reading: &'a history::Reading,
    pub now: SystemTime,
}

pub(super) async fn run_fetch(action: FetchAction) -> Result<(), CliError> {
    match fetch_reading(&action).await {
        Ok(fetched) => render_fetched(&action.format, &fetched),
        Err(failure) => match &action.format {
            OneShotFormat::Waybar { template } => {
                waybar_failure(
                    &failure.error,
                    action.verbose,
                    failure.device_url.as_ref(),
                    template.as_ref(),
                );
                Ok(())
            }
            OneShotFormat::Text { .. } | OneShotFormat::Json => Err(failure.error),
        },
    }
}

async fn fetch_reading(action: &FetchAction) -> Result<FetchedReading, FetchFailure> {
    let fetch_settings = env::fetch_settings().map_err(FetchFailure::without_url)?;
    let device_url = resolve_device_url(
        action.url_override.as_deref(),
        action.config_path.as_deref(),
    )
    .map_err(FetchFailure::without_url)?;
    let client = match fetch_settings.build_client() {
        Ok(client) => client,
        Err(error) => return Err(FetchFailure::with_url(error.into(), device_url)),
    };

    let started = Instant::now();
    let payload = match client.fetch_current_measures(&device_url).await {
        Ok(payload) => payload,
        Err(error) => return Err(FetchFailure::with_url(error.into(), device_url)),
    };
    let fetch_duration = started.elapsed();
    let snapshot = sensors::parse_snapshot(&payload);
    let previous = record_for_format(&snapshot, &action.format);

    Ok(FetchedReading {
        snapshot,
        previous,
        device_url,
        fetch_duration,
    })
}

/// Resolves the device address to poll, short-circuiting `--url` without
/// touching `config.json` or parsing the URL twice.
///
/// Uses [`config::read_server_url`] so unrelated TUI/desktop fields drifting in
/// the shared config file do not break one-shot or Waybar fetches.
pub(super) fn resolve_device_url(
    url_override: Option<&str>,
    config_override: Option<&Path>,
) -> Result<DeviceUrl, CliError> {
    if let Some(url) = url_override {
        return Ok(DeviceUrl::parse(url)?);
    }

    let path = config::resolve_config_path(config_override)?;
    let raw_url = config::read_server_url(&path)?;
    DeviceUrl::parse_optional(raw_url.as_deref())?.ok_or(CliError::MissingServerUrl)
}

pub(super) fn should_disable_text_color(
    no_color_flag: bool,
    stdout_is_tty: bool,
    no_color_env: bool,
) -> bool {
    no_color_flag || !stdout_is_tty || no_color_env
}

fn render_fetched(format: &OneShotFormat, fetched: &FetchedReading) -> Result<(), CliError> {
    let metadata = OutputMetadata {
        device_url: Some(fetched.device_url.as_str()),
        last_update: None,
        fetch_duration: Some(fetched.fetch_duration),
    };
    let previous = fetched.previous.as_ref();

    match format {
        OneShotFormat::Json => {
            println!(
                "{}",
                crate::output::json::render_pretty(&fetched.snapshot, previous, metadata)?
            );
        }
        OneShotFormat::Text { no_color } => {
            let no_color = should_disable_text_color(
                *no_color,
                io::stdout().is_terminal(),
                env::no_color_env(),
            );
            print!(
                "{}",
                crate::output::text::render(&fetched.snapshot, previous, metadata, no_color)
            );
        }
        OneShotFormat::Waybar { template } => {
            println!(
                "{}",
                waybar::render_live_with_template(&fetched.snapshot, metadata, template.as_ref())
            );
        }
    }

    Ok(())
}

fn waybar_failure(
    error: &CliError,
    verbose: u8,
    device_url: Option<&DeviceUrl>,
    template: Option<&WaybarTemplate>,
) {
    super::print_error(error, verbose);
    let cached = shows_cached_reading(error).then(latest_reading).flatten();
    let json = render_waybar_failure(
        error,
        device_url,
        template,
        cached.as_ref().map(|reading| CachedReading {
            reading,
            now: SystemTime::now(),
        }),
    );
    println!("{json}");
}

pub(super) fn render_waybar_failure(
    error: &CliError,
    device_url: Option<&DeviceUrl>,
    template: Option<&WaybarTemplate>,
    cached: Option<CachedReading<'_>>,
) -> String {
    let error_text = error.to_string();
    let Some(cached) = cached.filter(|_| shows_cached_reading(error)) else {
        return waybar::render_offline(&error_text);
    };

    let age = waybar::format_reading_age(cached.reading.at(), cached.now);
    let metadata = OutputMetadata {
        device_url: device_url.map(DeviceUrl::as_str),
        last_update: None,
        fetch_duration: None,
    };
    waybar::render_stale_with_template(
        &cached.reading.snapshot,
        metadata,
        StaleContext {
            error: &error_text,
            age: &age,
        },
        template,
    )
}

/// Only device-poll failures fall back to the last recorded reading.
///
/// Local setup or configuration errors (missing URL, invalid `--url`, corrupt
/// config, invalid timeout override, HTTP client build failure) must render
/// `offline` rather than disguising a misconfiguration behind stale history.
pub(super) fn shows_cached_reading(error: &CliError) -> bool {
    matches!(error, CliError::Device(err) if err.is_poll_failure())
}

/// Records a one-shot reading alongside the dashboard's history so polled runs
/// feed the chart too, returning the prior reading only for formats that render
/// trends (`Text` and `Json`).
///
/// Waybar never renders trends, so it appends directly without parsing
/// `history.jsonl` on every poll. Best-effort and silent throughout: an
/// unwritable history must never fail a successful reading.
fn record_for_format(
    snapshot: &sensors::SensorSnapshot,
    format: &OneShotFormat,
) -> Option<sensors::SensorSnapshot> {
    let path = env::recording_path()?;
    record_at(&path, snapshot, format)
}

pub(super) fn record_at(
    path: &Path,
    snapshot: &sensors::SensorSnapshot,
    format: &OneShotFormat,
) -> Option<sensors::SensorSnapshot> {
    match format {
        OneShotFormat::Text { .. } | OneShotFormat::Json => {
            // Read before appending, or the "previous" reading would be this one.
            let previous = history::load_recent(path, 1)
                .ok()
                .and_then(|mut readings| readings.pop())
                .map(|reading| reading.snapshot);
            append_reading(path, snapshot);
            previous
        }
        OneShotFormat::Waybar { .. } => {
            append_reading(path, snapshot);
            None
        }
    }
}

fn append_reading(path: &Path, snapshot: &sensors::SensorSnapshot) {
    let _ = history::append(
        path,
        &history::Reading::new(SystemTime::now(), snapshot.clone()),
    );
}

fn latest_reading() -> Option<history::Reading> {
    let path = env::history_path()?;
    history::load_recent(&path, 1).ok()?.pop()
}
