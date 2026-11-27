mod arrangement_rig;
mod chrome_rig;

use std::sync::Arc;

use arrangement_rig::view;
use chrome_rig::{at, Rig};
use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_RECORD, ACCENT_SELECTION, RADIUS_CONTROL, SHELL_INSET, TEXT_11, TEXT_SECONDARY,
};
use purloom_ui::views::{
    browser_preview_rect, browser_volume_rect, shell_layout_for, ArrangementState, ArrangementView,
    BrowserAction, BrowserRow, BrowserView, PageView, PagesView, PreviewButton, PreviewMark,
    PreviewVolume, RecordView, RowKind, ShellAction, ShellParts, ShellState, ShellView, StatusView,
    StripView, TransportView,
};
use purloom_ui::{Event, Modifiers, TextStyle, TextSystem};

const SIZE: (u32, u32) = (640, 400);
const TARGET: &str = "Insert into Track 2";
const HINT: &str = "Double-click to reset to 0 dB.";
const LOW: &str = "Preview volume is low.";
const LIST_TOP_OFFSET: f32 = 18.0 + 8.0 + 28.0 + 8.0;
const TRACK: f32 = 138.0;
const OFF_TRACK: f32 = TRACK * 0.01;
const FINITE_TRACK: f32 = TRACK - OFF_TRACK;
const FLOOR_REGRESSION_DB: f32 = -48.0 + 63374.0 / 262144.0;

type Ink = (Arc<Mask>, Color);

fn parts() -> ShellParts {
    ShellParts {
        transport: true,
        pages: true,
        inspector: false,
        browser: true,
        dock: None,
        full: false,
    }
}

fn area() -> Rect {
    Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32)
}

fn panel() -> Rect {
    shell_layout_for(area(), parts()).browser
}

fn body() -> Rect {
    let panel = panel();
    Rect::new(
        panel.x + 12.0,
        panel.y + 8.0,
        panel.width - 24.0,
        panel.height - 16.0,
    )
}

fn list_top() -> f32 {
    body().y + LIST_TOP_OFFSET
}

fn volume_row() -> Rect {
    browser_volume_rect(panel())
}

fn cells() -> [Rect; 3] {
    let row = volume_row();
    [
        Rect::new(row.x, row.y, 28.0, 28.0),
        Rect::new(row.x + 36.0, row.y, 148.0, 28.0),
        Rect::new(row.x + 192.0, row.y, 56.0, 28.0),
    ]
}

fn note_region() -> Rect {
    let body = body();
    Rect::new(
        body.x - 2.0,
        body.bottom() - 51.0 - 3.0,
        body.width + 4.0,
        21.0,
    )
}

fn value_region() -> Rect {
    let value = cells()[2];
    Rect::new(value.x - 2.0, value.y, value.width + 4.0, value.height)
}

fn level(db: f32) -> Option<PreviewVolume> {
    Some(PreviewVolume { db, muted: false })
}

fn wheel_event(at: Point, dy: f32, shift: bool) -> Event {
    Event::Wheel {
        at,
        dx: 0.0,
        dy,
        modifiers: Modifiers {
            shift,
            ..Modifiers::default()
        },
    }
}

fn transport() -> TransportView<'static> {
    TransportView {
        playing: false,
        can_play: true,
        looping: false,
        follow: true,
        snap: true,
        position: "1.1.1",
        tempo: "120",
        signature: "4/4",
        signature_editable: true,
        project_generation: 7,
        grid: "1/16",
        grid_auto: true,
        can_undo: true,
        can_redo: true,
        level_db: Some([-12.0, -9.0]),
        record: RecordView::default(),
    }
}

fn rows(count: usize) -> Vec<BrowserRow> {
    (0..count)
        .map(|index| BrowserRow {
            name: format!("take {index}.wav"),
            detail: "Audio".to_owned(),
            kind: RowKind::Audio,
            warning: None,
            selected: false,
            preview: Some(PreviewButton {
                mark: PreviewMark::Idle,
                bind: index as u64,
            }),
        })
        .collect()
}

struct Window {
    rig: Rig,
    state: ShellState,
    arranged: ArrangementState,
    arrangement: ArrangementView,
    rows: Vec<BrowserRow>,
    volume: Option<PreviewVolume>,
    message: Option<&'static str>,
}

impl Window {
    fn new(volume: Option<PreviewVolume>, count: usize) -> Self {
        let mut window = Self {
            rig: Rig::sized(SIZE),
            state: ShellState::default(),
            arranged: ArrangementState::default(),
            arrangement: view(2, Vec::new()),
            rows: rows(count),
            volume,
            message: None,
        };
        window.draw(&[]);
        window
    }

    fn draw(&mut self, events: &[Event]) -> (Vec<BrowserAction>, Scene) {
        let Self {
            rig,
            state,
            arranged,
            arrangement,
            rows,
            volume,
            message,
        } = self;
        let pages = ["Arrange", "Mixer", "Launcher"];
        let shown = ShellView {
            strip: StripView {
                menus: &[],
                project: "Song",
                dirty: false,
                pins: &[],
            },
            page: PageView::Arrangement(arrangement),
            pages: Some(PagesView {
                pages: &pages,
                current: 0,
                details: &[],
                browser: true,
            }),
            inspector: None,
            browser: Some(BrowserView {
                rows: rows.as_slice(),
                target: TARGET,
                can_insert: true,
                can_sample: true,
                earlier: true,
                later: true,
                message: *message,
                volume: *volume,
            }),
            transport: Some(transport()),
            dock: None,
            status: StatusView {
                project: "Song",
                busy: None,
                progress: None,
                cancelable: false,
                message: None,
                audio: None,
            },
        };
        let (output, scene) = rig.frame(events, |ui| ui.shell(area(), &shown, state, arranged));
        let actions: Vec<BrowserAction> = output
            .actions
            .into_iter()
            .filter_map(|action| match action {
                ShellAction::Browser(inner) => Some(inner),
                _ => None,
            })
            .collect();
        if let Some(current) = volume.as_mut() {
            for action in &actions {
                match action {
                    BrowserAction::SetPreviewVolume(db) => current.db = *db,
                    BrowserAction::ToggleMutePreview => current.muted = !current.muted,
                    BrowserAction::ResetPreviewVolume => current.db = 0.0,
                    _ => {}
                }
            }
        }
        (actions, scene)
    }

    fn db(&self) -> f32 {
        self.volume.expect("the row is shown").db
    }

    fn muted(&self) -> bool {
        self.volume.expect("the row is shown").muted
    }

    fn move_to(&mut self, point: Point) -> Vec<BrowserAction> {
        self.draw(&[Event::PointerMoved(point)]).0
    }

    fn tap(&mut self, point: Point) -> Vec<BrowserAction> {
        let modifiers = Modifiers::default();
        let events = [
            Event::PointerPressed {
                at: point,
                modifiers,
            },
            Event::PointerReleased { at: point },
        ];
        self.draw(&events).0
    }

    fn click(&mut self, point: Point) -> Vec<BrowserAction> {
        let moved = self.move_to(point);
        let tapped = self.tap(point);
        let later = self.draw(&[]).0;
        [moved, tapped, later].concat()
    }

    fn double_click(&mut self, point: Point) -> Vec<BrowserAction> {
        let moved = self.move_to(point);
        let first = self.tap(point);
        let second = self.tap(point);
        let later = self.draw(&[]).0;
        [moved, first, second, later].concat()
    }

    fn press(&mut self, point: Point) -> Vec<BrowserAction> {
        let moved = self.move_to(point);
        let events = [Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        }];
        let pressed = self.draw(&events).0;
        [moved, pressed].concat()
    }

    fn release(&mut self, point: Point) -> Vec<BrowserAction> {
        let released = self.draw(&[Event::PointerReleased { at: point }]).0;
        let later = self.draw(&[]).0;
        [released, later].concat()
    }

    fn wheel(&mut self, point: Point, lines: f32, shift: bool) -> Vec<BrowserAction> {
        self.draw(&[wheel_event(point, lines, shift)]).0
    }

    fn list_height(&mut self) -> f32 {
        let inside = at(body().x + 60.0, list_top() + 20.0);
        self.wheel(inside, -1000.0, false);
        self.rows.len() as f32 * 44.0 - self.state.browser.scroll.offset
    }
}

fn level_of(actions: &[BrowserAction]) -> f32 {
    match actions {
        [BrowserAction::SetPreviewVolume(db)] => *db,
        other => panic!("{other:?}"),
    }
}

fn visible_glyphs(
    scene: &Scene,
    area: Rect,
) -> impl Iterator<Item = (i32, i32, &Arc<Mask>, Color)> {
    let mut clips = vec![area];
    scene
        .commands()
        .iter()
        .filter_map(move |command| match command {
            Command::PushClip(rect) => {
                let clip = clips.last().unwrap().intersect(*rect);
                clips.push(clip);
                None
            }
            Command::PopClip => {
                clips.pop();
                None
            }
            Command::Mask { x, y, mask, color }
                if clips.last().unwrap().contains(at(*x as f32, *y as f32)) =>
            {
                Some((*x, *y, mask, *color))
            }
            _ => None,
        })
}

fn placed(scene: &Scene, area: Rect) -> Vec<(i32, Ink)> {
    visible_glyphs(scene, area)
        .map(|(x, _, mask, color)| (x, (mask.clone(), color)))
        .collect()
}

fn inks(scene: &Scene, area: Rect) -> Vec<Ink> {
    placed(scene, area)
        .into_iter()
        .map(|(_, ink)| ink)
        .collect()
}

fn written(text: &str, style: TextStyle, color: Color) -> Vec<Ink> {
    let mut system = TextSystem::bundled();
    let layout = system.layout(text, style, None);
    let mut scene = Scene::new(400, 40, Color::rgb(0, 0, 0));
    system.draw(&mut scene, &layout, Point::new(0.0, 0.0), color);
    inks(&scene, Rect::new(-100.0, -100.0, 1000.0, 1000.0))
}

fn thumb(scene: &Scene) -> Rect {
    let slider = cells()[1];
    scene
        .commands()
        .iter()
        .find_map(|command| match command {
            Command::Gradient { rect, .. }
                if rect.width == 10.0 && rect.height == 22.0 && slider.contains(rect.center()) =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("the slider thumb")
}

fn slider_position(scene: &Scene) -> f32 {
    let slider = cells()[1];
    scene
        .commands()
        .iter()
        .find_map(|command| match command {
            Command::Rect { rect, color, .. }
                if *color == ACCENT_SELECTION
                    && rect.x == slider.x + 5.0
                    && rect.height == 4.0
                    && slider.contains(rect.center()) =>
            {
                Some(rect.width / TRACK)
            }
            _ => None,
        })
        .expect("the slider fill")
}

fn assert_slider_position(scene: &Scene, expected: f32) {
    let position = slider_position(scene);
    assert!(
        (position - expected).abs() < 1.0e-6,
        "{position} vs {expected}"
    );
}

fn list_background(scene: &Scene) -> Rect {
    let top = list_top();
    scene
        .commands()
        .iter()
        .find_map(|command| match command {
            Command::Rect {
                rect,
                radius,
                color,
            } if *color == SHELL_INSET
                && *radius == RADIUS_CONTROL
                && rect.x == body().x
                && rect.y == top =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("the list background")
}

fn speaker_shapes(scene: &Scene) -> (usize, usize) {
    let speaker = cells()[0];
    let commands = scene.commands();
    let arcs = commands
        .iter()
        .filter(
            |command| matches!(command, Command::Arc { center, .. } if speaker.contains(*center)),
        )
        .count();
    let lines = commands
        .iter()
        .filter(|command| matches!(command, Command::Line { from, .. } if speaker.contains(*from)))
        .count();
    (arcs, lines)
}

#[test]
fn the_row_is_28_tall_8_below_the_list_and_8_above_the_message_which_keeps_its_place() {
    let body = body();
    let row = volume_row();
    assert_eq!(row, Rect::new(body.x, body.bottom() - 87.0, 248.0, 28.0));
    assert_eq!(body.width, 248.0);
    let message = Rect::new(body.x, body.bottom() - 51.0, 248.0, 15.0);
    assert_eq!(row.bottom() + 8.0, message.y);
    assert_eq!(message.bottom() + 8.0, body.bottom() - 28.0);

    let mut text = TextSystem::bundled();
    let layout = text.layout(TARGET, TEXT_11, None);
    let mut expected = Scene::new(SIZE.0, SIZE.1, Color::rgb(0, 0, 0));
    let text_top = (message.center().y - layout.height() / 2.0).round();
    text.draw(
        &mut expected,
        &layout,
        at(message.x, text_top),
        TEXT_SECONDARY,
    );
    let region = note_region();
    let expected_glyphs: Vec<_> = visible_glyphs(&expected, region).collect();
    assert!(!expected_glyphs.is_empty());
    for volume in [None, level(0.0)] {
        let mut window = Window::new(volume, 5);
        let (_, scene) = window.draw(&[]);
        let glyphs: Vec<_> = visible_glyphs(&scene, region).collect();
        assert_eq!(glyphs, expected_glyphs);
        if volume.is_some() {
            assert_eq!(list_background(&scene).bottom() + 8.0, row.y);
        }
    }
}

#[test]
fn the_cells_are_a_28_pixel_speaker_a_148_pixel_slider_and_a_56_pixel_value_8_apart() {
    let mut window = Window::new(level(-12.0), 3);
    let [speaker, slider, value] = cells();
    let row = volume_row();
    assert_eq!(speaker.right() + 8.0, slider.x);
    assert_eq!(slider.right() + 8.0, value.x);
    assert_eq!(value.right(), row.right());
    let ui = &window.rig.ui;
    for point in [
        speaker.center(),
        at(speaker.x + 0.5, speaker.y + 0.5),
        at(speaker.right() - 0.5, speaker.bottom() - 0.5),
        slider.center(),
        at(slider.x + 0.5, slider.y + 0.5),
        at(slider.right() - 0.5, slider.bottom() - 0.5),
    ] {
        assert!(ui.keeps_focus_at(point), "{point:?}");
    }
    for point in [
        at(speaker.right() + 4.0, speaker.center().y),
        at(slider.right() + 4.0, slider.center().y),
        value.center(),
        at(row.x - 1.0, row.center().y),
        at(speaker.center().x, row.y - 1.0),
        at(slider.center().x, row.bottom() + 0.5),
    ] {
        assert!(!ui.keeps_focus_at(point), "{point:?}");
    }
    assert_eq!(
        window.click(speaker.center()),
        vec![BrowserAction::ToggleMutePreview]
    );
    assert!(window
        .click(at(speaker.right() + 4.0, speaker.center().y))
        .is_empty());
    assert!(window.click(value.center()).is_empty());
    assert!(window.click(slider.center()).is_empty());
}

#[test]
fn with_the_row_the_list_is_36_pixels_shorter_and_without_it_nothing_above_or_below_moves() {
    let mut window = Window::new(None, 100);
    let body = body();
    let without = Rect::new(body.x, list_top(), 248.0, 123.0);
    assert_eq!(list_background(&window.draw(&[]).1), without);
    assert_eq!(window.list_height(), 123.0);

    window.volume = level(0.0);
    let with = Rect::new(body.x, list_top(), 248.0, 87.0);
    assert_eq!(list_background(&window.draw(&[]).1), with);
    assert_eq!(window.list_height(), 87.0);

    window.volume = None;
    assert_eq!(list_background(&window.draw(&[]).1), without);
    assert_eq!(window.list_height(), 123.0);
}

#[test]
fn the_list_top_the_first_rows_and_the_bottom_buttons_are_the_same_with_and_without_the_row() {
    for volume in [None, level(0.0)] {
        let mut window = Window::new(volume, 5);
        window.rows[1].selected = true;
        let body = body();
        let button_top = body.bottom() - 28.0;
        let buttons = [
            (
                Rect::new(body.x + 4.0, button_top, 28.0, 28.0),
                BrowserAction::Earlier,
            ),
            (
                Rect::new(body.x + 36.0, button_top, 20.0, 28.0),
                BrowserAction::Later,
            ),
            (
                Rect::new(body.right() - 188.0, button_top, 88.0, 28.0),
                BrowserAction::UseSample(1),
            ),
            (
                Rect::new(body.right() - 96.0, button_top, 96.0, 28.0),
                BrowserAction::Insert(1),
            ),
        ];
        let (_, scene) = window.draw(&[]);
        for (bounds, action) in buttons {
            assert!(
                scene.commands().iter().any(|command| {
                    matches!(command, Command::Gradient { rect, .. } if *rect == bounds)
                }),
                "{action:?} at {bounds:?}"
            );
            assert_eq!(window.click(bounds.center()), vec![action]);
        }
        let first = at(body.x + 60.0, list_top() + 22.0);
        assert_eq!(window.click(first), vec![BrowserAction::Pick(0)]);
        let preview = browser_preview_rect(panel(), 0, 0.0).center();
        assert_eq!(window.click(preview), vec![BrowserAction::Preview(0)]);
    }
}

#[test]
fn the_smallest_window_keeps_two_rows_in_the_list_and_it_still_scrolls() {
    let mut window = Window::new(level(0.0), 6);
    let body = body();
    let top = list_top();
    assert_eq!(list_background(&window.draw(&[]).1).height, 87.0);
    let second = browser_preview_rect(panel(), 1, 0.0);
    assert!(
        second.y >= top && second.bottom() <= top + 87.0,
        "{second:?}"
    );
    assert_eq!(
        window.click(at(body.x + 60.0, top + 44.0 + 22.0)),
        vec![BrowserAction::Pick(1)]
    );
    assert_eq!(
        window.click(second.center()),
        vec![BrowserAction::Preview(1)]
    );
    assert_eq!(window.state.browser.scroll.offset, 0.0);
    window.wheel(at(body.x + 60.0, top + 20.0), -2.0, false);
    assert!(window.state.browser.scroll.offset > 0.0);
}

#[test]
fn a_drag_to_the_right_end_is_0_db_and_a_drag_to_the_left_end_is_minus_infinity() {
    let slider = cells()[1];
    let start = slider.center();

    let mut window = Window::new(level(-24.0), 3);
    window.press(start);
    let actions = window.move_to(at(start.x + 500.0, start.y));
    assert_eq!(actions, vec![BrowserAction::SetPreviewVolume(0.0)]);
    assert_eq!(window.db(), 0.0);
    let (_, scene) = window.draw(&[]);
    assert_eq!(thumb(&scene).x, slider.x + TRACK);
    assert_eq!(thumb(&scene).right(), slider.right());

    let mut window = Window::new(level(-24.0), 3);
    window.press(start);
    let actions = window.move_to(at(start.x - 500.0, start.y));
    assert_eq!(
        actions,
        vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
    );
    assert_eq!(window.db(), f32::NEG_INFINITY);
    let (_, scene) = window.draw(&[]);
    assert_eq!(thumb(&scene).x, slider.x);
    window.release(at(start.x - 500.0, start.y));
    assert_eq!(window.db(), f32::NEG_INFINITY);
}

#[test]
fn a_drag_moves_the_level_relative_to_the_thumb_and_the_thumb_follows_it() {
    let slider = cells()[1];
    let start = slider.center();
    let mut window = Window::new(level(-24.0), 3);
    let (_, rest) = window.draw(&[]);
    assert_eq!(
        thumb(&rest).x,
        (slider.x + OFF_TRACK + FINITE_TRACK / 2.0).round()
    );
    window.press(start);
    let down_at = at(start.x - FINITE_TRACK / 4.0, start.y);
    let down = level_of(&window.move_to(down_at));
    assert!((down + 36.0).abs() < 1.0e-3, "{down}");
    let (_, scene) = window.draw(&[]);
    assert_eq!(
        thumb(&scene).x,
        (slider.x + OFF_TRACK + FINITE_TRACK / 4.0).round()
    );
    let up_at = at(start.x + FINITE_TRACK / 4.0, start.y);
    let up = level_of(&window.move_to(up_at));
    assert!((up + 12.0).abs() < 1.0e-3, "{up}");
    window.release(up_at);
    assert!((window.db() + 12.0).abs() < 1.0e-3);
}

#[test]
fn dragging_out_of_the_off_range_reaches_the_finite_floor_at_one_coarse_step() {
    let start = cells()[1].center();
    let mut window = Window::new(level(f32::NEG_INFINITY), 3);
    assert!(window.press(start).is_empty());
    let halfway = at(start.x + OFF_TRACK / 2.0, start.y);
    assert!(window.move_to(halfway).is_empty());
    assert_slider_position(&window.draw(&[]).1, 0.005);
    let floor = at(start.x + OFF_TRACK, start.y);
    let db = level_of(&window.move_to(floor));
    assert!((-48.0..-47.999).contains(&db), "{db}");
    assert_slider_position(&window.draw(&[]).1, 0.01);
    assert!(window.release(floor).is_empty());
}

#[test]
fn the_wheel_turns_the_level_in_the_mixer_steps_and_never_scrolls_the_list() {
    let mut window = Window::new(level(-12.0), 100);
    let slider = cells()[1].center();
    let coarse = level_of(&window.wheel(slider, 1.0, false));
    let coarse_step = coarse + 12.0;
    assert!((coarse_step - 0.48).abs() < 0.005, "{coarse}");
    let fine = level_of(&window.wheel(slider, 1.0, true));
    assert!((fine - coarse - 0.048).abs() < 0.001, "{fine}");
    let down = level_of(&window.wheel(slider, -3.0, false));
    assert!((down - (fine - 3.0 * coarse_step)).abs() < 1.0e-3, "{down}");
    assert_eq!(window.state.browser.scroll.offset, 0.0);

    let list = at(body().x + 60.0, list_top() + 20.0);
    assert!(window.wheel(list, -2.0, false).is_empty());
    assert!(window.state.browser.scroll.offset > 0.0);
    assert_eq!(window.db(), down);
}

#[test]
fn the_wheel_stops_at_the_ends() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-0.2), 3);
    assert_eq!(
        window.wheel(slider, 5.0, false),
        vec![BrowserAction::SetPreviewVolume(0.0)]
    );
    assert!(window.wheel(slider, 5.0, false).is_empty());
    let mut window = Window::new(level(-47.9), 3);
    assert_eq!(
        window.wheel(slider, -5.0, false),
        vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
    );
    assert!(window.wheel(slider, -5.0, false).is_empty());
}

#[test]
fn a_fine_wheel_step_below_minus_48_db_keeps_its_position_in_the_off_range() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-48.0), 3);
    assert_slider_position(&window.draw(&[]).1, 0.01);
    assert_eq!(
        window.wheel(slider, -1.0, true),
        vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
    );
    assert_slider_position(&window.draw(&[]).1, 0.009);
    assert_eq!(
        window.wheel(slider, 1.0, true),
        vec![BrowserAction::SetPreviewVolume(-48.0)]
    );
    assert_slider_position(&window.draw(&[]).1, 0.01);
}

#[test]
fn two_coarse_half_steps_from_off_reach_minus_48_db_in_one_frame_or_two() {
    let slider = cells()[1].center();
    let half = wheel_event(slider, 0.5, false);
    let expected = vec![BrowserAction::SetPreviewVolume(-48.0)];
    let mut separate = Window::new(level(f32::NEG_INFINITY), 3);
    let (actions, scene) = separate.draw(std::slice::from_ref(&half));
    assert!(actions.is_empty());
    assert_slider_position(&scene, 0.005);
    let (actions, scene) = separate.draw(std::slice::from_ref(&half));
    assert_eq!(actions, expected);
    assert_slider_position(&scene, 0.01);

    let mut merged = Window::new(level(f32::NEG_INFINITY), 3);
    let (actions, scene) = merged.draw(&[half.clone(), half]);
    assert_eq!(actions, expected);
    assert_slider_position(&scene, 0.01);

    let mut single = Window::new(level(f32::NEG_INFINITY), 3);
    assert_eq!(single.wheel(slider, 1.0, false), expected);
}

#[test]
fn a_batch_of_seven_fine_wheel_steps_from_off_matches_seven_separate_frames() {
    let slider = cells()[1].center();
    let mut separate = Window::new(level(f32::NEG_INFINITY), 3);
    for _ in 0..7 {
        assert!(separate.wheel(slider, 1.0, true).is_empty());
    }
    assert_eq!(separate.db(), f32::NEG_INFINITY);
    assert_slider_position(&separate.draw(&[]).1, 0.007);
    for _ in 0..2 {
        assert!(separate.wheel(slider, 1.0, true).is_empty());
    }
    let expected = vec![BrowserAction::SetPreviewVolume(-48.0)];
    assert_eq!(separate.wheel(slider, 1.0, true), expected);
    assert_slider_position(&separate.draw(&[]).1, 0.01);

    let batches = [
        vec![wheel_event(slider, 1.0, true); 7],
        vec![wheel_event(slider, 7.0, true)],
    ];
    for batch in batches {
        let mut merged = Window::new(level(f32::NEG_INFINITY), 3);
        let (actions, scene) = merged.draw(&batch);
        assert!(actions.is_empty());
        assert_eq!(merged.db(), f32::NEG_INFINITY);
        assert_slider_position(&scene, 0.007);
        assert_eq!(merged.wheel(slider, 3.0, true), expected);
        assert_slider_position(&merged.draw(&[]).1, 0.01);
    }
}

#[test]
fn five_fine_steps_left_near_minus_48_db_reach_the_floor_in_both_frame_schedules() {
    let slider = cells()[1].center();
    let mut separate = Window::new(level(FLOOR_REGRESSION_DB), 3);
    for _ in 0..4 {
        let db = level_of(&separate.wheel(slider, -1.0, true));
        assert!(db > -48.0, "{db}");
    }
    let floor = vec![BrowserAction::SetPreviewVolume(-48.0)];
    assert_eq!(separate.wheel(slider, -1.0, true), floor);

    let mut merged = Window::new(level(FLOOR_REGRESSION_DB), 3);
    let wheels: [Event; 5] = std::array::from_fn(|_| wheel_event(slider, -1.0, true));
    let (actions, scene) = merged.draw(&wheels);
    assert_eq!(actions, floor);
    let position = slider_position(&separate.draw(&[]).1);
    assert!((0.00975..0.01).contains(&position), "{position}");
    assert_slider_position(&scene, position);

    let off = vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)];
    assert_eq!(separate.wheel(slider, -0.5, true), off);
    assert_eq!(merged.wheel(slider, -0.5, true), off);
}

#[test]
fn fractional_wheel_input_near_the_finite_floor_agrees_across_frames() {
    let slider = cells()[1].center();
    let start_lines = 14_154_726.0_f32 / 1_048_576.0;
    let remaining = [-0.5, -1.0, -2.0].map(|lines| wheel_event(slider, lines, true));
    let floor = vec![BrowserAction::SetPreviewVolume(-48.0)];

    let mut merged = Window::new(level(f32::NEG_INFINITY), 3);
    assert!(level_of(&merged.wheel(slider, start_lines, true)) > -48.0);
    let (actions, scene) = merged.draw(&remaining);
    assert_eq!(actions, floor);

    let mut separate = Window::new(level(f32::NEG_INFINITY), 3);
    assert!(level_of(&separate.wheel(slider, start_lines, true)) > -48.0);
    for event in &remaining[..2] {
        let (actions, _) = separate.draw(std::slice::from_ref(event));
        assert!(level_of(&actions) > -48.0);
    }
    let (actions, split_scene) = separate.draw(&remaining[2..]);
    assert_eq!(actions, floor);
    assert_slider_position(&split_scene, slider_position(&scene));
}

#[test]
fn scrolling_left_past_the_finite_floor_lands_at_off_in_one_batch_or_separate_frames() {
    let slider = cells()[1].center();
    let mut separate = Window::new(level(0.0), 3);
    for _ in 0..99 {
        let db = level_of(&separate.wheel(slider, -1.0, false));
        assert!((-48.0..0.0).contains(&db), "{db}");
    }
    assert!((separate.db() + 48.0).abs() < 1.0e-3);
    assert_slider_position(&separate.draw(&[]).1, 0.01);
    assert_eq!(
        separate.wheel(slider, -1.0, false),
        vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
    );
    assert_slider_position(&separate.draw(&[]).1, 0.0);

    let mut merged = Window::new(level(0.0), 3);
    let (actions, scene) = merged.draw(&[wheel_event(slider, -99.0, false)]);
    assert!((level_of(&actions) + 48.0).abs() < 1.0e-3);
    assert_slider_position(&scene, 0.01);
    assert_eq!(
        merged.wheel(slider, -1.0, false),
        vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
    );

    let mut merged = Window::new(level(0.0), 3);
    let (actions, scene) = merged.draw(&[wheel_event(slider, -100.0, false)]);
    assert_eq!(level_of(&actions), separate.db());
    assert_slider_position(&scene, 0.0);
}

#[test]
fn same_direction_wheel_deltas_add_the_same_way_with_or_without_frame_boundaries() {
    let slider = cells()[1].center();
    for (shift, step) in [(false, 0.01), (true, 0.001)] {
        for lines in [[0.5, 1.0, 2.0], [-0.5, -1.0, -2.0]] {
            let events = lines.map(|lines| wheel_event(slider, lines, shift));
            let delta = lines.into_iter().sum::<f32>() * step;
            for (db, start) in [
                (f32::NEG_INFINITY, 0.0),
                (-48.0, 0.01),
                (
                    FLOOR_REGRESSION_DB,
                    0.01 + (FLOOR_REGRESSION_DB + 48.0) * 0.99 / 48.0,
                ),
                (-24.0, 0.505),
                (0.0, 1.0),
            ] {
                let mut separate = Window::new(level(db), 3);
                for event in &events {
                    separate.draw(std::slice::from_ref(event));
                }
                let mut merged = Window::new(level(db), 3);
                let (_, scene) = merged.draw(&events);
                let separate_position = slider_position(&separate.draw(&[]).1);
                assert_slider_position(&scene, separate_position);
                assert!((separate_position - (start + delta).clamp(0.0, 1.0)).abs() < 1.0e-6);
                assert!(
                    separate.db() == merged.db() || (separate.db() - merged.db()).abs() < 1.0e-4,
                    "{db} {lines:?} {shift}: {} vs {}",
                    separate.db(),
                    merged.db()
                );
            }
        }
    }
}

#[test]
fn an_external_level_change_or_a_hidden_row_clears_the_partial_off_position() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(f32::NEG_INFINITY), 3);
    assert!(window.wheel(slider, 0.5, false).is_empty());
    assert_slider_position(&window.draw(&[]).1, 0.005);
    window.volume = level(-24.0);
    assert_slider_position(&window.draw(&[]).1, 0.505);
    window.volume = level(f32::NEG_INFINITY);
    assert_slider_position(&window.draw(&[]).1, 0.0);

    assert!(window.wheel(slider, 0.5, false).is_empty());
    window.volume = None;
    window.draw(&[]);
    window.volume = level(f32::NEG_INFINITY);
    assert_slider_position(&window.draw(&[]).1, 0.0);
}

#[test]
fn a_double_click_on_the_slider_resets_to_0_db_and_a_single_click_changes_nothing() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-12.0), 3);
    assert!(window.click(slider).is_empty());
    assert_eq!(window.db(), -12.0);

    let mut window = Window::new(level(-12.0), 3);
    assert_eq!(
        window.double_click(slider),
        vec![BrowserAction::ResetPreviewVolume]
    );
    assert_eq!(window.db(), 0.0);
    let (_, scene) = window.draw(&[]);
    assert_eq!(thumb(&scene).right(), cells()[1].right());
}

#[test]
fn negative_zero_reads_as_positive_zero_and_the_slider_emits_positive_zero() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-0.0), 3);
    let (actions, scene) = window.draw(&[]);
    assert!(actions.is_empty());
    assert_eq!(
        inks(&scene, value_region()),
        written("+0.0 dB", TEXT_11.mono(), TEXT_SECONDARY)
    );
    assert!(window.wheel(slider, 1.0, false).is_empty());
    assert!(level_of(&window.wheel(slider, -1.0, false)) < 0.0);
    let zero = level_of(&window.wheel(slider, 1.0, false));
    assert_eq!(zero.to_bits(), 0.0_f32.to_bits());
}

#[test]
fn the_speaker_mutes_and_unmutes_and_the_slider_stays_where_it_was() {
    let speaker = cells()[0];
    let mut window = Window::new(level(-12.0), 3);
    let (_, before) = window.draw(&[]);
    assert_eq!(speaker_shapes(&before), (2, 0));
    let thumb_before = thumb(&before);

    assert_eq!(
        window.click(speaker.center()),
        vec![BrowserAction::ToggleMutePreview]
    );
    assert!(window.muted());
    assert_eq!(window.db(), -12.0);
    let (_, muted) = window.draw(&[]);
    assert_eq!(speaker_shapes(&muted), (0, 2));
    assert_eq!(thumb(&muted), thumb_before);
    assert_eq!(
        inks(&muted, value_region()),
        written("Muted", TEXT_11.mono(), TEXT_SECONDARY)
    );

    assert_eq!(
        window.click(speaker.center()),
        vec![BrowserAction::ToggleMutePreview]
    );
    assert!(!window.muted());
    let (_, unmuted) = window.draw(&[]);
    assert_eq!(speaker_shapes(&unmuted), (2, 0));
    assert_eq!(thumb(&unmuted), thumb_before);
    assert_eq!(
        inks(&unmuted, value_region()),
        written("-12.0 dB", TEXT_11.mono(), TEXT_SECONDARY)
    );
}

#[test]
fn a_muted_slider_still_reports_a_new_level_and_leaves_the_mute_to_the_app() {
    let slider = cells()[1].center();
    let mut window = Window::new(
        Some(PreviewVolume {
            db: -12.0,
            muted: true,
        }),
        3,
    );
    window.press(slider);
    let end = at(slider.x - FINITE_TRACK / 4.0, slider.y);
    let moved = level_of(&window.move_to(end));
    assert!((moved + 24.0).abs() < 1.0e-3, "{moved}");
    window.release(end);
    assert!(window.muted());
    assert!((window.db() + 24.0).abs() < 1.0e-3);
}

#[test]
fn the_value_is_written_in_the_cell_right_aligned_in_secondary_ink() {
    let cases = [
        (0.0, false, "+0.0 dB"),
        (-12.0, false, "-12.0 dB"),
        (-48.0, false, "-48.0 dB"),
        (f32::NEG_INFINITY, false, "-inf dB"),
        (-12.0, true, "Muted"),
        (f32::NEG_INFINITY, true, "Muted"),
    ];
    let cell = cells()[2];
    for (db, muted, text) in cases {
        let mut window = Window::new(Some(PreviewVolume { db, muted }), 3);
        let (_, scene) = window.draw(&[]);
        let drawn = placed(&scene, value_region());
        let seen: Vec<Ink> = drawn.iter().map(|(_, ink)| ink.clone()).collect();
        assert_eq!(
            seen,
            written(text, TEXT_11.mono(), TEXT_SECONDARY),
            "{text}"
        );
        let (x, (mask, _)) = drawn.last().expect("a glyph");
        let right = *x as f32 + mask.width() as f32;
        assert!(
            right <= cell.right() + 1.5 && right > cell.right() - 8.0,
            "{text}: {right}"
        );
        let (first, _) = drawn.first().expect("a glyph");
        assert!(*first as f32 >= cell.x - 1.0, "{text} is cut: {first}");
    }
}

#[test]
fn every_value_fits_the_56_pixel_cell_without_an_ellipsis() {
    let mut system = TextSystem::bundled();
    for text in [
        "+0.0 dB", "-12.0 dB", "-48.0 dB", "-47.5 dB", "-inf dB", "Muted",
    ] {
        let width = system.layout(text, TEXT_11.mono(), None).width();
        assert!(width <= 56.0, "{text}: {width}");
    }
}

#[test]
fn the_message_row_shows_what_the_slider_does_while_it_is_hovered_or_held() {
    let slider = cells()[1].center();
    let list = at(body().x + 60.0, list_top() + 20.0);
    let shown = |scene: &Scene| inks(scene, note_region());
    let plain = || written(TARGET, TEXT_11, TEXT_SECONDARY);
    let hint = || written(HINT, TEXT_11, TEXT_SECONDARY);

    let mut window = Window::new(level(-12.0), 5);
    assert_eq!(shown(&window.draw(&[]).1), plain());
    assert_eq!(
        shown(&window.draw(&[Event::PointerMoved(slider)]).1),
        hint()
    );
    assert_eq!(shown(&window.draw(&[Event::PointerMoved(list)]).1), plain());

    window.message = Some(LOW);
    assert_eq!(
        shown(&window.draw(&[]).1),
        written(LOW, TEXT_11, ACCENT_RECORD)
    );
    assert_eq!(
        shown(&window.draw(&[Event::PointerMoved(slider)]).1),
        hint()
    );
    assert_eq!(
        shown(&window.draw(&[Event::PointerMoved(list)]).1),
        written(LOW, TEXT_11, ACCENT_RECORD)
    );
    window.message = None;

    window.draw(&[Event::PointerMoved(slider)]);
    let press = Event::PointerPressed {
        at: slider,
        modifiers: Modifiers::default(),
    };
    let held = |text: &str| written(text, TEXT_11, TEXT_SECONDARY);
    assert_eq!(
        shown(&window.draw(&[press]).1),
        held("Preview volume -12.0 dB")
    );
    let moved = at(slider.x + FINITE_TRACK / 8.0, slider.y);
    assert_eq!(
        shown(&window.draw(&[Event::PointerMoved(moved)]).1),
        held("Preview volume -6.0 dB")
    );
    assert_eq!(shown(&window.draw(&[]).1), held("Preview volume -6.0 dB"));
    let released = window.draw(&[Event::PointerReleased { at: moved }]).1;
    assert_eq!(shown(&released), hint());
    assert_eq!(shown(&window.draw(&[Event::PointerMoved(list)]).1), plain());
}

#[test]
fn a_drag_to_the_left_end_reads_minus_infinity_in_the_message_row() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-12.0), 5);
    window.press(slider);
    let (_, scene) = window.draw(&[Event::PointerMoved(at(slider.x - 500.0, slider.y))]);
    assert_eq!(
        inks(&scene, note_region()),
        written("Preview volume -inf dB", TEXT_11, TEXT_SECONDARY)
    );
}

#[test]
fn a_cancelled_drag_keeps_the_level_that_was_applied_and_reports_nothing() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-24.0), 3);
    window.press(slider);
    let moved = level_of(&window.move_to(at(slider.x + FINITE_TRACK / 4.0, slider.y)));
    assert!((moved + 12.0).abs() < 1.0e-3, "{moved}");
    assert!(window.rig.ui.is_dragging());

    window.rig.ui.cancel_capture();
    let cancelled = window.draw(&[Event::PointerMoved(at(slider.x + 100.0, slider.y))]);
    assert!(cancelled.0.is_empty());
    assert!(!window.rig.ui.is_dragging());
    assert!((window.db() + 12.0).abs() < 1.0e-3);

    let late = window.draw(&[
        Event::PointerMoved(at(slider.x + 120.0, slider.y)),
        Event::PointerReleased {
            at: at(slider.x + 120.0, slider.y),
        },
    ]);
    assert!(late.0.is_empty());
    assert!((window.db() + 12.0).abs() < 1.0e-3);
    let (_, scene) = window.draw(&[]);
    assert_eq!(
        thumb(&scene).x,
        (cells()[1].x + OFF_TRACK + FINITE_TRACK * 0.75).round()
    );
}

#[test]
fn losing_the_window_focus_mid_drag_also_keeps_the_applied_level() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-24.0), 3);
    window.press(slider);
    window.move_to(at(slider.x + FINITE_TRACK / 4.0, slider.y));
    let lost = window.draw(&[Event::Focus(false)]);
    assert!(lost.0.is_empty());
    assert!((window.db() + 12.0).abs() < 1.0e-3);
    assert!(window.move_to(at(slider.x + 60.0, slider.y)).is_empty());
    assert!((window.db() + 12.0).abs() < 1.0e-3);
}

#[test]
fn hiding_the_volume_row_ends_the_current_slider_drag_before_it_reappears() {
    let slider = cells()[1].center();
    let mut window = Window::new(level(-24.0), 3);
    window.press(slider);
    let moved = at(slider.x + FINITE_TRACK / 4.0, slider.y);
    let applied = level_of(&window.move_to(moved));
    assert!(window.rig.ui.is_dragging());

    window.volume = None;
    assert!(window.draw(&[]).0.is_empty());
    window.volume = level(applied);
    let late = at(moved.x + 15.0, moved.y);
    assert!(window.move_to(late).is_empty());
    assert!(!window.rig.ui.is_dragging());
    assert!(window.release(late).is_empty());
    assert_eq!(window.db(), applied);
}

#[test]
fn hiding_the_volume_row_leaves_the_pager_press_captured() {
    let body = body();
    let earlier = at(body.x + 18.0, body.bottom() - 14.0);
    let mut window = Window::new(level(-24.0), 3);
    assert!(window.press(earlier).is_empty());
    assert!(window.rig.ui.is_dragging());

    window.volume = None;
    assert!(window.draw(&[]).0.is_empty());
    assert_eq!(window.release(earlier), vec![BrowserAction::Earlier]);
}

#[test]
fn pressing_dragging_and_turning_the_row_leave_the_search_focus_and_caret_alone() {
    let body = body();
    let [speaker, slider, _] = cells();
    let (speaker, slider) = (speaker.center(), slider.center());
    let mut window = Window::new(level(-12.0), 5);
    window.click(at(body.x + 40.0, body.y + 18.0 + 8.0 + 14.0));
    let focused = window.rig.ui.focused();
    assert!(focused.is_some());
    window.draw(&[Event::Text("ab".to_owned())]);
    assert_eq!(window.state.browser.query.edit.text(), "ab");
    let caret = window.state.browser.query.edit.cursor();
    let unchanged = |window: &Window| {
        assert_eq!(window.rig.ui.focused(), focused);
        assert!(window.rig.ui.wants_keyboard());
        assert_eq!(window.state.browser.query.edit.text(), "ab");
        assert_eq!(window.state.browser.query.edit.cursor(), caret);
    };
    assert!(window.rig.ui.keeps_focus_at(slider));
    assert!(window.rig.ui.keeps_focus_at(speaker));

    window.press(slider);
    unchanged(&window);
    let moved = level_of(&window.move_to(at(slider.x + 20.0, slider.y)));
    assert!(moved > -12.0);
    unchanged(&window);
    window.release(at(slider.x + 20.0, slider.y));
    unchanged(&window);
    let turned = level_of(&window.wheel(slider, 2.0, false));
    assert!(turned > moved);
    unchanged(&window);
    assert_eq!(
        window.click(speaker),
        vec![BrowserAction::ToggleMutePreview]
    );
    unchanged(&window);

    window.draw(&[Event::Text(" ".to_owned())]);
    assert_eq!(window.state.browser.query.edit.text(), "ab ");

    let row = at(body.x + 60.0, list_top() + 22.0);
    assert_eq!(window.click(row), vec![BrowserAction::Pick(0)]);
    assert_eq!(window.rig.ui.focused(), None);
    assert!(!window.rig.ui.wants_keyboard());
}

#[test]
fn without_a_focused_field_the_row_takes_no_keyboard_either() {
    let [speaker, slider, _] = cells();
    let mut window = Window::new(level(-12.0), 5);
    window.press(slider.center());
    assert_eq!(window.rig.ui.focused(), None);
    assert!(!window.rig.ui.wants_keyboard());
    window.release(slider.center());
    window.click(speaker.center());
    assert_eq!(window.rig.ui.focused(), None);
    assert!(!window.rig.ui.wants_keyboard());
}

#[test]
fn a_hidden_row_registers_nothing_and_a_shown_row_registers_the_speaker_and_the_slider() {
    let [speaker, slider, value] = cells();
    let mut window = Window::new(None, 5);
    for point in [speaker.center(), slider.center()] {
        assert!(!window.rig.ui.keeps_focus_at(point), "{point:?}");
    }
    window.volume = level(-12.0);
    window.draw(&[]);
    for point in [speaker.center(), slider.center()] {
        assert!(window.rig.ui.keeps_focus_at(point), "{point:?}");
    }
    assert!(!window.rig.ui.keeps_focus_at(value.center()));
    window.volume = None;
    window.draw(&[]);
    for point in [speaker.center(), slider.center()] {
        assert!(!window.rig.ui.keeps_focus_at(point), "{point:?}");
    }
}

#[test]
fn the_volume_row_stays_visible_during_preview_and_when_no_rows_match() {
    let [speaker, slider, _] = cells();
    let mut window = Window::new(level(-12.0), 1);
    let initial_thumb = thumb(&window.draw(&[]).1);
    let expected_value = written("-12.0 dB", TEXT_11.mono(), TEXT_SECONDARY);
    let assert_volume_visible = |scene: &Scene| {
        assert_eq!(thumb(scene), initial_thumb);
        assert_eq!(list_background(scene).height, 87.0);
        assert_eq!(speaker_shapes(scene), (2, 0));
        assert_eq!(inks(scene, value_region()), expected_value);
    };
    for mark in [PreviewMark::Loading, PreviewMark::Playing] {
        window.rows[0].preview.as_mut().unwrap().mark = mark;
        let (_, scene) = window.draw(&[]);
        assert_volume_visible(&scene);
    }

    window.rows.clear();
    let (_, scene) = window.draw(&[]);
    assert_volume_visible(&scene);
    assert!(window.rig.ui.keeps_focus_at(speaker.center()));
    assert!(window.rig.ui.keeps_focus_at(slider.center()));
}

#[test]
fn the_row_survives_levels_that_are_not_numbers_or_out_of_range() {
    let [speaker, slider, _] = cells();
    let start = slider.center();
    let odd = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1.0e30,
        -1.0e30,
        6.0,
        -60.0,
        -0.0,
    ];
    for db in odd {
        for muted in [false, true] {
            let mut window = Window::new(Some(PreviewVolume { db, muted }), 3);
            let drag_x = if db >= 0.0 { -30.0 } else { 30.0 };
            let end = at(start.x + drag_x, start.y);
            assert!(window.press(start).is_empty());
            let dragged = level_of(&window.move_to(end));
            assert!(window.release(end).is_empty());
            let raised = level_of(&window.wheel(start, 3.0, false));
            let lowered = level_of(&window.wheel(start, -3.0, true));
            for value in [dragged, raised, lowered] {
                assert!((-48.0..=0.0).contains(&value), "{db} {muted}: {value}");
            }
            assert!(raised > dragged && lowered < raised, "{db} {muted}");
            assert_eq!(
                window.wheel(start, -200.0, false),
                vec![BrowserAction::SetPreviewVolume(f32::NEG_INFINITY)]
            );
            assert_eq!(
                window.click(speaker.center()),
                vec![BrowserAction::ToggleMutePreview]
            );
            assert_eq!(
                window.double_click(start),
                vec![BrowserAction::ResetPreviewVolume]
            );
            assert_eq!(window.db(), 0.0, "{db} {muted}");
        }
    }
}
