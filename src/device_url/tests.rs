//! Tests for [`DeviceUrl`] parsing, normalization, validation boundaries,
//! interop traits, and read-only field accessors.

use std::collections::{BTreeSet, HashSet};

use super::*;

#[test]
fn normalizes_bare_host_to_http_base_url() {
    let url = DeviceUrl::parse("192.168.1.201").expect("URL should normalize");

    assert_eq!(url.as_str(), "http://192.168.1.201/");
}

#[test]
fn normalizes_bare_host_with_port_to_http_base_url() {
    let url = DeviceUrl::parse("localhost:9925").expect("URL should normalize");

    assert_eq!(url.as_str(), "http://localhost:9925/");
}

#[test]
fn accepts_http_and_https_schemes() {
    let http = DeviceUrl::parse("http://192.168.1.201").expect("URL should normalize");
    let https = DeviceUrl::parse("https://airgradient.local").expect("URL should normalize");

    assert_eq!(http.as_str(), "http://192.168.1.201/");
    assert_eq!(https.as_str(), "https://airgradient.local/");
}

#[test]
fn rejects_unsupported_schemes() {
    for (input, expected) in [
        ("ftp://192.168.1.201", "ftp"),
        ("file:///etc/passwd", "file"),
        ("file:/etc/passwd", "file"),
        ("FILE:///etc/passwd", "file"),
    ] {
        let err = DeviceUrl::parse(input).expect_err("URL should be rejected");

        assert!(
            matches!(err, DeviceUrlError::UnsupportedScheme { ref scheme } if scheme == expected),
            "{input}: got {err:?}"
        );
    }
}

#[test]
fn strips_path_query_and_fragment() {
    let url = DeviceUrl::parse("http://192.168.1.201/foo/bar?debug=true#latest")
        .expect("URL should normalize");

    assert_eq!(url.as_str(), "http://192.168.1.201/");
}

#[test]
fn rejects_urls_that_embed_credentials() {
    for input in [
        "http://admin:hunter2@192.168.1.201",
        "https://admin@airgradient.local",
        "admin:hunter2@192.168.1.201",
    ] {
        let err = DeviceUrl::parse(input).expect_err("credentials should be rejected");

        assert!(matches!(err, DeviceUrlError::CredentialsInUrl), "{input}");
    }
}

#[test]
fn credential_rejection_message_does_not_leak_the_password() {
    let err = DeviceUrl::parse("http://admin:hunter2@192.168.1.201")
        .expect_err("credentials should be rejected");

    assert!(!err.to_string().contains("hunter2"));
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
    assert_eq!(
        redact_userinfo("http://:::/measures?email=user@example.com"),
        "http://:::/measures?email=user@example.com"
    );
    assert_eq!(
        redact_userinfo("http://:::/measures#section@1"),
        "http://:::/measures#section@1"
    );
    assert_eq!(
        redact_userinfo("http://192.168.1.201:99999/measures?email=user@example.com"),
        "http://192.168.1.201:99999/measures?email=user@example.com"
    );
    assert_eq!(
        redact_userinfo("http://[::1]:8080/measures#section@1"),
        "http://[::1]:8080/measures#section@1"
    );
    assert_eq!(
        redact_userinfo("http://admin:p/ass@:::/measures?email=user@example.com#section@1"),
        "http://***@:::/measures?email=user@example.com#section@1"
    );
}

#[test]
fn redact_userinfo_masks_passwords_containing_slash_and_query_or_fragment_delimiters() {
    assert_eq!(
        redact_userinfo("http://admin:p/a?ss@192.168.1.201"),
        "http://***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("http://admin:p/a#ss@192.168.1.201"),
        "http://***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("http://admin:p/a?ss@192.168.1.201/measures?email=user@example.com"),
        "http://***@192.168.1.201/measures?email=user@example.com"
    );
    assert_eq!(
        redact_userinfo("http://admin:p/a#ss@192.168.1.201/measures#section@1"),
        "http://***@192.168.1.201/measures#section@1"
    );
    assert_eq!(
        redact_userinfo("http://admin:p?a/b@192.168.1.201"),
        "http://***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("admin:p/a?ss@192.168.1.201"),
        "***@192.168.1.201"
    );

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
fn redact_userinfo_masks_passwords_containing_query_or_fragment_delimiters() {
    assert_eq!(
        redact_userinfo("http://admin:p?ss@192.168.1.201"),
        "http://***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("http://admin:p#ss@192.168.1.201"),
        "http://***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("admin:p?ss@192.168.1.201"),
        "***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("admin:p#ss@192.168.1.201"),
        "***@192.168.1.201"
    );
    assert_eq!(
        redact_userinfo("http://admin:p?ss@192.168.1.201/measures?email=user@example.com"),
        "http://***@192.168.1.201/measures?email=user@example.com"
    );
    assert_eq!(
        redact_userinfo("http://admin:p#ss@192.168.1.201/measures#section@1"),
        "http://***@192.168.1.201/measures#section@1"
    );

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

#[test]
fn rejects_leading_slash_and_empty_authority_inputs() {
    for input in [
        "/measures/current",
        "/etc/passwd",
        "//192.168.1.201",
        "\\host",
        "\\\\host",
        "http:///192.168.1.201",
        "https:///192.168.1.201",
        "http://\\192.168.1.201",
        "http:/192.168.1.201",
        "http:/admin:hunter2@192.168.1.201",
        "https:8443",
        "http:8080",
        "HTTP:8080",
        "HTTPS:airgradient.local",
        "http:192.168.1.201",
        "http:admin:hunter2@192.168.1.201",
        "http:",
        "HTTP:///192.168.1.201",
        "HTTPS:///192.168.1.201",
    ] {
        let err = DeviceUrl::parse(input).expect_err("empty-authority input must be rejected");
        assert!(
            matches!(err, DeviceUrlError::Invalid { .. }),
            "{input}: got {err:?}"
        );
        assert!(!err.to_string().contains("hunter2"), "{input}: {err}");
    }
}

#[test]
fn rejects_embedded_control_characters_used_for_url_smuggling() {
    for input in [
        "http://\t/192.168.1.201",
        "http://\n\\192.168.1.201",
        "http://\r/192.168.1.201",
        "http://192.168.\n1.201",
        "192.168.\t1.201",
        "http:\t/192.168.1.201",
        "http://192.168.1.201\x00",
        "http://admin:hunter2@\t192.168.1.201",
    ] {
        let err = DeviceUrl::parse(input).expect_err("embedded control char must be rejected");
        assert!(
            matches!(
                err,
                DeviceUrlError::Invalid {
                    source: url::ParseError::InvalidDomainCharacter,
                    ..
                }
            ),
            "{input:?}: got {err:?}"
        );
        assert!(!err.to_string().contains("hunter2"), "{input:?}: {err}");
    }
}

#[test]
fn accepts_leading_and_trailing_whitespace_around_valid_address() {
    let url = DeviceUrl::parse(" \t\r\n 192.168.1.201 \r\n\t ")
        .expect("outer whitespace should be trimmed before validation");

    assert_eq!(url.as_str(), "http://192.168.1.201/");
}

#[test]
fn exposes_scheme_host_and_port_accessors() {
    let http_default = DeviceUrl::parse("192.168.1.201").unwrap();
    assert_eq!(http_default.scheme(), "http");
    assert_eq!(http_default.host_str(), Some("192.168.1.201"));
    assert_eq!(http_default.port_or_known_default(), Some(80));

    let https_default = DeviceUrl::parse("https://airgradient.local").unwrap();
    assert_eq!(https_default.scheme(), "https");
    assert_eq!(https_default.host_str(), Some("airgradient.local"));
    assert_eq!(https_default.port_or_known_default(), Some(443));

    let custom_port = DeviceUrl::parse("http://localhost:9925/measures/current").unwrap();
    assert_eq!(custom_port.scheme(), "http");
    assert_eq!(custom_port.host_str(), Some("localhost"));
    assert_eq!(custom_port.port_or_known_default(), Some(9925));
}

#[test]
fn supports_standard_interop_traits_ordering_and_hashing() {
    let from_str: DeviceUrl = "192.168.1.201".parse().expect("FromStr should succeed");
    let try_from =
        DeviceUrl::try_from("http://192.168.1.201/ignored").expect("TryFrom<&str> should succeed");
    assert_eq!(from_str, try_from);
    assert_eq!(from_str.as_ref(), "http://192.168.1.201/");
    assert_eq!(from_str.to_string(), "http://192.168.1.201/");

    assert!("ftp://192.168.1.201".parse::<DeviceUrl>().is_err());
    assert!(DeviceUrl::try_from("http://user:pass@192.168.1.201").is_err());

    let other = DeviceUrl::parse("https://airgradient.local").unwrap();
    let mut hash_set = HashSet::new();
    hash_set.insert(from_str.clone());
    hash_set.insert(try_from);
    hash_set.insert(other.clone());
    assert_eq!(hash_set.len(), 2);

    let ordered: Vec<_> = BTreeSet::from([other.clone(), from_str.clone()])
        .into_iter()
        .collect();
    assert_eq!(ordered, vec![from_str, other]);
}

#[test]
fn builds_exact_current_measures_endpoint() {
    let base = DeviceUrl::parse("http://192.168.1.201/foo?ignored=true#fragment")
        .expect("URL should normalize");

    assert_eq!(
        base.measures_endpoint().as_str(),
        "http://192.168.1.201/measures/current"
    );
}

#[test]
fn parsing_is_idempotent_so_a_stored_url_survives_a_round_trip() {
    // The config file holds the normalized form; reading it back and
    // re-parsing must not change it, or a `config show` would disagree
    // with what was written.
    let once = DeviceUrl::parse("192.168.1.201/whatever?x=1").expect("URL should normalize");
    let twice = DeviceUrl::parse(once.as_str()).expect("normalized URL should re-parse");

    assert_eq!(once, twice);
}

#[test]
fn blank_and_absent_addresses_both_read_as_unset() {
    // Not an error: the user simply has no device configured yet, and each
    // caller turns this into its own guidance.
    for blank in [None, Some(""), Some("   "), Some("\t\n ")] {
        assert_eq!(
            DeviceUrl::parse_optional(blank).expect("blank is not an error"),
            None,
            "{blank:?} should read as unset"
        );
    }
}

#[test]
fn a_padded_address_is_accepted_rather_than_rejected() {
    // A stored value with stray whitespace is a real address that happens
    // to have been pasted with spaces, not a malformed one.
    let padded = DeviceUrl::parse_optional(Some("  192.168.1.201  "))
        .expect("padding should not make an address invalid")
        .expect("a padded address is still an address");

    assert_eq!(padded, DeviceUrl::parse("192.168.1.201").unwrap());
}

#[test]
fn a_genuinely_bad_address_is_still_an_error() {
    assert!(DeviceUrl::parse_optional(Some("http://user:pass@host")).is_err());
}
