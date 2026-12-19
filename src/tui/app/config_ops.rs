//! Deferred config-file I/O intents and pure result application for [`TuiApp`].
//!
//! Direct library and unit-test callers may set [`TuiApp::config_path`] for
//! synchronous persistence. Production TUI sessions instead leave
//! `config_path` as `None` and enable deferred mode so `TuiApp` records
//! [`ConfigOp`] intents here while `tui::runtime::config_io` executes disk
//! reads and atomic double-fsync writes off the Tokio event-loop thread.

use std::collections::VecDeque;

use crate::{
    config::{Config, ConfigVersion},
    device_url::DeviceUrl,
    refresh_interval::RefreshInterval,
    terminal_text::sanitize_terminal_text,
};

use super::{PaletteMessage, TuiApp, config_editor::CONCURRENT_MODIFICATION_MESSAGE};

/// Per-instance queue of deferred config-file intents owned by [`TuiApp`].
#[derive(Debug, Clone, Default)]
pub(super) struct DeferredConfigIo {
    enabled: bool,
    pending: VecDeque<ConfigOp>,
}

/// Config-file operation requested by a pure [`TuiApp`] transition when
/// deferred config I/O is enabled.
#[derive(Debug, Clone)]
pub(crate) enum ConfigOp {
    /// Load `config.json` and its current version into the config editor draft.
    LoadEditorDraft,
    /// Write `draft` to `config.json` guarded by `expected` version if known.
    SaveEditorDraft {
        draft: Config,
        expected: Option<ConfigVersion>,
    },
    /// Persist a theme confirmed in the Theme Settings picker.
    PersistThemeSelection {
        id: &'static str,
        label: &'static str,
    },
    /// Persist a URL applied through the `:` command palette.
    PersistPaletteUrl {
        url: DeviceUrl,
        applied_summary: String,
    },
    /// Persist a refresh interval applied through the `:` command palette.
    PersistPaletteRefresh {
        interval: RefreshInterval,
        applied_summary: String,
    },
    /// Persist a theme applied through the `:` command palette.
    PersistPaletteTheme {
        id: &'static str,
        applied_summary: String,
    },
    /// Persist the live session settings via `:save`.
    SaveSession {
        server_url: Option<DeviceUrl>,
        refresh_interval: RefreshInterval,
        theme_id: &'static str,
    },
}

/// Outcome of attempting to save the config editor draft off-loop.
#[derive(Debug)]
pub(crate) enum EditorSaveOutcome {
    Saved,
    ConcurrentModification { current_version: ConfigVersion },
    Failed(String),
}

/// Completed off-loop config I/O result ready to apply purely to [`TuiApp`].
#[derive(Debug)]
pub(crate) enum ConfigOpResult {
    EditorDraftLoaded {
        version: ConfigVersion,
        draft: Option<Config>,
        error: Option<String>,
    },
    EditorDraftSaved(EditorSaveOutcome),
    ThemeSelectionPersisted {
        label: &'static str,
        error: Option<String>,
    },
    PaletteMutationPersisted {
        applied_summary: String,
        error: Option<String>,
    },
    SessionSaved {
        path_display: String,
        error: Option<String>,
    },
}

/// Sanitizes each display-config warning individually before joining so an
/// unterminated escape sequence in an earlier warning cannot swallow later ones.
pub(crate) fn format_display_warnings(warnings: &[String]) -> Option<String> {
    (!warnings.is_empty()).then(|| {
        warnings
            .iter()
            .map(|warning| sanitize_terminal_text(warning))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

impl TuiApp {
    /// Routes interactive config reads and writes into [`ConfigOp`] intents
    /// rather than performing synchronous disk I/O inside `TuiApp` methods.
    pub(crate) fn enable_deferred_config_io(&mut self) {
        self.config_io.enabled = true;
    }

    pub(crate) const fn is_deferred_config_io(&self) -> bool {
        self.config_io.enabled
    }

    pub(super) fn queue_config_op(&mut self, op: ConfigOp) {
        self.config_io.pending.push_back(op);
    }

    pub(crate) fn take_pending_config_ops(&mut self) -> Vec<ConfigOp> {
        self.config_io.pending.drain(..).collect()
    }

    /// Applies one completed off-loop [`ConfigOpResult`] back to the model,
    /// preserving identical UI state, error reporting, and
    /// `ConcurrentModification` re-arming as the synchronous path.
    pub(crate) fn apply_config_op_result(&mut self, result: ConfigOpResult) {
        match result {
            ConfigOpResult::EditorDraftLoaded {
                version,
                draft,
                error,
            } => {
                self.config_draft_version = Some(version);
                self.config_draft = draft.unwrap_or_else(|| self.config_from_session());
                self.config_editor_error = error;
            }
            ConfigOpResult::EditorDraftSaved(outcome) => match outcome {
                EditorSaveOutcome::Saved => {
                    self.apply_draft_to_live_state();
                    self.close_config_editor();
                }
                EditorSaveOutcome::ConcurrentModification { current_version } => {
                    self.config_draft_version = Some(current_version);
                    self.config_editor_error = Some(CONCURRENT_MODIFICATION_MESSAGE.to_owned());
                }
                EditorSaveOutcome::Failed(error) => {
                    self.config_editor_error = Some(error);
                }
            },
            ConfigOpResult::ThemeSelectionPersisted { label, error } => {
                if let Some(error) = error {
                    self.palette_message = Some(PaletteMessage::error(format!(
                        "theme set to {label} for this session, failed to persist: {error}"
                    )));
                }
            }
            ConfigOpResult::PaletteMutationPersisted {
                applied_summary,
                error,
            } => {
                self.palette_message = Some(match error {
                    None => PaletteMessage::success(applied_summary),
                    Some(error) => PaletteMessage::error(format!(
                        "{applied_summary} (applied for this session, failed to persist: {error})"
                    )),
                });
            }
            ConfigOpResult::SessionSaved {
                path_display,
                error,
            } => {
                self.palette_message = Some(match error {
                    None => PaletteMessage::success(format!("config saved: {path_display}")),
                    Some(error) => PaletteMessage::error(format!("could not save config: {error}")),
                });
            }
        }
    }
}
