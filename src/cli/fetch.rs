//! One-shot fetch execution, history recording, and Waybar fallback rendering.
//!
//! Waybar is the odd exit: a failed fetch still prints one compact JSON object
//! and returns `Ok(())`, because Waybar clears the module when the process
//! exits non-zero. The cause goes to stderr. Only genuine device-poll failures
//! fall back to a stale cached reading; local configuration or flag errors
//! always render `offline`. Text and JSON keep errors as `Err` so the process
//! exits 1.

use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use crate::{
    config,
    device_url::DeviceUrl,
    history,
    output::{
        OutputMetadata, json, text,
        waybar::{self, StaleContext, WaybarTemplate},
    },
    sensors,
    terminal_text::format_error_chain,
};

use super::{
    CliError, StreamColorPolicy,
    context::{CliContext, SnapshotFetcher},
    env::HistoryPaths,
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

struct CachedReading<'a> {
    reading: &'a history::Reading,
    now: SystemTime,
}

pub(super) async fn run_fetch<C, F>(
    action: FetchAction,
    ctx: &mut CliContext<'_, C, F>,
) -> Result<(), CliError>
where
    C: FnMut() -> SystemTime,
    F: SnapshotFetcher,
{
    match fetch_reading(&action, ctx).await {
        Ok(fetched) => render_fetched(&action.format, &fetched, ctx),
        Err(failure) => match &action.format {
            OneShotFormat::Waybar { template } => {
                waybar_failure(&failure, action.verbose, template.as_ref(), ctx);
                Ok(())
            }
            OneShotFormat::Text { .. } | OneShotFormat::Json => Err(failure.error),
        },
    }
}

async fn fetch_reading<C, F>(
    action: &FetchAction,
    ctx: &mut CliContext<'_, C, F>,
) -> Result<FetchedReading, FetchFailure>
where
    C: FnMut() -> SystemTime,
    F: SnapshotFetcher,
{
    let fetch_settings = ctx
        .env
        .take_fetch_settings()
        .map_err(FetchFailure::without_url)?;
    let device_url = resolve_device_url(
        action.url_override.as_deref(),
        action.config_path.as_deref(),
    )
    .map_err(FetchFailure::without_url)?;

    let fetched = match ctx.fetcher.fetch(fetch_settings, &device_url).await {
        Ok(fetched) => fetched,
        Err(error) => return Err(FetchFailure::with_url(error.into(), device_url)),
    };

    let now = ctx.now();
    let previous = previous_and_record(
        &ctx.env.history_paths,
        &fetched.snapshot,
        &action.format,
        now,
    );

    Ok(FetchedReading {
        snapshot: fetched.snapshot,
        previous,
        device_url,
        fetch_duration: fetched.duration,
    })
}

/// Resolves the device address to poll, short-circuiting `--url` without
/// touching `config.json` or parsing the URL twice.
///
/// Uses [`config::read_server_url`] so unrelated TUI/desktop fields drifting in
/// the shared config file do not break one-shot or Waybar fetches.
fn resolve_device_url(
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

/// Formats a fetched reading for the requested one-shot output mode, including
/// the trailing newline expected on stdout.
fn format_fetched(
    format: &OneShotFormat,
    fetched: &FetchedReading,
    text_color_enabled: bool,
) -> Result<String, CliError> {
    let metadata = OutputMetadata {
        device_url: Some(fetched.device_url.as_str()),
        last_update: None,
        fetch_duration: Some(fetched.fetch_duration),
    };
    let previous = fetched.previous.as_ref();

    match format {
        OneShotFormat::Json => {
            let mut rendered = json::render_pretty(&fetched.snapshot, previous, metadata)?;
            rendered.push('\n');
            Ok(rendered)
        }
        OneShotFormat::Text { no_color } => Ok(text::render(
            &fetched.snapshot,
            previous,
            metadata,
            *no_color || !text_color_enabled,
        )),
        OneShotFormat::Waybar { template } => {
            let mut rendered =
                waybar::render_live_with_template(&fetched.snapshot, metadata, template.as_ref());
            rendered.push('\n');
            Ok(rendered)
        }
    }
}

fn render_fetched<C, F>(
    format: &OneShotFormat,
    fetched: &FetchedReading,
    ctx: &mut CliContext<'_, C, F>,
) -> Result<(), CliError> {
    let no_color_flag = matches!(format, OneShotFormat::Text { no_color: true });
    let text_color_enabled = StreamColorPolicy {
        no_color_flag,
        stream_is_tty: ctx.io.stdout_is_tty(),
        no_color_env: ctx.env.no_color,
    }
    .is_enabled();
    let rendered = format_fetched(format, fetched, text_color_enabled)?;
    ctx.io.write_stdout(&rendered)
}

fn waybar_failure<C, F>(
    failure: &FetchFailure,
    verbose: u8,
    template: Option<&WaybarTemplate>,
    ctx: &mut CliContext<'_, C, F>,
) where
    C: FnMut() -> SystemTime,
{
    ctx.io.write_error(&failure.error, verbose);
    let cached = if shows_cached_reading(&failure.error) {
        ctx.env
            .history_paths
            .read
            .as_deref()
            .and_then(latest_reading_at)
    } else {
        None
    };
    let now = ctx.now();
    let json = render_waybar_failure(
        &failure.error,
        failure.device_url.as_ref(),
        template,
        cached
            .as_ref()
            .map(|reading| CachedReading { reading, now }),
    );
    if let Err(write_error) = ctx.io.write_stdout_line(&json) {
        ctx.io.write_error(&write_error, verbose);
    }
}

fn render_waybar_failure(
    error: &CliError,
    device_url: Option<&DeviceUrl>,
    template: Option<&WaybarTemplate>,
    cached: Option<CachedReading<'_>>,
) -> String {
    let error_text = format_error_chain(error);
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
fn shows_cached_reading(error: &CliError) -> bool {
    matches!(error, CliError::Device(err) if err.is_poll_failure())
}

/// Reads the prior snapshot for trend-capable formats (`Text` and `Json`) and
/// appends the new snapshot when recording is enabled.
///
/// The read happens *before* the append so the returned baseline is never the
/// snapshot we just fetched, and reads from `history_paths.read` independently
/// of `history_paths.record` so `AIRGRADIENT_CLI_NO_HISTORY` stays read-only
/// without discarding trends from existing history. Waybar never renders
/// trends, so it skips reading `history.jsonl` on every poll.
fn previous_and_record(
    history_paths: &HistoryPaths,
    snapshot: &sensors::SensorSnapshot,
    format: &OneShotFormat,
    now: SystemTime,
) -> Option<sensors::SensorSnapshot> {
    let previous = match format {
        OneShotFormat::Text { .. } | OneShotFormat::Json => history_paths
            .read
            .as_deref()
            .and_then(latest_reading_at)
            .map(|reading| reading.snapshot),
        OneShotFormat::Waybar { .. } => None,
    };

    // Skip all-empty snapshots (e.g. a rebooting/warming-up monitor returning
    // `{}` or only sentinel values) so they cannot poison trends or Waybar
    // stale fallback while live output still renders `--`/`null`.
    if let Some(path) = history_paths.record.as_deref()
        && snapshot.has_any_reading()
    {
        append_reading(path, snapshot, now);
    }

    previous
}

/// Loads the most recent non-empty recorded reading at `path`, logging I/O
/// failures as warnings so `-v`/`-vv` surfaces storage issues without failing
/// the fetch.
fn latest_reading_at(path: &Path) -> Option<history::Reading> {
    history::load_latest_non_empty(path)
        .inspect_err(|error| {
            tracing::warn!(
                path = %path.display(),
                error = %error,
                "failed to load reading history"
            );
        })
        .ok()?
}

/// Appends one reading to `path`, logging I/O failures as warnings so a broken
/// history path never turns a successful reading into a failed command.
fn append_reading(path: &Path, snapshot: &sensors::SensorSnapshot, now: SystemTime) {
    let reading = history::Reading::new(now, snapshot.clone());
    let _ = history::append(path, &reading).inspect_err(|error| {
        tracing::warn!(
            path = %path.display(),
            error = %error,
            "failed to persist reading history entry"
        );
    });
}
