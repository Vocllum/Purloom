mod editor_common;
mod workbench_common;

use editor_common::{clip_at, project, scene, Rig, CTRL, NONE, SHIFT};
use purloom_app::{open_workbench, Workbench};
use purloom_core::ClipId;
use purloom_gfx::{Point, Rect};
use purloom_ui::views::DragPhase::{Begin, Cancel, End, Update};
use purloom_ui::{Event, TextSystem, Ui};
use workbench_common::Scratch;

fn ghosts(rig: &Rig) -> Vec<(usize, i64, i64, bool)> {
    let ghosts = rig.view().ghosts;
    ghosts
        .iter()
        .map(|g| (g.track, g.start, g.end, g.copy))
        .collect()
}

fn dimmed(rig: &Rig) -> Vec<u64> {
    let clips = rig.view().clips;
    let mut ids: Vec<u64> = clips.iter().filter(|c| c.dimmed).map(|c| c.id).collect();
    ids.sort_unstable();
    ids
}

fn idle(rig: &Rig) -> bool {
    let view = rig.view();
    view.ghosts.is_empty() && view.guide.is_none() && dimmed(rig).is_empty()
}

#[test]
fn ghosts_dimming_and_the_guide_exist_exactly_while_a_move_runs() {
    let (mut rig, [c1, c2, ..]) = scene();
    rig.ctx.viewport.scale = 0.05;
    assert!(idle(&rig));
    rig.drag(c1, Begin, (100.0, 0), NONE);
    assert_eq!(ghosts(&rig), [(0, 1_065, 2_025, false)]);
    assert_eq!((rig.view().guide, dimmed(&rig)), (Some(1_065), vec![c1.0]));
    rig.drag(c1, Update, (100.0, 0), CTRL);
    assert_eq!(ghosts(&rig), [(0, 1_065, 2_025, true)]);
    assert!(dimmed(&rig).is_empty());
    rig.drag(c1, Update, (300.0, 1), NONE);
    assert_eq!(
        (ghosts(&rig), rig.view().guide),
        (vec![(1, 1_260, 2_220, false)], Some(1_260))
    );
    assert!(rig.drag(c1, End, (300.0, 1), NONE).changed && idle(&rig));
    assert_eq!(rig.place(c1), (1, 1_260, 2_220));

    rig.click(c1, NONE);
    rig.click(c2, SHIFT);
    rig.drag(c2, Begin, (45.0, 0), NONE);
    assert_eq!(
        ghosts(&rig),
        [(1, 1_305, 2_265, false), (0, 3_885, 4_845, false)]
    );
    assert_eq!(
        (rig.view().guide, dimmed(&rig)),
        (Some(3_885), vec![c1.0, c2.0])
    );
    rig.drag(c2, Cancel, (45.0, 0), NONE);
    assert!(idle(&rig));

    let view = rig.view();
    let mut chosen: Vec<u64> = view
        .clips
        .iter()
        .filter(|c| c.selected)
        .map(|c| c.id)
        .collect();
    chosen.sort_unstable();
    assert_eq!((chosen, view.play_start), (vec![c1.0, c2.0], 1_260));
    assert!(view.tracks.iter().all(|t| !t.selected));
    rig.editor.select_track(rig.project.tracks()[1].id);
    let view = rig.view();
    let tracks: Vec<bool> = view.tracks.iter().map(|t| t.selected).collect();
    assert!(tracks == [false, true, false] && view.clips.iter().all(|c| !c.selected));
}

fn crowded() -> (Rig, ClipId) {
    let (mut p, asset, tracks) = project(48_000, 5_000_000, 8);
    let mut probe = None;
    for (row, track) in tracks.iter().enumerate() {
        for k in 0..2_500_i64 {
            let at = [k * 1_000 + 7 * row as i64, 0, 12_500];
            let id = clip_at(&mut p, *track, asset, at);
            probe = probe.or((row == 0 && k == 1_000).then_some(id));
        }
    }
    let mut rig = Rig::new(p);
    rig.editor.snap.to_edges = true;
    rig.ctx.viewport.left = 999_800.0;
    (rig, probe.unwrap())
}

#[test]
fn a_drag_among_twenty_thousand_clips_asks_the_index_only_near_the_target() {
    let (mut rig, probe) = crowded();
    assert_eq!(rig.project.clips().len(), 20_000);
    let before = rig.project.index_stats();
    assert!(rig.whole_drag(probe, (1_022.0, 0), NONE).changed);
    let used = rig.project.index_stats().since(before);
    assert_eq!(rig.place(probe).1, 1_001_021);
    assert_eq!(used.queries, 3 * 8);
    assert!(used.visits < 1_000, "{} node visits", used.visits);

    let (mut rig, probe) = crowded();
    rig.editor.snap.to_edges = false;
    let before = rig.project.index_stats();
    rig.whole_drag(probe, (1_022.0, 0), NONE);
    assert_eq!(rig.project.index_stats().since(before).queries, 0);
    assert_eq!(rig.place(probe).1, 1_001_025);
}

fn frame(ui: &mut Ui, workbench: &mut Workbench, events: &[Event]) -> Vec<(u64, Rect)> {
    ui.begin_frame(1_440, 800, 0.0, events);
    let output = workbench.draw(ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), events);
    let _ = ui.end_frame();
    output.clips
}

#[test]
fn the_workbench_draw_loop_turns_pointer_events_into_selection_and_one_undo_step() {
    let scratch = Scratch::sample("editor-draw");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let mut ui = Ui::new(TextSystem::bundled());
    frame(&mut ui, &mut workbench, &[]);
    let clips = frame(&mut ui, &mut workbench, &[]);
    let (id, rect) = *clips.iter().find(|(_, rect)| rect.width >= 24.0).unwrap();
    let (at, clip) = (rect.center(), ClipId(id));
    let start = workbench.project().clips()[&clip].start.0;
    let press = Event::PointerPressed {
        at,
        modifiers: Default::default(),
    };
    frame(&mut ui, &mut workbench, &[Event::PointerMoved(at)]);
    frame(&mut ui, &mut workbench, &[press.clone()]);
    frame(&mut ui, &mut workbench, &[Event::PointerReleased { at }]);
    assert_eq!(workbench.editor().selection().clips.len(), 1);
    assert_eq!(workbench.editor().play_start().0, start);
    assert_eq!(workbench.history().undo_len(), 0);

    let to = Point::new(at.x + 40.0, at.y);
    frame(&mut ui, &mut workbench, &[press]);
    frame(&mut ui, &mut workbench, &[Event::PointerMoved(to)]);
    assert_eq!(workbench.history().undo_len(), 0);
    let release = Event::PointerReleased { at: to };
    frame(&mut ui, &mut workbench, &[release]);
    assert_eq!(workbench.history().undo_len(), 1);
    let moved = workbench.project().clips()[&clip].start.0;
    let target = start + (40.0 / workbench.view_state().viewport.scale).round() as i64;
    assert_eq!(moved, (target + 240).div_euclid(480) * 480);
    assert!(workbench.undo().changed && workbench.project().clips()[&clip].start.0 == start);
    assert!(workbench.redo().changed && workbench.project().clips()[&clip].start.0 == moved);
    assert!(!workbench.redo().changed);
    workbench.set_play_start(1_500.4);
    assert_eq!(workbench.editor().play_start().0, 1_500);
}
