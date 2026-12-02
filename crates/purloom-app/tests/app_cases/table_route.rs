use crate::playback_sim;
use crate::route_support;
use crate::table_support;

use purloom_core::{Command, NewNote};
use route_support::{differs, SETTLED};
use table_support::{equals, note, point, silent, Bench, Block};

const RATES: [u32; 3] = [44_100, 48_000, 96_000];
const BLOCKS: [Block; 6] = [
    Block::Fixed(1),
    Block::Fixed(7),
    Block::Fixed(32),
    Block::Fixed(64),
    Block::Fixed(512),
    Block::Seeded(0xB10C),
];

fn ticks(rate: u32, ticks: i64) -> usize {
    (i64::from(rate) * ticks / 1_920) as usize
}

fn initial() -> Vec<NewNote> {
    vec![
        note(0, 200, 60),
        note(200, 100, 64),
        note(300, 100, 67),
        note(400, 100, 72),
    ]
}

fn reshape(bench: &mut Bench) {
    let ids = bench.note_ids();
    let clip = bench.clip;
    let remove = Command::RemoveNotes {
        clip,
        ids: vec![ids[1], ids[2]],
    };
    let add = Command::AddNotes {
        clip,
        notes: vec![note(250, 130, 65), note(150, 100, 69)],
    };
    bench.edit(Command::Batch(vec![remove, add]));
}

fn reshaped(rate: u32, block: Block) {
    let mut bench = Bench::new("tbl-sweep", rate, &initial());
    let unedited = bench.scene.project.snapshot();
    bench.play();
    bench.render_in(2_048, block);
    let before = bench.stats();
    reshape(&mut bench);
    bench.settle_in(block);
    let after = bench.stats();
    assert_eq!(after.requests, before.requests);
    assert_eq!(after.counters.swaps, before.counters.swaps);
    assert_eq!(
        after.counters.table_requests,
        before.counters.table_requests + 1
    );
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    bench.render_in(ticks(rate, 560), block);
    let model = bench.model();
    equals(&bench.heard, &model, SETTLED);
    let kept = table_support::offline_at(&unedited, &bench.scene.dir, rate);
    let reach = ticks(rate, 150);
    assert!(bench.heard[SETTLED * 2..reach * 2] == kept[SETTLED * 2..reach * 2]);
    differs(&bench.heard, &kept, reach);
}

#[test]
fn added_moved_resized_and_deleted_notes_land_in_one_swap_and_equal_the_offline_render() {
    for rate in RATES {
        for block in BLOCKS {
            reshaped(rate, block);
        }
    }
}

#[test]
fn notes_added_while_playing_swap_one_event_table_and_never_a_plan() {
    let mut bench = Bench::new("tbl-add", 48_000, &[note(0, 480, 60)]);
    bench.play();
    bench.render(2_048);
    let before = bench.stats();
    bench.add_notes(&[note(960, 480, 64), note(1_440, 480, 67)]);
    bench.settle();
    let after = bench.stats();
    assert_eq!(after.requests, before.requests);
    assert_eq!(after.counters.swaps, before.counters.swaps);
    assert_eq!(
        after.counters.table_requests,
        before.counters.table_requests + 1
    );
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    assert_eq!(
        (after.table_edits, after.table_fallbacks),
        (before.table_edits + 1, 0)
    );
    bench.render(60_000);
    equals(&bench.heard, &bench.model(), SETTLED);
}

#[test]
fn a_deleted_sounding_note_is_released_and_the_output_decays_to_silence() {
    let mut bench = Bench::new("tbl-release", 48_000, &[note(0, 1_920, 60)]);
    bench.play();
    bench.render(4_096);
    assert!(!silent(&bench.heard, SETTLED));
    bench.remove_notes(&[0]);
    bench.settle();
    let at = bench.heard.len() / 2;
    bench.render(24_000);
    assert!(!silent(&bench.heard, at - 512));
    assert!(silent(&bench.heard, at + 14_400));
    equals(&bench.heard, &bench.model(), at + 14_400);
}

#[test]
fn a_note_moved_later_is_released_and_replayed_from_its_new_note_on() {
    let mut bench = Bench::new("tbl-moved", 48_000, &[note(0, 960, 60)]);
    bench.play();
    bench.render(4_096);
    let ids = bench.note_ids();
    let clip = bench.clip;
    let remove = Command::RemoveNotes { clip, ids };
    let add = Command::AddNotes {
        clip,
        notes: vec![note(1_200, 480, 60)],
    };
    bench.edit(Command::Batch(vec![remove, add]));
    bench.settle();
    let at = bench.heard.len() / 2;
    bench.render(48_000);
    assert!(silent(&bench.heard[..(at + 24_000) * 2], at + 14_400));
    assert!(!silent(&bench.heard, 30_000));
    equals(&bench.heard, &bench.model(), at + 14_400);
}

mod lanes {
    use purloom_app::PlaybackPort;
    use purloom_core::{Command, LanePoint, Target, TrackMix};

    use super::playback_sim::MS;
    use super::route_support::{differs, set_level, Rig, LEVELS};
    use super::table_support::{lane_rig, level, point, until_lane_swaps, Lanes};

    const FROM: usize = 2_048 + 128;

    fn ramp() -> Vec<LanePoint> {
        vec![point(0, 0.2), point(960, 0.9)]
    }

    fn playing(name: &str, gains: usize, targets: usize) -> Lanes {
        let mut set = lane_rig(name, gains, |devices, track| {
            let all = [level(devices[0]), Target::Gain(track), Target::Pan(track)];
            all.into_iter()
                .take(targets)
                .map(|target| (target, ramp()))
                .collect()
        });
        set.rig.play();
        set.rig.render(2_048);
        set
    }

    fn counts(rig: &Rig) -> (u64, u64, u64, u64) {
        let stats = rig.stats();
        let (requests, swaps) = (stats.requests, stats.counters.swaps);
        (
            requests,
            swaps,
            stats.counters.table_requests,
            stats.counters.lane_swaps,
        )
    }

    fn one_lane_swap(rig: &Rig, before: (u64, u64, u64, u64)) {
        let (requests, swaps, tables, lanes) = before;
        assert_eq!(counts(rig), (requests, swaps, tables + 1, lanes + 1));
    }

    #[test]
    fn a_lane_point_edited_while_playing_swaps_one_lane_table_and_never_a_plan() {
        let Lanes { mut rig, lanes, .. } = playing("lane-edit", 1, 1);
        let unedited = rig.scene.project.snapshot();
        let before = counts(&rig);
        let (id, remove, insert) = (lanes[0], 1..2, vec![point(960, 0.4)]);
        rig.edit(Command::EditLane { id, remove, insert });
        rig.settle();
        one_lane_swap(&rig, before);
        rig.render(20_000);
        rig.equals(&rig.model(), FROM);
        let stale = super::table_support::offline_at(&unedited, &rig.scene.dir, 48_000);
        rig.differs(&stale, FROM);
    }

    #[test]
    fn a_lane_added_while_playing_is_installed_in_the_slot_of_its_parameter() {
        let Lanes {
            mut rig, devices, ..
        } = playing("lane-add", 1, 0);
        let before = counts(&rig);
        let (target, points) = (level(devices[0]), ramp());
        rig.edit(Command::AddLane { target, points });
        rig.settle();
        one_lane_swap(&rig, before);
        rig.render(20_000);
        rig.equals(&rig.model(), FROM);
    }

    #[test]
    fn a_removed_lane_keeps_its_last_value_until_the_model_value_is_written_after_the_removal_landed(
    ) {
        let Lanes {
            mut rig,
            lanes,
            devices,
        } = playing("lane-remove", 1, 1);
        rig.edit(set_level(devices[0], LEVELS[1]));
        rig.render(512);
        let before = counts(&rig);
        rig.edit(Command::RemoveLane { id: lanes[0] });
        rig.pb.advance(60 * MS);
        until_lane_swaps(&mut rig, before.3 + 1);
        rig.render(512);
        let stuck = rig.frame();
        rig.render(2_048);
        differs(&rig.heard, &rig.model(), stuck);
        rig.pb.live.poll();
        let written = rig.frame();
        rig.render(4_096);
        rig.equals(&rig.model(), written + 1_024);
        assert_eq!(counts(&rig).0, before.0);
    }

    #[test]
    fn a_retargeted_lane_leaves_the_old_slot_and_fills_the_new_one() {
        let Lanes {
            mut rig,
            lanes,
            devices,
        } = playing("lane-retarget", 2, 1);
        let before = counts(&rig);
        let (id, target) = (lanes[0], level(devices[1]));
        rig.edit(Command::RetargetLane { id, target });
        rig.pb.advance(60 * MS);
        until_lane_swaps(&mut rig, before.3 + 2);
        rig.render(512);
        rig.pb.live.poll();
        let (requests, swaps, tables, lane_swaps) = before;
        assert_eq!(counts(&rig), (requests, swaps, tables + 1, lane_swaps + 2));
        let written = rig.frame();
        rig.render(8_192);
        rig.equals(&rig.model(), written + 1_024);
    }

    #[test]
    fn removing_the_lane_that_ruled_a_slot_hands_the_slot_to_the_next_lane() {
        let mut set = lane_rig("lane-conflict", 1, |devices, _| {
            let second = vec![point(0, 0.6), point(960, 0.1)];
            vec![(level(devices[0]), ramp()), (level(devices[0]), second)]
        });
        let (rig, first) = (&mut set.rig, set.lanes[0]);
        rig.play();
        rig.render(2_048);
        let before = counts(rig);
        rig.edit(Command::RemoveLane { id: first });
        rig.settle();
        one_lane_swap(rig, before);
        rig.render(20_000);
        rig.equals(&rig.model(), FROM);
    }

    #[test]
    fn removing_the_last_gain_lane_hands_the_model_gain_back_to_the_bus() {
        let mut set = lane_rig("lane-handback", 1, |_, track| {
            vec![(Target::Gain(track), ramp())]
        });
        let (rig, id) = (&mut set.rig, set.lanes[0]);
        rig.play();
        rig.render(2_048);
        let mix = TrackMix {
            gain: 0.5,
            ..rig.scene.project.tracks()[0].mix
        };
        rig.edit(Command::SetTrackMix { id: rig.track, mix });
        rig.settle();
        let before = counts(rig);
        rig.edit(Command::RemoveLane { id });
        rig.settle();
        assert_eq!(
            counts(rig),
            (before.0, before.1, before.2 + 1, before.3 + 1)
        );
        let at = rig.frame();
        rig.render(8_192);
        rig.equals(&rig.model(), at + 2_048);
    }

    #[test]
    fn gain_and_pan_lanes_take_the_table_route_and_the_last_removal_hands_the_bus_back() {
        let Lanes { mut rig, lanes, .. } = playing("lane-bus", 1, 3);
        for (index, id) in [(1, lanes[1]), (2, lanes[2])] {
            let before = counts(&rig);
            let edit = Command::EditLane {
                id,
                remove: 1..2,
                insert: vec![point(960, 0.3 + 0.1 * index as f64)],
            };
            rig.edit(edit);
            rig.settle();
            one_lane_swap(&rig, before);
            rig.render(4_096);
            rig.equals(&rig.model(), rig.frame() - 4_096 + 128);
        }
        let before = counts(&rig);
        rig.edit(Command::RemoveLane { id: lanes[1] });
        rig.settle();
        one_lane_swap(&rig, before);
        let before = counts(&rig);
        rig.edit(Command::RemoveLane { id: lanes[2] });
        rig.settle();
        one_lane_swap(&rig, before);
        let before = rig.stats();
        let mix = TrackMix {
            gain: 0.5,
            ..rig.scene.project.tracks()[0].mix
        };
        rig.edit(Command::SetTrackMix { id: rig.track, mix });
        rig.settle();
        assert_eq!(rig.stats().bus_targets, before.bus_targets + 1);
        let written = rig.frame();
        rig.render(8_192);
        rig.equals(&rig.model(), written + 4_096);
    }
}

#[test]
fn a_lane_edited_on_a_synth_equals_the_offline_render_at_every_rate() {
    for rate in RATES {
        let mut bench = Bench::new(
            "tbl-cutoff",
            rate,
            &[note(480, 480, 60), note(1_200, 240, 64)],
        );
        let lane = bench.add_lane(bench.param("cutoff"), &[point(0, 0.2), point(960, 0.9)]);
        bench.pb.advance(60 * playback_sim::MS);
        bench.pb.idle();
        let unedited = bench.scene.project.snapshot();
        bench.play();
        bench.render_in(2_048, Block::Fixed(64));
        let before = bench.tally();
        let remove = 1..2;
        bench.edit(Command::EditLane {
            id: lane,
            remove,
            insert: vec![point(960, 0.5)],
        });
        bench.settle_in(Block::Fixed(64));
        let got = bench.tally().since(before);
        assert_eq!(
            (got.requests, got.swaps, got.tables, got.lanes),
            (0, 0, 1, 1)
        );
        bench.render_in(ticks(rate, 1_700), Block::Fixed(64));
        let from = ticks(rate, 480) - 256;
        equals(&bench.heard, &bench.model(), from);
        let stale = table_support::offline_at(&unedited, &bench.scene.dir, rate);
        differs(&bench.heard, &stale, from);
    }
}
