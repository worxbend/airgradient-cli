//! Unit tests for CLI parsing, flag resolution, environment seams, help
//! documentation, and shared stderr error formatting.

mod commands;
mod fetch_history;
mod fetch_orchestration;
mod harness;
mod stdout;
mod waybar_fallback;

use std::{ffi::OsStr, path::PathBuf, time::Duration};

use clap::{CommandFactory, Parser};

use crate::{
    device::FetchSettings,
    device_url::DeviceUrl,
    output::waybar::{WaybarFormatError, WaybarTemplate},
};

use super::{
    Cli, CliError, ConfigCommand, StreamColorPolicy,
    env::{HistoryPaths, fetch_settings_from, no_color_env_from},
    resolve::{CliAction, FetchAction, OneShotFormat, TuiAction, resolve_action},
    write_error,
};

fn parse_cli(args: &[&str]) -> Cli {
    let mut argv = vec!["airgradient-cli"];
    argv.extend_from_slice(args);
    Cli::try_parse_from(argv).expect("test CLI args should parse")
}

#[test]
fn history_paths_opt_out_stops_recording_even_when_empty_value_while_keeping_read_path() {
    let path = PathBuf::from("/tmp/airgradient-cli/history.jsonl");

    assert_eq!(
        HistoryPaths::from_env(Some(path.clone()), None),
        HistoryPaths {
            read: Some(path.clone()),
            record: Some(path.clone()),
        }
    );
    assert_eq!(
        HistoryPaths::from_env(Some(path.clone()), Some(OsStr::new("1"))),
        HistoryPaths {
            read: Some(path.clone()),
            record: None,
        }
    );
    assert_eq!(
        HistoryPaths::from_env(Some(path.clone()), Some(OsStr::new(""))),
        HistoryPaths {
            read: Some(path),
            record: None,
        }
    );
    assert_eq!(
        HistoryPaths::from_env(None, None),
        HistoryPaths {
            read: None,
            record: None,
        }
    );
}

#[test]
fn no_color_env_follows_non_empty_convention_and_wires_into_stream_color_policy() {
    assert!(!no_color_env_from(None));
    assert!(!no_color_env_from(Some(OsStr::new(""))));
    assert!(no_color_env_from(Some(OsStr::new("1"))));
    assert!(no_color_env_from(Some(OsStr::new("0"))));
    assert!(no_color_env_from(Some(OsStr::new("true"))));

    // Color is enabled only when `--no-color` is absent, the stream is a TTY,
    // and `NO_COLOR` is unset/empty.
    assert!(
        StreamColorPolicy {
            no_color_flag: false,
            stream_is_tty: true,
            no_color_env: false,
        }
        .is_enabled()
    );
    assert!(
        !StreamColorPolicy {
            no_color_flag: true,
            stream_is_tty: true,
            no_color_env: false,
        }
        .is_enabled()
    );
    assert!(
        !StreamColorPolicy {
            no_color_flag: false,
            stream_is_tty: false,
            no_color_env: false,
        }
        .is_enabled()
    );
    assert!(
        !StreamColorPolicy {
            no_color_flag: false,
            stream_is_tty: true,
            no_color_env: true,
        }
        .is_enabled()
    );
}

#[test]
fn fetch_settings_from_parses_default_valid_and_invalid_overrides() {
    assert_eq!(
        fetch_settings_from(None).expect("unset override should use default"),
        FetchSettings::default()
    );
    assert_eq!(
        fetch_settings_from(Some(OsStr::new("250"))).expect("numeric override should parse"),
        FetchSettings::new(Duration::from_millis(250))
    );

    for invalid in ["", "0", "abc", "-10"] {
        let err = fetch_settings_from(Some(OsStr::new(invalid)))
            .expect_err("invalid timeout should fail");
        assert!(
            matches!(err, CliError::InvalidFetchTimeoutOverride { ref value, .. } if value == invalid),
            "input={invalid:?}, got {err:?}"
        );
        let message = err.to_string();
        assert!(
            message.contains("invalid fetch timeout override"),
            "{message}"
        );
        assert!(
            message.contains("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS"),
            "{message}"
        );
        assert!(
            message.contains("(expected a positive integer number of milliseconds)"),
            "{message}"
        );
    }
}

#[cfg(unix)]
#[test]
fn fetch_settings_from_rejects_non_utf8_override() {
    use std::os::unix::ffi::OsStrExt;

    let raw = OsStr::from_bytes(b"250\xff");
    let err = fetch_settings_from(Some(raw)).expect_err("non-UTF-8 timeout should fail");
    assert!(
        matches!(err, CliError::NonUtf8FetchTimeoutOverride { .. }),
        "{err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("invalid fetch timeout override"),
        "{message}"
    );
    assert!(
        message.contains("AIRGRADIENT_CLI_FETCH_TIMEOUT_MS"),
        "{message}"
    );
    assert!(
        message.contains("(expected a positive integer number of milliseconds)"),
        "{message}"
    );
}

#[test]
fn verbose_flag_is_global_across_subcommands() {
    assert_eq!(parse_cli(&["fetch", "-v"]).verbose, 1);
    assert_eq!(parse_cli(&["fetch", "-vv"]).verbose, 2);
    assert_eq!(parse_cli(&["fetch", "-v", "-v"]).verbose, 2);
    assert_eq!(parse_cli(&["-vv", "fetch"]).verbose, 2);
    assert_eq!(parse_cli(&["config", "show", "-v"]).verbose, 1);
    assert_eq!(parse_cli(&["config", "show", "-vv"]).verbose, 2);
    assert_eq!(parse_cli(&["themes", "-v"]).verbose, 1);
}

#[test]
fn help_documents_all_cli_options_and_subcommands() {
    Cli::command().debug_assert();
    let mut cmd = Cli::command();

    let top_help = cmd.render_help().to_string();
    for phrase in [
        "Device URL for this run",
        "TUI refresh interval",
        "TUI theme id",
        "Path to the shared config file",
        "Emit JSON",
        "Waybar JSON",
        "Disable ANSI color",
        "Increase diagnostic verbosity",
        "Open the live interactive TUI dashboard",
        "Inspect or update the shared config file",
        "Fetch current readings once",
        "List built-in TUI theme ids",
    ] {
        assert!(
            top_help.contains(phrase),
            "top-level --help missing {phrase:?}:\n{top_help}"
        );
    }

    let config_help = cmd
        .find_subcommand_mut("config")
        .expect("config subcommand")
        .render_help()
        .to_string();
    for phrase in [
        "Print the resolved config file path",
        "Print the effective config as JSON",
        "Save a device base URL",
        "Save a TUI refresh interval",
        "Save a TUI theme id",
    ] {
        assert!(
            config_help.contains(phrase),
            "config --help missing {phrase:?}:\n{config_help}"
        );
    }
}

#[test]
fn resolve_action_builds_typed_actions_for_valid_invocations() {
    assert_eq!(
        resolve_action(parse_cli(&[])).expect("default fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Text { no_color: false },
            verbose: 0,
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["--no-color", "--url", "192.168.1.10"]))
            .expect("text fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: Some("192.168.1.10".to_owned()),
            config_path: None,
            format: OneShotFormat::Text { no_color: true },
            verbose: 0,
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["fetch", "--json", "-v"])).expect("json fetch should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Json,
            verbose: 1,
        })
    );

    let expected_template = WaybarTemplate::parse("{aqi}").expect("valid template");
    assert_eq!(
        resolve_action(parse_cli(&[
            "-vv",
            "--waybar",
            "--waybar-format",
            "{aqi}",
            "fetch",
            "--waybar-format",
            "{aqi}",
        ]))
        .expect("matching duplicate templates should resolve"),
        CliAction::Fetch(FetchAction {
            url_override: None,
            config_path: None,
            format: OneShotFormat::Waybar {
                template: Some(expected_template),
            },
            verbose: 2,
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&[
            "--tui",
            "--refresh",
            "15",
            "--url",
            "airgradient.local",
            "--theme",
            "nord",
        ]))
        .expect("tui action should resolve"),
        CliAction::Tui(TuiAction {
            config_path: None,
            url_override: Some("airgradient.local".to_owned()),
            refresh_override_secs: Some(15),
            theme_override: Some("nord".to_owned()),
        })
    );

    assert_eq!(
        resolve_action(parse_cli(&["config", "path"])).expect("config path should resolve"),
        CliAction::Config {
            command: ConfigCommand::Path,
            config_path: None,
        }
    );
    assert_eq!(
        resolve_action(parse_cli(&["themes"])).expect("themes should resolve"),
        CliAction::Themes
    );
}

#[test]
fn resolve_action_rejects_theme_outside_tui() {
    for args in [
        vec!["--theme", "nord"],
        vec!["--theme", "nord", "fetch"],
        vec!["--theme", "nord", "config", "show"],
        vec!["--theme", "nord", "themes"],
        vec!["--theme", "nord", "--waybar-format", "{bad}"],
    ] {
        assert!(
            matches!(
                resolve_action(parse_cli(&args)),
                Err(CliError::ThemeRequiresTui)
            ),
            "args={args:?}"
        );
    }
}

#[test]
fn resolve_action_checks_mode_and_subcommand_conflicts_before_parsing_waybar_format() {
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--tui",
            "--waybar",
            "--waybar-format",
            "{bad}"
        ])),
        Err(CliError::WaybarUnsupportedForTui)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--tui", "--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--tui", "fetch", "--waybar-format", "{bad}"])),
        Err(CliError::SubcommandUnsupportedWithTui)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{bad}",
            "config",
            "show",
        ])),
        Err(CliError::WaybarUnsupportedForConfig)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}", "config", "show"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{bad}",
            "themes",
        ])),
        Err(CliError::WaybarUnsupportedForThemes)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}", "themes"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--json",
            "--waybar",
            "--waybar-format",
            "{bad}",
        ])),
        Err(CliError::WaybarConflictsWithJson)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormatRequiresWaybar)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&[
            "--waybar",
            "--waybar-format",
            "{aqi}",
            "fetch",
            "--waybar-format",
            "{co2}",
        ])),
        Err(CliError::WaybarFormatConflict)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--waybar", "--waybar-format", "{bad}"])),
        Err(CliError::WaybarFormat(WaybarFormatError::UnknownPlaceholder(name))) if name == "bad"
    ));
}

#[test]
fn resolve_action_rejects_unsupported_url_config_and_consistent_json_waybar_conflicts() {
    assert!(matches!(
        resolve_action(parse_cli(&["--url", "192.168.1.201", "config", "show"])),
        Err(CliError::UrlUnsupportedForConfig)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--url", "192.168.1.201", "themes"])),
        Err(CliError::UrlUnsupportedForThemes)
    ));
    assert!(matches!(
        resolve_action(parse_cli(&["--config", "/tmp/c.json", "themes"])),
        Err(CliError::ConfigUnsupportedForThemes)
    ));

    // `--no-color` remains valid on non-fetch commands because it controls
    // stderr verbose tracing ANSI output as well.
    assert_eq!(
        resolve_action(parse_cli(&["--no-color", "config", "path"]))
            .expect("--no-color should be allowed on config"),
        CliAction::Config {
            command: ConfigCommand::Path,
            config_path: None,
        }
    );
    assert_eq!(
        resolve_action(parse_cli(&["--no-color", "themes"]))
            .expect("--no-color should be allowed on themes"),
        CliAction::Themes
    );

    // `--json --waybar` reports the direct conflict consistently across modes.
    for args in [
        vec!["--tui", "--json", "--waybar"],
        vec!["--json", "--waybar", "config", "show"],
        vec!["--json", "--waybar", "themes"],
        vec!["--json", "--waybar"],
    ] {
        assert!(
            matches!(
                resolve_action(parse_cli(&args)),
                Err(CliError::WaybarConflictsWithJson)
            ),
            "args={args:?}"
        );
    }
}

#[test]
fn write_error_formats_verbosity_levels_and_sanitizes_control_sequences() {
    let error = CliError::DeviceUrl(
        DeviceUrl::parse("http://\x1b]52;c;SGVsbG8=\x07[::1").expect_err("invalid url"),
    );

    let render = |verbose| {
        let mut buf = Vec::new();
        write_error(&mut buf, &error, verbose).expect("write to Vec succeeds");
        String::from_utf8(buf).expect("valid utf8")
    };

    let quiet = render(0);
    assert!(quiet.starts_with("error: invalid device URL"), "{quiet}");
    assert!(!quiet.contains("caused by:"), "{quiet}");
    assert!(!quiet.contains("debug:"), "{quiet}");
    assert!(!quiet.contains('\x1b') && !quiet.contains("SGVsbG8="));

    let verbose = render(1);
    assert!(verbose.contains("caused by:\n  1:"), "{verbose}");
    assert!(!verbose.contains("debug:"), "{verbose}");
    assert!(!verbose.contains('\x1b'));

    let very_verbose = render(2);
    assert!(very_verbose.contains("caused by:\n  1:"), "{very_verbose}");
    assert!(very_verbose.contains("debug: DeviceUrl("), "{very_verbose}");
    assert!(!very_verbose.contains('\x1b'));
}
