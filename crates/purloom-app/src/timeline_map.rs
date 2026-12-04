use crate::legacy_domain::timeline::MeterEntry;
use purloom_core::{Meter, MeterMap, RateMap, Tick};

pub fn meters_for_ui(meters: &MeterMap) -> Vec<MeterEntry> {
    meters
        .entries()
        .iter()
        .map(|&(start, meter)| MeterEntry {
            start: start.0,
            beats_per_bar: u32::from(meter.numerator()),
            beat_ticks: meter.beat().0,
        })
        .collect()
}

pub fn content_ticks(project_end: Tick, playhead: Tick) -> f64 {
    project_end.0.max(playhead.0).max(4 * Meter::COMMON.bar().0) as f64
}

pub fn source_frame_at(native: &RateMap, clip_start: Tick, source_offset: i64, t: Tick) -> i64 {
    let frame = i128::from(source_offset) + i128::from(native.frame_at(t))
        - i128::from(native.frame_at(clip_start));
    frame.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}
