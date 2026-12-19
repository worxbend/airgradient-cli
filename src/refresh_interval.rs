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
mod tests {
    use super::*;

    #[test]
    fn accepts_the_range_and_rejects_either_side_of_it() {
        assert_eq!(
            RefreshInterval::from_secs(MIN_SECS),
            Ok(RefreshInterval::MIN)
        );
        assert_eq!(
            RefreshInterval::from_secs(MAX_SECS),
            Ok(RefreshInterval::MAX)
        );
        assert_eq!(RefreshInterval::from_secs(30).map(|i| i.as_secs()), Ok(30));

        assert_eq!(
            RefreshInterval::from_secs(MIN_SECS - 1),
            Err(OutOfRange(MIN_SECS - 1))
        );
        assert_eq!(
            RefreshInterval::from_secs(MAX_SECS + 1),
            Err(OutOfRange(MAX_SECS + 1))
        );
        assert_eq!(RefreshInterval::from_secs(0), Err(OutOfRange(0)));
    }

    #[test]
    fn clamping_pulls_into_range_rather_than_failing() {
        assert_eq!(
            RefreshInterval::clamping(Duration::from_secs(0)),
            RefreshInterval::MIN
        );
        assert_eq!(
            RefreshInterval::clamping(Duration::from_secs(99_999)),
            RefreshInterval::MAX
        );
        assert_eq!(
            RefreshInterval::clamping(Duration::from_secs(45)).as_secs(),
            45
        );
    }

    #[test]
    fn steps_stop_at_the_bounds_instead_of_wrapping() {
        assert_eq!(RefreshInterval::MAX.longer(), RefreshInterval::MAX);
        assert_eq!(RefreshInterval::MIN.shorter(), RefreshInterval::MIN);

        let thirty = RefreshInterval::from_secs(30).unwrap();
        assert_eq!(thirty.longer().as_secs(), 35);
        assert_eq!(thirty.shorter().as_secs(), 25);
        assert_eq!(thirty.longer().shorter(), thirty);
    }

    #[test]
    fn round_trips_through_json_as_a_bare_number_of_seconds() {
        let interval = RefreshInterval::from_secs(45).unwrap();
        let json = serde_json::to_string(&interval).unwrap();

        assert_eq!(json, "45");
        assert_eq!(
            serde_json::from_str::<RefreshInterval>(&json).unwrap(),
            interval
        );
    }

    #[test]
    fn clamping_truncates_subseconds_to_preserve_equality_and_json_round_trip() {
        let clamped_min = RefreshInterval::clamping(Duration::from_millis(5_500));
        assert_eq!(clamped_min, RefreshInterval::MIN);
        assert_eq!(clamped_min.as_duration(), Duration::from_secs(MIN_SECS));

        let json = serde_json::to_string(&clamped_min).unwrap();
        assert_eq!(json, format!("{MIN_SECS}"));
        assert_eq!(
            serde_json::from_str::<RefreshInterval>(&json).unwrap(),
            clamped_min
        );

        let clamped_mid = RefreshInterval::clamping(Duration::new(45, 999_999_999));
        assert_eq!(clamped_mid, RefreshInterval::from_secs(45).unwrap());
        assert_eq!(clamped_mid.as_duration(), Duration::from_secs(45));
        let mid_json = serde_json::to_string(&clamped_mid).unwrap();
        assert_eq!(
            serde_json::from_str::<RefreshInterval>(&mid_json).unwrap(),
            clamped_mid
        );

        assert_eq!(
            RefreshInterval::clamping(Duration::from_millis(4_999)),
            RefreshInterval::MIN
        );
        assert_eq!(
            RefreshInterval::clamping(Duration::new(MAX_SECS, 999_999_999)),
            RefreshInterval::MAX
        );
    }

    #[test]
    fn deserializing_enforces_the_bound() {
        let error = serde_json::from_str::<RefreshInterval>("99999")
            .expect_err("an out-of-range interval should not deserialize");

        assert!(error.to_string().contains("must be between"), "{error}");
    }

    #[test]
    fn supports_standard_conversions_hashing_and_const_evaluation() {
        use std::collections::HashSet;

        const VALID: Result<RefreshInterval, OutOfRange> = RefreshInterval::from_secs(45);
        const INVALID: Result<RefreshInterval, OutOfRange> = RefreshInterval::from_secs(1);
        const CLAMPED: RefreshInterval = RefreshInterval::clamping(Duration::from_secs(2));
        const LONGER: RefreshInterval = RefreshInterval::DEFAULT.longer();
        const SHORTER: RefreshInterval = RefreshInterval::DEFAULT.shorter();

        assert_eq!(VALID.map(RefreshInterval::as_secs), Ok(45));
        assert_eq!(INVALID, Err(OutOfRange(1)));
        assert_eq!(CLAMPED, RefreshInterval::MIN);
        assert_eq!(LONGER.as_secs(), 35);
        assert_eq!(SHORTER.as_secs(), 25);

        let interval = RefreshInterval::try_from(60).expect("60s is in range");
        assert_eq!(u64::from(interval), 60);
        assert_eq!(Duration::from(interval), Duration::from_secs(60));
        assert_eq!(
            RefreshInterval::try_from(MAX_SECS + 1),
            Err(OutOfRange(MAX_SECS + 1))
        );

        let mut set = HashSet::new();
        set.insert(interval);
        set.insert(RefreshInterval::from_secs(60).unwrap());
        set.insert(RefreshInterval::DEFAULT);
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn from_str_trims_outer_whitespace_and_enforces_bounds() {
        assert_eq!("5".parse::<RefreshInterval>(), Ok(RefreshInterval::MIN));
        assert_eq!(
            "  45 \t\n".parse::<RefreshInterval>(),
            Ok(RefreshInterval::from_secs(45).unwrap())
        );
        assert_eq!("3600".parse::<RefreshInterval>(), Ok(RefreshInterval::MAX));

        let below_min = " 4 "
            .parse::<RefreshInterval>()
            .expect_err("below min should fail");
        assert_eq!(
            below_min,
            ParseRefreshIntervalError::OutOfRange(OutOfRange(4))
        );
        assert!(below_min.to_string().contains("between 5 and 3600"));

        let above_max = "3601"
            .parse::<RefreshInterval>()
            .expect_err("above max should fail");
        assert_eq!(
            above_max,
            ParseRefreshIntervalError::OutOfRange(OutOfRange(3601))
        );
    }

    #[test]
    fn from_str_reports_input_and_bounds_for_non_integer_values() {
        for raw in ["", "   ", "abc", "-10", "12.5", "99999999999999999999999"] {
            let err = raw
                .parse::<RefreshInterval>()
                .expect_err("non-integer should be rejected");
            assert!(
                matches!(err, ParseRefreshIntervalError::InvalidInteger { ref input, .. } if input == raw),
                "raw={raw:?}: got {err:?}"
            );
            let message = err.to_string();
            assert!(message.contains(raw), "{message}");
            assert!(message.contains("between 5 and 3600"), "{message}");
            assert!(std::error::Error::source(&err).is_some());
        }
    }
}
