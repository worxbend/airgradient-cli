//! Shared local HTTP server, temp config builder, and PTY execution helpers
//! for the `tui_fetch_contract` integration tests.
//!
//! Keeps socket/thread management and PTY output normalization out of the test
//! cases in [`super`].

use std::{
    error::Error,
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::common::pty::{
    AltScreenBounds, PtyRunResult, PtyTui, assert_terminal_lifecycle_sequences,
    report_conditional_skip,
};

const NON_TTY_ERROR: &str = "TUI requires an interactive terminal";
const PTY_SKIP_PREFIX: &str = "conditional PTY fetch contract coverage skipped";
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(4);
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);
pub const INTERVAL_REFRESH_TIMEOUT: Duration = Duration::from_secs(4);
pub const NO_EARLY_INTERVAL_REFRESH_OBSERVATION: Duration = Duration::from_millis(350);
pub const TEST_REFRESH_INTERVAL_MS: &str = "250";
pub const PRODUCTION_REFRESH_SECS: &str = "3600";

pub fn assert_completed_cleanly(result: PtyRunResult) -> Option<(Vec<u8>, AltScreenBounds)> {
    match result {
        PtyRunResult::Skipped(reason) => {
            report_conditional_skip(
                PTY_SKIP_PREFIX,
                &reason,
                "Runtime harness tests cover TUI fetch lifecycle behavior without a platform PTY.",
            );
            None
        }
        PtyRunResult::Completed { status, output } => {
            assert!(
                status.success(),
                "TUI exited unsuccessfully: {status}; output:\n{}",
                String::from_utf8_lossy(&output)
            );
            assert!(
                !String::from_utf8_lossy(&output).contains(NON_TTY_ERROR),
                "TUI reported non-interactive terminal inside a PTY; output:\n{}",
                String::from_utf8_lossy(&output)
            );
            assert!(
                !output.is_empty(),
                "completed PTY run produced empty output"
            );
            let bounds = assert_terminal_lifecycle_sequences(&output);
            Some((output, bounds))
        }
    }
}

pub fn run_tui_until(args: &[&str], exercise: impl FnOnce(&mut PtyTui)) -> PtyRunResult {
    let mut tui = match PtyTui::spawn_or_skip(args, "starting TUI fetch contract test") {
        Ok(tui) => tui,
        Err(reason) => return PtyRunResult::Skipped(reason),
    };

    exercise(&mut tui);
    tui.wait_for_exit(EXIT_TIMEOUT)
}

pub fn run_tui_until_with_env(
    args: &[&str],
    env_vars: &[(&str, &str)],
    exercise: impl FnOnce(&mut PtyTui),
) -> PtyRunResult {
    let mut tui =
        match PtyTui::spawn_or_skip_with_env(args, env_vars, "starting TUI fetch contract test") {
            Ok(tui) => tui,
            Err(reason) => return PtyRunResult::Skipped(reason),
        };

    exercise(&mut tui);
    tui.wait_for_exit(EXIT_TIMEOUT)
}

/// Strips ANSI CSI escape sequences (`ESC [ ... final_byte`) so assertions can
/// match adjacent rendered spans like `AQI --` without breaking on SGR color
/// switches between styled cells.
pub fn strip_ansi_csi(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut stripped = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        stripped.push(ch);
    }
    stripped
}

pub struct TestConfig {
    _dir: TempDir,
    path: PathBuf,
}

impl TestConfig {
    pub fn missing() -> Self {
        let dir = tempfile::tempdir().expect("temp config dir should be created");
        let path = dir.path().join("missing-config.json");
        Self { _dir: dir, path }
    }

    pub fn with_server_url_and_refresh(
        server_url: &str,
        refresh_interval_secs: u64,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            serde_json::json!({
                "server_url": server_url,
                "refresh_interval_secs": refresh_interval_secs,
                "notifications_enabled": true,
                "start_minimized": false
            })
            .to_string(),
        )?;
        Ok(Self { _dir: dir, path })
    }

    pub fn path_str(&self) -> &str {
        path_str(&self.path)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ServerResponse {
    Success,
    Failure,
}

pub struct TestServer {
    addr: SocketAddr,
    current_count: Arc<AtomicUsize>,
    paths: Arc<Mutex<Vec<String>>>,
    shutdown: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    pub fn start(response: ServerResponse) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let current_count = Arc::new(AtomicUsize::new(0));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        Ok(Self {
            addr,
            current_count: Arc::clone(&current_count),
            paths: Arc::clone(&paths),
            shutdown: Arc::clone(&shutdown),
            thread: Some(thread::spawn(move || {
                serve_http(listener, response, current_count, paths, shutdown);
            })),
        })
    }

    pub fn uri(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn current_count(&self) -> usize {
        self.current_count.load(Ordering::SeqCst)
    }

    pub fn paths(&self) -> Vec<String> {
        self.paths.lock().expect("paths lock not poisoned").clone()
    }

    pub fn wait_for_current_count(&self, expected: usize, timeout: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < timeout {
            if self.current_count() >= expected {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }

        self.current_count() >= expected
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve_http(
    listener: TcpListener,
    response: ServerResponse,
    current_count: Arc<AtomicUsize>,
    paths: Arc<Mutex<Vec<String>>>,
    shutdown: Arc<AtomicBool>,
) {
    while !shutdown.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                handle_connection(&mut stream, response, &current_count, &paths);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
}

fn handle_connection(
    stream: &mut TcpStream,
    response: ServerResponse,
    current_count: &AtomicUsize,
    paths: &Mutex<Vec<String>>,
) {
    let mut request = [0; 2048];
    let Ok(read) = stream.read(&mut request) else {
        return;
    };

    let request = String::from_utf8_lossy(&request[..read]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("")
        .to_owned();

    paths
        .lock()
        .expect("paths lock not poisoned")
        .push(path.clone());
    if path == "/measures/current" {
        current_count.fetch_add(1, Ordering::SeqCst);
    }

    let (status, body) = match response {
        ServerResponse::Success => (
            "200 OK",
            r#"{"rco2":612,"pm02":7.4,"atmpCompensated":21.8}"#,
        ),
        ServerResponse::Failure => ("503 Service Unavailable", r#"{"error":"offline"}"#),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}
