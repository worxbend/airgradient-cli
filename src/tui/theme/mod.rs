//! Themes: the colours and styles every part of the dashboard draws with.
//!
//! A [`Theme`] is a plain data table ([`palette`]) plus the small helpers that
//! turn it into concrete `Style`s. Lookup by id is deliberately forgiving in
//! one direction and strict in the other — see [`Theme::by_id`] and
//! [`Theme::find`].

mod palette;
mod tokens;

pub use tokens::VisualState;

pub use palette::ALL;

#[cfg(test)]
mod tests;

use ratatui::style::{Color, Modifier, Style};

use crate::sensors::{Status, Trend};

/// Minimum dashboard contract shared by runtime rendering and render tests.
/// Smaller terminals show a compact fallback instead of overlapping panels.
pub const MIN_TERMINAL_WIDTH: u16 = 36;
pub const MIN_TERMINAL_HEIGHT: u16 = 20;

/// Frame budget for the startup splash animation, shared by the runtime
/// (which drives frame timing) and the renderer (which computes shimmer
/// phase / progress-bar fill from `frame_no as f64 / SPLASH_TOTAL_FRAMES as f64`).
pub const SPLASH_TOTAL_FRAMES: u64 = 24;

/// A selectable color palette for the TUI, chosen via the `theme` config
/// field, `--theme`, or the in-app theme settings view (`t`/`F2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub id: &'static str,
    pub label: &'static str,
    /// Base terminal background, painted behind every screen so nothing is
    /// terminal-transparent.
    pub bg: Color,
    /// Primary accent (titles, app name, active highlights).
    pub accent: Color,
    /// Secondary accent (alt borders, "very unhealthy" status).
    pub accent_alt: Color,
    /// Default body text.
    pub fg: Color,
    /// Secondary / dimmed text.
    pub muted: Color,
    /// Unfocused panel border.
    pub border: Color,
    /// Focused panel border.
    pub border_focus: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub info: Color,
    /// Inverse/header background, e.g. status-line segments.
    pub highlight_bg: Color,
    pub highlight_fg: Color,
    /// Whether this theme assumes a Nerd Font-patched terminal font.
    ///
    /// Tied to the theme rather than to a separate setting because the choice
    /// is the same one: `mono` exists for a plain TTY, and a plain TTY is
    /// exactly where Private Use Area glyphs draw as empty boxes. Picking the
    /// TTY-safe theme therefore picks the TTY-safe icons too, with nothing
    /// further to configure.
    pub nerd_icons: bool,
}

/// Blend `tint` into `base` by `t` (0.0 = `base`, 1.0 = `tint`). Only defined
/// for `Rgb` colors; any named/reset color passes `base` through unchanged so
/// the TTY-safe `Mono` theme is never tinted away from the user's terminal
/// palette.
pub(crate) fn blend(base: Color, tint: Color, t: f32) -> Color {
    match (base, tint) {
        (Color::Rgb(br, bg, bb), Color::Rgb(tr, tg, tb)) => {
            let mix = |b: u8, t_channel: u8| -> u8 {
                let b = f32::from(b);
                let t_channel = f32::from(t_channel);
                (b + (t_channel - b) * t).round().clamp(0.0, 255.0) as u8
            };
            Color::Rgb(mix(br, tr), mix(bg, tg), mix(bb, tb))
        }
        _ => base,
    }
}

impl Theme {
    pub fn default_theme() -> Theme {
        palette::DEFAULT
    }

    /// Look up a built-in theme by id, case-insensitively. Unknown ids fall
    /// back to the default theme rather than erroring, so a stale or
    /// hand-edited config value never blocks the TUI from starting.
    ///
    /// Use [`Theme::find`] instead when the id came from something the user
    /// just typed, where an unrecognized id is a mistake worth reporting
    /// rather than something to quietly paper over.
    pub fn by_id(id: &str) -> Theme {
        Theme::find(id).unwrap_or_else(Theme::default_theme)
    }

    /// Look up a built-in theme by id, case-insensitively, reporting an
    /// unknown id as `None`.
    pub fn find(id: &str) -> Option<Theme> {
        ALL.iter()
            .find(|theme| theme.id.eq_ignore_ascii_case(id))
            .copied()
    }

    pub fn index(self) -> usize {
        ALL.iter()
            .position(|theme| theme.id == self.id)
            .unwrap_or(0)
    }

    /// Centralizes the AQI/metric status → color mapping shared by card
    /// borders, status text, status badges, and the powerline status line's
    /// AQI dot — the "green/yellow/orange/red" scale mirrored from the
    /// physical AirGradient device's LED bar.
    pub fn status_color(&self, status: Status) -> Color {
        match status {
            Status::Unknown => self.muted,
            Status::Good => self.success,
            Status::Moderate => self.warning,
            Status::Elevated => match (self.warning, self.danger) {
                (Color::Rgb(..), Color::Rgb(..)) => blend(self.warning, self.danger, 0.5),
                // Non-RGB ANSI palettes cannot blend channels; use a distinct
                // ANSI slot between Yellow and Red without introducing RGB.
                _ => Color::LightRed,
            },
            Status::Unhealthy => self.danger,
            Status::VeryUnhealthy => match self.accent_alt {
                Color::Rgb(..) => self.accent_alt,
                // Keep TTY-safe palettes distinct from muted gray without RGB.
                _ => Color::Magenta,
            },
        }
    }

    pub fn title_style(&self) -> Style {
        Style::default()
            .fg(self.accent)
            .add_modifier(Modifier::BOLD)
    }

    pub fn muted_style(&self) -> Style {
        Style::default().fg(self.muted)
    }

    pub fn border_style(&self) -> Style {
        Style::default().fg(self.border)
    }

    pub fn active_border_style(&self) -> Style {
        Style::default().fg(self.border_focus)
    }

    pub fn good_card_style(&self) -> Style {
        self.card_surface(Status::Good)
    }

    pub fn neutral_card_style(&self) -> Style {
        self.card_surface(Status::Unknown)
    }

    pub fn warning_card_style(&self) -> Style {
        self.card_surface(Status::Moderate)
    }

    pub fn panel_style(&self) -> Style {
        self.surface_style()
    }

    pub fn command_style(&self) -> Style {
        self.key_style()
    }

    pub fn footer_style(&self) -> Style {
        self.surface_style().fg(self.muted)
    }

    pub fn label_style(&self) -> Style {
        Style::default().fg(blend(self.fg, self.muted, 0.5))
    }

    pub fn value_style(&self) -> Style {
        Style::default().fg(self.fg).add_modifier(Modifier::BOLD)
    }

    pub fn error_style(&self) -> Style {
        Style::default()
            .fg(self.danger)
            .add_modifier(Modifier::BOLD)
    }

    pub fn status_style(&self, status: Status) -> Style {
        Style::default().fg(self.status_color(status))
    }

    /// The glyph to draw for a reading, honouring this theme's font
    /// assumption.
    pub fn icon(&self, icons: crate::sensors::Icons) -> &'static str {
        icons.pick(self.nerd_icons)
    }

    /// The spinner's colour: the accent, which is the theme's "something is
    /// happening" colour everywhere else too.
    pub fn accent_style_for_spinner(&self) -> Style {
        Style::default().fg(self.accent)
    }

    pub fn trend_style(&self, trend: Trend) -> Style {
        match trend {
            Trend::Unknown => self.muted_style(),
            Trend::Stable => Style::default().fg(self.muted),
            Trend::Up => Style::default().fg(self.danger),
            Trend::Down => Style::default().fg(self.success),
        }
    }

    /// Colors a trend indicator according to the metric's scale semantics.
    ///
    /// Hazard metrics (`is_hazard = true`) treat rising values as worse and
    /// falling values as better. Symmetric comfort metrics (`is_hazard = false`,
    /// e.g. temperature or humidity) use neutral `info` styling for both
    /// directions because warming or cooling is not inherently good or bad.
    pub fn trend_style_for(&self, trend: Trend, is_hazard: bool) -> Style {
        if is_hazard {
            return self.trend_style(trend);
        }

        match trend {
            Trend::Unknown => self.muted_style(),
            Trend::Stable => Style::default().fg(self.muted),
            Trend::Up | Trend::Down => Style::default().fg(self.info),
        }
    }
}
