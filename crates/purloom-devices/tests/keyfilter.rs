mod common;
mod modsupport;

use modsupport::{build, def, defaults, expect_description, silent, Rng};
use purloom_devices::modulator::Tick;
use purloom_devices::Dir::{In, Out};
use purloom_devices::Domain::Event as EventDomain;
use purloom_devices::EventKind::{AllNotesOff, AllSoundOff, NoteOff, NoteOn, Sustain, Trigger};
use purloom_devices::ScopeCap::Either;
use purloom_devices::{
    check_wire_keys, Conversion, Curve, Event, EventBuf, EventKind, Frame, Io, ModuleRuntime,
    PortOut, Slope,
};

const KIND: &str = "purloom.keyfilter";
const PERIOD: i64 = 32;

fn event(frame: i64, kind: EventKind, note: u64, key: u8) -> Event {
    Event {
        frame,
        kind,
        note,
        key,
        value: 0.5,
    }
}

struct Pass {
    events: Vec<Event>,
    dropped: u32,
}

fn step(
    module: &mut dyn ModuleRuntime,
    here: &[Event],
    frame: Frame,
    slopes: &[Slope; 2],
    buffers: &mut [EventBuf; 2],
) {
    let ins = [
        purloom_devices::PortIn {
            events: here,
            ..silent()
        },
        silent(),
    ];
    let [first, second] = buffers;
    first.clear();
    second.clear();
    let mut outs = [
        PortOut {
            audio: [&mut [], &mut []],
            control: 0.0,
            events: first,
        },
        PortOut {
            audio: [&mut [], &mut []],
            control: 0.0,
            events: second,
        },
    ];
    module.process(&mut Io::new(frame, &ins, &mut outs, slopes));
}

fn run_with(
    module: &mut dyn ModuleRuntime,
    events: &[Event],
    frames: i64,
    ranges: &dyn Fn(i64) -> (f32, f32),
    cuts: Option<u64>,
    capacity: usize,
) -> Pass {
    let mut rng = Rng::new(cuts.unwrap_or(0));
    let (mut position, mut next) = (0_i64, 0);
    let mut collected = Vec::new();
    let mut buffers = [EventBuf::new(capacity), EventBuf::new(capacity)];
    let mut dropped = 0;
    while position < frames {
        let here_end = events[next..]
            .iter()
            .take_while(|queued| queued.frame <= position)
            .count();
        let here = &events[next..next + here_end];
        next += here_end;
        let mut end = (position / PERIOD * PERIOD + PERIOD).min(frames);
        if let Some(queued) = events.get(next) {
            end = end.min(queued.frame.max(position + 1));
        }
        if cuts.is_some() {
            end = end.min(position + 1 + rng.below(32) as i64);
        }
        let (low, high) = ranges(position / PERIOD);
        let slopes = [
            Slope { from: low, to: low },
            Slope {
                from: high,
                to: high,
            },
        ];
        let frame = Frame {
            frames: (end - position) as u32,
            offset: (position % PERIOD) as u32,
            length: PERIOD as u32,
            tick: (position % PERIOD == 0).then(|| Tick::free(32)),
            grid: position,
        };
        step(module, here, frame, &slopes, &mut buffers);
        collected.extend_from_slice(buffers[1].as_slice());
        dropped += buffers[1].dropped();
        position = end;
    }
    Pass {
        events: collected,
        dropped,
    }
}

fn fresh() -> Box<dyn ModuleRuntime> {
    let d = def(KIND);
    build(&d, 48_000, &defaults(&d))
}

fn run(events: &[Event], frames: i64, range: (f32, f32)) -> Pass {
    run_with(fresh().as_mut(), events, frames, &move |_| range, None, 256)
}

fn naive(events: &[Event], low: i32, high: i32) -> Vec<Event> {
    let (mut held, mut out): (Vec<u64>, Vec<Event>) = (Vec::new(), Vec::new());
    for e in events {
        match e.kind {
            NoteOn if (low..=high).contains(&i32::from(e.key)) => {
                if held.contains(&e.note) {
                    out.push(*e);
                } else if held.len() < 128 {
                    held.push(e.note);
                    out.push(*e);
                }
            }
            NoteOff => {
                if let Some(at) = held.iter().position(|&note| note == e.note) {
                    held.remove(at);
                    out.push(*e);
                }
            }
            Sustain => out.push(*e),
            AllNotesOff | AllSoundOff => {
                held.clear();
                out.push(*e);
            }
            _ => {}
        }
    }
    out
}

#[test]
fn only_the_keys_in_range_start_and_their_ends_follow() {
    let mut events = Vec::new();
    for key in 0..=127_u8 {
        events.push(event(
            40 + i64::from(key) * 3,
            NoteOn,
            1_000 + u64::from(key),
            key,
        ));
    }
    for key in 0..=127_u8 {
        events.push(event(
            600 + i64::from(key) * 3,
            NoteOff,
            1_000 + u64::from(key),
            key,
        ));
    }
    let pass = run(&events, 1_200, (60.0, 72.0));
    let kept: Vec<Event> = events
        .iter()
        .filter(|e| (60..=72).contains(&e.key))
        .copied()
        .collect();
    assert_eq!(pass.events, kept);
    assert_eq!(pass.events.len(), 26);
    assert_eq!(pass.dropped, 0);
    let everything = run(&events, 1_200, (0.0, 127.0));
    assert_eq!(everything.events, events);
    let nothing = run(&events, 1_200, (80.0, 70.0));
    assert!(nothing.events.is_empty());
}

#[test]
fn pedal_and_the_all_events_always_pass_and_triggers_are_dropped() {
    let events = [
        event(1, Sustain, 0, 0),
        event(2, Trigger, 0, 60),
        event(3, AllNotesOff, 0, 0),
        event(4, AllSoundOff, 0, 0),
        event(5, NoteOff, 9, 60),
    ];
    let pass = run(&events, 64, (100.0, 101.0));
    assert_eq!(pass.events, [events[0], events[2], events[3]]);
}

#[test]
fn a_note_off_follows_its_note_on_after_the_range_changed() {
    let events = [
        event(10, NoteOn, 7, 64),
        event(100, NoteOn, 8, 64),
        event(150, NoteOn, 9, 105),
        event(200, NoteOff, 7, 64),
        event(300, NoteOff, 8, 64),
        event(320, NoteOff, 9, 105),
    ];
    let range = |period: i64| {
        if period < 3 {
            (60.0, 72.0)
        } else {
            (100.0, 110.0)
        }
    };
    let pass = run_with(fresh().as_mut(), &events, 400, &range, None, 256);
    assert_eq!(pass.events, [events[0], events[2], events[3], events[5]]);
}

#[test]
fn the_table_holds_128_notes_and_drops_the_rest_with_their_ends() {
    let ons: Vec<Event> = (0..130)
        .map(|n| event(n, NoteOn, 500 + n as u64, 64))
        .collect();
    let offs: Vec<Event> = (0..130)
        .map(|n| event(200 + n, NoteOff, 500 + n as u64, 64))
        .collect();
    let mut events: Vec<Event> = ons.iter().chain(&offs).copied().collect();
    events.push(event(400, NoteOn, 9_000, 64));
    events.push(event(401, NoteOff, 9_000, 64));
    let pass = run(&events, 500, (0.0, 127.0));
    let mut kept: Vec<Event> = ons[..128].iter().chain(&offs[..128]).copied().collect();
    kept.extend([events[260], events[261]]);
    assert_eq!(pass.events, kept);
    let mut flood: Vec<Event> = (0..128)
        .map(|n| event(n, NoteOn, 1 + n as u64, 64))
        .collect();
    flood.push(event(150, AllNotesOff, 0, 0));
    flood.extend((0..128).map(|n| event(200 + n, NoteOn, 1_000 + n as u64, 64)));
    assert_eq!(run(&flood, 400, (0.0, 127.0)).events, flood);
    let twice = [
        event(1, NoteOn, 4, 64),
        event(2, NoteOn, 4, 64),
        event(3, NoteOff, 4, 64),
        event(4, NoteOff, 4, 64),
    ];
    assert_eq!(run(&twice, 8, (0.0, 127.0)).events, twice[..3]);
}

#[test]
fn an_output_that_does_not_fit_is_counted_by_the_buffer() {
    let burst: Vec<Event> = (0..40).map(|n| event(5, Sustain, n, 0)).collect();
    let pass = run_with(fresh().as_mut(), &burst, 32, &|_| (0.0, 127.0), None, 16);
    assert_eq!((pass.events.len(), pass.dropped), (16, 24));
}

fn random_events(rng: &mut Rng, count: usize, frames: i64) -> Vec<Event> {
    let mut frame = 0;
    let mut live: Vec<u64> = Vec::new();
    let mut events = Vec::new();
    for serial in 0..count as u64 {
        frame = (frame + (rng.below(9) as i64)).min(frames - 1);
        let (note, key) = (rng.below(300) as u64, rng.below(128) as u8);
        let kind = match rng.below(10) {
            0..=3 => NoteOn,
            4..=6 => NoteOff,
            7 => Sustain,
            8 => [AllNotesOff, AllSoundOff, Trigger][rng.below(3)],
            _ => NoteOff,
        };
        let note = if kind == NoteOff && !live.is_empty() && serial % 2 == 0 {
            live[rng.below(live.len())]
        } else {
            note
        };
        if kind == NoteOn {
            live.push(note);
        }
        events.push(event(frame, kind, note, key));
    }
    events
}

#[test]
fn any_cutting_of_the_blocks_gives_the_same_events_as_a_naive_model() {
    let mut rng = Rng::new(0x6d36_6301);
    for round in 0..30 {
        let frames = 3_000;
        let events = random_events(&mut rng, 900, frames);
        let (low, high) = (rng.below(70) as i32, 50 + rng.below(78) as i32);
        let range = (low as f32, high as f32);
        let expected = naive(&events, low, high);
        let ranges = move |_: i64| range;
        let whole = run_with(fresh().as_mut(), &events, frames, &ranges, None, 4_096);
        assert_eq!(whole.events, expected, "round {round}");
        for seed in [1_u64, 2, 3, 0xDEAD_BEEF] {
            let cut = run_with(
                fresh().as_mut(),
                &events,
                frames,
                &ranges,
                Some(seed),
                4_096,
            );
            assert_eq!(cut.events, expected, "round {round} seed {seed}");
        }
    }
}

#[test]
fn the_range_is_rounded_to_whole_keys() {
    let keys: Vec<Event> = (59..=61_u8)
        .map(|key| event(i64::from(key), NoteOn, u64::from(key), key))
        .collect();
    let passed = |range| -> Vec<u8> {
        let pass = run(&keys, 64, range);
        pass.events.iter().map(|passed| passed.key).collect()
    };
    assert_eq!(passed((59.6, 60.4)), [60]);
    assert_eq!(passed((59.4, 60.6)), [59, 60, 61]);
}

#[test]
fn hostile_input_is_filtered_without_a_panic() {
    let hostile = [
        Event {
            frame: -5,
            kind: NoteOn,
            note: u64::MAX,
            key: 255,
            value: f32::NAN,
        },
        Event {
            frame: 3,
            kind: NoteOn,
            note: u64::MAX,
            key: 127,
            value: f32::INFINITY,
        },
        Event {
            frame: 3,
            kind: NoteOff,
            note: u64::MAX,
            key: 0,
            value: -1.0,
        },
        Event {
            frame: 4,
            kind: NoteOn,
            note: 0,
            key: 200,
            value: 0.0,
        },
    ];
    let pass = run(&hostile, 64, (0.0, 127.0));
    assert_eq!(pass.events, [hostile[1], hostile[2]]);
    let inside = vec![hostile[1], hostile[2]];
    for (range, kept) in [
        ((f32::NAN, f32::NAN), inside.clone()),
        ((-5.0, 1e9), inside),
        ((1e9, -1e9), Vec::new()),
        ((f32::INFINITY, 0.0), Vec::new()),
    ] {
        assert_eq!(run(&hostile, 64, range).events, kept, "{range:?}");
    }
    let mut rng = Rng::new(0x6d36_6302);
    let events = random_events(&mut rng, 20_000, 4_000);
    let swing = |period: i64| {
        (
            (period % 7) as f32 * 20.0,
            127.0 - (period % 5) as f32 * 20.0,
        )
    };
    let pass = run_with(fresh().as_mut(), &events, 4_000, &swing, Some(7), 64);
    assert!(pass.events.iter().all(|passed| events.contains(passed)));
    assert!(pass.dropped > 0);
}

#[test]
fn processing_allocates_nothing() {
    let mut rng = Rng::new(0x6d36_6303);
    let events = random_events(&mut rng, 600, 600);
    let slopes = [
        Slope {
            from: 10.0,
            to: 10.0,
        },
        Slope {
            from: 100.0,
            to: 100.0,
        },
    ];
    let frame = Frame {
        frames: 32,
        offset: 0,
        length: 32,
        tick: Some(Tick::free(32)),
        grid: 0,
    };
    let mut buffers = [EventBuf::new(1_024), EventBuf::new(1_024)];
    let mut module = fresh();
    let mut passed = 0;
    let used = common::heap_events(|| {
        for _ in 0..8 {
            step(module.as_mut(), &events, frame, &slopes, &mut buffers);
            passed += buffers[1].as_slice().len();
        }
    });
    assert_eq!(used, 0);
    assert!(passed > 0);
    assert!(common::heap_events(|| drop(std::hint::black_box(vec![0_u8; 16]))) > 0);
}

#[test]
fn reset_and_adopt_move_the_table_exactly() {
    let started = [event(1, NoteOn, 5, 64)];
    let ended = [event(1, NoteOff, 5, 64)];
    let ranges = |_: i64| (0.0, 127.0);
    let mut old = fresh();
    run_with(old.as_mut(), &started, 8, &ranges, None, 16);
    let mut adopted = fresh();
    assert!(adopted.adopt(old.as_mut()));
    assert_eq!(
        run_with(adopted.as_mut(), &ended, 8, &ranges, None, 16).events,
        ended
    );
    let mut cleared = fresh();
    run_with(cleared.as_mut(), &started, 8, &ranges, None, 16);
    cleared.reset();
    assert!(run_with(cleared.as_mut(), &ended, 8, &ranges, None, 16)
        .events
        .is_empty());
    let d = def("purloom.vca");
    let mut other = build(&d, 48_000, &defaults(&d));
    assert!(!fresh().adopt(other.as_mut()));
}

#[test]
fn the_description_is_the_contract_row_and_it_wires_to_the_note_module() {
    let stepped = Curve::Stepped { levels: 128 };
    expect_description(
        &def(KIND),
        KIND,
        Either,
        &[
            ("events", EventDomain, In, false),
            ("out", EventDomain, Out, false),
        ],
        &[
            ("low", 0.0, 127.0, 0.0, stepped),
            ("high", 0.0, 127.0, 127.0, stepped),
        ],
    );
    let wire = |from: (&str, &str), to: (&str, &str)| {
        check_wire_keys(
            &def(from.0).description,
            from.1,
            &def(to.0).description,
            to.1,
        )
    };
    assert_eq!(
        wire((KIND, "out"), ("purloom.note", "events")),
        Ok(Conversion::Direct)
    );
    assert!(wire(("purloom.osc", "out"), (KIND, "events")).is_err());
    for definition in def(KIND).description.params.definitions() {
        assert!(definition.is_live());
    }
}

#[test]
fn mpe_events_pass_only_for_held_notes() {
    use purloom_devices::EventKind::{PitchBend, Pressure, Timbre};
    let events = [
        event(1, PitchBend, 42, 60),
        event(2, NoteOn, 42, 60),
        event(3, PitchBend, 42, 60),
        event(4, Timbre, 42, 60),
        event(5, Pressure, 42, 60),
        event(6, Pressure, 99, 60),
        event(7, NoteOff, 42, 60),
        event(8, PitchBend, 42, 60),
    ];
    let pass = run(&events, 32, (48.0, 72.0));
    assert_eq!(
        pass.events,
        [events[1], events[2], events[3], events[4], events[6]]
    );
}
