//! The `<Space>` leader sequence, modeled on AstroNvim's which-key.
//!
//! Pressing the leader does not act on its own — it arms a pending state and
//! shows the popup listing what the next key does. That is the whole point of
//! which-key: the menu is discoverable rather than memorized, so an unbound
//! second key cancels quietly instead of guessing.

use super::TuiApp;

/// Thematic groups in the which-key popup, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderSection {
    Monitor,
    Workspace,
    Session,
}

impl LeaderSection {
    pub const ALL: [Self; 3] = [Self::Monitor, Self::Workspace, Self::Session];

    pub const fn heading(self) -> &'static str {
        match self {
            Self::Monitor => "MONITOR",
            Self::Workspace => "WORKSPACE",
            Self::Session => "SESSION",
        }
    }

    pub const fn detail(self) -> &'static str {
        match self {
            Self::Monitor => "live readings",
            Self::Workspace => "views & settings",
            Self::Session => "refresh cadence",
        }
    }
}

/// One row of the which-key popup: the key to press, and what it does.
///
/// Mnemonics follow AstroNvim's conventions where they overlap (`q` quit,
/// `t` toggles/themes, `c` config), so muscle memory carries over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaderBinding {
    pub key: char,
    pub label: &'static str,
    section: LeaderSection,
}

impl LeaderBinding {
    pub const fn section(&self) -> LeaderSection {
        self.section
    }
}

pub const LEADER_BINDINGS: &[LeaderBinding] = &[
    LeaderBinding {
        key: 'r',
        label: "Refresh now",
        section: LeaderSection::Monitor,
    },
    LeaderBinding {
        key: 't',
        label: "Themes",
        section: LeaderSection::Workspace,
    },
    LeaderBinding {
        key: 'c',
        label: "Config editor",
        section: LeaderSection::Workspace,
    },
    LeaderBinding {
        key: 'h',
        label: "History chart",
        section: LeaderSection::Monitor,
    },
    LeaderBinding {
        key: ':',
        label: "Command palette",
        section: LeaderSection::Workspace,
    },
    LeaderBinding {
        key: '+',
        label: "Longer interval",
        section: LeaderSection::Session,
    },
    LeaderBinding {
        key: '-',
        label: "Shorter interval",
        section: LeaderSection::Session,
    },
    LeaderBinding {
        key: 'q',
        label: "Quit",
        section: LeaderSection::Session,
    },
];

/// What the runtime should do once the leader sequence resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderAction {
    Refresh,
    OpenThemes,
    OpenConfig,
    OpenHistory,
    OpenPalette,
    LongerInterval,
    ShorterInterval,
    Quit,
    /// The key was not bound — close the popup and do nothing else.
    Dismiss,
}

impl TuiApp {
    /// Arms the leader. A second `<Space>` cancels, matching how which-key
    /// lets you back out with the same key you came in on.
    pub fn toggle_leader(&mut self) {
        self.leader_pending = !self.leader_pending;
        self.pending_g = false;
    }

    pub fn cancel_leader(&mut self) {
        self.leader_pending = false;
    }

    /// Resolves the second key of the sequence and disarms.
    pub fn resolve_leader(&mut self, key: char) -> LeaderAction {
        self.leader_pending = false;

        match key {
            'r' => LeaderAction::Refresh,
            't' => LeaderAction::OpenThemes,
            'c' => LeaderAction::OpenConfig,
            'h' => LeaderAction::OpenHistory,
            ':' => LeaderAction::OpenPalette,
            '+' | '=' => LeaderAction::LongerInterval,
            '-' | '_' => LeaderAction::ShorterInterval,
            'q' => LeaderAction::Quit,
            _ => LeaderAction::Dismiss,
        }
    }
}
