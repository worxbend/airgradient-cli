//! Tests for [`DeviceClient`], [`FetchSettings`], [`DeviceError`]
//! classification, and the shared RAII raw-TCP server helper used by
//! [`limits`] and [`responses`].

mod limits;
mod responses;

use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::*;

const SERVER_ACCEPT_DEADLINE: Duration = Duration::from_secs(5);
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(2);

/// One-shot raw TCP responder with bounded accept/IO timeouts and guaranteed
/// thread cleanup on [`Drop`], so failed assertions can never leak a blocked
/// listener thread.
pub(super) struct RawTcpServer {
    base_url: DeviceUrl,
    addr: SocketAddr,
    cancelled: Arc<AtomicBool>,
    shutdown: Option<mpsc::Sender<()>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl RawTcpServer {
    pub(super) fn spawn<F>(serve: F) -> Self
    where
        F: FnOnce(TcpStream, mpsc::Receiver<()>) + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("ephemeral port should bind");
        listener
            .set_nonblocking(true)
            .expect("listener should switch to nonblocking");
        let addr = listener.local_addr().expect("listener should have address");
        let cancelled = Arc::new(AtomicBool::new(false));
        let thread_cancelled = Arc::clone(&cancelled);
        let (shutdown_tx, shutdown_rx) = mpsc::channel::<()>();

        let handle = thread::spawn(move || {
            let Some(mut stream) = accept_bounded(&listener, &thread_cancelled) else {
                return;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(SERVER_IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(SERVER_IO_TIMEOUT));
            let mut request_buf = [0u8; 1024];
            let _ = stream.read(&mut request_buf);
            serve(stream, shutdown_rx);
        });

        let base_url = DeviceUrl::parse(&format!("http://{addr}")).expect("URL should normalize");
        Self {
            base_url,
            addr,
            cancelled,
            shutdown: Some(shutdown_tx),
            handle: Some(handle),
        }
    }

    pub(super) fn spawn_stalled(raw_response: Vec<u8>) -> Self {
        Self::spawn(move |mut stream, shutdown_rx| {
            let _ = stream.write_all(&raw_response);
            let _ = stream.flush();
            let _ = shutdown_rx.recv_timeout(SERVER_ACCEPT_DEADLINE);
        })
    }

    pub(super) fn base_url(&self) -> &DeviceUrl {
        &self.base_url
    }
}

impl Drop for RawTcpServer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if self
            .handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(50));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn accept_bounded(listener: &TcpListener, cancelled: &AtomicBool) -> Option<TcpStream> {
    let deadline = Instant::now() + SERVER_ACCEPT_DEADLINE;
    while !cancelled.load(Ordering::Acquire) && Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) if !cancelled.load(Ordering::Acquire) => return Some(stream),
            Ok(_) => return None,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return None,
        }
    }
    None
}

async fn start_delayed_mock(delay: Duration) -> (MockServer, DeviceUrl) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(delay)
                .set_body_json(serde_json::json!({ "pm02": 7.4 })),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
    (server, base)
}

#[test]
fn fetch_settings_exposes_configured_and_default_timeout() {
    assert_eq!(
        FetchSettings::default(),
        FetchSettings::new(DEFAULT_FETCH_TIMEOUT)
    );
    assert_eq!(FetchSettings::default().timeout(), DEFAULT_FETCH_TIMEOUT);
    assert_eq!(
        FetchSettings::new(Duration::from_millis(250)).timeout(),
        Duration::from_millis(250)
    );

    const ZERO: Option<FetchSettings> = FetchSettings::try_new(Duration::ZERO);
    const POSITIVE: Option<FetchSettings> = FetchSettings::try_new(Duration::from_millis(250));
    assert_eq!(ZERO, None);
    assert_eq!(
        POSITIVE,
        Some(FetchSettings::new(Duration::from_millis(250)))
    );
}

#[tokio::test]
async fn fetch_settings_build_client_applies_default_and_configured_timeouts() {
    assert_eq!(
        FetchSettings::default(),
        FetchSettings::new(DEFAULT_FETCH_TIMEOUT)
    );

    let (_immediate_server, immediate_url) = start_delayed_mock(Duration::ZERO).await;
    let default_client = FetchSettings::default()
        .build_client()
        .expect("default client should build");
    let payload = default_client
        .fetch_current_measures(&immediate_url)
        .await
        .expect("default client should succeed against immediate mock");
    assert_eq!(payload["pm02"], 7.4);

    let (_slow_server, slow_url) = start_delayed_mock(Duration::from_millis(150)).await;
    let short_client = FetchSettings::new(Duration::from_millis(25))
        .build_client()
        .expect("short-timeout client should build");

    let err = short_client
        .fetch_current_measures(&slow_url)
        .await
        .expect_err("configured timeout should expire");
    assert!(matches!(
        err,
        DeviceError::Request { source, .. } if source.is_timeout()
    ));
}

#[tokio::test]
async fn device_client_enforces_configured_timeout() {
    let (_server, base) = start_delayed_mock(Duration::from_millis(100)).await;
    let client = DeviceClient::new(FetchSettings::new(Duration::from_millis(25)))
        .expect("client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("configured client timeout should be enforced");

    assert!(matches!(
        err,
        DeviceError::Request { source, .. } if source.is_timeout()
    ));
}

#[tokio::test]
#[allow(deprecated)]
async fn fetch_current_measures_with_client_uses_provided_client() {
    let (_server, base) = start_delayed_mock(Duration::from_millis(100)).await;
    let client = Client::builder()
        .timeout(Duration::from_millis(25))
        .build()
        .expect("client should build");

    let err = fetch_current_measures_with_client(&client, &base)
        .await
        .expect_err("provided client timeout should be used");

    assert!(matches!(
        err,
        DeviceError::Request { source, .. } if source.is_timeout()
    ));
}

#[tokio::test]
#[allow(deprecated)]
async fn fetch_settings_client_reaches_local_mock_directly() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "rco2": 512
        })))
        .expect(1)
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
    let client = FetchSettings::default()
        .client()
        .expect("client should build");

    let payload = fetch_current_measures_with_client(&client, &base)
        .await
        .expect("direct local fetch should succeed");

    assert_eq!(payload["rco2"], 512);
    server.verify().await;
}

#[tokio::test]
async fn device_error_is_poll_failure_classifies_every_variant() {
    let url = Url::parse("http://192.168.1.201/measures/current").expect("valid URL");

    let client_build_err = DeviceError::ClientBuild(
        Client::builder()
            .user_agent("invalid\r\nheader")
            .build()
            .expect_err("CRLF in user-agent must fail client construction"),
    );
    assert!(
        !client_build_err.is_poll_failure(),
        "local client build failure is not a remote poll failure"
    );

    let (_server, base) = start_delayed_mock(Duration::from_millis(100)).await;
    let client = FetchSettings::new(Duration::from_millis(15))
        .build_client()
        .expect("client should build");
    let request_err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("request should time out");
    assert!(matches!(request_err, DeviceError::Request { .. }));
    assert!(request_err.is_poll_failure());

    let non_success = DeviceError::NonSuccessStatus {
        url: url.clone(),
        status: StatusCode::SERVICE_UNAVAILABLE,
    };
    assert!(non_success.is_poll_failure());

    let too_large = DeviceError::ResponseTooLarge {
        url: url.clone(),
        limit: MAX_RESPONSE_BYTES,
    };
    assert!(too_large.is_poll_failure());

    let json_parse = DeviceError::JsonParse {
        url,
        source: serde_json::from_str::<Value>("not json").expect_err("invalid json"),
    };
    assert!(json_parse.is_poll_failure());
}
