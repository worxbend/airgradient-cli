//! Response-size cap, chunked streaming, mid-body stall, and premature EOF
//! boundary tests for [`DeviceClient`].

use std::{io::Write, net::TcpStream, time::Instant};

use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::*;

fn exact_sized_json(target_len: usize) -> Vec<u8> {
    let prefix = r#"{"pm02":7.4,"pad":""#;
    let suffix = r#""}"#;
    let pad_len = target_len - prefix.len() - suffix.len();
    let body = format!("{prefix}{}{suffix}", "a".repeat(pad_len));
    assert_eq!(body.len(), target_len);
    body.into_bytes()
}

fn write_chunked_response(stream: &mut TcpStream, chunks: &[&[u8]]) {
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

    for chunk in chunks {
        let chunk_header = format!("{:x}\r\n", chunk.len());
        if stream.write_all(chunk_header.as_bytes()).is_err()
            || stream.write_all(chunk).is_err()
            || stream.write_all(b"\r\n").is_err()
        {
            return;
        }
    }
    let _ = stream.write_all(b"0\r\n\r\n");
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
        matches!(
            err,
            DeviceError::ResponseTooLarge { ref url, limit }
                if *url == base.measures_endpoint() && limit == MAX_RESPONSE_BYTES
        ),
        "{err:?}"
    );
    assert!(err.is_poll_failure());
}

#[tokio::test]
async fn accepts_valid_json_at_exact_response_cap_and_rejects_one_byte_over() {
    let exact_body = exact_sized_json(MAX_RESPONSE_BYTES);
    let over_body = exact_sized_json(MAX_RESPONSE_BYTES + 1);
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let exact_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/measures/current"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(exact_body))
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
        .respond_with(ResponseTemplate::new(200).set_body_bytes(over_body))
        .mount(&over_server)
        .await;
    let over_url = DeviceUrl::parse(&over_server.uri()).expect("URL should normalize");
    let err = client
        .fetch_current_measures(&over_url)
        .await
        .expect_err("MAX_RESPONSE_BYTES + 1 body must fail");
    assert!(
        matches!(
            err,
            DeviceError::ResponseTooLarge { ref url, limit }
                if *url == over_url.measures_endpoint() && limit == MAX_RESPONSE_BYTES
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn accepts_streaming_chunked_body_at_exact_response_cap() {
    let body = exact_sized_json(MAX_RESPONSE_BYTES);
    let server = RawTcpServer::spawn(move |mut stream, _shutdown| {
        let chunks: Vec<&[u8]> = body.chunks(64 * 1024).collect();
        write_chunked_response(&mut stream, &chunks);
    });
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let payload = client
        .fetch_current_measures(server.base_url())
        .await
        .expect("chunked body at exact MAX_RESPONSE_BYTES should succeed");

    assert_eq!(payload["pm02"], 7.4);
}

#[tokio::test]
async fn rejects_streaming_chunked_body_one_byte_over_cap_on_final_chunk() {
    let mut body = exact_sized_json(MAX_RESPONSE_BYTES);
    body.push(b' ');
    let server = RawTcpServer::spawn(move |mut stream, _shutdown| {
        let (head, tail) = body.split_at(MAX_RESPONSE_BYTES);
        let mut chunks: Vec<&[u8]> = head.chunks(64 * 1024).collect();
        chunks.push(tail);
        write_chunked_response(&mut stream, &chunks);
    });
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(server.base_url())
        .await
        .expect_err("final 1-byte chunk over MAX_RESPONSE_BYTES must fail");

    assert!(
        matches!(
            err,
            DeviceError::ResponseTooLarge { ref url, limit }
                if *url == server.base_url().measures_endpoint() && limit == MAX_RESPONSE_BYTES
        ),
        "{err:?}"
    );
    assert!(err.is_poll_failure());
}

#[tokio::test]
async fn rejects_streaming_chunked_bodies_without_content_length_exceeding_cap() {
    let server = RawTcpServer::spawn(|mut stream, _shutdown| {
        let chunk = vec![b'x'; 256 * 1024];
        let chunks = [
            chunk.as_slice(),
            chunk.as_slice(),
            chunk.as_slice(),
            chunk.as_slice(),
            chunk.as_slice(),
        ];
        write_chunked_response(&mut stream, &chunks);
    });
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(server.base_url())
        .await
        .expect_err("oversized chunked body should be rejected");

    assert!(
        matches!(
            err,
            DeviceError::ResponseTooLarge { ref url, limit }
                if *url == server.base_url().measures_endpoint() && limit == MAX_RESPONSE_BYTES
        ),
        "{err:?}"
    );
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
    let server = RawTcpServer::spawn_stalled(partial.as_bytes().to_vec());
    let client = FetchSettings::new(Duration::from_millis(50))
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(server.base_url())
        .await
        .expect_err("stalled mid-body response must time out");

    assert!(
        matches!(
            err,
            DeviceError::Request { ref url, ref source }
                if *url == server.base_url().measures_endpoint() && source.is_timeout()
        ),
        "{err:?}"
    );
    assert!(err.is_poll_failure());
}

#[tokio::test]
async fn premature_mid_body_tcp_eof_returns_request_poll_failure() {
    let truncated = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: application/json\r\n",
        "Content-Length: 64\r\n",
        "Connection: close\r\n",
        "\r\n",
        r#"{"pm02":"#,
    );
    let server = RawTcpServer::spawn(move |mut stream, _shutdown| {
        let _ = stream.write_all(truncated.as_bytes());
        let _ = stream.flush();
    });
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    let err = client
        .fetch_current_measures(server.base_url())
        .await
        .expect_err("mid-body EOF before Content-Length must fail");

    assert!(
        matches!(
            err,
            DeviceError::Request { ref url, .. }
                if *url == server.base_url().measures_endpoint()
        ),
        "{err:?}"
    );
    assert!(err.is_poll_failure());
}

#[tokio::test]
async fn oversized_content_length_fails_fast_on_stalled_socket() {
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        MAX_RESPONSE_BYTES + 1
    );
    let server = RawTcpServer::spawn_stalled(headers.into_bytes());
    let timeout = Duration::from_secs(5);
    let client = FetchSettings::new(timeout)
        .build_client()
        .expect("client should build");

    let started = Instant::now();
    let err = client
        .fetch_current_measures(server.base_url())
        .await
        .expect_err("oversized Content-Length must fail fast");
    let elapsed = started.elapsed();

    assert!(
        matches!(
            err,
            DeviceError::ResponseTooLarge { ref url, limit }
                if *url == server.base_url().measures_endpoint() && limit == MAX_RESPONSE_BYTES
        ),
        "{err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "expected fail-fast rejection well under {timeout:?}, took {elapsed:?}"
    );
}
