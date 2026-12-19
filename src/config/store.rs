//! Reading and writing the config file.
//!
//! Every write goes through [`write_config`], which merges into the existing
//! JSON object instead of overwriting it — the desktop app stores fields this
//! CLI does not model, and a plain serialize-and-replace would silently drop
//! them. The file is replaced atomically ([`write_atomically`]) so an
//! interrupted write cannot leave the shared file truncated.

use std::{
    fs,
    io::{self, Read},
    path::Path,
    time::SystemTime,
};

use serde_json::{Map, Value};

use crate::{atomic_file, device_url::DeviceUrl};

use super::{
    Config, ConfigError, DisplayConfig, RefreshInterval,
    lossy::{config_from_object_lossy, display_config_from_object},
};

/// Upper bound on `config.json` reads.
///
/// A real desktop config is a few hundred bytes; capping reads prevents an
/// oversized file or special device (such as `--config /dev/zero`) from
/// causing an unbounded allocation and OOM abort.
pub(super) const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Reads the config strictly: any malformed field is an error.
///
/// Use [`read_display_config`] instead when the caller should show a broken
/// config rather than refuse to run.
pub fn read_config(path: &Path) -> Result<Config, ConfigError> {
    let Some(mut file) = open_config_file(path)? else {
        return Ok(Config::default());
    };

    let contents = read_open_file_to_string(&mut file, path)?;
    serde_json::from_str::<Config>(&contents).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

/// Reads only `server_url` from the config object without validating unrelated
/// desktop or TUI fields.
///
/// Missing files, absent keys, and `"server_url": null` return `Ok(None)`.
/// File read errors, invalid JSON, non-object top-level JSON, and non-string
/// `server_url` values still fail so genuine config corruption is not hidden.
pub fn read_server_url(path: &Path) -> Result<Option<String>, ConfigError> {
    let Some(mut file) = open_config_file(path)? else {
        return Ok(None);
    };

    let contents = read_open_file_to_string(&mut file, path)?;
    let mut object = parse_config_object(&contents, path)?;
    let Some(value) = object.remove("server_url") else {
        return Ok(None);
    };

    serde_json::from_value::<Option<String>>(value).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

/// Reads the config tolerantly alongside the open file descriptor's
/// [`ConfigVersion`], so a caller that edits and later calls
/// [`write_config_if_unchanged`] guards the exact file contents it loaded
/// without a separate pre-read `stat` TOCTOU window.
pub fn read_display_config_with_version(
    path: &Path,
) -> Result<(ConfigVersion, DisplayConfig), ConfigError> {
    let (version, object) = read_config_object_with_version(path)?;
    Ok((version, display_config_from_object(&object)))
}

/// Reads the config tolerantly: unparseable fields fall back to defaults and
/// are reported as warnings rather than failing the read.
pub fn read_display_config(path: &Path) -> Result<DisplayConfig, ConfigError> {
    read_display_config_with_version(path).map(|(_, display)| display)
}

/// Writes `config`, preserving every key already in the file that this CLI
/// does not model. Creates the parent directory if it does not exist.
///
/// This is the blind write: it does not care what the file said a moment ago.
/// Callers that read, changed one field, and are writing the result back go
/// through [`update_config`] instead, which checks that nothing else moved in
/// between.
pub fn write_config(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let (_, object) = read_config_object_with_version(path)?;
    merge_and_write_config(path, object, config)
}

/// Opens the config file directly so a missing file maps to `Ok(None)` while
/// permission or directory errors surface as [`ConfigError::Read`] instead of
/// being hidden behind a `Path::exists` check.
fn open_config_file(path: &Path) -> Result<Option<fs::File>, ConfigError> {
    match fs::File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn read_open_file_to_string(file: &mut fs::File, path: &Path) -> Result<String, ConfigError> {
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;

    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::Read {
            path: path.to_path_buf(),
            source: io::Error::new(
                io::ErrorKind::InvalidData,
                format!("config file exceeds maximum size of {MAX_CONFIG_BYTES} bytes"),
            ),
        });
    }

    String::from_utf8(bytes).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, source),
    })
}

fn parse_config_object(contents: &str, path: &Path) -> Result<Map<String, Value>, ConfigError> {
    let value = serde_json::from_str::<Value>(contents).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })?;

    match value {
        Value::Object(object) => Ok(object),
        _ => Err(ConfigError::TopLevelNotObject {
            path: path.to_path_buf(),
        }),
    }
}

/// Reads the file's version fingerprint and top-level JSON object from a
/// single open file descriptor, or returns `(ConfigVersion(None), empty)` when
/// the file does not exist yet.
fn read_config_object_with_version(
    path: &Path,
) -> Result<(ConfigVersion, Map<String, Value>), ConfigError> {
    let Some(mut file) = open_config_file(path)? else {
        return Ok((ConfigVersion(None), Map::new()));
    };

    let metadata = file.metadata().map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let version = ConfigVersion(Some(FileFingerprint::from_metadata(&metadata)));
    let contents = read_open_file_to_string(&mut file, path)?;
    let object = parse_config_object(&contents, path)?;

    Ok((version, object))
}

fn merge_and_write_config(
    path: &Path,
    mut object: Map<String, Value>,
    config: &Config,
) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| ConfigError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let known_values = serde_json::to_value(config).map_err(ConfigError::Serialize)?;
    let known_object = known_values
        .as_object()
        .expect("Config serializes to a JSON object");

    for (key, value) in known_object {
        object.insert(key.clone(), value.clone());
    }

    let mut contents =
        serde_json::to_string_pretty(&Value::Object(object)).map_err(ConfigError::Serialize)?;
    contents.push('\n');

    // Errors are given the config's own shape here rather than in the shared
    // helper, which has no opinion about what file it is writing.
    atomic_file::write_atomically(path, contents.as_bytes()).map_err(|source| ConfigError::Write {
        path: path.to_path_buf(),
        source,
    })
}

/// Persists an already-validated [`DeviceUrl`] without re-parsing it.
pub fn set_device_url(path: &Path, url: &DeviceUrl) -> Result<ConfigUpdate, ConfigError> {
    update_config(path, |config| {
        config.server_url = Some(url.as_str().to_owned());
    })
}

/// Normalizes `url` through the device boundary before storing it, so the
/// file only ever holds URLs the fetch path can actually use.
pub fn set_url(path: &Path, url: &str) -> Result<ConfigUpdate, ConfigError> {
    let normalized_url = DeviceUrl::parse(url)?;
    set_device_url(path, &normalized_url)
}

/// Persists an already-validated [`RefreshInterval`].
pub fn set_refresh(
    path: &Path,
    refresh_interval: RefreshInterval,
) -> Result<ConfigUpdate, ConfigError> {
    update_config(path, |config| config.refresh_interval = refresh_interval)
}

pub fn set_refresh_interval(path: &Path, seconds: u64) -> Result<ConfigUpdate, ConfigError> {
    let refresh_interval = RefreshInterval::from_secs(seconds)?;
    set_refresh(path, refresh_interval)
}

/// Stores a theme id without validating it. Ids are not validated here on
/// purpose: an unknown id falls back to the default theme at startup, so a
/// theme added by a newer build is stored, not rejected.
pub fn set_theme(path: &Path, id: &str) -> Result<ConfigUpdate, ConfigError> {
    update_config(path, |config| config.theme = id.to_owned())
}

/// Stores the settings a running TUI session can change, in one write, using
/// an already-validated [`DeviceUrl`].
///
/// Used by the palette's `:save`, which persists what the session currently
/// looks like. Fields this CLI does not model, and the two the TUI never
/// touches, are left as the file has them.
///
/// A session with no URL leaves the stored one alone rather than writing null
/// over it. `:save` means "keep what I have", and a TUI started without a URL
/// has nothing to say about that field — but it can be open for hours, so
/// writing the absence would erase a URL the desktop app set in the meantime.
/// That is a different thing from clearing the URL, which the config editor's
/// empty-field path still does explicitly.
pub fn set_session_settings(
    path: &Path,
    url: Option<&DeviceUrl>,
    refresh_interval: RefreshInterval,
    theme: &str,
) -> Result<ConfigUpdate, ConfigError> {
    update_config(path, |config| {
        if let Some(url) = url {
            config.server_url = Some(url.as_str().to_owned());
        }
        config.refresh_interval = refresh_interval;
        config.theme = theme.to_owned();
    })
}

/// Stores session settings in one write, validating and normalizing `url`
/// through [`DeviceUrl::parse`] before touching disk so credentials or invalid
/// schemes can never enter `config.json`.
///
/// Prefer [`set_session_settings`] when the caller already holds a
/// [`DeviceUrl`].
pub fn set_session(
    path: &Path,
    url: Option<&str>,
    refresh_interval: RefreshInterval,
    theme: &str,
) -> Result<ConfigUpdate, ConfigError> {
    let normalized_url = url.map(DeviceUrl::parse).transpose()?;
    set_session_settings(path, normalized_url.as_ref(), refresh_interval, theme)
}

/// Read-modify-write for a single field.
///
/// The read is tolerant ([`config_from_object_lossy`]) so that setting one
/// field still works when another is malformed — otherwise a bad value in the
/// file would block the very command that repairs it.
///
/// # Concurrent writers
///
/// The file is shared with the AirGradient desktop app, so between the read
/// above and the write below somebody else may have written it. Blindly
/// writing anyway is a lost update: their change is gone, silently, and the
/// user's only clue is a setting that reverted on its own.
///
/// So the file is checked before the write and the write is refused if it
/// moved. This is not a true compare-and-set — `rename` cannot be made
/// conditional portably — and a writer that lands inside the microseconds
/// between [`fingerprint`] and the rename still wins. What it does do is
/// shrink the window from "the whole read-modify-write, including a user
/// typing a URL into the config editor" to that gap, and turn what is left
/// from silent data loss into an error the user can act on by re-running the
/// command.
pub(super) fn update_config(
    path: &Path,
    apply: impl FnOnce(&mut Config),
) -> Result<ConfigUpdate, ConfigError> {
    let (before, object) = read_config_object_with_version(path)?;
    let (mut config, warnings) = config_from_object_lossy(&object);
    apply(&mut config);

    if config_version(path) != before {
        return Err(ConfigError::ConcurrentModification {
            path: path.to_path_buf(),
        });
    }

    merge_and_write_config(path, object, &config)?;
    Ok(ConfigUpdate { config, warnings })
}

/// The result of writing one field: the config as it now stands on disk, and
/// anything else that had to be repaired to get there.
///
/// The two travel together because the repairs are a side effect of the write
/// -- a caller that takes the config without looking at the warnings is
/// rewriting fields the user did not ask it to touch, silently, which is what
/// [`config_from_object_lossy`] exists to make visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigUpdate {
    pub config: Config,
    /// What else was repaired on the way, in the same words `config show`
    /// uses. Empty when the file was already well-formed.
    pub warnings: Vec<String>,
}

/// Metadata identity for detecting concurrent edits, including same-length
/// atomic renames within coarse filesystem `mtime` ticks on Unix.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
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
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Self {
            len: metadata.len(),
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

/// What the file looked like when it was read, for detecting that somebody
/// else has written it since.
///
/// Opaque on purpose: callers carry one from their read to their write and
/// compare it only by handing it back, so there is nothing to interpret and
/// no way to construct a version that did not come from a real observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigVersion(Option<FileFingerprint>);

/// Fingerprints the file as it is now. Take this *before* reading, so the
/// window being guarded includes the read itself.
pub fn config_version(path: &Path) -> ConfigVersion {
    ConfigVersion(fingerprint(path))
}

/// Writes `config`, unless the file has changed since `expected` was taken.
///
/// The guard every read-modify-write against this file needs, expressed once.
/// See [`update_config`] for what it does and does not cover: a writer landing
/// inside the microseconds between the check and the rename still wins, but a
/// change made at any point during the caller's read-modify-write — including
/// a user sitting in the config editor — is caught and reported instead of
/// silently overwriting somebody else's edit.
pub fn write_config_if_unchanged(
    path: &Path,
    config: &Config,
    expected: &ConfigVersion,
) -> Result<(), ConfigError> {
    let Some(mut file) = open_config_file(path)? else {
        if *expected != ConfigVersion(None) {
            return Err(ConfigError::ConcurrentModification {
                path: path.to_path_buf(),
            });
        }
        return merge_and_write_config(path, Map::new(), config);
    };

    let metadata = file.metadata().map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let current = ConfigVersion(Some(FileFingerprint::from_metadata(&metadata)));
    if current != *expected {
        return Err(ConfigError::ConcurrentModification {
            path: path.to_path_buf(),
        });
    }

    let contents = read_open_file_to_string(&mut file, path)?;
    let object = parse_config_object(&contents, path)?;
    merge_and_write_config(path, object, config)
}

/// What the file looked like, for detecting that somebody else wrote it.
///
/// On Unix this pairs size and `mtime` with `(dev, ino, ctime, ctime_nsec)` so
/// an atomic replacement with identical length inside the same `mtime` tick is
/// still detected. A missing or unreadable file fingerprints as `None`, so a
/// file appearing between the two calls is caught too.
fn fingerprint(path: &Path) -> Option<FileFingerprint> {
    let metadata = fs::metadata(path).ok()?;

    Some(FileFingerprint::from_metadata(&metadata))
}
