//! Tests for [`DeviceClient`], [`FetchSettings`], [`DeviceError`]
//! classification, and the defensive response limits on `/measures/current`.

use super::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

#[test]
fn fetch_settings_exposes_configured_and_default_timeout() {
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
async fn fetch_settings_client_uses_default_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(200).set_delay(DEFAULT_FETCH_TIMEOUT + Duration::from_secs(1)),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
    let client = FetchSettings::default()
        .build_client()
        .expect("default client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("request should time out");

    assert!(matches!(
        err,
        DeviceError::Request { source, .. } if source.is_timeout()
    ));
}

#[tokio::test]
async fn fetch_current_measures_with_client_uses_provided_client() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(100))
                .set_body_json(serde_json::json!({ "pm02": 7.4 })),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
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
async fn device_client_enforces_configured_timeout() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(100))
                .set_body_json(serde_json::json!({ "pm02": 7.4 })),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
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
async fn rejects_bodies_larger_than_the_cap() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; MAX_RESPONSE_BYTES + 1]))
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("oversized body should be rejected");

    assert!(
        matches!(err, DeviceError::ResponseTooLarge { .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn does_not_follow_redirects_away_from_the_device() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "http://10.0.0.5:8080/admin"),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("redirect should not be followed");

    assert!(
        matches!(err, DeviceError::NonSuccessStatus { status, .. } if status == StatusCode::FOUND),
        "{err:?}"
    );
}

#[tokio::test]
async fn device_client_fetches_current_measures_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "pm02": 7.4
        })))
        .expect(1)
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&format!("{}/ignored?debug=true#now", server.uri()))
        .expect("URL should normalize");
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let payload = client
        .fetch_current_measures(&base)
        .await
        .expect("request should succeed");

    assert_eq!(payload["pm02"], 7.4);
    server.verify().await;
}

#[tokio::test]
async fn rejects_non_object_json_payloads() {
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    for body in ["null", "true", "42", "\"ok\"", "[]"] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/json")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;
        let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");

        let err = client
            .fetch_current_measures(&base)
            .await
            .expect_err("non-object JSON payload must be rejected");

        assert!(
            matches!(err, DeviceError::JsonParse { .. }),
            "body={body}: got {err:?}"
        );
    }
}

#[tokio::test]
async fn rejects_streaming_chunked_bodies_without_content_length_exceeding_cap() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    // Raw HTTP/1.1 chunked responder with no `Content-Length` header so
    // `read_body_capped` must enforce the cap in its streaming chunk loop.
    let listener = TcpListener::bind("127.0.0.1:0").expect("ephemeral port should bind");
    let addr = listener.local_addr().expect("listener should have address");
    let server_thread = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("client should connect");
        let mut request_buf = [0u8; 1024];
        let _ = stream.read(&mut request_buf);

        let headers = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Transfer-Encoding: chunked\r\n",
            "Connection: close\r\n",
            "\r\n",
        );
        if stream.write_all(headers.as_bytes()).is_err() {
            return;
        }

        let chunk = vec![b'x'; 256 * 1024];
        let chunk_header = format!("{:x}\r\n", chunk.len());
        for _ in 0..5 {
            if stream.write_all(chunk_header.as_bytes()).is_err()
                || stream.write_all(&chunk).is_err()
                || stream.write_all(b"\r\n").is_err()
            {
                return;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n");
    });

    let base = DeviceUrl::parse(&format!("http://{addr}")).expect("URL should normalize");
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("oversized chunked body should be rejected");

    server_thread.join().expect("server thread should finish");
    assert!(
        matches!(err, DeviceError::ResponseTooLarge { .. }),
        "{err:?}"
    );
}

#[tokio::test]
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

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(100))
                .set_body_json(serde_json::json!({ "pm02": 7.4 })),
        )
        .mount(&server)
        .await;
    let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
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

#[tokio::test]
async fn accepts_valid_json_at_exact_response_cap_and_rejects_one_byte_over() {
    let prefix = r#"{"pm02":7.4,"pad":""#;
    let suffix = r#""}"#;
    let exact_pad = MAX_RESPONSE_BYTES - prefix.len() - suffix.len();
    let exact_body = format!("{prefix}{}{suffix}", "a".repeat(exact_pad));
    assert_eq!(exact_body.len(), MAX_RESPONSE_BYTES);

    let over_body = format!("{prefix}{}{suffix}", "a".repeat(exact_pad + 1));
    assert_eq!(over_body.len(), MAX_RESPONSE_BYTES + 1);

    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let exact_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(exact_body.into_bytes()))
        .mount(&exact_server)
        .await;
    let exact_url = DeviceUrl::parse(&exact_server.uri()).expect("URL should normalize");
    let payload = client
        .fetch_current_measures(&exact_url)
        .await
        .expect("exact MAX_RESPONSE_BYTES body should succeed");
    assert_eq!(payload["pm02"], 7.4);

    let over_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(over_body.into_bytes()))
        .mount(&over_server)
        .await;
    let over_url = DeviceUrl::parse(&over_server.uri()).expect("URL should normalize");
    let err = client
        .fetch_current_measures(&over_url)
        .await
        .expect_err("MAX_RESPONSE_BYTES + 1 body must fail");
    assert!(
        matches!(err, DeviceError::ResponseTooLarge { limit, .. } if limit == MAX_RESPONSE_BYTES),
        "{err:?}"
    );
}

/// Serves `raw_response` over raw TCP and keeps the socket open until the
/// returned shutdown channel fires (or 5s elapse), so stall and fail-fast
/// tests run deterministically without sleeping.
fn spawn_stalled_http_server(
    raw_response: Vec<u8>,
) -> (
    DeviceUrl,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<()>,
) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("ephemeral port should bind");
    let addr = listener.local_addr().expect("listener should have address");
    let (done_tx, done_rx) = mpsc::channel::<()>();

    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("client should connect");
        let mut req = [0u8; 1024];
        let _ = stream.read(&mut req);
        let _ = stream.write_all(&raw_response);
        let _ = stream.flush();
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
    });

    let base = DeviceUrl::parse(&format!("http://{addr}")).expect("URL should normalize");
    (base, done_tx, handle)
}

#[tokio::test]
async fn mid_body_stall_after_ok_headers_times_out() {
    let partial = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: application/json\r\n",
        "Content-Length: 64\r\n",
        "\r\n",
        r#"{"pm02":"#,
    );
    let (base, done_tx, server_thread) = spawn_stalled_http_server(partial.as_bytes().to_vec());
    let client = FetchSettings::new(Duration::from_millis(50))
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("stalled mid-body response must time out");

    let _ = done_tx.send(());
    server_thread.join().expect("server thread should finish");

    assert!(
        matches!(err, DeviceError::Request { ref source, .. } if source.is_timeout()),
        "{err:?}"
    );
}

#[tokio::test]
async fn oversized_content_length_fails_fast_on_stalled_socket() {
    use std::time::Instant;

    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        MAX_RESPONSE_BYTES + 1
    );
    let (base, done_tx, server_thread) = spawn_stalled_http_server(headers.into_bytes());
    let timeout = Duration::from_secs(5);
    let client = FetchSettings::new(timeout)
        .build_client()
        .expect("client should build");

    let started = Instant::now();
    let err = client
        .fetch_current_measures(&base)
        .await
        .expect_err("oversized Content-Length must fail fast");
    let elapsed = started.elapsed();

    let _ = done_tx.send(());
    server_thread.join().expect("server thread should finish");

    assert!(
        matches!(err, DeviceError::ResponseTooLarge { limit, .. } if limit == MAX_RESPONSE_BYTES),
        "{err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fail-fast rejection well under {timeout:?}, took {elapsed:?}"
    );
}
