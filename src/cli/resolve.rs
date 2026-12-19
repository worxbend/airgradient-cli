//! Flag validation and typed action resolution for [`super::Cli`].
//!
//! Turns clap's flat flag struct into a [`CliAction`] in a single consuming
//! pass so downstream handlers never re-check mutually exclusive flags, clone
//! owned CLI strings, or parse `--waybar-format` more than once. Mode,
//! subcommand, and format conflicts are rejected before parsing any template.
//! This module performs no I/O and reads no environment variables.

use std::path::PathBuf;

use crate::output::waybar::WaybarTemplate;

use super::{Cli, CliError, Command, ConfigCommand, FetchArgs};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CliAction {
    Tui(TuiAction),
    Config {
        command: ConfigCommand,
        config_path: Option<PathBuf>,
    },
    Themes,
    Fetch(FetchAction),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct TuiAction {
    pub config_path: Option<PathBuf>,
    pub url_override: Option<String>,
    pub refresh_override_secs: Option<u64>,
    pub theme_override: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FetchAction {
    pub url_override: Option<String>,
    pub config_path: Option<PathBuf>,
    pub format: OneShotFormat,
    pub verbose: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum OneShotFormat {
    Text { no_color: bool },
    Json,
    Waybar { template: Option<WaybarTemplate> },
}

struct TopFormatFlags {
    json: bool,
    waybar: bool,
    waybar_format: Option<String>,
    no_color: bool,
}

enum NonFetchCommand {
    Config,
    Themes,
}

/// Validates mutually exclusive flag combinations and turns `cli` into the one
/// action to execute.
///
/// The `--tui` checks run first because the dashboard takes over the terminal
/// and never returns to run a subcommand or print JSON — rejecting incompatible
/// combinations here prevents silently ignoring them.
pub(super) fn resolve_action(cli: Cli) -> Result<CliAction, CliError> {
    if cli.tui {
        return resolve_tui(cli);
    }

    let Cli {
        url,
        refresh,
        theme,
        config,
        json,
        waybar,
        waybar_format,
        no_color,
        verbose,
        tui: _,
        command,
    } = cli;

    // `--refresh` and `--theme` only apply to the live dashboard.
    if refresh.is_some() {
        return Err(CliError::RefreshRequiresTui);
    }
    if theme.is_some() {
        return Err(CliError::ThemeRequiresTui);
    }

    let top_flags = TopFormatFlags {
        json,
        waybar,
        waybar_format,
        no_color,
    };

    match command {
        Some(Command::Config { command }) => {
            reject_non_fetch_flags(&top_flags, NonFetchCommand::Config)?;
            Ok(CliAction::Config {
                command,
                config_path: config,
            })
        }
        Some(Command::Themes) => {
            reject_non_fetch_flags(&top_flags, NonFetchCommand::Themes)?;
            Ok(CliAction::Themes)
        }
        Some(Command::Fetch(args)) => Ok(CliAction::Fetch(FetchAction {
            url_override: url,
            config_path: config,
            format: resolve_fetch_format(top_flags, Some(args))?,
            verbose,
        })),
        None => Ok(CliAction::Fetch(FetchAction {
            url_override: url,
            config_path: config,
            format: resolve_fetch_format(top_flags, None)?,
            verbose,
        })),
    }
}

fn resolve_tui(cli: Cli) -> Result<CliAction, CliError> {
    let Cli {
        url,
        refresh,
        theme,
        config,
        json,
        waybar,
        waybar_format,
        no_color: _,
        verbose: _,
        tui: _,
        command,
    } = cli;

    if command.is_some() {
        return Err(CliError::SubcommandUnsupportedWithTui);
    }
    if json {
        return Err(CliError::JsonUnsupportedForTui);
    }
    if waybar {
        return Err(CliError::WaybarUnsupportedForTui);
    }
    if waybar_format.is_some() {
        return Err(CliError::WaybarFormatRequiresWaybar);
    }

    Ok(CliAction::Tui(TuiAction {
        config_path: config,
        url_override: url,
        refresh_override_secs: refresh,
        theme_override: theme,
    }))
}

fn reject_non_fetch_flags(flags: &TopFormatFlags, target: NonFetchCommand) -> Result<(), CliError> {
    if flags.json && flags.waybar {
        return Err(CliError::WaybarConflictsWithJson);
    }
    if flags.json {
        return Err(match target {
            NonFetchCommand::Config => CliError::JsonUnsupportedForConfig,
            NonFetchCommand::Themes => CliError::JsonUnsupportedForThemes,
        });
    }
    if flags.waybar {
        return Err(match target {
            NonFetchCommand::Config => CliError::WaybarUnsupportedForConfig,
            NonFetchCommand::Themes => CliError::WaybarUnsupportedForThemes,
        });
    }
    if flags.waybar_format.is_some() {
        return Err(CliError::WaybarFormatRequiresWaybar);
    }
    Ok(())
}

fn resolve_fetch_format(
    top: TopFormatFlags,
    nested: Option<FetchArgs>,
) -> Result<OneShotFormat, CliError> {
    let (nested_json, nested_waybar, nested_format) = match nested {
        Some(args) => (args.json, args.waybar, args.waybar_format),
        None => (false, false, None),
    };
    let json = top.json || nested_json;
    let waybar = top.waybar || nested_waybar;

    match (json, waybar) {
        (true, true) => Err(CliError::WaybarConflictsWithJson),
        (false, true) => {
            let raw = merge_waybar_format(top.waybar_format, nested_format)?;
            let template = raw.as_deref().map(WaybarTemplate::parse).transpose()?;
            Ok(OneShotFormat::Waybar { template })
        }
        (true, false) => {
            reject_orphan_waybar_format(&top.waybar_format, &nested_format)?;
            Ok(OneShotFormat::Json)
        }
        (false, false) => {
            reject_orphan_waybar_format(&top.waybar_format, &nested_format)?;
            Ok(OneShotFormat::Text {
                no_color: top.no_color,
            })
        }
    }
}

fn merge_waybar_format(
    top: Option<String>,
    nested: Option<String>,
) -> Result<Option<String>, CliError> {
    match (top, nested) {
        (Some(top), Some(nested)) if top != nested => Err(CliError::WaybarFormatConflict),
        (Some(template), _) | (_, Some(template)) => Ok(Some(template)),
        (None, None) => Ok(None),
    }
}

fn reject_orphan_waybar_format(
    top: &Option<String>,
    nested: &Option<String>,
) -> Result<(), CliError> {
    if top.is_some() || nested.is_some() {
        return Err(CliError::WaybarFormatRequiresWaybar);
    }
    Ok(())
}
