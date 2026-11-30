//! Unit tests for `V2Workbench`.

use purloom_gfx::Rect;
use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton, ThemeId};

use crate::shell::V2Workbench;
use crate::snapshot::{StudioViewModel, V2Action, ViewMode};
use crate::topbar::{self, TOPBAR_H};

#[test]
fn renders_all_four_figma_showcase_modes_without_panic() {
    let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
    for (theme, mode, peek) in [
        (ThemeId::Day, ViewMode::Arrange, true),
        (ThemeId::Night, ViewMode::Mix, true),
        (ThemeId::Meadow, ViewMode::Edit, false),
        (ThemeId::Tide, ViewMode::Comp, true),
    ] {
        wb.set_theme(theme);
        wb.set_view_mode(mode);
        wb.workspace.peeks.clear();
        if peek {
            wb.open_showcase_peek();
        }
        let out = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
        assert!(!out.frame.base.commands().is_empty());
    }
}

#[test]
fn space_toggles_play_and_escape_dismisses_peek() {
    let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
    wb.open_showcase_peek();
    assert_eq!(wb.workspace.peeks.len(), 1);
    let _ = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        }],
    );
    assert!(wb.workspace.peeks.is_empty());

    let out = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Space,
            mods: Modifiers::default(),
        }],
    );
    assert!(wb.vm.playing);
    assert!(out.actions.contains(&V2Action::TogglePlay));
}

#[test]
fn clicking_theme_button_cycles_theme_and_bumps_epoch() {
    let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
    let first = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    let pt = topbar::layout_topbar(Rect::new(0.0, 0.0, 1920.0, TOPBAR_H))
        .preset_btn
        .center();
    let events = [
        InputEvent::PointerDown {
            pos: pt,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerUp {
            pos: pt,
            button: PointerButton::Primary,
            time: 0.12,
        },
    ];
    let out = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &events);
    assert_eq!(wb.workspace.theme, ThemeId::Night);
    assert!(out.theme_epoch > first.theme_epoch);
}

#[test]
fn hidpi_scene_matches_exact_physical_surface_pixels() {
    let mut wb = V2Workbench::bundled_for_tests(StudioViewModel::showcase());
    let scaled = wb.frame(1440, 900, 1.5, 1.0 / 60.0, &[]);
    assert_eq!(scaled.frame.width(), 2160);
    assert_eq!(scaled.frame.height(), 1350);
    assert!((scaled.frame.scale() - 1.5).abs() < 1e-4);

    let odd = wb.frame_physical(2161, 1351, 1.5, 1.0 / 60.0, &[]);
    assert_eq!(odd.frame.width(), 2161);
    assert_eq!(odd.frame.height(), 1351);
    assert!((odd.frame.scale() - 1.5).abs() < 1e-4);
}
