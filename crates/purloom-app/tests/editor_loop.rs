mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::*;
use keys_common::*;
use purloom_app::AppAction as A;
use purloom_core::{Command, LoopRange, Tick, MAX_TIME};
use purloom_ui::timeline::GridMode;
use purloom_ui::views::{ClipEdge, DragPhase as Phase, LoopGrab as Grab};

type Span = Option<(i64, i64)>;
type Case = (Grab, (f64, f64), u8, i64, (i64, i64));

const TOP: i64 = 9_007_199_254_740_990;
const SNAP_OFF: u8 = 1;
const EDGES: u8 = 2;
const HELD: u8 = 4;

fn ranged(start: i64, end: i64, step: i64, flags: u8) -> Rig {
    let mut rig = scene().0;
    let range = LoopRange {
        start: Tick(start),
        end: Tick(end),
    };
    rig.commit(Command::SetLoopRange(Some(range)));
    rig.ctx.grid = GridMode {
        adaptive: false,
        step,
    };
    rig.editor.snap.enabled = flags & SNAP_OFF == 0;
    rig.editor.snap.to_edges = flags & EDGES != 0;
    rig
}

fn range(rig: &Rig) -> Span {
    rig.project.loop_range().map(|r| (r.start.0, r.end.0))
}

fn preview(rig: &Rig) -> Span {
    rig.view().loop_preview
}

fn gesture(rig: &mut Rig, grab: Grab, ticks: (f64, f64), flags: u8) -> (Span, Span) {
    let held = if flags & HELD != 0 { SHIFT } else { NONE };
    rig.act(pull(grab, Phase::Begin, ticks, held));
    rig.act(pull(grab, Phase::Update, ticks, held));
    let shown = preview(rig);
    rig.act(pull(grab, Phase::End, ticks, held));
    (shown, range(rig))
}

#[test]
fn every_grab_follows_the_snapped_pointer_keeps_its_limits_and_commits_one_step() {
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    let (top, edge) = ((MAX_TIME - 300, MAX_TIME), (150, 450));
    use Grab::{End, Move, New, Start};
    #[rustfmt::skip]
    let cases: [Case; 32] = [
        (New, (100.0, 300.0), 0, 15, (105, 300)), (New, (300.0, 100.0), 0, 15, (105, 300)),
        (New, (100.0, 100.0), 0, 15, (105, 120)), (New, (100.0, 106.0), 0, 15, (105, 120)),
        (New, (0.0, 0.0), 0, 15, (0, 15)), (New, (97.0, 150.0), 0, 15, (90, 150)),
        (New, (100.0, 100.0), SNAP_OFF, 15, (100, 115)),
        (New, (100.0, 301.0), SNAP_OFF | HELD, 15, (105, 300)),
        (New, (950.0, 950.0), 0, 400, (800, 1_200)), (New, (950.0, 1_190.0), 0, 400, (800, 1_200)),
        (New, (950.0, 1_190.0), EDGES, 400, (960, 1_360)),
        (Move, (300.0, 340.0), 0, 15, (195, 495)), (Move, (300.0, 340.0), HELD, 15, (190, 490)),
        (Move, (300.0, 300.0), 0, 15, edge), (Move, (300.0, -700.0), 0, 15, (0, 300)),
        (Move, (300.0, 1e30), 0, 15, top), (Move, (300.0, inf), HELD, 15, top),
        (Move, (nan, 100.0), 0, 15, (255, 555)), (Move, (10.0, 13.0), SNAP_OFF, 15, (153, 453)),
        (Start, (155.0, 200.0), 0, 15, (195, 450)), (Start, (155.0, 500.0), 0, 15, (435, 450)),
        (Start, (155.0, -50.0), 0, 15, (0, 450)), (Start, (155.0, nan), 0, 15, (0, 450)),
        (Start, (155.0, 203.0), SNAP_OFF, 15, (203, 450)),
        (Start, (155.0, 333.0), HELD, 15, (333, 450)), (End, (155.0, 300.0), 0, 15, (150, 300)),
        (End, (155.0, 100.0), 0, 15, (150, 165)), (End, (155.0, 1e300), 0, 15, (150, TOP)),
        (End, (155.0, -inf), 0, 15, (150, 165)),
        (End, (155.0, 1e300), SNAP_OFF, 15, (150, MAX_TIME)),
        (End, (155.0, 333.0), HELD, 15, (150, 333)),
        (New, (1e30, 1e30), 0, 15, (MAX_TIME - 15, MAX_TIME)),
    ];
    for (grab, ticks, flags, step, want) in cases {
        let mut rig = ranged(150, 450, step, flags);
        let steps = rig.undo_len();
        let (shown, done) = gesture(&mut rig, grab, ticks, flags);
        assert_eq!(
            (shown, done),
            (Some(want), Some(want)),
            "{grab:?} {ticks:?} {flags}"
        );
        assert_eq!(preview(&rig), None);
        assert_eq!(rig.undo_len() - steps, usize::from(want != edge));
    }
    let mut rig = scene().0;
    assert_eq!(preview(&rig), None);
    rig.act(pull(Grab::New, Phase::Begin, (100.0, 100.0), NONE));
    assert_eq!(preview(&rig), Some((105, 120)));
    assert_eq!(range(&rig), None);
    assert_eq!(rig.undo_len(), 0);
    rig.act(pull(Grab::New, Phase::End, (100.0, 300.0), NONE));
    assert!(rig.undo().changed && range(&rig).is_none());
    assert!(rig.redo().changed && range(&rig) == Some((105, 300)));
}

#[test]
fn the_preview_follows_the_pointer_through_every_update_and_a_range_that_cannot_fit_opens_none() {
    let mut rig = ranged(150, 450, 15, 0);
    let steps = rig.undo_len();
    let at = |rig: &mut Rig, grab, phase, to: f64| rig.act(pull(grab, phase, (300.0, to), NONE));
    at(&mut rig, Grab::Move, Phase::Begin, 300.0);
    for (to, want) in [(360.0, (210, 510)), (330.0, (180, 480)), (200.0, (45, 345))] {
        at(&mut rig, Grab::Move, Phase::Update, to);
        assert_eq!(preview(&rig), Some(want), "{to}");
    }
    at(&mut rig, Grab::Move, Phase::Cancel, 200.0);
    assert!(preview(&rig).is_none() && range(&rig) == Some((150, 450)) && rig.undo_len() == steps);
    at(&mut rig, Grab::Move, Phase::Begin, 300.0);
    at(&mut rig, Grab::Move, Phase::Update, 345.0);
    at(&mut rig, Grab::Move, Phase::Update, 315.0);
    at(&mut rig, Grab::Move, Phase::End, 345.0);
    assert!(range(&rig) == Some((195, 495)) && rig.undo_len() == steps + 1);
    let open = |rig: &mut Rig, phase, to: f64| rig.act(pull(Grab::New, phase, (100.0, to), NONE));
    open(&mut rig, Phase::Begin, 100.0);
    for (to, want) in [(300.0, (105, 300)), (40.0, (45, 105)), (100.0, (105, 120))] {
        open(&mut rig, Phase::Update, to);
        assert_eq!(preview(&rig), Some(want), "{to}");
    }
    open(&mut rig, Phase::End, 40.0);
    assert!(range(&rig) == Some((45, 105)) && rig.undo_len() == steps + 2);
    let mut rig = ranged(150, 450, i64::MAX, 0);
    let (before, steps) = (range(&rig), rig.undo_len());
    for phase in [Phase::Begin, Phase::Update, Phase::End] {
        rig.act(pull(Grab::New, phase, (100.0, 300.0), NONE));
        assert!(preview(&rig).is_none() && range(&rig) == before && rig.undo_len() == steps);
    }
}

#[test]
fn unchanged_ranges_stray_phases_cancel_and_escape_make_no_step() {
    let mut rig = ranged(150, 450, 15, 0);
    let held = |rig: &mut Rig, grab, phase, ticks| rig.act(pull(grab, phase, ticks, NONE));
    assert!(gesture(&mut rig, Grab::New, (150.0, 450.0), 0).1.is_some() && rig.undo_len() == 1);
    for phase in [Phase::Update, Phase::End, Phase::Cancel] {
        assert!(!held(&mut rig, Grab::New, phase, (10.0, 90.0)).changed && preview(&rig).is_none());
    }
    let before = world(&rig.project);
    held(&mut rig, Grab::Move, Phase::Begin, (300.0, 330.0));
    held(&mut rig, Grab::End, Phase::Update, (300.0, 600.0));
    assert!(!held(&mut rig, Grab::End, Phase::End, (300.0, 600.0)).changed);
    held(&mut rig, Grab::Start, Phase::Cancel, (300.0, 600.0));
    assert_eq!(preview(&rig), Some((180, 480)));
    let refused = rig.undo();
    assert!(!refused.changed && refused.message.is_some());
    held(&mut rig, Grab::Move, Phase::Cancel, (300.0, 600.0));
    assert!(preview(&rig).is_none() && world(&rig.project) == before && rig.undo_len() == 1);
    held(&mut rig, Grab::Start, Phase::Begin, (150.0, 200.0));
    assert!(preview(&rig).is_some() && !rig.perform(A::Escape).changed && preview(&rig).is_none());
    assert!(rig.undo().changed && range(&rig).is_none());
}

#[test]
fn without_a_range_the_move_and_handle_grabs_open_nothing_and_clip_gestures_replace_loops() {
    let mut rig = scene().0;
    for grab in [Grab::Move, Grab::Start, Grab::End] {
        assert_eq!(gesture(&mut rig, grab, (10.0, 90.0), 0), (None, None));
    }
    assert_eq!(rig.undo_len(), 0);
    let (mut rig, [c0, ..]) = scene();
    rig.act(pull(Grab::New, Phase::Begin, (100.0, 300.0), NONE));
    rig.drag(c0, Phase::Begin, (300.0, 0), NONE);
    assert!(preview(&rig).is_none() && !rig.view().ghosts.is_empty());
    rig.act(pull(Grab::New, Phase::Begin, (100.0, 300.0), NONE));
    assert!(preview(&rig).is_some() && rig.view().ghosts.is_empty());
    rig.trim(c0, ClipEdge::End, Phase::Begin, 1_500.0);
    assert!(preview(&rig).is_none() && !rig.view().ghosts.is_empty());
    assert!(rig.trim(c0, ClipEdge::End, Phase::End, 1_500.0).changed);
}

#[test]
fn the_loop_switch_is_editor_state_and_the_view_shows_it_and_the_range() {
    let mut rig = ranged(150, 450, 15, 0);
    let (before, steps) = (world(&rig.project), rig.undo_len());
    assert!(!rig.editor.loop_enabled() && !rig.view().loop_enabled);
    let applied = rig.perform(A::ToggleLoop);
    assert!(!applied.changed && applied.deferred.is_none() && rig.view().loop_enabled);
    assert!(rig.editor.snap.enabled);
    assert!(!rig.perform(A::ToggleSnap).changed);
    assert!(!rig.editor.snap.enabled);
    assert_eq!(rig.view().loop_range, Some((150, 450)));
    rig.perform(A::ToggleLoop);
    assert!(!rig.view().loop_enabled && world(&rig.project) == before && rig.undo_len() == steps);
}
