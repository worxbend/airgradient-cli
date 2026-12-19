//! How input reaches the app model: vim-style key sequences, the leader
//! popup, and mouse clicks resolved through the hit map.
//!
//! The timing side of the loop — deadlines, fetches, splash — is
//! [`super::loop_flow`].

use crate::tui::{app::View, ui::HitTarget};

use super::*;

#[tokio::test]
async fn gg_requires_two_presses_to_jump_to_the_top() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        // A lone `g` arms the prefix and must not move the cursor.
        RuntimeEvent::GPrefix,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.theme_cursor(), 2, "a single g must not jump");
}

#[tokio::test]
async fn a_second_g_completes_the_jump_to_the_top() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        RuntimeEvent::GPrefix,
        RuntimeEvent::GPrefix,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.theme_cursor(), 0);
}

#[tokio::test]
async fn an_interrupted_g_prefix_does_not_arm_a_later_g() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        RuntimeEvent::GPrefix,
        // Any other key breaks the pending prefix, exactly as vim does.
        RuntimeEvent::NavDown,
        RuntimeEvent::GPrefix,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(
        app.theme_cursor(),
        3,
        "the trailing g should still be armed"
    );
}

#[tokio::test]
async fn nav_last_jumps_to_the_end_of_the_theme_list() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavLast,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.theme_cursor(), crate::tui::theme::ALL.len() - 1);
}

#[tokio::test]
async fn leader_space_then_t_opens_the_theme_picker() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleLeader,
        RuntimeEvent::LeaderKey('t'),
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.view, View::ThemeSettings);
    assert!(!app.leader_pending, "the popup closes once resolved");
}

#[tokio::test]
async fn leader_q_quits_the_loop() {
    let mut terminal =
        HarnessTerminal::with_events([RuntimeEvent::ToggleLeader, RuntimeEvent::LeaderKey('q')]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("leader quit should end the loop cleanly");

    assert!(terminal.cleanup_called);
}

#[tokio::test]
async fn an_unbound_leader_key_dismisses_without_acting() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleLeader,
        RuntimeEvent::LeaderKey('z'),
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.view, View::Dashboard);
    assert!(!app.leader_pending);
}

#[tokio::test]
async fn a_click_selects_the_row_the_hit_map_reports() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::MouseClick(4, 9),
        RuntimeEvent::Quit,
    ])
    .with_hit(HitTarget::ThemeRow(5));
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.theme_cursor(), 5);
    assert_eq!(app.theme, crate::tui::theme::ALL[5]);
}

#[tokio::test]
async fn a_click_on_empty_space_changes_nothing() {
    // No `with_hit`, so the hit map reports nothing at those coordinates.
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::MouseClick(0, 0),
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.theme_cursor(), 0);
    assert_eq!(app.view, View::ThemeSettings);
}

#[tokio::test]
async fn the_chart_opens_toggles_and_takes_the_modal_motions() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleHistory,
        // The same motions every other modal view binds, moving between
        // metrics rather than list rows.
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.view, View::History);
    assert_eq!(app.history_metric().key, "pm25");
}

#[tokio::test]
async fn escape_closes_the_chart_back_to_the_dashboard() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleHistory,
        RuntimeEvent::Escape,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.view, View::Dashboard);
}

#[tokio::test]
async fn the_leader_sequence_opens_the_chart() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleLeader,
        RuntimeEvent::LeaderKey('h'),
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.view, View::History);
    assert!(!app.leader_pending, "the sequence should have disarmed");
}

#[tokio::test]
async fn clicking_a_chart_metric_selects_it() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleHistory,
        RuntimeEvent::MouseClick(4, 6),
        RuntimeEvent::Quit,
    ])
    .with_hit(HitTarget::HistoryRow(3));
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should end cleanly");

    assert_eq!(app.history_metric().key, "pm1");
}

#[tokio::test]
async fn mouse_click_clears_pending_g_prefix() {
    let mut terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavDown,
        RuntimeEvent::NavDown,
        RuntimeEvent::GPrefix,
        // Click on empty space still represents user input and breaks `gg`.
        RuntimeEvent::MouseClick(0, 0),
        RuntimeEvent::GPrefix,
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);

    run_with_adapters(&mut terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should finish cleanly");

    assert_eq!(
        app.theme_cursor(),
        2,
        "MouseClick must clear pending_g so the following g only re-arms it"
    );
}

#[tokio::test]
async fn direct_handled_events_clear_pending_g_prefix() {
    for direct in [
        RuntimeEvent::Refresh,
        RuntimeEvent::IncreaseRefreshInterval,
        RuntimeEvent::DecreaseRefreshInterval,
    ] {
        let mut terminal = HarnessTerminal::with_events([
            RuntimeEvent::ToggleThemeSettings,
            RuntimeEvent::NavDown,
            RuntimeEvent::NavDown,
            RuntimeEvent::GPrefix,
            direct,
            RuntimeEvent::GPrefix,
            RuntimeEvent::Quit,
        ]);
        let mut fetcher = HarnessFetcher::new([]);
        let mut app = app(None);

        run_with_adapters(&mut terminal, &mut app, &mut fetcher)
            .await
            .expect("loop should finish cleanly");

        assert_eq!(
            app.theme_cursor(),
            2,
            "{direct:?} must clear pending_g before the next g arrives"
        );
    }

    let mut leader_terminal = HarnessTerminal::with_events([
        RuntimeEvent::GPrefix,
        RuntimeEvent::LeaderKey('z'), // LeaderAction::Dismiss
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut app = app(None);
    app.leader_pending = true;

    run_with_adapters(&mut leader_terminal, &mut app, &mut fetcher)
        .await
        .expect("loop should finish cleanly");

    assert!(!app.pending_g, "LeaderAction::Dismiss must clear pending_g");
}

#[tokio::test]
async fn mouse_clicks_ignore_mismatched_views_and_skip_no_op_redraws() {
    // Clicking a stale ThemeRow while on the Dashboard must neither mutate the
    // theme cursor nor trigger an extra redraw.
    let mut mismatch_terminal =
        HarnessTerminal::with_events([RuntimeEvent::MouseClick(4, 9), RuntimeEvent::Quit])
            .with_hit(HitTarget::ThemeRow(5));
    let mut fetcher = HarnessFetcher::new([]);
    let mut mismatch_app = app(None);

    run_with_adapters(&mut mismatch_terminal, &mut mismatch_app, &mut fetcher)
        .await
        .expect("loop should finish cleanly");

    assert_eq!(mismatch_app.theme_cursor(), 0);
    assert_eq!(mismatch_app.theme, theme::Theme::default_theme());
    assert_eq!(
        mismatch_terminal
            .calls
            .iter()
            .filter(|call| **call == RuntimeCall::Draw)
            .count(),
        1,
        "mismatched hit target must not trigger a redraw"
    );

    // Clicking the already-selected row in ThemeSettings is a no-op redraw.
    let mut noop_terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::MouseClick(4, 4),
        RuntimeEvent::Quit,
    ])
    .with_hit(HitTarget::ThemeRow(0));
    let mut noop_app = app(None);

    run_with_adapters(&mut noop_terminal, &mut noop_app, &mut fetcher)
        .await
        .expect("loop should finish cleanly");

    assert_eq!(
        noop_terminal
            .calls
            .iter()
            .filter(|call| **call == RuntimeCall::Draw)
            .count(),
        2,
        "initial draw plus open-picker draw only; no-op click must not redraw"
    );

    // Clicking a ConfigRow while mid-edit in ConfigEditor is ignored and does
    // not redraw.
    let mut editing_terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleConfigEditor,
        RuntimeEvent::Confirm, // begin editing ServerUrl (row 0)
        RuntimeEvent::MouseClick(4, 7),
        RuntimeEvent::Quit,
    ])
    .with_hit(HitTarget::ConfigRow(3));
    let mut editing_app = app(None);

    run_with_adapters(&mut editing_terminal, &mut editing_app, &mut fetcher)
        .await
        .expect("loop should finish cleanly");

    assert_eq!(editing_app.config_field_cursor(), 0);
    assert_eq!(
        editing_terminal
            .calls
            .iter()
            .filter(|call| **call == RuntimeCall::Draw)
            .count(),
        3,
        "initial draw, open config editor, begin edit — click while editing must not redraw"
    );
}

#[tokio::test]
async fn idle_resize_redraws_without_mutating_state_or_clearing_pending_g() {
    let mut idle_terminal =
        HarnessTerminal::with_events([RuntimeEvent::Resize, RuntimeEvent::Quit]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut idle_app = app(None);

    run_with_adapters(&mut idle_terminal, &mut idle_app, &mut fetcher)
        .await
        .expect("idle resize loop should finish cleanly");

    let idle_draws = idle_terminal
        .calls
        .iter()
        .filter(|call| **call == RuntimeCall::Draw)
        .count();
    assert_eq!(idle_draws, 2, "initial draw plus resize redraw");
    assert_eq!(idle_app.view, View::Dashboard);

    // Non-input events (`Resize`, `Ignored`) between the two `g` presses of
    // `gg` must preserve the pending `g` prefix.
    for non_input in [RuntimeEvent::Resize, RuntimeEvent::Ignored] {
        let mut prefix_terminal = HarnessTerminal::with_events([
            RuntimeEvent::ToggleThemeSettings,
            RuntimeEvent::NavDown,
            RuntimeEvent::NavDown,
            RuntimeEvent::GPrefix,
            non_input,
            RuntimeEvent::GPrefix,
            RuntimeEvent::Quit,
        ]);
        let mut prefix_app = app(None);

        run_with_adapters(&mut prefix_terminal, &mut prefix_app, &mut fetcher)
            .await
            .expect("non-input event during gg should finish cleanly");

        assert_eq!(
            prefix_app.theme_cursor(),
            0,
            "{non_input:?} must not clear pending_g before the second g arrives"
        );
    }
}

#[tokio::test]
async fn half_page_scroll_direction_moves_theme_cursor_down_and_up() {
    use crate::tui::runtime::event::ScrollDirection;

    let mut down_terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavHalfPage(ScrollDirection::Down),
        RuntimeEvent::Quit,
    ]);
    let mut fetcher = HarnessFetcher::new([]);
    let mut down_app = app(None);

    run_with_adapters(&mut down_terminal, &mut down_app, &mut fetcher)
        .await
        .expect("half-page down should finish cleanly");
    assert!(
        down_app.theme_cursor() > 0,
        "ScrollDirection::Down must move cursor past index 0"
    );

    let mut roundtrip_terminal = HarnessTerminal::with_events([
        RuntimeEvent::ToggleThemeSettings,
        RuntimeEvent::NavHalfPage(ScrollDirection::Down),
        RuntimeEvent::NavHalfPage(ScrollDirection::Up),
        RuntimeEvent::Quit,
    ]);
    let mut roundtrip_app = app(None);

    run_with_adapters(&mut roundtrip_terminal, &mut roundtrip_app, &mut fetcher)
        .await
        .expect("half-page roundtrip should finish cleanly");
    assert_eq!(roundtrip_app.theme_cursor(), 0);
}
