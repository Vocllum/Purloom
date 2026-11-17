mod compile_common;
mod instrument_common;
mod live_table_common;

use compile_common::{SplitMix, Studio};
use instrument_common::{bits, filtered_synth, gate_events, pedal, sorted};
use live_table_common::{
    inert, peak, rig, swap, swap_table, table, Act, Cut, Kind, Note, Rig, Run, KINDS, RATE,
};
use purloom_core::NoteId;
use purloom_engine::{
    Engine, EngineConfig, EventTable, LiveEvent, PlanNoteEvent, RenderPlan, EVENT_CAP_GLOBAL,
};

const AT: usize = 3_000;
const FRAMES: usize = 32_000;
const RELEASE: usize = 9_600;

const A: Note = (1, 0, 12_000, 60);
const B: Note = (2, 15_000, 18_000, 64);

const CUTS: [Cut; 3] = [Cut::Fixed(7), Cut::Fixed(64), Cut::Seeded(0x5eed_0002)];

fn play(
    plan: RenderPlan,
    cut: Cut,
    acts: Vec<(usize, Act<'_>)>,
    script: &[(usize, LiveEvent)],
) -> Run {
    live_table_common::play(plan, cut, FRAMES, acts, script)
}

#[test]
fn a_swap_reads_a_bounded_number_of_events_whatever_the_table_holds() {
    let rig = rig(4.0);
    let crowd = |count: u64| -> Vec<Note> {
        let notes = (0..count).map(|n| (100 + n, 10_000 + 2 * n as i64, 10_001 + 2 * n as i64, 72));
        std::iter::once((1, 0, 4_000_000, 60))
            .chain(notes)
            .collect()
    };
    for kind in KINDS {
        let mut steps = Vec::new();
        for count in [100, 3_000] {
            let notes = crowd(count);
            let acts = vec![(AT, swap(kind, &rig, &notes))];
            let swapped = play(rig.plan(&notes), Cut::Fixed(64), acts, &[]);
            let steady = play(rig.plan(&notes), Cut::Fixed(64), vec![(AT, inert())], &[]);
            assert_eq!(bits(&swapped.out), bits(&steady.out), "{kind:?} {count}");
            assert!(peak(&swapped.out[AT * 2..(AT + 480) * 2]) > 0.3);
            steps.push(swapped.stats.release_steps);
        }
        assert_eq!(steps[0], 2 * 100 + 1, "{kind:?}");
        assert_eq!(steps[1], EVENT_CAP_GLOBAL as u64, "{kind:?}");
    }
}

#[test]
fn a_note_moved_behind_more_events_than_the_scan_reads_keeps_its_voice() {
    let rig = rig(4.0);
    let at = AT as i64;
    let crowded = |start: i64, count: i64| -> EventTable {
        let fillers = (0..count).map(|n| gate(100 + n as u64, 0, at + 10 + 5 * n)[1]);
        let events = gate(1, start, 12_000).into_iter().chain(fillers);
        raw(sorted(events.collect()), vec![(1, 12_000)])
    };
    for kind in KINDS {
        let reach = EVENT_CAP_GLOBAL as i64;
        let results = [reach - 1, reach].map(|count| {
            let acts = vec![(AT, swap_table(kind, &rig, crowded(at + 4_500, count)))];
            let swapped = play(rig.plan_of(crowded(0, count)), Cut::Fixed(64), acts, &[]);
            let acts = vec![(AT, inert())];
            let steady = play(rig.plan_of(crowded(0, count)), Cut::Fixed(64), acts, &[]);
            bits(&swapped.out) == bits(&steady.out)
        });
        assert_eq!(results, [false, true], "{kind:?}");
    }
}

#[test]
fn a_note_still_inside_the_key_filter_when_an_edit_deletes_it_does_not_hang() {
    let mut studio = Studio::new();
    let track = studio.track();
    let hand = filtered_synth(&mut studio, track, 0.0, 127.0).hand;
    let rig = Rig {
        studio,
        track,
        hand,
    };
    for age in [1, 23, 24, 55, 56, 90] {
        let held = (1, (AT - age) as i64, 12_000, 60);
        let oracle = [(1, held.1, AT as i64, 60)];
        for (kind, cut) in KINDS
            .into_iter()
            .flat_map(|kind| CUTS.map(|cut| (kind, cut)))
        {
            let acts = vec![(AT, swap(kind, &rig, &[]))];
            let swapped = play(rig.plan(&[held]), cut, acts, &[]);
            let fresh = play(rig.plan(&oracle), cut, vec![(AT, inert())], &[]);
            let tail = &swapped.out[(AT + 2 * RELEASE + 128) * 2..];
            let silent = tail.iter().all(|sample| sample.to_bits() == 0);
            assert!(silent, "{kind:?} {age}");
            assert_eq!(bits(&swapped.out), bits(&fresh.out), "{kind:?} {age}");
            let acts = vec![(AT, swap(kind, &rig, &[held]))];
            let unchanged = play(rig.plan(&[held]), cut, acts, &[]);
            let steady = play(rig.plan(&[held]), cut, vec![(AT, inert())], &[]);
            assert_eq!(bits(&unchanged.out), bits(&steady.out), "{kind:?} {age}");
        }
    }
}

fn dropped_events_after(kind: Kind, flood: usize, notes: &[Note]) -> u64 {
    let rig = rig(4.0);
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), rig.plan(&[A])).unwrap();
    engine.arm(Some(rig.id())).unwrap();
    engine.play().unwrap();
    processor.process(&mut vec![0.0; 2 * AT]);
    processor.process_with(&mut vec![0.0; 2 * 64], &vec![pedal(64, false); flood]);
    swap(kind, &rig, notes)(&mut engine);
    processor.process(&mut vec![0.0; 2 * 64]);
    processor.graph_stats(rig.id()).unwrap().dropped_events
}

#[test]
fn a_note_off_the_staging_list_cannot_hold_is_counted_as_dropped() {
    let room = EVENT_CAP_GLOBAL - EVENT_CAP_GLOBAL / 8 - 1;
    for kind in KINDS {
        for (flood, lost) in [(room, 0), (room + 1, 1)] {
            let ended = dropped_events_after(kind, flood, &[]);
            let kept = dropped_events_after(kind, flood, &[A]);
            assert_eq!(ended - kept, lost, "{kind:?} {flood}");
        }
    }
}

fn gate(id: u64, on: i64, off: i64) -> [PlanNoteEvent; 2] {
    gate_events(NoteId(id), (60, 100), on, off)
}

fn raw(events: Vec<PlanNoteEvent>, offs: Vec<(u64, i64)>) -> EventTable {
    EventTable {
        events: events.into(),
        offs: offs.into(),
    }
}

#[test]
fn tables_with_frames_at_the_edge_of_the_range_decide_without_overflow() {
    let rig = rig(4.0);
    let at = AT as i64;
    let [always_on, never_off] = gate(1, i64::MIN, i64::MAX);
    let [gone_on, gone_off] = gate(1, i64::MIN, i64::MIN + 1);
    let [late_on, _] = gate(9, 10_000, 0);
    let cases = [
        (
            raw(vec![always_on, never_off], vec![(1, i64::MAX)]),
            table(&[(1, 0, i64::MAX, 60)]),
        ),
        (
            raw(vec![gone_on, gone_off], vec![(1, i64::MIN + 1)]),
            table(&[(1, 0, at, 60)]),
        ),
        (
            raw(vec![late_on], Vec::new()),
            table(&[(1, 0, at, 60), (9, 10_000, i64::MAX, 60)]),
        ),
    ];
    for (index, (hostile, oracle)) in cases.into_iter().enumerate() {
        for kind in KINDS {
            let acts = vec![(AT, swap_table(kind, &rig, hostile.clone()))];
            let swapped = play(rig.plan(&[A]), Cut::Fixed(64), acts, &[]);
            let fresh = play(
                rig.plan_of(oracle.clone()),
                Cut::Fixed(64),
                vec![(AT, inert())],
                &[],
            );
            assert_eq!(
                bits(&swapped.out),
                bits(&fresh.out),
                "{kind:?} case {index}"
            );
        }
    }
}

#[test]
fn random_hostile_tables_never_panic_and_the_output_stays_finite() {
    let rig = rig(4.0);
    let mut random = SplitMix(0x7ab1e);
    let edges = [i64::MIN, i64::MIN + 1, -1, 0, AT as i64 - 1, AT as i64];
    let edges = edges
        .into_iter()
        .chain([AT as i64 + 1, 9_000, i64::MAX - 1, i64::MAX]);
    let edges: Vec<i64> = edges.collect();
    for round in 0..24 {
        let events = (0..random.below(30))
            .map(|_| {
                let [on, off] = gate(
                    random.below(5) + 1,
                    random.pick(&edges),
                    random.pick(&edges),
                );
                if random.chance(1, 2) {
                    on
                } else {
                    off
                }
            })
            .collect();
        let offs = (0..random.below(6))
            .map(|_| (random.below(5) + 1, random.pick(&edges)))
            .collect();
        let hostile = raw(events, offs);
        for kind in KINDS {
            let acts = vec![(AT, swap_table(kind, &rig, hostile.clone()))];
            let run = play(rig.plan(&[A, B]), Cut::Fixed(64), acts, &[]);
            assert!(
                run.out.iter().all(|sample| sample.is_finite()),
                "{round} {kind:?}"
            );
        }
    }
}
