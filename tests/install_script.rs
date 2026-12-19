//! Offline integration tests for `scripts/install.sh`.
//!
//! Exercises the shipped POSIX `sh` release installer against a temp `HOME`,
//! fixture `.tar.gz` archives and `SHA256SUMS` manifests, and local `curl` /
//! `wget` stubs — never touching the network or the host user's shell rc files.

#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::{TempDir, tempdir};

const BIN_NAME: &str = "airgradient-cli";
const TAG: &str = "v0.6.0";
const VERSION_NO_V: &str = "0.6.0";
const STUB_BINARY_SCRIPT: &str = "#!/usr/bin/env sh\necho 'airgradient-cli stub'\n";

#[test]
fn installs_valid_release_and_updates_shell_rc_idempotently() {
    let harness = InstallHarness::new();
    harness.stage_release(TAG, STUB_BINARY_SCRIPT);
    let install_dir = harness.home.join(".local/bin");

    let first = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert_success(&first);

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

    for rc in [".bashrc", ".zshrc"] {
        let rc_path = harness.home.join(rc);
        let contents = fs::read_to_string(&rc_path).expect("rc file should be written");
        assert_eq!(
            contents
                .matches("# added by airgradient-cli's install.sh")
                .count(),
            1,
            "{rc} should contain one installer block:\n{contents}"
        );
        assert!(
            contents.contains(&format!(
                "export PATH='{}':\"$PATH\"",
                install_dir.display()
            )),
            "{rc} should single-quote install_dir:\n{contents}"
        );
    }

    // Running a second time with the same `--dir` must not duplicate rc entries.
    let second = harness.run(&["--version", TAG, "--dir", path_str(&install_dir)]);
    assert_success(&second);

    for rc in [".bashrc", ".zshrc"] {
        let contents = fs::read_to_string(harness.home.join(rc)).expect("rc file should exist");
        assert_eq!(
            contents
                .matches("# added by airgradient-cli's install.sh")
                .count(),
            1,
            "{rc} should stay idempotent across repeated runs:\n{contents}"
        );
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

    // Source the generated ~/.bashrc in a real POSIX shell to prove the export
    // line sets PATH literally and never executes the embedded `$(touch ...)`.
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
        format!("{}:/usr/bin:/bin", tricky_dir.display()),
        "evaluated PATH should start with the exact literal install_dir"
    );

    // Repeat install to confirm single-quoted dir detection is also idempotent.
    let second = harness.run(&["--version", TAG, "--dir", path_str(&tricky_dir)]);
    assert_success(&second);
    let bashrc = fs::read_to_string(harness.home.join(".bashrc")).unwrap();
    assert_eq!(
        bashrc
            .matches("# added by airgradient-cli's install.sh")
            .count(),
        1,
        "rc update with quoted dir must remain idempotent:\n{bashrc}"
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
        assert!(
            contents.contains(&expected_export),
            "{rc} should contain canonicalized PATH export {expected_export:?}:\n{contents}"
        );
        assert!(
            !contents.contains("export PATH='rel-bin'"),
            "{rc} must not write uncanonicalized relative --dir:\n{contents}"
        );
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

struct InstallHarness {
    root: TempDir,
    home: PathBuf,
    stub_bin: PathBuf,
    fixtures: PathBuf,
    curl_log: PathBuf,
}

impl InstallHarness {
    fn new() -> Self {
        let root = tempdir().expect("tempdir should be created");
        let home = root.path().join("home");
        let stub_bin = root.path().join("stub-bin");
        let fixtures = root.path().join("fixtures");
        let curl_log = root.path().join("curl.log");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&stub_bin).unwrap();
        fs::create_dir_all(&fixtures).unwrap();
        write_executable(&stub_bin.join("curl"), stub_curl_script());
        Self {
            root,
            home,
            stub_bin,
            fixtures,
            curl_log,
        }
    }

    fn download_dir(&self, tag: &str) -> PathBuf {
        self.fixtures.join("download").join(tag)
    }

    fn stage_release(&self, tag: &str, binary_script: &str) {
        self.stage_release_inner(tag, binary_script, false);
    }

    fn stage_release_with_dot_slash_sums(&self, tag: &str, binary_script: &str) {
        self.stage_release_inner(tag, binary_script, true);
    }

    fn stage_release_inner(&self, tag: &str, binary_script: &str, dot_slash_prefix: bool) {
        let stage = self.root.path().join(format!("stage-{tag}"));
        let download_dir = self.download_dir(tag);
        fs::create_dir_all(&stage).unwrap();
        fs::create_dir_all(&download_dir).unwrap();

        write_executable(&stage.join(BIN_NAME), binary_script);

        let asset = asset_name(tag);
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
            .expect("tar should build fixture archive");
        assert_success(&tar);

        let sha_arg = if dot_slash_prefix {
            format!("./{asset}")
        } else {
            asset
        };
        let sha = Command::new("sha256sum")
            .arg(&sha_arg)
            .current_dir(&download_dir)
            .output()
            .expect("sha256sum should hash fixture archive");
        assert_success(&sha);
        fs::write(download_dir.join("SHA256SUMS"), &sha.stdout).unwrap();
        fs::write(
            self.fixtures.join("latest.json"),
            format!(r#"{{"tag_name": "{tag}"}}"#),
        )
        .unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in_with_env(args, None, &[])
    }

    fn run_in_with_env(
        &self,
        args: &[&str],
        cwd: Option<&Path>,
        extra_env: &[(&str, &str)],
    ) -> Output {
        let mut command = Command::new("sh");
        command
            .arg(repo_root().join("scripts/install.sh"))
            .args(args)
            .env("HOME", &self.home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.stub_bin.display()))
            .env("STUB_FIXTURES_DIR", &self.fixtures)
            .env("STUB_CURL_LOG", &self.curl_log)
            .env_remove("AIRGRADIENT_CLI_INSTALL_VERSION")
            .env_remove("AIRGRADIENT_CLI_INSTALL_DIR");
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        for (key, value) in extra_env {
            command.env(key, value);
        }
        command.output().expect("install.sh should execute")
    }

    fn run_with_wget_only(&self, args: &[&str]) -> (Output, String) {
        let wget_bin = self.root.path().join("wget-only-bin");
        let wget_log = self.root.path().join("wget.log");
        fs::create_dir_all(&wget_bin).unwrap();
        write_executable(&wget_bin.join("wget"), stub_wget_script());

        // Symlink only the non-curl tools `install.sh` invokes so `command -v curl`
        // reliably misses and exercises the `wget` branch.
        for tool in [
            "sh",
            "uname",
            "tr",
            "grep",
            "sed",
            "mktemp",
            "rm",
            "tar",
            "gzip",
            "sha256sum",
            "mkdir",
            "install",
            "cat",
        ] {
            if let Some(target) = find_on_system_path(tool) {
                symlink(target, wget_bin.join(tool)).unwrap();
            }
        }

        let output = Command::new("sh")
            .arg(repo_root().join("scripts/install.sh"))
            .args(args)
            .env("HOME", &self.home)
            .env("PATH", &wget_bin)
            .env("STUB_FIXTURES_DIR", &self.fixtures)
            .env("STUB_WGET_LOG", &wget_log)
            .env_remove("AIRGRADIENT_CLI_INSTALL_VERSION")
            .env_remove("AIRGRADIENT_CLI_INSTALL_DIR")
            .output()
            .expect("install.sh should execute with wget stub");
        let log = fs::read_to_string(&wget_log).unwrap_or_default();
        (output, log)
    }

    fn read_curl_log(&self) -> String {
        fs::read_to_string(&self.curl_log).unwrap_or_default()
    }
}

fn stub_curl_script() -> &'static str {
    r#"#!/usr/bin/env sh
set -eu
printf '%s\n' "$*" >>"$STUB_CURL_LOG"
url=""
out=""
while [ "$#" -gt 0 ]; do
	case "$1" in
	-o)
		out=$2
		shift 2
		;;
	--proto)
		shift 2
		;;
	--tlsv1.2 | -fsSL)
		shift
		;;
	https://*)
		url=$1
		shift
		;;
	*)
		shift
		;;
	esac
done

src=""
case "$url" in
https://api.github.com/repos/worxbend/airgradient-cli/releases/latest)
	src="$STUB_FIXTURES_DIR/latest.json"
	;;
https://github.com/worxbend/airgradient-cli/releases/download/*)
	rel=${url#https://github.com/worxbend/airgradient-cli/releases/download/}
	src="$STUB_FIXTURES_DIR/download/$rel"
	;;
esac

if [ -z "$src" ] || [ ! -f "$src" ]; then
	echo "stub curl: 404 for $url" >&2
	exit 22
fi

if [ -n "$out" ]; then
	cat "$src" >"$out"
else
	cat "$src"
fi
"#
}

fn stub_wget_script() -> &'static str {
    r#"#!/usr/bin/env sh
set -eu
printf '%s\n' "$*" >>"$STUB_WGET_LOG"
url=""
out=""
while [ "$#" -gt 0 ]; do
	case "$1" in
	-O)
		out=$2
		shift 2
		;;
	https://*)
		url=$1
		shift
		;;
	*)
		shift
		;;
	esac
done

src=""
case "$url" in
https://api.github.com/repos/worxbend/airgradient-cli/releases/latest)
	src="$STUB_FIXTURES_DIR/latest.json"
	;;
https://github.com/worxbend/airgradient-cli/releases/download/*)
	rel=${url#https://github.com/worxbend/airgradient-cli/releases/download/}
	src="$STUB_FIXTURES_DIR/download/$rel"
	;;
esac

if [ -z "$src" ] || [ ! -f "$src" ]; then
	echo "stub wget: 404 for $url" >&2
	exit 8
fi

if [ "$out" = "-" ] || [ -z "$out" ]; then
	cat "$src"
else
	cat "$src" >"$out"
fi
"#
}

fn arch_suffix() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => unreachable!("unsupported test arch: {other}"),
    }
}

fn asset_name(tag: &str) -> String {
    format!("{BIN_NAME}-{tag}-linux-{}.tar.gz", arch_suffix())
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).expect("script should write");
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

fn find_on_system_path(tool: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin"]
        .into_iter()
        .map(|dir| Path::new(dir).join(tool))
        .find(|candidate| candidate.is_file())
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed with {}; stdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
