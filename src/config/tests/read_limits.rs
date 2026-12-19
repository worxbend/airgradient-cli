//! Tests for config read size bounds, UTF-8 validation, device-node
//! rejection, and `read_server_url` drift tolerance.

use std::fs;

use super::super::*;

#[test]
fn config_reads_accept_exact_size_limit_and_reject_oversized_or_non_utf8_files() {
    let temp_dir = tempfile::tempdir().unwrap();
    let max_bytes = usize::try_from(MAX_CONFIG_BYTES).expect("MAX_CONFIG_BYTES fits in usize");

    let prefix = r#"{"theme":"nord","pad":""#;
    let suffix = r#""}"#;
    let exact_pad = max_bytes - prefix.len() - suffix.len();

    let exact_path = temp_dir.path().join("exact.json");
    let exact_payload = format!("{prefix}{}{suffix}", "a".repeat(exact_pad));
    assert_eq!(exact_payload.len(), max_bytes);
    fs::write(&exact_path, &exact_payload).unwrap();

    assert_eq!(read_config(&exact_path).unwrap().theme, "nord");
    assert_eq!(
        read_display_config(&exact_path).unwrap().config.theme,
        "nord"
    );

    let oversized_path = temp_dir.path().join("oversized.json");
    let oversized_payload = format!("{prefix}{}{suffix}", "a".repeat(exact_pad + 1));
    assert_eq!(oversized_payload.len(), max_bytes + 1);
    fs::write(&oversized_path, &oversized_payload).unwrap();

    for result in [
        read_config(&oversized_path).map(|_| ()),
        read_display_config(&oversized_path).map(|_| ()),
        read_server_url(&oversized_path).map(|_| ()),
        write_config(&oversized_path, &Config::default()),
    ] {
        assert!(
            matches!(
                result,
                Err(ConfigError::Read { ref source, .. })
                    if source.kind() == std::io::ErrorKind::InvalidData
            ),
            "{result:?}"
        );
    }

    let invalid_utf8 = temp_dir.path().join("invalid-utf8.json");
    fs::write(&invalid_utf8, [0xff, 0xfe, 0xfd]).unwrap();
    assert!(matches!(
        read_config(&invalid_utf8),
        Err(ConfigError::Read { ref source, .. })
            if source.kind() == std::io::ErrorKind::InvalidData
    ));

    #[cfg(unix)]
    {
        let dev_zero = Path::new("/dev/zero");
        if dev_zero.exists() {
            assert!(matches!(
                read_config(dev_zero),
                Err(ConfigError::Read { ref source, .. })
                    if source.kind() == std::io::ErrorKind::InvalidData
            ));
        }
    }
}

#[test]
fn read_server_url_tolerates_unrelated_field_drift_and_rejects_corrupt_config() {
    let temp_dir = tempfile::tempdir().unwrap();

    // Missing file and absent/null `server_url` return `Ok(None)`.
    assert_eq!(
        read_server_url(&temp_dir.path().join("missing.json")).unwrap(),
        None
    );

    let drifted = temp_dir.path().join("drifted.json");
    fs::write(
        &drifted,
        r#"{
            "server_url": "http://192.168.1.201/",
            "theme": null,
            "refresh_interval_secs": 1,
            "notifications_enabled": "yes",
            "start_minimized": []
        }"#,
    )
    .unwrap();
    assert_eq!(
        read_server_url(&drifted).unwrap().as_deref(),
        Some("http://192.168.1.201/")
    );
    // Strict `read_config` still rejects the drifted fields.
    assert!(matches!(
        read_config(&drifted),
        Err(ConfigError::Parse { .. })
    ));

    let null_url = temp_dir.path().join("null-url.json");
    fs::write(&null_url, r#"{"server_url": null, "theme": 42}"#).unwrap();
    assert_eq!(read_server_url(&null_url).unwrap(), None);

    let absent_url = temp_dir.path().join("absent-url.json");
    fs::write(&absent_url, r#"{"refresh_interval_secs": "fast"}"#).unwrap();
    assert_eq!(read_server_url(&absent_url).unwrap(), None);

    let wrong_type = temp_dir.path().join("wrong-type.json");
    fs::write(&wrong_type, r#"{"server_url": 42}"#).unwrap();
    assert!(matches!(
        read_server_url(&wrong_type),
        Err(ConfigError::Parse { .. })
    ));

    let invalid_json = temp_dir.path().join("invalid.json");
    fs::write(&invalid_json, "{ not json").unwrap();
    assert!(matches!(
        read_server_url(&invalid_json),
        Err(ConfigError::Parse { .. })
    ));

    let non_object = temp_dir.path().join("array.json");
    fs::write(&non_object, "[]").unwrap();
    assert!(matches!(
        read_server_url(&non_object),
        Err(ConfigError::TopLevelNotObject { .. })
    ));

    assert!(matches!(
        read_server_url(temp_dir.path()),
        Err(ConfigError::Read { .. })
    ));
}
