//! Release installation, version/API resolution, environment overrides,
//! `PATH`/rc updates, and downloader fallback tests for `scripts/install.sh`.

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

use crate::harness::{
    BIN_NAME, InstallHarness, STUB_BINARY_SCRIPT, TAG, VERSION_NO_V, assert_success, asset_name,
    path_str,
};

fn assert_rc_has_single_export(home: &std::path::Path, rc: &str, expected_export: &str) {
    let contents = fs::read_to_string(home.join(rc)).expect("rc file should exist");
    assert_eq!(
        contents
            .matches("# added by airgradient-cli's install.sh")
            .count(),
        1,
        "{rc} should contain one installer block:\n{contents}"
    );
    assert!(
        contents.contains(expected_export),
        "{rc} missing {expected_export:?}:\n{contents}"
    );
}

#[test]
fn installs_valid_release_and_updates_shell_rc_idempotently() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join(".local/bin");

    assert_success(&harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]));

    let installed = install_dir.join(BIN_NAME);
    assert!(installed.is_file(), "binary should be installed");
    assert_eq!(
        fs::metadata(&installed).unwrap().permissions().mode() & 0o111,
        0o111,
        "installed binary should be executable"
    );

    let expected_asset = asset_name(TAG);
    let curl_log = harness.read_curl_log();
    assert!(
        curl_log.contains(&format!(
            "--proto =https --tlsv1.2 -fsSL https://github.com/worxbend/airgradient-cli/releases/download/{TAG}/{expected_asset}"
        )),
        "unexpected curl log:\n{curl_log}"
    );
    assert!(
        curl_log.contains(&format!(
            "https://github.com/worxbend/airgradient-cli/releases/download/{TAG}/SHA256SUMS"
        )),
        "unexpected curl log:\n{curl_log}"
    );

    let expected_export = format!("export PATH='{}':\"$PATH\"", install_dir.display());
    for rc in [".bashrc", ".zshrc"] {
        assert_rc_has_single_export(&harness.home, rc, &expected_export);
    }

    // Repeated run with the same `--dir` must stay idempotent.
    assert_success(&harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]));
    for rc in [".bashrc", ".zshrc"] {
        assert_rc_has_single_export(&harness.home, rc, &expected_export);
    }
}

#[test]
fn normalizes_version_without_v_prefix_in_download_urls() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("custom-bin");

    let output = harness.run(&["--version", VERSION_NO_V, "--dir", path_str(&install_dir)]);
    assert_success(&output);
    assert!(install_dir.join(BIN_NAME).is_file());

    let expected_asset = asset_name(TAG);
    let curl_log = harness.read_curl_log();
    assert!(
        curl_log.contains(&format!(
            "https://github.com/worxbend/airgradient-cli/releases/download/{TAG}/{expected_asset}"
        )),
        "--version without v should normalize tag to {TAG}; curl log:\n{curl_log}"
    );
    assert!(
        !curl_log.contains(&format!("/releases/download/{VERSION_NO_V}/")),
        "unprefixed tag leaked into download URL:\n{curl_log}"
    );
}

#[test]
fn resolves_latest_tag_from_github_api() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("latest-bin");

    let output = harness.run(&["--dir", path_str(&install_dir)]);
    assert_success(&output);
    assert!(install_dir.join(BIN_NAME).is_file());

    let curl_log = harness.read_curl_log();
    assert!(
        curl_log.contains("https://api.github.com/repos/worxbend/airgradient-cli/releases/latest"),
        "expected GitHub releases/latest lookup; curl log:\n{curl_log}"
    );
}

#[test]
fn honors_version_and_dir_environment_overrides_and_cli_precedence() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let env_dir = harness.home.join("env-override-bin");

    let output = harness.run_in_with_env(
        &[],
        None,
        &[
            ("AIRGRADIENT_CLI_INSTALL_VERSION", VERSION_NO_V),
            ("AIRGRADIENT_CLI_INSTALL_DIR", path_str(&env_dir)),
        ],
    );
    assert_success(&output);
    assert!(env_dir.join(BIN_NAME).is_file());

    let curl_log = harness.read_curl_log();
    assert!(
        !curl_log.contains("releases/latest"),
        "AIRGRADIENT_CLI_INSTALL_VERSION should skip /releases/latest:\n{curl_log}"
    );
    assert!(
        curl_log.contains(&format!("/releases/download/{TAG}/{}", asset_name(TAG))),
        "env override should fetch normalized tag {TAG}:\n{curl_log}"
    );

    // Explicit CLI flags override both environment variables.
    let cli_dir = harness.home.join("cli-override-bin");
    let cli_override = harness.run_in_with_env(
        &["--version", TAG, "--dir", path_str(&cli_dir)],
        None,
        &[
            ("AIRGRADIENT_CLI_INSTALL_VERSION", "v9.9.9"),
            ("AIRGRADIENT_CLI_INSTALL_DIR", path_str(&env_dir)),
        ],
    );
    assert_success(&cli_override);
    assert!(cli_dir.join(BIN_NAME).is_file());
}

#[test]
fn leaves_shell_rc_files_untouched_when_install_dir_is_already_on_path() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let on_path_dir = harness.home.join("already-on-path");
    fs::create_dir_all(&on_path_dir).unwrap();

    let bashrc = harness.home.join(".bashrc");
    let zshrc = harness.home.join(".zshrc");
    let original_bashrc = "# existing bashrc\nexport EDITOR=vim\n";
    fs::write(&bashrc, original_bashrc).unwrap();

    let path_env = format!(
        "{}:{}:/usr/bin:/bin",
        harness.stub_bin.display(),
        on_path_dir.display()
    );
    let output = harness.run_in_with_env(
        &["--version", TAG, "--dir", path_str(&on_path_dir)],
        None,
        &[("PATH", &path_env)],
    );
    assert_success(&output);
    assert!(on_path_dir.join(BIN_NAME).is_file());
    assert_eq!(
        fs::read_to_string(&bashrc).unwrap(),
        original_bashrc,
        "~/.bashrc should remain untouched when install_dir is already on PATH"
    );
    assert!(
        !zshrc.exists(),
        "~/.zshrc should not be created when install_dir is already on PATH"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("PATH updated"),
        "stderr should not report PATH update:\n{stderr}"
    );
}

#[test]
fn escapes_shell_metacharacters_in_install_dir_without_executing_them() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let marker = harness.root.path().join("pwned");
    let tricky_dir = harness
        .home
        .join(format!("it's $(touch {}) ; $HOME", marker.display()));

    let first = harness.run(&["--version", TAG, "--dir", path_str(&tricky_dir)]);
    assert_success(&first);
    assert!(tricky_dir.join(BIN_NAME).is_file());

    let eval = Command::new("sh")
        .args(["-eu", "-c", ". \"$HOME/.bashrc\" && printf '%s' \"$PATH\""])
        .env("HOME", &harness.home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("shell should evaluate generated bashrc");
    assert_success(&eval);
    assert!(
        !marker.exists(),
        "shell metacharacters in install_dir must never be executed"
    );

    let evaluated_path = String::from_utf8(eval.stdout).expect("PATH is UTF-8");
    assert_eq!(
        evaluated_path,
        format!("{}:/usr/bin:/bin", tricky_dir.display())
    );

    let second = harness.run(&["--version", TAG, "--dir", path_str(&tricky_dir)]);
    assert_success(&second);
    let bashrc = fs::read_to_string(harness.home.join(".bashrc")).unwrap();
    assert_eq!(
        bashrc
            .matches("# added by airgradient-cli's install.sh")
            .count(),
        1
    );
}

#[test]
fn installs_cleanly_when_tmpdir_contains_colon() {
    let harness = InstallHarness::new();
    harness.stage_release_with_dot_slash_sums(TAG, STUB_BINARY_SCRIPT);
    let colon_tmp = harness.root.path().join("tmp:with:colon");
    fs::create_dir_all(&colon_tmp).unwrap();
    let install_dir = harness.home.join("colon-tmp-bin");

    let output = harness.run_in_with_env(
        &["--version", TAG, "--dir", path_str(&install_dir)],
        None,
        &[("TMPDIR", path_str(&colon_tmp))],
    );
    assert_success(&output);
    assert!(install_dir.join(BIN_NAME).is_file());
}

#[test]
fn canonicalizes_relative_install_dir_before_updating_shell_rc() {
    let harness = InstallHarness::new();
    harness.stage_release_with_dot_slash_sums(TAG, STUB_BINARY_SCRIPT);
    let work_dir = harness.root.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();

    let output = harness.run_in_with_env(
        &["--version", TAG, "--dir", "rel-bin"],
        Some(&work_dir),
        &[],
    );
    assert_success(&output);

    let canonical_dir = work_dir.join("rel-bin");
    assert!(canonical_dir.join(BIN_NAME).is_file());

    let expected_export = format!("export PATH='{}':\"$PATH\"", canonical_dir.display());
    for rc in [".bashrc", ".zshrc"] {
        let contents = fs::read_to_string(harness.home.join(rc)).expect("rc file should exist");
        assert!(contents.contains(&expected_export), "{rc}:\n{contents}");
        assert!(!contents.contains("export PATH='rel-bin'"));
    }
}

#[test]
fn wget_fallback_enforces_https_only_and_tls1_2() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("wget-bin");

    let (output, wget_log) =
        harness.run_with_wget_only(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert_success(&output);
    assert!(install_dir.join(BIN_NAME).is_file());
    assert!(
        wget_log.contains("--https-only --secure-protocol=TLSv1_2"),
        "wget fallback must enforce HTTPS-only and TLS 1.2+; log:\n{wget_log}"
    );
}

fn run_without_home(
    harness: &InstallHarness,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> std::process::Output {
    let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
    let mut command = Command::new("sh");
    command
        .arg(script)
        .args(args)
        .env_remove("HOME")
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", harness.stub_bin.display()),
        )
        .env("STUB_FIXTURES_DIR", &harness.fixtures)
        .env("STUB_CURL_LOG", &harness.curl_log)
        .env_remove("AIRGRADIENT_CLI_INSTALL_VERSION")
        .env_remove("AIRGRADIENT_CLI_INSTALL_DIR");
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.output().expect("install.sh should execute")
}

#[test]
fn help_succeeds_when_home_is_unset() {
    let harness = InstallHarness::new();
    let output = run_without_home(&harness, &["--help"], &[]);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Usage: install.sh"),
        "expected usage text on stdout; got:\n{stdout}"
    );
}

#[test]
fn installs_with_explicit_dir_or_env_dir_when_home_is_unset() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);

    let cli_dir = harness.root.path().join("no-home-cli-bin");
    let cli_output = run_without_home(
        &harness,
        &["--version", TAG, "--dir", path_str(&cli_dir)],
        &[],
    );
    assert_success(&cli_output);
    assert!(cli_dir.join(BIN_NAME).is_file());
    let expected_export = format!("export PATH='{}':\"$PATH\"", cli_dir.display());
    let stderr = String::from_utf8_lossy(&cli_output.stderr);
    assert!(
        stderr.contains(&expected_export),
        "expected manual PATH guidance on stderr when HOME is unset; got:\n{stderr}"
    );

    let env_dir = harness.root.path().join("no-home-env-bin");
    let env_output = run_without_home(
        &harness,
        &["--version", TAG],
        &[("AIRGRADIENT_CLI_INSTALL_DIR", path_str(&env_dir))],
    );
    assert_success(&env_output);
    assert!(env_dir.join(BIN_NAME).is_file());
}

#[test]
fn fails_with_exit_2_when_home_is_unset_or_empty_and_no_dir_given() {
    let harness = InstallHarness::new();

    for (label, extra_env) in [("unset HOME", &[][..]), ("empty HOME", &[("HOME", "")][..])] {
        let output = run_without_home(&harness, &["--version", TAG], extra_env);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{label} without --dir should exit 2; stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--dir") && stderr.contains("AIRGRADIENT_CLI_INSTALL_DIR"),
            "{label} error should explain how to specify install dir; stderr:\n{stderr}"
        );
    }

    assert!(
        !harness.curl_log.exists(),
        "missing HOME without --dir must fail before any network request"
    );
}
