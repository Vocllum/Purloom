mod compile_common;
mod instrument_common;
mod live_lane_common;
mod live_table_common;

use compile_common::{channel, Synthetic};
use instrument_common::{add_lane, bits, ideal_bus, lane_oracle};
use live_lane_common::{
    frames, lane_of, lane_points, swap_bus_lane, swap_param, table, Frames, Ticks, AT, CUTS,
    FRAMES, GAIN, GAIN_NEW, PAN, PAN_NEW, RATE,
};
use live_table_common::{play_at, Act, Cut};
use purloom_core::{Target, TrackId};
use purloom_engine::{
    bus_target, compile_track, Budget, BusMix, LaneSlot, ModuleRegistry, PlanBus, RenderPlan,
};

fn bus_synth(gain: Option<&Ticks>, pan: Option<&Ticks>) -> (Synthetic, RenderPlan) {
    let mut synth = Synthetic::new(RATE);
    let asset = synth.constant(1, RATE, i64::from(RATE) * 3, 1.0);
    synth.clip(asset, 0, 0, i64::from(RATE) * 3);
    let track = synth.track;
    synth.studio.mix(track, 0.8, -0.25, false, false);
    for (target, lane) in [(Target::Gain(track), gain), (Target::Pan(track), pan)] {
        if let Some(ticks) = lane {
            add_lane(&mut synth.studio, target, lane_points(ticks));
        }
    }
    let plan = synth.compile(false).plan;
    (synth, plan)
}

type Stage = (usize, Option<Frames>, Option<Frames>);

fn stage(from: usize, gain: Option<&Ticks>, pan: Option<&Ticks>) -> Stage {
    (
        from,
        gain.map(|g| frames(g, RATE)),
        pan.map(|p| frames(p, RATE)),
    )
}

const MANUAL: [f32; 2] = [0.8, -0.25];

const TOLERANCE: f64 = 5e-6;

fn multipliers(stages: &[Stage], frame: usize, end: usize) -> [f64; 2] {
    let (_, gain, pan) = stages.iter().rev().find(|s| s.0 <= frame).unwrap();
    let value = |lane: &Option<Frames>, manual: f32| {
        lane.as_ref()
            .map_or(manual, |lane| lane_oracle(lane, end as i64) as f32)
    };
    let (gain, pan) = (value(gain, MANUAL[0]), value(pan, MANUAL[1]));
    bus_target(f64::from(gain), f64::from(pan), true).map(f64::from)
}

fn model(stages: &[Stage], frames: usize) -> Vec<[f64; 2]> {
    let swaps: Vec<usize> = stages
        .iter()
        .map(|stage| stage.0)
        .filter(|&from| from > 0)
        .collect();
    ideal_bus(frames, &swaps, |frame, end| multipliers(stages, frame, end))
}

fn assert_bus_multipliers(out: &[f32], stages: &[Stage], label: &str) {
    let wanted = model(stages, out.len() / 2);
    for side in 0..2 {
        for (frame, &sample) in channel(out, side).iter().enumerate() {
            let miss = (f64::from(sample) - wanted[frame][side]).abs();
            assert!(
                miss <= TOLERANCE,
                "{label} side {side} frame {frame}: {sample} against {}",
                wanted[frame][side]
            );
        }
    }
}

fn rebuilt(synth: &Synthetic) -> PlanBus {
    let (project, store) = (&synth.studio.project, &synth.store);
    let mut budget = Budget::new();
    let registry = ModuleRegistry::builtin();
    let built = compile_track(project, store, &registry, RATE, synth.track, &mut budget);
    built.unwrap().bus
}

#[test]
fn gain_and_pan_lanes_swap_and_go_back_to_the_manual_values_through_their_slots() {
    let (synth, _) = bus_synth(Some(&GAIN), Some(&PAN));
    let bus = synth.track.0;
    let stages = [
        stage(0, Some(&GAIN), Some(&PAN)),
        stage(AT, Some(&GAIN_NEW), Some(&PAN)),
        stage(9_000, Some(&GAIN_NEW), Some(&PAN_NEW)),
        stage(15_000, None, Some(&PAN_NEW)),
        stage(21_000, None, None),
    ];
    for cut in CUTS {
        let (_, plan) = bus_synth(Some(&GAIN), Some(&PAN));
        let acts = vec![
            (
                AT,
                swap_bus_lane(bus, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE))),
            ),
            (
                9_000,
                swap_bus_lane(bus, LaneSlot::Pan, Some(table(&PAN_NEW, RATE))),
            ),
            (15_000, swap_bus_lane(bus, LaneSlot::Gain, None)),
            (21_000, swap_bus_lane(bus, LaneSlot::Pan, None)),
        ];
        let run = play_at(RATE, plan, cut, FRAMES, acts, &[]);
        assert_bus_multipliers(&run.out, &stages, "swap");
        assert_eq!(run.stats.stale_bus_swaps, 0);
    }
}

#[test]
fn a_lane_swapped_into_a_track_that_has_only_the_other_lane_leaves_the_manual_value_of_its_own() {
    let (synth, _) = bus_synth(None, Some(&PAN));
    let bus = synth.track.0;
    let stages = [
        stage(0, None, Some(&PAN)),
        stage(AT, Some(&GAIN_NEW), Some(&PAN)),
    ];
    let (_, plan) = bus_synth(None, Some(&PAN));
    let swap = swap_bus_lane(bus, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE)));
    let run = play_at(RATE, plan, Cut::Fixed(64), FRAMES, vec![(AT, swap)], &[]);
    assert_bus_multipliers(&run.out, &stages, "other lane");
}

const FLAT: [(i64, f64, bool); 1] = [(0, 0.35, false)];

#[test]
fn a_manual_mix_edit_slews_the_exposed_axis_and_keeps_the_covered_axis_for_removal() {
    let (synth, _) = bus_synth(None, Some(&FLAT));
    let bus = synth.track.0;
    let mix = BusMix {
        gain: 0.4,
        pan: MANUAL[1],
        audible: true,
    };
    let hidden = BusMix { pan: -0.8, ..mix };
    let set_mix =
        |mix| -> Act<'static> { Box::new(move |engine| engine.set_bus_mix(bus, mix).unwrap()) };
    let edit = AT + 1;
    let fade = RATE as usize / 100;
    let remove = edit + fade + 128;
    let old = bus_target(f64::from(MANUAL[0]), f64::from(0.35_f32), true);
    let new = bus_target(f64::from(mix.gain), f64::from(0.35_f32), true);
    for cut in CUTS {
        let acts = vec![
            (edit, set_mix(mix)),
            (edit + fade / 2, set_mix(hidden)),
            (remove, swap_bus_lane(bus, LaneSlot::Pan, None)),
        ];
        let plan = bus_synth(None, Some(&FLAT)).1;
        let run = play_at(RATE, plan, cut, remove + 64, acts, &[]);
        for side in 0..2 {
            let heard = channel(&run.out, side);
            assert_eq!(heard[edit - 1], old[side]);
            for (index, &sample) in heard[edit..edit + fade].iter().enumerate() {
                let along = (index + 1) as f64 / fade as f64;
                let wanted = f64::from(old[side]) * (1.0 - along) + f64::from(new[side]) * along;
                assert!((f64::from(sample) - wanted).abs() < 1e-4, "{side} {index}");
            }
            assert!(heard[edit + fade - 1..remove]
                .iter()
                .all(|&v| v == new[side]));
            assert!(heard[remove..]
                .iter()
                .all(|&v| v == hidden.multipliers()[side]));
        }
        assert_eq!(run.stats.stale_bus_swaps, 0);
    }
}

#[test]
fn a_bus_that_gains_a_lane_ramps_from_the_carried_multipliers_to_the_lane_over_the_fade() {
    let (lane, _) = bus_synth(Some(&FLAT), None);
    let fade = (RATE as usize + 50) / 100;
    let from = bus_target(f64::from(MANUAL[0]), f64::from(MANUAL[1]), true);
    let to = bus_target(f64::from(0.35_f32), f64::from(MANUAL[1]), true);
    let by_bus: Act<'_> = Box::new(|engine| engine.swap_bus(RATE, rebuilt(&lane)).unwrap());
    let by_plan: Act<'_> =
        Box::new(|engine| engine.swap_plan(bus_synth(Some(&FLAT), None).1).unwrap());
    for (name, act) in [("bus", by_bus), ("plan", by_plan)] {
        let plan = bus_synth(None, None).1;
        let run = play_at(RATE, plan, Cut::Fixed(64), FRAMES, vec![(AT, act)], &[]);
        let left = channel(&run.out, 0);
        assert!(left[..AT].iter().all(|&sample| sample == from[0]), "{name}");
        for (k, &sample) in left[AT..AT + fade - 1].iter().enumerate() {
            let along = (k as f64 + 1.0) / fade as f64;
            let line = f64::from(from[0]) + (f64::from(to[0]) - f64::from(from[0])) * along;
            assert!((f64::from(sample) - line).abs() < 1e-4, "{name} {k}");
        }
        assert!(
            left[AT + fade - 1..].iter().all(|&sample| sample == to[0]),
            "{name}"
        );
    }
}

#[test]
fn a_lane_bus_that_a_swap_mutes_fades_out_instead_of_cutting() {
    let (mut muted, _) = bus_synth(Some(&GAIN), None);
    let track = muted.track;
    muted.studio.mix(track, 0.8, -0.25, true, false);
    let plan = muted.compile(false).plan;
    let fade = (RATE as usize + 50) / 100;
    let by_bus: Act<'_> = Box::new(|engine| engine.swap_bus(RATE, rebuilt(&muted)).unwrap());
    let by_plan: Act<'_> = Box::new(|engine| engine.swap_plan(plan).unwrap());
    for (name, act) in [("bus", by_bus), ("plan", by_plan)] {
        let plan = bus_synth(Some(&GAIN), None).1;
        let run = play_at(RATE, plan, Cut::Fixed(64), FRAMES, vec![(AT, act)], &[]);
        let left = channel(&run.out, 0);
        assert!(
            left[AT - 1] > 0.3 && (left[AT] - left[AT - 1]).abs() < 0.01,
            "{name}"
        );
        assert!(left[AT + fade / 2] > 0.1, "{name}");
        let falling = left[AT - 1..=AT + fade].windows(2);
        assert!(falling.into_iter().all(|pair| pair[1] <= pair[0]), "{name}");
        assert!(
            left[AT + fade + 32..].iter().all(|&sample| sample == 0.0),
            "{name}"
        );
    }
}

#[test]
fn an_identical_recompiled_lane_bus_swapped_in_equals_no_swap_through_both_swap_kinds() {
    let (lane, _) = bus_synth(Some(&GAIN), Some(&PAN));
    for cut in CUTS {
        let plan = || bus_synth(Some(&GAIN), Some(&PAN)).1;
        let steady = play_at(RATE, plan(), cut, FRAMES, Vec::new(), &[]);
        for at in [AT, 3_008, 3_039] {
            let by_bus: Act<'_> = Box::new(|engine| engine.swap_bus(RATE, rebuilt(&lane)).unwrap());
            let by_plan: Act<'_> = Box::new(|engine| engine.swap_plan(plan()).unwrap());
            for (name, act) in [("bus", by_bus), ("plan", by_plan)] {
                let run = play_at(RATE, plan(), cut, FRAMES, vec![(at, act)], &[]);
                assert_eq!(bits(&run.out), bits(&steady.out), "{name} at {at}");
            }
        }
    }
}

#[test]
fn removing_the_last_gain_and_pan_lane_hands_the_bus_back_to_set_bus_target() {
    let (synth, _) = bus_synth(Some(&GAIN), Some(&PAN));
    let bus = synth.track.0;
    let wanted = [0.3_f32, 0.7];
    let settled = AT + 128 + RATE as usize / 100 + 64;
    for cut in CUTS {
        let (_, plan) = bus_synth(Some(&GAIN), Some(&PAN));
        let retarget: Act<'static> =
            Box::new(move |engine| engine.set_bus_target(bus, wanted).unwrap());
        let again = swap_bus_lane(bus, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE)));
        let acts = vec![
            (AT, swap_bus_lane(bus, LaneSlot::Gain, None)),
            (AT + 64, swap_bus_lane(bus, LaneSlot::Pan, None)),
            (AT + 128, retarget),
            (settled, again),
        ];
        let run = play_at(RATE, plan, cut, FRAMES, acts, &[]);
        for (side, want) in wanted.iter().enumerate() {
            let heard = channel(&run.out, side);
            assert!(
                heard[settled..].iter().all(|sample| sample == want),
                "{side}"
            );
        }
        assert_eq!(run.stats.stale_bus_swaps, 1);
    }
}

#[test]
fn a_bus_that_keeps_one_lane_stays_in_lane_mode_and_ignores_set_bus_target() {
    let (synth, _) = bus_synth(Some(&GAIN), Some(&PAN));
    let bus = synth.track.0;
    let stages = [
        stage(0, Some(&GAIN), Some(&PAN)),
        stage(AT, None, Some(&PAN)),
    ];
    let settled = AT + 128 + RATE as usize / 100 + 64;
    for cut in CUTS {
        let (_, plan) = bus_synth(Some(&GAIN), Some(&PAN));
        let retarget: Act<'static> =
            Box::new(move |engine| engine.set_bus_target(bus, [0.3, 0.7]).unwrap());
        let acts = vec![
            (AT, swap_bus_lane(bus, LaneSlot::Gain, None)),
            (AT + 128, retarget),
        ];
        let run = play_at(RATE, plan, cut, FRAMES, acts, &[]);
        assert_bus_multipliers(&run.out[..(AT + 128) * 2], &stages, "before the target");
        let wanted = model(&stages, run.out.len() / 2);
        for side in 0..2 {
            let heard = channel(&run.out, side);
            for (frame, &sample) in heard.iter().enumerate().skip(settled) {
                let miss = (f64::from(sample) - wanted[frame][side]).abs();
                assert!(miss <= TOLERANCE, "{side} {frame}");
            }
        }
        assert_eq!(run.stats.stale_bus_swaps, 0);
    }
}

#[test]
fn a_one_point_lane_swapped_in_as_the_only_lane_keeps_the_bus_in_lane_mode() {
    let (synth, _) = bus_synth(Some(&GAIN), None);
    let bus = synth.track.0;
    let stages = [stage(0, Some(&GAIN), None), stage(AT, Some(&FLAT), None)];
    for cut in CUTS {
        let (_, plan) = bus_synth(Some(&GAIN), None);
        let act = swap_bus_lane(bus, LaneSlot::Gain, Some(table(&FLAT, RATE)));
        let run = play_at(RATE, plan, cut, FRAMES, vec![(AT, act)], &[]);
        assert_bus_multipliers(&run.out, &stages, "one point");
        assert_eq!(run.stats.stale_bus_swaps, 0);
    }
}

#[test]
fn hostile_gain_and_pan_lanes_never_panic_and_a_valueless_one_leaves_the_manual_value() {
    let (synth, _) = bus_synth(Some(&GAIN), Some(&PAN));
    let bus = synth.track.0;
    let manual = [
        stage(0, Some(&GAIN), Some(&PAN)),
        stage(AT, None, Some(&PAN)),
    ];
    let nan = f32::NAN;
    let valueless = [
        vec![(0, nan)],
        vec![(0, f32::INFINITY)],
        vec![(i64::MIN, f32::NEG_INFINITY), (1_000, nan)],
        Vec::new(),
    ];
    for points in valueless {
        let plan = bus_synth(Some(&GAIN), Some(&PAN)).1;
        let act = swap_bus_lane(bus, LaneSlot::Gain, Some(lane_of(&points)));
        let run = play_at(RATE, plan, Cut::Fixed(64), FRAMES, vec![(AT, act)], &[]);
        assert_bus_multipliers(&run.out, &manual, &format!("{points:?}"));
    }
    let odd = [
        vec![(1_000, 0.1), (0, 0.9), (500, 0.4)],
        vec![(i64::MIN, 0.0), (i64::MAX, 1.0)],
        vec![(0, f32::MAX), (10, -f32::MAX)],
        vec![(0, 0.5), (1_000_000, nan)],
        vec![(5, 1.0), (5, 0.0), (5, 0.5)],
    ];
    for points in odd {
        for slot in [LaneSlot::Gain, LaneSlot::Pan] {
            let plan = bus_synth(Some(&GAIN), Some(&PAN)).1;
            let act = swap_bus_lane(bus, slot, Some(lane_of(&points)));
            let run = play_at(RATE, plan, Cut::Fixed(64), FRAMES, vec![(AT, act)], &[]);
            assert!(
                run.out.iter().all(|sample| sample.is_finite()),
                "{points:?}"
            );
            assert_eq!(run.stats.stale_bus_swaps, 0);
        }
    }
}

#[test]
fn a_gain_lane_swap_lands_the_same_on_either_side_of_a_period_edge() {
    let (synth, _) = bus_synth(Some(&GAIN), None);
    let bus = synth.track.0;
    for at in [2_975, 2_976, 2_977, 3_007, 3_008] {
        let stages = [
            stage(0, Some(&GAIN), None),
            stage(at, Some(&GAIN_NEW), None),
        ];
        for cut in CUTS {
            let plan = bus_synth(Some(&GAIN), None).1;
            let act = swap_bus_lane(bus, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE)));
            let run = play_at(RATE, plan, cut, FRAMES, vec![(at, act)], &[]);
            assert_bus_multipliers(&run.out, &stages, &format!("at {at}"));
        }
    }
}

fn duo(first: &Ticks, second: &Ticks) -> (Synthetic, TrackId, RenderPlan) {
    let mut synth = Synthetic::new(RATE);
    let length = i64::from(RATE) * 3;
    let asset = synth.constant(1, RATE, length, 1.0);
    let (one, other) = (synth.track, synth.studio.track());
    synth.clip(asset, 0, 0, length);
    synth.studio.clip(other, asset, 0, 0, length);
    synth.studio.mix(one, 0.8, -0.25, false, false);
    synth.studio.mix(other, 0.6, 0.5, false, false);
    add_lane(&mut synth.studio, Target::Gain(one), lane_points(first));
    add_lane(&mut synth.studio, Target::Gain(other), lane_points(second));
    let plan = synth.compile(false).plan;
    (synth, other, plan)
}

#[test]
fn a_lane_swapped_into_one_of_two_buses_leaves_the_other_bus_alone() {
    let (synth, other, _) = duo(&GAIN, &GAIN);
    let (first, second) = (synth.track.0, other.0);
    let (old, new) = (frames(&GAIN, RATE), frames(&GAIN_NEW, RATE));
    let series = |before: &Frames, after: &Frames, pan: f32| -> Vec<f64> {
        ideal_bus(FRAMES, &[AT], |frame, end| {
            let lane = if frame < AT { before } else { after };
            let gain = lane_oracle(lane, end as i64) as f32;
            bus_target(f64::from(gain), f64::from(pan), true).map(f64::from)
        })
        .iter()
        .map(|multiplier| multiplier[0])
        .collect()
    };
    for target in [first, second] {
        for cut in CUTS {
            let plan = duo(&GAIN, &GAIN).2;
            let act = swap_bus_lane(target, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE)));
            let run = play_at(RATE, plan, cut, FRAMES, vec![(AT, act)], &[]);
            assert_eq!(run.stats.stale_bus_swaps, 0);
            let (one, two) = if target == first {
                (series(&old, &new, -0.25), series(&old, &old, 0.5))
            } else {
                (series(&old, &old, -0.25), series(&old, &new, 0.5))
            };
            for (frame, &sample) in channel(&run.out, 0).iter().enumerate() {
                let miss = (f64::from(sample) - (one[frame] + two[frame])).abs();
                assert!(miss <= 2.0 * TOLERANCE, "{target} {frame}: {miss:e}");
            }
        }
    }
}

#[test]
fn lanes_aimed_at_a_bus_without_lanes_or_at_a_missing_slot_are_counted_retired_and_harmless() {
    let (synth, plain) = bus_synth(None, None);
    let calm = play_at(
        RATE,
        bus_synth(None, None).1,
        Cut::Fixed(64),
        FRAMES,
        Vec::new(),
        &[],
    );
    let acts = vec![
        (
            AT,
            swap_param(synth.track.0, 0, Some(table(&GAIN_NEW, RATE))),
        ),
        (
            AT + 64,
            swap_bus_lane(synth.track.0, LaneSlot::Gain, Some(table(&GAIN_NEW, RATE))),
        ),
        (AT + 128, swap_bus_lane(synth.track.0, LaneSlot::Pan, None)),
    ];
    let run = play_at(RATE, plain, Cut::Fixed(64), FRAMES, acts, &[]);
    assert_eq!(bits(&run.out), bits(&calm.out));
    assert_eq!(run.stats.stale_bus_swaps, 3);
}
