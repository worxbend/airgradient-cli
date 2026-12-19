//! The crate's library surface, shared by the binary and the integration tests.
//!
//! Each module owns one boundary: [`device`] the LAN HTTP client, [`config`]
//! the shared desktop config file, [`history`] the append-only reading log
//! behind trends and charts, [`sensors`] the payload-to-reading translation,
//! [`output`] the one-shot renderers, [`terminal_text`] terminal escape
//! sanitization for untrusted text, [`tui`] the interactive dashboard, and
//! [`cli`] the argument parsing and dispatch that tie them together.
//!
//! [`device_url`] and [`refresh_interval`] sit below all of them: they are the
//! rules about what a device address and a refresh cadence are, depended on by
//! both the modules that use one and the module that stores one, so that
//! neither depends on the other.
//!
//! The core reading pipeline runs [`DeviceUrl`] -> [`DeviceClient`] ->
//! [`sensors::parse_snapshot`], producing a [`SensorSnapshot`] consumed by
//! [`output`], [`history`], and [`tui`].

mod atomic_file;
pub mod cli;
pub mod config;
pub mod device;
pub mod device_url;
pub mod history;
pub mod output;
pub mod refresh_interval;
pub mod sensors;
pub mod terminal_text;
pub mod tui;

pub use device::{DeviceClient, DeviceError, FetchSettings};
pub use device_url::{DeviceUrl, DeviceUrlError};
pub use refresh_interval::{OutOfRange, ParseRefreshIntervalError, RefreshInterval};
pub use sensors::SensorSnapshot;
