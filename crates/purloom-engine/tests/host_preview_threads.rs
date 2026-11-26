mod common;
mod host_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use common::Rng;
use purloom_audio_io::Pcm;
use purloom_engine::{
    host_pair, preview_stream, DeviceFormat, DeviceSample, HostControl, HostState, ManualClock,
    PreviewError, PreviewPhase, PreviewStreamWriter, Pump, PumpConfig, RenderPlan,
    PREVIEW_IN_FLIGHT,
};

struct CountingAllocator;

thread_local! {
    static HEAP_EVENTS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP_EVENTS.with(|events| events.set(events.get() + 1));
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HEAP_EVENTS.with(|events| events.set(events.get() + 1));
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn heap_events_during(work: impl FnOnce()) -> usize {
    let before = HEAP_EVENTS.with(Cell::get);
    work();
    HEAP_EVENTS.with(Cell::get) - before
}

const RAMP: usize = 480;
const FADE_IN: usize = 96;
const CALLBACK_FRAMES: [usize; 9] = [1, 7, 63, 64, 127, 480, 481, 1_000, 4_097];
const MAX_CALLBACK: usize = 4_097;
const PCM_FRAMES: [usize; 9] = [1, 2, 3, 479, 480, 481, 960, 4_800, 48_000];
const FINAL_LEVEL: f32 = 0.5;
const FINAL_FRAMES: usize = 2_400_000;
const STORM_CALLBACKS: usize = 2_400;
const STORM_MIN_OPS: usize = 3_000;
const UNTOUCHED_CALLBACKS: usize = 2_000;
const SETTLE_SPINS: usize = 20_000;
const MIN_ACCEPTED_STARTS: usize = 20;
const SEEDS: [u64; 2] = [3, 17];
const CONTROL_LIMIT: Duration = Duration::from_secs(30);
const AUDIO_LIMIT: Duration = Duration::from_secs(45);

fn rig(plan: RenderPlan, format: DeviceFormat, channels: u16) -> (HostControl, Pump) {
    host_pair(
        common::config(),
        PumpConfig::new(format, channels),
        plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap()
}

fn level(value: f32, frames: usize) -> Arc<Pcm> {
    common::mono(&vec![value; frames])
}

fn render_f32(pump: &mut Pump, frames: usize) -> Vec<f32> {
    let mut out = vec![9.0_f32; frames * 2];
    pump.render(&mut out);
    out
}

fn assert_steps(path: &[f32], peak: f32, frames: usize, rising: bool) {
    let limit = peak / frames as f32 * 1.01;
    for (at, pair) in path.windows(2).enumerate() {
        let step = if rising {
            pair[1] - pair[0]
        } else {
            pair[0] - pair[1]
        };
        assert!(
            (0.0..=limit).contains(&step),
            "step {at} goes {} to {}, which is not a ramp of at most {limit} per frame",
            pair[0],
            pair[1]
        );
    }
}

fn overtaken(third: impl FnOnce(&mut HostControl)) -> (HostControl, Vec<f32>) {
    let (mut control, mut pump) = rig(RenderPlan::empty(), DeviceFormat::F32, 2);
    control.preview_start(1, level(0.5, 48_000)).unwrap();
    let steady = render_f32(&mut pump, 1_000);
    assert_eq!(
        steady[RAMP * 2..]
            .iter()
            .position(|sample| sample.to_bits() != 0.5_f32.to_bits()),
        None,
        "the first preview did not settle at 0.5"
    );
    control.preview_start(2, level(0.125, 48_000)).unwrap();
    let mut after = render_f32(&mut pump, 64);
    third(&mut control);
    for _ in 0..40 {
        after.extend(render_f32(&mut pump, 64));
    }
    after.extend(render_f32(&mut pump, 1_000));
    after.extend(render_f32(&mut pump, 4_097));
    let left = common::left(&after);
    common::assert_same_bits("a mono preview", &left, &common::right(&after));
    (control, left)
}

#[test]
fn a_pending_replacement_overtaken_by_a_stop_never_sounds() {
    let (mut control, left) = overtaken(|control| control.preview_stop(3));
    let silent = left
        .iter()
        .position(|sample| sample.to_bits() == 0)
        .expect("the first preview never fell silent");
    assert!(silent <= RAMP, "the fall took {silent} frames");
    let mut fall = vec![0.5_f32];
    fall.extend(&left[..=silent]);
    assert_steps(&fall, 0.5, RAMP, false);
    assert_eq!(
        left[silent..]
            .iter()
            .position(|sample| sample.to_bits() != 0),
        None,
        "something sounded after the first preview's fall"
    );
    assert_eq!(control.preview_phase(2), PreviewPhase::Ended);
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn a_pending_replacement_overtaken_by_a_newer_start_never_sounds() {
    let (mut control, left) =
        overtaken(|control| control.preview_start(3, level(0.25, 48_000)).unwrap());
    let mut fall = vec![0.5_f32];
    fall.extend(&left[..RAMP]);
    assert_steps(&fall, 0.5, RAMP, false);
    assert!(left[RAMP - 1] > 0.0, "the first preview fell silent early");
    assert_steps(&left[RAMP..], 0.25, FADE_IN, true);
    assert!(
        (left[RAMP - 1] - left[RAMP]).abs() <= 0.5 / RAMP as f32 * 1.01,
        "the hand-over from {} to {} is a click",
        left[RAMP - 1],
        left[RAMP]
    );
    assert_eq!(
        left[RAMP * 2..]
            .iter()
            .position(|sample| sample.to_bits() != 0.25_f32.to_bits()),
        None,
        "the newest preview did not settle at 0.25"
    );
    assert!(
        !left
            .windows(2)
            .any(|pair| pair[0] == 0.125 && pair[1] == 0.125),
        "the overtaken preview held its level"
    );
    assert_eq!(control.preview_phase(2), PreviewPhase::Gone);
    assert_eq!(control.preview_phase(3), PreviewPhase::Playing);
    control.poll();
    assert_eq!(control.previews_in_flight(), 1);
}

trait Unit: DeviceSample + PartialEq + Send + Sync + 'static {
    const POISON: Self;
    const SLACK: f32;
    fn unit(self) -> f32;
}

impl Unit for f32 {
    const POISON: Self = 9.0;
    const SLACK: f32 = 0.0;

    fn unit(self) -> f32 {
        self
    }
}

impl Unit for i16 {
    const POISON: Self = i16::MAX;
    const SLACK: f32 = 4.0 / 32_768.0;

    fn unit(self) -> f32 {
        f32::from(self) / 32_768.0
    }
}

struct Deadline {
    at: Instant,
    label: String,
}

impl Deadline {
    fn new(label: &str, limit: Duration) -> Self {
        Self {
            at: Instant::now() + limit,
            label: label.to_owned(),
        }
    }

    fn expired(&self) -> bool {
        Instant::now() >= self.at
    }

    fn check(&self, waiting_for: &str) {
        assert!(
            !self.expired(),
            "{}: timed out waiting for {waiting_for}",
            self.label
        );
    }
}

struct Release<'a>(&'a AtomicBool);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct Shape {
    frames: usize,
    stereo: bool,
    left: f32,
    right: f32,
}

impl Shape {
    fn pcm(&self) -> Arc<Pcm> {
        if self.stereo {
            common::stereo(
                &vec![self.left; self.frames],
                &vec![self.right; self.frames],
            )
        } else {
            level(self.left, self.frames)
        }
    }
}

fn pool(rng: &mut Rng) -> Vec<Shape> {
    let mut shapes = Vec::new();
    for frames in PCM_FRAMES {
        let left = 0.1 + 0.8 * rng.unit() as f32;
        shapes.push(Shape {
            frames,
            stereo: false,
            left,
            right: left,
        });
        let left = 0.1 + 0.8 * rng.unit() as f32;
        let right = if left < 0.5 { left + 0.3 } else { left - 0.3 };
        shapes.push(Shape {
            frames,
            stereo: true,
            left,
            right,
        });
    }
    shapes
}

fn script(rng: &mut Rng, callbacks: usize) -> Vec<usize> {
    let mut frames = Vec::with_capacity(callbacks + CALLBACK_FRAMES.len());
    while frames.len() < callbacks {
        let mut cycle = CALLBACK_FRAMES;
        for at in (1..cycle.len()).rev() {
            cycle.swap(at, rng.below(at + 1));
        }
        frames.extend(cycle);
    }
    frames.truncate(callbacks);
    frames
}

fn step_limits(channels: usize, shapes: &[Shape]) -> [f32; 2] {
    let loudest = |side: fn(&Shape) -> f32| shapes.iter().map(side).fold(FINAL_LEVEL, f32::max);
    let (left, right) = (loudest(|shape| shape.left), loudest(|shape| shape.right));
    let limit = |peak: f32| (peak / FADE_IN as f32 + peak / RAMP as f32) * 1.01 + 1e-6;
    if channels == 1 {
        [limit((left + right) / 2.0); 2]
    } else {
        [limit(left), limit(right)]
    }
}

struct AudioRun<'a> {
    label: &'a str,
    channels: usize,
    steps: Option<[f32; 2]>,
    script: &'a [usize],
    script_done: &'a AtomicBool,
    linger: Option<&'a AtomicBool>,
}

#[derive(Default)]
struct Report {
    calls: u64,
    heap_events: usize,
    first_heap_event: Option<String>,
    fault: Option<String>,
    sounded: bool,
    differing: usize,
}

fn sweep<T: Unit>(
    block: &[T],
    run: &AudioRun,
    previous: &mut [f32; 2],
    report: &mut Report,
    call: usize,
) {
    for (frame, samples) in block.chunks_exact(run.channels).enumerate() {
        for (channel, sample) in samples.iter().enumerate() {
            let value = sample.unit();
            report.sounded |= value != 0.0;
            let step = (value - previous[channel]).abs();
            let steep = run
                .steps
                .is_some_and(|limits| step > limits[channel] + T::SLACK);
            if report.fault.is_none() && (!value.is_finite() || value.abs() > 1.0 || steep) {
                report.fault = Some(format!(
                    "{}: callback {call}, frame {frame}, channel {channel}: {value} after {} (largest step allowed {:?})",
                    run.label, previous[channel], run.steps
                ));
            }
            previous[channel] = value;
        }
    }
}

fn audio<T: Unit>(mut pump: Pump, run: &AudioRun, reference: &[T]) -> (Pump, Report) {
    let _finished = Release(run.script_done);
    let deadline = Deadline::new(run.label, AUDIO_LIMIT);
    let mut buffer = vec![T::POISON; MAX_CALLBACK * run.channels];
    let mut previous = [0.0_f32; 2];
    let mut report = Report::default();
    let mut offset = 0;
    let mut call = 0;
    while call < run.script.len() || run.linger.is_some_and(|done| !done.load(Ordering::Acquire)) {
        if deadline.expired() {
            report.fault.get_or_insert_with(|| {
                format!("{}: the audio thread outlived its limit", run.label)
            });
            break;
        }
        let frames = run.script[call % run.script.len()];
        let block = &mut buffer[..frames * run.channels];
        block.fill(T::POISON);
        let events = heap_events_during(|| pump.render(block));
        if events != 0 {
            report.heap_events += events;
            report.first_heap_event.get_or_insert_with(|| {
                format!(
                    "{}: callback {call} of {frames} frames made {events} heap events",
                    run.label
                )
            });
        }
        sweep(block, run, &mut previous, &mut report, call);
        if offset + block.len() <= reference.len() {
            report.differing += block
                .iter()
                .zip(&reference[offset..offset + block.len()])
                .filter(|(heard, expected)| heard != expected)
                .count();
        }
        offset += block.len();
        call += 1;
        if call == run.script.len() {
            run.script_done.store(true, Ordering::Release);
        }
        thread::yield_now();
    }
    report.calls = call as u64;
    (pump, report)
}

struct Storm {
    label: String,
    rng: Rng,
    shapes: Vec<Shape>,
    last_id: u64,
    current: Option<(u64, u8, u64, u64)>,
    weaks: Vec<Weak<Pcm>>,
    accepted: usize,
    playing: usize,
    ops: usize,
}

impl Storm {
    fn new(label: &str, rng: Rng, shapes: Vec<Shape>) -> Self {
        Self {
            label: label.to_owned(),
            rng,
            shapes,
            last_id: 0,
            current: None,
            weaks: Vec::new(),
            accepted: 0,
            playing: 0,
            ops: 0,
        }
    }

    fn id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn observe(&mut self, control: &HostControl) -> Option<PreviewPhase> {
        let (id, seen, previous, total) = self.current?;
        let phase = control.preview_phase(id);
        let frames = control.preview_played_frames(id).unwrap();
        assert!(
            (previous..=total).contains(&frames),
            "{}: start {id} played {frames} frames after {previous} of {total}",
            self.label
        );
        let rank = match phase {
            PreviewPhase::Queued => 0,
            PreviewPhase::Playing => {
                self.playing += 1;
                1
            }
            PreviewPhase::Ended => 2,
            PreviewPhase::Gone => panic!("{}: the newest start {id} reads as Gone", self.label),
        };
        assert!(
            rank >= seen,
            "{}: start {id} went back from phase rank {seen} to {phase:?}",
            self.label
        );
        self.current = Some((id, rank, frames, total));
        Some(phase)
    }

    fn start(&mut self, control: &mut HostControl, pcm: Arc<Pcm>) -> Result<(), PreviewError> {
        let id = self.id();
        let total = pcm.available_frames();
        self.weaks.push(Arc::downgrade(&pcm));
        control.preview_start(id, pcm)?;
        self.accepted += 1;
        self.current = Some((id, 0, 0, total));
        self.observe(control);
        Ok(())
    }

    fn settle(&mut self, control: &HostControl) {
        for _ in 0..SETTLE_SPINS {
            if self.observe(control) != Some(PreviewPhase::Queued) {
                return;
            }
            thread::yield_now();
        }
    }

    fn step(&mut self, control: &mut HostControl) {
        match self.rng.below(100) {
            0..35 => {
                let at = self.rng.below(self.shapes.len());
                let pcm = self.shapes[at].pcm();
                match self.start(control, pcm) {
                    Ok(()) => {
                        if self.rng.below(8) == 0 {
                            self.settle(control);
                        }
                    }
                    Err(PreviewError::Busy) => {}
                    Err(other) => panic!("{}: a start was refused: {other:?}", self.label),
                }
            }
            35..55 => {
                let id = self.id();
                control.preview_stop(id);
            }
            55..70 => {
                control.poll();
            }
            70..85 => {
                self.observe(control);
            }
            85..95 => {
                control.set_preview_gain([0.0, 0.25, 0.5, 1.0][self.rng.below(4)]);
            }
            _ => thread::yield_now(),
        }
        assert!(
            control.previews_in_flight() <= PREVIEW_IN_FLIGHT,
            "{}: {} starts in flight",
            self.label,
            control.previews_in_flight()
        );
        self.ops += 1;
    }

    fn run(
        &mut self,
        control: &mut HostControl,
        script_done: &AtomicBool,
        deadline: &Deadline,
        min_ops: usize,
    ) {
        while !script_done.load(Ordering::Acquire) || self.ops < min_ops {
            deadline.check("the audio thread to finish its script");
            self.step(control);
        }
    }

    fn drain(&mut self, control: &mut HostControl, deadline: &Deadline) {
        while control.previews_in_flight() != 0 {
            control.poll();
            deadline.check("the audio thread to hand every start back");
            thread::yield_now();
        }
    }

    fn finish(&mut self, control: &mut HostControl, deadline: &Deadline) {
        let id = self.id();
        control.preview_stop(id);
        self.drain(control, deadline);
        control.set_preview_gain(1.0);
        loop {
            match self.start(control, level(FINAL_LEVEL, FINAL_FRAMES)) {
                Ok(()) => break,
                Err(PreviewError::Busy) => {
                    control.poll();
                    deadline.check("room for the final start");
                    thread::yield_now();
                }
                Err(other) => panic!("{}: the final start was refused: {other:?}", self.label),
            }
        }
        loop {
            match self.observe(control) {
                Some(PreviewPhase::Playing) => break,
                Some(PreviewPhase::Ended) => panic!(
                    "{}: the final start ended before it was seen playing",
                    self.label
                ),
                _ => {
                    deadline.check("the final start to play");
                    thread::yield_now();
                }
            }
        }
        let id = self.id();
        control.preview_stop(id);
        while self.observe(control) != Some(PreviewPhase::Ended) {
            deadline.check("the final start to end");
            thread::yield_now();
        }
        self.drain(control, deadline);
    }

    fn leaked(&self) -> usize {
        self.weaks
            .iter()
            .filter(|weak| weak.strong_count() > 0)
            .count()
    }
}

fn storm_against_an_empty_project<T: Unit>(format: DeviceFormat, channels: u16, seed: u64) {
    let label = format!("{format:?} x{channels} seed {seed}");
    let (mut control, pump) = rig(RenderPlan::empty(), format, channels);
    let telemetry = control.telemetry();
    let mut rng = Rng::new(seed);
    let shapes = pool(&mut rng);
    let calls = script(&mut rng, STORM_CALLBACKS);
    let steps = step_limits(usize::from(channels), &shapes);
    let mut storm = Storm::new(&label, Rng::new(seed ^ 0x5707), shapes);
    let deadline = Deadline::new(&label, CONTROL_LIMIT);
    let done = AtomicBool::new(false);
    let script_done = AtomicBool::new(false);
    let run = AudioRun {
        label: &label,
        channels: usize::from(channels),
        steps: Some(steps),
        script: &calls,
        script_done: &script_done,
        linger: Some(&done),
    };
    let (accepted, playing, (pump, report)) = thread::scope(|scope| {
        let release = Release(&done);
        let audio = scope.spawn(|| audio::<T>(pump, &run, &[]));
        storm.run(&mut control, &script_done, &deadline, STORM_MIN_OPS);
        let during = (storm.accepted, storm.playing);
        storm.finish(&mut control, &deadline);
        drop(release);
        (during.0, during.1, audio.join().unwrap())
    });
    drop(pump);
    eprintln!(
        "{label}: {} callbacks, {} control ops, {accepted} starts accepted before the finale, {playing} observations of Playing",
        report.calls, storm.ops
    );

    assert_eq!(report.fault, None, "{label}");
    assert_eq!(report.heap_events, 0, "{:?}", report.first_heap_event);
    assert_eq!(telemetry.state(), HostState::Running, "{label}");
    assert_eq!(telemetry.callbacks(), report.calls, "{label}");
    assert!(report.calls >= STORM_CALLBACKS as u64, "{label}");
    assert_eq!(storm.leaked(), 0, "{label}: previews were never released");
    assert_eq!(control.previews_in_flight(), 0, "{label}");
    assert!(
        accepted >= MIN_ACCEPTED_STARTS,
        "{label}: only {accepted} starts were accepted"
    );
    assert!(report.sounded, "{label}: the storm never made a sound");
    assert!(playing > 0, "{label}: no start was seen playing");
}

#[test]
fn the_audio_thread_makes_no_heap_events_while_control_storms_start_stop_and_poll() {
    for seed in SEEDS {
        storm_against_an_empty_project::<f32>(DeviceFormat::F32, 2, seed);
        storm_against_an_empty_project::<f32>(DeviceFormat::F32, 1, seed);
        storm_against_an_empty_project::<i16>(DeviceFormat::I16, 2, seed);
        storm_against_an_empty_project::<i16>(DeviceFormat::I16, 1, seed);
    }
}

fn project(format: DeviceFormat) -> (HostControl, Pump) {
    let (mut control, pump) = rig(host_common::plan_one(), format, 2);
    control.play().unwrap();
    control.set_loop(Some(0..6_000)).unwrap();
    (control, pump)
}

fn storm_over_a_playing_project<T: Unit>(format: DeviceFormat, seed: u64) {
    let label = format!("{format:?} x2 over a project, seed {seed}");
    let mut rng = Rng::new(seed);
    let shapes = pool(&mut rng);
    let calls = script(&mut rng, UNTOUCHED_CALLBACKS);

    let (quiet, mut quiet_pump) = project(format);
    let mut scratch = [T::POISON; MAX_CALLBACK * 2];
    let mut expected = Vec::with_capacity(calls.iter().sum::<usize>() * 2);
    for &frames in &calls {
        let block = &mut scratch[..frames * 2];
        block.fill(T::POISON);
        quiet_pump.render(block);
        expected.extend_from_slice(block);
    }

    let (mut control, pump) = project(format);
    let mut storm = Storm::new(&label, Rng::new(seed ^ 0x5707), shapes);
    let deadline = Deadline::new(&label, CONTROL_LIMIT);
    let script_done = AtomicBool::new(false);
    let run = AudioRun {
        label: &label,
        channels: 2,
        steps: None,
        script: &calls,
        script_done: &script_done,
        linger: None,
    };
    let (mut pump, report) = thread::scope(|scope| {
        let audio = scope.spawn(|| audio::<T>(pump, &run, &expected));
        storm.run(&mut control, &script_done, &deadline, 0);
        audio.join().unwrap()
    });

    eprintln!(
        "{label}: {} callbacks, {} control ops, {} starts accepted, {} samples differ from the quiet run",
        report.calls, storm.ops, storm.accepted, report.differing
    );

    assert_eq!(report.fault, None, "{label}");
    assert_eq!(report.heap_events, 0, "{:?}", report.first_heap_event);
    assert!(
        storm.accepted >= MIN_ACCEPTED_STARTS,
        "{label}: only {} starts were accepted",
        storm.accepted
    );
    assert!(report.differing > 0, "{label}: the previews were inaudible");

    let (stormed, calm) = (control.telemetry(), quiet.telemetry());
    assert_eq!(stormed.state(), HostState::Running, "{label}");
    assert_eq!(stormed.callbacks(), calls.len() as u64, "{label}");
    assert_eq!(stormed.position(), calm.position(), "{label}: position");
    assert_eq!(stormed.clipped(), calm.clipped(), "{label}: clipped");
    assert_eq!(stormed.frames(), calm.frames(), "{label}: frames");
    assert_eq!(stormed.callbacks(), calm.callbacks(), "{label}: callbacks");
    assert_eq!(
        stormed.output_anchor(),
        calm.output_anchor(),
        "{label}: output anchor"
    );
    assert_eq!(stormed.take_peaks(), calm.take_peaks(), "{label}: peaks");
    assert_eq!(control.bus_peaks(), quiet.bus_peaks(), "{label}: bus peaks");

    let id = storm.id();
    control.preview_stop(id);
    let mut tail = vec![T::POISON; MAX_CALLBACK * 2];
    pump.render(&mut tail);
    pump.render(&mut tail);
    assert_eq!(
        storm.observe(&control),
        Some(PreviewPhase::Ended),
        "{label}"
    );
    control.poll();
    assert_eq!(control.previews_in_flight(), 0, "{label}");
    assert_eq!(storm.leaked(), 0, "{label}: previews were never released");
}

#[test]
fn a_concurrent_preview_storm_leaves_the_playing_project_untouched() {
    for seed in SEEDS {
        storm_over_a_playing_project::<f32>(DeviceFormat::F32, seed);
        storm_over_a_playing_project::<i16>(DeviceFormat::I16, seed);
    }
}

#[test]
fn concurrent_stream_writes_starts_and_stops_retire_without_callback_heap_events() {
    let (mut control, pump) = rig(RenderPlan::empty(), DeviceFormat::F32, 2);
    let finished = AtomicBool::new(false);
    let script_done = AtomicBool::new(false);
    let script = CALLBACK_FRAMES;
    let run = AudioRun {
        label: "stream starts and stops",
        channels: 2,
        steps: None,
        script: &script,
        script_done: &script_done,
        linger: Some(&finished),
    };
    let (writers, queue) = mpsc::sync_channel::<PreviewStreamWriter>(PREVIEW_IN_FLIGHT);
    let (mut pump, report) = thread::scope(|scope| {
        let audio = scope.spawn(|| audio::<f32>(pump, &run, &[]));
        let reader = scope.spawn(move || {
            for mut writer in queue {
                writer.write(std::iter::repeat_n([0.25, -0.25], 1_024));
            }
        });
        let _release = Release(&finished);
        let deadline = Deadline::new(run.label, CONTROL_LIMIT);
        for request in (1..=1_001_u64).step_by(2) {
            while control.previews_in_flight() == PREVIEW_IN_FLIGHT {
                deadline.check("a retired preview");
                control.poll();
                thread::yield_now();
            }
            let (mut writer, stream) = preview_stream(2_048, 20_000, [0.25, -0.25]);
            writer.write(std::iter::repeat_n([0.25, -0.25], 1_024));
            control.preview_start_stream(request, stream).unwrap();
            assert!(writers.send(writer).is_ok());
            control.preview_stop(request + 1);
            control.poll();
            thread::yield_now();
        }
        drop(writers);
        reader.join().unwrap();
        finished.store(true, Ordering::Release);
        audio.join().unwrap()
    });
    assert_eq!(report.fault, None);
    assert_eq!(report.heap_events, 0, "{:?}", report.first_heap_event);
    pump.render(&mut [0.0_f32; 2_000]);
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}
