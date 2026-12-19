//! Off-loop interactive `config.json` reads and atomic writes for the TUI.
//!
//! `tui::app` records pure [`ConfigOp`] intents whenever the user opens or
//! saves the Config Editor, confirms a Theme Settings choice, or submits a
//! persisting command-palette verb (`:url`, `:refresh`, `:theme`, `:save`).
//! This module executes those blocking reads and double-fsync atomic writes on
//! Tokio's blocking pool so the event-loop thread never stalls on disk I/O.

use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(test)]
use std::sync::Arc;

use crate::{
    config,
    terminal_text::format_error_chain,
    tui::app::{ConfigOp, ConfigOpResult, EditorSaveOutcome, format_display_warnings},
};

use super::{RuntimeError, terminal_teardown::suppress_terminal_panic_restore};

#[cfg(test)]
type BeforeOpHook = Arc<dyn Fn(&ConfigOp) + Send + Sync>;

/// Executes deferred [`ConfigOp`] intents against one `config.json` path on
/// Tokio's blocking thread pool.
#[derive(Clone)]
pub(super) struct ConfigIo {
    config_path: PathBuf,
    #[cfg(test)]
    before_op: Option<BeforeOpHook>,
}

impl ConfigIo {
    pub(super) fn new(config_path: PathBuf) -> Self {
        Self {
            config_path,
            #[cfg(test)]
            before_op: None,
        }
    }

    #[cfg(test)]
    pub(super) fn with_before_op_hook(
        config_path: PathBuf,
        hook: impl Fn(&ConfigOp) + Send + Sync + 'static,
    ) -> Self {
        Self {
            config_path,
            before_op: Some(Arc::new(hook)),
        }
    }

    pub(super) async fn execute(&self, op: ConfigOp) -> Result<ConfigOpResult, RuntimeError> {
        let path = self.config_path.clone();
        #[cfg(test)]
        let before_op = self.before_op.clone();

        tokio::task::spawn_blocking(move || {
            let _suppress = suppress_terminal_panic_restore();
            #[cfg(test)]
            if let Some(hook) = before_op {
                hook(&op);
            }
            run_config_op(&path, op)
        })
        .await
        .map_err(|error| io::Error::other(format!("config I/O task failed: {error}")).into())
    }
}

fn run_config_op(path: &Path, op: ConfigOp) -> ConfigOpResult {
    match op {
        ConfigOp::LoadEditorDraft => load_editor_draft(path),
        ConfigOp::SaveEditorDraft { draft, expected } => save_editor_draft(path, &draft, expected),
        ConfigOp::PersistThemeSelection { id, label } => ConfigOpResult::ThemeSelectionPersisted {
            label,
            error: config::set_theme(path, id)
                .err()
                .map(|error| format_error_chain(&error)),
        },
        ConfigOp::PersistPaletteUrl {
            url,
            applied_summary,
        } => ConfigOpResult::PaletteMutationPersisted {
            applied_summary,
            error: config::set_device_url(path, &url)
                .err()
                .map(|error| format_error_chain(&error)),
        },
        ConfigOp::PersistPaletteRefresh {
            interval,
            applied_summary,
        } => ConfigOpResult::PaletteMutationPersisted {
            applied_summary,
            error: config::set_refresh(path, interval)
                .err()
                .map(|error| format_error_chain(&error)),
        },
        ConfigOp::PersistPaletteTheme {
            id,
            applied_summary,
        } => ConfigOpResult::PaletteMutationPersisted {
            applied_summary,
            error: config::set_theme(path, id)
                .err()
                .map(|error| format_error_chain(&error)),
        },
        ConfigOp::SaveSession {
            server_url,
            refresh_interval,
            theme_id,
        } => ConfigOpResult::SessionSaved {
            path_display: path.display().to_string(),
            error: config::set_session_settings(
                path,
                server_url.as_ref(),
                refresh_interval,
                theme_id,
            )
            .err()
            .map(|error| format_error_chain(&error)),
        },
    }
}

fn load_editor_draft(path: &Path) -> ConfigOpResult {
    match config::read_display_config_with_version(path) {
        Ok((version, display)) => ConfigOpResult::EditorDraftLoaded {
            version,
            draft: Some(display.config),
            error: format_display_warnings(&display.warnings),
        },
        Err(error) => ConfigOpResult::EditorDraftLoaded {
            // Capture the broken file's version so if another program repairs
            // or replaces it while the editor is open, Save still detects the
            // concurrent edit instead of clobbering it.
            version: config::config_version(path),
            draft: None,
            error: Some(format_error_chain(&error)),
        },
    }
}

fn save_editor_draft(
    path: &Path,
    draft: &config::Config,
    expected: Option<config::ConfigVersion>,
) -> ConfigOpResult {
    let expected = expected.unwrap_or_else(|| config::config_version(path));
    let outcome = match config::write_config_if_unchanged(path, draft, &expected) {
        Ok(()) => EditorSaveOutcome::Saved,
        Err(config::ConfigError::ConcurrentModification { .. }) => {
            EditorSaveOutcome::ConcurrentModification {
                current_version: config::config_version(path),
            }
        }
        Err(error) => EditorSaveOutcome::Failed(format_error_chain(&error)),
    };
    ConfigOpResult::EditorDraftSaved(outcome)
}
