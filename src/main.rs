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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TracingInputs {
    verbose: u8,
    tui: bool,
    no_color_flag: bool,
    stderr_is_tty: bool,
    no_color_env: bool,
}

/// Decides whether to install stderr tracing and whether to emit ANSI escapes.
///
/// Interactive `--tui` runs skip stderr tracing so `reqwest`/`hyper` logs never
/// corrupt the raw-mode alternate screen; redirected stderr (`2>debug.log`)
/// still captures plain logs, and post-exit `print_error` still honors `-v`.
fn tracing_config(inputs: TracingInputs) -> Option<TracingConfig> {
    if inputs.verbose == 0 || (inputs.tui && inputs.stderr_is_tty) {
        return None;
    }

    let filter = if inputs.verbose > 1 { "trace" } else { "debug" };
    let ansi = cli::StreamColorPolicy {
        no_color_flag: inputs.no_color_flag,
        stream_is_tty: inputs.stderr_is_tty,
        no_color_env: inputs.no_color_env,
    }
    .is_enabled();
    Some(TracingConfig { filter, ansi })
}

fn init_tracing(verbose: u8, no_color_flag: bool, tui: bool) {
    let inputs = TracingInputs {
        verbose,
        tui,
        no_color_flag,
        stderr_is_tty: std::io::stderr().is_terminal(),
        no_color_env: cli::no_color_env(),
    };
    let Some(config) = tracing_config(inputs) else {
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
    use super::{TracingConfig, TracingInputs, tracing_config};

    #[test]
    fn tracing_is_disabled_when_not_verbose_or_on_interactive_tui_stderr() {
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 0,
                tui: false,
                no_color_flag: false,
                stderr_is_tty: true,
                no_color_env: false,
            }),
            None
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 1,
                tui: true,
                no_color_flag: false,
                stderr_is_tty: true,
                no_color_env: false,
            }),
            None
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 2,
                tui: true,
                no_color_flag: false,
                stderr_is_tty: true,
                no_color_env: false,
            }),
            None
        );
    }

    #[test]
    fn tracing_allows_redirected_tui_stderr_without_ansi() {
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 1,
                tui: true,
                no_color_flag: false,
                stderr_is_tty: false,
                no_color_env: false,
            }),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 2,
                tui: true,
                no_color_flag: false,
                stderr_is_tty: false,
                no_color_env: false,
            }),
            Some(TracingConfig {
                filter: "trace",
                ansi: false,
            })
        );
    }

    #[test]
    fn tracing_enables_ansi_only_for_color_capable_tty_stderr() {
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 1,
                tui: false,
                no_color_flag: false,
                stderr_is_tty: true,
                no_color_env: false,
            }),
            Some(TracingConfig {
                filter: "debug",
                ansi: true,
            })
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 1,
                tui: false,
                no_color_flag: true,
                stderr_is_tty: true,
                no_color_env: false,
            }),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 1,
                tui: false,
                no_color_flag: false,
                stderr_is_tty: true,
                no_color_env: true,
            }),
            Some(TracingConfig {
                filter: "debug",
                ansi: false,
            })
        );
        assert_eq!(
            tracing_config(TracingInputs {
                verbose: 2,
                tui: false,
                no_color_flag: false,
                stderr_is_tty: false,
                no_color_env: false,
            }),
            Some(TracingConfig {
                filter: "trace",
                ansi: false,
            })
        );
    }
}
