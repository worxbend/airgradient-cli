//! Shared command builders, mock LAN device server, and Waybar assertions for
//! the `cli` integration test suite.

use std::{future::Future, path::Path};

use assert_cmd::Command;
use serde_json::Value;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

/// The binary under test, with reading-history recording switched off.
///
/// Without this every test that completes a fetch would append to the real
/// `~/.local/share/airgradient-cli/history.jsonl`, mixing fixture values into
/// the developer's own readings and evicting them through the 2000-line cap.
/// Tests that are *about* the history opt back in and point `XDG_DATA_HOME` at
/// a temp dir, so recording is always written somewhere the test owns.
pub fn cli() -> Command {
    let mut command = Command::cargo_bin("airgradient-cli").expect("binary should build");
    command.env("AIRGRADIENT_CLI_NO_HISTORY", "1");
    command
}

/// The binary under test with history recording enabled, writing into `data_home`.
pub fn cli_recording_history(data_home: &Path) -> Command {
    let mut command = Command::cargo_bin("airgradient-cli").expect("binary should build");
    command.env_remove("AIRGRADIENT_CLI_NO_HISTORY");
    command.env("XDG_DATA_HOME", data_home);
    command
}

pub fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be utf8")
}

/// Owns a local `wiremock::MockServer` and its dedicated Tokio runtime so tests
/// do not repeat `Runtime::new()` boilerplate.
pub struct MockDevice {
    runtime: tokio::runtime::Runtime,
    server: MockServer,
}

impl MockDevice {
    /// Starts a mock device serving a default healthy reading (`rco2: 612`, `pm02: 7.4`).
    pub fn default_reading() -> Self {
        Self::responding(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "rco2": 612,
            "pm02": 7.4
        })))
    }

    /// Starts a mock device answering `GET /measures/current` with `response`.
    pub fn responding(response: ResponseTemplate) -> Self {
        Self::with_mounts(|server| async move {
            Mock::given(method("GET"))
                .and(path("/measures/current"))
                .respond_with(response)
                .mount(&server)
                .await;
            server
        })
    }

    /// Starts a mock device with custom mounted expectations or multi-step responses.
    pub fn with_mounts<F, Fut>(mount: F) -> Self
    where
        F: FnOnce(MockServer) -> Fut,
        Fut: Future<Output = MockServer>,
    {
        let runtime = tokio::runtime::Runtime::new().expect("runtime should start");
        let server = runtime.block_on(async {
            let server = MockServer::start().await;
            mount(server).await
        });
        Self { runtime, server }
    }

    pub fn uri(&self) -> String {
        self.server.uri()
    }

    pub fn verify(&self) {
        self.runtime.block_on(async {
            self.server.verify().await;
        });
    }
}

pub fn assert_waybar_offline(mut command: Command, error_text: &str) {
    let report = command.assert().success();
    let stdout = String::from_utf8(report.get_output().stdout.clone()).expect("stdout is utf8");
    let stderr = String::from_utf8(report.get_output().stderr.clone()).expect("stderr is utf8");

    assert!(
        stderr.starts_with("error:"),
        "stderr should name the cause, got {stderr}"
    );
    assert!(
        stderr.contains(error_text),
        "stderr should contain {error_text}, got {stderr}"
    );
    assert!(
        !stdout.contains("error:"),
        "stdout should stay JSON, got {stdout}"
    );

    let json: Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    assert_eq!(json["text"], "offline");
    assert_eq!(json["class"], "error");
    assert!(json.get("percentage").is_none(), "{json}");
}
