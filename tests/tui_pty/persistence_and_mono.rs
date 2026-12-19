//! Real-PTY config persistence and `--theme mono` TTY-safety tests.
//!
//! Verifies end-to-end persistence for the command palette, ConfigEditor
//! inline editing, and ThemeSettings `Enter` apply, plus zero RGB/PUA/block/
//! braille output under `--theme mono` across screens and floating overlays.

use std::{fs, time::Duration};

use airgradient_cli::{device_url::DeviceUrl, tui::theme};
use tempfile::tempdir;

use crate::{
    EXIT_TIMEOUT, READY_TIMEOUT, assert_pty_run_exited_cleanly,
    common::{
        http_server::{ServerResponse, TestServer},
        pty::{PtyRunResult, PtyTui, find_subslice},
    },
    path_str, send_and_expect, wait_for_alt_screen,
};

#[test]
fn mono_theme_emits_no_rgb_sgr_or_non_tty_glyphs_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = [
        "--config",
        path_str(&config_path),
        "--tui",
        "--theme",
        "mono",
    ];
    let result = match PtyTui::spawn_or_skip(&args, "starting --theme mono PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Air Quality", READY_TIMEOUT),
                "mono TUI did not render dashboard"
            );
            send_and_expect(&mut tui, b"h", b"Recorded readings", "mono history view");
            send_and_expect(
                &mut tui,
                b"q",
                b"Air Quality",
                "mono dashboard after history",
            );
            send_and_expect(&mut tui, b"c", b"> Server URL", "mono config editor");
            send_and_expect(
                &mut tui,
                b"q",
                b"Air Quality",
                "mono dashboard after config",
            );
            send_and_expect(
                &mut tui,
                b":",
                b"COMMAND / Type a command",
                "mono command palette overlay",
            );
            send_and_expect(
                &mut tui,
                b"refresh 60\r",
                b"refresh interval set: 60s",
                "mono command palette feedback",
            );
            send_and_expect(&mut tui, b" ", b"<space> / COMMANDS", "mono leader overlay");
            send_and_expect(
                &mut tui,
                b"h",
                b"Recorded readings",
                "mono history opened via leader overlay",
            );
            send_and_expect(
                &mut tui,
                b"q",
                b"Air Quality",
                "mono dashboard after closing leader-opened history",
            );
            tui.press_q();
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if let Some((output, bounds)) = assert_pty_run_exited_cleanly(result) {
        let alt_bytes = &output[bounds.enter..bounds.leave];
        for rgb_sgr in [b"\x1b[38;2;".as_slice(), b"\x1b[48;2;".as_slice()] {
            assert!(
                find_subslice(alt_bytes, rgb_sgr).is_none(),
                "--theme mono leaked 24-bit RGB SGR sequence {:?}",
                String::from_utf8_lossy(rgb_sgr)
            );
        }
        let alt_text = String::from_utf8_lossy(alt_bytes);
        for ch in alt_text.chars() {
            assert!(
                !matches!(
                    ch,
                    '\u{e000}'..='\u{f8ff}'
                        | '\u{f0000}'..='\u{fffff}'
                        | '\u{100000}'..='\u{10ffff}'
                        | '\u{2580}'..='\u{259f}'
                        | '\u{2800}'..='\u{28ff}'
                ),
                "--theme mono leaked non-TTY glyph {ch:?} (U+{:04X}) in PTY output",
                ch as u32
            );
        }
    }
}

#[test]
fn palette_refresh_command_persists_interval_to_config_in_pty() {
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];
    let result = match PtyTui::spawn_or_skip(&args, "starting palette persistence PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            send_and_expect(
                &mut tui,
                b":",
                b"COMMAND / Type a command",
                "command palette",
            );
            send_and_expect(
                &mut tui,
                b"refresh 45\r",
                b"refresh interval set: 45s",
                "palette refresh confirmation",
            );
            tui.press_q();
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if assert_pty_run_exited_cleanly(result).is_some() {
        let raw = fs::read_to_string(&config_path)
            .expect("palette :refresh 45 should persist config.json on disk");
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).expect("persisted config should be valid JSON");
        assert_eq!(
            parsed["refresh_interval_secs"], 45,
            "unexpected config:\n{raw}"
        );
    }
}

#[test]
fn config_editor_inline_edit_and_save_persists_to_config_in_pty() {
    let server = TestServer::start(ServerResponse::Success).expect("local server should start");
    let server_uri = server.uri();
    let expected_url = DeviceUrl::parse(&server_uri)
        .expect("server URI should parse")
        .to_string();
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];

    let result = match PtyTui::spawn_or_skip(&args, "starting config editor persistence PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Air Quality", READY_TIMEOUT),
                "TUI did not render dashboard before opening config editor"
            );
            send_and_expect(&mut tui, b"c", b"> Server URL", "config editor");
            send_and_expect(&mut tui, b"\r", b"cancel edit", "Server URL inline edit");
            let url_submit = format!("{server_uri}\r");
            send_and_expect(
                &mut tui,
                url_submit.as_bytes(),
                b"edit/toggle",
                "Server URL edit commit",
            );
            send_and_expect(
                &mut tui,
                b"j",
                b"> Refresh interval",
                "refresh row selection",
            );
            send_and_expect(&mut tui, b"\r", b"cancel edit", "refresh inline edit");
            // Ctrl-U clears the default `30` buffer before entering `45`.
            send_and_expect(&mut tui, b"\x1545\r", b"edit/toggle", "refresh edit commit");
            send_and_expect(&mut tui, b"G", b"> [ Save & Close ]", "Save & Close row");
            send_and_expect(
                &mut tui,
                b"\r",
                b"Air Quality",
                "dashboard after Save & Close",
            );
            assert!(
                server.wait_for_current_count(1, Duration::from_secs(4)),
                "saved URL did not trigger live fetch; observed paths: {:?}",
                server.paths()
            );
            assert!(
                tui.wait_for_output(b"612", Duration::from_secs(4)),
                "dashboard did not render reading after saving server URL"
            );
            tui.press_q();
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if assert_pty_run_exited_cleanly(result).is_some() {
        let raw = fs::read_to_string(&config_path)
            .expect("ConfigEditor Save & Close should persist config.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).expect("persisted config should be valid JSON");
        assert_eq!(
            parsed["server_url"], expected_url,
            "unexpected config:\n{raw}"
        );
        assert_eq!(
            parsed["refresh_interval_secs"], 45,
            "unexpected config:\n{raw}"
        );
    }
}

#[test]
fn theme_settings_enter_applies_and_persists_theme_in_pty() {
    let total = theme::ALL.len();
    let end_counter = format!(" {total} / {total} ");
    let expected_theme_id = theme::ALL.last().expect("theme list is non-empty").id;
    let tempdir = tempdir().expect("temp config dir should be created");
    let config_path = tempdir.path().join("config.json");
    let args = ["--config", path_str(&config_path), "--tui"];

    let result = match PtyTui::spawn_or_skip(&args, "starting theme persistence PTY test") {
        Ok(mut tui) => {
            wait_for_alt_screen(&mut tui);
            assert!(
                tui.wait_for_output(b"Air Quality", READY_TIMEOUT),
                "TUI did not render dashboard before opening theme settings"
            );
            send_and_expect(&mut tui, b"t", b"APPEARANCE", "theme settings");
            send_and_expect(&mut tui, b"G", end_counter.as_bytes(), "last theme row");
            send_and_expect(
                &mut tui,
                b"\r",
                b"Air Quality",
                "dashboard after applying theme",
            );
            tui.press_q();
            PtyRunResult::Completed(tui.wait_for_exit(EXIT_TIMEOUT))
        }
        Err(reason) => PtyRunResult::Skipped(reason),
    };

    if assert_pty_run_exited_cleanly(result).is_some() {
        let raw = fs::read_to_string(&config_path)
            .expect("ThemeSettings Enter should persist config.json");
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).expect("persisted config should be valid JSON");
        assert_eq!(
            parsed["theme"], expected_theme_id,
            "unexpected config:\n{raw}"
        );
    }
}
