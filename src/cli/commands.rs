//! Non-network CLI subcommands (`config` and `themes`).
//!
//! These commands operate only on local configuration or compiled theme tables
//! and deliberately never read network fetch settings or touch HTTP clients.

use std::{
    io::{self, Write},
    path::Path,
};

use crate::{
    config,
    terminal_text::{escape_json_control_chars, sanitize_terminal_text},
    tui,
};

use super::{CliError, ConfigCommand};

pub(super) fn run_themes() -> Result<(), CliError> {
    let mut table = comfy_table::Table::new();
    table.set_header(vec!["ID", "Label"]);
    for theme in tui::theme::ALL {
        table.add_row(vec![theme.id, theme.label]);
    }
    super::write_stdout_line(&table.to_string())
}

/// Every config subcommand except `path` ends by reporting whatever the file
/// needed repairing and then printing the resulting config, so the match
/// decides *which* config that is and both of those happen once, below it.
pub(super) fn run_config_command(
    command: ConfigCommand,
    config_override: Option<&Path>,
) -> Result<(), CliError> {
    let path = config::resolve_config_path(config_override)?;

    let (config, warnings) = match command {
        // Reports where the file lives without reading it, so nothing follows.
        ConfigCommand::Path => {
            return super::write_stdout_line(&path.display().to_string());
        }
        ConfigCommand::Show => {
            let display = config::read_display_config(&path)?;
            (display.config, display.warnings)
        }
        ConfigCommand::SetUrl { url } => {
            let update = config::set_url(&path, &url)?;
            (update.config, update.warnings)
        }
        ConfigCommand::SetRefresh { seconds } => {
            let update = config::set_refresh_interval(&path, seconds)?;
            (update.config, update.warnings)
        }
        ConfigCommand::SetTheme { id } => {
            let update = config::set_theme(&path, &id)?;
            (update.config, update.warnings)
        }
    };

    // Warnings to stderr before the config to stdout, so a caller piping the
    // JSON somewhere still sees these on the terminal.
    if !warnings.is_empty() {
        let mut stderr = io::stderr().lock();
        for warning in warnings {
            let _ = writeln!(stderr, "warning: {}", sanitize_terminal_text(&warning));
        }
    }

    // Redact embedded credentials and escape raw DEL/C1 control bytes only on
    // display stdout; on-disk `config.json` keeps whatever was stored/merged.
    let display_json = serde_json::to_string_pretty(&config.redacted_for_display())?;
    super::write_stdout_line(&escape_json_control_chars(&display_json))
}
