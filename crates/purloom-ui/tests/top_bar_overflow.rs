mod chrome_rig;
mod pin_rig;

use purloom_gfx::{Command, Rect, Scene};
use purloom_ui::theme::{MENU_ROW_HEIGHT, RADIUS_PANEL, SURFACE_RAISED};
use purloom_ui::views::{PinAction, ShellAction, StripState};
use purloom_ui::{Event, Key, MenuItem, MenuState, TextSystem, Ui, WidgetId};

use chrome_rig::at;
use pin_rig::{cell, center, faces, numbered, pin_actions, title_cell, Bar};

const WIDTH: f32 = 640.0;
const SHOWN: usize = 10;
const CELLS: usize = SHOWN + 1;
type Closer = fn(&mut Bar);
const ID: WidgetId = WidgetId::new("test.overflow");

fn crowded() -> Bar {
    let mut pins = numbered(16);
    pins[11].enabled = false;
    pins[12].on = Some(true);
    pins[13].on = Some(false);
    Bar::new(WIDTH, pins)
}

fn more() -> Rect {
    cell(WIDTH, CELLS, SHOWN)
}

fn open(bar: &mut Bar) {
    let (x, y) = center(more());
    assert!(pin_actions(&bar.click(x, y)).is_empty());
    assert!(bar.state.strip.overflow.open);
}

fn panels(scene: &Scene) -> Vec<Rect> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Rect {
                rect,
                radius,
                color,
            } if *color == SURFACE_RAISED && *radius == RADIUS_PANEL => Some(*rect),
            _ => None,
        })
        .collect()
}

fn popup(scene: &Scene) -> Rect {
    let quiet = panels(&Bar::new(WIDTH, numbered(16)).idle()).len();
    let panels = panels(scene);
    assert_eq!(panels.len(), quiet + 1, "one more panel than a closed menu");
    panels[quiet]
}

fn rows(bar: &Bar) -> Vec<MenuItem> {
    bar.config.pins[SHOWN..]
        .iter()
        .map(|pin| MenuItem {
            label: pin.label.to_owned(),
            shortcut: pin.shortcut.map(str::to_owned),
            enabled: pin.enabled,
            checked: pin.on,
            separator_after: false,
        })
        .collect()
}

fn row_center(popup: Rect, row: usize) -> (f32, f32) {
    (
        popup.x + popup.width / 2.0,
        popup.y + MENU_ROW_HEIGHT * row as f32 + MENU_ROW_HEIGHT / 2.0,
    )
}

#[test]
fn sixteen_pins_in_the_minimum_window_show_ten_and_a_more_button() {
    let mut bar = crowded();
    let seen: Vec<Rect> = faces(&bar.idle()).iter().map(|face| face.0).collect();
    let wanted: Vec<Rect> = (0..CELLS).map(|index| cell(WIDTH, CELLS, index)).collect();
    assert_eq!(seen, wanted);
    assert_eq!(seen[SHOWN], more());
}

#[test]
fn the_more_button_appears_only_when_something_is_hidden() {
    let mut fits = Bar::new(WIDTH, numbered(11));
    let seen = faces(&fits.idle());
    assert_eq!(seen.len(), 11);
    assert_eq!(seen[10].0, cell(WIDTH, 11, 10));
    let mut crowded = Bar::new(WIDTH, numbered(12));
    let seen = faces(&crowded.idle());
    assert_eq!(seen.len(), 11);
    assert_eq!(seen[10].0, cell(WIDTH, 11, 10));
    let mut roomy = Bar::new(1280.0, numbered(24));
    assert_eq!(faces(&roomy.idle()).len(), 24);
}

#[test]
fn a_click_on_more_opens_the_hidden_rows_with_their_keys_and_greyed_ones() {
    let mut bar = crowded();
    open(&mut bar);
    assert_eq!(bar.state.strip.overflow.anchor, more());
    let scene = bar.idle();
    let items = rows(&bar);
    assert_eq!(items.len(), 6);
    let mut standalone = Ui::new(TextSystem::bundled());
    standalone.begin_frame(WIDTH as u32, 400, 0.0, &[]);
    let mut state = MenuState {
        open: true,
        anchor: more(),
        highlighted: None,
    };
    standalone.menu(ID, &items, &mut state);
    let wanted = standalone.end_frame().commands().to_vec();
    assert!(!wanted.is_empty());
    let drawn = scene.commands();
    assert_eq!(drawn[drawn.len() - wanted.len()..], wanted[..]);
    assert_eq!(popup(&scene).height, MENU_ROW_HEIGHT * 6.0);
}

#[test]
fn choosing_a_row_reports_its_index_in_the_whole_list() {
    for row in [0, 2, 3, 4, 5] {
        let mut bar = crowded();
        open(&mut bar);
        let panel = popup(&bar.idle());
        let (x, y) = row_center(panel, row);
        let actions = bar.click(x, y);
        assert_eq!(
            actions,
            vec![ShellAction::Pin(PinAction::Overflow(SHOWN + row))],
            "{row}"
        );
        assert!(!bar.state.strip.overflow.open, "{row}");
    }
}

#[test]
fn a_grey_row_cannot_be_chosen_and_keeps_the_menu_open() {
    let mut bar = crowded();
    open(&mut bar);
    let panel = popup(&bar.idle());
    let (x, y) = row_center(panel, 1);
    assert!(bar.click(x, y).is_empty());
    assert!(bar.state.strip.overflow.open);
}

#[test]
fn enter_chooses_the_highlighted_row_and_escape_only_closes() {
    let mut bar = crowded();
    open(&mut bar);
    bar.key(Key::Down);
    let chosen = bar.key(Key::Enter);
    assert_eq!(
        chosen,
        vec![ShellAction::Pin(PinAction::Overflow(SHOWN))],
        "the first row"
    );
    open(&mut bar);
    let closed = bar.key(Key::Escape);
    assert!(closed.is_empty());
    assert!(!bar.state.strip.overflow.open);
}

#[test]
fn a_click_outside_only_closes_the_menu() {
    let mut bar = crowded();
    open(&mut bar);
    assert!(bar.click(100.0, 300.0).is_empty());
    assert!(!bar.state.strip.overflow.open);
}

#[test]
fn while_the_menu_is_open_a_click_on_a_direct_button_only_closes_it() {
    let mut bar = crowded();
    open(&mut bar);
    let (x, y) = center(cell(WIDTH, CELLS, 0));
    let actions = bar.click(x, y);
    assert!(pin_actions(&actions).is_empty());
    assert!(!bar.state.strip.overflow.open);
    let again = bar.click(x, y);
    assert_eq!(pin_actions(&again), vec![PinAction::Run(0)]);
}

#[test]
fn hovering_a_title_while_the_overflow_menu_is_open_opens_no_title_menu() {
    let mut bar = crowded();
    open(&mut bar);
    let file = title_cell(0);
    bar.frame(&[Event::PointerMoved(at(file.x + 6.0, 15.0))]);
    assert_eq!(bar.state.strip.open, None);
    assert!(bar.state.strip.overflow.open);
}

#[test]
fn the_more_button_is_lit_while_its_menu_is_open() {
    let mut bar = crowded();
    let closed = faces(&bar.idle());
    open(&mut bar);
    let lit = faces(&bar.idle());
    let (shut, shown) = (closed[SHOWN], lit[SHOWN]);
    assert_eq!(shut.0, shown.0);
    assert_ne!(shut.1, shown.1);
    assert_ne!(shut.2, shown.2);
}

#[test]
fn the_keyboard_focus_is_gone_once_the_menu_is_closed_in_any_way() {
    let closers: [(&str, Closer); 5] = [
        ("choose", |bar| {
            let panel = popup(&bar.idle());
            let (x, y) = row_center(panel, 0);
            bar.click(x, y);
        }),
        ("escape", |bar| {
            bar.key(Key::Escape);
        }),
        ("outside", |bar| {
            bar.click(100.0, 300.0);
        }),
        ("state reset", |bar| {
            bar.state.strip = StripState::default();
            bar.idle();
        }),
        ("nothing hidden any more", |bar| {
            bar.config.pins.truncate(8);
            bar.idle();
        }),
    ];
    for (name, close) in closers {
        let mut bar = crowded();
        open(&mut bar);
        bar.idle();
        assert!(
            bar.rig.ui.wants_keyboard(),
            "{name}: the open menu has the focus"
        );
        close(&mut bar);
        assert!(!bar.rig.ui.wants_keyboard(), "{name}");
        assert!(!bar.state.strip.overflow.open, "{name}");
    }
}

#[test]
fn an_open_state_with_nothing_hidden_is_closed_by_the_strip() {
    let mut bar = Bar::new(1280.0, numbered(6));
    bar.state.strip.overflow.open = true;
    let scene = bar.idle();
    assert!(!bar.state.strip.overflow.open);
    assert_eq!(
        panels(&scene).len(),
        panels(&Bar::new(1280.0, numbered(6)).idle()).len()
    );
    assert!(!bar.rig.ui.wants_keyboard());
}
