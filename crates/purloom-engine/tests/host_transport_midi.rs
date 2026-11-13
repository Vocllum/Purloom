mod common;
mod host_common;
mod midi_common;

use std::sync::Arc;

use host_common::{assert_same, clamp_oracle, map_f32, map_i16, map_i32, ScriptedClock};
use midi_common::{
    bytes_of, events_for_block, off, on, pedal, pluck_config_at, send_at, sum_in_order, Timeline,
};
use purloom_engine::{
    transport_queue, DeviceFormat, DeviceSample, Engine, EngineConfig, HostState, Instrument,
    LiveConfig, LiveEvent, ManualClock, MidiPorts, Pump, PumpConfig, RenderPlan, Telemetry,
    Transport, TRANSPORT_QUEUE_CAPACITY,
};

const RATE: u32 = common::RATE;
const START_NS: u64 = 7_000_000;
const LEAD: usize = 1_500;
const BLOCKS: [usize; 5] = [1, 7, 64, 480, 1_024];
const RATES: [u32; 3] = [44_100, 48_000, 96_000];

fn ramp_len(rate: u32) -> usize {
    ((rate + 50) / 100) as usize
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slope {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug)]
struct Ramp {
    start: usize,
    frames: usize,
    slope: Slope,
    level: usize,
}

fn full_up(start: usize, n: usize) -> Ramp {
    Ramp {
        start,
        frames: n,
        slope: Slope::Up,
        level: 0,
    }
}

fn full_down(start: usize, n: usize) -> Ramp {
    Ramp {
        start,
        frames: n,
        slope: Slope::Down,
        level: n,
    }
}

fn numerator(ramp: &Ramp, index: usize) -> usize {
    match ramp.slope {
        Slope::Up => ramp.level + index + 1,
        Slope::Down => ramp.level - 1 - index,
    }
}

fn shaped(dry: &[f32], ramps: &[Ramp], n: usize) -> Vec<f32> {
    let mut out = dry.to_vec();
    for ramp in ramps {
        for index in 0..ramp.frames {
            let gain = numerator(ramp, index) as f32 / n as f32;
            for side in 0..2 {
                let at = 2 * (ramp.start + index) + side;
                out[at] = out[at] * gain + 0.0;
            }
        }
    }
    out
}

fn assert_exact_gains(label: &str, actual: &[f32], dry: &[f32], ramps: &[Ramp], n: usize) {
    for ramp in ramps {
        for index in 0..ramp.frames {
            let top = numerator(ramp, index);
            for side in 0..2 {
                let at = 2 * (ramp.start + index) + side;
                let want = f64::from(dry[at]) * top as f64 / n as f64;
                let got = f64::from(actual[at]);
                assert!(
                    (got - want).abs() <= 1.5e-7 * want.abs() + 1e-12,
                    "{label}: ramp frame {} side {side}: {got:e}, exact {want:e}",
                    ramp.start + index
                );
                if top == 0 {
                    assert_eq!(
                        actual[at].to_bits(),
                        0,
                        "{label}: frame {}",
                        ramp.start + index
                    );
                }
                if top == n {
                    assert_eq!(
                        actual[at].to_bits(),
                        dry[at].to_bits(),
                        "{label}: frame {}",
                        ramp.start + index
                    );
                }
            }
        }
    }
}

struct Dry {
    out: Vec<f32>,
    position: i64,
    playing: bool,
}

fn dry_render(
    config: EngineConfig,
    plan: RenderPlan,
    total: usize,
    applies: &[(usize, Transport)],
    events: &[(usize, LiveEvent)],
) -> Dry {
    let (_engine, mut processor) = Engine::new(config, plan).unwrap();
    let mut cuts: Vec<usize> = applies
        .iter()
        .map(|&(frame, _)| frame)
        .filter(|&frame| frame < total)
        .collect();
    cuts.extend([0, total]);
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = vec![0.0_f32; total * 2];
    for window in cuts.windows(2) {
        let (from, to) = (window[0], window[1]);
        for &(_, request) in applies.iter().filter(|&&(frame, _)| frame == from) {
            processor.apply_transport(request);
        }
        let local = events_for_block(events, from, to - from);
        processor.process_with(&mut out[from * 2..to * 2], &local);
    }
    for &(_, request) in applies.iter().filter(|&&(frame, _)| frame >= total) {
        processor.apply_transport(request);
    }
    Dry {
        out,
        position: processor.position(),
        playing: processor.is_playing(),
    }
}

struct Layout {
    sizes: Vec<usize>,
    marks: Vec<usize>,
    total: usize,
}

fn cut_layout(block: usize, gaps: &[usize], tail: usize) -> Layout {
    let mut sizes = Vec::new();
    let mut marks = Vec::new();
    let mut at = 0;
    for &gap in gaps {
        let least = if marks.is_empty() { 2 } else { 1 };
        let callbacks = gap.div_ceil(block).max(least);
        sizes.resize(sizes.len() + callbacks, block);
        at += callbacks * block;
        marks.push(at);
    }
    let mut left = tail;
    while left > 0 {
        let take = left.min(block);
        sizes.push(take);
        left -= take;
    }
    Layout {
        sizes,
        marks,
        total: at + tail,
    }
}

#[derive(Clone, Copy, Debug)]
struct Device {
    format: DeviceFormat,
    channels: u16,
    stage_frames: usize,
}

const DIRECT: Device = Device {
    format: DeviceFormat::F32,
    channels: 2,
    stage_frames: 4_096,
};

fn devices() -> [Device; 6] {
    [
        DIRECT,
        Device {
            format: DeviceFormat::F32,
            channels: 2,
            stage_frames: 50,
        },
        Device {
            format: DeviceFormat::F32,
            channels: 3,
            stage_frames: 50,
        },
        Device {
            format: DeviceFormat::F32,
            channels: 1,
            stage_frames: 1,
        },
        Device {
            format: DeviceFormat::I16,
            channels: 2,
            stage_frames: 37,
        },
        Device {
            format: DeviceFormat::I32,
            channels: 6,
            stage_frames: 480,
        },
    ]
}

#[derive(Debug)]
enum Output {
    F32(Vec<f32>),
    I16(Vec<i16>),
    I32(Vec<i32>),
}

fn device_view(stream: &[f32], device: Device) -> Output {
    let clamped = clamp_oracle(stream);
    let channels = usize::from(device.channels);
    match device.format {
        DeviceFormat::F32 => Output::F32(map_f32(&clamped, channels)),
        DeviceFormat::I16 => Output::I16(map_i16(&clamped, channels, 0)),
        DeviceFormat::I32 => Output::I32(map_i32(&clamped, channels)),
    }
}

fn assert_output(label: &str, expected: &Output, actual: &Output) {
    match (expected, actual) {
        (Output::F32(expected), Output::F32(actual)) => {
            common::assert_same_bits(label, expected, actual);
        }
        (Output::I16(expected), Output::I16(actual)) => assert_same(label, expected, actual),
        (Output::I32(expected), Output::I32(actual)) => assert_same(label, expected, actual),
        _ => panic!("{label}: the sample types differ"),
    }
}

fn empty_plan() -> RenderPlan {
    RenderPlan::empty()
}

#[derive(Clone, Copy)]
struct Setup {
    config: EngineConfig,
    device: Device,
    declick: bool,
    queue: bool,
    plan: fn() -> RenderPlan,
}

impl Setup {
    fn direct(config: EngineConfig) -> Self {
        Self {
            config,
            device: DIRECT,
            declick: true,
            queue: true,
            plan: empty_plan,
        }
    }

    fn with_device(self, device: Device) -> Self {
        Self { device, ..self }
    }

    fn without_declick(self) -> Self {
        Self {
            declick: false,
            ..self
        }
    }

    fn without_queue(self) -> Self {
        Self {
            queue: false,
            ..self
        }
    }

    fn with_plan(self, plan: fn() -> RenderPlan) -> Self {
        Self { plan, ..self }
    }

    fn pump_config(&self) -> PumpConfig {
        PumpConfig {
            stage_frames: self.device.stage_frames,
            declick: self.declick,
            ..PumpConfig::new(self.device.format, self.device.channels)
        }
    }
}

struct Case {
    n: usize,
    layout: Layout,
    requests: Vec<(Option<usize>, Transport)>,
    applies: Vec<(usize, Transport)>,
    ramps: Vec<Ramp>,
    events: Vec<(i64, LiveEvent)>,
}

impl Case {
    fn first(&self) -> usize {
        self.layout.marks[0]
    }

    fn absolute_events(&self) -> Vec<(usize, LiveEvent)> {
        let first = self.first() as i64;
        let mut events: Vec<(usize, LiveEvent)> = self
            .events
            .iter()
            .map(|&(relative, event)| (usize::try_from(first + relative).unwrap(), event))
            .collect();
        events.sort_by_key(|&(frame, _)| frame);
        events
    }

    fn dry(&self, setup: &Setup) -> Dry {
        dry_render(
            setup.config,
            (setup.plan)(),
            self.layout.total,
            &self.applies,
            &self.absolute_events(),
        )
    }

    fn expected(&self, setup: &Setup) -> (Vec<f32>, Dry) {
        let dry = self.dry(setup);
        (shaped(&dry.out, &self.ramps, self.n), dry)
    }
}

fn assert_every_event_matters(setup: &Setup, case: &Case) {
    let (full, _) = case.expected(setup);
    let events = case.absolute_events();
    for (skipped, event) in events.iter().enumerate() {
        let mut fewer = events.clone();
        fewer.remove(skipped);
        let dry = dry_render(
            setup.config,
            (setup.plan)(),
            case.layout.total,
            &case.applies,
            &fewer,
        );
        let without = shaped(&dry.out, &case.ramps, case.n);
        assert!(
            common::bits(&without) != common::bits(&full),
            "event {skipped} ({event:?}) changes nothing, so the test could not miss it"
        );
    }
}

struct Run<T> {
    stream: Vec<T>,
    telemetry: Arc<Telemetry>,
}

fn drive<T: DeviceSample>(setup: &Setup, case: &Case, poison: T) -> Run<T> {
    let layout = &case.layout;
    let clock = Arc::new(ManualClock::new(0));
    let (_engine, processor) = Engine::new(setup.config, (setup.plan)()).unwrap();
    let (mut requests, receiver) = transport_queue(TRANSPORT_QUEUE_CAPACITY);
    let mut pump = Pump::new(
        processor,
        setup.config.sample_rate,
        setup.pump_config(),
        clock.clone(),
    )
    .unwrap();
    if setup.queue {
        pump = pump.with_transport(receiver);
    }
    let telemetry = pump.telemetry();
    let (mut ports, consumers) = MidiPorts::new(clock.clone(), telemetry.clone());
    let mut sender = ports.take_sender(0).unwrap();
    let mut pump = pump.with_midi(consumers);

    let timeline = Timeline::new(setup.config.sample_rate, START_NS, layout.sizes.clone());
    let first = case.first() as i64;
    let mut stamped: Vec<(u64, LiveEvent)> = case
        .events
        .iter()
        .map(|&(relative, event)| {
            let frame = usize::try_from(first + relative).unwrap();
            (timeline.stamp_for(frame), event)
        })
        .collect();
    stamped.sort_by_key(|&(time, _)| time);
    for (time, event) in stamped {
        send_at(&clock, &mut sender, time, &bytes_of(event));
    }

    let channels = usize::from(setup.device.channels);
    let mut stream = Vec::with_capacity(layout.total * channels);
    let mut frame = 0;
    for (index, &size) in layout.sizes.iter().enumerate() {
        clock.set(timeline.callback_start(index));
        for &(at, request) in &case.requests {
            let due = match at {
                None => index == 0,
                Some(mark) => frame == layout.marks[mark],
            };
            if due {
                requests.send(request).unwrap();
            }
        }
        let mut buffer = vec![poison; size * channels];
        pump.render(&mut buffer);
        stream.extend_from_slice(&buffer);
        frame += size;
    }
    Run { stream, telemetry }
}

fn drive_any(setup: &Setup, case: &Case) -> (Output, Arc<Telemetry>) {
    match setup.device.format {
        DeviceFormat::F32 => {
            let run = drive(setup, case, 0.3333_f32);
            (Output::F32(run.stream), run.telemetry)
        }
        DeviceFormat::I16 => {
            let run = drive(setup, case, 4_321_i16);
            (Output::I16(run.stream), run.telemetry)
        }
        DeviceFormat::I32 => {
            let run = drive(setup, case, 99_i32);
            (Output::I32(run.stream), run.telemetry)
        }
    }
}

fn assert_counts(label: &str, telemetry: &Telemetry, case: &Case) {
    assert_eq!(
        telemetry.callbacks(),
        case.layout.sizes.len() as u64,
        "{label}"
    );
    assert_eq!(telemetry.frames(), case.layout.total as u64, "{label}");
    assert_eq!(
        telemetry.midi_accepted(),
        case.events.len() as u64,
        "{label}"
    );
    assert_eq!(telemetry.midi_dropped(), 0, "{label}");
    assert_eq!(telemetry.midi_late(), 0, "{label}");
    assert_eq!(telemetry.midi_unsupported(), 0, "{label}");
    assert_eq!(telemetry.midi_invalid(), 0, "{label}");
    assert_eq!(telemetry.state(), HostState::Running, "{label}");
}

fn assert_transport(label: &str, telemetry: &Telemetry, counts: [u64; 3], ramped: u64, dry: &Dry) {
    assert_eq!(
        telemetry.transport_requests(),
        counts[0],
        "{label}: requests"
    );
    assert_eq!(telemetry.transport_merged(), counts[1], "{label}: merged");
    assert_eq!(
        telemetry.transport_executed(),
        counts[2],
        "{label}: executed"
    );
    assert_eq!(telemetry.ramped_frames(), ramped, "{label}: ramped frames");
    assert_eq!(telemetry.position(), dry.position, "{label}: position");
    assert_eq!(telemetry.is_playing(), dry.playing, "{label}: playing");
}

fn plus(n: usize, delta: i64) -> i64 {
    n as i64 + delta
}

fn play_events(n: usize) -> Vec<(i64, LiveEvent)> {
    vec![
        (0, on(0, 60, 100)),
        (1, on(0, 62, 90)),
        (49, on(0, 64, 80)),
        (50, on(1, 65, 70)),
        (100, on(1, 67, 60)),
        (plus(n, -31), on(2, 69, 50)),
        (plus(n, -30), on(2, 71, 110)),
        (plus(n, -1), on(3, 72, 120)),
        (plus(n, 0), on(3, 74, 30)),
        (plus(n, 0), off(0, 60)),
        (plus(n, 10), on(4, 76, 100)),
        (plus(2 * n, 36), on(5, 77, 127)),
    ]
}

fn stop_events(n: usize) -> Vec<(i64, LiveEvent)> {
    vec![
        (-700, on(0, 60, 100)),
        (-300, on(1, 64, 90)),
        (-5, pedal(0, true)),
        (0, on(2, 67, 80)),
        (1, off(1, 64)),
        (100, off(0, 60)),
        (200, on(3, 69, 70)),
        (300, pedal(0, false)),
        (plus(n, -2), on(4, 71, 60)),
        (plus(n, -1), on(5, 72, 110)),
        (plus(n, 0), on(6, 74, 100)),
        (plus(n, 1), off(6, 74)),
        (plus(n, 300), on(7, 77, 90)),
        (plus(2 * n, -1), on(0, 79, 100)),
        (plus(2 * n, 0), on(1, 81, 100)),
        (plus(2 * n, 100), LiveEvent::AllSoundOff),
        (plus(2 * n, 150), on(2, 55, 100)),
    ]
}

fn play_case(rate: u32, block: usize, events: Vec<(i64, LiveEvent)>) -> Case {
    let n = ramp_len(rate);
    let layout = cut_layout(block, &[LEAD], 2 * n + 37);
    let first = layout.marks[0];
    Case {
        n,
        layout,
        requests: vec![(Some(0), Transport::Play)],
        applies: vec![(first, Transport::Play)],
        ramps: vec![full_up(first, n)],
        events,
    }
}

fn stop_case(rate: u32, block: usize, change: Transport, events: Vec<(i64, LiveEvent)>) -> Case {
    let n = ramp_len(rate);
    let layout = cut_layout(block, &[LEAD], 2 * n + 350);
    let first = layout.marks[0];
    Case {
        n,
        layout,
        requests: vec![(None, Transport::Play), (Some(0), change)],
        applies: vec![(0, Transport::Play), (first + n, change)],
        ramps: vec![full_up(0, n), full_down(first, n), full_up(first + n, n)],
        events,
    }
}

fn cancel_case(rate: u32, block: usize) -> Case {
    let n = ramp_len(rate);
    let layout = cut_layout(block, &[LEAD, 100], 2 * n + 350);
    let first = layout.marks[0];
    assert!(layout.marks[1] - first < n);
    Case {
        n,
        layout,
        requests: vec![
            (None, Transport::Play),
            (Some(0), Transport::Stop),
            (Some(1), Transport::Play),
        ],
        applies: vec![(0, Transport::Play), (first + n, Transport::Play)],
        ramps: vec![full_up(0, n), full_down(first, n), full_up(first + n, n)],
        events: stop_events(n),
    }
}

fn interrupt_events(k: usize) -> Vec<(i64, LiveEvent)> {
    let k = k as i64;
    vec![
        (-150, on(0, 60, 100)),
        (-1, on(1, 64, 90)),
        (0, on(2, 67, 80)),
        (k / 2, on(3, 69, 70)),
        (k - 1, on(4, 71, 110)),
        (k, on(5, 72, 100)),
        (k + 1, off(5, 72)),
        (k + 40, on(6, 76, 100)),
    ]
}

fn interrupt_case(rate: u32, block: usize) -> Case {
    let n = ramp_len(rate);
    let first = 200_usize.div_ceil(block) * block;
    assert!(first < n);
    let layout = cut_layout(block, &[200], first + n + 100);
    assert_eq!(layout.marks[0], first);
    let partial_up = Ramp {
        start: 0,
        frames: first,
        slope: Slope::Up,
        level: 0,
    };
    let partial_down = Ramp {
        start: first,
        frames: first,
        slope: Slope::Down,
        level: first,
    };
    Case {
        n,
        layout,
        requests: vec![(None, Transport::Play), (Some(0), Transport::Stop)],
        applies: vec![(0, Transport::Play), (2 * first, Transport::Stop)],
        ramps: vec![partial_up, partial_down, full_up(2 * first, n)],
        events: interrupt_events(first),
    }
}

fn cut_case(rate: u32, block: usize) -> Case {
    let n = ramp_len(rate);
    let layout = cut_layout(block, &[LEAD], 2 * n + 350);
    let first = layout.marks[0];
    Case {
        n,
        layout,
        requests: vec![(None, Transport::Play), (Some(0), Transport::Stop)],
        applies: vec![(0, Transport::Play), (first, Transport::Stop)],
        ramps: Vec::new(),
        events: stop_events(n),
    }
}

fn steady_case(rate: u32, block: usize) -> Case {
    let n = ramp_len(rate);
    Case {
        n,
        layout: cut_layout(block, &[LEAD], 2 * n + 37),
        requests: Vec::new(),
        applies: Vec::new(),
        ramps: Vec::new(),
        events: play_events(n),
    }
}

fn stopped_seek_case(rate: u32, block: usize) -> Case {
    let layout = cut_layout(block, &[LEAD], 400);
    let first = layout.marks[0];
    Case {
        n: ramp_len(rate),
        layout,
        requests: vec![(Some(0), Transport::Seek(1_000))],
        applies: vec![(first, Transport::Seek(1_000))],
        ramps: Vec::new(),
        events: vec![
            (-10, on(0, 60, 100)),
            (-1, on(1, 64, 100)),
            (0, on(2, 67, 100)),
            (5, off(2, 67)),
            (100, on(3, 69, 100)),
        ],
    }
}

fn bell_config(rate: u32) -> EngineConfig {
    EngineConfig {
        voices: 32,
        live: LiveConfig {
            instrument: Instrument::Bell,
            ..LiveConfig::default()
        },
        ..EngineConfig::new(rate)
    }
}

fn once_events(offsets: &[i64]) -> Vec<(i64, LiveEvent)> {
    offsets
        .iter()
        .enumerate()
        .map(|(index, &offset)| {
            let channel = (index % 16) as u8;
            let pitch = 48 + 3 * index as u8;
            let velocity = 40 + 5 * index as u8;
            (offset, on(channel, pitch, velocity))
        })
        .collect()
}

fn once_play_offsets(n: usize) -> Vec<i64> {
    vec![
        0,
        0,
        1,
        49,
        50,
        99,
        100,
        plus(n, -31),
        plus(n, -30),
        plus(n, -1),
        plus(n, 0),
        plus(n, 1),
        plus(n, 10),
        plus(2 * n, -1),
        plus(2 * n, 0),
        plus(2 * n, 36),
    ]
}

fn once_stop_offsets(n: usize) -> Vec<i64> {
    vec![
        -300,
        -1,
        0,
        1,
        49,
        50,
        100,
        plus(n, -31),
        plus(n, -30),
        plus(n, -1),
        plus(n, 0),
        plus(n, 1),
        plus(2 * n, -1),
        plus(2 * n, 0),
        plus(2 * n, 1),
        plus(2 * n, 30),
    ]
}

fn sum_of_single_events(setup: &Setup, case: &Case) -> Vec<f32> {
    let parts: Vec<Vec<f32>> = case
        .absolute_events()
        .iter()
        .map(|&one| {
            dry_render(
                setup.config,
                (setup.plan)(),
                case.layout.total,
                &case.applies,
                &[one],
            )
            .out
        })
        .collect();
    let refs: Vec<&[f32]> = parts.iter().map(Vec::as_slice).collect();
    sum_in_order(&refs)
}

fn check_case(label: &str, setup: &Setup, case: &Case, expected: &[f32]) -> Arc<Telemetry> {
    let (output, telemetry) = drive_any(setup, case);
    assert_output(label, &device_view(expected, setup.device), &output);
    assert_counts(label, &telemetry, case);
    telemetry
}

type CaseMaker = fn(usize) -> Case;

fn once_play_case(block: usize) -> Case {
    let n = ramp_len(RATE);
    play_case(RATE, block, once_events(&once_play_offsets(n)))
}

fn once_stop_case(block: usize) -> Case {
    let n = ramp_len(RATE);
    stop_case(
        RATE,
        block,
        Transport::Stop,
        once_events(&once_stop_offsets(n)),
    )
}

fn f32_stream(output: Output) -> Vec<f32> {
    match output {
        Output::F32(stream) => stream,
        other => panic!("the direct device is f32, got {other:?}"),
    }
}

#[test]
fn the_start_ramp_multiplies_live_notes_frame_by_frame_and_the_steady_state_leaves_them_alone() {
    for rate in RATES {
        let n = ramp_len(rate);
        let block = 2 * n + 37;
        let case = play_case(rate, block, play_events(n));
        let setup = Setup::direct(pluck_config_at(rate, 16));
        let first = case.first();
        let label = format!("rate {rate}");
        assert_eq!(case.layout.sizes.len(), first / block + 1);
        assert_every_event_matters(&setup, &case);
        let (expected, dry) = case.expected(&setup);
        assert!(expected[2 * first..]
            .iter()
            .any(|sample| sample.abs() > 0.05));

        let (output, telemetry) = drive_any(&setup, &case);
        assert_output(&label, &device_view(&expected, DIRECT), &output);
        let stream = f32_stream(output);
        assert_exact_gains(&label, &stream, &dry.out, &case.ramps, n);
        assert_counts(&label, &telemetry, &case);
        assert_transport(&label, &telemetry, [1, 0, 1], n as u64, &dry);

        assert!(stream[..2 * first]
            .iter()
            .all(|sample| sample.to_bits() == 0));
        assert!(stream[2 * first..2 * first + 2]
            .iter()
            .all(|sample| *sample != 0.0));
        let clamped = clamp_oracle(&dry.out);
        let last_ramped = 2 * (first + n - 1);
        assert_eq!(
            stream[last_ramped].to_bits(),
            clamped[last_ramped].to_bits()
        );
        common::assert_same_bits(
            &label,
            &clamped[2 * (first + n)..],
            &stream[2 * (first + n)..],
        );
    }
}

#[test]
fn a_stop_ramps_live_notes_down_releases_them_when_it_acts_and_ramps_the_later_ones_up() {
    for rate in RATES {
        let n = ramp_len(rate);
        let setup = Setup::direct(pluck_config_at(rate, 16));
        let case = stop_case(rate, 2 * n + 350, Transport::Stop, stop_events(n));
        assert_every_event_matters(&setup, &case);
        let (expected, dry) = case.expected(&setup);
        let first = case.first();
        let label = format!("rate {rate}");
        let (output, telemetry) = drive_any(&setup, &case);
        assert_output(&label, &device_view(&expected, DIRECT), &output);
        let stream = f32_stream(output);
        assert_exact_gains(&label, &stream, &dry.out, &case.ramps, n);
        assert_counts(&label, &telemetry, &case);
        assert_transport(&label, &telemetry, [2, 0, 2], 3 * n as u64, &dry);
        assert!(!dry.playing);
        assert_eq!(dry.position, (first + n) as i64);
        assert_eq!(stream[2 * (first + n - 1)].to_bits(), 0);
        assert_eq!(stream[2 * (first + n - 1) + 1].to_bits(), 0);
    }
}

#[test]
fn the_stop_gives_the_same_stream_for_every_callback_size_and_device_layout() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    let layouts = [devices()[0], devices()[2], devices()[3], devices()[4]];
    for block in BLOCKS {
        let case = stop_case(RATE, block, Transport::Stop, stop_events(n));
        let (expected, dry) = case.expected(&setup);
        for device in layouts {
            let label = format!("block {block}, {device:?}");
            let telemetry = check_case(&label, &setup.with_device(device), &case, &expected);
            assert_transport(&label, &telemetry, [2, 0, 2], 3 * n as u64, &dry);
        }
    }
}

#[test]
fn a_seek_ramps_live_notes_like_a_stop_and_then_plays_on_from_the_target() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    for block in BLOCKS {
        let case = stop_case(RATE, block, Transport::Seek(10_000), stop_events(n));
        let (expected, dry) = case.expected(&setup);
        let label = format!("seek, block {block}");
        let telemetry = check_case(&label, &setup, &case, &expected);
        assert_transport(&label, &telemetry, [2, 0, 2], 3 * n as u64, &dry);
        assert!(dry.playing);
        assert_eq!(
            dry.position,
            10_000 + (case.layout.total - case.first() - n) as i64
        );
    }
}

#[test]
fn live_notes_and_plan_notes_share_the_same_ramps() {
    let n = ramp_len(RATE);
    let silent = Setup::direct(pluck_config_at(RATE, 16));
    let setup = silent.with_plan(common::notes_plan);
    for block in BLOCKS {
        let case = stop_case(RATE, block, Transport::Stop, stop_events(n));
        let (expected, dry) = case.expected(&setup);
        let label = format!("plan, block {block}");
        let telemetry = check_case(&label, &setup, &case, &expected);
        assert_transport(&label, &telemetry, [2, 0, 2], 3 * n as u64, &dry);
        assert_ne!(
            common::bits(&dry.out),
            common::bits(&case.dry(&silent).out),
            "the plan adds nothing, so this test would not see it"
        );
    }
}

#[test]
fn a_stop_cancelled_by_a_play_inside_the_ramp_dips_the_live_notes_without_releasing_them() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    assert_every_event_matters(&setup, &cancel_case(RATE, 64));
    for block in [1, 7, 64] {
        let case = cancel_case(RATE, block);
        let (expected, dry) = case.expected(&setup);
        let label = format!("cancel, block {block}");
        let telemetry = check_case(&label, &setup, &case, &expected);
        assert_transport(&label, &telemetry, [3, 1, 2], 3 * n as u64, &dry);
        assert!(dry.playing);
        assert_eq!(dry.position, case.layout.total as i64);
    }
}

#[test]
fn a_stop_during_the_start_ramp_ramps_live_notes_down_from_where_the_gain_is() {
    for rate in RATES {
        let n = ramp_len(rate);
        let setup = Setup::direct(pluck_config_at(rate, 16));
        assert_every_event_matters(&setup, &interrupt_case(rate, 64));
        for block in [1, 7, 50, 64] {
            let case = interrupt_case(rate, block);
            let (expected, dry) = case.expected(&setup);
            let first = case.first();
            let label = format!("interrupt, rate {rate}, block {block}");
            let telemetry = check_case(&label, &setup, &case, &expected);
            assert_transport(&label, &telemetry, [2, 0, 2], (2 * first + n) as u64, &dry);
            assert_eq!(dry.position, (2 * first) as i64);
        }
    }
}

#[test]
fn the_same_events_sound_the_same_for_every_callback_size_and_device_layout() {
    let n = ramp_len(RATE);
    let big_block = 2 * n + 37;
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    let big = play_case(RATE, big_block, play_events(n));
    let big_stream = f32_stream(drive_any(&setup, &big).0);
    let big_window = &big_stream[2 * big.first()..2 * (big.first() + big_block)];
    assert!(big_window.iter().any(|sample| sample.abs() > 0.05));

    for block in BLOCKS {
        let case = play_case(RATE, block, play_events(n));
        let (expected, dry) = case.expected(&setup);
        let first = case.first();
        for device in devices() {
            let label = format!("block {block}, {device:?}");
            let telemetry = check_case(&label, &setup.with_device(device), &case, &expected);
            assert_transport(&label, &telemetry, [1, 0, 1], n as u64, &dry);
        }
        let stream = f32_stream(drive_any(&setup, &case).0);
        common::assert_same_bits(
            &format!("block {block} against the single callback"),
            big_window,
            &stream[2 * first..2 * (first + big_block)],
        );
    }
}

#[test]
fn every_note_on_sounds_exactly_once_whatever_the_callback_size_and_the_device_layout() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(bell_config(RATE));
    let layouts = [devices()[0], devices()[2], devices()[4]];
    let makers: [(&str, CaseMaker); 2] = [("play", once_play_case), ("stop", once_stop_case)];
    for (name, make) in makers {
        for block in BLOCKS {
            let case = make(block);
            let whole = case.dry(&setup);
            let parts = sum_of_single_events(&setup, &case);
            common::assert_same_bits(
                &format!("{name}, block {block}: one voice per event"),
                &parts,
                &whole.out,
            );
            assert!(whole.out.iter().any(|sample| sample.abs() > 0.02));
            let expected = shaped(&parts, &case.ramps, n);
            for device in layouts {
                let label = format!("{name}, block {block}, {device:?}");
                let telemetry = check_case(&label, &setup.with_device(device), &case, &expected);
                assert_eq!(telemetry.midi_accepted(), 16, "{label}");
            }
        }
    }
}

#[test]
fn without_the_de_click_events_and_requests_act_at_once_and_the_stream_is_the_dry_one() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16)).without_declick();
    let layouts = [devices()[0], devices()[2]];
    for block in BLOCKS {
        let case = cut_case(RATE, block);
        let (expected, dry) = case.expected(&setup);
        assert!(expected.iter().any(|sample| sample.abs() > 0.05));
        for device in layouts {
            let label = format!("no de-click, block {block}, {device:?}");
            let telemetry = check_case(&label, &setup.with_device(device), &case, &expected);
            assert_transport(&label, &telemetry, [2, 0, 2], 0, &dry);
        }
    }
    let ramped = stop_case(RATE, 64, Transport::Stop, stop_events(n))
        .expected(&setup)
        .0;
    let at_once = cut_case(RATE, 64).expected(&setup).0;
    assert_ne!(common::bits(&ramped), common::bits(&at_once));
}

#[test]
fn events_alone_are_the_dry_stream_with_the_de_click_without_it_and_without_a_request_queue() {
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    assert_every_event_matters(&setup, &steady_case(RATE, 64));
    for block in BLOCKS {
        let case = steady_case(RATE, block);
        let (expected, dry) = case.expected(&setup);
        let variants = [
            ("de-click", setup),
            ("no de-click", setup.without_declick()),
            ("no queue", setup.without_queue()),
            ("staged", setup.with_device(devices()[2])),
        ];
        for (name, variant) in variants {
            let label = format!("{name}, block {block}");
            let telemetry = check_case(&label, &variant, &case, &expected);
            assert_transport(&label, &telemetry, [0, 0, 0], 0, &dry);
        }
    }
}

#[test]
fn an_event_in_the_callback_that_takes_a_stop_is_rendered_inside_the_ramp() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    for block in [64, 480, 997, 1_024] {
        let last = block as i64 - 1;
        let events = vec![
            (-1, on(0, 60, 100)),
            (0, on(1, 64, 100)),
            (1, on(2, 67, 100)),
            (last, on(3, 69, 100)),
            (last + 1, on(4, 71, 100)),
            (plus(n, -1), on(5, 72, 100)),
            (plus(n, 0), on(6, 74, 100)),
        ];
        let case = stop_case(RATE, block, Transport::Stop, events);
        let first = case.first();
        let label = format!("stop callback of {block}");
        let (expected, dry) = case.expected(&setup);
        let (output, telemetry) = drive_any(&setup, &case);
        assert_output(&label, &device_view(&expected, DIRECT), &output);
        assert_counts(&label, &telemetry, &case);
        let stream = f32_stream(output);
        let gain = (n - 1) as f32 / n as f32;
        assert_ne!(dry.out[2 * first], 0.0);
        assert_eq!(
            stream[2 * first].to_bits(),
            (dry.out[2 * first] * gain + 0.0).to_bits()
        );
    }
}

#[test]
fn an_event_in_the_callback_that_takes_a_play_is_rendered_at_the_first_gain_of_the_ramp() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    for block in [64, 997, 1_024] {
        let events = vec![(0, on(0, 60, 100)), (1, on(1, 64, 100))];
        let case = play_case(RATE, block, events);
        let first = case.first();
        let label = format!("play callback of {block}");
        let (expected, dry) = case.expected(&setup);
        let (output, telemetry) = drive_any(&setup, &case);
        assert_output(&label, &device_view(&expected, DIRECT), &output);
        assert_counts(&label, &telemetry, &case);
        let stream = f32_stream(output);
        let gain = 1.0_f32 / n as f32;
        assert_ne!(dry.out[2 * first], 0.0);
        assert_eq!(
            stream[2 * first].to_bits(),
            (dry.out[2 * first] * gain + 0.0).to_bits()
        );
    }
}

#[test]
fn a_seek_while_stopped_acts_at_the_start_of_its_callback_and_releases_only_earlier_notes() {
    let setup = Setup::direct(pluck_config_at(RATE, 16));
    assert_every_event_matters(&setup, &stopped_seek_case(RATE, 64));
    for block in BLOCKS {
        let case = stopped_seek_case(RATE, block);
        let (expected, dry) = case.expected(&setup);
        let label = format!("stopped seek, block {block}");
        let telemetry = check_case(&label, &setup, &case, &expected);
        assert_transport(&label, &telemetry, [1, 0, 1], 0, &dry);
        assert_eq!(dry.position, 1_000);
        assert!(!dry.playing);
    }
}

#[test]
fn the_clock_is_read_twice_per_callback_while_ramps_forward_events() {
    let config = pluck_config_at(RATE, 4);
    let n = ramp_len(RATE);
    let clock = Arc::new(ScriptedClock::new(vec![
        100, 200, 5_000_000, 5_000_010, 15_000_000, 15_000_010, 25_000_000, 25_000_010,
    ]));
    let (_engine, processor) = Engine::new(config, RenderPlan::empty()).unwrap();
    let (mut requests, receiver) = transport_queue(TRANSPORT_QUEUE_CAPACITY);
    let pump = Pump::new(
        processor,
        config.sample_rate,
        PumpConfig::new(DeviceFormat::F32, 2),
        clock.clone(),
    )
    .unwrap()
    .with_transport(receiver);
    let (mut ports, consumers) = MidiPorts::new(clock.clone(), pump.telemetry());
    let mut pump = pump.with_midi(consumers);
    let mut sender = ports.take_sender(0).unwrap();
    sender.push_raw(&bytes_of(on(0, 60, 100)));
    sender.push_raw(&bytes_of(off(0, 60)));
    requests.send(Transport::Play).unwrap();
    assert_eq!(clock.reads(), 2);
    let mut first = vec![0.0_f32; 2 * n];
    pump.render(&mut first);
    assert_eq!(clock.reads(), 4);
    let mut later = vec![0.0_f32; 2 * n];
    pump.render(&mut later);
    assert_eq!(clock.reads(), 6);
    pump.render(&mut later);
    assert_eq!(clock.reads(), 8);
    let dry = dry_render(
        config,
        RenderPlan::empty(),
        n,
        &[(0, Transport::Play)],
        &[(0, on(0, 60, 100)), (0, off(0, 60))],
    );
    assert!(dry.out.iter().any(|sample| sample.abs() > 0.05));
    common::assert_same_bits(
        "both events at the first frame, inside the start ramp",
        &shaped(&dry.out, &[full_up(0, n)], n),
        &first,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Second {
    Play,
    Seek,
    SeekAndPlay,
}

fn restart_case(block: usize, gap: usize, second: Second) -> Case {
    let n = ramp_len(RATE);
    let layout = cut_layout(block, &[LEAD, n + gap], 2 * n + 300);
    let first = layout.marks[0];
    let stopped_at = first + n;
    let again = layout.marks[1];
    let follow = match second {
        Second::Play => vec![Transport::Play],
        Second::Seek => vec![Transport::Seek(5_000)],
        Second::SeekAndPlay => vec![Transport::Seek(5_000), Transport::Play],
    };
    let mut requests = vec![(None, Transport::Play), (Some(0), Transport::Stop)];
    requests.extend(follow.iter().map(|&request| (Some(1), request)));
    let mut applies = vec![(0, Transport::Play), (stopped_at, Transport::Stop)];
    applies.extend(follow.iter().map(|&request| (again, request)));
    let mut ramps = vec![full_up(0, n), full_down(first, n), full_up(stopped_at, n)];
    if second != Second::Seek && again >= stopped_at + n {
        ramps.push(full_up(again, n));
    }
    Case {
        n,
        layout,
        requests,
        applies,
        ramps,
        events: vec![
            (-1_000, on(0, 48, 100)),
            (plus(n, 10), on(1, 55, 90)),
            ((again - first) as i64 + 3, on(2, 60, 80)),
        ],
    }
}

fn assert_gain_never_steps_back(
    label: &str,
    out: &[f32],
    dry: &[f32],
    window: std::ops::Range<usize>,
    n: usize,
) {
    let mut previous: Option<(usize, f32)> = None;
    let mut judged = 0;
    for frame in window.clone() {
        let wanted = dry[2 * frame];
        if wanted.abs() < 0.01 {
            continue;
        }
        let gain = out[2 * frame] / wanted;
        if let Some((before, earlier)) = previous {
            let allowed = (frame - before) as f32 / n as f32 + 1e-4;
            assert!(
                (gain - earlier).abs() <= allowed,
                "{label}: the gain went from {earlier} at frame {before} to {gain} at frame {frame}"
            );
        }
        previous = Some((frame, gain));
        judged += 1;
    }
    assert!(
        judged > window.len() / 2,
        "{label}: too few frames to judge"
    );
}

#[test]
fn a_play_after_an_executed_stop_continues_the_up_ramp_instead_of_restarting_it() {
    let n = ramp_len(RATE);
    let setup = Setup::direct(bell_config(RATE));
    assert_every_event_matters(&setup, &restart_case(64, n / 2, Second::Play));
    for block in [1, 7, 64] {
        for gap in [0, 1, n / 2, n - 1, n, n + 1, 2 * n] {
            for second in [Second::Play, Second::Seek, Second::SeekAndPlay] {
                let case = restart_case(block, gap, second);
                let label = format!("block {block}, play {gap} frames after the stop, {second:?}");
                let (expected, dry) = case.expected(&setup);
                let (output, telemetry) = drive_any(&setup, &case);
                assert_output(&label, &device_view(&expected, DIRECT), &output);
                assert_counts(&label, &telemetry, &case);
                let stream = f32_stream(output);

                let end = case.first() + 2 * n;
                let again = case.layout.marks[1];
                let during = again < end;
                let starts_playing = second != Second::Seek;
                let requests = if second == Second::SeekAndPlay { 4 } else { 3 };
                let ramped = if starts_playing && !during {
                    4 * n
                } else {
                    3 * n
                };
                assert_transport(&label, &telemetry, [requests, 0, 3], ramped as u64, &dry);

                let window = case.first() + n..if during { end + 1 } else { end };
                assert_gain_never_steps_back(&label, &stream, &dry.out, window, n);
                assert_eq!(
                    stream[2 * (end - 1)].to_bits(),
                    dry.out[2 * (end - 1)].to_bits(),
                    "{label}: the up ramp must end exactly N frames after it began"
                );
            }
        }
    }
}
