mod common;
mod compile_common;
mod compile_graph_common;
mod live_common;

use std::sync::Arc;

use common::{assert_same_bits, bits, left, noise, right, RATE};
use live_common::{
    both, once, partitions, play, store, Scene, BOOST, FRAMES, RATES, SWAPS, SWAP_AT,
};
use purloom_audio_io::Pcm;
use purloom_core::Command;
use purloom_engine::PlanBus;

const COLD: usize = SWAP_AT * 2;

#[test]
fn an_unchanged_swap_mid_render_equals_no_swap_at_every_block_size_and_rate() {
    for rate in RATES {
        for scene in [Scene::new(rate), Scene::swept(rate, 1.0)] {
            for sizes in partitions() {
                let plain = play(scene.compiled().plan, rate, &sizes, |_, _| {});
                assert!(plain.out[COLD..].iter().any(|sample| sample.abs() > 0.1));
                for kind in SWAPS {
                    let hook = once(SWAP_AT, scene.swap(kind));
                    let swapped = play(scene.compiled().plan, rate, &sizes, hook);
                    let label = format!("{kind:?}, {rate} Hz, first block {}", sizes[0]);
                    assert_same_bits(&label, &plain.out, &swapped.out);
                    assert_eq!(swapped.processor.stats().stale_bus_swaps, 0);
                }
            }
        }
    }
}

#[test]
fn a_sweeping_filter_is_audible_in_the_scene_that_pins_the_unchanged_swap() {
    let render = |depth| {
        let plan = Scene::swept(48_000, depth).compiled().plan;
        play(plan, 48_000, &[64], |_, _| {}).out
    };
    let (swept, still) = (render(1.0), render(0.0));
    assert_ne!(bits(&left(&swept)), bits(&left(&still)));
    assert_same_bits("other tracks", &right(&swept), &right(&still));
}

#[test]
fn a_bus_whose_device_has_another_id_starts_cold_and_differs_on_its_own_channel_only() {
    let rate = 48_000;
    let mut scene = Scene::new(rate);
    let plain = play(scene.compiled().plan, rate, &[64], |_, _| {});
    let old = scene.compiled().plan;
    scene.studio.run(Command::RemoveDevice { id: scene.peq });
    scene
        .studio
        .device(scene.tracks[0], "purloom.peq", 1, true, &BOOST);
    let bus = scene.bus(scene.tracks[0]);
    let hook = once(SWAP_AT, |engine| engine.swap_bus(rate, bus).unwrap());
    let renamed = play(old, rate, &[64], hook);
    assert_same_bits("before", &plain.out[..COLD], &renamed.out[..COLD]);
    assert_ne!(bits(&left(&plain.out)), bits(&left(&renamed.out)));
    assert_same_bits("other tracks", &right(&plain.out), &right(&renamed.out));
}

#[test]
fn swapping_a_changed_bus_leaves_every_other_track_untouched() {
    let rate = 44_100;
    let mut scene = Scene::new(rate);
    let (plain, old) = (scene.compiled().plan, scene.compiled().plan);
    let plain = play(plain, rate, &[7], |_, _| {});
    scene.set_peq("gain_db", 0.2);
    scene.set_peq("freq", 0.3);
    let bus = scene.bus(scene.tracks[0]);
    let hook = once(SWAP_AT, |engine| engine.swap_bus(rate, bus).unwrap());
    let swapped = play(old, rate, &[7], hook);
    assert_same_bits("other tracks", &right(&plain.out), &right(&swapped.out));
    assert_ne!(
        bits(&left(&plain.out)[SWAP_AT..]),
        bits(&left(&swapped.out)[SWAP_AT..])
    );
}

#[test]
fn a_swap_that_changes_values_equals_a_bank_edit_at_the_same_frame() {
    for rate in RATES {
        for sizes in partitions() {
            for kind in SWAPS {
                let mut scene = Scene::new(rate);
                let (edited, swapped) = (scene.compiled(), scene.compiled());
                let handle = edited.live[&scene.tracks[0].0].clone();
                let slot = |key| handle.map.slot(scene.peq.0, key).unwrap();
                let (gain, freq) = (slot("gain_db"), slot("freq"));
                scene.set_peq("gain_db", 0.3);
                scene.set_peq("freq", 0.4);
                let edit = once(SWAP_AT, |_| {
                    handle.bank.set(gain, 0.3);
                    handle.bank.set(freq, 0.4);
                });
                let by_bank = play(edited.plan, rate, &sizes, edit);
                let by_swap = play(swapped.plan, rate, &sizes, once(SWAP_AT, scene.swap(kind)));
                let label = format!("{kind:?}, {rate} Hz, first block {}", sizes[0]);
                assert_same_bits(&label, &by_bank.out, &by_swap.out);
                let unchanged = play(scene.compiled().plan, rate, &sizes, |_, _| {});
                assert_ne!(bits(&unchanged.out), bits(&by_swap.out), "{label}");
            }
        }
    }
}

#[test]
fn a_bus_with_other_clips_plays_them_from_the_swap_on() {
    for rate in [44_100, 48_000] {
        let mut scene = Scene::new(rate);
        let track = scene.tracks[2];
        let (before, swapped) = (scene.compiled().plan, scene.compiled().plan);
        let length = FRAMES + 1_000;
        let extra = noise(length * 2, 77);
        let extra = scene.studio.float("extra.wav", &extra, 2, rate);
        scene.studio.clip(track, extra, 0, 0, length as i64);
        scene.store = store(&scene.studio, rate);
        let (after, bus) = (scene.compiled().plan, scene.bus(track));
        assert_eq!(bus.clips.len(), 2);
        let (before, after) = (
            play(before, rate, &[64], |_, _| {}),
            play(after, rate, &[64], |_, _| {}),
        );
        let hook = once(SWAP_AT, |engine| engine.swap_bus(rate, bus).unwrap());
        let swapped = play(swapped, rate, &[64], hook);
        let mut spliced = before.out[..COLD].to_vec();
        spliced.extend_from_slice(&after.out[COLD..]);
        assert_ne!(bits(&before.out), bits(&after.out));
        assert_same_bits(&format!("{rate} Hz"), &spliced, &swapped.out);
    }
}

#[test]
fn a_bus_that_lost_its_graph_plays_dry_from_the_swap_on() {
    let rate = 48_000;
    let mut scene = Scene::new(rate);
    let (plain, old) = (scene.compiled().plan, scene.compiled().plan);
    let plain = play(plain, rate, &[64], |_, _| {});
    scene.studio.run(Command::RemoveDevice { id: scene.peq });
    let dry = play(scene.compiled().plan, rate, &[64], |_, _| {});
    let bus = scene.bus(scene.tracks[0]);
    assert!(bus.graph.is_none());
    let hook = once(SWAP_AT, |engine| engine.swap_bus(rate, bus).unwrap());
    let swapped = play(old, rate, &[64], hook);
    assert_same_bits("before", &plain.out[..COLD], &swapped.out[..COLD]);
    assert_same_bits("after", &dry.out[COLD..], &swapped.out[COLD..]);
}

#[test]
fn a_bus_for_a_track_that_left_the_plan_is_ignored_and_counted() {
    let rate = 48_000;
    let scene = Scene::new(rate);
    let plain = play(scene.compiled().plan, rate, &[64], |_, _| {});
    let hook = once(SWAP_AT, |engine| {
        let stale = PlanBus::new(999, Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
        engine.swap_bus(rate, stale).unwrap();
        engine.set_bus_target(998, [0.5, 0.5]).unwrap();
        assert_eq!(engine.plans_in_flight(), 1);
    });
    let mut played = play(scene.compiled().plan, rate, &[64], hook);
    assert_same_bits("untouched", &plain.out, &played.out);
    assert_eq!(played.processor.stats().stale_bus_swaps, 2);
    assert_eq!(played.engine.collect_retired(), 1);
    assert_eq!(played.engine.plans_in_flight(), 0);
}

#[test]
fn a_gain_edit_by_target_equals_a_recompiled_gain_swapped_at_the_same_frame() {
    for rate in RATES {
        for sizes in partitions() {
            let mut scene = Scene::new(rate);
            let (by_target, by_swap) = (scene.compiled(), scene.compiled());
            let id = scene.tracks[0];
            scene.studio.mix(id, 0.5, -0.5, false, false);
            let bus = scene.bus(id);
            let target = bus.target;
            let edit = once(SWAP_AT, |engine| {
                engine.set_bus_target(id.0, target).unwrap()
            });
            let by_target = play(by_target.plan, rate, &sizes, edit);
            let swap = once(SWAP_AT, |engine| engine.swap_bus(rate, bus).unwrap());
            let by_swap = play(by_swap.plan, rate, &sizes, swap);
            let label = format!("{rate} Hz, first block {}", sizes[0]);
            assert_same_bits(&label, &by_target.out, &by_swap.out);
            let unchanged = play(scene.compiled().plan, rate, &sizes, |_, _| {});
            assert_ne!(bits(&unchanged.out), bits(&by_swap.out), "{label}");
        }
    }
}

fn fade(from: f32, to: f32, frames: usize) -> Vec<f32> {
    let step = (to - from) / frames as f32;
    let mut value = from;
    (1..=frames)
        .map(|index| {
            value += step;
            if index == frames {
                to
            } else {
                value
            }
        })
        .collect()
}

fn dc() -> Arc<Pcm> {
    let ones = vec![1.0; FRAMES];
    common::stereo(&ones, &ones)
}

fn dc_bus(pcm: &Arc<Pcm>, target: [f32; 2]) -> PlanBus {
    common::bus(7, vec![common::whole(pcm, 0)], target)
}

#[test]
fn a_target_edit_ramps_each_side_linearly_over_ten_milliseconds() {
    for rate in RATES {
        let pcm = dc();
        let plan = common::plan_at(rate, vec![dc_bus(&pcm, [1.0, 0.5])]);
        let hook = once(SWAP_AT, |engine| {
            engine.set_bus_target(7, [0.25, 0.75]).unwrap()
        });
        let played = play(plan, rate, &[64], hook);
        let frames = rate as usize / 100;
        for (side, from, to) in [
            (left(&played.out), 1.0, 0.25),
            (right(&played.out), 0.5, 0.75),
        ] {
            assert!(side[..SWAP_AT].iter().all(|&sample| sample == from));
            let ramp = fade(from, to, frames);
            assert_same_bits("ramp", &ramp, &side[SWAP_AT..SWAP_AT + frames]);
            assert!(side[SWAP_AT + frames..].iter().all(|&sample| sample == to));
        }
    }
}

#[test]
fn a_swap_that_carries_the_target_already_in_flight_continues_the_fade() {
    let pcm = dc();
    let (before, after) = ([1.0, 0.5], [0.25, 0.75]);
    let start = || {
        once(SWAP_AT, move |engine| {
            engine.set_bus_target(7, after).unwrap()
        })
    };
    let plain = play(
        common::plan(vec![dc_bus(&pcm, before)]),
        RATE,
        &[64],
        start(),
    );
    let next = common::plan(vec![dc_bus(&pcm, after)]);
    let by_plan = once(SWAP_AT + 128, |engine| engine.swap_plan(next).unwrap());
    let swapped = play(
        common::plan(vec![dc_bus(&pcm, before)]),
        RATE,
        &[64],
        both(start(), by_plan),
    );
    assert_same_bits("plan", &plain.out, &swapped.out);
    let by_bus = once(SWAP_AT + 128, |engine| {
        engine.swap_bus(RATE, dc_bus(&pcm, after)).unwrap()
    });
    let swapped = play(
        common::plan(vec![dc_bus(&pcm, before)]),
        RATE,
        &[64],
        both(start(), by_bus),
    );
    assert_same_bits("bus", &plain.out, &swapped.out);
}

#[test]
fn after_a_swap_only_the_handle_of_the_newest_compile_drives_the_bus() {
    let rate = 48_000;
    let scene = Scene::new(rate);
    let track = scene.tracks[0];
    let plain = play(scene.compiled().plan, rate, &[64], |_, _| {});
    let (first, second) = (scene.compiled(), scene.compiled());
    let (newest, other) = (scene.build(track), scene.build(track));
    let (new_handle, old_handle) = (newest.live.clone().unwrap(), second.live[&track.0].clone());
    let slot = new_handle.map.slot(scene.peq.0, "gain_db").unwrap();
    assert_eq!(old_handle.map.slot(scene.peq.0, "gain_db"), Some(slot));
    let edit_at = SWAP_AT + 1_024;
    let swap = once(SWAP_AT, |engine| engine.swap_bus(rate, newest.bus).unwrap());
    let by_new = once(edit_at, |_| new_handle.bank.set(slot, 0.1));
    let driven = play(first.plan, rate, &[64], both(swap, by_new));
    let swap = once(SWAP_AT, |engine| engine.swap_bus(rate, other.bus).unwrap());
    let by_old = once(edit_at, |_| old_handle.bank.set(slot, 0.1));
    let ignored = play(second.plan, rate, &[64], both(swap, by_old));
    assert_same_bits(
        "until the edit",
        &plain.out[..edit_at * 2],
        &driven.out[..edit_at * 2],
    );
    assert_ne!(bits(&plain.out), bits(&driven.out));
    assert_same_bits("the replaced plan's handle", &plain.out, &ignored.out);
}

#[test]
fn a_bus_is_found_by_its_id_whatever_the_order_of_the_plan() {
    let sources = [(30, 0.5), (10, 0.25), (20, 0.125)].map(|(id, level)| {
        let samples = vec![level; FRAMES];
        (id, common::stereo(&samples, &samples))
    });
    let bus = |id: u64, target: f32| {
        let (_, pcm) = sources.iter().find(|(known, _)| *known == id).unwrap();
        common::bus(id, vec![common::whole(pcm, 0)], [target; 2])
    };
    let plan = common::plan([30, 10, 20].map(|id| bus(id, 1.0)).into());
    let script = both(
        once(1_024, |engine| engine.set_bus_target(10, [0.0; 2]).unwrap()),
        both(
            once(2_048, |engine| engine.swap_bus(RATE, bus(20, 0.0)).unwrap()),
            once(3_072, |engine| engine.set_bus_target(30, [0.0; 2]).unwrap()),
        ),
    );
    let played = play(plan, RATE, &[64], script);
    let level = |frame: usize| played.out[frame * 2];
    assert_eq!(
        [level(1_000), level(2_000), level(3_000), level(4_900)],
        [0.875, 0.625, 0.5, 0.0]
    );
}

#[test]
fn a_change_of_one_side_alone_ramps_that_side_whichever_call_carries_it() {
    let pcm = dc();
    let before = [1.0, 0.5];
    let frames = RATE as usize / 100;
    for after in [[1.0, 0.75], [0.25, 0.5]] {
        for call in 0..3 {
            let (next, plan) = (dc_bus(&pcm, after), common::plan(vec![dc_bus(&pcm, after)]));
            let hook = once(SWAP_AT, move |engine| match call {
                0 => engine.set_bus_target(7, after).unwrap(),
                1 => engine.swap_bus(RATE, next).unwrap(),
                _ => engine.swap_plan(plan).unwrap(),
            });
            let start = common::plan(vec![dc_bus(&pcm, before)]);
            let played = play(start, RATE, &[64], hook);
            for (side, from, to) in [
                (left(&played.out), before[0], after[0]),
                (right(&played.out), before[1], after[1]),
            ] {
                assert!(side[..SWAP_AT].iter().all(|&sample| sample == from));
                let ramp = fade(from, to, frames);
                assert_same_bits("ramp", &ramp, &side[SWAP_AT..SWAP_AT + frames]);
                assert!(side[SWAP_AT + frames..].iter().all(|&sample| sample == to));
            }
        }
    }
}
