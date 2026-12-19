//! Archive staging, SHA-256 digest verification, extracted payload checks, and
//! failed-staging cleanup tests for `scripts/release-dry-run.sh`.

use std::{env, fs, path::Path};

use tempfile::tempdir;

use crate::helpers::{
    AMD64_TARGET, ARM64_TARGET, BIN_NAME, FIXTURE_BINARY_BYTES, archive_entries, assert_success,
    checksum_entries, extract_archive, package_version, path_str, release_dry_run, repo_root,
    verify_checksums_file, write_executable_fixture, write_failing_stub,
};

#[test]
fn release_dry_run_stages_amd64_archive_and_checksums() {
    assert_staged_archive_and_checksums(AMD64_TARGET, "dist");
}

#[test]
fn release_dry_run_stages_arm64_archive_and_checksums() {
    assert_staged_archive_and_checksums(ARM64_TARGET, "dist");
}

#[test]
fn colon_containing_output_dir_stages_archive_and_checksums() {
    assert_staged_archive_and_checksums(AMD64_TARGET, "dist:colon");
}

fn assert_staged_archive_and_checksums(target: &str, output_subdir: &str) {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join(output_subdir);
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&output_dir),
            "--target",
            target,
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_success(&output);

    let version = package_version();
    let artifact_name = format!("{BIN_NAME}-v{version}-{target}.tar.gz");
    let artifact_path = output_dir.join(&artifact_name);
    let checksums_path = output_dir.join("SHA256SUMS");

    assert!(
        artifact_path.is_file(),
        "expected release artifact at {}",
        artifact_path.display()
    );
    assert!(
        checksums_path.is_file(),
        "expected checksum manifest at {}",
        checksums_path.display()
    );

    let entries = archive_entries(&artifact_path);
    assert_eq!(
        entries.len(),
        2,
        "archive should contain only binary and LICENSE; entries: {entries:?}"
    );
    assert!(
        entries.iter().any(|entry| entry == BIN_NAME),
        "archive should contain {BIN_NAME}; entries: {entries:?}"
    );
    assert!(
        entries.iter().any(|entry| entry == "LICENSE"),
        "archive should contain LICENSE; entries: {entries:?}"
    );

    assert_eq!(
        checksum_entries(&checksums_path),
        vec![artifact_name],
        "SHA256SUMS should cover exactly the staged release artifact"
    );
    verify_checksums_file(&output_dir);
    assert_extracted_payload(&artifact_path);
}

fn assert_extracted_payload(artifact_path: &Path) {
    let extract_dir = tempdir().expect("extract tempdir should be created");
    extract_archive(artifact_path, extract_dir.path());

    let extracted_bin = extract_dir.path().join(BIN_NAME);
    let extracted_license = extract_dir.path().join("LICENSE");

    assert_eq!(
        fs::read(&extracted_bin).expect("extracted binary should be readable"),
        FIXTURE_BINARY_BYTES,
        "extracted binary bytes should match staged fixture"
    );
    assert_eq!(
        fs::read(&extracted_license).expect("extracted LICENSE should be readable"),
        fs::read(repo_root().join("LICENSE")).expect("repo LICENSE should be readable"),
        "extracted LICENSE bytes should match repository LICENSE"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&extracted_bin)
            .expect("extracted binary metadata should be readable")
            .permissions()
            .mode();
        assert_ne!(
            mode & 0o111,
            0,
            "extracted binary should remain executable (mode: {mode:o})"
        );
    }
}

#[test]
fn failed_staging_leaves_output_dir_absent_or_empty() {
    for failing_tool in ["tar", "sha256sum"] {
        assert_failed_tool_keeps_output_dir_clean(failing_tool, false);
        assert_failed_tool_keeps_output_dir_clean(failing_tool, true);
    }
}

fn assert_failed_tool_keeps_output_dir_clean(failing_tool: &str, precreate_empty_dir: bool) {
    let tempdir = tempdir().expect("tempdir should be created");
    let stub_dir = tempdir.path().join("stub-bin");
    fs::create_dir(&stub_dir).unwrap();
    write_failing_stub(&stub_dir, failing_tool);
    if failing_tool == "sha256sum" {
        write_failing_stub(&stub_dir, "shasum");
    }

    let output_dir = tempdir.path().join("staged-out");
    if precreate_empty_dir {
        fs::create_dir(&output_dir).unwrap();
    }

    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let system_path = env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned());
    let combined_path = format!("{}:{system_path}", stub_dir.display());

    let output = release_dry_run()
        .env("PATH", &combined_path)
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&output_dir),
            "--target",
            AMD64_TARGET,
        ])
        .output()
        .expect("release dry-run script should execute");

    assert!(
        !output.status.success(),
        "staging should fail when {failing_tool} fails"
    );
    if precreate_empty_dir {
        let remaining: Vec<_> = fs::read_dir(&output_dir)
            .expect("precreated output dir should still exist")
            .collect();
        assert!(
            remaining.is_empty(),
            "failed {failing_tool} must leave precreated output dir empty; found {remaining:?}"
        );
    } else {
        assert!(
            !output_dir.exists(),
            "failed {failing_tool} must not leave behind created output dir"
        );
    }
}
