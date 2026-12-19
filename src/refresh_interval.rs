//! How often measurements are re-fetched.
//!
//! Like [`crate::device_url`], this is a rule with no I/O attached, depended on
//! by the config file that stores it and the dashboard that counts down on it.
//!
//! The bound used to be enforced by a `validate_refresh_interval` free function
//! called at six places — and, in the TUI, by a *seventh* path that silently
//! clamped instead of rejecting, so the same invariant had two policies. A
//! [`RefreshInterval`] can only be built by [`RefreshInterval::from_secs`],
//! which rejects, or [`RefreshInterval::clamping`], which is explicit about
//! doing the other thing. Once built it is in range, and nothing downstream
//! re-checks.

use std::{fmt, num::ParseIntError, str::FromStr, time::Duration};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use thiserror::Error;

/// Fast enough to watch a room react to a window opening, without hammering a
/// device that takes a measurement every few seconds anyway.
pub const MIN_SECS: u64 = 5;
/// An hour. Past this the dashboard is showing history, not a live reading.
pub const MAX_SECS: u64 = 3600;
pub const DEFAULT_SECS: u64 = 30;

/// How much one press of `+`/`-` moves the interval.
const STEP_SECS: u64 = 5;

/// A whole-second refresh interval guaranteed to be between [`MIN_SECS`] and
/// [`MAX_SECS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefreshInterval(u64);

#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
#[error("refresh interval must be between {MIN_SECS} and {MAX_SECS} seconds, got {0}")]
pub struct OutOfRange(pub u64);

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum ParseRefreshIntervalError {
    #[error(
        "invalid refresh interval `{input}`: expected an integer between {MIN_SECS} and {MAX_SECS} seconds"
    )]
    InvalidInteger {
        input: String,
        #[source]
        source: ParseIntError,
    },

    #[error(transparent)]
    OutOfRange(#[from] OutOfRange),
}

impl RefreshInterval {
    pub const MIN: Self = Self(MIN_SECS);
    pub const MAX: Self = Self(MAX_SECS);
    pub const DEFAULT: Self = Self(DEFAULT_SECS);

    /// Rejects an out-of-range value. Use this wherever the number came from a
    /// person — a command argument, a config file, a typed field — so they are
    /// told their value was not accepted rather than left guessing why the
    /// dashboard is refreshing at some other rate.
    pub const fn from_secs(seconds: u64) -> Result<Self, OutOfRange> {
        if seconds >= MIN_SECS && seconds <= MAX_SECS {
            Ok(Self(seconds))
        } else {
            Err(OutOfRange(seconds))
        }
    }

    /// Pulls a duration into range instead of rejecting it, truncating any
    /// subsecond component so whole-second equality and JSON round-trip
    /// invariants hold by construction.
    ///
    /// Only for values that are already the program's own — the `+`/`-` keys
    /// walking off the end of the range, or a duration reconstructed from an
    /// interval that was validated earlier. Never for user input.
    pub const fn clamping(interval: Duration) -> Self {
        Self(clamp_secs(interval.as_secs()))
    }

    pub const fn as_duration(self) -> Duration {
        Duration::from_secs(self.0)
    }

    pub const fn as_secs(self) -> u64 {
        self.0
    }

    /// One `+` press: a step longer, stopping at [`RefreshInterval::MAX`].
    pub const fn longer(self) -> Self {
        Self(clamp_secs(self.0.saturating_add(STEP_SECS)))
    }

    /// One `-` press: a step shorter, stopping at [`RefreshInterval::MIN`].
    pub const fn shorter(self) -> Self {
        Self(clamp_secs(self.0.saturating_sub(STEP_SECS)))
    }
}

const fn clamp_secs(seconds: u64) -> u64 {
    if seconds < MIN_SECS {
        MIN_SECS
    } else if seconds > MAX_SECS {
        MAX_SECS
    } else {
        seconds
    }
}

impl Default for RefreshInterval {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl fmt::Display for RefreshInterval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}s", self.as_secs())
    }
}

impl TryFrom<u64> for RefreshInterval {
    type Error = OutOfRange;

    fn try_from(seconds: u64) -> Result<Self, Self::Error> {
        Self::from_secs(seconds)
    }
}

impl FromStr for RefreshInterval {
    type Err = ParseRefreshIntervalError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let seconds = input.trim().parse::<u64>().map_err(|source| {
            ParseRefreshIntervalError::InvalidInteger {
                input: input.to_owned(),
                source,
            }
        })?;
        Ok(Self::from_secs(seconds)?)
    }
}

impl From<RefreshInterval> for Duration {
    fn from(interval: RefreshInterval) -> Self {
        interval.as_duration()
    }
}

impl From<RefreshInterval> for u64 {
    fn from(interval: RefreshInterval) -> Self {
        interval.as_secs()
    }
}

/// Stored as a plain number of seconds, because that is what the config file
/// has always held and the AirGradient desktop app reads the same key.
impl Serialize for RefreshInterval {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_secs().serialize(serializer)
    }
}

/// Deserializing enforces the bound, so a hand-edited file cannot put an
/// out-of-range interval into a `Config` at all. The tolerant reader in
/// `config::lossy` handles that case separately, by warning and defaulting.
impl<'de> Deserialize<'de> for RefreshInterval {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let seconds = u64::deserialize(deserializer)?;
        Self::from_secs(seconds).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests;
