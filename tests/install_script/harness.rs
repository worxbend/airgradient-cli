//! Offline fixture staging and stubbed `curl`/`wget` execution harness for
//! `scripts/install.sh` integration tests.
//!
//! Owns temp `HOME` creation, synthetic `.tar.gz`/`SHA256SUMS`/`latest.json`
//! staging, and isolated `PATH` construction so test modules focus solely on
//! installer behavior.

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::{TempDir, tempdir};

pub const BIN_NAME: &str = "airgradient-cli";
pub const TAG: &str = "v0.6.0";
pub const VERSION_NO_V: &str = "0.6.0";
pub const STUB_BINARY_SCRIPT: &str = "#!/usr/bin/env sh\necho 'airgradient-cli stub'\n";

pub struct InstallHarness {
    pub root: TempDir,
    pub home: PathBuf,
    pub stub_bin: PathBuf,
    pub fixtures: PathBuf,
    pub curl_log: PathBuf,
}

impl InstallHarness {
    pub fn new() -> Self {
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

    pub fn download_dir(&self, tag: &str) -> PathBuf {
        self.fixtures.join("download").join(tag)
    }

    pub fn stage_release(&self, tag: &str, binary_script: &str) {
        self.stage_release_inner(tag, binary_script, false);
    }

    pub fn stage_release_with_dot_slash_sums(&self, tag: &str, binary_script: &str) {
        self.stage_release_inner(tag, binary_script, true);
    }

    pub fn write_latest_json(&self, payload: &str) {
        fs::write(self.fixtures.join("latest.json"), payload).unwrap();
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
        self.write_latest_json(&format!(r#"{{"tag_name": "{tag}"}}"#));
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.run_in_with_env(args, None, &[])
    }

    pub fn run_in_with_env(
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

    pub fn run_without_home(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        let mut command = Command::new("sh");
        command
            .arg(repo_root().join("scripts/install.sh"))
            .args(args)
            .env_remove("HOME")
            .env("PATH", format!("{}:/usr/bin:/bin", self.stub_bin.display()))
            .env("STUB_FIXTURES_DIR", &self.fixtures)
            .env("STUB_CURL_LOG", &self.curl_log)
            .env_remove("AIRGRADIENT_CLI_INSTALL_VERSION")
            .env_remove("AIRGRADIENT_CLI_INSTALL_DIR");
        for (key, value) in extra_env {
            command.env(key, value);
        }
        command.output().expect("install.sh should execute")
    }

    pub fn run_with_wget_only(&self, args: &[&str]) -> (Output, String) {
        let wget_bin = self.root.path().join("wget-only-bin");
        let wget_log = self.root.path().join("wget.log");
        fs::create_dir_all(&wget_bin).unwrap();
        write_executable(&wget_bin.join("wget"), stub_wget_script());

        // Symlink only non-curl tools so `command -v curl` misses and exercises `wget`.
        for tool in [
            "sh",
            "uname",
            "tr",
            "grep",
            "sed",
            "awk",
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

    pub fn read_curl_log(&self) -> String {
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
	-o) out=$2; shift 2 ;;
	--proto) shift 2 ;;
	--tlsv1.2 | -fsSL) shift ;;
	https://*) url=$1; shift ;;
	*) shift ;;
	esac
done
src=""
case "$url" in
https://api.github.com/repos/worxbend/airgradient-cli/releases/latest)
	src="$STUB_FIXTURES_DIR/latest.json" ;;
https://github.com/worxbend/airgradient-cli/releases/download/*)
	rel=${url#https://github.com/worxbend/airgradient-cli/releases/download/}
	src="$STUB_FIXTURES_DIR/download/$rel" ;;
esac
if [ -z "$src" ] || [ ! -f "$src" ]; then
	echo "stub curl: 404 for $url" >&2
	exit 22
fi
if [ -n "$out" ]; then cat "$src" >"$out"; else cat "$src"; fi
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
	-O) out=$2; shift 2 ;;
	https://*) url=$1; shift ;;
	*) shift ;;
	esac
done
src=""
case "$url" in
https://api.github.com/repos/worxbend/airgradient-cli/releases/latest)
	src="$STUB_FIXTURES_DIR/latest.json" ;;
https://github.com/worxbend/airgradient-cli/releases/download/*)
	rel=${url#https://github.com/worxbend/airgradient-cli/releases/download/}
	src="$STUB_FIXTURES_DIR/download/$rel" ;;
esac
if [ -z "$src" ] || [ ! -f "$src" ]; then
	echo "stub wget: 404 for $url" >&2
	exit 8
fi
if [ "$out" = "-" ] || [ -z "$out" ]; then cat "$src"; else cat "$src" >"$out"; fi
"#
}

fn arch_suffix() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => unreachable!("unsupported test arch: {other}"),
    }
}

pub fn asset_name(tag: &str) -> String {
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

pub fn assert_success(output: &Output) {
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

pub fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
