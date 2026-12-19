//! Tolerant parsing of a config object.
//!
//! Every field falls back to its default instead of failing the whole read,
//! and records why. `serde` cannot express this: one wrong type there aborts
//! the deserialization, which would leave a user with a hand-edited config
//! unable to run the CLI that fixes it.

use serde_json::{Map, Value};

use crate::{
    device_url::{DeviceUrl, redact_userinfo},
    terminal_text::{format_error_chain, sanitize_terminal_text},
};

use super::{
    Config, DEFAULT_REFRESH_INTERVAL_SECS, DisplayConfig, MAX_REFRESH_INTERVAL_SECS,
    MIN_REFRESH_INTERVAL_SECS, RefreshInterval, default_notifications_enabled, default_theme,
};

/// Fields a read-modify-write is about to replace with explicit new values.
///
/// Malformed values in these fields still fall back during tolerant parsing,
/// but their `"using <default>"` warnings are suppressed so repairing a broken
/// field does not warn that it fell back to a default it is not persisting.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct OverwrittenFields {
    pub(super) server_url: bool,
    pub(super) refresh_interval: bool,
    pub(super) theme: bool,
}

/// Parses for display: same fallbacks as [`config_from_object_lossy`], but
/// the server URL is also normalized, and every repair is reported.
pub(super) fn display_config_from_object(object: &Map<String, Value>) -> DisplayConfig {
    let mut warnings = Vec::new();
    let mut config = parse_config(object, OverwrittenFields::default(), &mut warnings);
    config.server_url = normalize_parsed_url(config.server_url, &mut warnings);

    DisplayConfig { config, warnings }
}

/// Parses for a read-modify-write, reporting side-effect repairs.
///
/// The URL is deliberately left as stored: rewriting the file must not
/// silently rewrite a field the user did not ask to change. Every *other*
/// malformed field is repaired to its default so that setting one field still
/// works when another is broken -- and side-effect repairs (fields not listed
/// in `overwritten`) come back with the config so the caller can say what it
/// changed rather than doing it in silence.
pub(super) fn config_from_object_lossy(
    object: &Map<String, Value>,
    overwritten: OverwrittenFields,
) -> (Config, Vec<String>) {
    let mut warnings = Vec::new();
    let config = parse_config(object, overwritten, &mut warnings);

    (config, warnings)
}

fn parse_config(
    object: &Map<String, Value>,
    overwritten: OverwrittenFields,
    warnings: &mut Vec<String>,
) -> Config {
    Config {
        server_url: parse_raw_server_url(
            object.get("server_url"),
            (!overwritten.server_url).then_some(&mut *warnings),
        ),
        refresh_interval: parse_refresh_interval(
            object.get("refresh_interval_secs"),
            (!overwritten.refresh_interval).then_some(&mut *warnings),
        ),
        notifications_enabled: parse_bool_field(
            object.get("notifications_enabled"),
            "notifications_enabled",
            default_notifications_enabled(),
            warnings,
        ),
        start_minimized: parse_bool_field(
            object.get("start_minimized"),
            "start_minimized",
            false,
            warnings,
        ),
        theme: parse_theme(
            object.get("theme"),
            (!overwritten.theme).then_some(&mut *warnings),
        ),
    }
}

/// Normalizes a stored URL, keeping the original when it cannot be
/// normalized so the user sees the value that needs fixing rather than a
/// blank field. An all-whitespace URL is passed through as-is: it means
/// "unset" and normalizing it would only produce a confusing error.
fn normalize_parsed_url(server_url: Option<String>, warnings: &mut Vec<String>) -> Option<String> {
    let server_url = server_url?;
    if server_url.trim().is_empty() {
        return Some(server_url);
    }

    match DeviceUrl::parse(&server_url) {
        Ok(normalized) => Some(normalized.as_str().to_owned()),
        Err(error) => {
            // Redact userinfo and strip terminal escapes from the URL and error
            // chain separately so a hand-edited credentialed or escape-bearing
            // URL cannot leak secrets or truncate the normalization diagnostic,
            // while still preserving the stored value on `Config::server_url`.
            let redacted = redact_userinfo(&server_url);
            let display_url = sanitize_terminal_text(&redacted);
            let reason = format_error_chain(&error);
            warnings.push(format!(
                "stored server_url `{display_url}` could not be normalized: {reason}"
            ));
            Some(server_url)
        }
    }
}

fn parse_theme(value: Option<&Value>, warnings: Option<&mut Vec<String>>) -> String {
    match value {
        None | Some(Value::Null) => default_theme(),
        Some(Value::String(theme)) => theme.clone(),
        Some(value) => {
            if let Some(warnings) = warnings {
                warnings.push(format!(
                    "invalid theme: expected string, got {}; using {}",
                    value_type(value),
                    default_theme()
                ));
            }
            default_theme()
        }
    }
}

fn parse_raw_server_url(
    value: Option<&Value>,
    warnings: Option<&mut Vec<String>>,
) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(url)) => Some(url.clone()),
        Some(value) => {
            if let Some(warnings) = warnings {
                warnings.push(format!(
                    "invalid server_url: expected string or null, got {}; using null",
                    value_type(value)
                ));
            }
            None
        }
    }
}

/// An out-of-range interval is treated exactly like a wrong type: the stored
/// number is not clamped, because a silently clamped value would look like
/// the config was accepted as written.
fn parse_refresh_interval(
    value: Option<&Value>,
    warnings: Option<&mut Vec<String>>,
) -> RefreshInterval {
    match value {
        None => RefreshInterval::DEFAULT,
        Some(Value::Number(number)) => {
            if let Some(interval) = number
                .as_u64()
                .and_then(|seconds| RefreshInterval::from_secs(seconds).ok())
            {
                return interval;
            }

            if let Some(warnings) = warnings {
                warnings.push(format!(
                    "invalid refresh_interval_secs: expected integer from {MIN_REFRESH_INTERVAL_SECS} to {MAX_REFRESH_INTERVAL_SECS}, got {number}; using {DEFAULT_REFRESH_INTERVAL_SECS}"
                ));
            }
            RefreshInterval::DEFAULT
        }
        Some(value) => {
            if let Some(warnings) = warnings {
                warnings.push(format!(
                    "invalid refresh_interval_secs: expected integer from {MIN_REFRESH_INTERVAL_SECS} to {MAX_REFRESH_INTERVAL_SECS}, got {}; using {DEFAULT_REFRESH_INTERVAL_SECS}",
                    value_type(value)
                ));
            }
            RefreshInterval::DEFAULT
        }
    }
}

fn parse_bool_field(
    value: Option<&Value>,
    field: &str,
    default: bool,
    warnings: &mut Vec<String>,
) -> bool {
    match value {
        None => default,
        Some(Value::Bool(value)) => *value,
        Some(value) => {
            warnings.push(format!(
                "invalid {field}: expected boolean, got {}; using {default}",
                value_type(value)
            ));
            default
        }
    }
}

/// The JSON type name, for warnings that tell the user what they wrote
/// instead of only what was expected.
fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
