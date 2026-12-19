//! The crate's library surface, shared by the binary and the integration tests.
//!
//! Each module owns one boundary: [`device`] the LAN HTTP client, [`config`]
//! the shared desktop config file, [`history`] the append-only reading log
//! behind trends and charts, [`sensors`] the payload-to-reading translation,
//! [`output`] the one-shot renderers, [`terminal_text`] terminal escape
//! sanitization for untrusted text, [`tui`] the interactive dashboard, and
//! [`cli`] the argument parsing and dispatch that tie them together.
//!
//! [`device_url`] and [`refresh_interval`] sit below all of them: they are the
//! rules about what a device address and a refresh cadence are, depended on by
//! both the modules that use one and the module that stores one, so that
//! neither depends on the other.
//!
//! The core reading pipeline runs [`DeviceUrl`] -> [`DeviceClient`] ->
//! [`parse_snapshot`] (composed by [`fetch_snapshot`]), producing a
//! [`SensorSnapshot`] that [`metrics`] turns into typed [`Metrics`] rows for
//! [`output`], [`history`], and [`tui`].
//!
//! ```no_run
//! use airgradient_cli::{
//!     DeviceUrl, FetchSettings, MetricId, fetch_snapshot, metrics,
//! };
//!
//! # async fn poll_monitor() -> Result<(), Box<dyn std::error::Error>> {
//! let url = DeviceUrl::parse("192.168.1.201")?;
//! let client = FetchSettings::default().build_client()?;
//! let snapshot = fetch_snapshot(&client, &url).await?;
//! let rows = metrics(&snapshot, None);
//! println!(
//!     "AQI {} ({}), CO2 {}",
//!     rows.aqi().display_value(),
//!     rows.aqi().status.label(),
//!     rows.get(MetricId::Co2).reading_text(),
//! );
//! # Ok(())
//! # }
//! ```

mod atomic_file;
pub mod cli;
pub mod config;
pub mod device;
pub mod device_url;
pub mod history;
pub mod output;
pub mod refresh_interval;
pub mod sensors;
pub mod terminal_text;
pub mod tui;

pub use config::{Config, ConfigError};
pub use device::{DeviceClient, DeviceError, FetchSettings};
pub use device_url::{DeviceUrl, DeviceUrlError};
pub use output::OutputMetadata;
pub use refresh_interval::{OutOfRange, ParseRefreshIntervalError, RefreshInterval};
pub use sensors::{
    Metric, MetricId, Metrics, SensorSnapshot, Status, Trend, metrics, parse_snapshot,
};

/// Fetches `/measures/current` from `base_url` with `client` and parses the
/// response into a normalized [`SensorSnapshot`].
///
/// Composes [`DeviceClient::fetch_current_measures`] and [`parse_snapshot`] at
/// the crate root so [`device`] stays decoupled from [`sensors`].
pub async fn fetch_snapshot(
    client: &DeviceClient,
    base_url: &DeviceUrl,
) -> Result<SensorSnapshot, DeviceError> {
    let payload = client.fetch_current_measures(base_url).await?;
    Ok(parse_snapshot(&payload))
}

#[cfg(test)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;

    #[tokio::test]
    async fn fetch_snapshot_composes_device_fetch_and_sensor_parsing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "rco2": 612,
                "pm02": 7.4,
                "pm02Compensated": 5.1,
                "atmpCompensated": 22.6,
                "rhumCompensated": 48.1
            })))
            .expect(1)
            .mount(&server)
            .await;

        let url = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
        let client = FetchSettings::default()
            .build_client()
            .expect("client should build");

        let snapshot = fetch_snapshot(&client, &url)
            .await
            .expect("fetch_snapshot should succeed");
        let rows = metrics(&snapshot, None);

        assert_eq!(snapshot.co2, Some(612.0));
        assert_eq!(snapshot.pm25, Some(5.1));
        assert_eq!(snapshot.aqi, Some(28.0));
        assert_eq!(rows.aqi().status, Status::Good);
        assert_eq!(rows.get(MetricId::Co2).trend, Trend::Unknown);
        server.verify().await;
    }

    #[tokio::test]
    async fn fetch_snapshot_propagates_device_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/measures/current"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let url = DeviceUrl::parse(&server.uri()).expect("URL should normalize");
        let client = FetchSettings::default()
            .build_client()
            .expect("client should build");

        let err = fetch_snapshot(&client, &url)
            .await
            .expect_err("HTTP 503 should surface as DeviceError");

        assert!(matches!(
            err,
            DeviceError::NonSuccessStatus { status, .. } if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
        ));
    }
}
