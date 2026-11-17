mod compile_common;
mod instrument_common;
mod live_lane_common;
mod live_table_common;

use std::sync::{Arc, Mutex, MutexGuard};

use compile_common::Studio;
use instrument_common::{add_lane, bits, compiled, lane_oracle, math_probe, param, registry};
use live_lane_common::{
    frames, lane_of, lane_points, swap_bus_lane, swap_param, table, Frames, Ticks, AT, CUTS,
    FRAMES, RATE,
};
use live_table_common::{play_at, Act, Cut};
use purloom_core::{DeviceId, TrackId};
use purloom_devices::testing::tap_reader;
use purloom_engine::{LaneSlot, ParamBank};

static TAPS: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    TAPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

const OLD: [(i64, f64, bool); 3] = [(0, 0.10, false), (640, 0.90, false), (1_280, 0.30, false)];

const NEW: [(i64, f64, bool); 4] = [
    (0, 0.80, true),
    (320, 0.20, false),
    (800, 0.95, false),
    (1_280, 0.05, false),
];

struct Probe {
    studio: Studio,
    track: TrackId,
    math: DeviceId,
    tap: DeviceId,
}

fn probe(lane: Option<&Ticks>) -> Probe {
    let mut studio = Studio::new();
    let track = studio.track();
    let found = math_probe(&mut studio, track);
    if let Some(ticks) = lane {
        add_lane(&mut studio, param(found.math, "a"), lane_points(ticks));
    }
    Probe {
        studio,
        track,
        math: found.math,
        tap: found.tap,
    }
}

fn level(tapped: f32) -> f64 {
    (f64::from(tapped) + 16.0) / 32.0
}

#[derive(Default)]

struct Heard {
    grid: Vec<i64>,
    from: Vec<f32>,
    to: Vec<f32>,
    stale: u64,
}

type Acts = Vec<(usize, Act<'static>)>;

fn tapped(
    probe: &Probe,
    rate: u32,
    cut: Cut,
    acts: impl FnOnce(u32, Arc<ParamBank>) -> Acts,
) -> Heard {
    let built = compiled(&probe.studio, rate);
    let handle = &built.live[&probe.track.0];
    let slot = handle.map.slot(probe.math.0, "a").unwrap();
    let reader = tap_reader(probe.tap.0, 0).unwrap();
    let acts = acts(slot, Arc::clone(&handle.bank));
    let run = play_at(rate, built.plan, cut, FRAMES, acts, &[]);
    let mut heard = Heard {
        stale: run.stats.stale_bus_swaps,
        ..Heard::default()
    };
    for sample in reader.samples() {
        heard.grid.push(sample.grid);
        heard.from.push(sample.from);
        heard.to.push(sample.to);
    }
    heard
}

fn follows(heard: &Heard, first: usize, before: &Frames, after: &Frames, label: &str) {
    for (index, (&to, &grid)) in heard.to.iter().zip(&heard.grid).enumerate() {
        let in_force = if index < first { before } else { after };
        let wanted = lane_oracle(in_force, grid + 32);
        assert!((level(to) - wanted).abs() <= 1e-6, "{label} {index}");
    }
}

#[test]
fn a_parameter_lane_swapped_on_either_side_of_a_period_edge_follows_from_the_next_period() {
    let _serial = serial();
    let (old, new) = (probe(Some(&OLD)), probe(Some(&NEW)));
    for rate in [44_100, 48_000, 96_000] {
        let fresh = tapped(&new, rate, Cut::Fixed(64), |_, _| Vec::new());
        let (before, after) = (frames(&OLD, rate), frames(&NEW, rate));
        for at in [AT, 2_976, 3_007, 3_008] {
            let first = at.div_ceil(32);
            for cut in CUTS {
                let bus = old.track.0;
                let swapped = tapped(&old, rate, cut, |slot, _| {
                    vec![(at, swap_param(bus, slot, Some(table(&NEW, rate))))]
                });
                assert_eq!(swapped.to.len(), fresh.to.len());
                follows(&swapped, first, &before, &after, &format!("{rate} {at}"));
                assert_eq!(bits(&swapped.to[first..]), bits(&fresh.to[first..]));
                let (carried, next) = (swapped.from[first], first + 1);
                assert_eq!(bits(&swapped.from[next..]), bits(&fresh.from[next..]));
                assert_eq!(carried.to_bits(), swapped.to[first - 1].to_bits());
                assert_ne!(carried.to_bits(), fresh.from[first].to_bits());
            }
        }
    }
}

#[test]
fn a_swapped_parameter_lane_rebinds_after_a_seek_and_a_loop_wrap() {
    let _serial = serial();
    let old = probe(Some(&OLD));
    let (before, after) = (frames(&OLD, RATE), frames(&NEW, RATE));
    let bus = old.track.0;
    let heard = tapped(&old, RATE, Cut::Fixed(64), |slot, _| {
        let seek: Act<'static> = Box::new(|engine| engine.seek(20_000).unwrap());
        let wrap: Act<'static> = Box::new(|engine| engine.set_loop(Some(20_480..21_024)).unwrap());
        let swap = swap_param(bus, slot, Some(table(&NEW, RATE)));
        vec![(AT, swap), (6_016, seek), (6_080, wrap)]
    });
    let first = AT.div_ceil(32);
    follows(&heard, first, &before, &after, "seek and wrap");
    let back = heard
        .grid
        .windows(2)
        .filter(|pair| pair[1] < pair[0])
        .count();
    assert!(back > 40, "{back} wraps and seeks");
}

#[test]
fn removing_a_parameter_lane_keeps_its_last_value_until_the_bank_writes_another() {
    let _serial = serial();
    let (old, bare) = (probe(Some(&OLD)), probe(None));
    let manual = tapped(&bare, RATE, Cut::Fixed(64), |_, _| Vec::new());
    let manual = level(manual.to[manual.to.len() / 2]);
    let (bus, restore) = (old.track.0, 12_000);
    let heard = tapped(&old, RATE, Cut::Fixed(64), |slot, bank| {
        let write: Act<'static> = Box::new(move |_| bank.set(slot, manual as f32));
        vec![(AT, swap_param(bus, slot, None)), (restore, write)]
    });
    let (first, written) = (AT.div_ceil(32), restore.div_ceil(32));
    let kept = lane_oracle(&frames(&OLD, RATE), first as i64 * 32);
    assert!((manual - kept).abs() > 0.2);
    for (index, &to) in heard
        .to
        .iter()
        .enumerate()
        .skip(first)
        .take(written - first)
    {
        assert!((level(to) - kept).abs() <= 1e-6, "{index}");
    }
    let step = 32.0 / (f64::from(RATE) * 0.01);
    let mut current = kept;
    for (index, &to) in heard.to.iter().enumerate().skip(written) {
        current += (manual - current).clamp(-step, step);
        assert!((level(to) - current).abs() <= 1e-5, "{index}");
    }
    assert!((level(*heard.to.last().unwrap()) - manual).abs() <= 1e-6);
}

#[test]
fn a_bank_write_that_comes_before_the_removal_lands_is_overridden_by_the_lane() {
    let _serial = serial();
    let (old, bare) = (probe(Some(&OLD)), probe(None));
    let manual = tapped(&bare, RATE, Cut::Fixed(64), |_, _| Vec::new());
    let manual = level(manual.to[manual.to.len() / 2]);
    let (bus, first) = (old.track.0, AT.div_ceil(32));
    let heard = tapped(&old, RATE, Cut::Fixed(64), |slot, bank| {
        let write: Act<'static> = Box::new(move |_| bank.set(slot, manual as f32));
        vec![(AT - 64, write), (AT, swap_param(bus, slot, None))]
    });
    let kept = lane_oracle(&frames(&OLD, RATE), first as i64 * 32);
    assert!((manual - kept).abs() > 0.2);
    for (index, &to) in heard.to.iter().enumerate().skip(first) {
        assert!((level(to) - kept).abs() <= 1e-6, "{index}");
    }
}

#[test]
fn an_unknown_bus_or_slot_is_counted_retired_and_harmless() {
    let _serial = serial();
    let old = probe(Some(&OLD));
    let bus = old.track.0;
    let steady = tapped(&old, RATE, Cut::Fixed(64), |_, _| Vec::new());
    let heard = tapped(&old, RATE, Cut::Fixed(64), |slot, _| {
        vec![
            (AT, swap_param(bus + 99, slot, Some(table(&NEW, RATE)))),
            (AT + 64, swap_param(bus, 9_999, Some(table(&NEW, RATE)))),
            (
                AT + 128,
                swap_bus_lane(bus, LaneSlot::Gain, Some(table(&NEW, RATE))),
            ),
            (AT + 192, swap_bus_lane(bus, LaneSlot::Pan, None)),
        ]
    });
    assert_eq!(bits(&heard.to), bits(&steady.to));
    assert_eq!((steady.stale, heard.stale), (0, 4));
}

#[test]
fn the_slot_range_of_a_graph_ends_right_after_its_last_parameter() {
    let _serial = serial();
    let old = probe(Some(&OLD));
    let registry = registry();
    let params = |kind: &str| {
        let module = registry.module(kind, 1).unwrap();
        module.description.params.definitions().len() as u32
    };
    let slots = params("purloom.math") + params("test.tap");
    let bus = old.track.0;
    let heard = tapped(&old, RATE, Cut::Fixed(64), |_, _| {
        vec![
            (AT, swap_param(bus, slots - 1, None)),
            (AT + 64, swap_param(bus, slots, None)),
        ]
    });
    assert_eq!(heard.stale, 1);
}

#[test]
fn a_parameter_lane_installed_in_a_bare_slot_or_installed_again_follows_the_new_table() {
    let _serial = serial();
    let (bare, old, new) = (probe(None), probe(Some(&OLD)), probe(Some(&NEW)));
    let fresh = tapped(&new, RATE, Cut::Fixed(64), |_, _| Vec::new());
    let manual = tapped(&bare, RATE, Cut::Fixed(64), |_, _| Vec::new());
    let (bus, first) = (bare.track.0, AT.div_ceil(32));
    let installed = tapped(&bare, RATE, Cut::Fixed(64), |slot, _| {
        vec![(AT, swap_param(bus, slot, Some(table(&NEW, RATE))))]
    });
    assert_eq!(bits(&installed.to[..first]), bits(&manual.to[..first]));
    assert_eq!(bits(&installed.to[first..]), bits(&fresh.to[first..]));
    assert_eq!(installed.stale, 0);
    let (bus, again) = (old.track.0, 15_008);
    let reinstalled = tapped(&old, RATE, Cut::Fixed(64), |slot, _| {
        let back = swap_param(bus, slot, Some(table(&NEW, RATE)));
        vec![(AT, swap_param(bus, slot, None)), (again, back)]
    });
    let second = again.div_ceil(32);
    assert_eq!(bits(&reinstalled.to[second..]), bits(&fresh.to[second..]));
    assert_eq!(reinstalled.stale, 0);
}

#[test]
fn a_hostile_parameter_lane_is_ignored_and_the_value_holds() {
    let _serial = serial();
    let old = probe(Some(&OLD));
    let (bus, first) = (old.track.0, AT.div_ceil(32));
    let kept = lane_oracle(&frames(&OLD, RATE), first as i64 * 32);
    for points in [
        vec![(0, f32::NAN)],
        vec![(0, f32::INFINITY), (9, f32::NEG_INFINITY)],
        Vec::new(),
    ] {
        let heard = tapped(&old, RATE, Cut::Fixed(64), |slot, _| {
            vec![(AT, swap_param(bus, slot, Some(lane_of(&points))))]
        });
        for &to in &heard.to[first..] {
            assert!((level(to) - kept).abs() <= 1e-6, "{points:?}");
        }
        assert_eq!(heard.stale, 0);
    }
}
