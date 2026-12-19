//! Grammar for the `:` command palette: a small `verb [args...]` language
//! modeled on obsctl-rs's `domain::parser` (tokenize on whitespace, match a
//! lowercased verb, validate the argument count/shape), adapted for this
//! CLI's needs — setting the device URL, refresh interval, and theme, opening
//! the full config editor or theme picker, saving, and quitting.

use crate::{
    device_url::redact_userinfo,
    refresh_interval::{ParseRefreshIntervalError, RefreshInterval},
    terminal_text::sanitize_terminal_text,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    SetUrl(String),
    SetRefresh(u64),
    SetTheme(String),
    OpenConfig,
    OpenThemes,
    Save,
    Quit,
}

/// Authoritative metadata for one command palette entry, shared between the
/// parser's verb set and the command reference table in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    pub usage: &'static str,
    pub verbs: &'static [&'static str],
    pub description: &'static str,
}

impl CommandSpec {
    /// Whether this command matches a case-insensitive prefix query against
    /// any accepted verb alias or its usage syntax.
    pub fn matches_prefix(&self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return true;
        }
        let lower = query.to_ascii_lowercase();
        self.verbs.iter().any(|verb| verb.starts_with(&lower))
            || self.usage.to_ascii_lowercase().starts_with(&lower)
    }
}

pub const COMMAND_SPECS: &[CommandSpec] = &[
    CommandSpec {
        usage: "url <URL>",
        verbs: &["url", "seturl"],
        description: "Connect to your local monitor",
    },
    CommandSpec {
        usage: "refresh <SECONDS>",
        verbs: &["refresh", "interval"],
        description: "Set the refresh interval (5–3600)",
    },
    CommandSpec {
        usage: "theme <ID>",
        verbs: &["theme"],
        description: "Apply a palette by its id",
    },
    CommandSpec {
        usage: "themes",
        verbs: &["themes"],
        description: "Browse and preview all themes",
    },
    CommandSpec {
        usage: "config",
        verbs: &["config", "settings"],
        description: "Edit device and preferences",
    },
    CommandSpec {
        usage: "save",
        verbs: &["save"],
        description: "Save current session settings",
    },
    CommandSpec {
        usage: "quit",
        verbs: &["quit", "q"],
        description: "Return to your terminal",
    },
];

/// Parse one submitted palette line. Returns a human-readable error (shown
/// to the user via `palette_message`) rather than failing silently.
pub fn parse(input: &str) -> Result<PaletteCommand, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("empty command".to_string());
    }

    let (verb, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((verb, rest)) => (verb, rest.trim()),
        None => (trimmed, ""),
    };
    let lower_verb = verb.to_ascii_lowercase();

    match lower_verb.as_str() {
        "url" | "seturl" => {
            if rest.is_empty() {
                Err("usage: url <URL>".to_string())
            } else {
                Ok(PaletteCommand::SetUrl(rest.to_string()))
            }
        }
        "refresh" | "interval" => {
            if rest.is_empty() {
                return Err("usage: refresh <SECONDS>".to_string());
            }
            rest.parse::<RefreshInterval>()
                .map(|interval| PaletteCommand::SetRefresh(interval.as_secs()))
                .map_err(|error| format_refresh_parse_error(rest, error))
        }
        "theme" => {
            if rest.is_empty() {
                Err("usage: theme <ID>".to_string())
            } else {
                Ok(PaletteCommand::SetTheme(rest.to_string()))
            }
        }
        "config" | "settings" => expect_no_args(&lower_verb, rest, PaletteCommand::OpenConfig),
        "themes" => expect_no_args(&lower_verb, rest, PaletteCommand::OpenThemes),
        "save" => expect_no_args(&lower_verb, rest, PaletteCommand::Save),
        "quit" | "q" => expect_no_args(&lower_verb, rest, PaletteCommand::Quit),
        other => Err(format!("unknown command: {}", sanitize_echoed_token(other))),
    }
}

fn expect_no_args(
    verb: &str,
    rest: &str,
    command: PaletteCommand,
) -> Result<PaletteCommand, String> {
    if rest.is_empty() {
        Ok(command)
    } else {
        let safe_rest = sanitize_echoed_token(rest);
        Err(format!("{verb} takes no arguments (got {safe_rest:?})"))
    }
}

/// Formats a [`ParseRefreshIntervalError`] for TUI surfaces, redacting any
/// embedded URL credentials and stripping terminal control sequences before
/// echoing the invalid input.
pub(crate) fn format_refresh_parse_error(raw: &str, error: ParseRefreshIntervalError) -> String {
    match error {
        ParseRefreshIntervalError::InvalidInteger { source, .. } => {
            ParseRefreshIntervalError::InvalidInteger {
                input: sanitize_echoed_token(raw),
                source,
            }
            .to_string()
        }
        ParseRefreshIntervalError::OutOfRange(out_of_range) => out_of_range.to_string(),
    }
}

/// Redacts embedded URL credentials before stripping terminal escapes so an
/// unterminated escape inside a password cannot swallow the `@` delimiter.
fn sanitize_echoed_token(token: &str) -> String {
    sanitize_terminal_text(&redact_userinfo(token)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_url_command() {
        assert_eq!(
            parse("url 192.168.1.201"),
            Ok(PaletteCommand::SetUrl("192.168.1.201".to_string()))
        );
        assert_eq!(
            parse("seturl http://192.168.1.201/"),
            Ok(PaletteCommand::SetUrl("http://192.168.1.201/".to_string()))
        );
    }

    #[test]
    fn url_requires_an_argument() {
        assert!(parse("url").is_err());
        assert!(parse("url   ").is_err());
    }

    #[test]
    fn parses_refresh_command() {
        assert_eq!(parse("refresh 60"), Ok(PaletteCommand::SetRefresh(60)));
        assert_eq!(parse("interval 30"), Ok(PaletteCommand::SetRefresh(30)));
    }

    #[test]
    fn refresh_rejects_non_numeric_and_out_of_range_arguments_with_bounds() {
        assert!(parse("refresh").is_err());

        let non_numeric = parse("refresh soon").expect_err("non-numeric refresh must fail");
        assert!(non_numeric.contains("soon"), "{non_numeric}");
        assert!(non_numeric.contains("between 5 and 3600"), "{non_numeric}");

        let too_low = parse("refresh 4").expect_err("below-min refresh must fail");
        assert!(too_low.contains("between 5 and 3600"), "{too_low}");
        assert!(too_low.contains("got 4"), "{too_low}");

        let too_high = parse("refresh 3601").expect_err("above-max refresh must fail");
        assert!(too_high.contains("between 5 and 3600"), "{too_high}");
        assert!(too_high.contains("got 3601"), "{too_high}");
    }

    #[test]
    fn parses_theme_command() {
        assert_eq!(
            parse("theme nord"),
            Ok(PaletteCommand::SetTheme("nord".to_string()))
        );
    }

    #[test]
    fn parses_zero_arg_commands() {
        assert_eq!(parse("config"), Ok(PaletteCommand::OpenConfig));
        assert_eq!(parse("settings"), Ok(PaletteCommand::OpenConfig));
        assert_eq!(parse("themes"), Ok(PaletteCommand::OpenThemes));
        assert_eq!(parse("save"), Ok(PaletteCommand::Save));
        assert_eq!(parse("quit"), Ok(PaletteCommand::Quit));
        assert_eq!(parse("q"), Ok(PaletteCommand::Quit));
    }

    #[test]
    fn rejects_unknown_verb() {
        assert!(parse("frobnicate").is_err());
    }

    #[test]
    fn rejects_empty_input() {
        assert!(parse("").is_err());
        assert!(parse("   ").is_err());
    }

    #[test]
    fn verbs_are_case_insensitive() {
        assert_eq!(parse("QUIT"), Ok(PaletteCommand::Quit));
        assert_eq!(
            parse("THEME dracula"),
            Ok(PaletteCommand::SetTheme("dracula".to_string()))
        );
    }

    #[test]
    fn zero_arg_verbs_reject_trailing_arguments() {
        for (input, verb, arg) in [
            ("config foo", "config", "foo"),
            ("settings bar", "settings", "bar"),
            ("themes nord", "themes", "nord"),
            ("save /tmp/other.json", "save", "/tmp/other.json"),
            ("quit foo", "quit", "foo"),
            ("q extra", "q", "extra"),
            ("QUIT now", "quit", "now"),
        ] {
            let error = parse(input).expect_err(&format!("{input:?} must be rejected"));
            assert!(error.contains(verb), "{input:?}: {error}");
            assert!(error.contains(arg), "{input:?}: {error}");
        }
    }

    #[test]
    fn command_specs_match_parser_and_refresh_bounds() {
        use crate::refresh_interval::{MAX_SECS, MIN_SECS};

        for spec in COMMAND_SPECS {
            assert!(!spec.verbs.is_empty(), "spec {:?} has no verbs", spec.usage);
            let sample_arg = match spec.verbs[0] {
                "url" => Some("192.168.1.201"),
                "refresh" => Some("30"),
                "theme" => Some("nord"),
                _ => None,
            };

            let build_input = |verb: &str| match sample_arg {
                Some(arg) => format!("{verb} {arg}"),
                None => verb.to_owned(),
            };

            let canonical = parse(&build_input(spec.verbs[0]))
                .unwrap_or_else(|err| panic!("canonical {:?} failed: {err}", spec.verbs[0]));
            for &alias in &spec.verbs[1..] {
                let parsed = parse(&build_input(alias))
                    .unwrap_or_else(|err| panic!("alias {alias:?} failed: {err}"));
                assert_eq!(parsed, canonical, "alias {alias:?} diverged from canonical");
            }
        }

        let refresh_spec = COMMAND_SPECS
            .iter()
            .find(|spec| spec.verbs.contains(&"refresh"))
            .expect("refresh spec must exist");
        let expected_bounds = format!("{MIN_SECS}–{MAX_SECS}");
        assert!(
            refresh_spec.description.contains(&expected_bounds),
            "refresh description {:?} out of sync with {expected_bounds}",
            refresh_spec.description
        );
    }

    #[test]
    fn command_spec_matches_prefix_handles_canonical_aliases_and_case() {
        let matching_usages = |query: &str| -> Vec<&'static str> {
            COMMAND_SPECS
                .iter()
                .filter(|spec| spec.matches_prefix(query))
                .map(|spec| spec.usage)
                .collect()
        };

        assert_eq!(matching_usages("").len(), COMMAND_SPECS.len());
        assert_eq!(matching_usages("   ").len(), COMMAND_SPECS.len());
        assert_eq!(matching_usages("setu"), vec!["url <URL>"]);
        assert_eq!(matching_usages("SETURL"), vec!["url <URL>"]);
        assert_eq!(matching_usages("int"), vec!["refresh <SECONDS>"]);
        assert_eq!(matching_usages("set"), vec!["url <URL>", "config"]);
        assert_eq!(matching_usages("themes"), vec!["themes"]);
        assert_eq!(matching_usages("q"), vec!["quit"]);
        assert!(matching_usages("unknown").is_empty());
    }

    #[test]
    fn parse_errors_redact_embedded_credentials_and_strip_terminal_escapes() {
        let unknown_url =
            parse("http://admin:hunter2@192.168.1.201").expect_err("bare URL verb must fail");
        assert!(!unknown_url.contains("hunter2"), "{unknown_url}");
        assert!(!unknown_url.contains("admin"), "{unknown_url}");
        assert!(
            unknown_url.contains("http://***@192.168.1.201"),
            "{unknown_url}"
        );

        let save_url = parse("save http://admin:hunter2@192.168.1.201")
            .expect_err("zero-arg command with URL must fail");
        assert!(!save_url.contains("hunter2"), "{save_url}");
        assert!(!save_url.contains("admin"), "{save_url}");
        assert!(save_url.contains("http://***@192.168.1.201"), "{save_url}");

        let refresh_url = parse("refresh http://admin:hunter2@192.168.1.201")
            .expect_err("credentialed URL as refresh must fail");
        assert!(!refresh_url.contains("hunter2"), "{refresh_url}");
        assert!(!refresh_url.contains("admin"), "{refresh_url}");
        assert!(
            refresh_url.contains("http://***@192.168.1.201"),
            "{refresh_url}"
        );

        for payload in [
            "\x1b]52;c;SGVsbG8=\x07\x1b[31mbogus\u{009b}1m",
            "save \x1b]52;c;SGVsbG8=\x07\x1b[31mextra\r\n",
            "refresh \x1b]52;c;SGVsbG8=\x07\u{009b}31mbad\x7f",
            "http://admin:hunter2\x1b]52;c;unterminated@192.168.1.201",
        ] {
            let error = parse(payload).expect_err(&format!("{payload:?} must fail"));
            assert!(!error.chars().any(char::is_control), "{error:?}");
            assert!(!error.contains("SGVsbG8="), "{error:?}");
            assert!(!error.contains("hunter2"), "{error:?}");
        }
    }
}
