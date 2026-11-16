use purloom_gfx::Point;
use purloom_ui::{MenuItem, MenuState, WidgetId};

mod common;
mod shell_rig;
use shell_rig::{menu_items, p, r, script, Rig};

const WINDOW: (u32, u32) = (400, 300);
const DIALOG: WidgetId = WidgetId::new("dialog");
const OUTER: WidgetId = WidgetId::new("outer");
const DROP: WidgetId = WidgetId::new("drop");

fn at(name: &str) -> Point {
    match name {
        "button" => p(166., 102.),
        "inside" => p(300., 240.),
        _ => p(5., 5.),
    }
}

struct Seen {
    chosen: Option<usize>,
    dismissed: bool,
    focused: bool,
}

struct Dialog {
    rig: Rig,
    state: MenuState,
    items: Vec<MenuItem>,
}

impl Dialog {
    fn closed() -> Self {
        let mut dialog = Self {
            rig: Rig::new(WINDOW),
            state: MenuState::default(),
            items: menu_items(&["Mono", "Stereo", "Surround"]),
        };
        dialog.send("|");
        dialog
    }

    fn opened() -> Self {
        let mut dialog = Self::closed();
        dialog.send("click@button |");
        dialog
    }

    fn send(&mut self, text: &str) -> Seen {
        let mut seen = None;
        for events in script(text, &at) {
            let (state, items) = (&mut self.state, &self.items);
            seen = Some(self.rig.frame(&events, |ui| {
                let content = ui.begin_modal(DIALOG, "Export", (300., 200.));
                let button = r(content.x, content.y, 200., 24.);
                let chosen = ui.dropdown(DROP, button, "Stereo", items, state);
                let focused = ui.has_focus(DIALOG);
                Seen {
                    chosen,
                    dismissed: ui.end_modal(),
                    focused,
                }
            }));
        }
        seen.unwrap()
    }
}

#[test]
fn a_dropdown_in_a_dialog_takes_the_escape_it_closes_on() {
    let table = [
        "escape closes the dropdown only: Escape => ",
        "the next escape dismisses the dialog: Escape | Escape => dismissed",
        "two escapes of one frame: Escape Escape => dismissed",
        "an escape repeat is nobody's: Escape~ => open",
        "enter picks the highlighted row: Down Enter => chose:0",
        "enter with no highlight keeps the popup: Enter => open",
        "a press in the dialog closes the dropdown: down@inside => ",
        "a press outside the dialog closes the dropdown: down@out => ",
        "an escape beside a press outside is the dialog's: down@out Escape => dismissed",
    ];
    for row in table {
        let (name, body) = row.split_once(": ").unwrap();
        let (input, want) = body.split_once("=>").unwrap();
        let mut dialog = Dialog::opened();
        let seen = dialog.send(input);
        let parts = [
            seen.chosen.map(|row| format!("chose:{row}")),
            seen.dismissed.then(|| "dismissed".to_owned()),
            dialog.state.open.then(|| "open".to_owned()),
        ];
        let got = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
        assert_eq!(got, want.trim(), "{name}");
    }
    let mut closed = Dialog::closed();
    assert!(closed.send("Escape").dismissed);
}

#[test]
fn the_dialog_has_no_focus_while_a_dropdown_holds_it_nor_in_the_frame_that_closes_it() {
    let mut dialog = Dialog::opened();
    assert!(!dialog.send("").focused);
    let closing = dialog.send("Down Enter");
    assert!(closing.chosen == Some(0) && !closing.focused);
    assert!(dialog.send("").focused);
    dialog.send("click@button |");
    assert!(!dialog.send("Escape").focused);
    assert!(dialog.send("").focused);
}

#[test]
fn an_escape_a_dropdown_takes_is_withdrawn_from_every_dialog_around_it() {
    let (mut rig, mut state) = (Rig::new(WINDOW), MenuState::default());
    let items = menu_items(&["Mono", "Stereo"]);
    let mut run = |text: &str| {
        rig.frame(&script(text, &at)[0], |ui| {
            ui.begin_modal(OUTER, "Outer", (340., 240.));
            let content = ui.begin_modal(DIALOG, "Inner", (300., 200.));
            let button = r(content.x, content.y, 200., 24.);
            ui.dropdown(DROP, button, "Stereo", &items, &mut state);
            (ui.end_modal(), ui.end_modal())
        })
    };
    run("");
    run("click@button");
    run("");
    assert_eq!(run("Escape"), (false, false));
    assert_eq!(run("Escape"), (true, true));
}

#[test]
fn one_escape_closes_every_open_menu_of_a_dialog_and_does_not_dismiss_it() {
    let open = || MenuState {
        open: true,
        ..MenuState::default()
    };
    let (mut rig, mut states, items) = (Rig::new(WINDOW), [open(), open()], menu_items(&["Mono"]));
    let dismissed = rig.frame(&script("Escape", &at)[0], |ui| {
        ui.begin_modal(DIALOG, "Export", (300., 200.));
        ui.menu(DROP, &items, &mut states[0]);
        ui.menu(OUTER, &items, &mut states[1]);
        ui.end_modal()
    });
    assert_eq!(
        (states[0].open, states[1].open, dismissed),
        (false, false, false)
    );
}
