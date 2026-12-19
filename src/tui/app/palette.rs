//! The `:` command palette's state machine.
//!
//! Each verb applies to the live session first and is then persisted
//! best-effort: a config file that cannot be written must not undo a change
//! the user can already see on screen.

use std::borrow::Cow;

use crate::{
    config,
    device_url::{DeviceUrl, redact_userinfo},
    refresh_interval::RefreshInterval,
    terminal_text::{format_error_chain, sanitize_terminal_text},
    tui::{
        command::{self, PaletteCommand},
        theme::Theme,
    },
};

use super::{ConfigOp, PaletteOutcome, TuiApp, View};

/// Whether a palette message reports something that worked or something that
/// did not.
///
/// The two are drawn differently -- an error in the theme's error colour, a
/// success in its success colour -- and the difference used to travel as a
/// bare `bool` alongside the text. At a call site `Some((message, true))` says
/// nothing about which way round it is, and transposing it produces a green
/// failure or a red success that still compiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMessageKind {
    Success,
    Error,
}

/// What the palette shows after running a command.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteMessage {
    pub text: String,
    pub kind: PaletteMessageKind,
}

impl PaletteMessage {
    pub fn success(text: impl Into<String>) -> Self {
        Self {
            text: sanitize_owned(text.into()),
            kind: PaletteMessageKind::Success,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: sanitize_owned(text.into()),
            kind: PaletteMessageKind::Error,
        }
    }
}

fn sanitize_owned(text: String) -> String {
    match sanitize_terminal_text(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(sanitized) => sanitized,
    }
}

impl TuiApp {
    pub fn open_command_palette(&mut self) {
        self.prepare_modal_transition(false);
        self.palette_input.clear();
        self.palette_message = None;
        self.view = View::CommandPalette;
    }

    pub fn close_command_palette(&mut self) {
        self.palette_input.clear();
        self.view = View::Dashboard;
    }

    pub fn palette_push_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        self.palette_input.push(c);
    }

    pub fn palette_backspace(&mut self) {
        self.palette_input.pop();
    }

    /// `<C-w>` — delete the word before the cursor, vim/readline style.
    pub fn palette_delete_word(&mut self) {
        delete_word_before(&mut self.palette_input);
    }

    /// `<C-u>` — clear the whole line.
    pub fn palette_clear_line(&mut self) {
        self.palette_input.clear();
    }

    pub fn palette_submit(&mut self) -> PaletteOutcome {
        let input = std::mem::take(&mut self.palette_input);
        self.view = View::Dashboard;

        match command::parse(&input) {
            Ok(PaletteCommand::SetUrl(url)) => {
                self.palette_message = Some(self.apply_palette_url(&url));
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::SetRefresh(seconds)) => {
                self.palette_message = Some(self.apply_palette_refresh(seconds));
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::SetTheme(id)) => {
                self.palette_message = Some(self.apply_palette_theme(&id));
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::OpenConfig) => {
                self.open_config_editor();
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::OpenThemes) => {
                self.open_theme_settings();
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::Save) => {
                self.palette_message = self.save_session();
                PaletteOutcome::Continue
            }
            Ok(PaletteCommand::Quit) => PaletteOutcome::Quit,
            Err(message) => {
                self.palette_message = Some(PaletteMessage::error(message));
                PaletteOutcome::Continue
            }
        }
    }

    fn apply_palette_url(&mut self, url: &str) -> PaletteMessage {
        match DeviceUrl::parse(url) {
            Ok(normalized) => {
                self.set_configured_url(Some(normalized.clone()));
                let summary = format!("url set: {normalized}");
                if self.config_path.is_none() && self.is_deferred_config_io() {
                    self.queue_config_op(ConfigOp::PersistPaletteUrl {
                        url: normalized,
                        applied_summary: summary.clone(),
                    });
                    PaletteMessage::success(summary)
                } else {
                    persistence_outcome_message(summary, self.persist_url(&normalized))
                }
            }
            Err(error) => PaletteMessage::error(format_error_chain(&error)),
        }
    }

    fn apply_palette_refresh(&mut self, seconds: u64) -> PaletteMessage {
        match RefreshInterval::from_secs(seconds) {
            Ok(interval) => {
                self.refresh_interval = interval;
                let summary = format!("refresh interval set: {interval}");
                if self.config_path.is_none() && self.is_deferred_config_io() {
                    self.queue_config_op(ConfigOp::PersistPaletteRefresh {
                        interval,
                        applied_summary: summary.clone(),
                    });
                    PaletteMessage::success(summary)
                } else {
                    persistence_outcome_message(summary, self.persist_refresh(interval))
                }
            }
            Err(error) => PaletteMessage::error(format_error_chain(&error)),
        }
    }

    fn apply_palette_theme(&mut self, id: &str) -> PaletteMessage {
        // Deliberately `find` rather than `by_id`: the latter turns an unknown
        // id into the default theme, which here would answer a typo like
        // `:theme drakula` with a green "theme set: AirGradient" and overwrite
        // whatever theme was stored.
        match Theme::find(id) {
            Some(resolved) => {
                self.theme = resolved;
                let summary = format!("theme set: {}", resolved.label);
                if self.config_path.is_none() && self.is_deferred_config_io() {
                    self.queue_config_op(ConfigOp::PersistPaletteTheme {
                        id: resolved.id,
                        applied_summary: summary.clone(),
                    });
                    PaletteMessage::success(summary)
                } else {
                    persistence_outcome_message(summary, self.persist_theme(resolved.id))
                }
            }
            None => PaletteMessage::error(format!("unknown theme: {}", redact_userinfo(id))),
        }
    }

    /// Writes the session's URL, refresh interval, and theme to the config
    /// file, returning the message to show for it.
    ///
    /// Every other palette verb persists as a side effect of the change it
    /// makes, so `:save` matters mainly when there is nothing to persist to
    /// yet -- and saying "config saved" when no file is configured would be a
    /// lie, which is why that case reports instead.
    fn save_session(&mut self) -> Option<PaletteMessage> {
        let Some(path) = &self.config_path else {
            if self.is_deferred_config_io() {
                self.queue_config_op(ConfigOp::SaveSession {
                    server_url: self.configured_url.clone(),
                    refresh_interval: self.refresh_interval,
                    theme_id: self.theme.id,
                });
                return None;
            }
            return Some(PaletteMessage::error("no config file to save to"));
        };

        Some(
            match config::set_session_settings(
                path,
                self.configured_url.as_ref(),
                self.refresh_interval,
                self.theme.id,
            ) {
                Ok(_) => PaletteMessage::success(format!("config saved: {}", path.display())),
                Err(error) => PaletteMessage::error(format!(
                    "could not save config: {}",
                    format_error_chain(&error)
                )),
            },
        )
    }

    /// Any repairs the write had to make are dropped on purpose: the TUI owns
    /// the alternate screen, so there is nowhere to print them to, and the
    /// config editor shows the repaired values anyway.
    fn persist_url(&self, url: &DeviceUrl) -> Result<(), config::ConfigError> {
        let Some(path) = &self.config_path else {
            return Ok(());
        };
        config::set_device_url(path, url).map(|_| ())
    }

    fn persist_refresh(&self, interval: RefreshInterval) -> Result<(), config::ConfigError> {
        let Some(path) = &self.config_path else {
            return Ok(());
        };
        // Repairs dropped on purpose -- see `persist_url`.
        config::set_refresh(path, interval).map(|_| ())
    }
}

fn persistence_outcome_message(
    applied_summary: String,
    persist_result: Result<(), config::ConfigError>,
) -> PaletteMessage {
    match persist_result {
        Ok(()) => PaletteMessage::success(applied_summary),
        Err(error) => PaletteMessage::error(format!(
            "{applied_summary} (applied for this session, failed to persist: {})",
            format_error_chain(&error)
        )),
    }
}

/// Deletes the word before the end of `buffer`, matching `<C-w>` in vim's
/// insert mode and in readline: trailing whitespace goes first, then the run
/// of non-whitespace before it. An empty buffer is left alone.
pub(super) fn delete_word_before(buffer: &mut String) {
    while buffer.ends_with(char::is_whitespace) {
        buffer.pop();
    }
    while !buffer.is_empty() && !buffer.ends_with(char::is_whitespace) {
        buffer.pop();
    }
}
