use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use tempfile::{TempDir, tempdir};

const BIN_NAME: &str = "airgradient-cli";
const AMD64_TARGET: &str = "x86_64-unknown-linux-gnu";
const ARM64_TARGET: &str = "aarch64-unknown-linux-gnu";

#[test]
fn release_dry_run_stages_amd64_archive_and_checksums() {
    assert_release_dry_run_stages_targeted_archive_and_checksums(AMD64_TARGET);
}

#[test]
fn release_dry_run_stages_arm64_archive_and_checksums() {
    assert_release_dry_run_stages_targeted_archive_and_checksums(ARM64_TARGET);
}

fn assert_release_dry_run_stages_targeted_archive_and_checksums(target: &str) {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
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

    let archive_entries = archive_entries(&artifact_path);
    assert!(
        archive_entries.iter().any(|entry| entry == BIN_NAME),
        "archive should contain {BIN_NAME}; entries: {archive_entries:?}"
    );
    assert!(
        archive_entries.iter().any(|entry| entry == "LICENSE"),
        "archive should contain LICENSE; entries: {archive_entries:?}"
    );

    let checksum_entries = checksum_entries(&checksums_path);
    assert_eq!(
        checksum_entries,
        vec![artifact_name],
        "SHA256SUMS should cover exactly the staged release artifact"
    );
    for entry in checksum_entries {
        assert!(
            output_dir.join(&entry).is_file(),
            "checksum entry should point to a staged artifact: {entry}"
        );
    }
}

#[test]
fn skip_build_reports_missing_binary_explicitly() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    let missing_binary = tempdir.path().join(BIN_NAME);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&missing_binary),
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert!(
        !output.status.success(),
        "script should fail for a missing skip-build binary"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("release dry run failed: missing binary for --skip-build"),
        "missing-binary error should be explicit; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains(path_str(&missing_binary)),
        "missing-binary error should include the requested path; stderr:\n{stderr}"
    );
}

#[test]
fn unsupported_non_linux_target_is_rejected_before_artifacts() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");

    let output = release_dry_run()
        .args([
            "--target",
            "x86_64-apple-darwin",
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: unsupported target 'x86_64-apple-darwin'",
    );
    assert!(
        !output_dir.exists(),
        "unsupported target should fail before creating output directory"
    );
}

#[test]
fn unsupported_linux_target_is_rejected_before_artifacts() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");

    let output = release_dry_run()
        .args([
            "--target",
            "x86_64-unknown-linux-musl",
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: unsupported target 'x86_64-unknown-linux-musl'",
    );
    assert!(
        !output_dir.exists(),
        "unsupported target should fail before creating output directory"
    );
}

#[test]
fn unsupported_target_is_rejected_under_skip_build_before_artifacts() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--target",
            "armv7-unknown-linux-gnueabihf",
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: unsupported target 'armv7-unknown-linux-gnueabihf'",
    );
    assert!(
        !output_dir.exists(),
        "unsupported skip-build target should fail before creating output directory"
    );
}

#[test]
fn stale_output_directory_is_refused() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    fs::create_dir(&output_dir).expect("output directory should be created");
    fs::write(
        output_dir.join("airgradient-cli-v0.0.0-x86_64-unknown-linux-gnu.tar.gz"),
        b"old artifact",
    )
    .expect("stale artifact should be written");

    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: output directory must be absent or empty before release dry run",
    );
    assert!(
        output_dir
            .join("airgradient-cli-v0.0.0-x86_64-unknown-linux-gnu.tar.gz")
            .is_file(),
        "stale artifact should remain untouched for explicit maintainer cleanup"
    );
}

#[test]
fn colon_containing_output_dir_stages_archive_and_checksums() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist:colon");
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
            AMD64_TARGET,
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_success(&output);

    let version = package_version();
    let artifact_name = format!("{BIN_NAME}-v{version}-{AMD64_TARGET}.tar.gz");
    let artifact_path = output_dir.join(&artifact_name);
    let checksums_path = output_dir.join("SHA256SUMS");

    assert!(
        artifact_path.is_file(),
        "archive should be created in colon dir"
    );
    assert_eq!(checksum_entries(&checksums_path), vec![artifact_name]);
    let entries = archive_entries(&artifact_path);
    assert!(entries.iter().any(|entry| entry == BIN_NAME));
    assert!(entries.iter().any(|entry| entry == "LICENSE"));
}

#[test]
fn hyphen_prefixed_non_empty_output_dir_is_refused_and_empty_one_succeeds() {
    let (fake_repo, script_copy) = stage_fake_repo();

    let binary_path = fake_repo.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    // `-name` is a real GNU `find` predicate, so without `./` or absolute-path
    // normalization `find "-name" ...` fails and bypasses the non-empty guard.
    let stale_dir = fake_repo.path().join("-name");
    fs::create_dir(&stale_dir).unwrap();
    let stale_file = stale_dir.join("old.tar.gz");
    fs::write(&stale_file, b"stale").unwrap();

    let refused = Command::new("bash")
        .arg(&script_copy)
        .current_dir(fake_repo.path())
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            "-name",
        ])
        .output()
        .expect("release dry-run script should execute");
    assert_failure_contains(
        &refused,
        "release dry run failed: output directory must be absent or empty before release dry run: -name",
    );
    assert!(stale_file.is_file(), "stale file must remain untouched");

    // An empty `-`-prefixed directory should succeed cleanly.
    let empty_dir = fake_repo.path().join("-empty");
    fs::create_dir(&empty_dir).unwrap();
    let ok = Command::new("bash")
        .arg(&script_copy)
        .current_dir(fake_repo.path())
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            "-empty",
        ])
        .output()
        .expect("release dry-run script should execute");
    assert_success(&ok);
    assert!(empty_dir.join("SHA256SUMS").is_file());
}

#[cfg(unix)]
#[test]
fn symlink_to_non_empty_output_dir_is_refused() {
    use std::os::unix::fs::symlink;

    let tempdir = tempdir().expect("tempdir should be created");
    let real_dir = tempdir.path().join("real-dist");
    fs::create_dir(&real_dir).unwrap();
    let stale_file = real_dir.join("old.tar.gz");
    fs::write(&stale_file, b"stale").unwrap();

    let symlink_dir = tempdir.path().join("dist-link");
    symlink(&real_dir, &symlink_dir).unwrap();

    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&symlink_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: output directory must be absent or empty before release dry run",
    );
    assert!(stale_file.is_file(), "stale file must remain untouched");
    assert!(
        !real_dir.join("SHA256SUMS").exists(),
        "refused symlinked output dir must not be written into"
    );
}

#[cfg(unix)]
#[test]
fn symlink_to_empty_output_dir_succeeds_and_broken_symlink_is_refused() {
    use std::os::unix::fs::symlink;

    let tempdir = tempdir().expect("tempdir should be created");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let empty_target = tempdir.path().join("empty-target");
    fs::create_dir(&empty_target).unwrap();
    let empty_link = tempdir.path().join("empty-link");
    symlink(&empty_target, &empty_link).unwrap();

    let ok = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&empty_link),
        ])
        .output()
        .expect("release dry-run script should execute");
    assert_success(&ok);
    assert!(empty_target.join("SHA256SUMS").is_file());

    let broken_link = tempdir.path().join("broken-link");
    symlink(tempdir.path().join("missing-target"), &broken_link).unwrap();
    let refused = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&broken_link),
        ])
        .output()
        .expect("release dry-run script should execute");
    assert_failure_contains(
        &refused,
        "release dry run failed: output path exists but is not a directory",
    );
}

#[test]
fn relative_binary_and_output_dir_resolve_against_caller_cwd() {
    let caller_dir = tempdir().expect("caller tempdir should be created");
    let bin_subdir = caller_dir.path().join("bin");
    fs::create_dir(&bin_subdir).unwrap();
    write_executable_fixture(&bin_subdir.join(BIN_NAME));

    let output = Command::new("bash")
        .arg(repo_root().join("scripts/release-dry-run.sh"))
        .current_dir(caller_dir.path())
        .args([
            "--skip-build",
            "--binary",
            "bin/airgradient-cli",
            "--output-dir",
            "staged-out",
            "--target",
            AMD64_TARGET,
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_success(&output);
    let version = package_version();
    let artifact_name = format!("{BIN_NAME}-v{version}-{AMD64_TARGET}.tar.gz");
    let staged_dir = caller_dir.path().join("staged-out");
    assert!(
        staged_dir.join(&artifact_name).is_file(),
        "relative --output-dir should resolve against caller cwd"
    );
    assert!(staged_dir.join("SHA256SUMS").is_file());
    assert!(
        !repo_root().join("staged-out").exists(),
        "relative --output-dir must not be created inside repo root"
    );
}

#[test]
fn default_output_dir_stays_anchored_at_repo_root_when_invoked_from_outside() {
    let (fake_repo, script_copy) = stage_fake_repo();
    let caller_dir = tempdir().expect("caller tempdir should be created");
    write_executable_fixture(&caller_dir.path().join("local-bin"));

    let output = Command::new("bash")
        .arg(&script_copy)
        .current_dir(caller_dir.path())
        .args(["--skip-build", "--binary", "./local-bin"])
        .output()
        .expect("release dry-run script should execute");

    assert_success(&output);
    assert!(
        fake_repo.path().join("dist/SHA256SUMS").is_file(),
        "default dist output directory should remain anchored at repo root"
    );
    assert!(
        !caller_dir.path().join("dist").exists(),
        "default dist should not be created in caller cwd"
    );
}

#[cfg(unix)]
#[test]
fn skip_build_rejects_non_executable_binary_on_unix() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_non_executable_fixture(&binary_path);

    let output = release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(&binary_path),
            "--output-dir",
            path_str(&output_dir),
        ])
        .output()
        .expect("release dry-run script should execute");

    assert_failure_contains(
        &output,
        "release dry run failed: binary for --skip-build is not executable",
    );
    assert!(
        !output_dir.exists(),
        "non-executable skip-build binary should fail before creating output directory"
    );
}

fn stage_fake_repo() -> (TempDir, PathBuf) {
    let fake_repo = tempdir().expect("tempdir should be created");
    let scripts_dir = fake_repo.path().join("scripts");
    fs::create_dir(&scripts_dir).unwrap();
    let script_copy = scripts_dir.join("release-dry-run.sh");
    fs::copy(repo_root().join("scripts/release-dry-run.sh"), &script_copy).unwrap();
    fs::copy(
        repo_root().join("Cargo.toml"),
        fake_repo.path().join("Cargo.toml"),
    )
    .unwrap();
    fs::copy(
        repo_root().join("LICENSE"),
        fake_repo.path().join("LICENSE"),
    )
    .unwrap();
    (fake_repo, script_copy)
}

fn release_dry_run() -> Command {
    let mut command = Command::new("bash");
    command
        .arg(repo_root().join("scripts/release-dry-run.sh"))
        .current_dir(repo_root());
    command
}

fn write_executable_fixture(path: &Path) {
    fs::write(path, b"#!/usr/bin/env sh\nexit 0\n").expect("fixture binary should be written");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(path)
            .expect("fixture metadata should be readable")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).expect("fixture binary should be executable");
    }
}

#[cfg(unix)]
fn write_non_executable_fixture(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::write(path, b"#!/usr/bin/env sh\nexit 0\n").expect("fixture binary should be written");
    let mut permissions = fs::metadata(path)
        .expect("fixture metadata should be readable")
        .permissions();
    permissions.set_mode(0o644);
    fs::set_permissions(path, permissions).expect("fixture binary should not be executable");
}

fn package_version() -> String {
    let manifest =
        fs::read_to_string(repo_root().join("Cargo.toml")).expect("Cargo.toml should be readable");
    let mut in_package = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed == "[package]" {
            in_package = true;
            continue;
        }
        if in_package && trimmed.starts_with('[') {
            break;
        }
        if in_package && trimmed.starts_with("version") {
            return trimmed
                .split_once('=')
                .expect("version line should contain '='")
                .1
                .trim()
                .trim_matches('"')
                .to_owned();
        }
    }

    panic!("package version should be present in Cargo.toml");
}

fn archive_entries(artifact_path: &Path) -> Vec<String> {
    // Feed via stdin so GNU tar does not interpret `:` in `artifact_path` as a
    // remote host prefix.
    let archive = File::open(artifact_path).expect("archive should be readable");
    let output = Command::new("tar")
        .args(["-tz"])
        .stdin(Stdio::from(archive))
        .output()
        .expect("tar should list archive contents");
    assert_success(&output);

    String::from_utf8(output.stdout)
        .expect("tar output should be utf8")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn checksum_entries(checksums_path: &Path) -> Vec<String> {
    fs::read_to_string(checksums_path)
        .expect("SHA256SUMS should be readable")
        .lines()
        .map(|line| {
            line.split_whitespace()
                .nth(1)
                .unwrap_or_else(|| panic!("checksum line should include a path: {line}"))
                .to_owned()
        })
        .collect()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed with status {}; stdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_failure_contains(output: &Output, expected_stderr: &str) {
    assert!(
        !output.status.success(),
        "command should have failed; stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(expected_stderr),
        "stderr should contain {expected_stderr:?}; stderr:\n{stderr}"
    );
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
