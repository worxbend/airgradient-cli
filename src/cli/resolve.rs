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

enum FormatRejectionTarget {
    Tui,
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

    // `--refresh` and `--theme` only apply to the live dashboard.
    if cli.refresh.is_some() {
        return Err(CliError::RefreshRequiresTui);
    }
    if cli.theme.is_some() {
        return Err(CliError::ThemeRequiresTui);
    }

    let top_flags = TopFormatFlags {
        json: cli.json,
        waybar: cli.waybar,
        waybar_format: cli.waybar_format,
        no_color: cli.no_color,
    };

    match cli.command {
        Some(Command::Config { command }) => {
            resolve_config(command, cli.config, cli.url.is_some(), &top_flags)
        }
        Some(Command::Themes) => {
            resolve_themes(cli.url.is_some(), cli.config.is_some(), &top_flags)
        }
        Some(Command::Fetch(args)) => {
            resolve_fetch(cli.url, cli.config, cli.verbose, top_flags, Some(args))
        }
        None => resolve_fetch(cli.url, cli.config, cli.verbose, top_flags, None),
    }
}

fn resolve_tui(cli: Cli) -> Result<CliAction, CliError> {
    if cli.command.is_some() {
        return Err(CliError::SubcommandUnsupportedWithTui);
    }
    reject_one_shot_format_flags(
        cli.json,
        cli.waybar,
        cli.waybar_format.is_some(),
        FormatRejectionTarget::Tui,
    )?;

    Ok(CliAction::Tui(TuiAction {
        config_path: cli.config,
        url_override: cli.url,
        refresh_override_secs: cli.refresh,
        theme_override: cli.theme,
    }))
}

fn resolve_config(
    command: ConfigCommand,
    config_path: Option<PathBuf>,
    has_url: bool,
    flags: &TopFormatFlags,
) -> Result<CliAction, CliError> {
    reject_one_shot_format_flags(
        flags.json,
        flags.waybar,
        flags.waybar_format.is_some(),
        FormatRejectionTarget::Config,
    )?;
    if has_url {
        return Err(CliError::UrlUnsupportedForConfig);
    }

    Ok(CliAction::Config {
        command,
        config_path,
    })
}

fn resolve_themes(
    has_url: bool,
    has_config: bool,
    flags: &TopFormatFlags,
) -> Result<CliAction, CliError> {
    reject_one_shot_format_flags(
        flags.json,
        flags.waybar,
        flags.waybar_format.is_some(),
        FormatRejectionTarget::Themes,
    )?;
    if has_url {
        return Err(CliError::UrlUnsupportedForThemes);
    }
    if has_config {
        return Err(CliError::ConfigUnsupportedForThemes);
    }

    Ok(CliAction::Themes)
}

fn resolve_fetch(
    url_override: Option<String>,
    config_path: Option<PathBuf>,
    verbose: u8,
    top_flags: TopFormatFlags,
    nested: Option<FetchArgs>,
) -> Result<CliAction, CliError> {
    Ok(CliAction::Fetch(FetchAction {
        url_override,
        config_path,
        format: resolve_fetch_format(top_flags, nested)?,
        verbose,
    }))
}

fn reject_one_shot_format_flags(
    json: bool,
    waybar: bool,
    has_waybar_format: bool,
    target: FormatRejectionTarget,
) -> Result<(), CliError> {
    if json && waybar {
        return Err(CliError::WaybarConflictsWithJson);
    }
    if json {
        return Err(match target {
            FormatRejectionTarget::Tui => CliError::JsonUnsupportedForTui,
            FormatRejectionTarget::Config => CliError::JsonUnsupportedForConfig,
            FormatRejectionTarget::Themes => CliError::JsonUnsupportedForThemes,
        });
    }
    if waybar {
        return Err(match target {
            FormatRejectionTarget::Tui => CliError::WaybarUnsupportedForTui,
            FormatRejectionTarget::Config => CliError::WaybarUnsupportedForConfig,
            FormatRejectionTarget::Themes => CliError::WaybarUnsupportedForThemes,
        });
    }
    if has_waybar_format {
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
