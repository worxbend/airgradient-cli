//! What counts as a device address, and what one can be asked for.
//!
//! This is the rule about AirGradient device URLs, and nothing else — no HTTP
//! client, no config file, no I/O. It sits below both [`crate::device`] (which
//! makes requests to one) and [`crate::config`] (which stores one) so that
//! neither has to depend on the other to agree on what a valid address is.
//!
//! Everything here is defensive because the peer is a device on a local
//! network that the user named and this tool cannot vouch for. A [`DeviceUrl`]
//! can only be built by [`DeviceUrl::parse`], so anything holding one already
//! knows it is an `http`/`https` address with no credentials and no path — the
//! rest of the program never re-checks and never has to.

use std::fmt;

use thiserror::Error;
use url::Url;

/// The single endpoint this tool talks to.
const CURRENT_MEASURES_PATH: &str = "measures/current";

/// A validated AirGradient device address: `scheme://host[:port]/`.
///
/// Construct with [`DeviceUrl::parse`]. The inner [`Url`] is private on
/// purpose — a caller that could edit it could reintroduce the path, query, or
/// credentials this type exists to have removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceUrl(Url);

#[derive(Debug, Error)]
pub enum DeviceUrlError {
    #[error("invalid device URL `{input}`")]
    Invalid {
        input: String,
        #[source]
        source: url::ParseError,
    },

    #[error("unsupported device URL scheme `{scheme}`; expected http or https")]
    UnsupportedScheme { scheme: String },

    #[error(
        "device URL must not embed credentials; remove the `user:password@` part before the host"
    )]
    CredentialsInUrl,
}

impl DeviceUrl {
    /// Turns whatever the user typed into a bare `scheme://host[:port]/` base
    /// address.
    ///
    /// A bare host gets `http://` prepended, so `192.168.1.201` works. Anything
    /// after the host is dropped (path, query, fragment) because the only
    /// endpoint this tool talks to is the one [`DeviceUrl::measures_endpoint`]
    /// appends.
    ///
    /// URLs that embed credentials (`http://user:pass@host`) are rejected
    /// rather than stored: the address is written to the config file in
    /// plaintext and printed by `config show`, `--json`, the TUI status line,
    /// and every error message, so a password in it would end up in shell
    /// scrollback and pasted bug reports.
    pub fn parse(input: &str) -> Result<Self, DeviceUrlError> {
        let trimmed = input.trim();
        let parse_input =
            prepare_parse_input(trimmed).map_err(|source| DeviceUrlError::Invalid {
                input: redact_userinfo(input),
                source,
            })?;

        let mut url = Url::parse(&parse_input).map_err(|source| DeviceUrlError::Invalid {
            input: redact_userinfo(input),
            source,
        })?;

        match url.scheme() {
            "http" | "https" => {}
            scheme => {
                return Err(DeviceUrlError::UnsupportedScheme {
                    scheme: scheme.to_owned(),
                });
            }
        }

        if !url.username().is_empty() || url.password().is_some() {
            return Err(DeviceUrlError::CredentialsInUrl);
        }

        url.set_path("");
        url.set_query(None);
        url.set_fragment(None);

        Ok(Self(url))
    }

    /// The full URL of this device's current-measurements endpoint.
    pub fn measures_endpoint(&self) -> Url {
        let mut endpoint = self.0.clone();
        endpoint
            .path_segments_mut()
            .expect("http and https URLs support path segments")
            .clear()
            .extend(CURRENT_MEASURES_PATH.split('/'));
        endpoint.set_query(None);
        endpoint.set_fragment(None);
        endpoint
    }

    /// The address as stored and displayed, with its trailing slash.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Interprets a stored or overridden address, where blank means "unset".
    ///
    /// Both halves of that rule live here rather than at each call site: a
    /// value that is missing, empty, or only whitespace is `Ok(None)` — the
    /// user has not configured a device, which is not an error — and anything
    /// else must be a valid [`DeviceUrl`].
    ///
    /// Callers differ in what they do with each outcome (the CLI turns `None`
    /// into missing-config guidance, the dashboard shows an unconfigured
    /// status, the config editor clears the field), which is why this answers
    /// the question rather than deciding the response.
    pub fn parse_optional(value: Option<&str>) -> Result<Option<Self>, DeviceUrlError> {
        match value.map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) => Self::parse(url).map(Some),
            None => Ok(None),
        }
    }
}

impl fmt::Display for DeviceUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Masks a `user:password@` prefix so a rejected URL can be echoed back safely.
///
/// `Url::parse` failed for this string (or rejected it before parsing), so we
/// cannot rely on the parser to locate userinfo. Recognizes `scheme://`,
/// `scheme:/`, and schemeless prefixes, stops at `?`/`#` query and fragment
/// boundaries, and masks everything up to the last `@` before that boundary so
/// malformed passwords containing `/` cannot leak.
pub(crate) fn redact_userinfo(input: &str) -> String {
    let (prefix, rest) = input.split_at(scheme_prefix_len(input));
    let query_or_fragment = rest.find(['?', '#']).unwrap_or(rest.len());
    let (authority_and_path, suffix) = rest.split_at(query_or_fragment);

    match authority_and_path.rfind('@') {
        Some(index) => format!("{prefix}***@{}{suffix}", &authority_and_path[index + 1..]),
        None => input.to_owned(),
    }
}

/// Normalizes raw input into a candidate string for `Url::parse`, rejecting
/// leading slashes/backslashes and single-slash scheme typos that WHATWG
/// `Url::parse` would otherwise coerce into a hostname.
fn prepare_parse_input(trimmed: &str) -> Result<String, url::ParseError> {
    if let Some((scheme, rest)) = trimmed.split_once(':')
        && is_valid_scheme(scheme)
    {
        if let Some(after_slashes) = rest.strip_prefix("//") {
            if after_slashes.starts_with(['/', '\\']) {
                return Err(url::ParseError::EmptyHost);
            }
            return Ok(trimmed.to_owned());
        }
        if rest.starts_with(['/', '\\']) {
            return Err(url::ParseError::EmptyHost);
        }
    }

    if trimmed.starts_with(['/', '\\']) {
        return Err(url::ParseError::EmptyHost);
    }

    Ok(format!("http://{trimmed}"))
}

fn scheme_prefix_len(input: &str) -> usize {
    let trimmed_start = input.trim_start();
    let ws_len = input.len() - trimmed_start.len();
    let Some((scheme, rest)) = trimmed_start.split_once(':') else {
        return ws_len;
    };
    if !is_valid_scheme(scheme) {
        return ws_len;
    }

    if rest.starts_with("//") {
        ws_len + scheme.len() + 3
    } else if rest.starts_with('/') {
        ws_len + scheme.len() + 2
    } else {
        ws_len
    }
}

fn is_valid_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

#[cfg(test)]
mod tests {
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
        let err = DeviceUrl::parse("ftp://192.168.1.201").expect_err("URL should be rejected");

        assert!(matches!(
            err,
            DeviceUrlError::UnsupportedScheme { scheme } if scheme == "ftp"
        ));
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
        let err = DeviceUrl::parse("http://admin:hunter2@:::/measures")
            .expect_err("URL should be rejected");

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
            redact_userinfo("http://admin:p/ass@:::/measures?email=user@example.com#section@1"),
            "http://***@:::/measures?email=user@example.com#section@1"
        );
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
}
