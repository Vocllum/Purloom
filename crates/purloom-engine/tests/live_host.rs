mod compile_common;
mod instrument_common;
mod live_lane_common;
mod live_table_common;

use std::sync::Arc;

use instrument_common::{add_lane, bits};
use live_lane_common::{lane_points, table as lane_table, GAIN, GAIN_NEW, PAN};
use live_table_common::{play_at, rig, table, Act, Cut, Note, RATE};
use purloom_core::Target;
use purloom_engine::{
    host_pair, DeviceFormat, Engine, EngineConfig, LaneSlot, ManualClock, PumpConfig,
};

const A: Note = (1, 0, 12_000, 60);
const B: Note = (2, 15_000, 18_000, 64);
const ADDED: Note = (3, 4_000, 9_000, 67);
const FRAMES: usize = 32_000;
const CALL: usize = 256;

#[test]
fn the_host_control_mirrors_edit_the_bus_and_slot_they_name() {
    let mut rig = rig(4.0);
    add_lane(&mut rig.studio, Target::Gain(rig.track), lane_points(&GAIN));
    add_lane(&mut rig.studio, Target::Pan(rig.track), lane_points(&PAN));
    let bus = rig.id();
    let edits = move |engine: &mut Engine| {
        engine.swap_events(bus, table(&[B, ADDED])).unwrap();
        let gain = Some(lane_table(&GAIN_NEW, RATE));
        engine.swap_lanes(bus, LaneSlot::Gain, gain).unwrap();
        engine.swap_lanes(bus, LaneSlot::Pan, None).unwrap();
    };
    let acts: Vec<(usize, Act<'_>)> = vec![(0, Box::new(edits))];
    let cut = Cut::Fixed(CALL);
    let direct = play_at(RATE, rig.plan(&[A, B]), cut, FRAMES, acts, &[]);
    let steady = play_at(RATE, rig.plan(&[A, B]), cut, FRAMES, Vec::new(), &[]);
    assert_ne!(bits(&direct.out), bits(&steady.out));

    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let clock = Arc::new(ManualClock::new(0));
    let plan = rig.plan(&[A, B]);
    let (mut control, mut pump) = host_pair(EngineConfig::new(RATE), config, plan, clock).unwrap();
    control.play().unwrap();
    control.swap_events(bus, table(&[B, ADDED])).unwrap();
    let gain = Some(lane_table(&GAIN_NEW, RATE));
    control.swap_lanes(bus, LaneSlot::Gain, gain).unwrap();
    control.swap_lanes(bus, LaneSlot::Pan, None).unwrap();
    let mut heard = Vec::new();
    for _ in 0..FRAMES / CALL {
        let mut call = vec![0.0_f32; 2 * CALL];
        pump.render(call.as_mut_slice());
        heard.extend_from_slice(&call);
    }
    assert_eq!(bits(&heard), bits(&direct.out));
}
