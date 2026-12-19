//! The binary entry point: parse arguments, configure diagnostics, run the
//! command, and turn the result into an exit code.
//!
//! Non-Waybar failures are printed here through [`cli::print_error`]; Waybar
//! failures format through the same helper before printing fallback JSON and
//! exiting 0.

use std::{io::IsTerminal, process::ExitCode};

use clap::Parser;
use tracing_subscriber::{EnvFilter, fmt};

use airgradient_cli::cli;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let verbose = cli.verbose;

    init_tracing(cli.verbose, cli.no_color, cli.tui);
    match cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            cli::print_error(&error, verbose);
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TracingConfig {
    filter: &'static str,
    ansi: bool,
}

/// Decides whether to install stderr tracing and whether to emit ANSI escapes.
///
/// Interactive `--tui` runs skip stderr tracing so `reqwest`/`hyper` logs never
/// corrupt the raw-mode alternate screen; redirected stderr (`2>debug.log`)
/// still captures plain logs, and post-exit `print_error` still honors `-v`.
fn tracing_config(
    verbose: u8,
    no_color: bool,
    tui: bool,
    stderr_is_tty: bool,
    no_color_env: bool,
) -> Option<TracingConfig> {
    if verbose == 0 || (tui && stderr_is_tty) {
        return None;
    }

    let filter = if verbose > 1 { "trace" } else { "debug" };
    let ansi = !no_color && stderr_is_tty && !no_color_env;
    Some(TracingConfig { filter, ansi })
}

fn init_tracing(verbose: u8, no_color: bool, tui: bool) {
    let stderr_is_tty = std::io::stderr().is_terminal();
    let Some(config) = tracing_config(verbose, no_color, tui, stderr_is_tty, cli::no_color_env())
    else {
        return;
    };

    let _ = fmt()
        .with_env_filter(EnvFilter::new(config.filter))
        .with_ansi(config.ansi)
        .with_writer(std::io::stderr)
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::{TracingConfig, tracing_config};

    #[test]
    fn tracing_is_disabled_when_not_verbose_or_on_interactive_tui_stderr() {
        assert_eq!(tracing_config(0, false, false, true, false), None);
        assert_eq!(tracing_config(1, false, true, true, false), None);
        assert_eq!(tracing_config(2, false, true, true, false), None);
    }

    #[test]
    fn tracing_allows_redirected_tui_stderr_without_ansi() {
        assert_eq!(
            tracing_config(1, false, true, false, false),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(2, false, true, false, false),
            Some(TracingConfig {
                filter: "trace",
                ansi: false,
            })
        );
    }

    #[test]
    fn tracing_enables_ansi_only_for_color_capable_tty_stderr() {
        assert_eq!(
            tracing_config(1, false, false, true, false),
            Some(TracingConfig {
                filter: "debug",
                ansi: true,
            })
        );
        assert_eq!(
            tracing_config(1, true, false, true, false),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(1, false, false, true, true),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(2, false, false, false, false),
            Some(TracingConfig {
                filter: "trace",
                ansi: false,
            })
        );
    }
}
