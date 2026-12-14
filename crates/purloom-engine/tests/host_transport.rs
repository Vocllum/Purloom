mod common;
mod host_common;

use std::convert::Infallible;
use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use host_common::{cycle, plan_one, Callback, ScriptedClock, SimDriver};
use purloom_devices::StereoEffect;
use purloom_engine::{
    host_pair, render_blocks, transport_queue, DeviceFormat, DeviceSample, DriverEvent, Engine,
    EngineError, HostControl, HostError, HostState, Instrument, ManualClock, PlanNote, PlanTrack,
    PollReport, Pump, PumpConfig, RenderPlan, Telemetry, Transport, MAX_TRANSPORT_PER_CALLBACK,
    TRANSPORT_QUEUE_CAPACITY,
};

const RATE: u32 = common::RATE;

fn ramp_len(rate: u32) -> usize {
    ((rate + 50) / 100) as usize
}

fn counting_clip(frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|index| (index + 1) as f32 / 65_536.0)
        .collect()
}

fn sine_clip(rate: u32, frames: usize, amplitude: f64) -> Vec<f32> {
    (0..frames)
        .map(|index| {
            let phase = std::f64::consts::TAU * 1_000.0 * index as f64 / f64::from(rate);
            (amplitude * phase.sin()) as f32
        })
        .collect()
}

fn plan_of(rate: u32, clip: &[f32]) -> RenderPlan {
    let pcm = common::mono(clip);
    common::plan_at(
        rate,
        vec![common::bus(1, vec![common::whole(&pcm, 0)], [1.0, 1.0])],
    )
}

fn stereo_config() -> PumpConfig {
    PumpConfig::new(DeviceFormat::F32, 2)
}

fn without_declick() -> PumpConfig {
    PumpConfig {
        declick: false,
        ..stereo_config()
    }
}

struct Rig {
    control: HostControl,
    pump: Pump,
    telemetry: Arc<Telemetry>,
    rendered: usize,
}

impl Rig {
    fn with(rate: u32, config: PumpConfig, plan: RenderPlan) -> Self {
        let clock = Arc::new(ManualClock::new(0));
        let (control, pump) = host_pair(common::config_at(rate), config, plan, clock).unwrap();
        let telemetry = control.telemetry();
        Self {
            control,
            pump,
            telemetry,
            rendered: 0,
        }
    }

    fn new(rate: u32, plan: RenderPlan) -> Self {
        Self::with(rate, stereo_config(), plan)
    }

    fn render(&mut self, frames: usize, block: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        let mut left = frames;
        while left > 0 {
            let take = left.min(block);
            let mut buffer = vec![0.37_f32; take * 2];
            self.pump.render(&mut buffer);
            out.extend_from_slice(&buffer);
            left -= take;
        }
        self.rendered += frames;
        out
    }

    fn position(&self) -> i64 {
        self.telemetry.position()
    }
}

fn check(
    label: &str,
    out: &[f32],
    source: impl Fn(usize, usize) -> f32,
    gain: impl Fn(usize) -> f64,
) {
    for (frame, pair) in out.chunks_exact(2).enumerate() {
        let g = gain(frame);
        for (side, &value) in pair.iter().enumerate() {
            let sample = source(frame, side);
            if g == 1.0 {
                assert_eq!(
                    value.to_bits(),
                    sample.to_bits(),
                    "{label}: frame {frame} side {side}: {value:e}, want {sample:e}"
                );
            } else if g == 0.0 {
                assert_eq!(
                    value.to_bits(),
                    0,
                    "{label}: frame {frame} side {side} is {value:e}, want +0.0"
                );
            } else {
                let want = f64::from(sample) * g;
                assert!(
                    (f64::from(value) - want).abs() <= 1.5e-7 * want.abs() + 1e-12,
                    "{label}: frame {frame} side {side}: {value:e}, want {want:e}"
                );
            }
        }
    }
}

fn up(n: usize) -> impl Fn(usize) -> f64 {
    move |frame| {
        if frame < n {
            (frame + 1) as f64 / n as f64
        } else {
            1.0
        }
    }
}

fn largest_step(stream: &[f32], side: usize) -> f32 {
    let samples: Vec<f32> = stream.iter().skip(side).step_by(2).copied().collect();
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

fn steady_dc(rate: u32) -> Vec<f32> {
    vec![0.5; 60 * ramp_len(rate)]
}

#[test]
fn the_request_queue_holds_sixteen_requests_and_refuses_the_next_without_blocking() {
    assert_eq!(TRANSPORT_QUEUE_CAPACITY, 16);
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    for index in 0..16 {
        rig.control.seek(100 + index).unwrap();
    }
    assert_eq!(rig.control.seek(999), Err(EngineError::QueueFull));
    assert_eq!(rig.control.play(), Err(EngineError::QueueFull));
    assert_eq!(rig.control.stop(), Err(EngineError::QueueFull));
    rig.render(64, 64);
    assert_eq!(rig.telemetry.transport_requests(), 16);
    assert_eq!(rig.position(), 115);
    rig.control.seek(7).unwrap();
    rig.render(64, 64);
    assert_eq!(rig.position(), 7);
    assert_eq!(rig.telemetry.transport_requests(), 17);
}

#[test]
fn a_seek_outside_the_plan_range_is_refused_before_it_is_queued() {
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    assert_eq!(rig.control.seek(-1), Err(EngineError::Seek));
    assert_eq!(rig.control.seek((1 << 40) + 1), Err(EngineError::Seek));
    assert_eq!(rig.control.seek(i64::MIN), Err(EngineError::Seek));
    rig.control.seek(0).unwrap();
    rig.control.seek(1 << 40).unwrap();
    rig.render(16, 16);
    assert_eq!(rig.telemetry.transport_requests(), 2);
    assert_eq!(rig.position(), 1 << 40);
}

#[test]
fn the_audio_thread_takes_at_most_sixteen_requests_per_callback() {
    assert_eq!(MAX_TRANSPORT_PER_CALLBACK, 16);
    let (mut sender, receiver) = transport_queue(64);
    let (_engine, processor) = Engine::new(common::config(), RenderPlan::empty()).unwrap();
    let mut pump = Pump::new(
        processor,
        RATE,
        stereo_config(),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap()
    .with_transport(receiver);
    let telemetry = pump.telemetry();
    for index in 0..40 {
        sender.send(Transport::Seek(1_000 + index)).unwrap();
    }
    let mut block = [0.0_f32; 128];
    pump.render(&mut block);
    assert_eq!(telemetry.transport_requests(), 16);
    assert_eq!(telemetry.position(), 1_015);
    pump.render(&mut block);
    assert_eq!(telemetry.transport_requests(), 32);
    assert_eq!(telemetry.position(), 1_031);
    pump.render(&mut block);
    assert_eq!(telemetry.transport_requests(), 40);
    assert_eq!(telemetry.position(), 1_039);
    pump.render(&mut block);
    assert_eq!(telemetry.transport_requests(), 40);
    assert_eq!(telemetry.transport_executed(), 3);
}

#[test]
fn a_zero_capacity_queue_still_holds_one_request() {
    let (mut sender, _receiver) = transport_queue(0);
    sender.send(Transport::Play).unwrap();
    assert_eq!(sender.send(Transport::Stop), Err(EngineError::QueueFull));
}

#[test]
fn the_pair_constructor_checks_the_engine_and_the_pump_configuration() {
    let build = |engine: purloom_engine::EngineConfig, pump: PumpConfig, plan: RenderPlan| {
        host_pair(engine, pump, plan, Arc::new(ManualClock::new(0))).err()
    };
    assert_eq!(
        build(common::config(), stereo_config(), RenderPlan::empty()),
        None
    );
    assert_eq!(
        build(
            common::config_at(7_999),
            stereo_config(),
            RenderPlan::empty()
        ),
        Some(HostError::Engine(EngineError::Config))
    );
    assert_eq!(
        build(
            common::config_at(384_001),
            stereo_config(),
            RenderPlan::empty()
        ),
        Some(HostError::Engine(EngineError::Config))
    );
    assert_eq!(
        build(
            common::config(),
            stereo_config(),
            common::plan_at(44_100, Vec::new())
        ),
        Some(HostError::Engine(EngineError::PlanRate))
    );
    let silent = PumpConfig {
        channels: 0,
        ..stereo_config()
    };
    assert_eq!(
        build(common::config(), silent, RenderPlan::empty()),
        Some(HostError::Channels)
    );
    let empty = PumpConfig {
        stage_frames: 0,
        ..stereo_config()
    };
    assert_eq!(
        build(common::config(), empty, RenderPlan::empty()),
        Some(HostError::StageFrames)
    );
    assert_eq!(
        HostError::Engine(EngineError::PlanRate).to_string(),
        EngineError::PlanRate.to_string()
    );
}

#[test]
fn set_loop_and_swap_plan_go_through_the_engine_queue_and_report_its_errors() {
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    assert_eq!(
        rig.control.set_loop(Some(5..5)),
        Err(EngineError::LoopRange)
    );
    assert_eq!(
        rig.control.swap_plan(common::plan_at(44_100, Vec::new())),
        Err(EngineError::PlanRate)
    );
    for _ in 0..4 {
        rig.control.swap_plan(RenderPlan::empty()).unwrap();
    }
    assert_eq!(
        rig.control.swap_plan(RenderPlan::empty()),
        Err(EngineError::PlanBacklog)
    );
    assert_eq!(rig.control.plans_in_flight(), 4);
    assert_eq!(rig.telemetry.transport_requests(), 0);
    rig.render(64, 64);
    assert_eq!(rig.telemetry.transport_requests(), 0);
    let report = rig.control.poll();
    assert_eq!(report.collected, 1);
    assert_eq!(rig.control.plans_in_flight(), 3);
    rig.render(3 * 64, 64);
    let report = rig.control.poll();
    assert_eq!(report.collected, 3);
    assert_eq!(rig.control.plans_in_flight(), 0);
    rig.control.swap_plan(RenderPlan::empty()).unwrap();
}

fn ramp_shape(rate: u32, block: usize) {
    let n = ramp_len(rate);
    let mut rig = Rig::new(rate, plan_of(rate, &steady_dc(rate)));
    rig.control.play().unwrap();
    let out = rig.render(3 * n, block);
    check("start", &out, |_, _| 0.5, up(n));
    assert_eq!(out[2 * (n - 1)].to_bits(), 0.5_f32.to_bits());
    assert!(out[2 * (n - 2)] < 0.5);
    assert_eq!(rig.telemetry.ramped_frames(), n as u64);
    assert_eq!(rig.telemetry.transport_executed(), 1);
    assert_eq!(rig.position(), 3 * n as i64);

    rig.control.stop().unwrap();
    let out = rig.render(3 * n, block);
    check(
        "stop",
        &out,
        |frame, _| if frame < n { 0.5 } else { 0.0 },
        |frame| {
            if frame < n {
                (n - 1 - frame) as f64 / n as f64
            } else {
                0.0
            }
        },
    );
    assert_eq!(out[2 * (n - 1)].to_bits(), 0);
    assert!(out[2 * (n - 2)] > 0.0);
    assert_eq!(rig.telemetry.ramped_frames(), 3 * n as u64);
    assert_eq!(rig.telemetry.transport_executed(), 2);
    assert!(!rig.telemetry.is_playing());
    assert_eq!(rig.position(), 4 * n as i64);

    rig.control.play().unwrap();
    let out = rig.render(3 * n, block);
    check("play after stop", &out, |_, _| 0.5, up(n));
    assert_eq!(rig.telemetry.ramped_frames(), 4 * n as u64);
    assert!(rig.telemetry.is_playing());
    assert_eq!(rig.position(), 7 * n as i64);
}

#[test]
fn the_ramp_is_ten_milliseconds_rounded_to_whole_frames_at_44_1_48_and_96_khz() {
    assert_eq!([44_100, 48_000, 96_000].map(ramp_len), [441, 480, 960]);
    for rate in [44_100, 48_000, 96_000] {
        ramp_shape(rate, 97);
    }
}

#[test]
fn the_ramp_does_not_depend_on_how_the_callbacks_cut_the_stream() {
    for block in [1, 7, 480, 481, 4_096] {
        ramp_shape(RATE, block);
    }
}

#[test]
fn the_ramp_length_rounds_half_up_at_rates_that_are_not_a_multiple_of_a_hundred() {
    for rate in [8_000, 22_050, 32_000, 88_200, 192_000, 384_000] {
        let n = ramp_len(rate);
        let mut rig = Rig::new(rate, plan_of(rate, &steady_dc(rate)));
        rig.control.play().unwrap();
        let out = rig.render(2 * n, 64);
        check("rate", &out, |_, _| 0.5, up(n));
        assert_eq!(rig.telemetry.ramped_frames(), n as u64, "rate {rate}");
    }
    assert_eq!(ramp_len(22_050), 221);
}

#[test]
fn a_stop_during_the_start_ramp_ramps_down_from_where_the_gain_is() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    let k = 200;
    let out = rig.render(k, 50);
    check("partial start", &out, |frame, _| clip[frame], up(n));
    rig.control.stop().unwrap();
    let out = rig.render(3 * n, 64);
    check(
        "stop from partway",
        &out,
        |frame, _| if frame < k { clip[k + frame] } else { 0.0 },
        |frame| {
            if frame < k {
                (k - 1 - frame) as f64 / n as f64
            } else {
                0.0
            }
        },
    );
    assert_eq!(rig.position(), 2 * k as i64);
    assert!(!rig.telemetry.is_playing());
    assert_eq!(rig.telemetry.ramped_frames(), (k + k + n) as u64);
}

#[test]
fn after_the_start_ramp_the_output_is_the_offline_render_bit_for_bit() {
    let total = 12_000;
    let mut offline = Vec::new();
    render_blocks(
        common::config(),
        plan_one(),
        0,
        total as u64,
        512,
        |block| -> Result<(), Infallible> {
            offline.extend_from_slice(block);
            Ok(())
        },
    )
    .unwrap();
    let n = ramp_len(RATE);
    let mut rig = Rig::new(RATE, plan_one());
    rig.control.play().unwrap();
    let mut out = Vec::new();
    for callback in cycle(&[480, 481, 479, 1, 2_048], total) {
        out.extend(rig.render(callback.frames, callback.frames));
    }
    assert_eq!(out.len(), offline.len());
    check(
        "start ramp",
        &out[..2 * n],
        |frame, side| offline[2 * frame + side],
        up(n),
    );
    common::assert_same_bits("steady state", &offline[2 * n..], &out[2 * n..]);
    assert_eq!(rig.telemetry.ramped_frames(), n as u64);
    assert_eq!(rig.telemetry.transport_executed(), 1);
    assert_eq!(rig.telemetry.state(), HostState::Running);
}

#[test]
fn a_play_while_playing_and_a_stop_or_seek_while_stopped_apply_at_once_without_a_ramp() {
    let mut rig = Rig::new(RATE, plan_one());
    let mut untouched = Rig::new(RATE, plan_one());
    rig.control.play().unwrap();
    untouched.control.play().unwrap();
    let mut out = rig.render(6_000, 480);
    let mut base = untouched.render(6_000, 480);
    let ramped = rig.telemetry.ramped_frames();
    rig.control.play().unwrap();
    out.extend(rig.render(6_000, 480));
    base.extend(untouched.render(6_000, 480));
    common::assert_same_bits("a play while playing", &base, &out);
    assert_eq!(rig.telemetry.ramped_frames(), ramped);
    assert_eq!(rig.telemetry.transport_executed(), 2);
    assert_eq!(rig.telemetry.transport_merged(), 0);

    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.stop().unwrap();
    rig.control.seek(5_000).unwrap();
    let out = rig.render(256, 64);
    assert_eq!(rig.position(), 5_000);
    assert!(!rig.telemetry.is_playing());
    assert!(out.iter().all(|sample| sample.to_bits() == 0));
    assert_eq!(rig.telemetry.ramped_frames(), 0);
    assert_eq!(rig.telemetry.transport_executed(), 1);
    assert_eq!(rig.telemetry.transport_merged(), 0);
    rig.control.stop().unwrap();
    rig.render(64, 64);
    assert_eq!(rig.telemetry.ramped_frames(), 0);
    assert_eq!(rig.position(), 5_000);

    rig.control.play().unwrap();
    let n = ramp_len(RATE);
    let out = rig.render(2 * n, 100);
    check(
        "play from a seek target",
        &out,
        |frame, _| clip[5_000 + frame],
        up(n),
    );
    assert_eq!(rig.telemetry.ramped_frames(), n as u64);
}

#[test]
fn a_seek_and_a_play_taken_together_while_stopped_apply_at_once_and_ramp_up() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.seek(9_000).unwrap();
    rig.control.play().unwrap();
    let out = rig.render(2 * n, 480);
    check(
        "seek then play",
        &out,
        |frame, _| clip[9_000 + frame],
        up(n),
    );
    assert_eq!(rig.telemetry.transport_executed(), 1);
    assert_eq!(rig.position(), 9_000 + 2 * n as i64);
}

fn jump_expectation(
    clip: &[f32],
    from: usize,
    to: usize,
    n: usize,
) -> (impl Fn(usize, usize) -> f32 + '_, impl Fn(usize) -> f64) {
    (
        move |frame, _| {
            if frame < n {
                clip[from + frame]
            } else {
                clip[to + frame - n]
            }
        },
        move |frame| {
            if frame < n {
                (n - 1 - frame) as f64 / n as f64
            } else if frame < 2 * n {
                (frame - n + 1) as f64 / n as f64
            } else {
                1.0
            }
        },
    )
}

#[test]
fn a_seek_while_playing_fades_out_jumps_and_fades_in() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    for block in [1, 64, 97, 480, 1_000] {
        let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
        rig.control.play().unwrap();
        rig.render(3_000, 500);
        rig.control.seek(20_000).unwrap();
        let out = rig.render(4 * n, block);
        let (source, gain) = jump_expectation(&clip, 3_000, 20_000, n);
        check(&format!("seek, callbacks of {block}"), &out, source, gain);
        assert_eq!(rig.position(), 20_000 + 3 * n as i64);
        assert_eq!(rig.telemetry.ramped_frames(), (3 * n) as u64);
        assert_eq!(rig.telemetry.transport_executed(), 2);
    }
}

#[test]
fn sixteen_seeks_in_a_row_execute_only_the_last_and_finish_within_two_ramps_and_one_block() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 64);
    let requests = rig.telemetry.transport_requests();
    let merged = rig.telemetry.transport_merged();
    let executed = rig.telemetry.transport_executed();
    let ramped = rig.telemetry.ramped_frames();
    let targets: Vec<i64> = (1..=16).map(|index| 3_000 + 1_000 * index).collect();
    for target in &targets {
        rig.control.seek(*target).unwrap();
    }
    let block = 64;
    let out = rig.render(2 * n + block, block);
    let last = targets[15] as usize;
    let from = rig.rendered - (2 * n + block);
    let (source, gain) = jump_expectation(&clip, from, last, n);
    check("seek storm", &out, source, gain);
    assert_eq!(rig.telemetry.transport_requests() - requests, 16);
    assert_eq!(rig.telemetry.transport_merged() - merged, 15);
    assert_eq!(rig.telemetry.transport_executed() - executed, 1);
    assert_eq!(rig.telemetry.ramped_frames() - ramped, 2 * n as u64);
    assert_eq!(rig.position(), (last + n + block) as i64);
}

#[test]
fn requests_arriving_during_the_ramp_down_are_merged_and_not_queued_behind_it() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 500);
    let executed = rig.telemetry.transport_executed();
    let merged = rig.telemetry.transport_merged();
    rig.control.seek(10_000).unwrap();
    let mut out = rig.render(64, 64);
    rig.control.seek(20_000).unwrap();
    out.extend(rig.render(64, 64));
    rig.control.seek(30_000).unwrap();
    out.extend(rig.render(64, 64));
    assert_eq!(rig.telemetry.transport_executed(), executed);
    assert_eq!(rig.position(), 2_000 + 192);
    out.extend(rig.render(4 * n - 192, 64));
    let (source, gain) = jump_expectation(&clip, 2_000, 30_000, n);
    check("merged seeks", &out, source, gain);
    assert_eq!(rig.telemetry.transport_executed() - executed, 1);
    assert_eq!(rig.telemetry.transport_merged() - merged, 2);
    assert_eq!(rig.position(), 30_000 + 3 * n as i64);
}

fn merge_during_ramp(requests: &[Transport], playing: bool, merged: u64) {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 500);
    let before = rig.telemetry.transport_merged();
    rig.control.seek(12_000).unwrap();
    let mut out = rig.render(32, 32);
    for request in requests {
        match request {
            Transport::Play => rig.control.play().unwrap(),
            Transport::Stop => rig.control.stop().unwrap(),
            Transport::Seek(frame) => rig.control.seek(*frame).unwrap(),
        }
        out.extend(rig.render(32, 32));
    }
    let remaining = 3 * n - out.len() / 2;
    out.extend(rig.render(remaining, 64));
    assert_eq!(rig.telemetry.is_playing(), playing, "{requests:?}");
    let final_seek = requests
        .iter()
        .rev()
        .find_map(|request| match request {
            Transport::Seek(frame) => Some(*frame),
            _ => None,
        })
        .unwrap_or(12_000);
    let expected_position = if playing {
        final_seek + 2 * n as i64
    } else {
        final_seek
    };
    assert_eq!(rig.position(), expected_position, "{requests:?}");
    assert_eq!(
        rig.telemetry.transport_merged() - before,
        merged,
        "{requests:?}"
    );
    let source = |frame: usize, _: usize| {
        if frame < n {
            clip[2_000 + frame]
        } else if playing {
            clip[final_seek as usize + frame - n]
        } else {
            0.0
        }
    };
    let gain = |frame: usize| {
        if frame < n {
            (n - 1 - frame) as f64 / n as f64
        } else if !playing {
            0.0
        } else if frame < 2 * n {
            (frame - n + 1) as f64 / n as f64
        } else {
            1.0
        }
    };
    check(&format!("{requests:?}"), &out, source, gain);
}

#[test]
fn during_the_ramp_down_the_last_play_or_stop_wins_and_the_last_seek_wins() {
    merge_during_ramp(&[Transport::Play, Transport::Stop], false, 1);
    merge_during_ramp(&[Transport::Stop, Transport::Play], true, 1);
    merge_during_ramp(&[Transport::Stop], false, 0);
    merge_during_ramp(&[Transport::Play], true, 0);
    merge_during_ramp(
        &[
            Transport::Stop,
            Transport::Seek(15_000),
            Transport::Play,
            Transport::Seek(18_000),
            Transport::Stop,
        ],
        false,
        4,
    );
    merge_during_ramp(
        &[
            Transport::Stop,
            Transport::Seek(15_000),
            Transport::Stop,
            Transport::Play,
        ],
        true,
        3,
    );
}

#[test]
fn requests_taken_in_one_callback_are_merged_before_they_are_judged() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);

    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 500);
    let ramped = rig.telemetry.ramped_frames();
    rig.control.stop().unwrap();
    rig.control.play().unwrap();
    let out = rig.render(2 * n, 500);
    check(
        "stop then play in one batch",
        &out,
        |frame, _| clip[2_000 + frame],
        |_| 1.0,
    );
    assert_eq!(rig.telemetry.ramped_frames(), ramped);
    assert_eq!(rig.telemetry.transport_merged(), 1);
    assert!(rig.telemetry.is_playing());

    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 500);
    rig.control.play().unwrap();
    rig.control.stop().unwrap();
    let out = rig.render(3 * n, 500);
    check(
        "play then stop in one batch",
        &out,
        |frame, _| if frame < n { clip[2_000 + frame] } else { 0.0 },
        |frame| {
            if frame < n {
                (n - 1 - frame) as f64 / n as f64
            } else {
                0.0
            }
        },
    );
    assert!(!rig.telemetry.is_playing());
    assert_eq!(rig.position(), 2_000 + n as i64);
}

#[test]
fn a_request_right_after_a_transport_executed_at_a_callback_end_applies_at_once() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    rig.render(2_000, 500);
    rig.control.seek(10_000).unwrap();
    let first = rig.render(n, n);
    check(
        "ramp down in one callback",
        &first,
        |frame, _| clip[2_000 + frame],
        |frame| (n - 1 - frame) as f64 / n as f64,
    );
    assert_eq!(rig.position(), 10_000);
    assert!(rig.telemetry.is_playing());
    let executed = rig.telemetry.transport_executed();
    rig.control.seek(30_000).unwrap();
    let second = rig.render(n, n);
    check(
        "ramp up from the second seek",
        &second,
        |frame, _| clip[30_000 + frame],
        up(n),
    );
    assert_eq!(rig.telemetry.transport_executed() - executed, 1);
    assert_eq!(rig.position(), 30_000 + n as i64);
}

fn click_run(rate: u32, declick: bool) -> (Vec<f32>, f32) {
    let n = ramp_len(rate);
    let clip = sine_clip(rate, 200_000, 0.5);
    let slope = clip
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    let config = PumpConfig {
        declick,
        ..stereo_config()
    };
    let mut rig = Rig::with(rate, config, plan_of(rate, &clip));
    let to_peak = |position: usize, at_least: usize| {
        (at_least..at_least + 10_000)
            .find(|reach| clip[position + reach - 1].abs() >= 0.45)
            .unwrap()
    };
    let mut stream = Vec::new();
    rig.control.play().unwrap();
    stream.extend(rig.render(to_peak(0, 2 * n), 512));
    rig.control.stop().unwrap();
    stream.extend(rig.render(4 * n, 512));
    rig.control.play().unwrap();
    let position = rig.position() as usize;
    stream.extend(rig.render(to_peak(position, 2 * n), 512));
    rig.control
        .seek(rig.position() + i64::from(rate / 2_000))
        .unwrap();
    stream.extend(rig.render(4 * n, 512));
    let position = rig.position() as usize;
    rig.control.seek(100_000 + rig.position()).unwrap();
    stream.extend(rig.render(to_peak(position + 100_000, 2 * n), 512));
    rig.control.stop().unwrap();
    stream.extend(rig.render(4 * n, 512));
    (stream, slope)
}

#[test]
fn around_stop_play_and_seek_adjacent_samples_never_differ_by_more_than_the_clips_own_slope() {
    for rate in [44_100, 48_000, 96_000] {
        let (stream, slope) = click_run(rate, true);
        for side in 0..2 {
            let step = largest_step(&stream, side);
            assert!(
                step <= slope * 1.05,
                "rate {rate} side {side}: step {step}, slope {slope}"
            );
        }
        assert!(stream.iter().any(|sample| sample.abs() >= 0.45));
    }
}

#[test]
fn the_same_scenario_without_the_de_click_steps_by_at_least_four_tenths() {
    for rate in [44_100, 48_000, 96_000] {
        let (stream, slope) = click_run(rate, false);
        let step = largest_step(&stream, 0);
        assert!(step >= 0.4, "rate {rate}: step {step}");
        assert!(step > 5.0 * slope);
    }
}

#[test]
fn stopping_without_the_de_click_cuts_the_signal_at_the_stop_frame() {
    let rate = 48_000;
    let clip = sine_clip(rate, 50_000, 0.5);
    let reach = (500..2_000)
        .find(|reach| clip[reach - 1].abs() >= 0.49)
        .unwrap();
    let mut rig = Rig::with(rate, without_declick(), plan_of(rate, &clip));
    rig.control.play().unwrap();
    let mut stream = rig.render(reach, 256);
    rig.control.stop().unwrap();
    stream.extend(rig.render(256, 256));
    let before = stream[2 * (reach - 1)];
    let after = stream[2 * reach];
    assert!(before.abs() >= 0.49, "{before}");
    assert_eq!(after.to_bits(), 0);
    assert_eq!(rig.telemetry.ramped_frames(), 0);
}

#[test]
fn without_the_de_click_requests_apply_in_order_at_once_with_no_ramp_and_no_merging() {
    let clip = counting_clip(60_000);
    let mut rig = Rig::with(RATE, without_declick(), plan_of(RATE, &clip));
    rig.control.play().unwrap();
    let mut out = rig.render(1_000, 64);
    rig.control.seek(7_000).unwrap();
    out.extend(rig.render(1_000, 64));
    rig.control.stop().unwrap();
    out.extend(rig.render(500, 64));
    rig.control.play().unwrap();
    out.extend(rig.render(500, 64));

    let (mut engine, mut processor) = Engine::new(common::config(), plan_of(RATE, &clip)).unwrap();
    let mut expected = vec![0.0_f32; 3_000 * 2];
    engine.play().unwrap();
    processor.process(&mut expected[..2_000]);
    engine.seek(7_000).unwrap();
    processor.process(&mut expected[2_000..4_000]);
    engine.stop().unwrap();
    processor.process(&mut expected[4_000..5_000]);
    engine.play().unwrap();
    processor.process(&mut expected[5_000..6_000]);
    common::assert_same_bits("immediate transport", &expected, &out);
    assert_eq!(rig.telemetry.ramped_frames(), 0);
    assert_eq!(rig.telemetry.transport_requests(), 4);
    assert_eq!(rig.telemetry.transport_executed(), 4);
    assert_eq!(rig.telemetry.transport_merged(), 0);
}

fn pad_plan() -> RenderPlan {
    RenderPlan::new(vec![PlanTrack {
        instrument: Instrument::Pad,
        gain: 0.8,
        pan: 0.0,
        notes: vec![PlanNote {
            start: 0,
            length: 400_000,
            pitch: 57,
            velocity: 0.9,
        }],
    }])
    .unwrap()
}

fn offline_pad(stop_then_play: bool, frames: usize, at: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(common::config(), pad_plan()).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0_f32; frames * 2];
    processor.process(&mut out[..at * 2]);
    if stop_then_play {
        engine.stop().unwrap();
    }
    engine.play().unwrap();
    processor.process(&mut out[at * 2..]);
    out
}

#[test]
fn a_stop_and_a_play_in_one_batch_cancel_with_the_de_click_and_both_run_without_it() {
    let n = ramp_len(RATE);
    let frames = 24_000;
    let at = 4_800;
    let cancelled = offline_pad(false, frames, at);
    let sequential = offline_pad(true, frames, at);
    assert_ne!(cancelled[at * 2..], sequential[at * 2..]);

    let mut rig = Rig::new(RATE, pad_plan());
    rig.control.play().unwrap();
    let mut out = rig.render(at, 480);
    rig.control.stop().unwrap();
    rig.control.play().unwrap();
    out.extend(rig.render(frames - at, 480));
    check(
        "start",
        &out[..2 * n],
        |frame, side| cancelled[2 * frame + side],
        up(n),
    );
    common::assert_same_bits("batch cancelled", &cancelled[2 * n..], &out[2 * n..]);

    let mut rig = Rig::with(RATE, without_declick(), pad_plan());
    rig.control.play().unwrap();
    let mut out = rig.render(at, 480);
    rig.control.stop().unwrap();
    rig.control.play().unwrap();
    out.extend(rig.render(frames - at, 480));
    common::assert_same_bits("batch in order", &sequential, &out);
}

fn tail_plan() -> RenderPlan {
    let clip = sine_clip(RATE, 40_000, 0.05);
    let pcm = common::mono(&clip);
    common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(common::Feedback::new(0.998))],
        [1.0, 1.0],
    )])
}

#[test]
fn the_tail_of_a_device_effect_rings_on_after_a_stop_and_the_ramp_only_shapes_the_transition() {
    let n = ramp_len(RATE);
    let at = 4_000;
    let total = at + 6 * n;
    let (mut engine, mut processor) = Engine::new(common::config(), tail_plan()).unwrap();
    let mut offline = vec![0.0_f32; total * 2];
    engine.play().unwrap();
    processor.process(&mut offline[..(at + n) * 2]);
    engine.stop().unwrap();
    processor.process(&mut offline[(at + n) * 2..]);

    let mut rig = Rig::new(RATE, tail_plan());
    rig.control.play().unwrap();
    let mut out = rig.render(at, 300);
    rig.control.stop().unwrap();
    out.extend(rig.render(total - at, 300));

    let source = |frame: usize, side: usize| offline[2 * frame + side];
    let gain = |frame: usize| {
        if frame < n {
            (frame + 1) as f64 / n as f64
        } else if frame < at {
            1.0
        } else if frame < at + n {
            (n - 1 - (frame - at)) as f64 / n as f64
        } else if frame < at + 2 * n {
            (frame - at - n + 1) as f64 / n as f64
        } else {
            1.0
        }
    };
    check("tail", &out, source, gain);
    let ringing = &out[2 * (at + 2 * n)..2 * (at + 2 * n + 100)];
    let loudest = ringing
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(loudest > 1e-3, "the tail is gone: {loudest}");
    assert!(!rig.telemetry.is_playing());
}

#[test]
fn a_play_from_a_stopped_transport_ramps_everything_including_a_ringing_tail() {
    let n = ramp_len(RATE);
    let at = 4_000;
    let gap = 3 * n;
    let again = at + n + gap;
    let total = again + 4 * n;
    let (mut engine, mut processor) = Engine::new(common::config(), tail_plan()).unwrap();
    let mut offline = vec![0.0_f32; total * 2];
    engine.play().unwrap();
    processor.process(&mut offline[..(at + n) * 2]);
    engine.stop().unwrap();
    processor.process(&mut offline[(at + n) * 2..again * 2]);
    engine.play().unwrap();
    processor.process(&mut offline[again * 2..]);

    let mut rig = Rig::new(RATE, tail_plan());
    rig.control.play().unwrap();
    let mut out = rig.render(at, 300);
    rig.control.stop().unwrap();
    out.extend(rig.render(n + gap, 300));
    assert!(!rig.telemetry.is_playing());
    rig.control.play().unwrap();
    out.extend(rig.render(total - again, 300));

    let ringing = out[2 * again..2 * (again + 100)]
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(ringing > 1e-3, "no tail to ramp: {ringing}");
    let tail = &out[2 * again..2 * (again + n)];
    check(
        "play over a tail",
        tail,
        |frame, side| offline[2 * (again + frame) + side],
        up(n),
    );
    common::assert_same_bits(
        "after the ramp",
        &offline[2 * (again + n)..],
        &out[2 * (again + n)..],
    );
}

#[test]
fn the_ramps_never_produce_a_negative_zero() {
    let n = ramp_len(RATE);
    let clip = vec![-0.25_f32; 60 * n];
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.play().unwrap();
    let mut out = rig.render(3 * n, 97);
    rig.control.stop().unwrap();
    out.extend(rig.render(3 * n, 97));
    rig.control.play().unwrap();
    out.extend(rig.render(3 * n, 97));
    assert!(out.iter().any(|sample| *sample < -0.2));
    for (index, sample) in out.iter().enumerate() {
        assert!(
            *sample != 0.0 || sample.to_bits() == 0,
            "sample {index} is a negative zero"
        );
    }
    assert!(out.iter().filter(|sample| sample.to_bits() == 0).count() > 2 * n);
}

#[test]
fn a_loop_wrap_is_not_de_clicked() {
    let clip = sine_clip(RATE, 40_000, 0.5);
    let n = ramp_len(RATE);
    let total = 30_000;
    let (mut engine, mut processor) = Engine::new(common::config(), plan_of(RATE, &clip)).unwrap();
    engine.set_loop(Some(2_000..9_001)).unwrap();
    engine.play().unwrap();
    let mut offline = vec![0.0_f32; total * 2];
    processor.process(&mut offline);

    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.set_loop(Some(2_000..9_001)).unwrap();
    rig.control.play().unwrap();
    let out = rig.render(total, 700);
    check(
        "start",
        &out[..2 * n],
        |frame, side| offline[2 * frame + side],
        up(n),
    );
    common::assert_same_bits("through the wraps", &offline[2 * n..], &out[2 * n..]);
    assert_eq!(rig.telemetry.ramped_frames(), n as u64);
    assert_eq!(rig.telemetry.transport_executed(), 1);
    assert!(largest_step(&out, 0) > 0.2);
}

fn ramp_scenario<T: DeviceSample + Default>(config: PumpConfig, plan: RenderPlan) -> Vec<T> {
    let n = ramp_len(RATE);
    let channels = usize::from(config.channels);
    let (mut control, mut pump) = host_pair(
        common::config(),
        config,
        plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut out: Vec<T> = Vec::new();
    let mut render = |pump: &mut Pump, frames: usize| {
        let mut left = frames;
        while left > 0 {
            let take = left.min(97);
            let mut buffer = vec![T::default(); take * channels];
            pump.render(&mut buffer);
            out.extend(buffer);
            left -= take;
        }
    };
    control.play().unwrap();
    render(&mut pump, 3 * n);
    control.stop().unwrap();
    render(&mut pump, 3 * n);
    control.play().unwrap();
    render(&mut pump, 3 * n);
    control.seek(20_000).unwrap();
    render(&mut pump, 3 * n);
    out
}

#[test]
fn the_ramps_are_the_same_in_every_format_and_channel_layout() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let reference: Vec<f32> = ramp_scenario(stereo_config(), plan_of(RATE, &clip));
    assert_eq!(reference.len(), 24 * n);
    assert!(reference.iter().any(|sample| *sample > 0.1));
    assert!(reference.iter().any(|sample| *sample == 0.0));

    let f32_mono = PumpConfig {
        stage_frames: 100,
        ..PumpConfig::new(DeviceFormat::F32, 1)
    };
    let mono: Vec<f32> = ramp_scenario(f32_mono, plan_of(RATE, &clip));
    host_common::assert_same(
        "f32 mono",
        &common::bits(&host_common::map_f32(&reference, 1)),
        &common::bits(&mono),
    );
    let i16_six = PumpConfig {
        stage_frames: 64,
        ..PumpConfig::new(DeviceFormat::I16, 6)
    };
    let six: Vec<i16> = ramp_scenario(i16_six, plan_of(RATE, &clip));
    host_common::assert_same(
        "i16 six channels",
        &host_common::map_i16(&reference, 6, 0),
        &six,
    );
    let i32_stereo = PumpConfig {
        stage_frames: 1_000,
        ..PumpConfig::new(DeviceFormat::I32, 2)
    };
    let wide: Vec<i32> = ramp_scenario(i32_stereo, plan_of(RATE, &clip));
    host_common::assert_same("i32 stereo", &host_common::map_i32(&reference, 2), &wide);
}

#[test]
fn the_published_position_follows_the_transport_only_after_it_has_executed() {
    let n = ramp_len(RATE);
    let clip = counting_clip(60_000);
    let sizes = [1, 7, 64, 97, 480, 481, 3, 1_000];
    for stopping in [false, true] {
        let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
        rig.control.play().unwrap();
        rig.render(1_000, 97);
        let origin = rig.position();
        assert_eq!(origin, 1_000);
        let target = 20_000;
        if stopping {
            rig.control.stop().unwrap();
        } else {
            rig.control.seek(target).unwrap();
        }
        let mut done = 0;
        for callback in cycle(&sizes, 4 * n) {
            rig.render(callback.frames, callback.frames);
            done += callback.frames;
            let (position, playing) = if stopping {
                (origin + done.min(n) as i64, done < n)
            } else if done < n {
                (origin + done as i64, true)
            } else {
                (target + (done - n) as i64, true)
            };
            assert_eq!(rig.position(), position, "stopping {stopping}, done {done}");
            assert_eq!(
                rig.telemetry.is_playing(),
                playing,
                "stopping {stopping}, done {done}"
            );
        }
    }
}

struct Playhead {
    position: i64,
    looping: Option<(i64, i64)>,
}

impl Playhead {
    fn advance(&mut self, frames: usize) {
        for _ in 0..frames {
            self.position += 1;
            if let Some((start, end)) = self.looping {
                if self.position == end {
                    self.position = start;
                }
            }
        }
    }
}

#[test]
fn the_position_wraps_with_the_loop_while_the_transport_ramps() {
    let n = ramp_len(RATE);
    let clip = sine_clip(RATE, 40_000, 0.5);
    let mut rig = Rig::new(RATE, plan_of(RATE, &clip));
    rig.control.set_loop(Some(2_000..5_000)).unwrap();
    rig.control.play().unwrap();
    let mut model = Playhead {
        position: 0,
        looping: Some((2_000, 5_000)),
    };
    for callback in cycle(&[480, 481, 1, 2_048, 7], 12_000) {
        rig.render(callback.frames, callback.frames);
        model.advance(callback.frames);
        assert_eq!(rig.position(), model.position);
    }
    rig.control.stop().unwrap();
    let before = model.position;
    let mut done = 0;
    for callback in cycle(&[97], 3 * n) {
        rig.render(callback.frames, callback.frames);
        done += callback.frames;
        model.position = before;
        model.advance(done.min(n));
        assert_eq!(rig.position(), model.position, "stopping, done {done}");
    }
    assert!(!rig.telemetry.is_playing());
}

#[test]
fn the_timing_counters_keep_their_boundaries_for_callbacks_that_ramp() {
    let budget = 10_000_000;
    let clock = Arc::new(ScriptedClock::new(vec![
        0,
        budget,
        3 * budget,
        4 * budget + 1,
        5 * budget,
        5 * budget + 2,
    ]));
    let (mut control, mut pump) =
        host_pair(common::config(), stereo_config(), plan_one(), clock.clone()).unwrap();
    let telemetry = control.telemetry();
    control.play().unwrap();
    let mut block = vec![0.0_f32; 480 * 2];
    for _ in 0..3 {
        pump.render(&mut block);
    }
    assert!(telemetry.ramped_frames() > 0);
    assert_eq!(clock.reads(), 6);
    assert_eq!(telemetry.deadline_misses(), 1);
    assert_eq!(telemetry.late_callbacks(), 1);
    assert_eq!(telemetry.max_callback_ns(), budget + 1);
    assert_eq!(telemetry.callbacks(), 3);
}

#[test]
fn another_thread_never_reads_a_position_ahead_of_the_counters_while_the_transport_is_toggled() {
    const BLOCK: usize = 64;
    let clock = Arc::new(ManualClock::new(0));
    let (control, pump) =
        host_pair(common::config(), stereo_config(), plan_one(), clock.clone()).unwrap();
    let telemetry = control.telemetry();
    let driver = SimDriver::start(pump, 2, RATE, 0.5_f32, Some(clock), None);
    let done = Arc::new(AtomicBool::new(false));
    let toggling = Arc::new(AtomicBool::new(false));
    let toggler = {
        let done = Arc::clone(&done);
        let toggling = Arc::clone(&toggling);
        thread::spawn(move || {
            let mut control = control;
            control.play().unwrap();
            toggling.store(true, Ordering::Release);
            let mut playing = true;
            while !done.load(Ordering::Acquire) {
                let sent = if playing {
                    control.stop()
                } else {
                    control.play()
                };
                if sent.is_ok() {
                    playing = !playing;
                }
                thread::yield_now();
            }
            control
        })
    };
    while !toggling.load(Ordering::Acquire) {
        thread::yield_now();
    }
    let reader = {
        let telemetry = Arc::clone(&telemetry);
        let done = Arc::clone(&done);
        thread::spawn(move || {
            let mut last = 0;
            loop {
                let finished = done.load(Ordering::Acquire);
                let position = telemetry.position();
                let callbacks = telemetry.callbacks();
                let frames = telemetry.frames();
                assert!(position >= last, "the position went backwards");
                assert!(
                    frames as i64 >= position,
                    "{frames} frames, position {position}"
                );
                assert!(
                    callbacks as i64 >= position / BLOCK as i64,
                    "{callbacks} callbacks, position {position}"
                );
                last = position;
                if finished {
                    return last;
                }
                thread::yield_now();
            }
        })
    };
    let run = driver.run_frames(&[BLOCK], 20_000 * BLOCK);
    assert_eq!(run.output.len(), 20_000 * BLOCK * 2);
    done.store(true, Ordering::Release);
    let control = toggler.join().unwrap();
    reader.join().unwrap();
    assert!(telemetry.transport_requests() >= 1);
    assert!(telemetry.transport_executed() >= 1);
    assert_eq!(telemetry.callbacks(), 20_000);
    assert_eq!(telemetry.state(), HostState::Running);
    drop(driver.finish());
    drop(control);
}

#[test]
fn each_driver_event_gives_its_own_bit_and_a_poll_takes_it() {
    let events = [
        DriverEvent::LOST,
        DriverEvent::REBUILD,
        DriverEvent::XRUN,
        DriverEvent::REROUTED,
        DriverEvent::OTHER,
    ];
    for (index, event) in events.iter().enumerate() {
        assert!(event.is_power_of_two(), "{event:#x}");
        for other in &events[index + 1..] {
            assert_eq!(event & other, 0);
        }
    }
    for event in events {
        let mut rig = Rig::new(RATE, RenderPlan::empty());
        assert_eq!(rig.control.poll(), PollReport::default());
        rig.telemetry.report(event);
        let report = rig.control.poll();
        assert_eq!(
            report,
            PollReport {
                collected: 0,
                events: event,
                faulted: false
            }
        );
        assert_eq!(rig.control.poll().events, 0);
    }
}

#[test]
fn reports_accumulate_until_a_poll_and_never_overwrite_each_other() {
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    rig.telemetry.report(DriverEvent::LOST);
    rig.telemetry.report(DriverEvent::XRUN);
    rig.telemetry.report(DriverEvent::XRUN);
    assert_eq!(
        rig.control.poll().events,
        DriverEvent::LOST | DriverEvent::XRUN
    );
    rig.telemetry.report(DriverEvent::REROUTED);
    rig.render(64, 64);
    assert_eq!(rig.control.poll().events, DriverEvent::REROUTED);
    assert_eq!(rig.control.poll().events, 0);
}

#[test]
fn concurrent_reports_from_several_threads_merge_into_one_mask_that_poll_takes_whole() {
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    let events = [
        DriverEvent::LOST,
        DriverEvent::REBUILD,
        DriverEvent::XRUN,
        DriverEvent::REROUTED,
        DriverEvent::OTHER,
    ];
    let handles: Vec<_> = events
        .iter()
        .map(|&event| {
            let telemetry = Arc::clone(&rig.telemetry);
            thread::spawn(move || {
                for _ in 0..2_000 {
                    telemetry.report(event);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let mask = events.iter().fold(0, |mask, event| mask | event);
    assert_eq!(rig.control.poll().events, mask);
    assert_eq!(rig.control.poll().events, 0);
}

struct Bomb {
    calls: Arc<AtomicUsize>,
    explode_at: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.explode_at {
            resume_unwind(Box::new("bomb"));
        }
    }
}

#[test]
fn a_panicking_effect_shows_in_the_poll_report_and_stops_the_queue_from_draining() {
    let calls = Arc::new(AtomicUsize::new(0));
    let pcm = common::mono(&vec![0.4; 30_000]);
    let bomb = Bomb {
        calls: Arc::clone(&calls),
        explode_at: 10,
    };
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(bomb)],
        [1.0, 1.0],
    )]);
    let mut rig = Rig::new(RATE, plan);
    rig.control.play().unwrap();
    assert!(!rig.control.poll().faulted);
    let healthy = rig.render(5 * 64, 64);
    assert!(healthy.iter().any(|sample| *sample != 0.0));
    assert!(!rig.control.poll().faulted);
    assert_eq!(rig.telemetry.state(), HostState::Running);
    let rest = rig.render(8 * 64, 64);
    assert!(rest[..2 * 64].iter().any(|sample| *sample != 0.0));
    assert!(rest[2 * 4 * 64..]
        .iter()
        .all(|sample| sample.to_bits() == 0));
    assert!(rig.control.poll().faulted);
    assert!(rig.control.poll().faulted);
    assert_eq!(rig.telemetry.state(), HostState::Faulted);
    assert!(!rig.telemetry.is_playing());
    let calls_after_fault = calls.load(Ordering::SeqCst);

    let before = rig.telemetry.transport_requests();
    for _ in 0..TRANSPORT_QUEUE_CAPACITY {
        rig.control.play().unwrap();
    }
    assert_eq!(rig.control.stop(), Err(EngineError::QueueFull));
    let silent = rig.render(256, 64);
    assert!(silent.iter().all(|sample| sample.to_bits() == 0));
    assert_eq!(rig.telemetry.transport_requests(), before);
    assert_eq!(calls.load(Ordering::SeqCst), calls_after_fault);
    assert!(rig.control.poll().faulted);
}

#[test]
fn a_panic_in_the_middle_of_a_ramp_faults_like_any_other() {
    let calls = Arc::new(AtomicUsize::new(0));
    let pcm = common::mono(&vec![0.4; 30_000]);
    let bomb = Bomb {
        calls: Arc::clone(&calls),
        explode_at: 4,
    };
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(bomb)],
        [1.0, 1.0],
    )]);
    let mut rig = Rig::new(RATE, plan);
    rig.control.play().unwrap();
    let out = rig.render(64 * 6, 64);
    let silent = out
        .chunks_exact(64 * 2)
        .filter(|chunk| chunk.iter().all(|s| s.to_bits() == 0));
    assert!(silent.count() >= 2);
    assert!(rig.control.poll().faulted);
    assert!(!rig.telemetry.is_playing());
}

#[test]
fn poll_collects_the_plans_the_audio_thread_replaced() {
    let mut rig = Rig::new(RATE, plan_one());
    rig.control.play().unwrap();
    rig.render(480, 480);
    rig.control.swap_plan(host_common::plan_two()).unwrap();
    assert_eq!(rig.control.poll().collected, 0);
    assert_eq!(rig.control.plans_in_flight(), 1);
    rig.render(480, 480);
    let report = rig.control.poll();
    assert_eq!(report.collected, 1);
    assert!(!report.faulted);
    assert_eq!(rig.control.poll().collected, 0);
    assert_eq!(rig.control.plans_in_flight(), 0);
}

type Log = Arc<Mutex<Vec<(&'static str, ThreadId)>>>;

struct Tracer {
    tag: &'static str,
    log: Log,
}

impl StereoEffect for Tracer {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}
}

impl Drop for Tracer {
    fn drop(&mut self) {
        self.log
            .lock()
            .unwrap()
            .push((self.tag, thread::current().id()));
    }
}

fn traced_plan(tag: &'static str, log: &Log) -> RenderPlan {
    let pcm = common::mono(&common::noise(2_000, 3));
    common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(Tracer {
            tag,
            log: Arc::clone(log),
        })],
        [0.5, 0.5],
    )])
}

struct Running {
    driver: Option<SimDriver<f32>>,
    log: Log,
    audio: Arc<Mutex<Option<ThreadId>>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let driver = self.driver.take().unwrap();
        let run = driver.run(&[Callback::frames(64)]);
        *self.audio.lock().unwrap() = Some(run.thread);
        let pump = driver.finish();
        self.log
            .lock()
            .unwrap()
            .push(("audio thread stopped", thread::current().id()));
        drop(pump);
    }
}

#[test]
fn shutdown_releases_the_pump_on_the_control_thread_after_the_audio_thread_stopped() {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, pump) = host_pair(
        common::config(),
        stereo_config(),
        traced_plan("first", &log),
        clock.clone(),
    )
    .unwrap();
    let driver = SimDriver::start(pump, 2, RATE, 0.5_f32, Some(clock), None);
    control.play().unwrap();
    let first = driver.run(&[Callback::frames(256)]);
    let audio = Arc::new(Mutex::new(None));
    control.attach(Running {
        driver: Some(driver),
        log: Arc::clone(&log),
        audio: Arc::clone(&audio),
    });
    control.swap_plan(traced_plan("second", &log)).unwrap();
    assert_eq!(control.plans_in_flight(), 1);
    assert!(log.lock().unwrap().is_empty());

    let collected = control.shutdown();

    let me = thread::current().id();
    let audio_thread = audio.lock().unwrap().unwrap();
    assert_eq!(audio_thread, first.thread);
    assert_ne!(audio_thread, me);
    assert_eq!(collected, 1);
    let log = log.lock().unwrap();
    assert_eq!(
        *log,
        vec![("audio thread stopped", me), ("second", me), ("first", me)]
    );
}

#[test]
fn attaching_a_second_stream_stops_the_first_and_a_plain_drop_does_not_hang() {
    struct Mark(Arc<AtomicUsize>);
    impl Drop for Mark {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let marks = Arc::new(AtomicUsize::new(0));
    let mut rig = Rig::new(RATE, RenderPlan::empty());
    rig.control.attach(Mark(Arc::clone(&marks)));
    assert_eq!(marks.load(Ordering::SeqCst), 0);
    rig.control.attach(Mark(Arc::clone(&marks)));
    assert_eq!(marks.load(Ordering::SeqCst), 1);
    assert_eq!(rig.control.shutdown(), 0);
    assert_eq!(marks.load(Ordering::SeqCst), 2);
}

#[test]
fn apply_transport_sets_the_playhead_and_the_state_and_holds_the_seek_in_range() {
    let (_engine, mut processor) = Engine::new(common::config(), RenderPlan::empty()).unwrap();
    processor.apply_transport(Transport::Seek(1_234));
    assert_eq!(
        (processor.position(), processor.is_playing()),
        (1_234, false)
    );
    processor.apply_transport(Transport::Play);
    assert!(processor.is_playing());
    let mut block = vec![0.0; 2 * 100];
    processor.process(&mut block);
    assert_eq!(processor.position(), 1_334);
    processor.apply_transport(Transport::Stop);
    assert!(!processor.is_playing());
    processor.process(&mut block);
    assert_eq!(processor.position(), 1_334);
    processor.apply_transport(Transport::Seek(-5));
    assert_eq!(processor.position(), 0);
    processor.apply_transport(Transport::Seek(i64::MAX));
    assert_eq!(processor.position(), 1 << 40);
    processor.apply_transport(Transport::Seek(1 << 40));
    assert_eq!(processor.position(), 1 << 40);
}

#[test]
fn apply_transport_rewinds_the_notes_on_a_seek_and_releases_the_voices_on_a_stop() {
    let started_after = |frames: usize, request: Option<Transport>, more: usize| {
        let (_engine, mut processor) = Engine::new(common::config(), pad_plan()).unwrap();
        processor.apply_transport(Transport::Play);
        let mut block = vec![0.0; frames * 2];
        processor.process(&mut block);
        assert_eq!(processor.notes_started(), 1);
        if let Some(request) = request {
            processor.apply_transport(request);
        }
        let mut more_block = vec![0.0; more * 2];
        processor.process(&mut more_block);
        (processor.notes_started(), processor.active_voices())
    };
    assert_eq!(started_after(1_000, None, 10), (1, 1));
    assert_eq!(started_after(1_000, Some(Transport::Seek(0)), 10), (2, 2));
    assert_eq!(started_after(1_000, Some(Transport::Seek(500)), 10), (1, 1));
    assert_eq!(started_after(1_000, None, 144_000), (1, 1));
    assert_eq!(started_after(1_000, Some(Transport::Stop), 144_000), (1, 0));
    assert_eq!(
        started_after(1_000, Some(Transport::Seek(500)), 144_000),
        (1, 0)
    );
}

#[test]
fn count_in_driver_invalidation_cannot_be_overtaken_by_the_last_old_callback() {
    // A full bar at 120 bpm in 1/4; one unobserved callback can cross the entry.
    let n = RATE as usize / 2;
    for event in [DriverEvent::LOST, DriverEvent::REBUILD] {
        for (elapsed, poll_before_tail) in [(n - 1, false), (0, true), (n - 1, true)] {
            let mut rig = Rig::new(RATE, plan_of(RATE, &steady_dc(RATE)));
            let spec = purloom_engine::CountInSpec::new(1, 120_000, 1, 4).unwrap();
            rig.control.play_after_count_in(100, spec).unwrap();
            rig.render(elapsed, 257);
            rig.telemetry.report(event);
            // The control thread may take the bits before the old stream has actually closed.
            if poll_before_tail {
                assert_eq!(rig.control.poll().events, event);
            }
            let tail = rig.render(n + 64 - elapsed, 257);
            let p = rig.telemetry.count_in_progress(spec.id()).unwrap();
            assert!(
                p.cancelled && p.start.is_none(),
                "event {event}, prefix {elapsed}, polled {poll_before_tail}: {p:?}"
            );
            assert!(tail.iter().all(|&v| v == 0.0));
            assert!(!rig.telemetry.is_playing());
            assert_eq!(rig.telemetry.recording_anchors(), None);
            assert_eq!(
                rig.control.poll().events,
                if poll_before_tail { 0 } else { event }
            );
        }
    }
}

#[test]
fn count_in_driver_invalidation_rejects_new_attempts_but_keeps_a_committed_anchor() {
    let spec = || purloom_engine::CountInSpec::new(1, 120_000, 1, 4).unwrap();
    for event in [DriverEvent::LOST, DriverEvent::REBUILD] {
        let mut invalid = Rig::new(RATE, RenderPlan::empty());
        assert!(invalid.control.can_count_in());
        invalid.telemetry.report(event);
        assert!(!invalid.control.can_count_in());
        assert_eq!(
            invalid.control.play_after_count_in(0, spec()),
            Err(EngineError::CountInUnavailable)
        );
        assert_eq!(invalid.control.poll().events, event);

        let mut running = Rig::new(RATE, RenderPlan::empty());
        let active = spec();
        running.control.play_after_count_in(0, active).unwrap();
        running.render(RATE as usize / 2 + 64, 257);
        let started = running.telemetry.count_in_progress(active.id()).unwrap();
        assert!(started.start.is_some() && !started.cancelled);
        running.telemetry.report(event);
        assert_eq!(
            running.telemetry.count_in_progress(active.id()),
            Some(started)
        );
    }
}

#[test]
fn count_in_driver_invalidation_between_render_and_publish_cannot_reanimate_a_cancelled_gate() {
    use std::sync::OnceLock;

    // The driver can invalidate a stream, or Studio cancel, while Pump is finishing a callback.
    // Deliver that event from the callback end timestamp, after the first song sample was
    // rendered but before count-in publication. No scheduling lottery or real device involved.
    struct AtHandoff {
        telemetry: OnceLock<Arc<Telemetry>>,
        reads: AtomicUsize,
        id: u64,
        event: Option<u32>,
    }

    impl purloom_engine::Clock for AtHandoff {
        fn now_ns(&self) -> u64 {
            let read = self.reads.fetch_add(1, Ordering::SeqCst);
            if read == 3 {
                let out = self.telemetry.get().unwrap();
                if let Some(event) = self.event {
                    out.report(event);
                } else {
                    out.cancel_count_in(self.id);
                }
            }
            if read < 2 {
                1_000_000
            } else {
                501_000_000
            }
        }
    }

    for event in [None, Some(DriverEvent::REBUILD), Some(DriverEvent::LOST)] {
        let spec = purloom_engine::CountInSpec::new(1, 120_000, 1, 4).unwrap();
        let clock = Arc::new(AtHandoff {
            telemetry: OnceLock::new(),
            reads: AtomicUsize::new(0),
            id: spec.id(),
            event,
        });
        let (mut control, mut pump) = host_pair(
            common::config(),
            stereo_config(),
            plan_of(RATE, &steady_dc(RATE)),
            clock.clone(),
        )
        .unwrap();
        let out = control.telemetry();
        clock.telemetry.set(out.clone()).unwrap();
        control.play_after_count_in(0, spec).unwrap();
        pump.render(&mut vec![0.0_f32; RATE as usize]);
        let before = out.count_in_progress(spec.id()).unwrap();
        assert!(before.start.is_none() && !before.cancelled);
        let mut tail = [0.0_f32; 128];
        pump.render(&mut tail);
        assert_eq!(clock.reads.load(Ordering::SeqCst), 4);
        let after = out.count_in_progress(spec.id()).unwrap();
        assert!(
            after.cancelled && after.start.is_none(),
            "event {event:?}: {after:?}"
        );
        assert!(tail.iter().all(|&sample| sample == 0.0));
        assert!(!out.is_playing());
        assert_eq!(out.recording_anchors(), None);
        if event.is_none() {
            assert!(control.can_count_in());
        }
    }
}
