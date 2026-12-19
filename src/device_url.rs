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

use std::{fmt, str::FromStr};

#[cfg(test)]
mod tests;

use thiserror::Error;
use url::Url;

/// The single endpoint this tool talks to.
const CURRENT_MEASURES_PATH: &str = "measures/current";

/// A validated AirGradient device address: `scheme://host[:port]/`.
///
/// Construct with [`DeviceUrl::parse`]. The inner [`Url`] is private on
/// purpose — a caller that could edit it could reintroduce the path, query, or
/// credentials this type exists to have removed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

    /// The validated URL scheme (`"http"` or `"https"`).
    pub fn scheme(&self) -> &str {
        self.0.scheme()
    }

    /// The validated host component, if present.
    pub fn host_str(&self) -> Option<&str> {
        self.0.host_str()
    }

    /// The explicit port, or the known default port (`80` for `http`, `443` for
    /// `https`).
    pub fn port_or_known_default(&self) -> Option<u16> {
        self.0.port_or_known_default()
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

impl AsRef<str> for DeviceUrl {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl FromStr for DeviceUrl {
    type Err = DeviceUrlError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl TryFrom<&str> for DeviceUrl {
    type Error = DeviceUrlError;

    fn try_from(input: &str) -> Result<Self, Self::Error> {
        Self::parse(input)
    }
}

/// Masks a `user:password@` prefix so a rejected or stored URL can be echoed
/// back safely.
///
/// `Url::parse` failed for this string (or rejected it before parsing), so we
/// cannot rely on the parser to locate userinfo. Recognizes `scheme://`,
/// `scheme:/`, and schemeless prefixes, stops at `?`/`#` query and fragment
/// boundaries when `@` precedes them so query/fragment `@` after a path stays
/// untouched, and falls back to scanning up to the first `/` when no `/`
/// preceded `?`/`#` so passwords containing `?` or `#` cannot leak.
pub(crate) fn redact_userinfo(input: &str) -> String {
    let (prefix, rest) = input.split_at(scheme_prefix_len(input));
    let query_or_fragment = rest.find(['?', '#']).unwrap_or(rest.len());
    let (authority_and_path, suffix) = rest.split_at(query_or_fragment);

    if let Some(index) = authority_and_path.rfind('@') {
        return format!("{prefix}***@{}{suffix}", &authority_and_path[index + 1..]);
    }

    // If `?` or `#` appeared before any path separator `/`, it may sit inside
    // an unencoded password (`http://user:p?ss@host`, `http://user:p#ss@host`)
    // rather than starting a query or fragment after a path.
    if !authority_and_path.contains('/') {
        let before_path = rest.split_once('/').map_or(rest, |(head, _)| head);
        if let Some(index) = before_path.rfind('@') {
            return format!("{prefix}***@{}", &rest[index + 1..]);
        }
    }

    input.to_owned()
}

/// Normalizes raw input into a candidate string for `Url::parse`, rejecting
/// embedded control characters, leading slashes/backslashes, and single-slash
/// scheme typos that WHATWG `Url::parse` would otherwise strip or coerce into
/// a hostname.
fn prepare_parse_input(trimmed: &str) -> Result<String, url::ParseError> {
    // WHATWG `Url::parse` (§4.3) silently strips ASCII `\t`, `\r`, and `\n`
    // anywhere in the input, which would let inputs like `http://\t/host`
    // bypass the empty-authority slash/backslash guards below.
    if trimmed.chars().any(char::is_control) {
        return Err(url::ParseError::InvalidDomainCharacter);
    }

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
