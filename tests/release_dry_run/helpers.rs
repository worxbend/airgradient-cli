//! Shared fixture builders, archive inspection, and SHA-256 verification
//! helpers for `scripts/release-dry-run.sh` integration tests.

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use tempfile::{TempDir, tempdir};

pub const BIN_NAME: &str = "airgradient-cli";
pub const AMD64_TARGET: &str = "x86_64-unknown-linux-gnu";
pub const ARM64_TARGET: &str = "aarch64-unknown-linux-gnu";
pub const FIXTURE_BINARY_BYTES: &[u8] = b"#!/usr/bin/env sh\nexit 0\n";

pub fn stage_fake_repo() -> (TempDir, PathBuf) {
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

pub fn release_dry_run() -> Command {
    let mut command = Command::new("bash");
    command
        .arg(repo_root().join("scripts/release-dry-run.sh"))
        .current_dir(repo_root());
    command
}

pub fn run_skip_build(binary: &Path, output_dir: &Path) -> Output {
    release_dry_run()
        .args([
            "--skip-build",
            "--binary",
            path_str(binary),
            "--output-dir",
            path_str(output_dir),
        ])
        .output()
        .expect("release dry-run script should execute")
}

pub fn write_executable_fixture(path: &Path) {
    fs::write(path, FIXTURE_BINARY_BYTES).expect("fixture binary should be written");
    set_unix_mode(path, 0o755);
}

#[cfg(unix)]
pub fn write_non_executable_fixture(path: &Path) {
    fs::write(path, FIXTURE_BINARY_BYTES).expect("fixture binary should be written");
    set_unix_mode(path, 0o644);
}

pub fn write_failing_stub(dir: &Path, tool: &str) {
    let stub = dir.join(tool);
    fs::write(&stub, b"#!/usr/bin/env sh\nexit 1\n").expect("stub script should be written");
    set_unix_mode(&stub, 0o755);
}

#[cfg(unix)]
fn set_unix_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .expect("fixture metadata should be readable")
        .permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions).expect("fixture permissions should be set");
}

#[cfg(not(unix))]
fn set_unix_mode(_path: &Path, _mode: u32) {}

pub fn package_version() -> String {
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

pub fn archive_entries(artifact_path: &Path) -> Vec<String> {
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

pub fn extract_archive(artifact_path: &Path, dest: &Path) {
    // Feed via stdin so GNU tar does not interpret `:` in `artifact_path` as a
    // remote host prefix.
    let archive = File::open(artifact_path).expect("archive should be readable");
    let output = Command::new("tar")
        .args(["-xz", "-C", path_str(dest)])
        .stdin(Stdio::from(archive))
        .output()
        .expect("tar should extract archive contents");
    assert_success(&output);
}

pub fn checksum_entries(checksums_path: &Path) -> Vec<String> {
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

pub fn verify_checksums_file(output_dir: &Path) {
    let output = match Command::new("sha256sum")
        .args(["-c", "SHA256SUMS"])
        .current_dir(output_dir)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Command::new("shasum")
            .args(["-a", "256", "-c", "SHA256SUMS"])
            .current_dir(output_dir)
            .output()
            .expect("sha256sum or shasum should verify SHA256SUMS"),
        Err(err) => panic!("failed to run sha256sum: {err}"),
    };
    assert_success(&output);
}

pub fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed with status {}; stdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn assert_failure_contains(output: &Output, expected_stderr: &str) {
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

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
