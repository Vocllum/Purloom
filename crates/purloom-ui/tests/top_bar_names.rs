mod chrome_rig;
mod pin_rig;

use purloom_gfx::{Command, Rect, Scene};
use purloom_ui::theme::{ACCENT_PLAYHEAD, MENU_STRIP_HEIGHT, TEXT_12, TEXT_SECONDARY};
use purloom_ui::{Align, TextSystem, Ui};

use pin_rig::{cell, center, defaults, masks_in, numbered, strip_area, titles_right, Bar};

const LONG: &str = "A project with a very long name that has to be cut with an ellipsis";

fn name_block(width: f32, cells: usize) -> Rect {
    let right = cell(width, cells, 0).x - 12.0;
    let room = right - (titles_right() + 12.0);
    let wide = (width * 0.4).floor().min(room).max(0.0);
    Rect::new(right - wide, 0.0, wide, MENU_STRIP_HEIGHT)
}

fn written(block: Rect, text: &str) -> Vec<Command> {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1280, 400, 0.0, &[]);
    ui.label(block, text, TEXT_12.medium(), TEXT_SECONDARY, Align::End);
    ui.end_frame()
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::Mask { .. }))
        .cloned()
        .collect()
}

fn secondary(scene: &Scene, width: f32) -> Vec<Command> {
    masks_in(scene, strip_area(width))
        .into_iter()
        .filter(
            |command| matches!(command, Command::Mask { color, .. } if *color == TEXT_SECONDARY),
        )
        .collect()
}

fn dots(scene: &Scene) -> usize {
    scene
        .commands()
        .iter()
        .filter(
            |command| matches!(command, Command::Circle { color, .. } if *color == ACCENT_PLAYHEAD),
        )
        .count()
}

#[test]
fn the_name_of_the_hovered_button_replaces_the_project_name_and_its_dot() {
    for width in [640.0, 1280.0] {
        let mut bar = Bar::new(width, defaults());
        bar.config.dirty = true;
        let block = name_block(width, 6);
        for (index, expected) in [
            "Undo  Ctrl+Z",
            "Redo  Ctrl+Shift+Z",
            "Save  Ctrl+S",
            "Import audio\u{2026}",
            "Add audio track",
            "Zoom to fit",
        ]
        .into_iter()
        .enumerate()
        {
            let (x, y) = center(cell(width, 6, index));
            let scene = bar.hover(x, y);
            let wanted = written(block, expected);
            assert!(!wanted.is_empty());
            assert_eq!(secondary(&scene, width), wanted, "{width} {index}");
            assert_eq!(dots(&scene), 0, "{width} {index}");
        }
    }
}

#[test]
fn moving_away_brings_the_project_name_and_its_dot_back() {
    let mut bar = Bar::new(1280.0, defaults());
    bar.config.dirty = true;
    let before = bar.idle();
    let (x, y) = center(cell(1280.0, 6, 2));
    bar.hover(x, y);
    let after = bar.hover(600.0, 200.0);
    assert_eq!(dots(&before), 1);
    assert_eq!(dots(&after), 1);
    assert_eq!(secondary(&before, 1280.0), secondary(&after, 1280.0));
}

#[test]
fn a_grey_button_names_itself_on_hover_too() {
    let mut bar = Bar::new(1280.0, defaults());
    bar.config.pins[3].enabled = false;
    let (x, y) = center(cell(1280.0, 6, 3));
    let scene = bar.hover(x, y);
    let wanted = written(name_block(1280.0, 6), "Import audio\u{2026}");
    assert_eq!(secondary(&scene, 1280.0), wanted);
}

#[test]
fn a_long_command_name_is_cut_with_an_ellipsis_to_the_block() {
    let mut bar = Bar::new(640.0, numbered(11));
    let long: &'static str = LONG;
    bar.config.pins[0].label = long;
    bar.config.pins[0].shortcut = Some("Ctrl+Alt+Shift+L");
    let (x, y) = center(cell(640.0, 11, 0));
    let scene = bar.hover(x, y);
    let block = name_block(640.0, 11);
    let shown = secondary(&scene, 640.0);
    assert_eq!(
        shown,
        written(
            block,
            "A project with a very long name that has to be cut with an ellipsis  Ctrl+Alt+Shift+L"
        )
    );
    assert!(shown.len() < LONG.len());
}

#[test]
fn the_more_button_names_itself_more_commands() {
    let mut bar = Bar::new(640.0, numbered(16));
    let (x, y) = center(cell(640.0, 11, 10));
    let scene = bar.hover(x, y);
    let wanted = written(name_block(640.0, 11), "More commands");
    assert_eq!(secondary(&scene, 640.0), wanted);
}

#[test]
fn without_a_project_the_hovered_name_still_shows_where_the_block_has_room() {
    let mut bar = Bar::new(1280.0, defaults());
    bar.config.project = "";
    assert!(secondary(&bar.idle(), 1280.0).is_empty());
    let (x, y) = center(cell(1280.0, 6, 0));
    let scene = bar.hover(x, y);
    assert_eq!(
        secondary(&scene, 1280.0),
        written(name_block(1280.0, 6), "Undo  Ctrl+Z")
    );
}

#[test]
fn a_block_narrower_than_24_pixels_draws_no_name_no_dot_and_no_hover_text() {
    let width = 270.0;
    let mut bar = Bar::new(width, numbered(3));
    bar.config.dirty = true;
    assert!(name_block(width, 1).width < 24.0);
    let idle = bar.idle();
    assert!(secondary(&idle, width).is_empty());
    assert_eq!(dots(&idle), 0);
    let (x, y) = center(cell(width, 1, 0));
    let scene = bar.hover(x, y);
    assert!(secondary(&scene, width).is_empty());
    assert_eq!(dots(&scene), 0);
}

#[test]
fn a_block_of_24_pixels_or_more_still_draws_the_hovered_name() {
    let mut bar = Bar::new(280.0, numbered(3));
    assert!(name_block(280.0, 1).width >= 24.0);
    let (x, y) = center(cell(280.0, 1, 0));
    let scene = bar.hover(x, y);
    assert!(!secondary(&scene, 280.0).is_empty());
}
