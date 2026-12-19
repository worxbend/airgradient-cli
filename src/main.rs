//! The binary entry point: parse arguments, run the command, turn the result
//! into an exit code.
//!
//! Errors are printed here rather than by the command that produced them, so
//! every failure is reported the same way — and `-v` is what decides whether
//! the chain of underlying causes is shown as well.

use std::{error::Error, process::ExitCode};

use clap::Parser;
use tracing_subscriber::{EnvFilter, fmt};

use airgradient_cli::{cli, terminal_text::sanitize_terminal_text};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let verbose = cli.verbose;

    init_tracing(cli.verbose);
    match cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            print_error(&error, verbose);
            ExitCode::FAILURE
        }
    }
}

fn print_error(error: &dyn Error, verbose: u8) {
    eprintln!("error: {}", sanitize_terminal_text(&error.to_string()));

    if verbose > 0 && error.source().is_some() {
        eprintln!();
        eprintln!("caused by:");
        let mut source = error.source();
        let mut index = 1;
        while let Some(source_error) = source {
            eprintln!(
                "  {index}: {}",
                sanitize_terminal_text(&source_error.to_string())
            );
            source = source_error.source();
            index += 1;
        }
    }

    if verbose > 1 {
        eprintln!();
        eprintln!("debug: {}", sanitize_terminal_text(&format!("{error:?}")));
    }
}

fn init_tracing(verbose: u8) {
    if verbose == 0 {
        return;
    }

    let filter = if verbose > 1 { "trace" } else { "debug" };
    let _ = fmt()
        .with_env_filter(EnvFilter::new(filter))
        .with_writer(std::io::stderr)
        .try_init();
}
