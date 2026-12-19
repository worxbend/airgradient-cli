//! Tests for [`RefreshInterval`] range validation, clamping, stepping,
//! serialization/deserialization boundaries, formatting, and trait contracts.

use std::collections::{BTreeSet, HashSet};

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
        RefreshInterval::clamping(Duration::MAX),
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

    // Off-grid values within a step of either bound clamp to the bound.
    assert_eq!(
        RefreshInterval::from_secs(7).unwrap().shorter(),
        RefreshInterval::MIN
    );
    assert_eq!(
        RefreshInterval::from_secs(3598).unwrap().longer(),
        RefreshInterval::MAX
    );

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
fn deserializing_accepts_exact_bounds_and_rejects_out_of_range_and_wrong_types() {
    assert_eq!(
        serde_json::from_str::<RefreshInterval>(&MIN_SECS.to_string()).unwrap(),
        RefreshInterval::MIN
    );
    assert_eq!(
        serde_json::from_str::<RefreshInterval>(&MAX_SECS.to_string()).unwrap(),
        RefreshInterval::MAX
    );

    for raw in ["0", "4", "3601", "99999"] {
        let error = serde_json::from_str::<RefreshInterval>(raw)
            .expect_err("an out-of-range interval should not deserialize");
        assert!(
            error.to_string().contains("must be between"),
            "{raw}: {error}"
        );
    }

    for raw in ["-5", "30.5", "\"30\"", "null"] {
        serde_json::from_str::<RefreshInterval>(raw)
            .expect_err("non-integer JSON values should not deserialize");
    }
}

#[test]
fn display_default_and_ordering_reflect_seconds() {
    assert_eq!(RefreshInterval::default(), RefreshInterval::DEFAULT);
    assert_eq!(RefreshInterval::default().as_secs(), DEFAULT_SECS);

    assert_eq!(RefreshInterval::MIN.to_string(), "5s");
    assert_eq!(RefreshInterval::DEFAULT.to_string(), "30s");
    assert_eq!(RefreshInterval::MAX.to_string(), "3600s");

    assert!(RefreshInterval::MIN < RefreshInterval::DEFAULT);
    assert!(RefreshInterval::DEFAULT < RefreshInterval::MAX);
    let ordered: Vec<_> = BTreeSet::from([
        RefreshInterval::MAX,
        RefreshInterval::MIN,
        RefreshInterval::DEFAULT,
    ])
    .into_iter()
    .collect();
    assert_eq!(
        ordered,
        vec![
            RefreshInterval::MIN,
            RefreshInterval::DEFAULT,
            RefreshInterval::MAX,
        ]
    );
}

#[test]
fn supports_standard_conversions_hashing_and_const_evaluation() {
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
