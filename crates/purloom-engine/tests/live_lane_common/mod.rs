#![allow(dead_code)]

use purloom_core::LanePoint;
use purloom_engine::{LaneSlot, LaneTable, PlanPoint};

use super::instrument_common::{frame_of, lane_point};
use super::live_table_common::{Act, Cut};

pub type Ticks = [(i64, f64, bool)];

pub type Frames = Vec<(i64, f64, bool)>;

pub const GAIN: [(i64, f64, bool); 3] = [(0, 0.2, false), (640, 1.0, false), (1_280, 0.5, true)];

pub const GAIN_NEW: [(i64, f64, bool); 3] =
    [(0, 1.0, false), (480, 0.1, false), (1_280, 0.7, false)];

pub const PAN: [(i64, f64, bool); 2] = [(0, -1.0, false), (1_280, 1.0, false)];

pub const PAN_NEW: [(i64, f64, bool); 3] =
    [(0, 0.5, true), (640, -0.5, false), (1_280, 0.25, false)];

pub const CUTS: [Cut; 5] = [
    Cut::Fixed(7),
    Cut::Fixed(32),
    Cut::Fixed(64),
    Cut::Fixed(512),
    Cut::Seeded(0x5eed_0003),
];

pub const AT: usize = 3_000;

pub const FRAMES: usize = 32_000;

pub const RATE: u32 = 48_000;

pub fn frames(ticks: &Ticks, rate: u32) -> Frames {
    let at = |tick| frame_of(tick, rate, &[(0, 120_000)]);
    let stored =
        |&(tick, value, hold): &(i64, f64, bool)| (at(tick), f64::from(value as f32), hold);
    ticks.iter().map(stored).collect()
}

pub fn table(ticks: &Ticks, rate: u32) -> LaneTable {
    let point = |(frame, value, hold)| PlanPoint {
        frame,
        value: value as f32,
        hold,
        curve: if hold {
            purloom_engine::PlanCurve::Hold
        } else {
            purloom_engine::PlanCurve::Linear
        },
    };
    LaneTable {
        points: frames(ticks, rate).into_iter().map(point).collect(),
    }
}

pub fn lane_points(ticks: &Ticks) -> Vec<LanePoint> {
    let point = |&(tick, value, hold): &(i64, f64, bool)| lane_point(tick, value, hold);
    ticks.iter().map(point).collect()
}

pub fn lane_of(points: &[(i64, f32)]) -> LaneTable {
    let point = |&(frame, value)| PlanPoint {
        frame,
        value,
        hold: false,
        curve: purloom_engine::PlanCurve::Linear,
    };
    LaneTable {
        points: points.iter().map(point).collect(),
    }
}

pub fn swap_bus_lane(bus: u64, slot: LaneSlot, table: Option<LaneTable>) -> Act<'static> {
    Box::new(move |engine| engine.swap_lanes(bus, slot, table).unwrap())
}

pub fn swap_param(bus: u64, slot: u32, table: Option<LaneTable>) -> Act<'static> {
    swap_bus_lane(bus, LaneSlot::Param(slot), table)
}
