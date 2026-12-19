//! Bounded, non-blocking config file reads and concurrent-edit fingerprinting.
//!
//! Owns safe opening of `config.json` (rejecting FIFOs, device nodes,
//! directories, and oversized files without blocking or unbounded allocation)
//! and [`ConfigVersion`] snapshots used to detect concurrent writes. JSON
//! parsing, lossy repair, and atomic merges live in sibling modules.

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::ConfigError;

/// Upper bound on `config.json` reads.
///
/// A real desktop config is a few hundred bytes; capping reads prevents an
/// oversized file from causing an unbounded allocation and OOM abort.
pub(super) const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Maximum attempts to resolve an oscillating missing-to-materialized path race
/// between [`open_config_file`] returning `NotFound` and [`fs::symlink_metadata`]
/// observing a non-symlink entry.
const MAX_MATERIALIZATION_ATTEMPTS: usize = 3;

/// Metadata and content identity for detecting concurrent edits, including
/// same-length in-place overwrites within coarse filesystem timestamp ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    len: usize,
    digest: u128,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileFingerprint {
    fn from_metadata_and_bytes(metadata: &fs::Metadata, bytes: &[u8]) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Self {
            len: bytes.len(),
            digest: content_digest(bytes),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
        }
    }
}

/// Identity for a dangling symlink so replacing one dangling symlink with
/// another (pointing to a different target or recreated at a new inode) is
/// detected as a concurrent modification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SymlinkFingerprint {
    target: PathBuf,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl SymlinkFingerprint {
    fn from_metadata_and_target(metadata: &fs::Metadata, target: PathBuf) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Self {
            target,
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionState {
    Missing,
    DanglingSymlink(SymlinkFingerprint),
    Present(FileFingerprint),
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MissingProbe {
    Missing,
    DanglingSymlink(SymlinkFingerprint),
    Materialized,
}

/// What the file looked like when it was read, for detecting that somebody
/// else has written it since.
///
/// Opaque on purpose: callers carry one from their read to their write and
/// compare it only by handing it back, so there is nothing to interpret and
/// no way to construct a version that did not come from a real observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigVersion(VersionState);

/// Fingerprints the file as it is now. Take this *before* reading, so the
/// window being guarded includes the read itself.
///
/// If probing fails (for example due to `PermissionDenied`, a FIFO, or an
/// oversized file), returns an unreadable marker that never equals any
/// observed `Missing`, `DanglingSymlink`, or `Present` version.
pub fn config_version(path: &Path) -> ConfigVersion {
    current_config_version(path).unwrap_or(ConfigVersion(VersionState::Unreadable))
}

/// Fallible version probe that propagates I/O errors as [`ConfigError::Read`]
/// instead of collapsing them into a version mismatch.
pub(super) fn current_config_version(path: &Path) -> Result<ConfigVersion, ConfigError> {
    read_config_bytes_with_version(path).map(|(version, _)| version)
}

/// Reads the raw config bytes and computes [`ConfigVersion`] from a single
/// open regular-file descriptor.
pub(super) fn read_config_bytes_with_version(
    path: &Path,
) -> Result<(ConfigVersion, Option<Vec<u8>>), ConfigError> {
    read_config_bytes_with_retries(path, open_config_file, probe_missing_version)
}

pub(super) fn read_config_bytes_with_retries<Open, Probe>(
    path: &Path,
    mut open: Open,
    mut probe: Probe,
) -> Result<(ConfigVersion, Option<Vec<u8>>), ConfigError>
where
    Open: FnMut(&Path) -> Result<Option<(fs::File, fs::Metadata)>, ConfigError>,
    Probe: FnMut(&Path) -> Result<MissingProbe, ConfigError>,
{
    for _ in 0..MAX_MATERIALIZATION_ATTEMPTS {
        if let Some((mut file, metadata)) = open(path)? {
            let bytes = read_open_file_bytes(&mut file, &metadata, path)?;
            let version = ConfigVersion(VersionState::Present(
                FileFingerprint::from_metadata_and_bytes(&metadata, &bytes),
            ));
            return Ok((version, Some(bytes)));
        }

        match probe(path)? {
            MissingProbe::Missing => return Ok((ConfigVersion(VersionState::Missing), None)),
            MissingProbe::DanglingSymlink(fingerprint) => {
                return Ok((
                    ConfigVersion(VersionState::DanglingSymlink(fingerprint)),
                    None,
                ));
            }
            MissingProbe::Materialized => continue,
        }
    }

    Err(ConfigError::Read {
        path: path.to_path_buf(),
        source: io::Error::other(format!(
            "config path {} changed concurrently while reading",
            path.display()
        )),
    })
}

/// Reads the config file as UTF-8 text, returning `Ok(None)` when absent.
pub(super) fn read_config_string(path: &Path) -> Result<Option<String>, ConfigError> {
    let Some((mut file, metadata)) = open_config_file(path)? else {
        return Ok(None);
    };

    let bytes = read_open_file_bytes(&mut file, &metadata, path)?;
    decode_utf8(bytes, path).map(Some)
}

pub(super) fn decode_utf8(bytes: Vec<u8>, path: &Path) -> Result<String, ConfigError> {
    String::from_utf8(bytes).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, source),
    })
}

/// Opens the config file without blocking on FIFOs and verifies via `fstat`
/// that it is a regular file. `O_NOFOLLOW` is deliberately omitted so dotfile
/// symlinks to regular files keep working.
pub(super) fn open_config_file(
    path: &Path,
) -> Result<Option<(fs::File, fs::Metadata)>, ConfigError> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    let metadata = file.metadata().map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(ConfigError::Read {
            path: path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                format!("config path {} must be a regular file", path.display()),
            ),
        });
    }

    Ok(Some((file, metadata)))
}

pub(super) fn probe_missing_version(path: &Path) -> Result<MissingProbe, ConfigError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(MissingProbe::Missing);
        }
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    if !metadata.file_type().is_symlink() {
        return Ok(MissingProbe::Materialized);
    }

    let target = match fs::read_link(path) {
        Ok(target) => target,
        // Symlink was removed or replaced by a non-symlink between `lstat` and
        // `readlink`; retry `open_config_file` to observe the new entry.
        Err(source)
            if matches!(
                source.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(MissingProbe::Materialized);
        }
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };

    Ok(MissingProbe::DanglingSymlink(
        SymlinkFingerprint::from_metadata_and_target(&metadata, target),
    ))
}

pub(super) fn read_open_file_bytes(
    file: &mut fs::File,
    metadata: &fs::Metadata,
    path: &Path,
) -> Result<Vec<u8>, ConfigError> {
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(oversized_config_error(path));
    }

    // Reserve one extra byte beyond `metadata.len()` so `read_to_end`'s final
    // EOF probe does not trigger a 2x capacity-doubling reallocation.
    let max_capacity = usize::try_from(MAX_CONFIG_BYTES + 1).unwrap_or(usize::MAX);
    let capacity = usize::try_from(metadata.len())
        .unwrap_or(0)
        .saturating_add(1)
        .min(max_capacity);
    let mut bytes = Vec::with_capacity(capacity);
    file.by_ref()
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;

    if !u64::try_from(bytes.len()).is_ok_and(|len| len <= MAX_CONFIG_BYTES) {
        return Err(oversized_config_error(path));
    }

    Ok(bytes)
}

fn oversized_config_error(path: &Path) -> ConfigError {
    ConfigError::Read {
        path: path.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::InvalidData,
            format!("config file exceeds maximum size of {MAX_CONFIG_BYTES} bytes"),
        ),
    }
}

/// Deterministic 128-bit FNV-1a digest over bounded config bytes so in-place
/// same-length overwrites within one filesystem timestamp tick are detected.
fn content_digest(bytes: &[u8]) -> u128 {
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    let mut hash = OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}
