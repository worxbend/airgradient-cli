//! Argument parsing and top-level command dispatch.
//!
//! This module owns the CLI grammar ([`Cli`], [`Command`], [`ConfigCommand`],
//! [`FetchArgs`]), the [`CliError`] surface, and dispatching a resolved action
//! to its handler. Flag conflict resolution lives in [`resolve`], process
//! environment reads in [`env`], local subcommands in [`commands`], and
//! one-shot network fetches plus Waybar fallback in [`fetch`].

mod commands;
mod env;
mod fetch;
mod resolve;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use thiserror::Error;

use crate::{config, device, device_url::DeviceUrlError, tui};

#[derive(Debug, Parser)]
#[command(version, about = "Fetch and render AirGradient sensor readings")]
pub struct Cli {
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,

    #[arg(long, value_name = "SECONDS")]
    pub refresh: Option<u64>,

    #[arg(long, value_name = "ID")]
    pub theme: Option<String>,

    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    #[arg(long)]
    pub json: bool,

    #[arg(long)]
    pub waybar: bool,

    /// Fill Waybar `text` from placeholders such as `{aqi}` and `{temp}`.
    #[arg(long, value_name = "TEMPLATE")]
    pub waybar_format: Option<String>,

    #[arg(long)]
    pub no_color: bool,

    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,

    #[arg(short = 't', long)]
    pub tui: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Fetch(FetchArgs),
    /// List built-in TUI theme ids and labels.
    Themes,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConfigCommand {
    Path,
    Show,
    SetUrl { url: String },
    SetRefresh { seconds: u64 },
    SetTheme { id: String },
}

#[derive(Debug, Args, PartialEq, Eq)]
pub struct FetchArgs {
    #[arg(long)]
    pub json: bool,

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

    #[error(
        "No AirGradient device URL is configured. Run `airgradient-cli config set-url <URL>` or pass `--url <URL>`."
    )]
    MissingServerUrl,

    #[error(transparent)]
    Tui(#[from] tui::runtime::RuntimeError),

    #[error("`--refresh` is only supported with `--tui`.")]
    RefreshRequiresTui,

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

    #[error(transparent)]
    WaybarFormat(#[from] crate::output::waybar::WaybarFormatError),

    #[error("invalid fetch timeout override `{value}`")]
    InvalidFetchTimeoutOverride {
        value: String,
        #[source]
        source: std::num::ParseIntError,
    },
}

pub async fn run(cli: Cli) -> Result<(), CliError> {
    match resolve::resolve_action(cli)? {
        resolve::CliAction::Tui(action) => run_tui(action).await,
        resolve::CliAction::Config {
            command,
            config_path,
        } => commands::run_config_command(command, config_path.as_deref()),
        resolve::CliAction::Themes => commands::run_themes(),
        resolve::CliAction::Fetch(action) => fetch::run_fetch(action).await,
    }
}

async fn run_tui(action: resolve::TuiAction) -> Result<(), CliError> {
    let fetch_settings = env::fetch_settings()?;
    let options = tui::runtime::RuntimeOptions {
        config_path: config::resolve_config_path(action.config_path.as_deref())?,
        history_path: env::history_path(),
        record_path: env::recording_path(),
        url_override: action.url_override,
        refresh_override_secs: action.refresh_override_secs,
        theme_override: action.theme_override,
        fetch_settings,
    };

    tui::runtime::run(options).await.map_err(CliError::from)
}
