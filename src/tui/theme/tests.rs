//! Tests for theme lookup, palette coverage, and derived styles.

use super::{
    palette::{DEFAULT, MONO},
    *,
};

#[test]
fn by_id_falls_back_to_default_for_unknown_name() {
    assert_eq!(Theme::by_id("does-not-exist"), Theme::default_theme());
}

#[test]
fn by_id_is_case_insensitive() {
    assert_eq!(Theme::by_id("BTOP").id, "btop");
    assert_eq!(Theme::by_id("Nord").id, "nord");
}

#[test]
fn by_id_resolves_default_id() {
    assert_eq!(Theme::by_id("default"), DEFAULT);
    assert_eq!(Theme::by_id("DEFAULT"), DEFAULT);
}

#[test]
fn all_themes_have_unique_ids() {
    let mut ids: Vec<&str> = ALL.iter().map(|theme| theme.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), ALL.len());
}

#[test]
fn there_are_twenty_built_in_themes() {
    assert_eq!(ALL.len(), 20);
}

#[test]
fn index_matches_position_in_all() {
    for (i, theme) in ALL.iter().enumerate() {
        assert_eq!(theme.index(), i);
    }
}

#[test]
fn mono_theme_does_not_override_terminal_background() {
    assert_eq!(MONO.bg, Color::Reset);
}

#[test]
fn blend_interpolates_endpoints_and_midpoint_accurately() {
    let base = Color::Rgb(10, 20, 30);
    let tint = Color::Rgb(200, 150, 100);
    assert_eq!(blend(base, tint, 0.0), base);
    assert_eq!(blend(base, tint, 1.0), tint);
    assert_eq!(
        blend(Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255), 0.5),
        Color::Rgb(128, 128, 128)
    );
}

#[test]
fn blend_passes_through_non_rgb_colors() {
    assert_eq!(blend(Color::Reset, Color::Rgb(1, 2, 3), 0.5), Color::Reset);
}

#[test]
fn blend_guards_non_finite_and_clamps_out_of_range_factors() {
    let base = Color::Rgb(40, 80, 120);
    let tint = Color::Rgb(40, 200, 10);

    for non_finite in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(
            blend(base, tint, non_finite),
            base,
            "non-finite factor {non_finite:?} must return base"
        );
    }

    assert_eq!(blend(base, tint, -0.5), base);
    assert_eq!(blend(base, tint, -10.0), base);
    assert_eq!(blend(base, tint, 1.5), tint);
    assert_eq!(blend(base, tint, 10.0), tint);
}

#[test]
fn status_color_covers_every_status_distinctly_for_every_theme() {
    for theme in ALL {
        let colors = Status::ALL.map(|status| theme.status_color(status));
        for (i, a) in colors.iter().enumerate() {
            for (j, b) in colors.iter().enumerate() {
                if i != j {
                    assert_ne!(
                        a,
                        b,
                        "theme {} collapsed status colors {:?} and {:?} to {a:?}",
                        theme.id,
                        Status::ALL[i],
                        Status::ALL[j]
                    );
                }
            }
        }
    }
}

#[test]
fn status_style_matches_status_color_for_every_theme_and_status() {
    for theme in ALL {
        for status in Status::ALL {
            assert_eq!(
                theme.status_style(status).fg,
                Some(theme.status_color(status)),
                "theme {} status {status:?} style fg drifted from status_color",
                theme.id
            );
        }
    }
}

#[test]
fn mono_theme_never_emits_rgb_colors() {
    let assert_not_rgb = |label: &str, color: Color| {
        assert!(
            !matches!(color, Color::Rgb(..)),
            "mono {label} emitted RGB color {color:?}"
        );
    };

    for (label, color) in [
        ("bg", MONO.bg),
        ("accent", MONO.accent),
        ("accent_alt", MONO.accent_alt),
        ("fg", MONO.fg),
        ("muted", MONO.muted),
        ("border", MONO.border),
        ("border_focus", MONO.border_focus),
        ("success", MONO.success),
        ("warning", MONO.warning),
        ("danger", MONO.danger),
        ("info", MONO.info),
        ("highlight_bg", MONO.highlight_bg),
        ("highlight_fg", MONO.highlight_fg),
        ("surface", MONO.surface()),
        ("surface_hi", MONO.surface_hi()),
        ("track", MONO.track()),
    ] {
        assert_not_rgb(label, color);
    }

    for status in Status::ALL {
        assert_not_rgb("status_color", MONO.status_color(status));
        if let Some(bg) = MONO.card_surface(status).bg {
            assert_not_rgb("card_surface.bg", bg);
        }
    }
    assert_eq!(MONO.status_color(Status::Elevated), Color::LightRed);
    assert_eq!(MONO.status_color(Status::VeryUnhealthy), Color::Magenta);
}

#[test]
fn trend_style_for_distinguishes_hazard_and_comfort_scales() {
    for theme in ALL {
        for trend in [Trend::Unknown, Trend::Stable, Trend::Up, Trend::Down] {
            assert_eq!(theme.trend_style_for(trend, true), theme.trend_style(trend));
        }
        assert_eq!(
            theme.trend_style_for(Trend::Up, true).fg,
            Some(theme.danger)
        );
        assert_eq!(
            theme.trend_style_for(Trend::Down, true).fg,
            Some(theme.success)
        );
        assert_eq!(theme.trend_style_for(Trend::Up, false).fg, Some(theme.info));
        assert_eq!(
            theme.trend_style_for(Trend::Down, false).fg,
            Some(theme.info)
        );
        assert_eq!(
            theme.trend_style_for(Trend::Stable, false).fg,
            Some(theme.muted)
        );
        assert_eq!(
            theme.trend_style_for(Trend::Unknown, false).fg,
            Some(theme.muted)
        );
    }
}

#[test]
fn semantic_states_and_surfaces_are_complete_for_every_palette() {
    let states = [
        VisualState::Normal,
        VisualState::Focused,
        VisualState::Selected,
        VisualState::Active,
        VisualState::Disabled,
        VisualState::Success,
        VisualState::Warning,
        VisualState::Error,
        VisualState::Info,
    ];
    for theme in ALL {
        for state in states {
            let style = theme.state_style(state);
            assert_eq!(style.fg, Some(theme.state_color(state)));
            if let Some(bg) = style.bg {
                assert!(theme.is_background(bg));
            }
        }
        if theme.bg == Color::Reset {
            assert_eq!(theme.surface(), Color::Reset);
            assert_eq!(theme.surface_hi(), Color::Reset);
            assert_eq!(theme.track(), theme.border);
        } else {
            assert_ne!(theme.bg, theme.surface());
            assert_ne!(theme.surface(), theme.surface_hi());
        }
    }
}

#[test]
fn is_background_rejects_opaque_white_in_mono_and_highlight_bg_accents() {
    assert!(MONO.is_background(Color::Reset));
    assert!(!MONO.is_background(Color::White));
    assert!(!MONO.is_background(Color::Black));

    for theme in ALL {
        assert!(theme.is_background(theme.bg), "{} bg", theme.id);
        assert!(theme.is_background(theme.surface()), "{} surface", theme.id);
        assert!(
            theme.is_background(theme.surface_hi()),
            "{} surface_hi",
            theme.id
        );
        for status in Status::ALL {
            let bg = theme
                .card_surface(status)
                .bg
                .expect("card_surface must set bg");
            assert!(
                theme.is_background(bg),
                "{} card_surface({status:?})",
                theme.id
            );
        }
        assert!(
            !theme.is_background(theme.highlight_bg),
            "{} must not whitelist unused highlight_bg {:?}",
            theme.id,
            theme.highlight_bg
        );
    }
}
