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
