mod compile_common;
mod instrument_common;
mod live_table_common;

use instrument_common::{add_notes, bits, note_clip, off, on, pedal, silent, table_of};
use live_table_common::{
    arm, inert, peak, rig, swap, swap_table, Act, Cut, Kind, Note, Rig, Run, KINDS, RATE,
};
use purloom_core::{Command, Tick};
use purloom_engine::{Engine, EngineConfig, LiveEvent, PlanBus, RenderPlan};

const AT: usize = 3_000;
const FRAMES: usize = 32_000;
const RELEASE: usize = 9_600;

const A: Note = (1, 0, 12_000, 60);
const B: Note = (2, 15_000, 18_000, 64);

fn play(
    plan: RenderPlan,
    cut: Cut,
    acts: Vec<(usize, Act<'_>)>,
    script: &[(usize, LiveEvent)],
) -> Run {
    live_table_common::play(plan, cut, FRAMES, acts, script)
}

const CUTS: [Cut; 3] = [Cut::Fixed(7), Cut::Fixed(64), Cut::Seeded(0x5eed_0002)];

fn same_as_fresh(rig: &Rig, before: &[Note], after: &[Note], oracle: &[Note]) {
    same_as_fresh_with(&CUTS, AT, rig, before, after, oracle);
}

fn same_as_fresh_with(
    cuts: &[Cut],
    at: usize,
    rig: &Rig,
    before: &[Note],
    after: &[Note],
    oracle: &[Note],
) {
    for kind in KINDS {
        for &cut in cuts {
            let swapped = play(
                rig.plan(before),
                cut,
                vec![(at, swap(kind, rig, after))],
                &[],
            );
            let fresh = play(rig.plan(oracle), cut, vec![(at, inert())], &[]);
            assert_eq!(swapped.stats.stale_bus_swaps, 0);
            assert_eq!(bits(&swapped.out), bits(&fresh.out), "{kind:?}");
        }
    }
}

#[test]
fn deleting_a_sounding_note_ends_it_at_the_swap_frame_and_leaves_no_hung_note() {
    let rig = rig(4.0);
    same_as_fresh(&rig, &[A, B], &[B], &[(1, 0, AT as i64, 60), B]);
    let long = (1, 0, 30_000, 60);
    for kind in KINDS {
        let acts = vec![(AT, swap(kind, &rig, &[]))];
        let run = play(rig.plan(&[long]), Cut::Fixed(64), acts, &[]);
        let held = peak(&run.out[(AT - 480) * 2..AT * 2]);
        let decayed = peak(&run.out[(AT + 4_800) * 2..(AT + 5_280) * 2]);
        assert!(held > 0.3 && decayed < 0.05 * held, "{kind:?}");
        let tail = &run.out[(AT + 2 * RELEASE + 128) * 2..];
        assert!(tail.iter().all(|sample| sample.to_bits() == 0), "{kind:?}");
    }
}

#[test]
fn shortening_a_note_moves_its_release_to_the_new_end() {
    let rig = rig(4.0);
    let ahead = [(1, 0, 6_000, 60), B];
    same_as_fresh(&rig, &[A, B], &ahead, &ahead);
    let behind = [(1, 0, 1_500, 60), B];
    same_as_fresh(&rig, &[A, B], &behind, &[(1, 0, AT as i64, 60), B]);
}

#[test]
fn extending_a_note_or_retuning_it_keeps_the_voice_sounding() {
    let rig = rig(4.0);
    let longer = [(1, 0, 16_500, 60), B];
    same_as_fresh(&rig, &[A, B], &longer, &longer);
    let retuned = [(1, 0, 12_000, 67), B];
    same_as_fresh(&rig, &[A, B], &retuned, &[A, B]);
}

#[test]
fn a_silent_note_that_an_edit_puts_under_the_playhead_stays_silent() {
    let rig = rig(4.0);
    let added = [A, B, (7, 1_000, 9_000, 72)];
    same_as_fresh(&rig, &[A, B], &added, &[A, B]);
}

#[test]
fn moving_a_started_note_ahead_releases_it_and_plays_it_again_from_the_new_start() {
    let rig = rig(4.0);
    let later = [(1, 4_500, 13_500, 60), B];
    let oracle = [(1, 0, AT as i64, 60), (3, 4_500, 13_500, 60), B];
    same_as_fresh(&rig, &[A, B], &later, &oracle);
    let at_the_swap = [(1, AT as i64, 13_500, 60), B];
    let oracle = [(1, 0, AT as i64, 60), (3, AT as i64, 13_500, 60), B];
    same_as_fresh(&rig, &[A, B], &at_the_swap, &oracle);
    let overlapping = [(1, 1_500, 13_500, 60), B];
    same_as_fresh(&rig, &[A, B], &overlapping, &[(1, 0, 13_500, 60), B]);
}

#[test]
fn the_frame_a_note_ends_at_decides_exactly_whether_the_swap_releases_it() {
    let rig = rig(4.0);
    let at = AT as i64;
    for (new_end, fresh_end) in [(at - 1, at), (at, at), (at + 1, at + 1)] {
        let edited = [(1, 0, new_end, 60), B];
        same_as_fresh(&rig, &[A, B], &edited, &[(1, 0, fresh_end, 60), B]);
    }
}

#[test]
fn the_frame_a_moved_note_starts_at_decides_exactly_whether_the_swap_restarts_it() {
    let rig = rig(4.0);
    let at = AT as i64;
    same_as_fresh(&rig, &[A, B], &[(1, at - 1, 12_000, 60), B], &[A, B]);
    for start in [at, at + 1] {
        let oracle = [(1, 0, at, 60), (3, start, 12_000, 60), B];
        same_as_fresh(&rig, &[A, B], &[(1, start, 12_000, 60), B], &oracle);
    }
}

#[test]
fn the_notes_an_edit_did_not_touch_keep_sounding_bit_for_bit() {
    let rig = rig(4.0);
    let chord = [
        (4, 0, 12_000, 60),
        (5, 0, 12_000, 64),
        (6, 0, 12_000, 67),
        B,
    ];
    let edited = [(4, 0, 12_000, 60), (6, 0, 12_000, 67), B];
    let oracle = [
        (4, 0, 12_000, 60),
        (5, 0, AT as i64, 64),
        (6, 0, 12_000, 67),
        B,
    ];
    same_as_fresh(&rig, &chord, &edited, &oracle);
}

#[test]
fn single_frame_blocks_end_a_deleted_note_at_the_swap_frame_for_every_swap_kind() {
    let rig = rig(4.0);
    let oracle = [(1, 0, AT as i64, 60), B];
    same_as_fresh_with(&[Cut::Fixed(1)], AT, &rig, &[A, B], &[B], &oracle);
}

#[test]
fn a_note_already_in_its_release_is_left_alone() {
    let rig = rig(4.0);
    let short = (1, 0, 2_000, 60);
    for kind in KINDS {
        let acts = vec![(AT, swap(kind, &rig, &[B]))];
        let swapped = play(rig.plan(&[short, B]), Cut::Fixed(64), acts, &[]);
        let acts = vec![(AT, inert())];
        let steady = play(rig.plan(&[short, B]), Cut::Fixed(64), acts, &[]);
        assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?}");
    }
}

fn stopped_around(edit: Act<'_>) -> Vec<(usize, Act<'_>)> {
    let stop: Act<'_> = Box::new(|engine| engine.stop().unwrap());
    let resume: Act<'_> = Box::new(|engine| engine.play().unwrap());
    vec![(AT, stop), (AT + 500, edit), (AT + 1_000, resume)]
}

#[test]
fn an_edit_made_while_the_engine_is_stopped_is_heard_after_the_resume() {
    let rig = rig(4.0);
    let moved = (1, AT as i64 + 1_500, 13_500, 60);
    let oracle = [A, (3, AT as i64 + 1_500, 13_500, 60), B];
    for kind in KINDS {
        let acts = stopped_around(swap(kind, &rig, &[moved, B]));
        let swapped = play(rig.plan(&[A, B]), Cut::Fixed(64), acts, &[]);
        let fresh = play(
            rig.plan(&oracle),
            Cut::Fixed(64),
            stopped_around(inert()),
            &[],
        );
        let unedited = play(
            rig.plan(&[A, B]),
            Cut::Fixed(64),
            stopped_around(inert()),
            &[],
        );
        assert_eq!(bits(&swapped.out), bits(&fresh.out), "{kind:?}");
        assert_ne!(bits(&swapped.out), bits(&unedited.out), "{kind:?}");
    }
}

#[test]
fn a_live_key_held_across_the_swap_is_not_released_by_the_rule() {
    let rig = rig(4.0);
    let script = [on(1_000, 72), off(9_000, 72)];
    for kind in KINDS {
        let acts = vec![(0, arm(rig.id())), (AT, swap(kind, &rig, &[B]))];
        let swapped = play(rig.plan(&[A, B]), Cut::Fixed(64), acts, &script);
        let acts = vec![(0, arm(rig.id())), (AT, inert())];
        let oracle = rig.plan(&[(1, 0, AT as i64, 60), B]);
        let steady = play(oracle, Cut::Fixed(64), acts, &script);
        assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?}");
        assert!(peak(&swapped.out[4_000 * 2..8_000 * 2]) > 0.3);
    }
}

const MARK: usize = 3_328;

fn swapped_and_steady(
    kind: Kind,
    rig: &Rig,
    notes: &[Note],
    script: &[(usize, LiveEvent)],
) -> [Run; 2] {
    let acts = vec![(0, arm(rig.id())), (MARK, swap(kind, rig, notes))];
    let swapped = play(rig.plan(notes), Cut::Fixed(64), acts, script);
    let acts = vec![(0, arm(rig.id())), (MARK, inert())];
    [swapped, play(rig.plan(notes), Cut::Fixed(64), acts, script)]
}

#[test]
fn a_live_note_on_and_off_of_one_callback_still_ends_after_a_bus_swap() {
    let rig = rig(4.0);
    let script = [on(MARK - 1, 72), off(MARK - 1, 72)];
    for kind in KINDS {
        let [swapped, steady] = swapped_and_steady(kind, &rig, &[], &script);
        assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?}");
        assert_eq!(swapped.stats.staged_lost, 0);
        let after = peak(&swapped.out[MARK * 2..(MARK + 600) * 2]);
        assert!(after > 0.0 && after < 0.01, "{kind:?} {after}");
        let tail = &swapped.out[(MARK + 2 * RELEASE + 128) * 2..];
        assert!(tail.iter().all(|sample| sample.to_bits() == 0), "{kind:?}");
    }
}

fn two_quick_keys() -> [(usize, LiveEvent); 4] {
    [
        on(MARK - 1, 72),
        off(MARK - 1, 72),
        on(MARK - 1, 76),
        off(MARK - 1, 76),
    ]
}

#[test]
fn staged_events_the_new_bus_cannot_hold_are_counted() {
    let rig = rig(4.0);
    let script = two_quick_keys();
    let bare = PlanBus::new(rig.id(), Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
    let swap: Act<'_> = Box::new(move |engine| engine.swap_bus(RATE, bare).unwrap());
    let acts = vec![(0, arm(rig.id())), (MARK, swap)];
    let run = play(rig.plan(&[]), Cut::Fixed(64), acts, &script);
    assert_eq!(run.stats.staged_lost, 2);
    assert_eq!(run.stats.stale_bus_swaps, 0);
}

#[test]
fn staged_events_a_replacement_plan_cannot_hold_are_counted() {
    let rig = rig(4.0);
    let script = two_quick_keys();
    let bare = PlanBus::new(rig.id(), Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
    let plan = RenderPlan::empty().with_buses(RATE, vec![bare]).unwrap();
    let swap: Act<'_> = Box::new(move |engine| engine.swap_plan(plan).unwrap());
    let acts = vec![(0, arm(rig.id())), (MARK, swap)];
    let run = play(rig.plan(&[]), Cut::Fixed(64), acts, &script);
    assert_eq!(run.stats.staged_lost, 2);
    assert_eq!(run.stats.stale_bus_swaps, 0);
}

#[test]
fn an_armed_bus_keeps_taking_live_notes_after_every_swap_kind() {
    let rig = rig(4.0);
    let script = [
        on(5_000, 72),
        off(9_000, 72),
        on(9_500, 76),
        off(12_000, 76),
    ];
    for kind in KINDS {
        let [swapped, steady] = swapped_and_steady(kind, &rig, &[A, B], &script);
        assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?}");
        assert!(peak(&swapped.out[6_000 * 2..8_000 * 2]) > 0.3);
    }
}

#[test]
fn a_swap_while_the_pedal_is_down_keeps_the_pedal() {
    let rig = rig(4.0);
    let script = [
        pedal(1_000, true),
        on(1_500, 72),
        off(2_500, 72),
        pedal(8_000, false),
    ];
    for kind in KINDS {
        let [swapped, steady] = swapped_and_steady(kind, &rig, &[], &script);
        assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?}");
        assert!(peak(&swapped.out[5_000 * 2..7_000 * 2]) > 0.3);
        let tail = &swapped.out[(8_000 + 2 * RELEASE + 128) * 2..];
        assert!(tail.iter().all(|sample| sample.to_bits() == 0), "{kind:?}");
    }
}

#[test]
fn a_clip_note_the_swap_ends_while_the_pedal_is_down_rings_until_the_pedal_comes_up() {
    let rig = rig(4.0);
    let script = [pedal(1_000, true), pedal(8_000, false)];
    for kind in KINDS {
        let acts = vec![(0, arm(rig.id())), (AT, swap(kind, &rig, &[]))];
        let swapped = play(rig.plan(&[A]), Cut::Fixed(64), acts, &script);
        let acts = vec![(0, arm(rig.id())), (AT, inert())];
        let oracle = rig.plan(&[(1, 0, AT as i64, 60)]);
        let fresh = play(oracle, Cut::Fixed(64), acts, &script);
        assert_eq!(bits(&swapped.out), bits(&fresh.out), "{kind:?}");
        assert!(peak(&swapped.out[6_000 * 2..7_900 * 2]) > 0.3, "{kind:?}");
        let tail = &swapped.out[(8_000 + 2 * RELEASE + 128) * 2..];
        assert!(tail.iter().all(|sample| sample.to_bits() == 0), "{kind:?}");
    }
}

#[test]
fn a_pedal_staged_before_the_swap_holds_the_note_the_swap_ends() {
    let rig = rig(4.0);
    let long = (1, 0, 30_000, 60);
    for kind in KINDS {
        let plan = rig.plan(&[long]);
        let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
        engine.arm(Some(rig.id())).unwrap();
        engine.play().unwrap();
        let mut run = |frames: usize, script: &[(usize, LiveEvent)]| {
            let mut out = vec![0.0; 2 * frames];
            processor.process_with(&mut out, script);
            out
        };
        let before = peak(&run(AT, &[])[(AT - 480) * 2..]);
        assert!(before > 0.3, "{kind:?}");
        run(64, &[pedal(64, true)]);
        swap(kind, &rig, &[])(&mut engine);
        let held = run(6_000, &[]);
        assert!(peak(&held[4_800 * 2..5_280 * 2]) > 0.5 * before, "{kind:?}");
        run(2 * RELEASE + 128, &[pedal(0, false)]);
        assert!(silent(&run(1_000, &[])), "{kind:?}");
    }
}

#[test]
fn a_deleted_note_that_waits_for_a_voice_is_cancelled() {
    let rig = rig(1.0);
    let (first, second) = ((1, 0, 12_000, 60), (2, 1_000, 6_000, 64));
    let oracle = [first, (2, 1_000, 1_032, 64)];
    same_as_fresh_with(
        &[Cut::Fixed(64)],
        1_032,
        &rig,
        &[first, second],
        &[first],
        &oracle,
    );
}

#[test]
fn a_seek_after_the_swap_plays_like_a_fresh_plan_of_the_new_table() {
    let rig = rig(4.0);
    let (moved, seek_at, to) = ((2, 9_000, 11_000, 64), 14_000, 2_000);
    let seek = || -> Act<'static> { Box::new(move |engine| engine.seek(to).unwrap()) };
    for kind in KINDS {
        let acts = vec![(AT, swap(kind, &rig, &[moved])), (seek_at, seek())];
        let swapped = play(rig.plan(&[A]), Cut::Fixed(64), acts, &[]);
        let fresh = play(rig.plan(&[moved]), Cut::Fixed(64), vec![(0, seek())], &[]);
        let (from, until) = (24_000, FRAMES);
        let heard = &swapped.out[from * 2..until * 2];
        let wanted = &fresh.out[(from - seek_at) * 2..(until - seek_at) * 2];
        assert!(peak(heard) > 0.05);
        assert_eq!(bits(heard), bits(wanted), "{kind:?}");
    }
}

#[test]
fn moving_a_note_clip_of_the_project_releases_the_sounding_note_and_plays_it_again() {
    let mut rig = rig(4.0);
    let clip = note_clip(&mut rig.studio, rig.track, 0, 1_920);
    let id = add_notes(&mut rig.studio, clip, &[(0, 480, 60, 100)])[0].0;
    let before = table_of(&rig.studio.project, rig.track, RATE);
    assert_eq!(before.offs.as_ref(), [(id, 12_000)]);
    rig.studio.run(Command::MoveNoteClip {
        id: clip,
        start: Tick(240),
    });
    let after = table_of(&rig.studio.project, rig.track, RATE);
    assert_eq!(after.offs.as_ref(), [(id, 18_000)]);
    let oracle = [(id, 0, AT as i64, 60), (id + 100, 6_000, 18_000, 60)];
    for kind in KINDS {
        let acts = vec![(AT, swap_table(kind, &rig, after.clone()))];
        let swapped = play(rig.plan_of(before.clone()), Cut::Fixed(64), acts, &[]);
        let fresh = play(rig.plan(&oracle), Cut::Fixed(64), vec![(AT, inert())], &[]);
        assert_eq!(bits(&swapped.out), bits(&fresh.out), "{kind:?}");
        assert!(peak(&swapped.out[7_000 * 2..8_000 * 2]) > 0.3);
    }
}
