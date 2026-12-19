//! Tests for [`crate::config::version`]: dangling-symlink identity,
//! concurrent materialization retries, and bounded buffer preallocation.

use std::{fs, io};

use super::super::{
    version::{
        MissingProbe, open_config_file, probe_missing_version, read_config_bytes_with_retries,
        read_open_file_bytes,
    },
    *,
};

#[test]
fn probe_missing_version_distinguishes_missing_materialized_and_dangling_symlink() {
    let temp_dir = tempfile::tempdir().unwrap();

    let missing = temp_dir.path().join("absent.json");
    assert_eq!(
        probe_missing_version(&missing).unwrap(),
        MissingProbe::Missing
    );

    let regular = temp_dir.path().join("config.json");
    fs::write(&regular, r#"{"theme":"nord"}"#).unwrap();
    assert_eq!(
        probe_missing_version(&regular).unwrap(),
        MissingProbe::Materialized
    );

    let dir = temp_dir.path().join("subdir");
    fs::create_dir(&dir).unwrap();
    assert_eq!(
        probe_missing_version(&dir).unwrap(),
        MissingProbe::Materialized
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let link = temp_dir.path().join("dangling.json");
        symlink(temp_dir.path().join("missing-target.json"), &link).unwrap();
        assert!(matches!(
            probe_missing_version(&link).unwrap(),
            MissingProbe::DanglingSymlink(_)
        ));
    }
}

#[test]
fn read_config_bytes_retries_after_concurrent_materialization_of_regular_file() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("config.json");
    let payload = br#"{"desktop_only":"preserved","theme":"nord"}"#;
    fs::write(&path, payload).unwrap();

    let mut open_attempts = 0usize;
    let (version, bytes) = read_config_bytes_with_retries(
        &path,
        |target| {
            open_attempts += 1;
            if open_attempts == 1 {
                // Simulate the file not existing yet on the first `open`.
                return Ok(None);
            }
            open_config_file(target)
        },
        probe_missing_version,
    )
    .unwrap();

    assert_eq!(open_attempts, 2);
    assert_eq!(bytes.as_deref(), Some(payload.as_slice()));
    assert_eq!(version, config_version(&path));
}

#[test]
fn read_config_bytes_retries_and_rejects_concurrently_materialized_directory() {
    let temp_dir = tempfile::tempdir().unwrap();
    let dir = temp_dir.path().join("config.json");
    fs::create_dir(&dir).unwrap();

    let mut open_attempts = 0usize;
    let result = read_config_bytes_with_retries(
        &dir,
        |target| {
            open_attempts += 1;
            if open_attempts == 1 {
                return Ok(None);
            }
            open_config_file(target)
        },
        probe_missing_version,
    );

    assert_eq!(open_attempts, 2);
    assert!(
        matches!(
            result,
            Err(ConfigError::Read { ref source, .. })
                if source.kind() == io::ErrorKind::InvalidData
        ),
        "{result:?}"
    );
}

#[test]
fn read_config_bytes_errors_when_path_keeps_oscillating() {
    let temp_dir = tempfile::tempdir().unwrap();
    let path = temp_dir.path().join("oscillating.json");

    let mut open_attempts = 0usize;
    let result = read_config_bytes_with_retries(
        &path,
        |_| {
            open_attempts += 1;
            Ok(None)
        },
        |_| Ok(MissingProbe::Materialized),
    );

    assert_eq!(open_attempts, 3);
    assert!(
        matches!(
            result,
            Err(ConfigError::Read { ref source, .. })
                if source.to_string().contains("changed concurrently")
        ),
        "{result:?}"
    );
}

#[cfg(unix)]
#[test]
fn dangling_symlink_replacement_triggers_concurrent_modification() {
    use std::os::unix::fs::symlink;

    let temp_dir = tempfile::tempdir().unwrap();
    let target_a = temp_dir.path().join("missing-a.json");
    let target_b = temp_dir.path().join("missing-b.json");
    let link = temp_dir.path().join("config.json");
    symlink(&target_a, &link).unwrap();

    let initial_version = config_version(&link);
    assert_eq!(initial_version, config_version(&link));

    // Case 1: replace with a dangling symlink pointing to a different target.
    let update_race = update_config(&link, OverwrittenFields::default(), |config| {
        config.theme = "nord".to_owned();
        let replacement = temp_dir.path().join("swap-b.json");
        symlink(&target_b, &replacement).unwrap();
        fs::rename(&replacement, &link).unwrap();
    });
    assert!(
        matches!(update_race, Err(ConfigError::ConcurrentModification { .. })),
        "{update_race:?}"
    );
    assert_eq!(fs::read_link(&link).unwrap(), target_b);

    let after_target_swap = config_version(&link);
    assert_ne!(initial_version, after_target_swap);

    let write_target_race = write_config_if_unchanged(&link, &Config::default(), &initial_version);
    assert!(
        matches!(
            write_target_race,
            Err(ConfigError::ConcurrentModification { .. })
        ),
        "{write_target_race:?}"
    );

    // Case 2: atomically swap with a new dangling symlink pointing to the same
    // target; creating `replacement` before renaming guarantees a fresh inode.
    let replacement = temp_dir.path().join("swap-same-target.json");
    symlink(&target_b, &replacement).unwrap();
    fs::rename(&replacement, &link).unwrap();

    let after_inode_swap = config_version(&link);
    assert_ne!(after_target_swap, after_inode_swap);

    let write_inode_race = write_config_if_unchanged(&link, &Config::default(), &after_target_swap);
    assert!(
        matches!(
            write_inode_race,
            Err(ConfigError::ConcurrentModification { .. })
        ),
        "{write_inode_race:?}"
    );
}

#[test]
fn read_open_file_bytes_avoids_eof_probe_reallocation() {
    let temp_dir = tempfile::tempdir().unwrap();

    for payload in [
        String::new(),
        format!(r#"{{"theme":"nord","pad":"{}"}}"#, "x".repeat(256)),
    ] {
        let path = temp_dir.path().join(format!("len-{}.json", payload.len()));
        fs::write(&path, &payload).unwrap();

        let (mut file, metadata) = open_config_file(&path).unwrap().unwrap();
        let bytes = read_open_file_bytes(&mut file, &metadata, &path).unwrap();

        assert_eq!(bytes, payload.as_bytes());
        assert_eq!(
            bytes.capacity(),
            payload.len() + 1,
            "EOF probe should not double Vec capacity for payload len {}",
            payload.len()
        );
    }
}
