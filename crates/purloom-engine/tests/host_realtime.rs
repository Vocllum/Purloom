mod alloc_common;
mod common;
mod compile_common;
mod host_common;

use std::panic::resume_unwind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use alloc_common::{heap_events, heap_events_during};
use host_common::{pump_on, Callback, Run, SimDriver};
use purloom_audio_io::Pcm;
use purloom_devices::StereoEffect;
use purloom_engine::{
    bus_target, Clock, DeviceFormat, DeviceSample, Engine, HostState, ManualClock, MonotonicClock,
    PlanBus, Pump, PumpConfig, RenderPlan, Telemetry,
};

struct Shared {
    a: Arc<Pcm>,
    b: Arc<Pcm>,
    c: Arc<Pcm>,
    seen: Arc<AtomicUsize>,
    lowest: Arc<AtomicUsize>,
}

impl Shared {
    fn new() -> Self {
        let mut poisoned = common::noise(1_200, 3);
        poisoned[10] = f32::NAN;
        poisoned[20] = f32::INFINITY;
        poisoned[30] = f32::NEG_INFINITY;
        Self {
            a: common::stereo(&common::noise(3_000, 1), &common::noise(3_000, 2)),
            b: common::mono(&common::noise(2_500, 4)),
            c: common::mono(&poisoned),
            seen: Arc::new(AtomicUsize::new(0)),
            lowest: Arc::new(AtomicUsize::new(usize::MAX)),
        }
    }

    fn probe(&self) -> Box<dyn StereoEffect> {
        Box::new(common::Probe::sharing(&self.a, &self.seen, &self.lowest))
    }

    fn buses(&self, muted: bool, extra: bool) -> Vec<PlanBus> {
        let mut buses = vec![
            common::bus_with(
                1,
                vec![
                    common::whole(&self.a, 0),
                    common::clip(&self.a, 1_000, 200, 1_500),
                ],
                vec![
                    Box::new(common::HardClip(0.4)),
                    Box::new(common::Feedback::new(0.5)),
                    self.probe(),
                ],
                bus_target(0.8, 0.3, !muted),
            ),
            common::bus_with(
                2,
                vec![common::whole(&self.b, 700)],
                vec![common::peq(common::RATE)],
                bus_target(1.0, -0.6, true),
            ),
            common::bus(
                3,
                vec![common::whole(&self.c, 0)],
                bus_target(1.5, 0.0, true),
            ),
        ];
        if extra {
            buses.push(common::bus_with(
                4,
                vec![common::clip(&self.b, 100, 0, 900)],
                vec![Box::new(common::HardClip(0.3))],
                bus_target(2.0, 0.0, true),
            ));
        }
        buses
    }

    fn first_plan(&self) -> RenderPlan {
        common::notes_plan()
            .with_buses(common::RATE, self.buses(false, false))
            .unwrap()
    }

    fn second_plan(&self) -> RenderPlan {
        common::notes_plan()
            .with_buses(common::RATE, self.buses(true, true))
            .unwrap()
    }
}

struct Rig<T: DeviceSample + Send + 'static> {
    shared: Shared,
    engine: Engine,
    driver: SimDriver<T>,
    telemetry: Arc<Telemetry>,
    clock: Arc<ManualClock>,
}

impl<T: DeviceSample + Send + 'static> Rig<T> {
    fn start(config: PumpConfig, poison: T, real_clock: bool) -> Self {
        let shared = Shared::new();
        let clock = Arc::new(ManualClock::new(0));
        let pump_clock: Arc<dyn Clock> = if real_clock {
            Arc::new(MonotonicClock::new())
        } else {
            clock.clone()
        };
        let (engine, pump) = pump_on(shared.first_plan(), config, pump_clock);
        let telemetry = pump.telemetry();
        let driver = SimDriver::start(
            pump,
            usize::from(config.channels),
            common::RATE,
            poison,
            (!real_clock).then(|| clock.clone()),
            Some(heap_events),
        );
        Self {
            shared,
            engine,
            driver,
            telemetry,
            clock,
        }
    }

    fn measured(&self, script: &[Callback], label: &str) -> Run<T> {
        self.shared.seen.store(0, Ordering::Relaxed);
        self.shared.lowest.store(usize::MAX, Ordering::Relaxed);
        let before = Arc::strong_count(&self.shared.a);
        let telemetry_before = Arc::strong_count(&self.telemetry);
        let clock_before = Arc::strong_count(&self.clock);
        let run = self.driver.run(script);
        assert_eq!(
            run.heap_events, 0,
            "{label}: heap events on the audio thread"
        );
        assert_ne!(run.thread, thread::current().id(), "{label}");
        assert_eq!(
            Arc::strong_count(&self.shared.a),
            before,
            "{label}: clip buffer count"
        );
        assert_eq!(
            Arc::strong_count(&self.telemetry),
            telemetry_before,
            "{label}: telemetry count"
        );
        assert_eq!(
            Arc::strong_count(&self.clock),
            clock_before,
            "{label}: clock count"
        );
        assert_eq!(
            self.shared.seen.load(Ordering::Relaxed),
            before,
            "{label}: highest count in the chain"
        );
        assert_eq!(
            self.shared.lowest.load(Ordering::Relaxed),
            before,
            "{label}: lowest count in the chain"
        );
        run
    }
}

fn blocks(count: usize, frames: usize) -> Vec<Callback> {
    vec![Callback::frames(frames); count]
}

fn check_live_click_routes<T: DeviceSample + Default + Into<f32>>(channels: u16, scale: f32) {
    use purloom_devices::ModuleRegistry;
    use purloom_engine::{compile_live, ClickMix, ClickRoute, CueMix, MetronomeSynth};

    const FRAMES: usize = 521;
    let studio = compile_common::Studio::new();
    let plan = compile_live(
        &studio.project,
        &mut studio.store(compile_common::BUDGET),
        &ModuleRegistry::builtin(),
        common::RATE,
    )
    .unwrap()
    .plan;
    let config = PumpConfig {
        stage_frames: 79,
        declick: false,
        ..PumpConfig::new(T::FORMAT, channels)
    };
    let (mut control, mut pump) = host_pair(
        common::config(),
        config,
        plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut tone = [0.0; FRAMES];
    let mut synth = MetronomeSynth::new(common::RATE);
    synth.set_enabled(true);
    synth.set_gain(0.2);
    synth.render_clicks(&mut tone, &mut [0.0; FRAMES], true);
    assert!(tone.iter().any(|v| v.abs() > 0.01));

    let width = usize::from(channels);
    let mut pcm = vec![T::default(); FRAMES * width];
    let tolerance = if T::FORMAT == DeviceFormat::I16 {
        1.51
    } else {
        1e-6
    };
    control.set_metronome_enabled(true);
    control.play().unwrap();
    for output_pair in [None, Some(0), Some(1)] {
        let folded = if output_pair == Some(1) { 0.0 } else { 1.0 };
        let separate = 1.0 - folded;
        let mut check = |case: &str, route, gain, cue_gain, mute, pairs: [f32; 2]| {
            control.set_cue_mix(CueMix {
                output_pair,
                gain: cue_gain,
                mute,
            });
            control.set_click_mix(ClickMix { gain, route });
            control.seek(0).unwrap();
            assert_eq!(heap_events_during(|| pump.render(&mut pcm)), 0);
            assert_eq!(
                control.telemetry().take_peaks(),
                [0.0; 2],
                "{case} leaked into master meters"
            );
            assert_eq!(control.telemetry().clipped(), 0);
            for (index, &sample) in pcm.iter().enumerate() {
                let frame = index / width;
                let channel = index % width;
                let expected = tone[frame] * pairs[channel / 2] * scale;
                let got: f32 = sample.into();
                assert!((got - expected).abs() <= tolerance,
                    "{case}: {:?} {width}ch cue {output_pair:?} frame {frame} channel {channel}: {got} instead of {expected}", T::FORMAT);
            }
        };
        use ClickRoute::{Both, Cue, Master};
        check("cue", Cue, 0.2, 1.0, false, [folded, separate]);
        check(
            "cue trim",
            Cue,
            0.2,
            0.5,
            false,
            [0.5 * folded, 0.5 * separate],
        );
        check("cue mute", Cue, 0.2, 1.0, true, [0.0; 2]);
        check("master", Master, 0.2, 1.0, false, [1.0, 0.0]);
        check("master with muted cue", Master, 0.1, 0.0, true, [0.5, 0.0]);
        check("both", Both, 0.2, 1.0, false, [1.0, separate]);
        check("both with muted cue", Both, 0.2, 1.0, true, [1.0, 0.0]);
        check("zero click gain", Both, 0.0, 1.0, false, [0.0; 2]);
    }
}

#[test]
fn live_metronome_routes_direct_stereo_without_doubling_or_folding_missing_outputs() {
    check_live_click_routes::<f32>(2, 1.0);
}

#[test]
fn live_metronome_routes_staged_stereo_without_doubling_or_folding_missing_outputs() {
    check_live_click_routes::<i16>(2, 32_768.0);
}

#[test]
fn live_metronome_routes_each_monitor_pair_on_four_channel_outputs() {
    check_live_click_routes::<f32>(4, 1.0);
    check_live_click_routes::<i16>(4, 32_768.0);
}

#[test]
fn bus_peaks_span_one_staged_callback_and_follow_plan_and_bus_swaps_without_heap_events() {
    let mut first_left = [0.0; 700];
    let mut first_right = [0.0; 700];
    let mut second = [0.0; 700];
    first_left[80] = -1.25;
    first_left[485] = -1.125;
    first_right[589] = -0.375;
    second[601] = -0.75;
    let with_samples = |id, samples, target| {
        common::bus(id, vec![common::whole(&common::mono(samples), 0)], target)
    };
    let plan = common::plan(vec![
        common::bus(
            7,
            vec![common::whole(&common::stereo(&first_left, &first_right), 0)],
            [1.0; 2],
        ),
        with_samples(4, &second, [0.0, 1.0]),
    ]);
    let config = purloom_engine::EngineConfig {
        scratch_frames: 11,
        ..common::config()
    };
    let pump_config = PumpConfig {
        stage_frames: 37,
        ..PumpConfig::new(DeviceFormat::F32, 3)
    };
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, pump) = host_pair(config, pump_config, plan, clock.clone()).unwrap();
    let driver = SimDriver::start(
        pump,
        3,
        common::RATE,
        9.0_f32,
        Some(clock),
        Some(heap_events),
    );
    let telemetry = control.telemetry();
    assert!(control.bus_peaks().is_empty());
    control.play().unwrap();
    let first = driver.run(&[Callback::ragged(700, 1)]);
    assert_eq!(first.heap_events, 0);
    assert_eq!(first.output[485 * 3..485 * 3 + 3], [-1.0, 0.0, 0.0]);
    assert_eq!(first.output[601 * 3..601 * 3 + 3], [0.0, -0.75, 0.0]);
    assert_eq!(first.output[700 * 3], 0.0);
    assert_eq!(telemetry.take_peaks(), [1.0, 0.75]);
    assert_eq!(telemetry.clipped(), 1);
    assert_eq!(telemetry.ramped_frames(), 480);
    assert_eq!(control.bus_peaks(), [(7, [1.25, 0.375]), (4, [0.0, 0.75])]);
    assert_eq!(control.bus_peaks(), [(7, [1.25, 0.375]), (4, [0.0, 0.75])]);

    let next = common::plan(vec![
        with_samples(4, &[0.25; 900], [0.0, 1.0]),
        with_samples(9, &[0.125; 900], [1.0, 0.0]),
    ]);
    control.swap_plan(next).unwrap();
    assert!(control.bus_peaks().is_empty());
    assert_eq!(driver.run(&[Callback::frames(0)]).heap_events, 0);
    assert!(control.bus_peaks().is_empty());
    let first_new_frame = driver.run(&[Callback::frames(1)]);
    assert_eq!(first_new_frame.heap_events, 0);
    assert_eq!(first_new_frame.output, [0.125, 0.25, 0.0]);
    assert_eq!(control.bus_peaks(), [(4, [0.0, 0.25]), (9, [0.125, 0.0])]);
    assert_eq!(control.poll().collected, 1);

    control
        .swap_bus(common::RATE, with_samples(4, &[0.5; 900], [0.0, 1.0]))
        .unwrap();
    let replaced = driver.run(&[Callback::frames(1)]);
    assert_eq!(replaced.heap_events, 0);
    assert_eq!(replaced.output, [0.125, 0.5, 0.0]);
    assert_eq!(control.bus_peaks(), [(4, [0.0, 0.5]), (9, [0.125, 0.0])]);
    assert_eq!(control.poll().collected, 1);
    let silent = driver.run(&blocks(4, 80));
    assert_eq!(silent.heap_events, 0);
    assert_eq!(control.bus_peaks(), [(4, [0.0; 2]), (9, [0.0; 2])]);
    assert_eq!(telemetry.deadline_misses(), 0);
}

#[test]
fn peak_readers_get_whole_callbacks_while_the_audio_thread_keeps_publishing() {
    const CALLBACKS: usize = 1_024;
    const FRAMES: usize = 64;
    let samples: Vec<_> = (1..=CALLBACKS)
        .flat_map(|index| [index as f32 / 2_048.0; FRAMES])
        .collect();
    let pcm = common::mono(&samples);
    let plan = common::plan(vec![
        common::bus(1, vec![common::whole(&pcm, 0)], [1.0, 0.5]),
        common::bus(2, vec![common::whole(&pcm, 0)], [0.25, 0.125]),
    ]);
    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let (mut control, mut pump) = host_pair(
        common::config(),
        config,
        plan,
        Arc::new(MonotonicClock::new()),
    )
    .unwrap();
    control.play().unwrap();
    let mut output = [0.0; FRAMES * 2];
    pump.render(&mut output);
    let publisher = thread::spawn(move || {
        assert_eq!(
            heap_events_during(|| {
                for _ in 1..CALLBACKS {
                    pump.render(&mut output);
                }
            }),
            0
        );
    });
    let mut last = 0.0;
    for _ in 0..CALLBACKS * 2 {
        let peaks = control.bus_peaks();
        let level = peaks[0].1[0];
        assert!(level >= last);
        assert_eq!(
            peaks,
            [
                (1, [level, level * 0.5]),
                (2, [level * 0.25, level * 0.125])
            ]
        );
        last = level;
        thread::yield_now();
    }
    publisher.join().unwrap();
    assert_eq!(
        control.bus_peaks(),
        [(1, [0.5, 0.25]), (2, [0.125, 0.0625])]
    );
    let telemetry = control.telemetry();
    assert_eq!(telemetry.callbacks(), CALLBACKS as u64);
    eprintln!(
        "two buses, {FRAMES} frames: max {} ns, {} deadline misses",
        telemetry.max_callback_ns(),
        telemetry.deadline_misses()
    );
}

fn walk_through_every_change<T: DeviceSample + Send + 'static>(
    config: PumpConfig,
    poison: T,
    real_clock: bool,
) {
    let mut rig = Rig::start(config, poison, real_clock);
    rig.engine.set_loop(Some(500..2_600)).unwrap();
    rig.engine.play().unwrap();
    rig.measured(&blocks(50, 128), "loop");
    rig.engine.seek(1_234).unwrap();
    rig.measured(&blocks(20, 128), "seek into the middle of two clips");

    let before_second = Arc::strong_count(&rig.shared.a);
    let second = rig.shared.second_plan();
    assert_eq!(Arc::strong_count(&rig.shared.a), before_second + 3);
    rig.engine.swap_plan(second).unwrap();
    rig.measured(&blocks(10, 128), "swap with a mute toggle and a new bus");
    rig.engine.stop().unwrap();
    rig.measured(&blocks(5, 128), "stopped");
    rig.engine.play().unwrap();
    rig.measured(&blocks(10, 128), "play again");
    rig.engine.set_loop(None).unwrap();
    rig.measured(&blocks(10, 128), "loop off");

    let ragged = [
        Callback::frames(1),
        Callback::frames(63),
        Callback::ragged(481, 1),
        Callback::frames(4_097),
        Callback::ragged(2_048, 1),
        Callback::frames(1),
    ];
    rig.measured(&ragged, "ragged and oversized callbacks");
    rig.engine.seek(0).unwrap();
    rig.engine.play().unwrap();
    rig.measured(&blocks(40, 256), "clipping and non-finite input");

    assert!(rig.telemetry.clipped() > 0, "the loud buses never clipped");
    assert_eq!(rig.telemetry.state(), HostState::Running);
    assert!(rig.telemetry.callbacks() > 150);

    let before = Arc::strong_count(&rig.shared.a);
    let mut collected = 0;
    let events = heap_events_during(|| collected = rig.engine.collect_retired());
    assert_eq!(collected, 1);
    assert!(
        events > 0,
        "freeing a replaced plan happens here and frees memory"
    );
    assert_eq!(Arc::strong_count(&rig.shared.a), before - 3);

    let pump = rig.driver.finish();
    let events = heap_events_during(|| drop(pump));
    assert!(
        events > 0,
        "the pump is dropped here, on the control thread"
    );
    assert_eq!(Arc::strong_count(&rig.telemetry), 1);
}

#[test]
fn a_stereo_f32_pump_makes_no_heap_events_through_a_busy_session() {
    walk_through_every_change(PumpConfig::new(DeviceFormat::F32, 2), 0.25_f32, false);
}

#[test]
fn a_staged_f32_mono_pump_makes_no_heap_events_through_a_busy_session() {
    let config = PumpConfig {
        stage_frames: 300,
        ..PumpConfig::new(DeviceFormat::F32, 1)
    };
    walk_through_every_change(config, 0.25_f32, false);
}

#[test]
fn an_i16_pump_with_dither_makes_no_heap_events_through_a_busy_session() {
    walk_through_every_change(PumpConfig::new(DeviceFormat::I16, 2), 4_321_i16, false);
}

#[test]
fn an_i32_six_channel_pump_makes_no_heap_events_through_a_busy_session() {
    let config = PumpConfig {
        stage_frames: 1_000,
        ..PumpConfig::new(DeviceFormat::I32, 6)
    };
    walk_through_every_change(config, 99_i32, false);
}

#[test]
fn the_real_monotonic_clock_costs_no_heap_events_either() {
    walk_through_every_change(PumpConfig::new(DeviceFormat::I16, 2), 4_321_i16, true);
}

mod midi_common;

use midi_common::{midi_rig, MidiRig};
use purloom_engine::{MidiSender, MAX_MIDI_PORTS};

fn flood(clock: &ManualClock, senders: &mut [MidiSender], base: u64, pushes: usize, seed: u64) {
    let mut rng = common::Rng::new(seed + 1);
    for (port, sender) in senders.iter_mut().enumerate() {
        for index in 0..pushes {
            clock.set(base + index as u64 * 1_000 + port as u64);
            let channel = rng.below(16) as u8;
            let pitch = 24 + rng.below(73) as u8;
            let velocity = 1 + rng.below(127) as u8;
            match rng.below(16) {
                0..=5 => sender.push_raw(&[0x90 | channel, pitch, velocity]),
                6..=8 => sender.push_raw(&[0x80 | channel, pitch, 64]),
                9 => {
                    sender.push_raw(&[0xB0 | channel, 64, if rng.below(2) == 0 { 127 } else { 0 }])
                }
                10 => sender.push_raw(&[0xB0 | channel, 123, 0]),
                11 => sender.push_raw(&[0xB0 | channel, 120, 0]),
                12 => sender.push_raw(&[0xC0 | channel, 0]),
                13 => sender.push_raw(&[0x90 | channel, 200, 1]),
                14 => sender.push_raw(&[0x40]),
                _ => sender.push_raw(&[0x90 | channel, pitch, 0]),
            }
        }
    }
}

fn flood_through_a_pump<T: DeviceSample + Send + 'static>(config: PumpConfig, poison: T) {
    let shared = Shared::new();
    let MidiRig {
        mut engine,
        pump,
        mut ports,
        telemetry,
        clock,
    } = midi_rig(common::config(), shared.first_plan(), config);
    let mut senders: Vec<MidiSender> = (0..MAX_MIDI_PORTS)
        .map(|slot| ports.take_sender(slot).unwrap())
        .collect();
    engine.play().unwrap();
    let driver = SimDriver::start(
        pump,
        usize::from(config.channels),
        common::RATE,
        poison,
        Some(clock.clone()),
        Some(heap_events),
    );
    let clips = Arc::strong_count(&shared.a);
    let telemetry_count = Arc::strong_count(&telemetry);
    let clock_count = Arc::strong_count(&clock);
    let ragged = [
        Callback::frames(1),
        Callback::frames(63),
        Callback::ragged(481, 1),
        Callback::frames(4_097),
        Callback::ragged(2_048, 1),
        Callback::frames(1),
    ];
    for round in 0..4_u64 {
        let base = 1_000_000_000 + round * 5_000_000_000;
        let pushing = heap_events_during(|| flood(&clock, &mut senders, base, 1_500, round));
        assert_eq!(pushing, 0, "round {round}: heap events on the MIDI thread");
        clock.set(base + 3_000_000_000);
        let script: Vec<Callback> = match round {
            0 => blocks(60, 128),
            1 => ragged.iter().copied().cycle().take(60).collect(),
            2 => blocks(30, 1_000),
            _ => blocks(300, 1),
        };
        shared.seen.store(0, Ordering::Relaxed);
        shared.lowest.store(usize::MAX, Ordering::Relaxed);
        let run = driver.run(&script);
        assert_eq!(
            run.heap_events, 0,
            "round {round}: heap events on the audio thread"
        );
        assert_ne!(run.thread, thread::current().id());
        assert_eq!(Arc::strong_count(&shared.a), clips, "round {round}");
        assert_eq!(
            Arc::strong_count(&telemetry),
            telemetry_count,
            "round {round}"
        );
        assert_eq!(Arc::strong_count(&clock), clock_count, "round {round}");
        assert_eq!(shared.seen.load(Ordering::Relaxed), clips, "round {round}");
        assert_eq!(
            shared.lowest.load(Ordering::Relaxed),
            clips,
            "round {round}"
        );
    }
    let (accepted, dropped) = (telemetry.midi_accepted(), telemetry.midi_dropped());
    let (unsupported, invalid) = (telemetry.midi_unsupported(), telemetry.midi_invalid());
    assert!(accepted > 8_000 && dropped > 0, "{accepted} {dropped}");
    assert!(unsupported > 0 && invalid > 0);
    assert!(
        telemetry.midi_late() > 0,
        "the flood never produced a late event"
    );
    assert_eq!(
        accepted + dropped + unsupported + invalid,
        4 * MAX_MIDI_PORTS as u64 * 1_500
    );
    assert_eq!(telemetry.state(), HostState::Running);
    drop(driver.finish());
    drop(senders);
}

#[test]
fn a_midi_flood_with_overflow_invalid_input_and_late_events_makes_no_heap_events_on_either_thread()
{
    flood_through_a_pump(PumpConfig::new(DeviceFormat::F32, 2), 0.25_f32);
}

#[test]
fn a_midi_flood_through_a_staged_converting_pump_makes_no_heap_events_either() {
    let config = PumpConfig {
        stage_frames: 300,
        ..PumpConfig::new(DeviceFormat::I16, 1)
    };
    flood_through_a_pump(config, 4_321_i16);
}

struct Allocating;

impl StereoEffect for Allocating {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let scratch = vec![0_u8; 64];
        std::hint::black_box(&scratch);
    }
}

#[test]
fn the_probe_inside_the_driver_thread_does_see_an_allocation_made_in_the_chain() {
    let pcm = common::mono(&common::noise(1_000, 3));
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(Allocating)],
        [1.0, 1.0],
    )]);
    let clock = Arc::new(ManualClock::new(0));
    let (mut engine, pump) = pump_on(plan, PumpConfig::new(DeviceFormat::F32, 2), clock.clone());
    engine.play().unwrap();
    let driver = SimDriver::start(
        pump,
        2,
        common::RATE,
        0.5_f32,
        Some(clock),
        Some(heap_events),
    );
    let run = driver.run(&blocks(3, 64));
    assert_eq!(run.heap_events, 6);
    drop(driver.finish());
}

struct Bomb {
    calls: usize,
    explode_at: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        self.calls += 1;
        if self.calls == self.explode_at {
            resume_unwind(Box::new("bomb"));
        }
    }
}

#[test]
fn after_a_panic_the_callbacks_make_no_heap_events_and_before_it_none_either() {
    let pcm = common::mono(&common::noise(30_000, 3));
    let plan = common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(Bomb {
            calls: 0,
            explode_at: 4,
        })],
        [0.5, 0.5],
    )]);
    let clock = Arc::new(ManualClock::new(0));
    let config = PumpConfig {
        stage_frames: 32,
        ..PumpConfig::new(DeviceFormat::I16, 2)
    };
    let (mut engine, pump) = pump_on(plan, config, clock.clone());
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let driver = SimDriver::start(pump, 2, common::RATE, 9_i16, Some(clock), Some(heap_events));
    let before = driver.run(&blocks(1, 96));
    assert_eq!(before.heap_events, 0);
    assert_eq!(telemetry.state(), HostState::Running);
    let faulting = driver.run(&blocks(1, 96));
    assert!(faulting.heap_events > 0, "the panic machinery allocates");
    assert!(faulting.output.iter().all(|code| *code == 0));
    assert_eq!(telemetry.state(), HostState::Faulted);
    for round in 0..20 {
        let silent = driver.run(&[Callback::frames(64), Callback::ragged(33, 1)]);
        assert_eq!(silent.heap_events, 0, "round {round}");
        assert!(silent.output.iter().all(|code| *code == 0));
    }
    drop(driver.finish());
}

#[test]
fn a_callback_of_the_wrong_sample_type_makes_no_heap_events() {
    let pcm = common::mono(&common::noise(3_000, 3));
    let plan = common::plan(vec![common::bus(
        1,
        vec![common::whole(&pcm, 0)],
        [0.5, 0.5],
    )]);
    let clock = Arc::new(ManualClock::new(0));
    let (mut engine, pump) = pump_on(plan, PumpConfig::new(DeviceFormat::I16, 2), clock.clone());
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let driver: SimDriver<f32> =
        SimDriver::start(pump, 2, common::RATE, 0.5, Some(clock), Some(heap_events));
    let run = driver.run(&blocks(10, 64));
    assert_eq!(run.heap_events, 0);
    assert!(run.output.iter().all(|x| x.to_bits() == 0));
    assert_eq!(telemetry.state(), HostState::Faulted);
    drop(driver.finish());
    let _: Option<Pump> = None;
}

use std::sync::atomic::AtomicBool;

use purloom_engine::{host_pair, DriverEvent, HostControl};

struct Reporter(Arc<Telemetry>);

impl StereoEffect for Reporter {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        self.0.report(DriverEvent::XRUN);
    }
}

fn reporting_plan(shared: &Shared, telemetry: &Arc<Telemetry>) -> RenderPlan {
    let mut buses = shared.buses(false, false);
    buses.push(common::bus_with(
        9,
        vec![common::whole(&shared.b, 0)],
        vec![Box::new(Reporter(Arc::clone(telemetry)))],
        [0.1, 0.1],
    ));
    common::notes_plan()
        .with_buses(common::RATE, buses)
        .unwrap()
}

struct HostRig {
    shared: Shared,
    control: HostControl,
    driver: SimDriver<f32>,
    telemetry: Arc<Telemetry>,
}

impl HostRig {
    fn start(config: PumpConfig) -> Self {
        let shared = Shared::new();
        let clock = Arc::new(ManualClock::new(0));
        let (control, pump) =
            host_pair(common::config(), config, shared.first_plan(), clock.clone()).unwrap();
        let telemetry = control.telemetry();
        let driver = SimDriver::start(
            pump,
            usize::from(config.channels),
            common::RATE,
            0.25_f32,
            Some(clock),
            Some(heap_events),
        );
        Self {
            shared,
            control,
            driver,
            telemetry,
        }
    }

    fn measured(&self, script: &[Callback], label: &str) -> Run<f32> {
        self.shared.seen.store(0, Ordering::Relaxed);
        self.shared.lowest.store(usize::MAX, Ordering::Relaxed);
        let clips = Arc::strong_count(&self.shared.a);
        let telemetry = Arc::strong_count(&self.telemetry);
        let run = self.driver.run(script);
        assert_eq!(
            run.heap_events, 0,
            "{label}: heap events on the audio thread"
        );
        assert_ne!(run.thread, thread::current().id(), "{label}");
        assert_eq!(
            Arc::strong_count(&self.shared.a),
            clips,
            "{label}: clip buffer count"
        );
        assert_eq!(
            Arc::strong_count(&self.telemetry),
            telemetry,
            "{label}: telemetry count"
        );
        assert_eq!(
            self.shared.seen.load(Ordering::Relaxed),
            clips,
            "{label}: highest count in the chain"
        );
        assert_eq!(
            self.shared.lowest.load(Ordering::Relaxed),
            clips,
            "{label}: lowest count in the chain"
        );
        run
    }
}

fn walk_through_the_transport(config: PumpConfig) {
    let mut rig = HostRig::start(config);
    rig.control.set_loop(Some(500..2_600)).unwrap();
    rig.control.play().unwrap();
    rig.measured(&blocks(20, 128), "play from a stopped transport");
    rig.control.seek(1_234).unwrap();
    rig.measured(&blocks(20, 128), "seek while playing");
    rig.control.stop().unwrap();
    rig.measured(&blocks(20, 128), "stop");
    rig.control.play().unwrap();
    rig.measured(&blocks(10, 128), "play after a stop");
    for target in 0..16 {
        rig.control.seek(100 * target).unwrap();
    }
    rig.measured(&blocks(20, 128), "a storm of sixteen seeks");
    rig.control.stop().unwrap();
    rig.measured(&blocks(2, 128), "a stop starts a ramp");
    rig.control.play().unwrap();
    rig.control.seek(77).unwrap();
    rig.measured(&blocks(2, 128), "requests merged into a running ramp");
    rig.control.stop().unwrap();
    rig.measured(&blocks(20, 128), "the merged requests execute");
    rig.control.play().unwrap();
    rig.measured(&blocks(10, 128), "play again");

    for _ in 0..16 {
        rig.control.seek(5).unwrap();
    }
    assert!(rig.control.stop().is_err());
    rig.measured(&blocks(3, 128), "a full queue drains");

    rig.telemetry
        .report(DriverEvent::LOST | DriverEvent::REBUILD);
    rig.measured(&blocks(3, 128), "events reported from outside");
    let reporting = reporting_plan(&rig.shared, &rig.telemetry);
    rig.control.swap_plan(reporting).unwrap();
    rig.measured(
        &blocks(10, 128),
        "a plan reporting from inside the callback",
    );
    rig.control.seek(0).unwrap();
    rig.measured(&blocks(10, 128), "seek with a reporting plan");

    let before = Arc::strong_count(&rig.shared.a);
    let mut report = Default::default();
    let events = heap_events_during(|| report = rig.control.poll());
    assert_eq!(report.collected, 1);
    assert!(events > 0, "the replaced plan is freed in poll");
    assert_eq!(Arc::strong_count(&rig.shared.a), before - 3);
    assert_eq!(
        report.events,
        DriverEvent::LOST | DriverEvent::REBUILD | DriverEvent::XRUN
    );
    assert!(!report.faulted);
    assert_eq!(rig.telemetry.state(), HostState::Running);
    assert_eq!(rig.telemetry.transport_requests(), 42);

    let HostRig {
        shared: _shared,
        control,
        driver,
        telemetry,
    } = rig;
    drop(driver.finish());
    assert_eq!(control.shutdown(), 0);
    assert_eq!(Arc::strong_count(&telemetry), 1);
}

#[test]
fn transport_ramps_seek_storms_and_event_reports_make_no_heap_events_on_the_audio_thread() {
    walk_through_the_transport(PumpConfig::new(DeviceFormat::F32, 2));
}

#[test]
fn the_same_walk_makes_no_heap_events_in_a_staged_mono_pump_either() {
    let config = PumpConfig {
        stage_frames: 200,
        ..PumpConfig::new(DeviceFormat::F32, 1)
    };
    walk_through_the_transport(config);
}

#[test]
fn the_same_walk_makes_no_heap_events_without_the_de_click() {
    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    walk_through_the_transport(config);
}

#[test]
fn a_control_thread_hammering_the_queue_and_the_event_bits_costs_the_audio_thread_nothing() {
    let shared = Shared::new();
    let clock = Arc::new(ManualClock::new(0));
    let (control, pump) = host_pair(
        common::config(),
        PumpConfig::new(DeviceFormat::F32, 2),
        shared.first_plan(),
        clock.clone(),
    )
    .unwrap();
    let telemetry = control.telemetry();
    let driver = SimDriver::start(
        pump,
        2,
        common::RATE,
        0.25_f32,
        Some(clock),
        Some(heap_events),
    );
    let done = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let hammer = {
        let done = Arc::clone(&done);
        let started = Arc::clone(&started);
        let telemetry = Arc::clone(&telemetry);
        thread::spawn(move || {
            let mut control = control;
            let mut count = 0_u64;
            while !done.load(Ordering::Acquire) {
                let _ = match count % 6 {
                    0 => control.play(),
                    1 => control.seek(((count * 37) % 5_000) as i64),
                    2 => control.stop(),
                    3 => control.seek(100),
                    4 => control.play(),
                    _ => control.seek(0),
                };
                telemetry.report(DriverEvent::XRUN);
                started.store(true, Ordering::Release);
                count += 1;
                thread::yield_now();
            }
            control
        })
    };
    while !started.load(Ordering::Acquire) {
        thread::yield_now();
    }
    let run = driver.run(&blocks(2_000, 64));
    done.store(true, Ordering::Release);
    let mut control = hammer.join().unwrap();
    assert_eq!(run.heap_events, 0);
    assert_eq!(telemetry.callbacks(), 2_000);
    assert_eq!(telemetry.state(), HostState::Running);
    assert_eq!(control.poll().events, DriverEvent::XRUN);
    drop(driver.finish());
    drop(control);
}

#[test]
fn capture_callback_is_heap_quiet_with_channel_selection_overflow_and_partial_stop() {
    use purloom_engine::{capture_queue, CaptureSpec};

    let spec = CaptureSpec::new(3, &[2, 0]).unwrap();
    let (mut input, mut reader) = capture_queue(spec, 48_000, 2);
    let samples = [1_i16, 9, 2, 3, 9, 4, 5, 9, 6];
    assert_eq!(
        heap_events_during(|| input.push(1_000, &samples, f32::from)),
        0
    );
    assert_eq!(reader.first_sample_ns(), Some(1_000));
    assert_eq!(reader.dropped(), 1);
    assert_eq!(reader.pop(), Some([2.0, 1.0]));
    assert_eq!(reader.pop(), Some([4.0, 3.0]));
    assert_eq!(reader.pop(), None);
    reader.stop_at(100_000);
    assert_eq!(
        heap_events_during(|| input.push(70_000, &samples, f32::from)),
        0
    );
    assert!(reader.ended());
    assert_eq!(reader.pop(), Some([2.0, 1.0]));
    assert_eq!(reader.pop(), Some([4.0, 3.0]));
    assert_eq!(reader.pop(), None);
    assert_eq!(reader.dropped(), 1);
}

#[test]
fn output_clock_publishes_playback_time_for_the_frame_after_the_block() {
    use purloom_engine::OutputAnchor;

    let clock = Arc::new(ManualClock::new(20_000_000));
    let config = PumpConfig::new(DeviceFormat::F32, 2);
    let (mut engine, mut pump) = pump_on(common::plan(Vec::new()), config, clock.clone());
    let telemetry = pump.telemetry();
    let mut out = [0.0_f32; 96];
    assert_eq!(telemetry.output_anchor(), None);
    engine.seek(960).unwrap();
    engine.play().unwrap();
    assert_eq!(
        heap_events_during(|| pump.render_with_output_delay(&mut out, 3_000_000)),
        0
    );
    let first = OutputAnchor {
        frame: 1008,
        time_ns: 24_000_000,
    };
    assert_eq!(telemetry.output_anchors(), Some((first, first)));
    clock.set(50_000_000);
    pump.render(&mut out);
    let latest = OutputAnchor {
        frame: 1056,
        time_ns: 51_000_000,
    };
    assert_eq!(telemetry.output_anchors(), Some((first, latest)));
    assert_eq!(telemetry.output_anchor(), Some(latest));
    engine.stop().unwrap();
    pump.render(&mut out);
    assert_eq!(telemetry.output_anchors(), None);

    engine.seek(1920).unwrap();
    engine.play().unwrap();
    clock.set(60_000_000);
    pump.render(&mut out);
    let restarted = OutputAnchor {
        frame: 1968,
        time_ns: 61_000_000,
    };
    assert_eq!(telemetry.output_anchors(), Some((restarted, restarted)));
}

fn live_click_on_empty_project(channels: u16) {
    use purloom_devices::ModuleRegistry;
    use purloom_engine::{compile_live, CueMix};

    const BEAT: usize = 24_000;
    const TAIL: usize = 4_096;
    let studio = compile_common::Studio::new();
    let compiled = compile_live(
        &studio.project,
        &mut studio.store(compile_common::BUDGET),
        &ModuleRegistry::builtin(),
        common::RATE,
    )
    .unwrap();
    let clock = Arc::new(ManualClock::new(0));
    let config = PumpConfig {
        stage_frames: 113,
        ..PumpConfig::new(DeviceFormat::F32, channels)
    };
    let (mut control, pump) =
        host_pair(common::config(), config, compiled.plan, clock.clone()).unwrap();
    let mix = CueMix {
        output_pair: (channels == 4).then_some(1),
        ..CueMix::default()
    };
    if channels == 4 {
        control.set_cue_mix(mix);
    }
    let width = usize::from(channels);
    let driver = SimDriver::start(
        pump,
        width,
        common::RATE,
        f32::NAN,
        Some(clock),
        Some(heap_events),
    );
    let render = |frames| {
        let run = driver.run_frames(&[127, 256, 19, 1_013], frames);
        assert_eq!(run.heap_events, 0, "{channels}ch metronome callback");
        assert_ne!(run.thread, thread::current().id());
        assert_eq!(run.output.len(), frames * width);
        run.output
            .chunks_exact(width)
            .map(|pair| {
                if width == 4 {
                    assert_eq!(&pair[..2], &[0.0; 2], "click leaked into master");
                }
                assert_eq!(pair[width - 2], pair[width - 1]);
                pair[width - 1].abs()
            })
            .collect::<Vec<_>>()
    };
    let silent = |pcm: &[f32]| pcm.iter().all(|&sample| sample == 0.0);
    control.set_metronome_enabled(true);
    assert!(silent(&render(257)), "click while stopped");
    control.play().unwrap();
    let pcm = render(2 * BEAT + TAIL);
    for start in [0, BEAT, 2 * BEAT] {
        assert!(
            pcm[start..start + 128].iter().any(|&v| v > 0.01),
            "missing click at {start}"
        );
        if start < 2 * BEAT {
            assert!(
                silent(&pcm[start + TAIL..start + BEAT]),
                "off-grid click after {start}"
            );
        }
    }
    let peak = pcm.iter().copied().fold(0.0_f32, f32::max);
    assert_eq!(control.cue_peaks(), [peak; 2]);
    assert_eq!(control.telemetry().take_peaks(), [0.0; 2]);
    assert_eq!(control.telemetry().position(), (2 * BEAT + TAIL) as i64);

    control.set_cue_mix(CueMix { mute: true, ..mix });
    assert!(silent(&render(BEAT)), "muted cue");
    assert_eq!(control.cue_peaks(), [0.0; 2]);
    control.set_cue_mix(mix);
    control.set_muted(true);
    assert!(silent(&render(BEAT)), "muted device");
    control.set_muted(false);
    control.set_metronome_enabled(false);
    assert!(silent(&render(BEAT)), "disabled click");
    control.set_metronome_enabled(true);
    let resumed = render(BEAT);
    assert!(
        silent(&resumed[..BEAT - TAIL]),
        "re-enable restarted the grid"
    );
    assert!(resumed[BEAT - TAIL..BEAT - TAIL + 128]
        .iter()
        .any(|&v| v > 0.01));
    assert_eq!(control.telemetry().position(), (6 * BEAT + TAIL) as i64);
    drop(driver.finish());
}

#[test]
fn live_metronome_folds_cue_into_direct_stereo_but_not_master_meters() {
    live_click_on_empty_project(2);
}

#[test]
fn live_metronome_reaches_only_the_staged_cue_pair() {
    live_click_on_empty_project(4);
}

#[test]
fn live_metronome_keeps_the_click_tail_across_an_unrelated_plan_swap() {
    use purloom_devices::ModuleRegistry;
    use purloom_engine::compile_live;

    let tail = |add_track| {
        let mut studio = compile_common::Studio::new();
        let registry = ModuleRegistry::builtin();
        let mut store = studio.store(compile_common::BUDGET);
        let mut compile = |project: &purloom_core::Project| {
            compile_live(project, &mut store, &registry, common::RATE)
                .unwrap()
                .plan
        };
        let (mut control, mut pump) = host_pair(
            common::config(),
            PumpConfig::new(DeviceFormat::F32, 2),
            compile(&studio.project),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        control.set_metronome_enabled(true);
        control.play().unwrap();
        let mut attack = [0.0_f32; 128 * 2];
        pump.render(&mut attack);
        assert!(attack.iter().any(|v| v.abs() > 0.01));
        if add_track {
            studio.track();
            control.swap_plan(compile(&studio.project)).unwrap();
        }
        let mut pcm = vec![0.0_f32; 2_000 * 2];
        assert_eq!(heap_events_during(|| pump.render(&mut pcm)), 0);
        pcm
    };
    let expected = tail(false);
    let edited = tail(true);
    assert!(expected.iter().any(|v| v.abs() > 0.01));
    if let Some(i) = edited.iter().zip(&expected).position(|(a, b)| a != b) {
        panic!(
            "changing tracks cut the click at frame {}: {} instead of {}",
            128 + i / 2,
            edited[i],
            expected[i]
        );
    }
}
