//! The loop's input vocabulary: what a keypress or mouse action means, and in
//! which mode.
//!
//! Kept apart from the loop that consumes these so the key bindings in
//! [`super::keymap`], the pure view handlers in [`super::view_events`], and
//! the loop actions in [`super::event_loop`] can all be read against one
//! shared definition.
//!
//! Bindings follow vim, and AstroNvim where it has a convention: `j`/`k` and
//! arrows move, `gg`/`G` jump to the ends, `<C-d>`/`<C-u>` scroll a half page,
//! `:` opens the command line, and `<Space>` is the leader that opens a
//! which-key popup.

use crate::tui::{
    app::{LeaderAction, TuiApp, View},
    ui::HitTarget,
};

/// Binary scroll direction for half-page modal motions (`<C-u>`/`PageUp` vs
/// `<C-d>`/`PageDown`), preventing zero or arbitrary signed magnitudes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollDirection {
    Up,
    Down,
}

impl ScrollDirection {
    pub(super) const fn as_sign(self) -> i32 {
        match self {
            Self::Up => -1,
            Self::Down => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeEvent {
    Quit,
    Refresh,
    IncreaseRefreshInterval,
    DecreaseRefreshInterval,
    /// Opens the `:` command palette.
    OpenPalette,
    /// Opens the theme picker if closed, closes it if open (`t`/`T`/`F2`).
    ToggleThemeSettings,
    /// Opens the config editor if closed, closes it if open (`c`/`C`).
    ToggleConfigEditor,
    /// Opens the reading chart if closed, closes it if open (`h`/`H`).
    ToggleHistory,
    /// Closes whichever modal view/field-edit is active; quitting on a bare
    /// `Esc` at the dashboard is still handled by the `Quit` variant above.
    Escape,
    NavUp,
    NavDown,
    /// `g` — the prefix half of vim's `gg`; only the second one jumps.
    GPrefix,
    /// Jump to the top of the active list (`gg`, `Home`).
    NavFirst,
    /// `G` — jump to the bottom of the active list.
    NavLast,
    /// `<C-d>` / `<C-u>` / `PageDown` / `PageUp` — half-page scroll.
    NavHalfPage(ScrollDirection),
    /// Commits a field edit, applies a theme selection, or submits the
    /// palette line, depending on which view is open.
    Confirm,
    /// A printable character typed into the palette or an editing field.
    PaletteChar(char),
    PaletteBackspace,
    /// `<C-w>` — delete the word before the cursor in a text field.
    DeleteWordBefore,
    /// `<C-u>` — clear the whole line in a text field.
    ClearLine,
    /// `<Space>` on the dashboard: arm the leader and show which-key.
    ToggleLeader,
    /// The second key of a leader sequence.
    LeaderKey(char),
    /// A left click at a terminal cell, resolved against the renderer's hit
    /// map by the event loop.
    MouseClick(u16, u16),
    /// The terminal dimensions changed; redraw so layout and hit map stay current.
    Resize,
    /// An unbound keypress during the startup splash; dismisses the splash
    /// without priming the main loop.
    DismissSplash,
    Ignored,
}

/// Pure view/model events dispatched across the `event_loop` -> `view_events`
/// seam.
///
/// Loop-owned events (`Quit`, `Refresh`, interval adjustments, `LeaderKey`,
/// `MouseClick`, `GPrefix`, `Resize`, `Ignored`, `DismissSplash`) are resolved
/// in [`super::event_loop`] before this boundary, so view handlers never carry
/// unreachable arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ViewEvent {
    OpenPalette,
    ToggleThemeSettings,
    ToggleConfigEditor,
    ToggleHistory,
    Escape,
    NavUp,
    NavDown,
    NavFirst,
    NavLast,
    NavHalfPage(ScrollDirection),
    Confirm,
    PaletteChar(char),
    PaletteBackspace,
    DeleteWordBefore,
    ClearLine,
    ToggleLeader,
}

/// Resolved action ready for [`super::event_loop`].
///
/// Separates loop-owned operations (clock, scheduler, hit map, quit, redraw)
/// from pure model updates ([`ViewEvent`]) so neither `event_loop` nor
/// `view_events` carries unreachable arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopAction {
    Quit,
    Redraw,
    Noop,
    Refresh,
    IncreaseRefreshInterval,
    DecreaseRefreshInterval,
    MouseClick(u16, u16),
    View(ViewEvent),
}

/// Resolves a raw [`RuntimeEvent`] into a concrete [`LoopAction`], owning both
/// `pending_g` clearing and leader-key lookup in one place.
pub(super) fn resolve_loop_action(event: RuntimeEvent, app: &mut TuiApp) -> LoopAction {
    // Non-input events (resizes, key releases, focus changes) must not cancel
    // a half-typed `g` prefix.
    let had_pending_g = if matches!(event, RuntimeEvent::Resize | RuntimeEvent::Ignored) {
        app.pending_g
    } else {
        std::mem::take(&mut app.pending_g)
    };

    match event {
        RuntimeEvent::Quit => LoopAction::Quit,
        RuntimeEvent::Refresh => LoopAction::Refresh,
        RuntimeEvent::IncreaseRefreshInterval => LoopAction::IncreaseRefreshInterval,
        RuntimeEvent::DecreaseRefreshInterval => LoopAction::DecreaseRefreshInterval,
        RuntimeEvent::MouseClick(column, row) => LoopAction::MouseClick(column, row),
        RuntimeEvent::Resize => LoopAction::Redraw,
        RuntimeEvent::Ignored | RuntimeEvent::DismissSplash => LoopAction::Noop,
        RuntimeEvent::LeaderKey(key) => leader_action(app.resolve_leader(key)),
        RuntimeEvent::GPrefix if !had_pending_g => {
            app.pending_g = true;
            LoopAction::Noop
        }
        RuntimeEvent::GPrefix | RuntimeEvent::NavFirst => LoopAction::View(ViewEvent::NavFirst),
        RuntimeEvent::OpenPalette => LoopAction::View(ViewEvent::OpenPalette),
        RuntimeEvent::ToggleThemeSettings => LoopAction::View(ViewEvent::ToggleThemeSettings),
        RuntimeEvent::ToggleConfigEditor => LoopAction::View(ViewEvent::ToggleConfigEditor),
        RuntimeEvent::ToggleHistory => LoopAction::View(ViewEvent::ToggleHistory),
        RuntimeEvent::Escape => LoopAction::View(ViewEvent::Escape),
        RuntimeEvent::NavUp => LoopAction::View(ViewEvent::NavUp),
        RuntimeEvent::NavDown => LoopAction::View(ViewEvent::NavDown),
        RuntimeEvent::NavLast => LoopAction::View(ViewEvent::NavLast),
        RuntimeEvent::NavHalfPage(direction) => LoopAction::View(ViewEvent::NavHalfPage(direction)),
        RuntimeEvent::Confirm => LoopAction::View(ViewEvent::Confirm),
        RuntimeEvent::PaletteChar(c) => LoopAction::View(ViewEvent::PaletteChar(c)),
        RuntimeEvent::PaletteBackspace => LoopAction::View(ViewEvent::PaletteBackspace),
        RuntimeEvent::DeleteWordBefore => LoopAction::View(ViewEvent::DeleteWordBefore),
        RuntimeEvent::ClearLine => LoopAction::View(ViewEvent::ClearLine),
        RuntimeEvent::ToggleLeader => LoopAction::View(ViewEvent::ToggleLeader),
    }
}

/// Maps every resolved [`LeaderAction`] exhaustively to its [`LoopAction`].
fn leader_action(action: LeaderAction) -> LoopAction {
    match action {
        LeaderAction::Quit => LoopAction::Quit,
        // An unbound key just closes the popup, which already happened when
        // `resolve_leader` ran — so only the repaint is left.
        LeaderAction::Dismiss => LoopAction::Redraw,
        LeaderAction::Refresh => LoopAction::Refresh,
        LeaderAction::OpenThemes => LoopAction::View(ViewEvent::ToggleThemeSettings),
        LeaderAction::OpenConfig => LoopAction::View(ViewEvent::ToggleConfigEditor),
        LeaderAction::OpenHistory => LoopAction::View(ViewEvent::ToggleHistory),
        LeaderAction::OpenPalette => LoopAction::View(ViewEvent::OpenPalette),
        LeaderAction::LongerInterval => LoopAction::IncreaseRefreshInterval,
        LeaderAction::ShorterInterval => LoopAction::DecreaseRefreshInterval,
    }
}

/// What a raw keypress means depends on which view is open and whether a
/// config-editor field is mid-edit — `read_event` needs this to decide, for
/// example, whether `Char('t')` types the letter "t" into a URL field or
/// toggles the theme picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputMode {
    /// Startup splash: normal bindings prime the main loop, any other keypress
    /// dismisses the splash, and mouse events are ignored.
    Splash,
    /// Dashboard: single-key shortcuts (`q`, `r`, `+`/`-`, `:`, `t`, `c`) and
    /// the `<Space>` leader.
    Normal,
    /// The which-key popup is open and the next key resolves the sequence.
    Leader,
    /// A modal view (theme picker / config editor) is open but no text
    /// field is being edited: vim motions navigate, Enter acts, Esc closes.
    ModalNav,
    /// A text field (palette input, or a config-editor field mid-edit) is
    /// capturing every printable character.
    TextEntry,
}

pub(super) fn input_mode(app: &TuiApp) -> InputMode {
    // The leader popup outranks the dashboard's own shortcuts: once it is
    // armed, the next key belongs to the sequence.
    if app.leader_pending && app.view == View::Dashboard {
        return InputMode::Leader;
    }

    match app.view {
        View::Dashboard => InputMode::Normal,
        View::CommandPalette => InputMode::TextEntry,
        View::ConfigEditor if app.config_editor_editing.is_some() => InputMode::TextEntry,
        View::ConfigEditor | View::ThemeSettings | View::History => InputMode::ModalNav,
    }
}

/// Applies a resolved mouse click if the target belongs to the active view and
/// actually moves selection. Returns whether state changed so the loop skips
/// no-op redraws and ignores stale hit-map entries from other views.
pub(super) fn apply_hit(app: &mut TuiApp, target: HitTarget) -> bool {
    match (app.view, target) {
        (View::ThemeSettings, HitTarget::ThemeRow(index)) => {
            let before_cursor = app.theme_cursor();
            let before_theme = app.theme;
            app.select_theme_index(index);
            app.theme_cursor() != before_cursor || app.theme != before_theme
        }
        (View::ConfigEditor, HitTarget::ConfigRow(index)) => {
            let before = app.config_field_cursor();
            app.select_config_field_index(index);
            app.config_field_cursor() != before
        }
        (View::History, HitTarget::HistoryRow(index)) => {
            let before = app.history_metric_id();
            app.select_history_metric_index(index);
            app.history_metric_id() != before
        }
        _ => false,
    }
}
