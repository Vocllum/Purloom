mod common;
mod modsupport;

use modsupport::{call, control_in, expect_description, flat, period, silent, Case};
use purloom_devices::testing::{tap_def, tap_reader, Tap, TapSample, TAP_CAPACITY};
use purloom_devices::{
    Build, Dir, Domain, Frame, ModuleRegistry, ModuleRuntime, Rig, ScopeCap, Slope,
};

fn drive(tap: &mut dyn ModuleRuntime, periods: std::ops::Range<usize>) -> Vec<f32> {
    let slope = |k: usize| Slope {
        from: k as f32,
        to: k as f32 + 0.5,
    };
    let record = |k: usize| {
        let ins = [control_in(slope(k)), silent()];
        call(tap, period(32 * k as i64), &ins, &[]).control[1]
    };
    periods.map(record).collect()
}

#[test]
fn every_period_start_is_recorded_with_its_grid_frame_and_slope_and_passed_on() {
    let ports = [
        ("in", Domain::Control, Dir::In, false),
        ("out", Domain::Control, Dir::Out, false),
    ];
    expect_description(
        &tap_def().unwrap(),
        "test.tap",
        ScopeCap::Either,
        &ports,
        &[],
    );
    assert!(ModuleRegistry::builtin().module("test.tap", 1).is_none());
    let bytes = tap_def().unwrap().description.caps.state_bytes;
    assert!(bytes as usize >= TAP_CAPACITY * 16);
    let (mut tap, reader) = Tap::new();
    assert_eq!(drive(&mut tap, 0..5), [0.5, 1.5, 2.5, 3.5, 4.5]);
    let want: Vec<TapSample> = (0..5)
        .map(|k| TapSample {
            grid: 32 * k,
            from: k as f32,
            to: k as f32 + 0.5,
        })
        .collect();
    assert_eq!((reader.recorded(), reader.samples()), (5, want));
    let mid = Frame {
        frames: 8,
        offset: 8,
        tick: None,
        ..period(32)
    };
    call(&mut tap, mid, &[control_in(flat(9.0)), silent()], &[]);
    tap.reset();
    assert_eq!(reader.recorded(), 5);
}

#[test]
fn the_ring_keeps_the_newest_samples_and_counts_the_overwritten_ones() {
    let (mut tap, reader) = Tap::new();
    drive(&mut tap, 0..TAP_CAPACITY + 10);
    let samples = reader.samples();
    assert_eq!(reader.recorded(), (TAP_CAPACITY + 10) as u64);
    assert_eq!((samples.len(), samples[0].grid), (TAP_CAPACITY, 320));
    assert_eq!(
        samples[TAP_CAPACITY - 1].grid,
        32 * (TAP_CAPACITY as i64 + 9)
    );
}

fn built(instance: u64, voice: u16) -> Box<dyn ModuleRuntime> {
    (tap_def().unwrap().build)(&Build {
        rate: 48_000,
        values: &[],
        instance,
        voice,
        assets: &[],
    })
}

#[test]
fn a_build_through_the_registry_publishes_a_reader_per_instance_and_voice() {
    assert!(tap_reader(0x7A9_0001, 0).is_none());
    let mut tap = built(0x7A9_0001, 0);
    let reader = tap_reader(0x7A9_0001, 0).unwrap();
    drive(tap.as_mut(), 0..3);
    assert_eq!(reader.recorded(), 3);
    assert!(tap_reader(0x7A9_0001, 1).is_none() && tap_reader(0x7A9_0002, 0).is_none());
}

#[test]
fn the_newest_live_build_of_a_pair_is_found_and_dropping_it_reveals_the_older_one() {
    let mut older = built(0x7A9_0004, 0);
    drive(older.as_mut(), 0..3);
    let mut newer = built(0x7A9_0004, 0);
    drive(newer.as_mut(), 0..1);
    assert_eq!(tap_reader(0x7A9_0004, 0).unwrap().recorded(), 1);
    drop(newer);
    assert_eq!(tap_reader(0x7A9_0004, 0).unwrap().recorded(), 3);
    drop(older);
    assert!(tap_reader(0x7A9_0004, 0).is_none());
}

#[test]
fn the_lookup_outlives_a_retired_tap_and_forgets_the_live_one_when_it_is_dropped() {
    let mut retired = built(0x7A9_0005, 0);
    drive(retired.as_mut(), 0..2);
    let mut live = built(0x7A9_0005, 0);
    assert!(live.adopt(retired.as_mut()));
    drop(retired);
    drive(live.as_mut(), 2..3);
    let held = tap_reader(0x7A9_0005, 0).unwrap();
    assert_eq!(held.recorded(), 3);
    drop(live);
    assert!(tap_reader(0x7A9_0005, 0).is_none());
    assert_eq!(held.samples().len(), 3);
}

#[test]
fn an_adopting_tap_continues_the_ring_of_the_instance_it_replaces() {
    let ((mut old, old_reader), (mut new, new_reader)) = (Tap::new(), Tap::new());
    drive(&mut old, 0..2);
    assert!(new.adopt(&mut old));
    drive(&mut new, 2..3);
    assert_eq!((old_reader.recorded(), new_reader.recorded()), (3, 3));
    assert_eq!(old_reader.samples(), new_reader.samples());
    assert_eq!(old_reader.samples()[2].grid, 64);
}

#[test]
fn after_each_recompile_every_held_reader_and_the_lookup_follow_the_live_tap() {
    let mut live = built(0x7A9_0003, 0);
    let mut readers = vec![tap_reader(0x7A9_0003, 0).unwrap()];
    for k in 0..2 {
        drive(live.as_mut(), 2 * k..2 * k + 2);
        let mut next = built(0x7A9_0003, 0);
        assert!(next.adopt(live.as_mut()));
        readers.push(tap_reader(0x7A9_0003, 0).unwrap());
        live = next;
    }
    drive(live.as_mut(), 4..5);
    let want = readers[0].samples();
    assert_eq!(want.len(), 5);
    assert!(readers
        .iter()
        .all(|r| r.recorded() == 5 && r.samples() == want));
}

#[test]
fn the_rig_records_each_period_start_once_whatever_the_cuts() {
    let def = tap_def().unwrap();
    for seed in [1, 2, 3] {
        let (mut tap, reader) = Tap::new();
        let mut rig = Rig::new(&def.description, 48_000).cuts(seed);
        rig.run(&mut tap, 1000);
        let grids: Vec<i64> = reader.samples().iter().map(|s| s.grid).collect();
        assert_eq!(grids, (0..32).map(|k| 32 * k).collect::<Vec<_>>());
    }
}

#[test]
fn the_tap_keeps_the_module_contract_and_never_allocates() {
    Case::new(tap_def().unwrap(), 1000, &|_| {}).check();
}
