mod chrome_rig;

use chrome_rig::{at, press, Rig};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{
    BORDER_STRONG, MENU_ROW_HEIGHT, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, TEXT_11,
};
use purloom_ui::views::{
    graph_geometry, GraphAction, GraphState, GraphView, Inspector, SampleSlot,
};
use purloom_ui::{Event, Key, MenuItem, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 1100.0, 420.0);

fn row(identity: u64) -> SampleSlot {
    SampleSlot {
        label: "sample".to_owned(),
        file: Some("kick.wav".to_owned()),
        missing: false,
        identity,
    }
}

fn item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }
}

fn popup_over(scene: &Scene, point: Point) -> bool {
    scene.commands().iter().any(|command| {
        matches!(
            command,
            Command::Outline { rect, radius, color, .. }
                if *color == BORDER_STRONG && *radius == RADIUS_PANEL && rect.contains(point)
        )
    })
}

struct Sheet {
    rig: Rig,
    state: GraphState,
    inspector: Inspector,
    assets: Vec<MenuItem>,
}

impl Sheet {
    fn new(identities: &[u64]) -> Self {
        let mut sheet = Self {
            rig: Rig::sized((1100, 420)),
            state: GraphState::default(),
            inspector: Inspector {
                title: "Kick".to_owned(),
                samples: identities.iter().map(|identity| row(*identity)).collect(),
                controls: Vec::new(),
                wire: None,
                can_remove: true,
            },
            assets: vec![item("kick.wav"), item("snare.wav")],
        };
        sheet.draw(&[]);
        sheet
    }

    fn frame(&mut self, events: &[Event]) -> (Vec<GraphAction>, Scene) {
        let Self {
            rig,
            state,
            inspector,
            assets,
        } = self;
        let view = GraphView {
            nodes: &[],
            wires: &[],
            inspector,
            catalogue: &[],
            assets,
            epoch: 1,
        };
        rig.frame(events, |ui| ui.graph_editor(AREA, &view, state))
    }

    fn draw(&mut self, events: &[Event]) -> Vec<GraphAction> {
        self.frame(events).0
    }

    fn button(&self, index: usize, slot: f32) -> Point {
        let inspector = graph_geometry(AREA, &[], self.state.pan).inspector;
        let inner_x = inspector.x + SPACE_3;
        let inner_width = inspector.width - 2.0 * SPACE_3;
        let top = inspector.y + 28.0 + SPACE_2 + 54.0 * index as f32;
        let line = TEXT_11.line_height + SPACE_1;
        let third = ((inner_width - 2.0 * SPACE_1) / 3.0).floor();
        at(
            inner_x + slot * (third + SPACE_1) + third / 2.0,
            top + line + (54.0 - line) / 2.0,
        )
    }

    fn first_row(&self, index: usize) -> Point {
        let project = self.button(index, 0.0);
        let line = TEXT_11.line_height + SPACE_1;
        at(
            project.x,
            project.y + (54.0 - line) / 2.0 - 2.0 + MENU_ROW_HEIGHT / 2.0,
        )
    }

    fn click(&mut self, point: Point) -> Vec<GraphAction> {
        self.draw(&[Event::PointerMoved(point)]);
        let modifiers = Modifiers::default();
        self.draw(&[
            Event::PointerPressed {
                at: point,
                modifiers,
            },
            Event::PointerReleased { at: point },
        ])
    }

    fn open(&mut self, index: usize) {
        let project = self.button(index, 0.0);
        self.draw(&[Event::PointerMoved(project)]);
        let modifiers = Modifiers::default();
        let actions = self.draw(&[
            Event::PointerPressed {
                at: project,
                modifiers,
            },
            Event::PointerReleased { at: project },
        ]);
        assert!(actions.is_empty(), "{actions:?}");
        self.draw(&[]);
    }

    fn choose_first(&mut self) -> Vec<GraphAction> {
        self.draw(&[press(Key::Down)]);
        self.draw(&[press(Key::Enter)])
    }
}

#[test]
fn choosing_from_the_open_project_menu_names_the_row_it_was_opened_on() {
    let mut sheet = Sheet::new(&[10, 20]);
    sheet.open(1);
    assert!(sheet.rig.ui.wants_keyboard());
    assert_eq!(
        sheet.choose_first(),
        vec![GraphAction::UseAsset { slot: 1, asset: 0 }]
    );
}

#[test]
fn a_change_that_leaves_the_identity_alone_keeps_the_menu_open() {
    let mut sheet = Sheet::new(&[10, 20]);
    sheet.open(0);
    sheet.inspector.title = "Snare".to_owned();
    sheet.inspector.samples[0].file = None;
    sheet.draw(&[]);
    assert_eq!(
        sheet.choose_first(),
        vec![GraphAction::UseAsset { slot: 0, asset: 0 }]
    );
}

#[test]
fn the_menu_closes_for_good_when_the_identity_of_its_row_changes() {
    let mut sheet = Sheet::new(&[10, 20]);
    sheet.open(1);
    sheet.draw(&[press(Key::Down)]);
    sheet.inspector.samples[1].identity = 21;
    sheet.draw(&[]);
    assert!(
        !sheet.rig.ui.wants_keyboard(),
        "the menu gave the focus back"
    );
    assert!(sheet.choose_first().is_empty());

    sheet.inspector.samples[1].identity = 20;
    sheet.draw(&[]);
    assert!(sheet.choose_first().is_empty());
}

#[test]
fn the_menu_closes_when_its_row_is_gone_or_the_view_is_released() {
    let mut sheet = Sheet::new(&[10, 20]);
    sheet.open(1);
    sheet.inspector.samples.truncate(1);
    sheet.draw(&[]);
    sheet.inspector.samples.push(row(20));
    sheet.draw(&[]);
    assert!(!sheet.rig.ui.wants_keyboard());
    assert!(sheet.choose_first().is_empty());

    sheet.open(0);
    sheet.state.release();
    sheet.draw(&[]);
    assert!(!sheet.rig.ui.wants_keyboard());
    assert!(sheet.choose_first().is_empty());
}

#[test]
fn a_press_on_a_row_button_is_dropped_when_the_row_has_another_identity_at_the_release() {
    let mut sheet = Sheet::new(&[10]);
    let clear = sheet.button(0, 2.0);
    sheet.draw(&[Event::PointerMoved(clear)]);
    sheet.draw(&[Event::PointerPressed {
        at: clear,
        modifiers: Modifiers::default(),
    }]);
    let released = sheet.draw(&[Event::PointerReleased { at: clear }]);
    assert_eq!(released, vec![GraphAction::ClearSample(0)]);

    sheet.draw(&[Event::PointerMoved(clear)]);
    sheet.draw(&[Event::PointerPressed {
        at: clear,
        modifiers: Modifiers::default(),
    }]);
    sheet.inspector.samples[0].identity = 11;
    sheet.draw(&[]);
    let released = sheet.draw(&[Event::PointerReleased { at: clear }]);
    assert!(released.is_empty(), "{released:?}");
}

#[test]
fn closing_the_menus_takes_the_open_project_menu_off_the_screen_and_gives_the_focus_back() {
    let mut sheet = Sheet::new(&[10, 20]);
    let first = sheet.first_row(1);
    sheet.open(1);
    assert!(popup_over(&sheet.frame(&[]).1, first));
    assert_eq!(
        sheet.click(first),
        vec![GraphAction::UseAsset { slot: 1, asset: 0 }]
    );
    assert!(!popup_over(&sheet.frame(&[]).1, first));

    sheet.open(1);
    assert!(sheet.rig.ui.wants_keyboard());
    assert!(popup_over(&sheet.frame(&[]).1, first));
    sheet.state.close_menus(&mut sheet.rig.ui);
    assert!(!sheet.rig.ui.wants_keyboard());
    assert_eq!(sheet.rig.ui.focused(), None);
    assert!(!popup_over(&sheet.frame(&[]).1, first));
    let clicked = sheet.click(first);
    assert!(
        clicked
            .iter()
            .all(|action| !matches!(action, GraphAction::UseAsset { .. })),
        "{clicked:?}"
    );
    assert!(sheet.choose_first().is_empty());
}
