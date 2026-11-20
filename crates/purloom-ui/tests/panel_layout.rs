mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::TEXT_11;
use purloom_ui::views::{
    auto_columns, layout_geometry, LayoutAction, LayoutState, LayoutView, SlotView, SpareView,
    ToolbarButton,
};
use purloom_ui::{Event, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 300.0);

fn slot(label: &str, available: bool, cell: Option<(u16, u16)>) -> SlotView {
    SlotView {
        label: label.to_owned(),
        target: format!("Node / {label}"),
        available,
        cell,
    }
}

fn spare(label: &str) -> SpareView {
    SpareView {
        label: label.to_owned(),
        target: String::new(),
    }
}

struct Editor {
    rig: Rig,
    state: LayoutState,
}

impl Editor {
    fn new() -> Self {
        Self {
            rig: Rig::sized((900, 300)),
            state: LayoutState::default(),
        }
    }

    fn draw(&mut self, view: &LayoutView, events: &[Event]) -> Vec<LayoutAction> {
        let Self { rig, state } = self;
        rig.frame(events, |ui| ui.panel_layout(AREA, view, state)).0
    }

    fn press(&mut self, view: &LayoutView, point: Point) -> Vec<LayoutAction> {
        self.draw(view, &[Event::PointerMoved(point)]);
        self.draw(
            view,
            &[Event::PointerPressed {
                at: point,
                modifiers: Modifiers::default(),
            }],
        )
    }

    fn click(&mut self, view: &LayoutView, point: Point) -> Vec<LayoutAction> {
        let mut all = self.press(view, point);
        all.extend(self.draw(view, &[Event::PointerReleased { at: point }]));
        all.extend(self.draw(view, &[]));
        all
    }

    fn drag(&mut self, view: &LayoutView, from: Point, to: Point) -> Vec<LayoutAction> {
        let mut all = self.press(view, from);
        let middle = at((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
        all.extend(self.draw(view, &[Event::PointerMoved(middle)]));
        all.extend(self.draw(view, &[Event::PointerMoved(to)]));
        all.extend(self.draw(view, &[Event::PointerReleased { at: to }]));
        all.extend(self.draw(view, &[]));
        all
    }
}

fn centre(rect: Rect) -> Point {
    at(rect.center().x, rect.center().y)
}

fn declared() -> [SlotView; 3] {
    [
        slot("Cutoff", true, Some((0, 0))),
        slot("Attack", true, Some((1, 0))),
        slot("Release", true, Some((2, 0))),
    ]
}

fn view<'a>(slots: &'a [SlotView], spares: &'a [SpareView]) -> LayoutView<'a> {
    LayoutView {
        slots,
        spare: spares,
        has_panel: true,
        columns: 6,
        editable: true,
    }
}

#[test]
fn tiles_sit_in_their_cells_and_the_toolbar_steps_the_selected_one_without_leaving_the_grid() {
    let mut editor = Editor::new();
    let slots = declared();
    let view = view(&slots, &[]);
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    assert_eq!(geometry.columns, 6);

    assert!(editor.click(&view, centre(geometry.cell(1, 0))).is_empty());
    assert_eq!(editor.state.selected, Some(1));
    let right = centre(geometry.toolbar_button(ToolbarButton::Right));
    let down = centre(geometry.toolbar_button(ToolbarButton::Down));
    assert_eq!(
        editor.click(&view, right),
        vec![LayoutAction::Step {
            slot: 1,
            dx: 1,
            dy: 0,
            columns: 6
        }]
    );
    assert_eq!(
        editor.click(&view, down),
        vec![LayoutAction::Step {
            slot: 1,
            dx: 0,
            dy: 1,
            columns: 6
        }]
    );

    assert!(editor.click(&view, centre(geometry.cell(0, 0))).is_empty());
    assert_eq!(editor.state.selected, Some(0));
    for blocked in [ToolbarButton::Left, ToolbarButton::Up] {
        let point = centre(geometry.toolbar_button(blocked));
        assert!(editor.click(&view, point).is_empty(), "{blocked:?}");
    }
    let remove = centre(geometry.toolbar_button(ToolbarButton::Remove));
    assert_eq!(editor.click(&view, remove), vec![LayoutAction::Remove(0)]);
    assert_eq!(editor.state.selected, None);

    let last = [slot("A", true, Some((0, 0))), slot("B", true, Some((5, 0)))];
    let edge = self::view(&last, &[]);
    editor.draw(&edge, &[]);
    editor.click(&edge, centre(geometry.cell(5, 0)));
    let right = centre(geometry.toolbar_button(ToolbarButton::Right));
    assert!(editor.click(&edge, right).is_empty());
}

#[test]
fn dragging_a_tile_snaps_it_to_the_cell_under_the_pointer() {
    let mut editor = Editor::new();
    let slots = declared();
    let view = view(&slots, &[]);
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    let from = centre(geometry.cell(0, 0));
    let to = at(
        geometry.cell(3, 1).x + 9.0,
        geometry.cell(3, 1).y + geometry.tile.1 - 7.0,
    );
    assert_eq!(
        editor.drag(&view, from, to),
        vec![LayoutAction::Place {
            slot: 0,
            x: 3,
            y: 1,
            columns: 6
        }]
    );
    assert!(!editor.state.dragging());

    let nudge = at(from.x + 6.0, from.y + 5.0);
    assert!(editor.drag(&view, from, nudge).is_empty());
    let outside = at(AREA.right() + 40.0, from.y);
    assert!(editor.drag(&view, from, outside).is_empty());
    let empty = centre(geometry.cell(4, 0));
    assert!(editor
        .drag(&view, empty, centre(geometry.cell(5, 1)))
        .is_empty());
}

#[test]
fn an_empty_cell_places_the_selected_tile_and_does_nothing_without_one() {
    let mut editor = Editor::new();
    let slots = declared();
    let view = view(&slots, &[]);
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    let target = centre(geometry.cell(4, 1));
    assert!(editor.click(&view, target).is_empty());
    editor.click(&view, centre(geometry.cell(2, 0)));
    assert_eq!(
        editor.click(&view, target),
        vec![LayoutAction::Place {
            slot: 2,
            x: 4,
            y: 1,
            columns: 6
        }]
    );
}

#[test]
fn an_automatic_layout_flows_by_width_and_reports_the_columns_it_showed() {
    let mut editor = Editor::new();
    let slots: Vec<SlotView> = ["A", "B", "C"]
        .iter()
        .map(|label| slot(label, true, None))
        .collect();
    let view = LayoutView {
        slots: &slots,
        spare: &[],
        has_panel: true,
        columns: 0,
        editable: true,
    };
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    assert_eq!(geometry.columns, auto_columns(AREA.width));
    assert_eq!(geometry.columns, 10);
    editor.click(&view, centre(geometry.cell(0, 0)));
    let to = centre(geometry.cell(7, 1));
    assert_eq!(
        editor.drag(&view, centre(geometry.cell(1, 0)), to),
        vec![LayoutAction::Place {
            slot: 1,
            x: 7,
            y: 1,
            columns: 10
        }]
    );
}

#[test]
fn a_read_only_layout_cannot_be_moved_but_controls_can_still_be_removed() {
    let mut editor = Editor::new();
    let slots = [slot("A", true, None), slot("B", true, None)];
    let view = LayoutView {
        slots: &slots,
        spare: &[],
        has_panel: true,
        columns: 0,
        editable: false,
    };
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    let from = centre(geometry.cell(0, 0));
    assert!(editor
        .drag(&view, from, centre(geometry.cell(3, 1)))
        .is_empty());
    editor.click(&view, centre(geometry.cell(1, 0)));
    assert_eq!(editor.state.selected, Some(1));
    for button in [
        ToolbarButton::Left,
        ToolbarButton::Right,
        ToolbarButton::Up,
        ToolbarButton::Down,
    ] {
        let point = centre(geometry.toolbar_button(button));
        assert!(editor.click(&view, point).is_empty(), "{button:?}");
    }
    let remove = centre(geometry.toolbar_button(ToolbarButton::Remove));
    assert_eq!(editor.click(&view, remove), vec![LayoutAction::Remove(1)]);
}

#[test]
fn spare_parameters_add_back_and_a_missing_panel_offers_creation() {
    let mut editor = Editor::new();
    let slots = [slot("Cutoff", true, Some((0, 0)))];
    let spares = [spare("Attack"), spare("Release")];
    let view = view(&slots, &spares);
    editor.draw(&view, &[]);
    let geometry = layout_geometry(AREA, &view);
    let y = geometry.spares.y + TEXT_11.line_height + 4.0 + 13.0;
    let add = editor.click(&view, at(geometry.spares.x + 40.0, y));
    assert_eq!(add, vec![LayoutAction::Add(0)]);

    let none = LayoutView {
        slots: &[],
        spare: &spares,
        has_panel: false,
        columns: 0,
        editable: false,
    };
    editor.draw(&none, &[]);
    let create = editor.click(&none, at(AREA.x + 80.0, AREA.y + 20.0 + 8.0 + 14.0));
    assert_eq!(create, vec![LayoutAction::Create]);
}

#[test]
fn a_missing_target_is_marked_and_hostile_sizes_do_not_panic() {
    let mut editor = Editor::new();
    let slots: Vec<SlotView> = (0..300)
        .map(|i| {
            let cell = (i % 4 != 0).then_some(((i % 40) as u16, (i / 7) as u16));
            slot(&"w".repeat(i % 90), i % 3 != 0, cell)
        })
        .collect();
    let spares: Vec<SpareView> = (0..200).map(|i| spare(&"s".repeat(i % 70))).collect();
    let view = LayoutView {
        slots: &slots,
        spare: &spares,
        has_panel: true,
        columns: 40,
        editable: true,
    };
    editor.draw(&view, &[]);
    for (width, height) in [(1_u32, 1_u32), (50, 30), (300, 90)] {
        let mut small = Rig::sized((width, height));
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let mut state = LayoutState::default();
        small.frame(&[], |ui| ui.panel_layout(area, &view, &mut state));
    }
}
