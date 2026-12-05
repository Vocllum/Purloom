mod common;

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::heap_events;
use purloom_devices::modulator::Tick;
use purloom_devices::{
    partition_mismatch, AsAnyMut, Build, EffectModule, EventBuf, Frame, Io, ModuleEntry,
    ModuleRegistry, ModuleRuntime, ParamRamp, PortIn, PortOut, Rig, Slope, StereoEffect,
};

const KINDS: [&str; 2] = ["purloom.gain", "purloom.peq"];
const RATES: [u32; 3] = [44_100, 48_000, 96_000];

fn unit(n: u32) -> f64 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5BD1_E995;
    x = (x ^ (x >> 16)).wrapping_mul(0x7FEB_352D);
    x = (x ^ (x >> 15)).wrapping_mul(0x846C_A68B);
    f64::from((x ^ (x >> 16)) >> 8) / 16_777_216.0
}

fn noise(len: usize, salt: u32) -> [Vec<f32>; 2] {
    let channel = |ch: u32| {
        let sample = move |n: u32| (unit(n ^ (salt << 16) ^ (ch << 28)) * 2.0 - 1.0) as f32;
        (0..len as u32).map(sample).collect()
    };
    [channel(0), channel(1)]
}

fn value_sets(entry: &ModuleEntry) -> Vec<Vec<f32>> {
    let ids: Vec<&str> = entry
        .parameters
        .definitions()
        .iter()
        .map(|d| d.id().as_str())
        .collect();
    let mut sets = vec![entry.actual_values(vec![]).values];
    for level in 0..6 {
        let at = |n: u32| match level {
            0 => 0.0,
            1 => 1.0,
            _ => unit(level * 16 + n),
        };
        let stored: Vec<(&str, f64)> = ids.iter().zip(0..).map(|(id, n)| (*id, at(n))).collect();
        sets.push(entry.actual_values(stored).values);
    }
    sets
}

fn first_and_latest(kind: &str) -> (&'static [f32], &'static [f32]) {
    if kind == KINDS[0] {
        (&[3.0], &[-4.0])
    } else {
        (&[300.0, 4.0, 9.0], &[2_500.0, 0.9, -7.0])
    }
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|s| s.to_bits()).collect()
}

fn setup(
    kind: &str,
    first: &[f32],
    latest: &[f32],
    rate: u32,
    input: &[Vec<f32>; 2],
) -> (Rig, Box<dyn ModuleRuntime>) {
    let def = ModuleRegistry::builtin().module(kind, 1).unwrap().clone();
    let mut rig = Rig::new(&def.description, rate);
    for (i, (a, b)) in first.iter().zip(latest).enumerate() {
        rig.set_param(i, &[*a, *b]);
    }
    rig.feed_audio(0, 0, &input[0]);
    rig.feed_audio(0, 1, &input[1]);
    let module = rig.build(def.build);
    (rig, module)
}

fn built(kind: &str, values: &[f32]) -> Box<dyn ModuleRuntime> {
    setup(kind, values, values, 48_000, &[vec![], vec![]]).1
}

fn out(rig: &Rig) -> [Vec<u32>; 2] {
    [bits(rig.audio_out(1, 0)), bits(rig.audio_out(1, 1))]
}

const GOLDEN: [u64; 2] = [0xf552_b0d2_7138_b283, 0xcd43_d63d_da64_07e8];

fn fold(digest: u64, word: u64) -> u64 {
    (digest ^ word).wrapping_mul(0x100_0000_01b3)
}

#[test]
fn gain_and_peq_render_the_bits_that_main_rendered_before_the_module_layer() {
    let registry = ModuleRegistry::builtin();
    for (kind, golden) in KINDS.into_iter().zip(GOLDEN) {
        let mut digest = 0xcbf2_9ce4_8422_2325;
        for values in value_sets(registry.get(kind, 1).unwrap()) {
            for (rate, seed) in RATES.into_iter().flat_map(|r| [1, 2, 3].map(|s| (r, s))) {
                let input = noise(1500, seed as u32);
                let (rig, mut module) = setup(kind, &values, &values, rate, &input);
                let mut rig = rig.cuts(seed);
                rig.run(module.as_mut(), 1500);
                let samples = [0, 1].into_iter().flat_map(|ch| rig.audio_out(1, ch));
                digest = samples.fold(digest, |d, s| fold(d, u64::from(s.to_bits())));
                digest = fold(digest, module.tail_frames());
            }
        }
        assert_eq!(digest, golden, "{kind}");
    }
}

#[test]
fn changing_parameters_keep_gain_and_peq_independent_of_the_partition() {
    let input = noise(1500, 4);
    for kind in KINDS {
        let def = ModuleRegistry::builtin().module(kind, 1).unwrap().clone();
        let (first, latest) = first_and_latest(kind);
        let setup = |rig: &mut Rig| {
            [0, 1].map(|ch| rig.feed_audio(0, ch, &input[ch]));
            for (index, (a, b)) in first.iter().zip(latest).enumerate() {
                let steps = (0..47).map(|n| a + (b - a) * ((n * 7) % 11) as f32 / 10.0);
                rig.set_param(index, &steps.collect::<Vec<_>>());
            }
        };
        let seeds = [1, 2, 3, 4];
        let mismatch =
            partition_mismatch(&def.description, 48_000, def.build, &setup, 1500, &seeds);
        assert_eq!(mismatch, None, "{kind}");
    }
}

#[test]
fn tail_frames_follow_the_current_parameters_like_the_legacy_effect() {
    let registry = ModuleRegistry::builtin();
    let entry = registry.get("purloom.peq", 1).unwrap();
    let sets = value_sets(entry);
    for (first, latest) in sets.iter().zip(sets.iter().cycle().skip(1)) {
        let (mut rig, mut module) = setup(KINDS[1], first, latest, 48_000, &[vec![], vec![]]);
        assert_eq!(
            module.tail_frames(),
            (entry.build)(first, 48_000).tail_frames()
        );
        rig.run(module.as_mut(), 40);
        assert_eq!(
            module.tail_frames(),
            (entry.build)(latest, 48_000).tail_frames()
        );
    }
}

fn frame(frames: u32, length: u32, tick: bool) -> Frame {
    let tick = tick.then(|| Tick::free(32));
    Frame {
        frames,
        offset: 0,
        length,
        tick,
        grid: 0,
    }
}

fn segment(
    module: &mut dyn ModuleRuntime,
    f: Frame,
    to: &[f32],
    input: [&[f32]; 2],
) -> [Vec<f32>; 2] {
    let ins = [PortIn {
        audio: input,
        control: Slope::default(),
        events: &[],
    }];
    let (mut left, mut right) = (vec![0.0; f.frames as usize], vec![0.0; f.frames as usize]);
    let (mut idle, mut events) = (EventBuf::new(0), EventBuf::new(0));
    let none = PortOut {
        audio: [&mut [], &mut []],
        control: 0.0,
        events: &mut idle,
    };
    let audio: [&mut [f32]; 2] = [&mut left, &mut right];
    let mut outs = [
        none,
        PortOut {
            audio,
            control: 0.0,
            events: &mut events,
        },
    ];
    let params: Vec<Slope> = to.iter().map(|&to| Slope { from: to, to }).collect();
    module.process(&mut Io::new(f, &ins, &mut outs, &params));
    [left, right]
}

type Log = Arc<Mutex<Vec<Vec<f32>>>>;

#[derive(Clone)]
struct Spy(Log, f32);

impl StereoEffect for Spy {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.iter_mut()
            .chain(right)
            .for_each(|sample| *sample *= self.1);
    }

    fn set_params(&mut self, actual: &[f32]) {
        self.0.lock().unwrap().push(actual.to_vec());
        self.1 = actual[0];
    }
}

fn spy(values: &[f32]) -> (EffectModule<Spy>, Log) {
    let log = Arc::new(Mutex::new(Vec::new()));
    (EffectModule::new(Spy(log.clone(), values[0]), values), log)
}

#[test]
fn parameters_are_applied_at_ticks_and_only_when_they_changed() {
    let (mut module, log) = spy(&[2.0, 10.0]);
    let calls = || log.lock().unwrap().clone();
    let input = [[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0]];
    let mut run =
        |tick, to: &[f32]| segment(&mut module, frame(3, 32, tick), to, [&input[0], &input[1]]);
    assert_eq!(run(false, &[3.0, 10.0])[0], [2.0, 4.0, 6.0]);
    assert_eq!(run(true, &[2.0, 10.0])[1], [8.0, 10.0, 12.0]);
    assert!(calls().is_empty());
    assert_eq!(run(true, &[3.0, 10.0])[0], [3.0, 6.0, 9.0]);
    assert_eq!(calls(), [[3.0, 10.0]]);
    assert_eq!(run(false, &[5.0, 7.0])[0], [3.0, 6.0, 9.0]);
    assert_eq!(run(true, &[3.0, 10.0])[0], [3.0, 6.0, 9.0]);
    assert_eq!(calls().len(), 1);
    assert_eq!(run(true, &[3.0, 11.0])[1], [12.0, 15.0, 18.0]);
    assert_eq!(calls(), [[3.0, 10.0], [3.0, 11.0]]);
    run(true, &[f32::NAN, 1.0]);
    run(true, &[f32::NAN, 1.0]);
    assert_eq!(calls().len(), 3);
}

#[test]
fn a_tick_with_fewer_slopes_than_parameters_leaves_the_other_parameters_alone() {
    let input = noise(64, 6);
    let render = |tick: bool, built_from: &[f32], to: &[f32]| {
        let mut module = built(KINDS[1], built_from);
        let f = frame(64, 64, tick);
        segment(module.as_mut(), f, to, [&input[0], &input[1]])
    };
    let untouched = render(false, &[300.0, 4.0, 9.0], &[]);
    assert!(untouched[0].iter().zip(&input[0]).any(|(a, b)| a != b));
    assert_eq!(render(true, &[300.0, 4.0, 9.0], &[]), untouched);
    assert_eq!(render(true, &[300.0, 4.0, 9.0], &[300.0, 4.0]), untouched);
    let moved = render(false, &[600.0, 4.0, 9.0], &[]);
    assert_eq!(render(true, &[300.0, 4.0, 9.0], &[600.0]), moved);
}

#[test]
fn reset_equals_a_fresh_build_from_the_latest_values() {
    for kind in KINDS {
        let (first, latest) = first_and_latest(kind);
        for (rate, salt) in RATES.iter().zip(10..) {
            let (mut dirty, probe) = (noise(700, salt), noise(500, salt + 9));
            [dirty[0][3], dirty[1][5], dirty[0][9]] = [f32::NAN, f32::INFINITY, f32::MAX];
            let (mut rig, mut used) = setup(kind, first, latest, *rate, &dirty);
            rig.run(used.as_mut(), 700);
            used.reset();
            let (mut again, _) = setup(kind, latest, latest, *rate, &probe);
            again.run(used.as_mut(), 500);
            let (mut fresh_rig, mut fresh) = setup(kind, latest, latest, *rate, &probe);
            fresh_rig.run(fresh.as_mut(), 500);
            assert_eq!(out(&again), out(&fresh_rig), "{kind} {rate}");
            assert!(out(&fresh_rig)[0].iter().any(|&b| f32::from_bits(b) != 0.0));
        }
    }
}

#[test]
fn adopt_moves_the_filter_memory_and_adopting_a_silent_instance_keeps_the_new_values() {
    let (history, next, values) = (noise(400, 1), noise(300, 2), [800.0, 2.5, 10.0]);
    let both = [0, 1].map(|ch| [history[ch].clone(), next[ch].clone()].concat());
    let (mut whole_rig, mut whole) = setup(KINDS[1], &values, &values, 48_000, &both);
    whole_rig.run(whole.as_mut(), 700);

    let (mut old_rig, mut old) = setup(KINDS[1], &values, &values, 48_000, &history);
    old_rig.run(old.as_mut(), 400);
    let (mut next_rig, mut new) = setup(KINDS[1], &values, &values, 48_000, &next);
    assert!(new.adopt(&mut *old));
    next_rig.run(new.as_mut(), 300);
    for ch in 0..2 {
        let (adopted, continuous) = (next_rig.audio_out(1, ch), whole_rig.audio_out(1, ch));
        assert_eq!(bits(adopted), bits(&continuous[400..]));
    }

    let mut silent = built(KINDS[1], &[90.0, 12.0, -15.0]);
    let (mut moved_rig, mut moved) = setup(KINDS[1], &values, &values, 48_000, &next);
    assert!(moved.adopt(&mut *silent));
    moved_rig.run(moved.as_mut(), 300);
    let (mut fresh_rig, mut fresh) = setup(KINDS[1], &values, &values, 48_000, &next);
    fresh_rig.run(fresh.as_mut(), 300);
    assert_eq!(out(&moved_rig), out(&fresh_rig));
}

#[test]
fn adopt_keeps_the_values_the_previous_instance_applied_until_the_next_tick() {
    let input = noise(32, 3);
    let (first, latest) = ([300.0, 4.0, 9.0], [2_500.0, 0.9, -7.0]);
    let running = || {
        let mut module = built(KINDS[1], &first);
        let tick = frame(32, 32, true);
        segment(module.as_mut(), tick, &latest, [&input[0], &input[1]]);
        module
    };
    let (mut previous, mut reference) = (running(), running());
    let mut adopting = built(KINDS[1], &[90.0, 12.0, -15.0]);
    assert!(adopting.adopt(&mut *previous));
    let inside = |module: &mut dyn ModuleRuntime| {
        let still = frame(32, 64, false);
        segment(module, still, &[], [&input[0], &input[1]]).map(|channel| bits(&channel))
    };
    assert_eq!(inside(adopting.as_mut()), inside(reference.as_mut()));
}

#[test]
fn adopt_keeps_the_rate_of_the_adopting_instance() {
    let values = [300.0, 4.0, 9.0];
    let mut impulse = vec![0.0; 128];
    impulse[0] = 1.0;
    let input = [impulse.clone(), impulse];
    let (mut fresh_rig, mut fresh) = setup(KINDS[1], &values, &values, 48_000, &input);
    fresh_rig.run(fresh.as_mut(), 128);
    let (mut rig, mut adopting) = setup(KINDS[1], &values, &values, 48_000, &input);
    let mut previous = setup(KINDS[1], &values, &values, 44_100, &[vec![], vec![]]).1;
    assert!(adopting.adopt(&mut *previous));
    assert_eq!(adopting.tail_frames(), fresh.tail_frames());
    rig.run(adopting.as_mut(), 128);
    assert_eq!(out(&rig), out(&fresh_rig));
}

#[derive(Clone)]
struct Echo(f32);

impl StereoEffect for Echo {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right) {
            self.0 = std::mem::replace(sample, self.0);
        }
    }
}

#[test]
fn the_default_adopt_memory_swaps_the_whole_effect_with_the_previous_instance() {
    let mut previous = EffectModule::new(Echo(0.0), &[]);
    let mut adopting = EffectModule::new(Echo(0.0), &[]);
    let feed = |module: &mut dyn ModuleRuntime, left: f32, right: f32| {
        segment(module, frame(1, 32, false), &[], [&[left], &[right]])
    };
    feed(&mut previous, 5.0, 6.0);
    feed(&mut adopting, 0.0, 9.0);
    assert!(adopting.adopt(&mut previous));
    assert_eq!(feed(&mut adopting, 0.0, 0.0), [vec![6.0], vec![0.0]]);
    assert_eq!(feed(&mut previous, 0.0, 0.0), [vec![9.0], vec![0.0]]);
}

#[test]
fn a_build_with_fewer_values_than_parameters_still_follows_every_parameter() {
    for kind in KINDS {
        let def = ModuleRegistry::builtin().module(kind, 1).unwrap().clone();
        let (first, latest) = first_and_latest(kind);
        let input = noise(300, 3);
        let (mut rig, mut full) = setup(kind, first, latest, 48_000, &input);
        rig.run(full.as_mut(), 300);
        let values = &first[..first.len() - 1];
        let build = Build {
            rate: 48_000,
            values,
            instance: 0,
            voice: 0,
            assets: &[],
        };
        let (mut short_rig, _) = setup(kind, first, latest, 48_000, &input);
        short_rig.run((def.build)(&build).as_mut(), 300);
        assert_eq!(out(&short_rig), out(&rig), "{kind}");
    }
}

#[test]
fn adopt_refuses_other_types_and_the_box_itself_never_downcasts() {
    let mut gain = built(KINDS[0], &[0.0]);
    let mut peq = built(KINDS[1], &[1_000.0, 1.0, 0.0]);
    assert!(!gain.adopt(&mut *peq) && !peq.adopt(&mut *gain));
    assert!(gain.adopt(&mut *built(KINDS[0], &[-3.0])));
    let mut a = spy(&[1.0]).0;
    let mut boxed: Box<dyn ModuleRuntime> = Box::new(spy(&[2.0]).0);
    assert!(boxed
        .as_any_mut()
        .downcast_mut::<EffectModule<Spy>>()
        .is_none());
    assert!((*boxed)
        .as_any_mut()
        .downcast_mut::<EffectModule<Spy>>()
        .is_some());
    assert!(a.adopt(&mut *boxed));
    let boxed_ref = &mut boxed;
    assert!(a.adopt(&mut **boxed_ref));
}

struct Meter(Box<dyn ModuleRuntime>, usize);

impl ModuleRuntime for Meter {
    fn process(&mut self, io: &mut Io<'_>) {
        self.1 += heap_events(|| self.0.process(io));
    }

    fn reset(&mut self) {
        self.1 += heap_events(|| self.0.reset());
    }
}

#[test]
fn processing_resetting_and_adopting_do_not_allocate() {
    assert!(heap_events(|| drop(std::hint::black_box(vec![1u8; 64]))) > 0);
    for kind in KINDS {
        let (first, latest) = first_and_latest(kind);
        let (rig, module) = setup(kind, first, latest, 48_000, &noise(1000, 5));
        let mut meter = Meter(module, 0);
        rig.cuts(9).run(&mut meter, 1000);
        meter.reset();
        assert_eq!(meter.1, 0, "{kind}");
        let (mut previous, mut next) = (built(kind, first), built(kind, latest));
        assert_eq!(
            heap_events(|| assert!(next.adopt(&mut *previous))),
            0,
            "{kind}"
        );
        let tail = heap_events(|| {
            std::hint::black_box(next.tail_frames());
        });
        assert_eq!(tail, 0, "{kind}");
    }
}

#[test]
fn long_and_short_segments_behave_like_the_legacy_effect_fed_silence() {
    let values = [500.0, 6.0, 15.0];
    let mut legacy = (ModuleRegistry::builtin().get(KINDS[1], 1).unwrap().build)(&values, 48_000);
    let mut feed = |mut left: Vec<f32>, mut right: Vec<f32>| {
        legacy.process(&mut left, &mut right);
        [bits(&left), bits(&right)]
    };
    let (mut described, burst) = (built(KINDS[1], &values), noise(100, 7));
    let long = segment(
        described.as_mut(),
        frame(100, 128, false),
        &[],
        [&burst[0], &burst[1]],
    );
    assert_eq!(
        [bits(&long[0]), bits(&long[1])],
        feed(burst[0].clone(), burst[1].clone())
    );
    let ringing = segment(
        described.as_mut(),
        frame(40, 128, false),
        &[],
        [&burst[0][..39], &[]],
    );
    assert_eq!(
        [bits(&ringing[0]), bits(&ringing[1])],
        feed(vec![0.0; 40], vec![0.0; 40])
    );
    assert!(ringing[0].iter().any(|&s| s != 0.0));
}

#[derive(Clone)]
struct Count(Arc<AtomicUsize>);

impl StereoEffect for Count {
    fn process(&mut self, left: &mut [f32], _right: &mut [f32]) {
        self.0.fetch_add(left.len(), Ordering::Relaxed);
    }
}

#[test]
fn the_work_of_a_call_follows_the_buffers_it_was_given_and_not_the_frames_it_claims() {
    let seen = Arc::new(AtomicUsize::new(0));
    let mut module = EffectModule::new(Count(seen.clone()), &[]);
    let total = || seen.load(Ordering::Relaxed);
    let claims = Frame {
        frames: u32::MAX,
        offset: 0,
        length: u32::MAX,
        tick: None,
        grid: 0,
    };
    module.process(&mut Io::new(claims, &[], &mut [], &[]));
    assert_eq!(total(), 0);
    let ins = [PortIn {
        audio: [&[], &[1.0; 40]],
        control: Slope::default(),
        events: &[],
    }];
    let listening = Frame {
        frames: 40,
        ..claims
    };
    module.process(&mut Io::new(listening, &ins, &mut [], &[]));
    assert_eq!(total(), 40);
    segment(&mut module, frame(100, 128, false), &[], [&[], &[]]);
    assert_eq!(total(), 140);
}

fn linear_db(db: f64) -> f64 {
    if db <= -120.0 {
        0.0
    } else {
        10f64.powf(db / 20.0)
    }
}

fn ramped(
    kind: &str,
    schedules: &[Vec<f32>],
    rate: u32,
    input: &[Vec<f32>; 2],
) -> (Rig, Box<dyn ModuleRuntime>) {
    let def = ModuleRegistry::builtin().module(kind, 1).unwrap().clone();
    let mut rig = Rig::new(&def.description, rate);
    for (index, schedule) in schedules.iter().enumerate() {
        rig.set_param(index, schedule);
    }
    rig.feed_audio(0, 0, &input[0]);
    rig.feed_audio(0, 1, &input[1]);
    let module = rig.build(def.build);
    (rig, module)
}

fn between(from: f64, to: f64, position: usize) -> f64 {
    let fraction = ((position % 32) + 1) as f64 / 32.0;
    from * (1.0 - fraction) + to * fraction
}

#[test]
fn a_gain_that_changes_inside_a_period_follows_the_straight_line_between_its_two_ends() {
    let tone: Vec<f32> = (0..160)
        .map(|n| (0.5 * (TAU * 1_000.0 * f64::from(n) / 48_000.0).sin()) as f32)
        .collect();
    let input = [tone.clone(), tone];
    for (from, to) in [
        (0.0_f32, -24.0_f32),
        (-24.0, 6.0),
        (-120.0, 0.0),
        (0.0, -120.0),
    ] {
        let (mut rig, mut module) = ramped("purloom.gain", &[vec![from, to]], 48_000, &input);
        rig.run(module.as_mut(), 160);
        let (start, end) = (linear_db(f64::from(from)), linear_db(f64::from(to)));
        let mut worst = 0.0_f64;
        for (ch, source) in input.iter().enumerate() {
            for (n, &heard) in rig.audio_out(1, ch).iter().enumerate() {
                let gain = match n / 32 {
                    0 => start,
                    1 => between(start, end, n),
                    _ => end,
                };
                worst = worst.max((f64::from(heard) - f64::from(source[n]) * gain).abs());
            }
        }
        println!("gain {from} dB to {to} dB: worst deviation {worst:e}");
        assert!(
            worst <= 1e-6,
            "{from} dB to {to} dB: the gain left the line between its ends by {worst:e}"
        );
        for (ch, source) in input.iter().enumerate() {
            assert_eq!(
                rig.audio_out(1, ch)[63],
                source[63] * end as f32,
                "{from} dB to {to} dB: the last frame of the period is not on the end gain"
            );
        }
    }
}

fn peaking(frequency: f64, q: f64, gain_db: f64, rate: f64) -> ([f64; 3], [f64; 2]) {
    let a = 10f64.powf(gain_db / 40.0);
    let (sin, cos) = (TAU * frequency / rate).sin_cos();
    let alpha = sin / (2.0 * q);
    let a0 = 1.0 + alpha / a;
    (
        [
            (1.0 + alpha * a) / a0,
            -2.0 * cos / a0,
            (1.0 - alpha * a) / a0,
        ],
        [-2.0 * cos / a0, (1.0 - alpha / a) / a0],
    )
}

type Coefficients = ([f64; 3], [f64; 2]);

fn reference_peq(
    input: &[f32],
    gains: &[f32],
    section: impl Fn(f64, f64, f64) -> Coefficients,
) -> Vec<f64> {
    let (mut x, mut y) = ([0.0_f64; 2], [0.0_f64; 2]);
    let end = |period: usize| f64::from(gains[period.min(gains.len() - 1)]);
    input
        .iter()
        .enumerate()
        .map(|(n, &sample)| {
            let period = n / 32;
            let to = end(period);
            let from = if period == 0 { to } else { end(period - 1) };
            let fraction = ((n % 32) + 1) as f64 / 32.0;
            let (b, a) = section(from, to, fraction);
            let sample = f64::from(sample);
            let heard = b[0] * sample + b[1] * x[0] + b[2] * x[1] - a[0] * y[0] - a[1] * y[1];
            x = [sample, x[0]];
            y = [heard, y[0]];
            heard
        })
        .collect()
}

fn recomputed(frequency: f64, q: f64) -> impl Fn(f64, f64, f64) -> Coefficients {
    move |from, to, fraction| {
        peaking(
            frequency,
            q,
            from * (1.0 - fraction) + to * fraction,
            48_000.0,
        )
    }
}

fn blended(frequency: f64, q: f64) -> impl Fn(f64, f64, f64) -> Coefficients {
    move |from, to, fraction| {
        let (b_from, a_from) = peaking(frequency, q, from, 48_000.0);
        let (b_to, a_to) = peaking(frequency, q, to, 48_000.0);
        let mix = |a: f64, b: f64| a * (1.0 - fraction) + b * fraction;
        (
            [0, 1, 2].map(|i| mix(b_from[i], b_to[i])),
            [0, 1].map(|i| mix(a_from[i], a_to[i])),
        )
    }
}

type Section = Box<dyn Fn(f64, f64, f64) -> Coefficients>;

fn peq_worst_deviations(reference: fn(f64, f64) -> Section) -> Vec<(String, f64)> {
    let input = noise(1_100, 21);
    let gains: Vec<f32> = (0..=30).map(|k| 24.0 * k as f32 / 30.0).collect();
    let mut worst = Vec::new();
    for frequency in [20.0_f32, 1_000.0, 20_000.0] {
        for q in [0.707_f32, 40.0] {
            let schedules = [vec![frequency], vec![q], gains.clone()];
            let (mut rig, mut module) = ramped("purloom.peq", &schedules, 48_000, &input);
            rig.run(module.as_mut(), 1_100);
            let section = reference(f64::from(frequency), f64::from(q));
            let mut largest = 0.0_f64;
            for (ch, source) in input.iter().enumerate() {
                let wanted = reference_peq(source, &gains, &section);
                for (heard, want) in rig.audio_out(1, ch).iter().zip(&wanted) {
                    assert!(heard.is_finite());
                    largest = largest.max((f64::from(*heard) - want).abs());
                }
            }
            worst.push((format!("{frequency} Hz Q {q}"), largest));
        }
    }
    worst
}

fn assert_within(what: &str, tolerance: f64, worst: &[(String, f64)]) {
    let lines: Vec<String> = worst
        .iter()
        .map(|(label, value)| format!("{label}: worst deviation {value:e}"))
        .collect();
    println!("{what}\n{}", lines.join("\n"));
    assert!(
        worst.iter().all(|(_, value)| *value <= tolerance),
        "{what} (tolerance {tolerance:e}):\n{}",
        lines.join("\n")
    );
}

#[test]
fn a_peq_gain_that_changes_inside_a_period_follows_the_filter_of_every_frame() {
    let worst = peq_worst_deviations(|frequency, q| Box::new(recomputed(frequency, q)));
    assert_within(
        "the filter did not follow the gain frame by frame",
        3e-3,
        &worst,
    );
}

#[test]
fn a_peq_blends_the_coefficients_of_the_two_ends_of_the_period() {
    let worst = peq_worst_deviations(|frequency, q| Box::new(blended(frequency, q)));
    assert_within(
        "the filter is not the blend of the coefficients of the two ends",
        5e-6,
        &worst,
    );
}

#[test]
fn a_frequency_sweep_at_the_highest_q_stays_finite_and_bounded() {
    let sweep: Vec<f32> = (0..=150)
        .map(|k| (20.0 * 1_000f64.powf(f64::from(k) / 150.0)) as f32)
        .collect();
    let input = noise(4_900, 11);
    let schedules = [sweep, vec![40.0], vec![24.0]];
    let (mut rig, mut module) = ramped("purloom.peq", &schedules, 48_000, &input);
    rig.run(module.as_mut(), 4_900);
    for ch in 0..2 {
        for (n, sample) in rig.audio_out(1, ch).iter().enumerate() {
            assert!(
                sample.is_finite() && sample.abs() < 200.0,
                "channel {ch} frame {n}: {sample}"
            );
        }
    }
}

#[test]
fn slopes_with_hostile_ends_never_panic_or_make_nan_at_any_rate() {
    let hostile = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        -f32::MAX,
        f32::MIN_POSITIVE,
        0.0,
        -0.0,
        0.707,
        1.0,
        24.0,
        -24.0,
        40.0,
        1e30,
        20_000.0,
        24_000.0,
        -120.0,
    ];
    let schedule = |salt: usize| -> Vec<f32> {
        (0..hostile.len() * 4)
            .map(|k| hostile[(k * (salt + 2) + salt) % hostile.len()])
            .collect()
    };
    let frames = 32 * hostile.len() * 4;
    let input = noise(frames, 31);
    for kind in KINDS {
        let count = if kind == KINDS[0] { 1 } else { 3 };
        for rate in [0, 8_000, 44_100, 48_000, 96_000, 384_000] {
            let schedules: Vec<Vec<f32>> = (0..count).map(|i| schedule(i + 3)).collect();
            let (mut rig, mut module) = ramped(kind, &schedules, rate, &input);
            rig.run(module.as_mut(), frames);
            for ch in 0..2 {
                for (n, sample) in rig.audio_out(1, ch).iter().enumerate() {
                    assert!(
                        sample.is_finite() && sample.abs() < 1e4,
                        "{kind} {rate} channel {ch} frame {n}: {sample}"
                    );
                }
            }
        }
    }
}

type Pair = (&'static [f32], &'static [f32]);

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const NEG_INF: f32 = f32::NEG_INFINITY;

const GAIN_CASE: [Pair; 1] = [(
    &[30.0, -200.0, 1e9, -1e9, 24.0, NAN, INF, NEG_INF, 0.0],
    &[24.0, -120.0, 24.0, -120.0, 24.0, 0.0, 0.0, 0.0, 0.0],
)];

const PEQ_CASE: [Pair; 3] = [
    (
        &[5.0, 50_000.0, 1e30, -3.0, 20.0, NAN, INF, NEG_INF, 1_000.0],
        &[
            20.0, 20_000.0, 20_000.0, 20.0, 20.0, 1_000.0, 1_000.0, 1_000.0, 1_000.0,
        ],
    ),
    (
        &[0.01, 100.0, 1e9, -1.0, 0.1, NAN, INF, NEG_INF, 0.707],
        &[0.1, 40.0, 40.0, 0.1, 0.1, 0.707, 0.707, 0.707, 0.707],
    ),
    (
        &[-100.0, 100.0, 1e9, -1e9, 24.0, NAN, INF, NEG_INF, 0.0],
        &[-24.0, 24.0, 24.0, -24.0, 24.0, 0.0, 0.0, 0.0, 0.0],
    ),
];

#[test]
fn slope_ends_outside_the_declared_range_render_like_the_nearest_end_of_the_range() {
    let input = noise(288, 41);
    let cases: [(&str, &[Pair]); 2] = [(KINDS[0], &GAIN_CASE), (KINDS[1], &PEQ_CASE)];
    for (kind, parameters) in cases {
        for rate in [44_100, 48_000, 96_000] {
            let render = |pick: fn(&Pair) -> Vec<f32>| {
                let schedules: Vec<Vec<f32>> = parameters.iter().map(pick).collect();
                let (mut rig, mut module) = ramped(kind, &schedules, rate, &input);
                rig.run(module.as_mut(), 288);
                [0, 1].map(|ch| bits(rig.audio_out(1, ch)))
            };
            assert_eq!(
                render(|pair| pair.0.to_vec()),
                render(|pair| pair.1.to_vec()),
                "{kind} {rate}"
            );
        }
    }
}

#[test]
fn processing_with_parameters_that_move_every_period_does_not_allocate() {
    assert!(heap_events(|| drop(std::hint::black_box(vec![1u8; 64]))) > 0);
    let schedules = [
        vec![(0..40).map(|k| -24.0 + 0.6 * k as f32).collect::<Vec<_>>()],
        vec![
            (0..40).map(|k| 200.0 + 50.0 * k as f32).collect(),
            vec![0.7; 40],
            (0..40).map(|k| 12.0 - 0.5 * k as f32).collect(),
        ],
    ];
    for (kind, schedule) in KINDS.into_iter().zip(&schedules) {
        let (rig, module) = ramped(kind, schedule, 48_000, &noise(1_500, 7));
        let mut meter = Meter(module, 0);
        rig.cuts(9).run(&mut meter, 1_500);
        assert_eq!(meter.1, 0, "{kind}");
    }
}

#[test]
fn the_fraction_of_a_period_counts_its_samples_and_ends_at_exactly_one() {
    let slopes = [Slope { from: 0.0, to: 1.0 }];
    let ramp = |offset, length| ParamRamp {
        slopes: &slopes,
        offset,
        length,
    };
    assert_eq!(ramp(0, 32).fraction(0), 1.0 / 32.0);
    assert_eq!(ramp(0, 32).fraction(31), 1.0);
    assert_eq!(ramp(8, 32).fraction(0), 9.0 / 32.0);
    assert_eq!(ramp(8, 32).fraction(23), 1.0);
    assert_eq!(ramp(8, 32).fraction(500), 1.0);
    assert_eq!(ramp(0, 0).fraction(0), 1.0);
    assert!(!ramp(0, 32).is_flat());
    let still = [Slope { from: 0.5, to: 0.5 }];
    let flat = ParamRamp {
        slopes: &still,
        offset: 0,
        length: 32,
    };
    assert!(flat.is_flat());
}
