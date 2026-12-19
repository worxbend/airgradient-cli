//! Tests for [`DeviceUrl`] credential rejection and [`redact_userinfo`]
//! password masking across valid and malformed URLs.

use super::super::*;

#[test]
fn rejects_urls_that_embed_credentials() {
    for input in [
        "http://admin:hunter2@192.168.1.201",
        "http://:hunter2@192.168.1.201",
        "https://admin@airgradient.local",
        "admin:hunter2@192.168.1.201",
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentials should be rejected");

        assert!(matches!(err, DeviceUrlError::CredentialsInUrl), "{input}");
    }
}

#[test]
fn credential_rejection_message_does_not_leak_the_password() {
    for input in [
        "http://admin:hunter2@192.168.1.201",
        "http://:hunter2@192.168.1.201",
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentials should be rejected");

        assert!(!err.to_string().contains("hunter2"), "{input}: {err}");
    }
}

#[test]
fn invalid_url_error_masks_embedded_credentials() {
    let err =
        DeviceUrl::parse("http://admin:hunter2@:::/measures").expect_err("URL should be rejected");

    let message = err.to_string();
    assert!(!message.contains("hunter2"), "{message}");
    assert!(message.contains("***@"), "{message}");
}

#[test]
fn redact_userinfo_masks_single_slash_typos_and_slashes_in_passwords() {
    assert_eq!(
        redact_userinfo("http:/admin:hunter2@192.168.1.201"),
        "http:/***@192.168.1.201"
    );
    assert_eq!(redact_userinfo("http://admin:p/ass@:::"), "http://***@:::");
    assert_eq!(redact_userinfo("admin:hunter2@:::"), "***@:::");

    for input in [
        "http:/admin:hunter2@192.168.1.201",
        "http://admin:p/ass@:::",
    ] {
        let err = DeviceUrl::parse(input).expect_err("malformed URL should be rejected");
        let message = err.to_string();
        assert!(!message.contains("hunter2"), "{message}");
        assert!(!message.contains("p/ass"), "{message}");
        assert!(message.contains("***@"), "{message}");
    }
}

#[test]
fn redact_userinfo_stops_at_query_and_fragment_boundaries() {
    for unchanged in [
        "http://:::/measures?email=user@example.com",
        "http://:::/measures#section@1",
        "http://::1/measures?email=user@example.com",
        "http://:8080/measures?email=user@example.com",
        "http://192.168.1.201:99999/measures?email=user@example.com",
        "http://[::1]:8080/measures#section@1",
    ] {
        assert_eq!(redact_userinfo(unchanged), unchanged, "{unchanged}");
    }

    assert_eq!(
        redact_userinfo("http://admin:p/ass@:::/measures?email=user@example.com#section@1"),
        "http://***@:::/measures?email=user@example.com#section@1"
    );
}

#[test]
fn redact_userinfo_masks_passwords_containing_slash_and_query_or_fragment_delimiters() {
    for (input, expected) in [
        (
            "http://admin:p/a?ss@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        (
            "http://admin:p/a#ss@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        (
            "http://admin:p/a?ss@192.168.1.201/measures?email=user@example.com",
            "http://***@192.168.1.201/measures?email=user@example.com",
        ),
        (
            "http://admin:p/a#ss@192.168.1.201/measures#section@1",
            "http://***@192.168.1.201/measures#section@1",
        ),
        (
            "http://admin:p?a/b@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        ("admin:p/a?ss@192.168.1.201", "***@192.168.1.201"),
    ] {
        assert_eq!(redact_userinfo(input), expected, "{input}");
    }

    for (input, secret) in [
        ("http://admin:p/a?ss@192.168.1.201", "p/a?ss"),
        ("http://admin:p/a#ss@192.168.1.201", "p/a#ss"),
        ("http://admin:p?a/b@192.168.1.201", "p?a/b"),
        ("admin:p/a?ss@192.168.1.201", "p/a?ss"),
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentialed URL must be rejected");
        let message = err.to_string();
        assert!(!message.contains(secret), "{input}: {message}");
        assert!(message.contains("***@"), "{input}: {message}");
    }
}

#[test]
fn redact_userinfo_masks_empty_username_and_multi_delimiter_passwords() {
    for (input, expected) in [
        ("http://:hunter2@192.168.1.201", "http://***@192.168.1.201"),
        ("http://:p/a?ss@192.168.1.201", "http://***@192.168.1.201"),
        ("http://:p?a/b@192.168.1.201", "http://***@192.168.1.201"),
        ("http://:p?a/b?c@192.168.1.201", "http://***@192.168.1.201"),
        (
            "http://admin:p?a/b?c@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        (
            "http://admin:p?a/b#c@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        (
            "http://admin:p?a/b?c@192.168.1.201/measures?email=user@example.com",
            "http://***@192.168.1.201/measures?email=user@example.com",
        ),
        (
            "http://admin:p?a/b#c@192.168.1.201/measures#section@1",
            "http://***@192.168.1.201/measures#section@1",
        ),
        (
            "http://admin:p?a/b?c@d@192.168.1.201/measures?email=user@example.com",
            "http://***@192.168.1.201/measures?email=user@example.com",
        ),
    ] {
        assert_eq!(redact_userinfo(input), expected, "{input}");
    }

    for (input, secret) in [
        ("http://:p/a?ss@192.168.1.201", "p/a?ss"),
        ("http://:p?a/b@192.168.1.201", "p?a/b"),
        ("http://admin:p?a/b?c@192.168.1.201", "p?a/b?c"),
        ("http://admin:p?a/b#c@192.168.1.201", "p?a/b#c"),
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentialed URL must be rejected");
        let message = err.to_string();
        assert!(!message.contains(secret), "{input}: {message}");
        assert!(message.contains("***@"), "{input}: {message}");
    }
}

#[test]
fn redact_userinfo_masks_passwords_containing_query_or_fragment_delimiters() {
    for (input, expected) in [
        (
            "http://admin:p?ss@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        (
            "http://admin:p#ss@192.168.1.201",
            "http://***@192.168.1.201",
        ),
        ("admin:p?ss@192.168.1.201", "***@192.168.1.201"),
        ("admin:p#ss@192.168.1.201", "***@192.168.1.201"),
        (
            "http://admin:p?ss@192.168.1.201/measures?email=user@example.com",
            "http://***@192.168.1.201/measures?email=user@example.com",
        ),
        (
            "http://admin:p#ss@192.168.1.201/measures#section@1",
            "http://***@192.168.1.201/measures#section@1",
        ),
    ] {
        assert_eq!(redact_userinfo(input), expected, "{input}");
    }

    for (input, secret) in [
        ("http://admin:p?ss@192.168.1.201", "p?ss"),
        ("http://admin:p#ss@192.168.1.201", "p#ss"),
        ("admin:p?ss@192.168.1.201", "p?ss"),
        ("admin:p#ss@192.168.1.201", "p#ss"),
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentialed URL must be rejected");
        let message = err.to_string();
        assert!(!message.contains(secret), "{input}: {message}");
        assert!(message.contains("***@"), "{input}: {message}");
    }
}
