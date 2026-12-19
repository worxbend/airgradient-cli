//! One-shot output renderers and the metadata they share.
//!
//! [`json`], [`text`], and [`waybar`] render the same snapshot for different
//! audiences — another program, a person at a terminal, and a status bar — and
//! take their surrounding facts (which device, how long the fetch took)
//! through [`OutputMetadata`] so those facts cannot drift apart.

pub mod json;
pub mod text;
pub mod waybar;

use std::time::Duration;

/// Shared fetch context passed to one-shot renderers ([`json`], [`text`], and
/// [`waybar`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutputMetadata<'a> {
    /// Device address that produced the reading, if known.
    pub device_url: Option<&'a str>,
    /// Human-readable timestamp of the reading, if known.
    pub last_update: Option<&'a str>,
    /// Elapsed time spent fetching the reading from the device, if measured.
    pub fetch_duration: Option<Duration>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_metadata_compares_all_fields_for_equality() {
        let base = OutputMetadata {
            device_url: Some("http://192.168.1.201/"),
            last_update: Some("2026-06-21T12:00:00Z"),
            fetch_duration: Some(Duration::from_millis(42)),
        };
        let same = OutputMetadata {
            device_url: Some("http://192.168.1.201/"),
            last_update: Some("2026-06-21T12:00:00Z"),
            fetch_duration: Some(Duration::from_millis(42)),
        };
        let different_duration = OutputMetadata {
            fetch_duration: Some(Duration::from_millis(43)),
            ..base
        };

        assert_eq!(base, same);
        assert_ne!(base, different_duration);
        assert_ne!(base, OutputMetadata::default());
    }
}
