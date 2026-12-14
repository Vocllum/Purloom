mod alloc_common;
mod compile_common;

use std::{collections::BTreeMap, sync::Arc};

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_core::{Command, EdgeFades};
use purloom_engine::{
    compile_live_with_plugin_latencies, host_pair, CountInSpec, CueMix, DeviceFormat, EngineConfig,
    HostControl, ManualClock, ModuleRegistry, OutputAnchor, Pump, PumpConfig,
};

const RATE: u32 = 44_100;
const BPM: u32 = 123_457;
const MARKER: usize = 22_050;
const PULSE: f32 = 0.375;
const BLOCK: usize = 257;
const ORIGIN: u64 = 81_000_000;
const DAC: u64 = 3_170_000;

fn at(beat: usize, denominator: u8) -> usize {
    (beat as u64 * u64::from(RATE) * 240_000 / (u64::from(BPM) * u64::from(denominator))) as usize
}

fn ns(frames: usize) -> u64 {
    frames as u64 * 1_000_000_000 / u64::from(RATE)
}

fn rig(channels: u16, q: usize) -> (HostControl, Pump, Arc<ManualClock>) {
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let song = studio.track();
    let slow = studio.track();
    let mut pcm = vec![0.0; 4 * MARKER];
    pcm[2 * MARKER..2 * MARKER + 2].fill(PULSE);
    let asset = studio.float("marker.wav", &pcm, 2, RATE);
    studio.clip(song, asset, 0, 0, (2 * MARKER) as i64);
    let plan = compile_live_with_plugin_latencies(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        RATE,
        &BTreeMap::from([(slow.0, q as u32)]),
    )
    .unwrap()
    .plan;
    assert_eq!(plan.delay_plan().total_latency_frames as usize, q);
    let clock = Arc::new(ManualClock::new(ORIGIN));
    let config = PumpConfig {
        stage_frames: 113,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, channels)
    };
    let (control, pump) =
        host_pair(EngineConfig::new(RATE), config, plan, clock.clone()).unwrap();
    if channels == 4 {
        control.set_cue_mix(CueMix {
            output_pair: Some(1),
            ..CueMix::default()
        });
    }
    (control, pump, clock)
}

fn render(pump: &mut Pump, clock: &ManualClock, width: usize, frames: usize) -> Vec<f32> {
    let mut pcm = vec![f32::NAN; width * frames];
    for block in pcm.chunks_mut(width * BLOCK) {
        assert_eq!(
            heap_events_during(|| pump.render_with_output_delay(block, DAC)),
            0
        );
        clock.advance(ns(block.len() / width));
    }
    assert!(pump.telemetry().fault_cause().is_none());
    pcm
}

fn count_in(numerator: u8, denominator: u8, width: usize, q: usize) {
    let (mut control, mut pump, clock) = rig(width as u16, q);
    let telemetry = control.telemetry();
    let spec = CountInSpec::new(3, BPM, numerator, denominator).unwrap();
    let id = spec.id();
    let beats = 3 * usize::from(numerator);
    let n = at(beats, denominator);
    assert_eq!((n, n % BLOCK), (192_893, 143));
    control.play_after_count_in(MARKER as i64, spec).unwrap();
    let mut pcm = render(&mut pump, &clock, width, BLOCK);
    let before = telemetry.count_in_progress(id).unwrap();
    assert!(before.heartbeat_ns > 0 && before.start.is_none() && !before.cancelled);
    assert_eq!(telemetry.recording_anchors(), None);
    let frames = n + q + MARKER + 100;
    pcm.extend(render(&mut pump, &clock, width, frames - BLOCK));
    let start = OutputAnchor {
        frame: MARKER as i64 - q as i64,
        time_ns: ORIGIN + (n / BLOCK) as u64 * ns(BLOCK) + DAC + ns(n % BLOCK),
    };
    assert_eq!(telemetry.count_in_progress(id).unwrap().start, Some(start));
    assert_eq!(telemetry.position(), (MARKER + frames - n) as i64);
    telemetry.cancel_count_in(id);
    control.stop().unwrap();
    render(&mut pump, &clock, width, BLOCK);
    let ended = telemetry.count_in_progress(id).unwrap();
    assert!(!ended.cancelled && ended.start == Some(start));

    let mut monitor = Vec::with_capacity(frames);
    for (i, frame) in pcm.chunks_exact(width).enumerate() {
        assert_eq!(frame[0], frame[1]);
        if width == 4 {
            assert_eq!(frame[2], frame[3]);
            assert_eq!(frame[0], if i == n + q { PULSE } else { 0.0 }, "master {i}");
        }
        monitor.push(frame[width - 1]);
    }
    if width == 2 {
        assert_eq!(monitor[n + q], PULSE);
        monitor[n + q] = 0.0;
    }
    let mut end = 0;
    for beat in 0..beats {
        let onset = q + at(beat, denominator);
        assert!(monitor[end..onset].iter().all(|&v| v == 0.0), "beat {beat}");
        assert!(monitor[onset].abs() > 1e-6, "missing attack at {onset}");
        let accent = beat % usize::from(numerator) == 0;
        let reference = if accent { q } else { q + at(1, denominator) };
        assert_eq!(
            &monitor[onset..onset + 128],
            &monitor[reference..reference + 128]
        );
        end = onset + 2_048;
    }
    assert_ne!(monitor[q], monitor[q + at(1, denominator)]);
    assert!(monitor[end..].iter().all(|&v| v == 0.0));
}

#[test]
fn live_count_in_direct_triple_meter_has_no_song_click_or_cumulative_rounding() {
    count_in(3, 4, 2, 0);
}

#[test]
fn live_count_in_staged_compound_meter_keeps_cue_and_song_aligned_through_pdc() {
    count_in(6, 8, 4, 4096);
}

#[test]
fn live_count_in_cancel_queued_or_at_handoff_never_starts_the_song() {
    let n = at(3, 4);
    for elapsed in [0, n - 1, n] {
        let (mut control, mut pump, clock) = rig(2, 0);
        let telemetry = control.telemetry();
        let spec = CountInSpec::new(1, BPM, 3, 4).unwrap();
        control.play_after_count_in(MARKER as i64, spec).unwrap();
        render(&mut pump, &clock, 2, elapsed);
        telemetry.cancel_count_in(spec.id());
        let after = render(&mut pump, &clock, 2, n + BLOCK - elapsed);
        assert!(after.iter().all(|&v| v == 0.0), "cancel at {elapsed}");
        let result = telemetry.count_in_progress(spec.id()).unwrap();
        assert!(result.cancelled && result.start.is_none());
        assert!(!telemetry.is_playing());
        control.seek(MARKER as i64).unwrap();
        control.play().unwrap();
        let resumed = render(&mut pump, &clock, 2, BLOCK);
        assert_eq!(resumed[..2], [PULSE; 2]);
        assert!(resumed[2..].iter().all(|&v| v == 0.0));
    }
}

#[test]
fn live_count_in_validates_bounds_and_tags_each_request() {
    for denominator in [1, 2, 4, 8, 16, 32] {
        let a = CountInSpec::new(1, 10_000, 1, denominator).unwrap();
        let b = CountInSpec::new(1, 10_000, 1, denominator).unwrap();
        assert_ne!(a.id(), 0);
        assert_ne!(a.id(), b.id());
        assert!(CountInSpec::new(8, 999_000, 255, denominator).is_some());
    }
    for (bars, bpm, num, den) in [
        (0, BPM, 1, 4),
        (9, BPM, 1, 4),
        (1, 9_999, 1, 4),
        (1, 999_001, 1, 4),
        (1, BPM, 0, 4),
        (1, BPM, 3, 0),
        (1, BPM, 3, 3),
        (1, BPM, 3, 64),
    ] {
        assert!(CountInSpec::new(bars, bpm, num, den).is_none());
    }
}

#[test]
fn live_count_in_requires_an_audible_route_and_recovers_without_reopening() {
    use purloom_engine::{ClickMix, ClickRoute};

    let (mut control, mut pump, clock) = rig(2, 0);
    assert!(control.can_count_in());
    control.set_muted(true);
    assert!(!control.can_count_in());
    control.set_muted(false);
    control.set_cue_mix(CueMix {
        mute: true,
        ..CueMix::default()
    });
    assert!(!control.can_count_in());
    control.set_cue_mix(CueMix {
        output_pair: Some(1),
        ..CueMix::default()
    });
    assert!(!control.can_count_in());
    control.set_click_mix(ClickMix {
        route: ClickRoute::Master,
        ..ClickMix::default()
    });
    assert!(control.can_count_in());
    control.set_cue_mix(CueMix::default());
    control.set_click_mix(ClickMix {
        gain: 0.0,
        ..ClickMix::default()
    });
    assert!(!control.can_count_in());
    control.set_click_mix(ClickMix::default());
    assert!(control.can_count_in());
    let spec = CountInSpec::new(1, BPM, 3, 4).unwrap();
    control.play_after_count_in(MARKER as i64, spec).unwrap();
    let pcm = render(&mut pump, &clock, 2, BLOCK);
    assert!(pcm.iter().any(|v| v.abs() > 0.01));
}
