//! Breadth-first JSON payload lookup with exact-before-fuzzy key matching.
//!
//! Owns generic priority-ordered search across nested JSON objects and arrays,
//! zero-allocation fuzzy key matching, and scalar decoders for booleans and
//! domain-bounded numbers. It does not own AirGradient field alias lists,
//! firmware display-switch policy, or [`super::SensorSnapshot`] assembly.

use std::collections::VecDeque;

use serde_json::{Map, Value};

use crate::sensors::thresholds::DomainBounds;

/// Finds a boolean anywhere in `value`, accepting the `"true"`/`"false"`
/// strings some firmware revisions emit for the same field.
pub(super) fn find_bool(value: &Value, wanted: &str) -> Option<bool> {
    find_in_groups(value, &[&[wanted]], value_as_bool)
}

/// Finds the first number in `value` reachable under any of `keys` and within
/// `bounds`, searching nested objects and arrays level by level.
pub(super) fn find_bounded_number(
    value: &Value,
    keys: &[&str],
    bounds: DomainBounds,
) -> Option<f64> {
    find_bounded_number_in_groups(value, &[keys], bounds)
}

/// Searches `key_groups` in priority order at each object level before
/// descending to deeper nested objects or arrays, returning the first number
/// within `bounds` (with `-0.0` canonicalized to `0.0`).
pub(super) fn find_bounded_number_in_groups(
    value: &Value,
    key_groups: &[&[&str]],
    bounds: DomainBounds,
) -> Option<f64> {
    find_in_groups(value, key_groups, |raw| {
        bounds.sanitize(value_as_number(raw))
    })
}

/// Searches `key_groups` in priority order across all objects at depth `d`
/// before descending to depth `d + 1`, preserving array element order.
fn find_in_groups<T>(
    value: &Value,
    key_groups: &[&[&str]],
    decode: impl Fn(&Value) -> Option<T> + Copy,
) -> Option<T> {
    let mut queue = VecDeque::from([value]);

    while let Some(current) = queue.pop_front() {
        match current {
            Value::Object(map) => {
                if let Some(found) = key_groups
                    .iter()
                    .find_map(|group| find_in_map_group(map, group, decode))
                {
                    return Some(found);
                }
                enqueue_containers(&mut queue, map.values());
            }
            Value::Array(items) => enqueue_containers(&mut queue, items.iter()),
            _ => {}
        }
    }

    None
}

fn enqueue_containers<'a>(
    queue: &mut VecDeque<&'a Value>,
    children: impl Iterator<Item = &'a Value>,
) {
    queue.extend(children.filter(|child| matches!(child, Value::Object(_) | Value::Array(_))));
}

/// Checks every exact canonical key across `group` before falling back to
/// fuzzy matches across `group`, so ASCII-earlier fuzzy siblings cannot shadow
/// a canonical alias or invert declared alias precedence.
fn find_in_map_group<T>(
    map: &Map<String, Value>,
    group: &[&str],
    decode: impl Fn(&Value) -> Option<T> + Copy,
) -> Option<T> {
    group
        .iter()
        .find_map(|&wanted| map.get(wanted).and_then(decode))
        .or_else(|| {
            group
                .iter()
                .find_map(|&wanted| find_fuzzy_in_map(map, wanted, decode))
        })
}

fn find_fuzzy_in_map<T>(
    map: &Map<String, Value>,
    wanted: &str,
    decode: impl Fn(&Value) -> Option<T> + Copy,
) -> Option<T> {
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

/// Restricts fuzzy matching to ASCII identifiers and benign separator
/// punctuation so unit or operator suffixes (`℉`, `%`, `Δ`, `±`) cannot be
/// silently stripped and misparsed as canonical readings.
fn is_fuzzy_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b' ')
}

/// Compares a wanted key against a payload key without heap allocation.
///
/// Both the ASCII-alphanumeric lowercase stream and the ordered digit runs
/// must match, so `pm02` matches `pm_02` and `PM 02` without matching `pm2`
/// or `pm025`.
fn keys_match(expected: &str, actual: &str) -> bool {
    actual.eq_ignore_ascii_case(expected)
        || (actual.bytes().all(is_fuzzy_key_byte)
            && normalized_bytes(expected).eq(normalized_bytes(actual))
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
