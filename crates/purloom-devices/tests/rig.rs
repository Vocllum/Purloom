use purloom_devices::{
    partition_mismatch, Build, Curve, Dir, Domain, Event, EventKind, Io, ModuleDescription,
    ModuleRegistry, ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec,
    PortDesc, Rig, Slope, Unit,
};

fn port(id: &str, domain: Domain, dir: Dir, channels: u8) -> PortDesc {
    let (id, name, unit) = (ParameterId::new(id).unwrap(), id.into(), Unit::Unitless);
    PortDesc {
        id,
        name,
        domain,
        dir,
        unit,
        channels,
        fallback: false,
    }
}

fn description() -> ModuleDescription {
    let spec = ParameterSpec::new(0.0, 8.0, 2.0, Curve::Linear, true).unwrap();
    let param = |id: &str| {
        ParameterDefinition::new(ParameterId::new(id).unwrap(), id, Unit::Unitless, spec).unwrap()
    };
    let ports = vec![
        port("ev", Domain::Event, Dir::In, 1),
        port("in", Domain::Audio, Dir::In, 2),
        port("out", Domain::Audio, Dir::Out, 2),
        port("side", Domain::Audio, Dir::Out, 1),
        port("mono", Domain::Audio, Dir::In, 1),
        port("sent", Domain::Event, Dir::Out, 1),
    ];
    let caps = ModuleRegistry::builtin()
        .module("purloom.gain", 1)
        .unwrap()
        .description
        .caps;
    let params = ParameterSet::new(vec![param("a"), param("b")]).unwrap();
    ModuleDescription::new("test.subject", 1, ports, params, caps).unwrap()
}

fn note(frame: i64, key: u8) -> Event {
    Event {
        frame,
        kind: EventKind::NoteOn,
        note: 1,
        key,
        value: 1.0,
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Pass,
    Filter,
    Ramp,
    RampIgnoringOffset,
}

type Call = (u32, u32, i64, Vec<u8>, [Slope; 2]);

struct Subject {
    mode: Mode,
    gain: f32,
    state: [f32; 2],
    log: Vec<Call>,
}

impl Subject {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            gain: 2.0,
            state: [0.0; 2],
            log: Vec::new(),
        }
    }
}

impl ModuleRuntime for Subject {
    fn process(&mut self, io: &mut Io<'_>) {
        let (frames, slope) = (io.frames(), io.param(0));
        let tick = io.tick().map_or(0, |tick| tick.frames);
        let keys = io.events_in(0).iter().map(|e| e.key).collect();
        self.log
            .push((frames as u32, tick, io.grid(), keys, [slope, io.param(1)]));
        if tick > 0 {
            self.gain = slope.to;
        }
        let ramps: Vec<f32> = (0..frames)
            .map(|i| match self.mode {
                Mode::Ramp => io.ramp(slope, i),
                _ => slope.from + (slope.to - slope.from) * (i + 1) as f32 / 32.0,
            })
            .collect();
        for ch in 0..2 {
            let input = io.audio_in(1, ch).to_vec();
            for (i, out) in io.audio_out(2, ch).iter_mut().enumerate() {
                self.state[ch] = self.state[ch] * 0.5 + input[i] * self.gain;
                *out = match self.mode {
                    Mode::Pass => input[i],
                    Mode::Filter => self.state[ch],
                    Mode::Ramp | Mode::RampIgnoringOffset => ramps[i],
                };
            }
        }
    }

    fn reset(&mut self) {}
}

fn run(rig: &mut Rig, frames: usize) -> Subject {
    let mut subject = Subject::new(Mode::Pass);
    rig.run(&mut subject, frames);
    subject
}

#[test]
fn a_single_pass_splits_at_periods_and_event_frames_and_ticks_at_period_starts() {
    let mut rig = Rig::new(&description(), 48_000);
    [note(40, 2), note(10, 1), note(10, 3)]
        .into_iter()
        .for_each(|e| rig.push_event(0, e));
    let log = run(&mut rig, 100).log;
    let shape: Vec<(u32, u32, i64)> = log.iter().map(|c| (c.0, c.1, c.2)).collect();
    let expected = [
        (10, 32, 0),
        (22, 0, 10),
        (8, 32, 32),
        (24, 0, 40),
        (32, 32, 64),
        (4, 32, 96),
    ];
    assert_eq!(shape, expected);
    let delivered: Vec<(i64, Vec<u8>)> = log
        .iter()
        .filter(|c| !c.3.is_empty())
        .map(|c| (c.2, c.3.clone()))
        .collect();
    assert_eq!(delivered, [(10, vec![1, 3]), (40, vec![2])]);
}

#[test]
fn cuts_stay_inside_periods_cover_the_run_and_keep_the_grid_continuous() {
    for seed in [1u64, 2, 3, 0xDEAD_BEEF] {
        let mut rig = Rig::new(&description(), 44_100).cuts(seed);
        let mut position = 0;
        let mut seen = std::collections::BTreeSet::new();
        for (frames, tick, grid, ..) in run(&mut rig, 300).log {
            assert!((1..=32).contains(&frames) && grid == position);
            assert_eq!(tick > 0, position % 32 == 0);
            assert!(position % 32 + i64::from(frames) <= 32);
            seen.insert(frames);
            position += i64::from(frames);
        }
        assert_eq!(position, 300);
        assert!(seen.len() >= 8, "{seen:?}");
    }
}

#[test]
fn audio_is_zero_extended_runs_continue_and_bad_indices_are_ignored() {
    let samples: Vec<f32> = (0..70).map(|n| n as f32).collect();
    let mut rig = Rig::new(&description(), 48_000);
    rig.feed_audio(1, 0, &samples[..30]);
    rig.feed_audio(1, 0, &samples[30..]);
    rig.feed_audio(1, 1, &[1.0, 2.0, 3.0]);
    rig.feed_audio(9, 0, &[1.0]);
    rig.feed_audio(1, 5, &[1.0]);
    rig.push_event(9, note(0, 0));
    rig.set_param(9, &[1.0]);
    let mut subject = Subject::new(Mode::Pass);
    for frames in [13, 0, 40, 17] {
        rig.run(&mut subject, frames);
    }
    assert_eq!(rig.audio_out(2, 0), samples);
    assert_eq!(rig.audio_out(2, 1)[..4], [1.0, 2.0, 3.0, 0.0]);
    assert_eq!(subject.log.last().map(|call| call.2), Some(64));
    assert!(rig.audio_out(2, 2).is_empty() && rig.audio_out(9, 0).is_empty());
}

struct Misuse(Vec<usize>);

impl ModuleRuntime for Misuse {
    fn process(&mut self, io: &mut Io<'_>) {
        io.audio_out(1, 0).fill(1.0);
        io.audio_out(3, 1).fill(2.0);
        io.audio_out(3, 0).fill(3.0);
        [0, 2, 5].map(|port| io.event_out(port, note(0, port as u8)));
        self.0.extend([
            io.audio_in(2, 0).len(),
            io.audio_in(0, 0).len(),
            io.events_in(2).len(),
            io.audio_in(1, 0).len(),
            io.audio_in(4, 0).len(),
            io.audio_in(4, 1).len(),
        ]);
    }

    fn reset(&mut self) {}
}

#[test]
fn only_the_slots_of_the_direction_domain_and_channels_of_a_port_are_live() {
    let mut rig = Rig::new(&description(), 48_000);
    rig.feed_audio(1, 0, &[1.0; 40]);
    rig.feed_audio(2, 0, &[5.0; 40]);
    rig.feed_audio(4, 0, &[1.0; 40]);
    rig.feed_audio(4, 1, &[1.0; 40]);
    rig.push_event(2, note(0, 7));
    let mut misuse = Misuse(Vec::new());
    rig.run(&mut misuse, 40);
    assert_eq!(misuse.0, [0, 0, 0, 32, 32, 0, 0, 0, 0, 8, 8, 0]);
    assert_eq!(rig.events_out(5), [note(0, 5)]);
    assert!([0, 2, 4, 99].iter().all(|&p| rig.events_out(p).is_empty()));
    assert!(rig.audio_out(1, 0).is_empty() && rig.audio_out(3, 1).is_empty());
    assert_eq!(rig.audio_out(3, 0), [3.0; 40]);
    let mut hostile = description();
    hostile.ports[1].channels = 200;
    Rig::new(&hostile, 48_000).feed_audio(1, 150, &[1.0]);
}

#[test]
fn a_hostile_channel_count_still_gives_a_module_two_channels_at_most() {
    for channels in [3, 200, u8::MAX] {
        let mut hostile = description();
        hostile.ports[1].channels = channels;
        hostile.ports[2].channels = channels;
        let mut rig = Rig::new(&hostile, 48_000);
        (0..=usize::from(channels)).for_each(|ch| rig.feed_audio(1, ch, &[1.0; 40]));
        run(&mut rig, 40);
        assert_eq!(rig.audio_out(2, 1), [1.0; 40]);
        assert!(rig.audio_out(2, 2).is_empty());
    }
}

#[test]
fn a_run_is_cut_to_the_longest_length_instead_of_allocating_it() {
    let mut rig = Rig::new(&description(), 48_000);
    let mut subject = Subject::new(Mode::Pass);
    rig.run(&mut subject, usize::MAX);
    assert_eq!(rig.audio_out(2, 0).len(), 1 << 20);
    rig.run(&mut subject, 40);
    assert_eq!(rig.audio_out(2, 0).len(), (1 << 20) + 40);
}

#[test]
fn parameter_schedules_give_slopes_from_the_previous_period_and_repeat_the_last_value() {
    let mut rig = Rig::new(&description(), 48_000);
    rig.set_param(0, &[1.0, 3.0, 5.0]);
    let log = run(&mut rig, 160).log;
    let slope = |from, to| Slope { from, to };
    let first: Vec<Slope> = log.iter().map(|call| call.4[0]).collect();
    assert_eq!(
        first,
        [
            slope(1.0, 1.0),
            slope(1.0, 3.0),
            slope(3.0, 5.0),
            slope(5.0, 5.0),
            slope(5.0, 5.0)
        ]
    );
    assert!(log.iter().all(|call| call.4[1] == slope(2.0, 2.0)));
}

fn check(make: fn(&Build<'_>) -> Box<dyn ModuleRuntime>) -> Option<String> {
    let setup = |rig: &mut Rig| {
        let input: Vec<f32> = (0..700)
            .map(|n| ((n * 37 % 101) as f32 - 50.0) / 50.0)
            .collect();
        rig.feed_audio(1, 0, &input);
        rig.feed_audio(1, 1, &input);
        rig.set_param(0, &[0.5, 2.0, 1.5, 7.0, 0.0]);
        rig.push_event(0, note(77, 1));
        rig.push_event(0, note(333, 2));
    };
    partition_mismatch(
        &description(),
        48_000,
        make,
        &setup,
        700,
        &[11, 22, 33, 44, 55, 66],
    )
}

#[test]
fn the_rig_accepts_modules_that_ignore_the_partition_and_flags_those_that_do_not() {
    assert_eq!(check(|_| Box::new(Subject::new(Mode::Filter))), None);
    assert_eq!(check(|_| Box::new(Subject::new(Mode::Ramp))), None);
    assert_eq!(check(|_| Box::new(Subject::new(Mode::Pass))), None);
    let flagged = check(|_| Box::new(Subject::new(Mode::RampIgnoringOffset)));
    assert!(flagged.is_some_and(|message| message.starts_with("seed ")));
}

struct Probe(fn(usize) -> f32, usize);

impl ModuleRuntime for Probe {
    fn process(&mut self, io: &mut Io<'_>) {
        let value = (self.0)(io.frames());
        io.audio_out(2, self.1).fill(value);
    }

    fn reset(&mut self) {}
}

#[test]
fn outputs_are_compared_on_every_channel_and_bit_for_bit() {
    type Make = fn(&Build<'_>) -> Box<dyn ModuleRuntime>;
    let flagged =
        |make: Make| partition_mismatch(&description(), 48_000, make, &|_| {}, 100, &[1, 2, 3]);
    let right = flagged(|_| Box::new(Probe(|frames| frames as f32, 1)));
    assert!(right.is_some_and(|message| message.contains("channel 1")));
    assert_eq!(flagged(|_| Box::new(Probe(|_| f32::NAN, 0))), None);
    let signed = flagged(|_| Box::new(Probe(|n| if n % 2 == 0 { 0.0 } else { -0.0 }, 0)));
    assert!(signed.is_some());
}
