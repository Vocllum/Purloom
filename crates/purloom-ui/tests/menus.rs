use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::{
    BORDER_SUBTLE, RADIUS_CONTROL, SURFACE_ACTIVE, SURFACE_HOVER, SURFACE_RAISED, TEXT_13,
};
use purloom_ui::{
    place_popup, MenuItem, MenuResponse, MenuState, TextSystem, Ui, WidgetId, MAX_MENU_ITEMS,
};

mod common;
mod shell_rig;
use shell_rig::{fill, menu_items, numbers, p, paints, r, script, Rig};

const MENU: WidgetId = WidgetId::new("menu");
const BASE: WidgetId = WidgetId::new("base");
const BAR: WidgetId = WidgetId::new("bar");
const DROP: WidgetId = WidgetId::new("drop");
const ANCHOR: Rect = Rect::new(20.0, 20.0, 60.0, 24.0);
const STANDARD: [&str; 4] = ["Open", "Save@Ctrl+S", "-Export|", "Close"];
const ZERO: Rect = Rect::new(0.0, 0.0, 0.0, 0.0);
const BAR_RECT: Rect = Rect::new(0.0, 0.0, 300.0, 28.0);
const TITLES: [&str; 3] = ["File", "Edit", "View"];
const DROP_RECT: Rect = Rect::new(100.0, 100.0, 200.0, 24.0);

type Draw<'a, T> = dyn FnMut(&mut Ui, &mut MenuState, &[MenuItem], &mut Option<usize>) -> T + 'a;

struct Session {
    rig: Rig,
    state: MenuState,
    items: Vec<MenuItem>,
    open: Option<usize>,
}

impl Session {
    fn new(size: (u32, u32), spec: &[&str], anchor: Rect) -> Self {
        let state = MenuState {
            open: true,
            anchor,
            highlighted: None,
        };
        let mut session = Self {
            rig: Rig::new(size),
            state,
            items: menu_items(spec),
            open: None,
        };
        session.send("");
        session
    }

    fn standard() -> Self {
        Self::new((400, 300), &STANDARD, ANCHOR)
    }

    fn closed(spec: &[&str]) -> Self {
        let mut session = Self::new((400, 300), spec, ZERO);
        session.state.open = false;
        session.send("|");
        session
    }

    fn run<T>(&mut self, text: &str, draw: &mut Draw<T>) -> T {
        let mut last = None;
        for events in script(text, &at) {
            let (state, list, open) = (&mut self.state, &self.items, &mut self.open);
            last = Some(self.rig.frame(&events, |ui| draw(ui, state, list, open)));
        }
        last.unwrap()
    }

    fn send(&mut self, text: &str) -> MenuResponse {
        self.run(text, &mut |ui, state, list, _| ui.menu(MENU, list, state))
    }

    fn bar(&mut self, text: &str) -> Rect {
        self.run(text, &mut |ui, _, _, open| {
            ui.menu_bar(BAR, BAR_RECT, &TITLES, open)
        })
    }

    fn shell(&mut self, text: &str) -> MenuResponse {
        self.run(text, &mut |ui, state, list, open| {
            state.anchor = ui.menu_bar(BAR, BAR_RECT, &TITLES, open);
            state.open = open.is_some();
            let response = ui.menu(MENU, list, state);
            if response.dismissed || response.chosen.is_some() {
                *open = None;
            }
            response
        })
    }

    fn dropdown(&mut self, text: &str) -> Option<usize> {
        let open = &mut |ui: &mut Ui, state: &mut MenuState, list: &[MenuItem], _: &mut _| {
            ui.dropdown(DROP, DROP_RECT, "Stereo", list, state)
        };
        self.run(text, open)
    }

    fn popup(&self) -> Option<Rect> {
        self.rig.popups().first().copied()
    }
}

fn cells() -> Vec<Rect> {
    let mut text = TextSystem::bundled();
    let mut x = 0.;
    let cell = |title: &&str| {
        let (start, width) = (x, text.layout(title, TEXT_13, None).width() + 24.);
        x += width;
        r(start, 0., width, 28.)
    };
    TITLES.iter().map(cell).collect()
}

fn at(name: &str) -> Point {
    match name {
        "open" => p(60., 56.),
        "save" => p(60., 80.),
        "export" => p(60., 104.),
        "rule" => p(60., 120.),
        "close" => p(60., 137.),
        "out" => p(300., 250.),
        "button" => DROP_RECT.center(),
        title => cells()[title[1..].parse::<usize>().unwrap()].center(),
    }
}

#[test]
fn placement_table() {
    let table = [
        "below: 10 20 50 24 | 160 100 | 0 0 400 300 => 10 44 160 100",
        "at a pointer: 30 40 0 0 | 160 100 | 0 0 400 300 => 30 40 160 100",
        "flipped above: 10 250 50 24 | 160 100 | 0 0 400 300 => 10 150 160 100",
        "above a pointer: 30 250 0 0 | 160 100 | 0 0 400 300 => 30 150 160 100",
        "clamped right: 350 20 50 24 | 160 100 | 0 0 400 300 => 240 44 160 100",
        "fits neither: 10 50 50 24 | 160 100 | 0 0 400 120 => 10 20 160 100",
        "taller than window: 10 20 50 24 | 160 500 | 0 0 400 300 => 10 0 160 300",
        "narrow window: 10 20 50 24 | 160 100 | 0 0 100 300 => 0 44 100 100",
        "0 x 0 window: 10 20 50 24 | 160 100 | 0 0 0 0 => 0 0 0 0",
        "NaN anchor: NaN NaN NaN NaN | 160 100 | 0 0 400 300 => 0 0 160 100",
        "infinite anchor: inf -inf inf 10 | 160 100 | 0 0 400 300 => 0 10 160 100",
        "off the top left: -500 -500 10 10 | 160 100 | 0 0 400 300 => 0 0 160 100",
        "far below: 10 5000 10 10 | 160 100 | 0 0 400 300 => 10 200 160 100",
        "fits exactly: 10 176 50 24 | 160 100 | 0 0 400 300 => 10 200 160 100",
        "fits above exactly: 10 100 50 24 | 160 100 | 0 0 400 124 => 10 0 160 100",
        "bad sizes: 10 20 50 24 | -5 NaN | 0 0 400 300 => 10 44 0 0",
        "container origin: 0 0 10 10 | 50 20 | 50 50 200 100 => 50 50 50 20",
        "container right edge: 240 60 10 10 | 50 20 | 50 50 200 100 => 200 70 50 20",
        "container below: 60 100 10 10 | 50 20 | 50 50 200 100 => 60 110 50 20",
        "container fits neither: 60 70 10 10 | 50 30 | 50 50 200 40 => 60 60 50 30",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (given, want) = body.split_once(" => ").unwrap();
        let parts: Vec<Vec<f32>> = given.split(" | ").map(numbers).collect();
        let (a, s, c, w) = (&parts[0], &parts[1], &parts[2], numbers(want));
        let got = place_popup(
            r(a[0], a[1], a[2], a[3]),
            (s[0], s[1]),
            r(c[0], c[1], c[2], c[3]),
        );
        assert_eq!(got, r(w[0], w[1], w[2], w[3]), "{name}");
    }
}

#[test]
fn rows_stack_with_separators_and_a_trailing_separator_is_dropped() {
    let spec = ["A", "B|", "C", "D|", "E"];
    let fresh = || Session::new((400, 300), &spec, ANCHOR);
    assert_eq!(fresh().popup(), Some(r(20., 44., 160., 138.)));
    for (index, top) in [0., 24., 57., 81., 114.].into_iter().enumerate() {
        for offset in [0., 23.] {
            let chosen = fresh()
                .send(&format!("click@60,{}", 44. + top + offset))
                .chosen;
            assert_eq!(chosen, Some(index), "row {index} at {offset}");
        }
    }
    let trailing = Session::new((400, 300), &["A", "B|"], ANCHOR);
    assert_eq!(trailing.popup().map(|rect| rect.height), Some(48.));
    let cut = Session::new((400, 95), &["A|", "B|", "C|", "D|", "E|", "F|"], ANCHOR);
    let rule = |y| fill(r(28., y, 144., 1.), 0., BORDER_SUBTLE);
    let hairline =
        |c: &&Command| matches!(c, Command::Rect { color, .. } if *color == BORDER_SUBTLE);
    let rules: Vec<_> = cut.rig.commands.iter().filter(hairline).cloned().collect();
    assert_eq!(rules, [rule(28.), rule(61.)]);
}

#[test]
fn only_the_first_64_rows_and_the_rows_that_fit_exist() {
    assert_eq!(MAX_MENU_ITEMS, 64);
    let labels: Vec<String> = (0..100).map(|index| format!("Item {index}")).collect();
    let spec: Vec<&str> = labels.iter().map(String::as_str).collect();
    let windows = [
        ((400, 2000), 1536., 63, 1568.),
        ((400, 100), 100., 4, 98.),
        ((400, 96), 96., 3, 94.),
    ];
    for (size, height, last, y) in windows {
        let mut session = Session::new(size, &spec, ANCHOR);
        assert_eq!(session.popup().map(|rect| rect.height), Some(height));
        session.send("End");
        assert_eq!(session.state.highlighted, Some(last));
        session.send("Down");
        assert_eq!(session.state.highlighted, Some(0));
        assert_eq!(session.send(&format!("click@60,{y}")).chosen, Some(last));
    }
    let mut tall = Session::new((400, 2000), &spec, ANCHOR);
    assert!(tall.send("click@60,1592").dismissed);
}

#[test]
fn width_follows_the_widest_label_and_shortcut_between_160_and_360() {
    let mut text = TextSystem::bundled();
    let mut measure = |label: &str| text.layout(label, TEXT_13, None).width();
    let (medium, keys) = ("A label of medium length that is wide", "Ctrl+Shift+Alt+S");
    let (named, checked) = ("A label with a shortcut", format!("*{medium}"));
    let unchecked = format!("~{medium}");
    let shortcut = format!("{named}@{keys}");
    let long = "A very long label that needs far more room than the popup may ever take";
    let exact = |inner: f32| (20. + inner).round() - 20.;
    let wide = r(20., 20., 300., 24.);
    let table = [
        (vec!["Open", "Save"], ANCHOR, 160.),
        (vec![medium], ANCHOR, exact(24. + measure(medium))),
        (
            vec![shortcut.as_str()],
            ANCHOR,
            exact(48. + measure(named) + measure(keys)),
        ),
        (vec![checked.as_str()], ANCHOR, exact(36. + measure(medium))),
        (
            vec![unchecked.as_str()],
            ANCHOR,
            exact(36. + measure(medium)),
        ),
        (vec![long], ANCHOR, 360.),
        (vec!["Open", medium], ANCHOR, exact(24. + measure(medium))),
        (vec![medium, "*Short"], ANCHOR, exact(36. + measure(medium))),
        (vec!["Open"], wide, 300.),
        (vec!["Open"], r(20., 20., 500., 24.), 360.),
        (vec!["Open"], r(20., 20., f32::INFINITY, 24.), 160.),
    ];
    for (spec, anchor, want) in table {
        let session = Session::new((600, 300), &spec, anchor);
        let width = session.popup().map(|rect| rect.width);
        assert_eq!(width, Some(want), "{spec:?}");
    }
}

fn outcome(session: &Session, last: MenuResponse) -> String {
    let parts = [
        last.chosen.map(|row| format!("chose:{row}")),
        last.dismissed.then(|| "dismissed".to_owned()),
        session.state.highlighted.map(|row| format!("hl:{row}")),
        (!session.state.open).then(|| "closed".to_owned()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

#[test]
fn behaviour_table() {
    let table = [
        "idle: => ",
        "hover: move@save => hl:1",
        "hover disabled: move@save | move@export => hl:1",
        "hover outside: move@close | move@out => hl:3",
        "click: click@open => chose:0 closed",
        "slow click: down@close | up@close => chose:3 closed",
        "click disabled: click@export => ",
        "click separator: click@rule => ",
        "press outside: down@out => dismissed closed",
        "secondary outside: rdown@out => dismissed closed",
        "middle outside: mdown@out => dismissed closed",
        "escape: Escape => dismissed closed",
        "escape repeat: Escape~ => ",
        "down: Down => hl:0",
        "down skips disabled: Down | Down | Down => hl:3",
        "down wraps: Down | Down | Down | Down => hl:0",
        "up: Up => hl:3",
        "up skips disabled: Up | Up => hl:1",
        "up wraps: Up | Up | Up | Up => hl:3",
        "home: End | Home => hl:0",
        "end: Down | End => hl:3",
        "enter: Down | Enter => chose:0 closed",
        "space: End | Space => chose:3 closed",
        "enter with none: Enter | Space => ",
        "enter repeat: Down | Enter~ => hl:0",
        "down repeat: Down | Down~ => hl:1",
        "key release: Down^ => ",
        "other keys: A | Left | Tab => ",
        "one frame: Down Down Enter => chose:1 closed",
        "after the close: Down Escape Enter => dismissed closed",
        "choose then escape: Down Enter Escape => chose:0 closed",
        "click then escape: click@open Escape => chose:0 closed",
        "home repeat: End | Home~ => hl:3",
        "end repeat: Down | End~ => hl:0",
        "keys beat a resting pointer: move@save | Down | Down => hl:0",
        "a pointer move takes the highlight from the keys: Down | move@close => hl:3",
        "a folded click and a press outside: down@open up@open down@out => dismissed closed",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (input, want) = body.split_once("=>").unwrap();
        let mut session = Session::standard();
        let last = session.send(input);
        assert_eq!(outcome(&session, last), want.trim(), "{name}");
        assert_eq!(session.rig.ui.has_focus(MENU), session.state.open, "{name}");
        assert!(
            session.state.open || session.rig.commands.is_empty(),
            "{name}"
        );
    }
}

#[test]
fn a_closed_menu_is_silent_and_stale_or_missing_rows_are_never_highlighted() {
    let mut session = Session::standard();
    assert!(session.rig.ui.has_focus(MENU));
    session.state.highlighted = Some(2);
    session.send("Down");
    assert_eq!(session.state.highlighted, Some(0));
    session.state.highlighted = Some(99);
    session.send("Up");
    assert_eq!(session.state.highlighted, Some(3));
    session.state.open = false;
    assert_eq!(session.send("Down Escape Enter"), MenuResponse::default());
    assert!(session.rig.commands.is_empty() && session.rig.ui.focused().is_none());
    assert_eq!(session.state.highlighted, None);
    let mut other = Session::standard();
    other.rig.ui.focus(BASE);
    other.send("Escape");
    assert!(other.rig.ui.has_focus(BASE));
    let mut foreign = Session::closed(&STANDARD);
    foreign.rig.ui.focus(BASE);
    foreign.send("Down | Escape");
    foreign.dropdown("");
    assert!(foreign.rig.ui.has_focus(BASE));
    let mut dead = Session::new((400, 300), &["-A", "-B"], ANCHOR);
    let idle = dead.send("Down Up Home End Enter Space");
    assert_eq!(idle, MenuResponse::default());
    assert!(dead.state.open && dead.state.highlighted.is_none());
}

#[test]
fn a_press_outside_is_consumed_and_the_widgets_below_see_nothing() {
    let (mut session, below) = (Session::standard(), r(280., 230., 60., 40.));
    let mark = fill(r(0., 0., 1., 1.), 0., Color::rgb(1, 2, 3));
    session.run("", &mut |ui, state, list, _| {
        ui.menu(MENU, list, state);
        ui.scene().push(mark.clone());
    });
    let commands = &session.rig.commands;
    let panel = commands
        .iter()
        .position(|c| paints(&[c.clone()], SURFACE_RAISED));
    let first = commands.iter().position(|c| *c == mark);
    assert!(first.is_some() && first < panel);
    let mut look = |text: &str| {
        session.run(text, &mut |ui, state, list, _| {
            (ui.menu(MENU, list, state), ui.interact(BASE, below))
        })
    };
    assert!(!look("move@out").1.hovered);
    assert_eq!(look("wheel@out").1.wheel, 0.0);
    let (response, seen) = look("down@out");
    assert!(response.dismissed && !seen.pressed);
    let (_, seen) = look("up@out");
    assert!(!seen.released && !seen.clicked);
    look("");
    assert!(look("move@out").1.hovered);
    assert_eq!(look("wheel@out").1.wheel, 1.0);
    assert!(look("down@out").1.pressed);
}

#[test]
fn the_bar_opens_switches_on_hover_and_closes_on_a_second_click() {
    let (cells, mut s) = (cells(), Session::closed(&[]));
    let tint = |b: Rect, color| fill(r(b.x, 4., b.width, 20.), RADIUS_CONTROL, color);
    assert_eq!((s.bar(""), s.bar("move@c0")), (ZERO, ZERO));
    assert!(s.open.is_none() && s.rig.commands.contains(&tint(cells[0], SURFACE_HOVER)));
    assert_eq!(s.bar("click@c1"), cells[1]);
    assert!(s.open == Some(1) && s.rig.commands.contains(&tint(cells[1], SURFACE_ACTIVE)));
    assert_eq!(s.bar("move@c0 move@c2"), cells[2]);
    let inside = format!("move@{},14", cells[2].x + 3.);
    for away in ["move@290,14", "move@10,100", "move@-5,14", inside.as_str()] {
        assert_eq!(s.bar(away), cells[2], "{away}");
    }
    assert_eq!(s.bar("click@c2"), ZERO);
    s.bar("click@c0 | click@c1");
    assert_eq!(s.open, Some(1));
    s.open = Some(9);
    assert_eq!((s.bar(""), s.open), (ZERO, None));
}

#[test]
fn a_title_cut_off_by_a_narrow_bar_is_neither_clicked_nor_switched_to() {
    let (cells, mut s) = (cells(), Session::closed(&[]));
    let narrow = r(0., 0., cells[1].x + 10., 28.);
    let cut = format!("{},14", cells[1].center().x);
    let bar = |s: &mut Session, text: &str| {
        s.run(text, &mut |ui, _, _, open| {
            ui.menu_bar(BAR, narrow, &TITLES, open)
        })
    };
    assert_eq!(
        (bar(&mut s, &format!("| click@{cut} |")), s.open),
        (ZERO, None)
    );
    bar(&mut s, "click@c0 |");
    let hovered = bar(&mut s, &format!("move@{cut}"));
    assert_eq!((hovered, s.open), (cells[0], Some(0)));
}

#[test]
fn a_popup_under_the_bar_follows_the_hover_and_a_press_on_the_open_title_closes_it() {
    let (cells, mut s) = (cells(), Session::closed(&STANDARD));
    s.shell("| click@c0");
    assert_eq!((s.open, s.popup()), (Some(0), Some(r(0., 28., 160., 105.))));
    s.shell("| move@c1");
    let origin = s.popup().map(|rect| (rect.x, rect.y));
    assert_eq!((s.open, origin), (Some(1), Some((cells[1].x.round(), 28.))));
    assert!(s.shell("down@c1").dismissed && s.open.is_none());
    s.shell("up@c1");
    assert!(s.open.is_none() && s.popup().is_none());
    s.shell("| click@c2 |");
    assert!(s.shell("down@out").dismissed && s.open.is_none());
    s.shell("| click@c0 |");
    assert_eq!(s.shell("click@80,40").chosen, Some(0));
    assert_eq!(s.open, None);
}

#[test]
fn a_dropdown_toggles_on_click_and_returns_the_choice_once() {
    let mut d = Session::closed(&["Mono", "Stereo", "Surround"]);
    d.dropdown("");
    assert!(!d.state.open && d.popup().is_none());
    assert_eq!(d.dropdown("click@button"), None);
    assert!(d.state.open && d.state.anchor == DROP_RECT);
    assert_eq!(d.popup(), Some(r(100., 124., 200., 72.)));
    assert_eq!(d.dropdown(""), None);
    assert_eq!(d.dropdown("click@200,160"), Some(1));
    assert!(!d.state.open);
    d.dropdown("| click@button |");
    assert_eq!(d.dropdown("down@button"), None);
    d.dropdown("up@button");
    assert!(!d.state.open);
    d.dropdown("| click@button");
    assert_eq!(d.dropdown("Escape"), None);
    d.dropdown("| click@button | Down Down");
    assert_eq!(d.dropdown("Enter"), Some(1));
    let mut empty = Session::closed(&[]);
    empty.dropdown("| click@button");
    assert_eq!(empty.popup().map(|rect| rect.height), Some(0.));
    empty.dropdown("Down Enter Escape");
    assert!(!empty.state.open);
}

const FIELD: WidgetId = WidgetId::new("field");
const FIELD_RECT: Rect = Rect::new(10.0, 200.0, 160.0, 28.0);

struct Opener {
    rig: Rig,
    state: MenuState,
    items: Vec<MenuItem>,
    field: purloom_ui::TextField,
    opened: bool,
}

impl Opener {
    fn new() -> Self {
        let mut opener = Self {
            rig: Rig::new((400, 300)),
            state: MenuState {
                open: true,
                anchor: ANCHOR,
                highlighted: Some(0),
            },
            items: menu_items(&STANDARD),
            field: purloom_ui::TextField::new("/music/mixdown.wav"),
            opened: false,
        };
        opener.frame(&[]);
        opener
    }

    fn frame(&mut self, events: &[purloom_ui::Event]) -> Option<usize> {
        let Self {
            rig,
            state,
            items,
            field,
            opened,
        } = self;
        rig.frame(events, |ui| {
            let chosen = ui.menu(MENU, items, state).chosen;
            if chosen.is_some() {
                *opened = true;
                ui.focus(FIELD);
                field.edit.select_all();
            }
            if *opened {
                ui.text_field(FIELD, FIELD_RECT, field);
            }
            chosen
        })
    }

    fn text(&self) -> &str {
        self.field.edit.text()
    }
}

fn press(key: purloom_ui::Key) -> purloom_ui::Event {
    purloom_ui::Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: purloom_ui::Modifiers::default(),
    }
}

fn typed(text: &str) -> purloom_ui::Event {
    purloom_ui::Event::Text(text.to_owned())
}

#[test]
fn the_space_that_chooses_a_row_does_not_type_into_the_field_the_row_opens() {
    let mut opener = Opener::new();
    assert_eq!(opener.frame(&[press(purloom_ui::Key::Space)]), Some(0));
    opener.frame(&[typed(" ")]);
    assert_eq!(opener.text(), "/music/mixdown.wav");
}

#[test]
fn the_dropped_space_text_may_arrive_after_empty_frames() {
    let mut opener = Opener::new();
    assert_eq!(opener.frame(&[press(purloom_ui::Key::Space)]), Some(0));
    opener.frame(&[]);
    opener.frame(&[]);
    opener.frame(&[typed(" ")]);
    assert_eq!(opener.text(), "/music/mixdown.wav");
}

#[test]
fn only_the_first_text_after_the_choosing_space_is_dropped_so_a_second_real_space_types() {
    let mut opener = Opener::new();
    assert_eq!(opener.frame(&[press(purloom_ui::Key::Space)]), Some(0));
    opener.frame(&[typed(" "), press(purloom_ui::Key::Space)]);
    assert_eq!(opener.text(), "/music/mixdown.wav");
    opener.frame(&[typed(" ")]);
    assert_eq!(opener.text(), " ");
}

#[test]
fn an_enter_that_chooses_a_row_never_swallows_a_space_typed_afterwards() {
    let mut opener = Opener::new();
    assert_eq!(opener.frame(&[press(purloom_ui::Key::Enter)]), Some(0));
    opener.frame(&[typed(" ")]);
    assert_eq!(opener.text(), " ");
}

#[test]
fn a_space_text_after_some_other_event_is_not_swallowed() {
    let mut opener = Opener::new();
    assert_eq!(opener.frame(&[press(purloom_ui::Key::Space)]), Some(0));
    opener.frame(&[purloom_ui::Event::PointerMoved(Point::new(300.0, 250.0))]);
    opener.frame(&[typed(" ")]);
    assert_eq!(opener.text(), " ");
}
