//! End-to-end CLI integration tests for the compiled `airgradient-cli` binary.
//!
//! Organized by command and contract surface while keeping the `--test cli`
//! Cargo integration-test target name unchanged.

mod config;
mod config_show;
mod fetch;
mod fetch_errors;
mod flags;
mod helpers;
mod history;
mod waybar;
mod waybar_fallback;
