use purloom_gfx::{Point, Rect};
use purloom_ui::{Event, Key, MenuItem, MenuOptions, MenuResponse, MenuState, Modifiers, WidgetId};

mod common;
mod shell_rig;
use shell_rig::{menu_items, p, script, Rig};

const MENU: WidgetId = WidgetId::new("menu");
const ANCHOR: Rect = Rect::new(20.0, 20.0, 60.0, 24.0);
const STANDARD: [&str; 4] = ["Open", "Save@Ctrl+S", "-Export|", "Close"];
const KEEP: MenuOptions = MenuOptions { keep_open: true };

fn at(name: &str) -> Point {
    match name {
        "open" => p(60., 56.),
        "save" => p(60., 80.),
        "export" => p(60., 104.),
        "rule" => p(60., 120.),
        "close" => p(60., 137.),
        "out" => p(300., 250.),
        other => panic!("unknown spot {other}"),
    }
}

struct Session {
    rig: Rig,
    state: MenuState,
    items: Vec<MenuItem>,
    options: Option<MenuOptions>,
}

impl Session {
    fn new(spec: &[&str], options: Option<MenuOptions>) -> Self {
        let mut session = Self {
            rig: Rig::new((400, 300)),
            state: MenuState {
                open: true,
                anchor: ANCHOR,
                highlighted: None,
            },
            items: menu_items(spec),
            options,
        };
        session.send("");
        session
    }

    fn send(&mut self, text: &str) -> Vec<MenuResponse> {
        let mut responses = Vec::new();
        for events in script(text, &at) {
            let (state, items, options) = (&mut self.state, &self.items, self.options);
            responses.push(self.rig.frame(&events, |ui| match options {
                Some(options) => ui.menu_with(MENU, items, state, options),
                None => ui.menu(MENU, items, state),
            }));
        }
        responses
    }

    fn outcome(&mut self, text: &str) -> String {
        let last = self.send(text).pop().unwrap();
        let parts = [
            last.chosen.map(|row| format!("chose:{row}")),
            last.dismissed.then(|| "dismissed".to_owned()),
            self.state.highlighted.map(|row| format!("hl:{row}")),
            (!self.state.open).then(|| "closed".to_owned()),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
    }
}

#[test]
fn a_kept_open_menu_reports_each_choice_and_stays_open_until_dismissed() {
    let table = [
        "click: click@open => chose:0 hl:0",
        "slow click: down@close | up@close => chose:3 hl:3",
        "click disabled: click@export => ",
        "click separator: click@rule => ",
        "another row after a click: click@open | click@close => chose:3 hl:3",
        "the same row twice: click@save | click@save => chose:1 hl:1",
        "idle after a click: click@open | => hl:0",
        "enter: Down | Enter => chose:0 hl:0",
        "enter again: Down | Enter | Enter => chose:0 hl:0",
        "idle after enter: Down | Enter | => hl:0",
        "space: End | Space => chose:3 hl:3",
        "keys go on after a choice: Down | Enter | Down | Enter => chose:1 hl:1",
        "enter with none: Enter | Space => ",
        "escape: Escape => dismissed closed",
        "escape after a choice: Down | Enter | Escape => dismissed closed",
        "press outside: down@out => dismissed closed",
        "secondary outside: rdown@out => dismissed closed",
        "middle outside: mdown@out => dismissed closed",
        "press outside after a choice: click@open | down@out => dismissed closed",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (input, want) = body.split_once("=>").unwrap();
        let mut session = Session::new(&STANDARD, Some(KEEP));
        assert_eq!(session.outcome(input), want.trim(), "{name}");
        let open = session.state.open;
        assert_eq!(session.rig.ui.has_focus(MENU), open, "{name}");
        assert_eq!(session.rig.ui.wants_keyboard(), open, "{name}");
        assert_eq!(session.rig.popups().len(), usize::from(open), "{name}");
    }
}

#[test]
fn every_click_on_a_row_of_a_kept_open_menu_returns_chosen() {
    let mut session = Session::new(&STANDARD, Some(KEEP));
    let rows = ["open", "close", "save", "save"];
    let chosen: Vec<_> = rows
        .iter()
        .map(|row| session.send(&format!("click@{row}"))[0].chosen)
        .collect();
    assert_eq!(chosen, [Some(0), Some(3), Some(1), Some(1)]);
    assert!(session.state.open);
    assert_eq!(session.state.highlighted, Some(1));
}

#[test]
fn a_kept_open_menu_cannot_choose_a_disabled_row_by_pointer_or_key() {
    let mut session = Session::new(&["-A", "-B"], Some(KEEP));
    let idle = session.send("Down Up Home End Enter Space | click@open | click@save");
    assert!(idle
        .iter()
        .all(|response| *response == MenuResponse::default()));
    assert!(session.state.open && session.state.highlighted.is_none());
}

#[test]
fn a_kept_open_menu_keeps_the_keyboard_until_it_closes() {
    let mut session = Session::new(&STANDARD, Some(KEEP));
    session.send("click@open | Down | Enter");
    assert!(session.rig.ui.has_focus(MENU) && session.rig.ui.wants_keyboard());
    session.send("Escape");
    assert!(!session.rig.ui.wants_keyboard());

    let mut outside = Session::new(&STANDARD, Some(KEEP));
    outside.send("click@save | down@out");
    assert!(!outside.state.open && !outside.rig.ui.wants_keyboard());
}

#[test]
fn a_kept_open_menu_closed_by_the_caller_releases_the_keyboard_on_the_next_frame() {
    let mut session = Session::new(&STANDARD, Some(KEEP));
    session.send("click@open");
    assert!(session.rig.ui.wants_keyboard());
    session.state.open = false;
    session.items.clear();
    session.send("");
    assert!(!session.rig.ui.wants_keyboard());
    assert_eq!(session.state.highlighted, None);
    assert!(session.rig.commands.is_empty());
}

#[test]
fn menu_is_menu_with_default_options_and_both_close_after_a_choice() {
    let scripts = [
        "click@open",
        "down@close | up@close",
        "click@export",
        "Down | Enter",
        "End | Space",
        "Down | Enter | Down | Enter",
        "move@save | Down | Down",
        "Escape",
        "down@out",
        "rdown@out",
        "click@open | Escape",
    ];
    for text in scripts {
        let mut plain = Session::new(&STANDARD, None);
        let mut with = Session::new(&STANDARD, Some(MenuOptions::default()));
        assert_eq!(plain.send(text), with.send(text), "{text}");
        assert_eq!(plain.state, with.state, "{text}");
        assert_eq!(plain.rig.commands, with.rig.commands, "{text}");
        assert_eq!(plain.rig.ui.focused(), with.rig.ui.focused(), "{text}");
    }
    for text in ["click@open", "Down | Enter", "End | Space"] {
        let mut with = Session::new(&STANDARD, Some(MenuOptions::default()));
        assert!(with.outcome(text).contains("closed"), "{text}");
        assert!(!with.rig.ui.wants_keyboard(), "{text}");
    }
}

fn press(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn the_space_that_chooses_a_row_of_a_kept_open_menu_is_still_spent() {
    for (key, typed_survives) in [(Key::Space, 0), (Key::Enter, 1)] {
        let mut rig = Rig::new((400, 300));
        let mut state = MenuState {
            open: true,
            anchor: ANCHOR,
            highlighted: Some(0),
        };
        let items = menu_items(&STANDARD);
        let mut frame = |events: &[Event]| {
            rig.frame(events, |ui| {
                let chosen = ui.menu_with(MENU, &items, &mut state, KEEP).chosen;
                let texts = ui
                    .events()
                    .iter()
                    .filter(|event| matches!(event, Event::Text(_)))
                    .count();
                (chosen, texts)
            })
        };
        frame(&[]);
        assert_eq!(frame(&[press(key)]), (Some(0), 0));
        assert_eq!(frame(&[Event::Text(" ".to_owned())]).1, typed_survives);
    }
}
