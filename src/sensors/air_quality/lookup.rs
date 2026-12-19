//! Recursive JSON payload lookup with exact-before-fuzzy key matching.
//!
//! Owns generic priority-ordered search across nested JSON objects and arrays,
//! zero-allocation fuzzy key matching, and scalar decoders for booleans and
//! domain-bounded numbers. It does not own AirGradient field alias lists,
//! firmware display-switch policy, or [`super::SensorSnapshot`] assembly.

use serde_json::{Map, Value};

use crate::sensors::thresholds::DomainBounds;

/// Finds a boolean anywhere in `value`, accepting the `"true"`/`"false"`
/// strings some firmware revisions emit for the same field.
pub(super) fn find_bool(value: &Value, wanted: &str) -> Option<bool> {
    find_in_groups(value, &[&[wanted]], value_as_bool)
}

/// Finds the first number in `value` reachable under any of `keys` and within
/// `bounds`, searching nested objects and arrays.
pub(super) fn find_bounded_number(
    value: &Value,
    keys: &[&str],
    bounds: DomainBounds,
) -> Option<f64> {
    find_bounded_number_in_groups(value, &[keys], bounds)
}

/// Searches `key_groups` in priority order at each object level before
/// descending into nested objects or arrays, returning the first number within
/// `bounds` (with `-0.0` canonicalized to `0.0`).
pub(super) fn find_bounded_number_in_groups(
    value: &Value,
    key_groups: &[&[&str]],
    bounds: DomainBounds,
) -> Option<f64> {
    find_in_groups(value, key_groups, |raw| {
        bounds.sanitize(value_as_number(raw))
    })
}

/// Searches `key_groups` in priority order at each object level before
/// descending into nested objects or arrays, returning the first value
/// accepted by `decode`.
fn find_in_groups<T>(
    value: &Value,
    key_groups: &[&[&str]],
    decode: impl Fn(&Value) -> Option<T> + Copy,
) -> Option<T> {
    match value {
        Value::Object(map) => key_groups
            .iter()
            .flat_map(|group| group.iter().copied())
            .find_map(|wanted| find_in_map(map, wanted, decode))
            .or_else(|| {
                map.values()
                    .filter(|child| matches!(child, Value::Object(_) | Value::Array(_)))
                    .find_map(|child| find_in_groups(child, key_groups, decode))
            }),
        Value::Array(items) => items
            .iter()
            .find_map(|child| find_in_groups(child, key_groups, decode)),
        _ => None,
    }
}

/// Prefers the exact canonical key before fuzzy siblings so ASCII-earlier
/// variants (such as uppercase or punctuation spellings in `serde_json::Map`'s
/// `BTreeMap`) cannot shadow the canonical field.
fn find_in_map<T>(
    map: &Map<String, Value>,
    wanted: &str,
    decode: impl Fn(&Value) -> Option<T> + Copy,
) -> Option<T> {
    if let Some(found) = map.get(wanted).and_then(decode) {
        return Some(found);
    }

    map.iter()
        .filter(|(key, _)| key.as_str() != wanted && keys_match(wanted, key))
        .find_map(|(_, value)| decode(value))
}

fn value_as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("true") {
                Some(true)
            } else if trimmed.eq_ignore_ascii_case("false") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn value_as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Compares a wanted key against a payload key without heap allocation.
///
/// Both the ASCII-alphanumeric lowercase stream and the ordered digit runs
/// must match, so `pm02` matches `pm_02` and `PM 02` without matching `pm2`
/// or `pm025`.
fn keys_match(expected: &str, actual: &str) -> bool {
    actual.eq_ignore_ascii_case(expected)
        || (normalized_bytes(expected).eq(normalized_bytes(actual))
            && NumericRuns::new(expected).eq(NumericRuns::new(actual)))
}

fn normalized_bytes(key: &str) -> impl Iterator<Item = u8> + '_ {
    key.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| byte.to_ascii_lowercase())
}

/// Yields consecutive ASCII digit runs from a key slice with zero allocation.
struct NumericRuns<'a> {
    rest: &'a str,
}

impl<'a> NumericRuns<'a> {
    fn new(key: &'a str) -> Self {
        Self { rest: key }
    }
}

impl<'a> Iterator for NumericRuns<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.rest.as_bytes();
        let start = bytes.iter().position(u8::is_ascii_digit)?;
        let after_start = &bytes[start..];
        let len = after_start
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(after_start.len());
        let run = &self.rest[start..start + len];
        self.rest = &self.rest[start + len..];
        Some(run)
    }
}
