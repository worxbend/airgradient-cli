//! CLI flag validation, `--help`, target rejection, output-directory guards,
//! relative-path resolution, and `CDPATH` tests for `scripts/release-dry-run.sh`.

use std::{fs, process::Command};

use tempfile::tempdir;

use crate::helpers::{
    AMD64_TARGET, BIN_NAME, assert_failure_contains, assert_success, package_version, path_str,
    release_dry_run, repo_root, run_skip_build, stage_fake_repo, verify_checksums_file,
    write_executable_fixture,
};

#[test]
fn help_flags_print_usage_and_exit_zero() {
    for flag in ["--help", "-h"] {
        let output = release_dry_run()
            .arg(flag)
            .output()
            .expect("release dry-run --help should execute");
        assert_success(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Usage: scripts/release-dry-run.sh"),
            "{flag} should print usage text; stdout:\n{stdout}"
        );
    }
}

#[test]
fn cli_flag_validation_rejects_invalid_invocations() {
    let tempdir = tempdir().expect("tempdir should be created");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);
    let bin_arg = path_str(&binary_path);

    let cases: &[(&[&str], &str)] = &[
        (&["--target"], "--target requires a value"),
        (&["--output-dir"], "--output-dir requires a value"),
        (&["--binary"], "--binary requires a value"),
        (&["--bogus"], "unexpected argument '--bogus'"),
        (&["--target", ""], "--target must not be empty"),
        (&["--output-dir", ""], "--output-dir must not be empty"),
        (&["--binary", bin_arg], "--binary requires --skip-build"),
        (&["--skip-build"], "--skip-build requires --binary <path>"),
    ];

    for (args, expected_err) in cases {
        let output = release_dry_run()
            .args(*args)
            .output()
            .expect("release dry-run script should execute");
        assert_failure_contains(
            &output,
            &format!("release dry run failed: unsupported invocation: {expected_err}"),
        );
    }
}

#[test]
fn unsupported_targets_are_rejected_before_artifacts() {
    let tempdir = tempdir().expect("tempdir should be created");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let cases: &[(&str, bool)] = &[
        ("x86_64-apple-darwin", false),
        ("x86_64-unknown-linux-musl", false),
        ("armv7-unknown-linux-gnueabihf", true),
    ];

    for (index, (target, skip_build)) in cases.iter().enumerate() {
        let output_dir = tempdir.path().join(format!("dist-{index}"));
        let mut command = release_dry_run();
        if *skip_build {
            command.args(["--skip-build", "--binary", path_str(&binary_path)]);
        }
        let output = command
            .args(["--target", target, "--output-dir", path_str(&output_dir)])
            .output()
            .expect("release dry-run script should execute");

        assert_failure_contains(
            &output,
            &format!("release dry run failed: unsupported target '{target}'"),
        );
        assert!(
            !output_dir.exists(),
            "unsupported target {target} should fail before creating output directory"
        );
    }
}

#[test]
fn skip_build_reports_missing_binary_explicitly() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    let missing_binary = tempdir.path().join(BIN_NAME);

    let output = run_skip_build(&missing_binary, &output_dir);
    assert_failure_contains(
        &output,
        "release dry run failed: missing binary for --skip-build",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(path_str(&missing_binary)),
        "missing-binary error should include requested path; stderr:\n{stderr}"
    );
    assert!(!output_dir.exists());
}

#[cfg(unix)]
#[test]
fn skip_build_rejects_non_executable_binary_on_unix() {
    use crate::helpers::write_non_executable_fixture;

    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_non_executable_fixture(&binary_path);

    let output = run_skip_build(&binary_path, &output_dir);
    assert_failure_contains(
        &output,
        "release dry run failed: binary for --skip-build is not executable",
    );
    assert!(!output_dir.exists());
}

#[test]
fn stale_output_directory_is_refused() {
    let tempdir = tempdir().expect("tempdir should be created");
    let output_dir = tempdir.path().join("dist");
    fs::create_dir(&output_dir).unwrap();
    let stale = output_dir.join("airgradient-cli-v0.0.0-x86_64-unknown-linux-gnu.tar.gz");
    fs::write(&stale, b"old artifact").unwrap();

    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let output = run_skip_build(&binary_path, &output_dir);
    assert_failure_contains(
        &output,
        "release dry run failed: output directory must be absent or empty before release dry run",
    );
    assert!(stale.is_file(), "stale artifact should remain untouched");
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

    let run_in_fake = |dir_arg: &str| {
        Command::new("bash")
            .arg(&script_copy)
            .current_dir(fake_repo.path())
            .args([
                "--skip-build",
                "--binary",
                path_str(&binary_path),
                "--output-dir",
                dir_arg,
            ])
            .output()
            .expect("release dry-run script should execute")
    };

    assert_failure_contains(
        &run_in_fake("-name"),
        "release dry run failed: output directory must be absent or empty before release dry run: -name",
    );
    assert!(stale_file.is_file());

    let empty_dir = fake_repo.path().join("-empty");
    fs::create_dir(&empty_dir).unwrap();
    assert_success(&run_in_fake("-empty"));
    verify_checksums_file(&empty_dir);
}

#[cfg(unix)]
#[test]
fn symlink_output_directories_enforce_empty_and_valid_target_guards() {
    use std::os::unix::fs::symlink;

    let tempdir = tempdir().expect("tempdir should be created");
    let binary_path = tempdir.path().join(BIN_NAME);
    write_executable_fixture(&binary_path);

    let non_empty_target = tempdir.path().join("real-dist");
    fs::create_dir(&non_empty_target).unwrap();
    let stale_file = non_empty_target.join("old.tar.gz");
    fs::write(&stale_file, b"stale").unwrap();
    let non_empty_link = tempdir.path().join("dist-link");
    symlink(&non_empty_target, &non_empty_link).unwrap();

    assert_failure_contains(
        &run_skip_build(&binary_path, &non_empty_link),
        "release dry run failed: output directory must be absent or empty before release dry run",
    );
    assert!(stale_file.is_file());
    assert!(!non_empty_target.join("SHA256SUMS").exists());

    let empty_target = tempdir.path().join("empty-target");
    fs::create_dir(&empty_target).unwrap();
    let empty_link = tempdir.path().join("empty-link");
    symlink(&empty_target, &empty_link).unwrap();
    assert_success(&run_skip_build(&binary_path, &empty_link));
    verify_checksums_file(&empty_target);

    let broken_link = tempdir.path().join("broken-link");
    symlink(tempdir.path().join("missing-target"), &broken_link).unwrap();
    assert_failure_contains(
        &run_skip_build(&binary_path, &broken_link),
        "release dry run failed: output path exists but is not a directory",
    );
}

#[test]
fn relative_paths_default_output_anchor_and_cdpath_invocations_succeed() {
    // 1. Relative --binary and --output-dir resolve against caller cwd.
    let caller_dir = tempdir().expect("caller tempdir should be created");
    let bin_subdir = caller_dir.path().join("bin");
    fs::create_dir(&bin_subdir).unwrap();
    write_executable_fixture(&bin_subdir.join(BIN_NAME));

    let relative_out = Command::new("bash")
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
    assert_success(&relative_out);
    let artifact_name = format!("{BIN_NAME}-v{}-{AMD64_TARGET}.tar.gz", package_version());
    let staged_dir = caller_dir.path().join("staged-out");
    assert!(staged_dir.join(&artifact_name).is_file());
    verify_checksums_file(&staged_dir);
    assert!(!repo_root().join("staged-out").exists());

    // 2. Default `dist` stays anchored at repo root when invoked from outside.
    let (fake_repo, script_copy) = stage_fake_repo();
    write_executable_fixture(&caller_dir.path().join("local-bin"));
    let anchored = Command::new("bash")
        .arg(&script_copy)
        .current_dir(caller_dir.path())
        .args(["--skip-build", "--binary", "./local-bin"])
        .output()
        .expect("release dry-run script should execute");
    assert_success(&anchored);
    verify_checksums_file(&fake_repo.path().join("dist"));
    assert!(!caller_dir.path().join("dist").exists());

    // 3. Relative `scripts/release-dry-run.sh` succeeds when CDPATH is set.
    let cdpath_out = fake_repo.path().join("cdpath-dist");
    write_executable_fixture(&fake_repo.path().join(BIN_NAME));
    let cdpath_run = Command::new("bash")
        .arg("scripts/release-dry-run.sh")
        .current_dir(fake_repo.path())
        .env("CDPATH", ".:/tmp")
        .args([
            "--skip-build",
            "--binary",
            BIN_NAME,
            "--output-dir",
            "cdpath-dist",
        ])
        .output()
        .expect("relative release dry-run script should execute with CDPATH");
    assert_success(&cdpath_run);
    verify_checksums_file(&cdpath_out);
}
