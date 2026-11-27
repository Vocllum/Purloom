mod arrangement_rig;
mod chrome_rig;
mod modal_cancel_rig;

use arrangement_rig::{clip, rects, view as arrangement_view, AREA as ARRANGEMENT_AREA};
use chrome_rig::{at, Rig};
use modal_cancel_rig::{beyond, down, frame, moved, up};
use purloom_gfx::{Point, Rect, Scene};
use purloom_ui::theme::{ACCENT_SELECTION, TRACK_INSTRUMENTS};
use purloom_ui::timeline::{MeterEntry, Viewport};
use purloom_ui::views::{
    automation_layout, automation_point, ArrangementAction, ArrangementState, ArrangementView,
    AutomationAction, AutomationState, AutomationView, ClipEdge, DragPhase, LaneLook, PointView,
    TargetView,
};
use purloom_ui::{Event, Modifiers};

struct Arranger {
    rig: Rig,
    view: ArrangementView,
    state: ArrangementState,
}

impl Arranger {
    fn new() -> Self {
        let clips = vec![clip(1, 0, 100, 500), clip(2, 1, 100, 500)];
        let mut arranger = Self {
            rig: Rig::new(),
            view: arrangement_view(4, clips),
            state: ArrangementState::default(),
        };
        arranger.frame(&[], false);
        arranger
    }

    fn frame(&mut self, events: &[Event], open: bool) -> (Vec<ArrangementAction>, Scene) {
        let Self { rig, view, state } = self;
        let (output, scene) = frame(rig, events, open, |ui| {
            ui.arrangement(ARRANGEMENT_AREA, view, state)
        });
        (output.actions, scene)
    }

    fn marquee_drawn(scene: &Scene) -> bool {
        !rects(scene, ACCENT_SELECTION.with_alpha(0.15)).is_empty()
    }

    fn click(&mut self, point: Point) -> Vec<ArrangementAction> {
        let mut all = self.frame(&[down(point)], false).0;
        all.extend(self.frame(&[up(point)], false).0);
        all
    }
}

fn assert_cancelled_by_the_dialog(from: Point, to: Point, wanted: Option<ArrangementAction>) {
    let mut arranger = Arranger::new();
    arranger.frame(&[moved(from)], false);
    let mut held = arranger.frame(&[down(from)], false).0;
    let (more, scene) = arranger.frame(&[moved(to)], false);
    held.extend(more);
    assert!(arranger.rig.ui.is_dragging());
    assert_eq!(
        wanted.is_none(),
        Arranger::marquee_drawn(&scene),
        "{held:?}"
    );
    assert_eq!(wanted.is_some(), !held.is_empty(), "{held:?}");
    arranger.frame(&[], true);
    assert!(arranger.rig.ui.is_dragging() && arranger.rig.ui.needs_frame());
    let far = beyond(to);
    let (cancelled, scene) = arranger.frame(&[moved(far), up(far)], true);
    assert_eq!(cancelled, wanted.into_iter().collect::<Vec<_>>());
    assert!(!Arranger::marquee_drawn(&scene));
    assert!(!arranger.rig.ui.is_dragging() && !arranger.rig.ui.needs_frame());
    let mut later = arranger.frame(&[moved(to), up(to)], true).0;
    later.extend(arranger.frame(&[], true).0);
    assert!(later.is_empty(), "{later:?}");
}

#[test]
fn a_dialog_cancels_a_clip_drag() {
    let wanted = ArrangementAction::ClipDrag {
        clip: 1,
        phase: DragPhase::Cancel,
        delta_ticks: 30.0,
        delta_rows: 0,
        modifiers: Modifiers::default(),
    };
    assert_cancelled_by_the_dialog(at(500.0, 70.0), at(530.0, 70.0), Some(wanted));
}

#[test]
fn a_dialog_cancels_a_trim() {
    let wanted = ArrangementAction::Trim {
        clip: 1,
        edge: ClipEdge::Start,
        phase: DragPhase::Cancel,
        tick: 120.0,
        modifiers: Modifiers::default(),
    };
    assert_cancelled_by_the_dialog(at(322.0, 70.0), at(340.0, 70.0), Some(wanted));
}

#[test]
fn a_dialog_cancels_a_marquee() {
    assert_cancelled_by_the_dialog(at(900.0, 60.0), at(700.0, 160.0), None);
}

#[test]
fn a_press_that_never_began_an_arrangement_gesture_is_not_a_click_when_the_dialog_is_open() {
    for point in [at(500.0, 70.0), at(900.0, 70.0)] {
        let mut arranger = Arranger::new();
        arranger.frame(&[moved(point)], false);
        arranger.frame(&[down(point)], false);
        arranger.frame(&[], true);
        let released = arranger.frame(&[up(point)], true).0;
        assert!(released.is_empty(), "{released:?}");
        assert!(!arranger.rig.ui.is_dragging());
    }
}

#[test]
fn the_first_click_after_the_dialog_closes_selects_a_clip() {
    let mut arranger = Arranger::new();
    let (from, to) = (at(500.0, 70.0), at(530.0, 70.0));
    arranger.frame(&[down(from)], false);
    arranger.frame(&[moved(to)], false);
    arranger.frame(&[], true);
    arranger.frame(&[moved(beyond(to)), up(beyond(to))], true);
    arranger.frame(&[], false);
    arranger.frame(&[], false);
    let clicked = arranger.click(from);
    assert!(
        matches!(
            clicked.as_slice(),
            [ArrangementAction::ClickClip { clip: 1, .. }]
        ),
        "{clicked:?}"
    );
}

const AUTOMATION_AREA: Rect = Rect::new(0.0, 0.0, 900.0, 240.0);
const AUTOMATION_VIEWPORT: Viewport = Viewport {
    left: 0.0,
    scale: 0.05,
};

struct Automation {
    rig: Rig,
    state: AutomationState,
    points: Vec<PointView>,
    targets: Vec<TargetView>,
}

impl Automation {
    fn new() -> Self {
        let point = |tick| PointView {
            tick,
            unit: 0.5,
            hold: false,
            selected: false,
            text: String::new(),
        };
        let mut editor = Self {
            rig: Rig::sized((900, 240)),
            state: AutomationState::default(),
            points: vec![point(960), point(1_920), point(2_880)],
            targets: vec![TargetView {
                name: "Cutoff".to_owned(),
                automated: true,
                selected: true,
            }],
        };
        editor.frame(&[], false);
        editor.frame(&[], false);
        editor
    }

    fn frame(&mut self, events: &[Event], open: bool) -> Vec<AutomationAction> {
        let Self {
            rig,
            state,
            points,
            targets,
        } = self;
        let meters = [MeterEntry {
            start: 0,
            beats_per_bar: 4,
            beat_ticks: 960,
        }];
        let view = AutomationView {
            targets,
            lane: Some(LaneLook {
                points,
                base_unit: 0.5,
                base_text: "Cutoff",
                top: "1.0",
                bottom: "0.0",
            }),
            viewport: AUTOMATION_VIEWPORT,
            content_ticks: 20_000.0,
            meters: &meters,
            grid_step: 240,
            playhead: None,
            color: TRACK_INSTRUMENTS,
        };
        frame(rig, events, open, |ui| {
            ui.automation_editor(AUTOMATION_AREA, &view, state)
        })
        .0
    }
}

#[test]
fn a_dialog_that_opens_cancels_an_automation_point_drag() {
    let mut editor = Automation::new();
    let canvas = automation_layout(AUTOMATION_AREA).canvas;
    let from = automation_point(canvas, AUTOMATION_VIEWPORT, 1_920, 0.5);
    let to = at(from.x, from.y - 30.0);
    editor.frame(&[moved(from)], false);
    let mut held = editor.frame(&[down(from)], false);
    held.extend(editor.frame(&[moved(to)], false));
    assert!(
        held.iter().any(|action| matches!(
            action,
            AutomationAction::Move {
                point: 1,
                origin: 1_920,
                phase: DragPhase::Begin,
                ..
            }
        )),
        "{held:?}"
    );
    editor.frame(&[], true);
    assert!(editor.rig.ui.is_dragging() && editor.rig.ui.needs_frame());
    let far = beyond(to);
    let cancelled = editor.frame(&[moved(far), up(far)], true);
    assert!(
        matches!(
            cancelled.as_slice(),
            [AutomationAction::Move {
                point: 1,
                origin: 1_920,
                phase: DragPhase::Cancel,
                ..
            }]
        ),
        "{cancelled:?}"
    );
    assert!(!editor.rig.ui.is_dragging() && !editor.rig.ui.needs_frame());
    let mut later = editor.frame(&[moved(to), up(to)], true);
    later.extend(editor.frame(&[], true));
    assert!(later.is_empty(), "{later:?}");
    editor.frame(&[], false);
    editor.frame(&[], false);
    let empty = at(from.x + 200.0, from.y - 40.0);
    editor.frame(&[moved(empty)], false);
    let mut clicked = editor.frame(&[down(empty)], false);
    clicked.extend(editor.frame(&[up(empty)], false));
    assert!(
        matches!(clicked.as_slice(), [AutomationAction::Add { .. }]),
        "{clicked:?}"
    );
}
