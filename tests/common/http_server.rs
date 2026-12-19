//! Shared RAII local HTTP test server for PTY integration suites.
//!
//! Serves deterministic `/measures/current` responses on `127.0.0.1:0`,
//! records requested paths, and tears down its accept thread on drop. Does not
//! own PTY lifecycle or test config files.

use std::{
    error::Error,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const CONNECTION_IO_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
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

#[allow(dead_code)]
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

    pub fn addr(&self) -> SocketAddr {
        self.addr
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
                // Exit immediately on shutdown so `Drop`'s wakeup connect is
                // never mistaken for an incoming HTTP request.
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                handle_connection(&mut stream, response, &current_count, &paths);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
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
    // Accepted sockets inherit `O_NONBLOCK` from a nonblocking listener on
    // macOS and BSD; force blocking mode with a bounded read timeout so reads
    // neither fail spuriously with `WouldBlock` nor hang `Drop`.
    if stream.set_nonblocking(false).is_err()
        || stream
            .set_read_timeout(Some(CONNECTION_IO_TIMEOUT))
            .is_err()
    {
        return;
    }
    let _ = stream.set_write_timeout(Some(CONNECTION_IO_TIMEOUT));

    let mut request = [0; 2048];
    let read = loop {
        match stream.read(&mut request) {
            Ok(bytes_read) => break bytes_read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    };
    if read == 0 {
        return;
    }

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
