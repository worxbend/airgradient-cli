//! Resolves what the TUI should actually use at startup, merging the config
//! file with CLI overrides and falling back to defaults.
//!
//! Nothing here fails the launch: a broken config file or an unparseable URL
//! becomes an on-screen error while the TUI still starts, so the user can fix
//! it from the config editor instead of being dropped back to a shell.

use std::time::Duration;

use crate::{
    config,
    device_url::{DeviceUrl, redact_userinfo},
    refresh_interval::RefreshInterval,
    terminal_text::{format_error_chain, sanitize_terminal_text},
    tui::{runtime::RuntimeOptions, theme::Theme},
};

/// Lower bound for the test-only scheduler override. Anything faster would
/// make the loop spin hot enough to change the timing behavior under test.
const MIN_TUI_TEST_REFRESH_INTERVAL_MS: u64 = 100;
const MIN_TUI_TEST_REFRESH_INTERVAL: Duration =
    Duration::from_millis(MIN_TUI_TEST_REFRESH_INTERVAL_MS);

#[doc(hidden)]
/// Diagnostic/test-only scheduler override. Values below 100ms are ignored.
pub const TUI_TEST_REFRESH_INTERVAL_MS_ENV: &str = "AIRGRADIENT_CLI_TUI_TEST_REFRESH_INTERVAL_MS";

#[derive(Debug)]
pub(super) struct EffectiveConfig {
    pub(super) configured_url: Option<DeviceUrl>,
    pub(super) refresh_interval: RefreshInterval,
    pub(super) theme: Theme,
    /// Whatever went wrong while resolving, surfaced in the UI's error panel.
    pub(super) current_error: Option<String>,
}

impl EffectiveConfig {
    pub(super) fn resolve(options: &RuntimeOptions) -> Self {
        // Collected rather than assigned: startup can turn up more than one
        // problem, and a single slot meant each one silently replaced the
        // last, so a bad `--url` hid a broken config file behind it.
        let mut problems: Vec<String> = Vec::new();

        let config = match config::read_display_config(&options.config_path) {
            Ok(display) => {
                problems.extend(display.warnings);
                display.config
            }
            Err(error) => {
                problems.push(format_error_chain(&error));
                config::Config::default()
            }
        };

        // Branch explicitly on CLI `--url` vs stored `server_url`: an explicit
        // blank `--url ""` or `--url "   "` is an invalid override (matching
        // one-shot `cli::fetch::resolve_device_url`), whereas a blank stored
        // `server_url` simply means "unconfigured". A bad *stored* URL has
        // already been reported by `read_display_config` above, so we stay
        // quiet here to avoid reporting it twice.
        let configured_url = match options.url_override.as_deref() {
            Some(raw) => match DeviceUrl::parse(raw) {
                Ok(url) => Some(url),
                Err(error) => {
                    problems.push(format_error_chain(&error));
                    None
                }
            },
            None => DeviceUrl::parse_optional(config.server_url.as_deref())
                .ok()
                .flatten(),
        };

        // A `--refresh` override out of range is pulled into range rather than
        // failing the launch, like every other resolution problem here: the
        // point of this module is that the TUI always starts.
        let refresh_interval = match options.refresh_override_secs {
            Some(seconds) => match RefreshInterval::from_secs(seconds) {
                Ok(interval) => interval,
                Err(error) => {
                    problems.push(format_error_chain(&error));
                    RefreshInterval::clamping(Duration::from_secs(seconds))
                }
            },
            None => config.refresh_interval,
        };

        let theme = match options.theme_override.as_deref() {
            Some(override_id) => match Theme::find(override_id) {
                Some(theme) => theme,
                None => {
                    problems.push(format!(
                        "unknown theme `{}`",
                        sanitize_terminal_text(&redact_userinfo(override_id))
                    ));
                    Theme::by_id(&config.theme)
                }
            },
            None => Theme::by_id(&config.theme),
        };

        Self {
            configured_url,
            refresh_interval,
            theme,
            // Sanitize each problem individually before joining so an
            // unterminated OSC/DCS/APC escape in an earlier warning cannot
            // swallow subsequent startup diagnostics.
            current_error: (!problems.is_empty()).then(|| {
                problems
                    .iter()
                    .map(|problem| sanitize_terminal_text(problem))
                    .collect::<Vec<_>>()
                    .join("; ")
            }),
        }
    }
}

/// Interval the scheduler polls on, which is the production interval unless
/// the diagnostic env override asks for something strictly shorter.
///
/// The override is scheduler-only and deliberately one-directional: it can
/// speed a test up but never slow it down or lengthen the interval the app
/// model reports, so `TuiApp::refresh_interval` stays the production value.
/// Unparseable, zero, too-fast, equal, and longer values are all ignored.
pub(super) fn runtime_refresh_schedule_interval(
    production_interval: Duration,
    override_value: Option<&str>,
) -> Duration {
    let Some(millis) = override_value.and_then(|value| value.parse::<u64>().ok()) else {
        return production_interval;
    };

    let override_interval = Duration::from_millis(millis);
    let accepted_override = override_interval >= MIN_TUI_TEST_REFRESH_INTERVAL
        && override_interval < production_interval;

    if accepted_override {
        override_interval
    } else {
        production_interval
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn options(config_path: PathBuf, url_override: Option<&str>) -> RuntimeOptions {
        RuntimeOptions::new(config_path).with_url_override(url_override.map(str::to_owned))
    }

    fn config_file(dir: &std::path::Path, contents: &str) -> PathBuf {
        let path = dir.join("config.json");
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn every_startup_problem_is_reported_not_just_the_last_one() {
        // A single `Option` accumulator meant the URL error, resolved last,
        // silently replaced the config warning found before it.
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"theme": 7}"#);

        let resolved = EffectiveConfig::resolve(&options(path, Some("not a url")));

        let error = resolved.current_error.expect("both problems should show");
        assert!(error.contains("theme"), "{error}");
        assert!(
            error.contains("not a url") || error.to_lowercase().contains("url"),
            "{error}"
        );
    }

    #[test]
    fn a_bad_stored_url_is_reported_once_not_twice() {
        // The config layer already warns about an unparseable stored URL and
        // hands the original back, so the URL parse here must stay quiet.
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"server_url": "not a url"}"#);

        let resolved = EffectiveConfig::resolve(&options(path, None));

        let error = resolved.current_error.expect("the stored URL is bad");
        assert!(!error.contains("; "), "reported twice: {error}");
    }

    #[test]
    fn stored_url_with_credentials_does_not_leak_password_into_current_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(
            temp_dir.path(),
            r#"{"server_url": "http://admin:hunter2@192.168.1.201"}"#,
        );

        let resolved = EffectiveConfig::resolve(&options(path, None));

        assert!(resolved.configured_url.is_none());
        let error = resolved
            .current_error
            .expect("credentialed stored URL should report an error");
        assert!(!error.contains("hunter2"), "error leaked password: {error}");
        assert!(
            error.contains("***@192.168.1.201"),
            "error missing redacted host: {error}"
        );
    }

    #[test]
    fn startup_errors_include_underlying_parse_causes() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), "{not valid json");

        let resolved = EffectiveConfig::resolve(&options(path, Some("http://192.168.1.201:99999")));

        let error = resolved
            .current_error
            .expect("both corrupt config and bad override should report");
        assert!(error.contains("line 1"), "missing JSON cause: {error}");
        assert!(
            error.contains("invalid port number"),
            "missing URL parse cause: {error}"
        );
    }

    #[test]
    fn startup_errors_strip_terminal_escape_sequences_and_control_chars() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(
            temp_dir.path(),
            r#"{"server_url": "ftp://\u001b]52;c;SGVsbG8=\u0007\u001b[31mbad\r\nhost"}"#,
        );

        let resolved = EffectiveConfig::resolve(&options(
            path,
            Some("http://\x1b]52;c;SGVsbG8=\x07\x1b[31moverride"),
        ));

        let error = resolved.current_error.expect("errors should be reported");
        assert!(
            !error.chars().any(char::is_control),
            "control characters survived sanitization: {error:?}"
        );
        assert!(
            !error.contains("SGVsbG8="),
            "OSC 52 payload survived sanitization: {error:?}"
        );
        assert!(
            !error.contains("[31m"),
            "CSI payload survived sanitization: {error:?}"
        );
    }

    #[test]
    fn refresh_override_takes_precedence_over_config_file_without_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"refresh_interval_secs": 5}"#);
        let opts = options(path, None).with_refresh_override_secs(3600);

        let resolved = EffectiveConfig::resolve(&opts);

        assert_eq!(resolved.refresh_interval, RefreshInterval::MAX);
        assert!(
            resolved.current_error.is_none(),
            "{:?}",
            resolved.current_error
        );
    }

    #[test]
    fn missing_refresh_override_falls_back_to_config_file_interval() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"refresh_interval_secs": 45}"#);

        let resolved = EffectiveConfig::resolve(&options(path, None));

        assert_eq!(resolved.refresh_interval.as_secs(), 45);
        assert!(
            resolved.current_error.is_none(),
            "{:?}",
            resolved.current_error
        );
    }

    #[test]
    fn out_of_range_refresh_override_clamps_to_bounds_and_reports_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"refresh_interval_secs": 60}"#);

        for (override_secs, expected) in [
            (0, RefreshInterval::MIN),
            (1, RefreshInterval::MIN),
            (9999, RefreshInterval::MAX),
        ] {
            let opts = options(path.clone(), None).with_refresh_override_secs(override_secs);

            let resolved = EffectiveConfig::resolve(&opts);

            assert_eq!(
                resolved.refresh_interval, expected,
                "override {override_secs} should clamp to {expected:?}"
            );
            let error = resolved
                .current_error
                .expect("out-of-range refresh override should surface an error");
            assert!(
                error.contains(&override_secs.to_string()),
                "error should mention {override_secs}: {error}"
            );
        }
    }

    #[test]
    fn valid_theme_override_takes_precedence_over_config_file_without_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"theme": "nord"}"#);
        let opts = options(path, None).with_theme_override("DRACULA".to_owned());

        let resolved = EffectiveConfig::resolve(&opts);

        assert_eq!(resolved.theme.id, "dracula");
        assert!(
            resolved.current_error.is_none(),
            "{:?}",
            resolved.current_error
        );
    }

    #[test]
    fn unknown_theme_override_preserves_config_theme_and_reports_error() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"theme": "nord"}"#);
        let opts = options(path, None).with_theme_override("drakula".to_owned());

        let resolved = EffectiveConfig::resolve(&opts);

        assert_eq!(
            resolved.theme.id, "nord",
            "unknown --theme must preserve the configured theme instead of clobbering it"
        );
        let error = resolved
            .current_error
            .expect("unknown --theme should surface an error");
        assert!(
            error.contains("unknown theme `drakula`"),
            "error should report unknown theme: {error}"
        );
    }

    #[test]
    fn unknown_theme_override_sanitizes_terminal_escape_sequences() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"theme": "nord"}"#);
        let opts = options(path, None)
            .with_theme_override("\x1b]52;c;SGVsbG8=\x07\x1b[31mdrakula\r\n".to_owned());

        let resolved = EffectiveConfig::resolve(&opts);

        assert_eq!(resolved.theme.id, "nord");
        let error = resolved
            .current_error
            .expect("unknown --theme with escapes should surface an error");
        assert!(
            !error.chars().any(char::is_control),
            "control characters survived sanitization: {error:?}"
        );
        assert!(
            !error.contains("SGVsbG8="),
            "OSC 52 payload survived sanitization: {error:?}"
        );
        assert!(
            !error.contains("[31m"),
            "CSI payload survived sanitization: {error:?}"
        );
        assert!(
            error.contains("unknown theme `drakula"),
            "sanitized theme name missing from error: {error}"
        );
    }

    #[test]
    fn blank_url_override_reports_error_instead_of_silently_shadowing_stored_url() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"server_url": "http://192.168.1.201"}"#);

        for blank in ["", "   "] {
            let resolved = EffectiveConfig::resolve(&options(path.clone(), Some(blank)));

            assert!(
                resolved.configured_url.is_none(),
                "blank --url {blank:?} must not fall back to stored URL silently"
            );
            let error = resolved
                .current_error
                .expect("blank --url override must surface an error");
            assert!(
                error.to_lowercase().contains("url") || error.to_lowercase().contains("empty host"),
                "unexpected error for blank --url {blank:?}: {error}"
            );
        }
    }

    #[test]
    fn unterminated_osc_in_config_preserves_subsequent_cli_diagnostics() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(
            temp_dir.path(),
            r#"{"server_url": "ftp://\u001b]52;c;unterminated"}"#,
        );
        let opts = options(path, Some("not a url"))
            .with_refresh_override_secs(1)
            .with_theme_override("drakula".to_owned());

        let resolved = EffectiveConfig::resolve(&opts);

        let error = resolved
            .current_error
            .expect("all startup problems should be reported");
        assert!(!error.chars().any(char::is_control), "{error:?}");
        assert!(!error.contains("unterminated"), "{error:?}");
        assert!(
            error.contains("not a url") || error.to_lowercase().contains("url"),
            "subsequent --url diagnostic was swallowed: {error}"
        );
        assert!(
            error.contains("refresh interval") || error.contains("1s"),
            "subsequent --refresh diagnostic was swallowed: {error}"
        );
        assert!(
            error.contains("unknown theme `drakula`"),
            "subsequent --theme diagnostic was swallowed: {error}"
        );
    }

    #[test]
    fn unknown_theme_override_redacts_embedded_credentials() {
        let temp_dir = tempfile::tempdir().unwrap();
        let path = config_file(temp_dir.path(), r#"{"theme": "nord"}"#);
        let opts =
            options(path, None).with_theme_override("http://user:secret@192.168.1.201".to_owned());

        let resolved = EffectiveConfig::resolve(&opts);

        assert_eq!(resolved.theme.id, "nord");
        let error = resolved
            .current_error
            .expect("unknown --theme should surface an error");
        assert!(!error.contains("secret"), "error leaked password: {error}");
        assert!(
            error.contains("***@192.168.1.201"),
            "error missing redacted host: {error}"
        );
        assert!(error.contains("unknown theme"), "{error}");
    }
}
