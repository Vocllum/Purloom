use purloom_gfx::{Point, Rect};
use purloom_ui::views::{CommandBarState, CommandBarView, CommandListMode, CommandListView};
use purloom_ui::{
    Button, Event, Icon, Key, Modifiers, PressOutcome, PrimaryPress, TextSystem, Ui, WidgetId,
};

const TARGET: WidgetId = WidgetId::new("press.target");
const KEEPING: WidgetId = WidgetId::new("press.keeping");
const PLAIN: WidgetId = WidgetId::new("press.plain");
const HOLDER: WidgetId = WidgetId::new("press.focus-holder");
const TARGET_AT: Rect = Rect::new(0.0, 0.0, 40.0, 40.0);
const KEEPING_AT: Rect = Rect::new(60.0, 0.0, 24.0, 24.0);
const PLAIN_AT: Rect = Rect::new(100.0, 0.0, 24.0, 24.0);
const ON_TARGET: Point = Point::new(20.0, 20.0);
const ON_KEEPING: Point = Point::new(72.0, 12.0);
const ON_PLAIN: Point = Point::new(112.0, 12.0);
const BLANK: Point = Point::new(300.0, 300.0);
const ON_QUERY: Point = Point::new(38.0, 132.0);

struct Rig {
    ui: Ui,
    now: f64,
}

impl Rig {
    fn new() -> Self {
        let mut rig = Self {
            ui: Ui::new(TextSystem::bundled()),
            now: 0.0,
        };
        rig.frame(&[], controls);
        rig
    }

    fn frame(&mut self, events: &[Event], draw: impl FnOnce(&mut Ui)) -> Vec<PrimaryPress> {
        self.now += 0.1;
        self.ui.begin_frame(640, 400, self.now, events);
        draw(&mut self.ui);
        self.ui.end_frame();
        self.ui.primary_presses().to_vec()
    }
}

fn controls(ui: &mut Ui) {
    ui.interact(TARGET, TARGET_AT);
    ui.icon_toggle_keeping_focus(KEEPING, KEEPING_AT, Icon::Play, false);
    ui.icon_button(PLAIN, PLAIN_AT, Icon::Play);
}

fn bar(ui: &mut Ui, state: &mut CommandBarState) {
    let list = CommandListView {
        suggestions: &[],
        selected: None,
        ask_unavailable: None,
        mode: CommandListMode::Run,
    };
    ui.command_bar(82.0, CommandBarView::Commands(list), state);
}

fn moved(at: Point) -> Event {
    Event::PointerMoved(at)
}

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn release(at: Point) -> Event {
    Event::PointerReleased { at }
}

fn down(button: Button, at: Point) -> Event {
    Event::ButtonPressed {
        button,
        at,
        modifiers: Modifiers::default(),
    }
}

fn up(button: Button, at: Point) -> Event {
    Event::ButtonReleased { button, at }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn accepted(index: usize, at: Point, target: Option<WidgetId>, keeps_focus: bool) -> PrimaryPress {
    PrimaryPress {
        index,
        at,
        outcome: PressOutcome::Accepted {
            target,
            keeps_focus,
        },
    }
}

fn rejected(index: usize, at: Point) -> PrimaryPress {
    PrimaryPress {
        index,
        at,
        outcome: PressOutcome::Rejected,
    }
}

#[test]
fn a_press_on_a_control_is_accepted_with_its_id_position_and_event_index() {
    let mut rig = Rig::new();
    let alone = rig.frame(&[press(ON_TARGET)], controls);
    assert_eq!(alone, [accepted(0, ON_TARGET, Some(TARGET), false)]);
    rig.frame(&[release(ON_TARGET)], controls);

    let after_a_move = rig.frame(&[moved(BLANK), press(ON_TARGET)], controls);
    assert_eq!(after_a_move, [accepted(1, ON_TARGET, Some(TARGET), false)]);
}

#[test]
fn a_press_on_a_focus_keeping_control_says_so_and_an_ordinary_control_does_not() {
    let mut rig = Rig::new();
    let keeping = rig.frame(&[press(ON_KEEPING)], controls);
    assert_eq!(keeping, [accepted(0, ON_KEEPING, Some(KEEPING), true)]);
    rig.frame(&[release(ON_KEEPING)], controls);

    let plain = rig.frame(&[press(ON_PLAIN)], controls);
    assert_eq!(plain, [accepted(0, ON_PLAIN, Some(PLAIN), false)]);
}

#[test]
fn a_press_on_blank_space_is_accepted_without_a_target() {
    let mut rig = Rig::new();
    let blank = rig.frame(&[press(BLANK)], controls);
    assert_eq!(blank, [accepted(0, BLANK, None, false)]);
    assert_eq!(rig.ui.captured_button(), None);
}

#[test]
fn a_primary_press_is_rejected_while_another_button_holds_the_capture_until_it_is_released() {
    for held in [Button::Middle, Button::Secondary] {
        let mut rig = Rig::new();
        let holding = rig.frame(&[down(held, ON_TARGET)], controls);
        assert!(holding.is_empty());
        assert_eq!(rig.ui.captured_button(), Some(held));

        let refused = rig.frame(&[press(ON_TARGET)], controls);
        assert_eq!(refused, [rejected(0, ON_TARGET)], "{held:?}");
        assert_eq!(rig.ui.captured_button(), Some(held), "{held:?}");

        rig.frame(&[up(held, ON_TARGET)], controls);
        assert_eq!(rig.ui.captured_button(), None);
        let again = rig.frame(&[press(ON_TARGET)], controls);
        assert_eq!(
            again,
            [accepted(0, ON_TARGET, Some(TARGET), false)],
            "{held:?}"
        );
    }
}

#[test]
fn a_primary_press_in_the_frame_of_the_other_button_is_rejected_after_it() {
    let mut rig = Rig::new();
    let seen = rig.frame(
        &[down(Button::Middle, ON_TARGET), press(ON_PLAIN)],
        controls,
    );
    assert_eq!(seen, [rejected(1, ON_PLAIN)]);
    assert_eq!(rig.ui.captured_button(), Some(Button::Middle));
}

#[test]
fn both_primary_press_events_are_recorded_and_the_other_buttons_are_not() {
    let mut rig = Rig::new();
    let pointer = rig.frame(&[press(ON_TARGET)], controls);
    assert_eq!(pointer, [accepted(0, ON_TARGET, Some(TARGET), false)]);
    rig.frame(&[release(ON_TARGET)], controls);

    let button = rig.frame(&[down(Button::Primary, ON_TARGET)], controls);
    assert_eq!(button, [accepted(0, ON_TARGET, Some(TARGET), false)]);
    rig.frame(&[up(Button::Primary, ON_TARGET)], controls);

    for other in [Button::Secondary, Button::Middle] {
        let seen = rig.frame(&[down(other, ON_TARGET)], controls);
        assert!(seen.is_empty(), "{other:?}");
        rig.frame(&[up(other, ON_TARGET)], controls);
    }
}

#[test]
fn a_second_press_on_the_same_control_without_a_release_is_rejected() {
    let mut rig = Rig::new();
    let twice = rig.frame(&[press(ON_TARGET), press(ON_TARGET)], controls);
    assert_eq!(
        twice,
        [
            accepted(0, ON_TARGET, Some(TARGET), false),
            rejected(1, ON_TARGET)
        ]
    );
    rig.frame(&[], controls);

    let clicked_twice = rig.frame(
        &[press(ON_TARGET), release(ON_TARGET), press(ON_TARGET)],
        controls,
    );
    assert_eq!(
        clicked_twice,
        [
            accepted(0, ON_TARGET, Some(TARGET), false),
            accepted(2, ON_TARGET, Some(TARGET), false)
        ]
    );
}

#[test]
fn the_index_of_a_press_is_its_position_in_the_events_of_the_frame() {
    let mut rig = Rig::new();
    let batch = [press(ON_TARGET), key(Key::Delete), press(BLANK)];
    let seen = rig.frame(&batch, controls);
    assert_eq!(
        seen,
        [
            accepted(0, ON_TARGET, Some(TARGET), false),
            accepted(2, BLANK, None, false)
        ]
    );
    for recorded in &seen {
        assert_eq!(rig.ui.events()[recorded.index], press(recorded.at));
    }
}

#[test]
fn the_index_of_a_press_is_the_first_event_whose_keyboard_belongs_to_the_new_focus() {
    let mut rig = Rig::new();
    rig.ui.focus(HOLDER);
    let batch = [
        key(Key::Delete),
        moved(BLANK),
        press(BLANK),
        key(Key::Delete),
    ];
    let seen = rig.frame(&batch, controls);
    assert_eq!(seen, [accepted(2, BLANK, None, false)]);
    let free: Vec<bool> = (0..batch.len())
        .map(|index| rig.ui.keyboard_free_at(index))
        .collect();
    assert_eq!(free, [false, false, true, true]);
    assert_eq!(
        free.iter().position(|&is_free| is_free),
        Some(seen[0].index)
    );
}

#[test]
fn a_press_in_a_command_bar_reservation_frame_is_not_recorded() {
    let mut rig = Rig::new();
    let mut state = CommandBarState::default();
    let mut reserved = |rig: &mut Rig, events: &[Event]| {
        rig.ui.prepare_command_bar_frame();
        rig.frame(events, |ui| {
            controls(ui);
            bar(ui, &mut state);
        })
    };
    assert!(reserved(&mut rig, &[press(ON_TARGET)]).is_empty());
    assert!(reserved(&mut rig, &[press(ON_QUERY)]).is_empty());
    assert!(rig.ui.primary_presses().is_empty());

    let ordinary = rig.frame(&[press(ON_TARGET)], controls);
    assert_eq!(ordinary, [accepted(0, ON_TARGET, Some(TARGET), false)]);
}

#[test]
fn the_list_starts_empty_and_every_frame_replaces_it() {
    let mut rig = Rig::new();
    assert!(rig.ui.primary_presses().is_empty());
    assert_eq!(rig.ui.captured_button(), None);

    assert_eq!(rig.frame(&[press(ON_TARGET)], controls).len(), 1);
    assert_eq!(rig.ui.primary_presses().len(), 1);
    assert!(rig.frame(&[moved(BLANK)], controls).is_empty());
    assert!(rig.frame(&[release(ON_TARGET)], controls).is_empty());
    assert_eq!(rig.frame(&[press(BLANK)], controls).len(), 1);
    assert!(rig.frame(&[], controls).is_empty());
    assert!(rig.ui.primary_presses().is_empty());
}

#[test]
fn the_captured_button_is_the_button_of_the_active_capture() {
    let mut rig = Rig::new();
    assert_eq!(rig.ui.captured_button(), None);
    rig.frame(&[press(ON_TARGET)], controls);
    assert_eq!(rig.ui.captured_button(), Some(Button::Primary));
    rig.frame(&[release(ON_TARGET)], controls);
    assert_eq!(rig.ui.captured_button(), None);

    rig.frame(&[down(Button::Secondary, ON_TARGET)], controls);
    assert_eq!(rig.ui.captured_button(), Some(Button::Secondary));
    rig.ui.cancel_capture();
    rig.frame(&[], controls);
    assert_eq!(rig.ui.captured_button(), None);
}
