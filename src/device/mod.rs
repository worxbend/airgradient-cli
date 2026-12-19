//! The network boundary: fetching measurements from a device.
//!
//! What counts as a valid device address is not decided here — that is
//! [`crate::device_url`], which this module and the config file both depend on
//! rather than on each other. This module only makes requests.
//!
//! Everything it does defensively is because the peer is a device on a local
//! network that the user named and this tool cannot vouch for. Hence a request
//! timeout, a hard cap on the response body, no redirect following, and no
//! ambient proxy usage — encapsulated in [`DeviceClient`] so callers cannot
//! accidentally pass an unhardened HTTP client.

#[cfg(test)]
mod tests;

use std::time::Duration;

use reqwest::{Client, StatusCode, redirect};
use serde_json::Value;
use thiserror::Error;
use url::Url;

use crate::device_url::DeviceUrl;

const DEFAULT_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Largest `/measures/current` body we are willing to hold in memory.
///
/// A real device answers with a JSON object of a few hundred bytes. The cap
/// exists so a broken or hostile responder cannot make the CLI buffer an
/// unbounded body: the request timeout limits how *long* a transfer may take,
/// which on a fast LAN is still hundreds of megabytes.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchSettings {
    timeout: Duration,
}

impl FetchSettings {
    pub const fn new(timeout: Duration) -> Self {
        Self { timeout }
    }

    /// Creates fetch settings with a positive timeout, returning `None` when
    /// `timeout` is zero so boundary callers can reject instant-expiry
    /// durations up front.
    pub const fn try_new(timeout: Duration) -> Option<Self> {
        if timeout.is_zero() {
            None
        } else {
            Some(Self { timeout })
        }
    }

    pub const fn timeout(self) -> Duration {
        self.timeout
    }

    /// Builds a hardened [`DeviceClient`] that carries the LAN-only HTTP
    /// invariants (request timeout, no redirects, no ambient proxies) at the
    /// type level.
    pub fn build_client(self) -> Result<DeviceClient, DeviceError> {
        DeviceClient::new(self)
    }

    /// Builds the raw HTTP client used for device requests.
    ///
    /// Prefer [`Self::build_client`] so the hardened invariants stay
    /// encapsulated in [`DeviceClient`].
    #[deprecated(
        note = "use FetchSettings::build_client to keep LAN-only HTTP invariants encapsulated in DeviceClient"
    )]
    pub fn client(self) -> Result<Client, DeviceError> {
        self.build_reqwest_client()
    }

    /// Builds the underlying `reqwest::Client` with LAN-only hardening.
    ///
    /// Redirects are disabled on purpose. The tool talks to exactly one
    /// endpoint on a device the user named; following a `302 Location:` would
    /// let that device point the CLI at any other host on the user's network,
    /// which turns this into a request-forgery tool. A redirect now surfaces as
    /// [`DeviceError::NonSuccessStatus`] instead.
    ///
    /// Proxies are also disabled (`.no_proxy()`): AirGradient monitors are
    /// queried directly on the local LAN, so ambient `HTTP_PROXY`/`HTTPS_PROXY`
    /// or `ALL_PROXY` environment variables must neither intercept requests nor
    /// leak private LAN addresses to an external proxy.
    fn build_reqwest_client(self) -> Result<Client, DeviceError> {
        Client::builder()
            .timeout(self.timeout)
            .redirect(redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(DeviceError::ClientBuild)
    }
}

impl Default for FetchSettings {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_FETCH_TIMEOUT,
        }
    }
}

/// An HTTP client hardened for direct LAN requests to AirGradient monitors.
///
/// Constructed only from [`FetchSettings`], so holding a `DeviceClient`
/// guarantees the request timeout, disabled redirects, and `.no_proxy()`
/// policy without leaking `reqwest::Client` across module boundaries.
#[derive(Debug, Clone)]
pub struct DeviceClient {
    client: Client,
}

impl DeviceClient {
    pub fn new(settings: FetchSettings) -> Result<Self, DeviceError> {
        let client = settings.build_reqwest_client()?;
        Ok(Self { client })
    }

    pub async fn fetch_current_measures(&self, base_url: &DeviceUrl) -> Result<Value, DeviceError> {
        fetch_with_reqwest_client(&self.client, base_url).await
    }
}

#[derive(Debug, Error)]
pub enum DeviceError {
    #[error("failed to build HTTP client")]
    ClientBuild(#[source] reqwest::Error),

    #[error("failed to request AirGradient measurements from {url}")]
    Request {
        url: Url,
        #[source]
        source: reqwest::Error,
    },

    #[error("AirGradient device returned non-success status {status} from {url}")]
    NonSuccessStatus { url: Url, status: StatusCode },

    #[error("AirGradient device at {url} sent more than {limit} bytes of measurements")]
    ResponseTooLarge { url: Url, limit: usize },

    #[error("failed to parse AirGradient measurements JSON from {url}")]
    JsonParse {
        url: Url,
        #[source]
        source: serde_json::Error,
    },
}

impl DeviceError {
    /// Whether this error occurred while polling the remote device rather than
    /// during local HTTP client construction.
    ///
    /// Waybar uses this to decide whether a cached reading may be shown as
    /// `stale` instead of `offline`. The match is intentionally exhaustive so
    /// adding a new variant forces an explicit classification here.
    pub const fn is_poll_failure(&self) -> bool {
        match self {
            Self::ClientBuild(_) => false,
            Self::Request { .. }
            | Self::NonSuccessStatus { .. }
            | Self::ResponseTooLarge { .. }
            | Self::JsonParse { .. } => true,
        }
    }
}

#[deprecated(note = "use DeviceClient::fetch_current_measures to enforce LAN-only HTTP invariants")]
pub async fn fetch_current_measures_with_client(
    client: &Client,
    base_url: &DeviceUrl,
) -> Result<Value, DeviceError> {
    fetch_with_reqwest_client(client, base_url).await
}

async fn fetch_with_reqwest_client(
    client: &Client,
    base_url: &DeviceUrl,
) -> Result<Value, DeviceError> {
    let endpoint = base_url.measures_endpoint();

    let response = client
        .get(endpoint.clone())
        .send()
        .await
        .map_err(|source| DeviceError::Request {
            url: endpoint.clone(),
            source,
        })?;

    let status = response.status();
    if !status.is_success() {
        return Err(DeviceError::NonSuccessStatus {
            url: endpoint,
            status,
        });
    }

    let body = read_body_capped(response, &endpoint).await?;

    // Require a top-level JSON object so scalar/array 200 OK responses (like
    // `null`, `true`, `42`, `"ok"`, `[]`) fail here instead of parsing as an
    // all-empty `SensorSnapshot` that poisons history and stale fallbacks.
    serde_json::from_slice::<serde_json::Map<String, Value>>(&body)
        .map(Value::Object)
        .map_err(|source| DeviceError::JsonParse {
            url: endpoint,
            source,
        })
}

/// Reads a response body into memory, refusing to grow past [`MAX_RESPONSE_BYTES`].
///
/// `Response::json`/`Response::bytes` buffer whatever the peer sends, so they
/// are not usable here. This reads the body one chunk at a time and bails out
/// as soon as the total would exceed the cap; the advertised `Content-Length`,
/// when present, lets us refuse before reading anything at all.
async fn read_body_capped(
    mut response: reqwest::Response,
    endpoint: &Url,
) -> Result<Vec<u8>, DeviceError> {
    let too_large = || DeviceError::ResponseTooLarge {
        url: endpoint.clone(),
        limit: MAX_RESPONSE_BYTES,
    };

    if response
        .content_length()
        .is_some_and(|length| u64::try_from(MAX_RESPONSE_BYTES).is_ok_and(|limit| length > limit))
    {
        return Err(too_large());
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|source| DeviceError::Request {
            url: endpoint.clone(),
            source,
        })?
    {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(too_large());
        }

        body.extend_from_slice(&chunk);
    }

    Ok(body)
}
