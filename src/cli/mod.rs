//! Argument parsing, diagnostic error reporting, and top-level command dispatch.
//!
//! This module owns the CLI grammar ([`Cli`], [`Command`], [`ConfigCommand`],
//! [`FetchArgs`]), the [`CliError`] surface, shared stderr error formatting
//! ([`print_error`]), and dispatching a resolved action to its handler. Flag
//! conflict resolution lives in `resolve`, process environment reads in `env`,
//! injectable stdio/clock/fetch seams in `context`, local subcommands in
//! `commands`, and one-shot network fetches plus Waybar fallback in `fetch`.

mod commands;
mod context;
mod env;
mod fetch;
mod resolve;

#[cfg(test)]
mod tests;

use std::{
    error::Error,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::SystemTime,
};

use clap::{Args, Parser, Subcommand};
use thiserror::Error;

use crate::{
    config, device, device_url::DeviceUrlError, terminal_text::sanitize_terminal_text, tui,
};

#[derive(Debug, Parser)]
#[command(version, about = "Fetch and render AirGradient sensor readings")]
pub struct Cli {
    /// Device URL for this run; does not save it.
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    /// TUI refresh interval in seconds for this run; does not save it.
    #[arg(long, value_name = "SECONDS")]
    pub refresh: Option<u64>,

    /// TUI theme id for this run; does not save it.
    #[arg(long, value_name = "ID")]
    pub theme: Option<String>,

    /// Path to the shared config file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Emit JSON instead of the one-shot table.
    #[arg(long)]
    pub json: bool,

    /// Emit one compact Waybar JSON object instead of the one-shot table.
    #[arg(long)]
    pub waybar: bool,

    /// Fill Waybar `text` from placeholders such as `{aqi}` and `{temp}`.
    #[arg(long, value_name = "TEMPLATE")]
    pub waybar_format: Option<String>,

    /// Disable ANSI color in one-shot output and verbose diagnostics.
    #[arg(long)]
    pub no_color: bool,

    /// Increase diagnostic verbosity (-v for error causes, -vv for debug/trace).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Open the live interactive TUI dashboard.
    #[arg(short = 't', long)]
    pub tui: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    /// Inspect or update the shared config file.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Fetch current readings once and print them.
    Fetch(FetchArgs),
    /// List built-in TUI theme ids and labels.
    Themes,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConfigCommand {
    /// Print the resolved config file path.
    Path,
    /// Print the effective config as JSON.
    Show,
    /// Save a device base URL.
    SetUrl {
        /// Device hostname or http(s) URL.
        url: String,
    },
    /// Save a TUI refresh interval (5-3600 seconds).
    SetRefresh {
        /// Refresh interval in seconds (5-3600).
        seconds: u64,
    },
    /// Save a TUI theme id.
    SetTheme {
        /// Built-in or custom theme id.
        id: String,
    },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FetchArgs {
    /// Emit JSON instead of the one-shot table.
    #[arg(long)]
    pub json: bool,

    /// Emit one compact Waybar JSON object instead of the one-shot table.
    #[arg(long)]
    pub waybar: bool,

    /// Fill Waybar `text` from placeholders such as `{aqi}` and `{temp}`.
    #[arg(long, value_name = "TEMPLATE")]
    pub waybar_format: Option<String>,
}

#[derive(Debug, Error)]
pub enum CliError {
    #[error(transparent)]
    Config(#[from] config::ConfigError),

    #[error(transparent)]
    Device(#[from] device::DeviceError),

    #[error(transparent)]
    DeviceUrl(#[from] DeviceUrlError),

    #[error("failed to serialize output")]
    Output(#[from] serde_json::Error),

    #[error("failed to write output to stdout")]
    Stdout(#[source] io::Error),

    #[error(
        "No AirGradient device URL is configured. Run `airgradient-cli config set-url <URL>` or pass `--url <URL>`."
    )]
    MissingServerUrl,

    #[error(transparent)]
    Tui(#[from] tui::runtime::RuntimeError),

    #[error("`--refresh` is only supported with `--tui`.")]
    RefreshRequiresTui,

    #[error("`--theme` is only supported with `--tui`.")]
    ThemeRequiresTui,

    #[error("`--tui` starts the dashboard and cannot be combined with a subcommand.")]
    SubcommandUnsupportedWithTui,

    #[error("`--json` only applies to one-shot fetch output; `--tui` does not support it.")]
    JsonUnsupportedForTui,

    #[error("`--json` only applies to one-shot fetch output; config commands do not support it.")]
    JsonUnsupportedForConfig,

    #[error("`--json` only applies to one-shot fetch output; `themes` does not support it.")]
    JsonUnsupportedForThemes,

    #[error("`--waybar` only applies to one-shot fetch output; `--tui` does not support it.")]
    WaybarUnsupportedForTui,

    #[error("`--waybar` only applies to one-shot fetch output; config commands do not support it.")]
    WaybarUnsupportedForConfig,

    #[error("`--waybar` only applies to one-shot fetch output; `themes` does not support it.")]
    WaybarUnsupportedForThemes,

    #[error("`--waybar` cannot be combined with `--json`.")]
    WaybarConflictsWithJson,

    #[error("`--waybar-format` only applies with `--waybar`.")]
    WaybarFormatRequiresWaybar,

    #[error("`--waybar-format` was given twice with different templates.")]
    WaybarFormatConflict,

    #[error(
        "`--url` only applies to fetch and `--tui`; config commands do not support it (use `config set-url <URL>` to save a URL)."
    )]
    UrlUnsupportedForConfig,

    #[error("`--url` only applies to fetch and `--tui`; `themes` does not support it.")]
    UrlUnsupportedForThemes,

    #[error("`--config` does not apply to `themes`; built-in themes do not read a config file.")]
    ConfigUnsupportedForThemes,

    #[error(transparent)]
    WaybarFormat(#[from] crate::output::waybar::WaybarFormatError),

    #[error(
        "invalid fetch timeout override `{value}` in AIRGRADIENT_CLI_FETCH_TIMEOUT_MS (expected a positive integer number of milliseconds)"
    )]
    InvalidFetchTimeoutOverride {
        value: String,
        #[source]
        source: std::num::ParseIntError,
    },

    #[error(
        "invalid fetch timeout override `{value}` in AIRGRADIENT_CLI_FETCH_TIMEOUT_MS: value is not valid UTF-8 (expected a positive integer number of milliseconds)"
    )]
    NonUtf8FetchTimeoutOverride { value: String },
}

/// Three-factor ANSI color policy shared by one-shot text output (stdout) and
/// verbose tracing diagnostics (stderr).
///
/// ANSI escapes are enabled only when `--no-color` was not passed, the target
/// stream is a terminal, and `NO_COLOR` is unset or empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamColorPolicy {
    pub no_color_flag: bool,
    pub stream_is_tty: bool,
    pub no_color_env: bool,
}

impl StreamColorPolicy {
    pub const fn is_enabled(self) -> bool {
        !self.no_color_flag && self.stream_is_tty && !self.no_color_env
    }
}

/// Returns `true` when the standard `NO_COLOR` environment variable is set to a
/// non-empty value.
pub fn no_color_env() -> bool {
    env::no_color_env()
}

/// Prints a formatted CLI error to stderr, honoring `-v` (`caused by:` chain)
/// and `-vv` (`debug:` details) while stripping terminal control sequences.
pub fn print_error(error: &dyn Error, verbose: u8) {
    let mut stderr = io::stderr().lock();
    let _ = write_error(&mut stderr, error, verbose);
}

/// Writes `content` to `writer`, treating `BrokenPipe` (e.g. a downstream
/// `head` closing the pipe early) as a clean exit instead of failing.
pub(super) fn write_stdout_to(writer: &mut impl Write, content: &str) -> Result<(), CliError> {
    match writer
        .write_all(content.as_bytes())
        .and_then(|()| writer.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(CliError::Stdout(error)),
    }
}

/// Writes `content` followed by a newline to `writer`, with the same
/// `BrokenPipe` handling as [`write_stdout_to`].
pub(super) fn write_stdout_line_to(writer: &mut impl Write, content: &str) -> Result<(), CliError> {
    match writer
        .write_all(content.as_bytes())
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(CliError::Stdout(error)),
    }
}

pub(super) fn write_error(
    writer: &mut impl Write,
    error: &dyn Error,
    verbose: u8,
) -> io::Result<()> {
    writeln!(
        writer,
        "error: {}",
        sanitize_terminal_text(&error.to_string())
    )?;

    if verbose > 0 && error.source().is_some() {
        writeln!(writer)?;
        writeln!(writer, "caused by:")?;
        let mut source = error.source();
        let mut index = 1;
        while let Some(source_error) = source {
            writeln!(
                writer,
                "  {index}: {}",
                sanitize_terminal_text(&source_error.to_string())
            )?;
            source = source_error.source();
            index += 1;
        }
    }

    if verbose > 1 {
        writeln!(writer)?;
        writeln!(
            writer,
            "debug: {}",
            sanitize_terminal_text(&format!("{error:?}"))
        )?;
    }

    Ok(())
}

pub async fn run(cli: Cli) -> Result<(), CliError> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let stdout_is_tty = stdout.is_terminal();

    match resolve::resolve_action(cli)? {
        resolve::CliAction::Tui(action) => run_tui(action).await,
        resolve::CliAction::Config {
            command,
            config_path,
        } => {
            let mut cli_io = context::CliIo::new(&mut stdout, &mut stderr, stdout_is_tty);
            commands::run_config_command(command, config_path.as_deref(), &mut cli_io)
        }
        resolve::CliAction::Themes => {
            let mut cli_io = context::CliIo::new(&mut stdout, &mut stderr, stdout_is_tty);
            commands::run_themes(&mut cli_io)
        }
        resolve::CliAction::Fetch(action) => {
            let cli_io = context::CliIo::new(&mut stdout, &mut stderr, stdout_is_tty);
            let mut ctx = context::CliContext::new(
                cli_io,
                context::CliEnv::from_process(),
                SystemTime::now,
                context::LiveSnapshotFetcher,
            );
            fetch::run_fetch(action, &mut ctx).await
        }
    }
}

async fn run_tui(action: resolve::TuiAction) -> Result<(), CliError> {
    let fetch_settings = env::fetch_settings()?;
    let history_paths = env::HistoryPaths::resolve();
    let options = tui::runtime::RuntimeOptions::new(config::resolve_config_path(
        action.config_path.as_deref(),
    )?)
    .with_history_paths(history_paths.read, history_paths.record)
    .with_url_override(action.url_override)
    .with_refresh_override_secs(action.refresh_override_secs)
    .with_theme_override(action.theme_override)
    .with_fetch_settings(fetch_settings);

    tui::runtime::run(options).await.map_err(CliError::from)
}
