//! Input validation, GitHub API payload rejection, SHA256SUMS verification,
//! and archive safety tests for `scripts/install.sh`.

use std::{fs, os::unix::fs::symlink, process::Command};

use crate::harness::{
    BIN_NAME, InstallHarness, STUB_BINARY_SCRIPT, TAG, assert_success, asset_name, path_str,
};

#[test]
fn rejects_tampered_archive_before_installing() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let archive_path = harness.download_dir(TAG).join(asset_name(TAG));
    let mut bytes = fs::read(&archive_path).expect("staged archive should exist");
    bytes.push(0xff);
    fs::write(&archive_path, bytes).expect("tampered archive should write");

    let install_dir = harness.home.join("tampered-bin");
    let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert!(
        !output.status.success(),
        "tampered archive must fail checksum verification"
    );
    assert!(
        !install_dir.join(BIN_NAME).exists(),
        "tampered archive must not be installed"
    );
}

#[test]
fn rejects_missing_substring_and_duplicate_checksum_entries() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let sums_path = harness.download_dir(TAG).join("SHA256SUMS");
    let valid_line = fs::read_to_string(&sums_path).expect("SHA256SUMS should exist");
    let install_dir = harness.home.join("bad-sums-bin");

    // 1. Substring-only entry (e.g. `.sig` suffix) must not satisfy verification.
    let sig_only = format!("{}.sig\n", valid_line.trim_end());
    fs::write(&sums_path, sig_only).unwrap();
    let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert!(
        !output.status.success(),
        "substring-matched SHA256SUMS entry must be rejected"
    );
    assert!(!install_dir.join(BIN_NAME).exists());

    // 2. Empty SHA256SUMS must fail explicitly.
    fs::write(&sums_path, "").unwrap();
    let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert!(
        !output.status.success(),
        "empty SHA256SUMS must be rejected"
    );
    assert!(!install_dir.join(BIN_NAME).exists());

    // 3. Duplicate matching lines must be rejected.
    fs::write(&sums_path, format!("{valid_line}{valid_line}")).unwrap();
    let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert!(
        !output.status.success(),
        "duplicate SHA256SUMS entries must be rejected"
    );
    assert!(!install_dir.join(BIN_NAME).exists());
}

#[test]
fn rejects_unsafe_version_and_install_dir_inputs_before_network() {
    let harness = InstallHarness::new();
    let safe_dir = harness.home.join("safe-bin");

    for bad_version in [
        "../v0.6.0",
        "v0.6.0/../../evil",
        "v0.6.0-rc..1",
        "v0.6.0\nfoo",
        "not-semver",
        "",
    ] {
        let output = harness.run(&["--version", bad_version, "--dir", path_str(&safe_dir)]);
        assert!(
            !output.status.success(),
            "unsafe version {bad_version:?} should be rejected"
        );
    }

    for bad_dir in ["", "/tmp/bad\ndir", "/tmp/bad\rdir", "/tmp/bad\x1b[31mdir"] {
        let output = harness.run(&["--version", TAG, "--dir", bad_dir]);
        assert!(
            !output.status.success(),
            "unsafe install_dir {bad_dir:?} should be rejected"
        );
    }

    assert!(
        !harness.curl_log.exists(),
        "invalid inputs must fail before any network request; log:\n{}",
        harness.read_curl_log()
    );
}

#[test]
fn installs_release_with_dot_slash_prefixed_sha256sums() {
    // `.github/workflows/release.yml` runs `sha256sum ./*.tar.gz`, emitting
    // `<hash>  ./<asset>`. Both text (`  ./`) and binary (` *./`) forms must
    // verify cleanly.
    let harness = InstallHarness::new();
    harness.stage_release_with_dot_slash_sums(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("dot-slash-bin");

    let text_mode = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert_success(&text_mode);
    assert!(install_dir.join(BIN_NAME).is_file());

    let sums_path = harness.download_dir(TAG).join("SHA256SUMS");
    let text_line = fs::read_to_string(&sums_path).unwrap();
    let binary_line = text_line.replacen("  ./", " *./", 1);
    assert_ne!(text_line, binary_line);
    fs::write(&sums_path, binary_line).unwrap();

    let binary_dir = harness.home.join("dot-slash-binary-mode-bin");
    let binary_mode = harness.run(&["--version", TAG, "--dir", path_str(&binary_dir)]);
    assert_success(&binary_mode);
    assert!(binary_dir.join(BIN_NAME).is_file());
}

#[test]
fn rejects_traversal_subdir_and_mixed_bare_dot_slash_duplicate_checksums() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let sums_path = harness.download_dir(TAG).join("SHA256SUMS");
    let bare_line = fs::read_to_string(&sums_path).expect("SHA256SUMS should exist");
    let asset = asset_name(TAG);
    let hash = bare_line
        .split_whitespace()
        .next()
        .expect("checksum line should start with hash");
    let install_dir = harness.home.join("bad-path-sums-bin");

    for (label, contents) in [
        ("parent traversal", format!("{hash}  ../{asset}\n")),
        ("subdirectory path", format!("{hash}  subdir/{asset}\n")),
        (
            "bare and ./ duplicate",
            format!("{hash}  {asset}\n{hash}  ./{asset}\n"),
        ),
    ] {
        fs::write(&sums_path, contents).unwrap();
        let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
        assert!(
            !output.status.success(),
            "{label} SHA256SUMS entry must be rejected"
        );
        assert!(
            !install_dir.join(BIN_NAME).exists(),
            "{label} must not install binary"
        );
    }
}

#[test]
fn rejects_symlinked_binary_member_in_archive() {
    let harness = InstallHarness::new();
    let stage = harness.root.path().join("stage-symlink");
    let download_dir = harness.download_dir(TAG);
    fs::create_dir_all(&stage).unwrap();
    fs::create_dir_all(&download_dir).unwrap();
    symlink("/bin/sh", stage.join(BIN_NAME)).unwrap();

    let asset = asset_name(TAG);
    let archive_path = download_dir.join(&asset);
    let tar = Command::new("tar")
        .args([
            "-C",
            path_str(&stage),
            "-czf",
            path_str(&archive_path),
            BIN_NAME,
        ])
        .output()
        .expect("tar should build symlink fixture archive");
    assert_success(&tar);

    let sha = Command::new("sha256sum")
        .arg(format!("./{asset}"))
        .current_dir(&download_dir)
        .output()
        .expect("sha256sum should hash symlink fixture archive");
    assert_success(&sha);
    fs::write(download_dir.join("SHA256SUMS"), &sha.stdout).unwrap();

    let install_dir = harness.home.join("symlink-bin");
    let output = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert!(
        !output.status.success(),
        "archive containing a symlinked binary must be rejected"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expected regular file"),
        "expected regular-file error on stderr; got:\n{stderr}"
    );
    assert!(
        !install_dir.join(BIN_NAME).exists(),
        "symlinked archive member must not be installed"
    );
}

#[test]
fn rejects_malformed_or_tag_name_less_latest_release_payloads() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("bad-latest-bin");

    for (label, payload, expected_err) in [
        (
            "empty payload",
            "",
            "could not resolve the latest release tag",
        ),
        (
            "malformed json",
            "not-json",
            "could not resolve the latest release tag",
        ),
        (
            "missing tag_name",
            r#"{"name": "v0.6.0"}"#,
            "could not resolve the latest release tag",
        ),
        (
            "non-semver tag_name",
            r#"{"tag_name": "not-semver"}"#,
            "invalid version",
        ),
        (
            "traversal tag_name",
            r#"{"tag_name": "../v0.6.0"}"#,
            "invalid version",
        ),
    ] {
        harness.write_latest_json(payload);
        let output = harness.run(&["--dir", path_str(&install_dir)]);
        assert!(
            !output.status.success(),
            "{label} from /releases/latest must fail"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected_err),
            "{label}: expected stderr to contain {expected_err:?}, got:\n{stderr}"
        );
        assert!(
            !install_dir.join(BIN_NAME).exists(),
            "{label} must not install binary"
        );
    }
}

#[test]
fn resolves_latest_tag_from_minified_and_spaced_json() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);

    let minified =
        format!(r#"{{"id":1,"tag_name":"{TAG}","body":"example {{\"tag_name\":\"v9.9.9\"}}"}}"#);
    harness.write_latest_json(&minified);
    let minified_dir = harness.home.join("minified-latest-bin");
    let minified_out = harness.run(&["--dir", path_str(&minified_dir)]);
    assert_success(&minified_out);
    assert!(minified_dir.join(BIN_NAME).is_file());

    let spaced = format!(r#"{{"tag_name" : "{TAG}", "name" : "release"}}"#);
    harness.write_latest_json(&spaced);
    let spaced_dir = harness.home.join("spaced-latest-bin");
    let spaced_out = harness.run(&["--dir", path_str(&spaced_dir)]);
    assert_success(&spaced_out);
    assert!(spaced_dir.join(BIN_NAME).is_file());
}

#[test]
fn rejects_null_and_empty_latest_tag_name_without_leaking_payload() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join("null-or-empty-latest-bin");

    for (label, payload) in [
        (
            "null tag_name",
            r#"{"tag_name": null, "body": "SENSITIVE_PAYLOAD_MARKER"}"#,
        ),
        (
            "empty tag_name",
            r#"{"tag_name": "", "body": "SENSITIVE_PAYLOAD_MARKER"}"#,
        ),
    ] {
        harness.write_latest_json(payload);
        let output = harness.run(&["--dir", path_str(&install_dir)]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{label} should exit 1 (unresolved tag); stderr:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("could not resolve the latest release tag"),
            "{label}: expected unresolved-tag error; got:\n{stderr}"
        );
        assert!(
            !stderr.contains("SENSITIVE_PAYLOAD_MARKER"),
            "{label}: raw JSON payload leaked to stderr:\n{stderr}"
        );
        assert!(
            !install_dir.join(BIN_NAME).exists(),
            "{label} must not install binary"
        );
    }
}
