use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::{
    MENU_ROW_HEIGHT, SHELL_BASE, SPACE_3, SPACE_6, TEXT_13, TEXT_MUTED, TEXT_PRIMARY,
};
use purloom_ui::{MenuState, TextLayout, TextSystem, WidgetId};

mod common;
mod shell_rig;
use shell_rig::{menu_items, Rig};

const MENU: WidgetId = WidgetId::new("menu");
const ANCHOR: Rect = Rect::new(20.0, 20.0, 60.0, 24.0);
const LABEL: &str = "Command Bar…";
const KEYS: &str = "Cmd+K";
const WINDOW: (u32, u32) = (600, 300);
const NARROW: (u32, u32) = (150, 300);

type Glyphs<'a> = Vec<(i32, i32, &'a Mask)>;

fn open(size: (u32, u32)) -> (Rig, Rect) {
    let mut rig = Rig::new(size);
    let items = menu_items(&["Command Bar…@Cmd+K", "Zoom in"]);
    let mut state = MenuState {
        open: true,
        anchor: ANCHOR,
        highlighted: None,
    };
    rig.frame(&[], |ui| ui.menu(MENU, &items, &mut state));
    let popup = rig.popups().first().copied().expect("the open menu");
    (rig, popup)
}

fn first_row(commands: &[Command], popup: Rect, color: Color) -> Glyphs<'_> {
    let (top, bottom) = (popup.y as i32, (popup.y + MENU_ROW_HEIGHT) as i32);
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Mask {
                x,
                y,
                mask,
                color: ink,
            } if *ink == color && (top..bottom).contains(y) => Some((*x, *y, mask.as_ref())),
            _ => None,
        })
        .collect()
}

fn drawn(layout: &TextLayout, origin: Point, color: Color, fonts: &mut TextSystem) -> Scene {
    let mut scene = Scene::with_scale(WINDOW.0, WINDOW.1, 1.0, SHELL_BASE);
    fonts.draw(&mut scene, layout, origin, color);
    scene
}

fn glyphs(scene: &Scene) -> Glyphs<'_> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask { x, y, mask, .. } => Some((*x, *y, mask.as_ref())),
            _ => None,
        })
        .collect()
}

fn label_origin(popup: Rect) -> Point {
    Point::new(
        (popup.x + SPACE_3).round(),
        (popup.y + (MENU_ROW_HEIGHT - TEXT_13.line_height) / 2.0).round(),
    )
}

fn keys_origin(popup: Rect, keys: &TextLayout) -> Point {
    let label = label_origin(popup);
    Point::new((popup.right() - SPACE_3 - keys.width()).round(), label.y)
}

#[test]
fn the_widest_row_keeps_its_whole_label_when_the_frame_rounds_below_the_natural_width() {
    let mut fonts = TextSystem::bundled();
    let label = fonts.layout(LABEL, TEXT_13, None);
    let keys = fonts.layout(KEYS, TEXT_13, None);
    let natural = 2.0 * SPACE_3 + SPACE_6 + label.width() + keys.width();
    let (rig, popup) = open(WINDOW);

    assert_eq!(popup.width, (ANCHOR.x + natural).round() - ANCHOR.x.round());
    assert!(popup.width < natural, "{} < {natural}", popup.width);

    let want_label = drawn(&label, label_origin(popup), TEXT_PRIMARY, &mut fonts);
    let want_keys = drawn(&keys, keys_origin(popup, &keys), TEXT_MUTED, &mut fonts);
    let got_label = first_row(&rig.commands, popup, TEXT_PRIMARY);
    let got_keys = first_row(&rig.commands, popup, TEXT_MUTED);
    assert_eq!(got_label.len(), glyphs(&want_label).len());
    assert_eq!(got_label.last(), glyphs(&want_label).last());
    assert_eq!(got_label, glyphs(&want_label));
    assert_eq!(got_keys, glyphs(&want_keys));
}

#[test]
fn a_window_narrower_than_the_row_still_truncates_the_label() {
    let mut fonts = TextSystem::bundled();
    let label = fonts.layout(LABEL, TEXT_13, None);
    let keys = fonts.layout(KEYS, TEXT_13, None);
    let (rig, popup) = open(NARROW);

    assert_eq!(popup.width, NARROW.0 as f32);
    let room = popup.width - 2.0 * SPACE_3 - SPACE_6 - keys.width();
    assert!(label.width() > room, "{} > {room}", label.width());

    let cut = fonts.truncated(LABEL, TEXT_13, room);
    let want_cut = drawn(&cut, label_origin(popup), TEXT_PRIMARY, &mut fonts);
    let want_full = drawn(&label, label_origin(popup), TEXT_PRIMARY, &mut fonts);
    let want_keys = drawn(&keys, keys_origin(popup, &keys), TEXT_MUTED, &mut fonts);
    let got_label = first_row(&rig.commands, popup, TEXT_PRIMARY);
    let got_keys = first_row(&rig.commands, popup, TEXT_MUTED);
    assert_eq!(got_label, glyphs(&want_cut));
    assert_ne!(got_label, glyphs(&want_full));
    assert_eq!(got_keys, glyphs(&want_keys));
}
