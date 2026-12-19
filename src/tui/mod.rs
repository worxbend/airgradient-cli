//! The interactive dashboard.
//!
//! Split by concern: [`app`] is the state machine (no I/O), [`ui`] draws a
//! frame from that state (no state of its own), [`runtime`] owns the terminal,
//! the clock, and the network, [`theme`] the colours, and [`command`] the
//! parsing of what is typed into the `:` palette.

pub mod app;
pub mod command;
pub mod runtime;
pub mod theme;
pub mod ui;

/// Minimum dashboard contract shared by runtime rendering and render tests.
/// Smaller terminals show a compact fallback instead of overlapping panels.
pub const MIN_TERMINAL_WIDTH: u16 = 36;
pub const MIN_TERMINAL_HEIGHT: u16 = 20;

/// Frame budget for the startup splash animation, shared by the runtime
/// (which drives frame timing) and the renderer (which computes shimmer
/// phase / progress-bar fill from `frame_no as f64 / SPLASH_TOTAL_FRAMES as f64`).
pub const SPLASH_TOTAL_FRAMES: u64 = 24;
