//! Headless Ratatui `TestBackend` rendering tests for the TUI dashboard,
//! compact/minimum layouts, mouse hit-testing, history charts, and presentation
//! invariants.
//!
//! Organized by visual surface while keeping the `--test tui_render` Cargo
//! integration-test target name unchanged.

mod compact_layout;
mod dashboard;
mod helpers;
mod history_chart;
mod hit_testing;
mod presentation;
