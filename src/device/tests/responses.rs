//! Endpoint routing, HTTP status rejection, redirect refusal, and JSON
//! payload boundary tests for [`DeviceClient`].

use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::*;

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
async fn does_not_follow_redirects_and_reports_exact_endpoint_url() {
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    for status in [
        StatusCode::MOVED_PERMANENTLY,
        StatusCode::FOUND,
        StatusCode::TEMPORARY_REDIRECT,
        StatusCode::PERMANENT_REDIRECT,
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(
                ResponseTemplate::new(status.as_u16())
                    .insert_header("location", "http://10.0.0.5:8080/admin"),
            )
            .mount(&server)
            .await;
        let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");

        let err = client
            .fetch_current_measures(&base)
            .await
            .expect_err("redirect should not be followed");

        assert!(
            matches!(
                err,
                DeviceError::NonSuccessStatus { ref url, status: actual }
                    if *url == base.measures_endpoint() && actual == status
            ),
            "status={status}: got {err:?}"
        );
        assert!(err.is_poll_failure());
    }
}

#[tokio::test]
async fn rejects_http_error_statuses_with_exact_endpoint_url() {
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    for status in [
        StatusCode::NOT_FOUND,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(status.as_u16()))
            .mount(&server)
            .await;
        let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");

        let err = client
            .fetch_current_measures(&base)
            .await
            .expect_err("non-success HTTP status must fail");

        assert!(
            matches!(
                err,
                DeviceError::NonSuccessStatus { ref url, status: actual }
                    if *url == base.measures_endpoint() && actual == status
            ),
            "status={status}: got {err:?}"
        );
        assert!(err.is_poll_failure());
    }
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
            matches!(
                err,
                DeviceError::JsonParse { ref url, .. } if *url == base.measures_endpoint()
            ),
            "body={body}: got {err:?}"
        );
        assert!(err.is_poll_failure());
    }
}

#[tokio::test]
async fn rejects_empty_ok_and_no_content_responses() {
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    for status in [StatusCode::OK, StatusCode::NO_CONTENT] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(status.as_u16()))
            .mount(&server)
            .await;
        let base = DeviceUrl::parse(&server.uri()).expect("URL should normalize");

        let err = client
            .fetch_current_measures(&base)
            .await
            .expect_err("empty 2xx body must be rejected as JSON parse failure");

        assert!(
            matches!(
                err,
                DeviceError::JsonParse { ref url, .. } if *url == base.measures_endpoint()
            ),
            "status={status}: got {err:?}"
        );
        assert!(err.is_poll_failure());
    }
}

#[tokio::test]
async fn rejects_truncated_and_non_standard_float_json_payloads() {
    let client = FetchSettings::default()
        .build_client()
        .expect("client should build");

    for body in [
        r#"{"pm02": 7.4"#,
        r#"{"pm02": NaN}"#,
        r#"{"pm02": Infinity}"#,
        r#"{"pm02": -Infinity}"#,
    ] {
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
            .expect_err("malformed JSON payload must be rejected");

        assert!(
            matches!(
                err,
                DeviceError::JsonParse { ref url, .. } if *url == base.measures_endpoint()
            ),
            "body={body}: got {err:?}"
        );
        assert!(err.is_poll_failure());
    }
}
