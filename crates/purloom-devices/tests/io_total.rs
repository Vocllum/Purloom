mod common;

use common::heap_events;
use purloom_devices::modulator::Tick;
use purloom_devices::{
    Event, EventBuf, EventKind, Frame, Io, PortIn, PortOut, Slope, MAX_MODULE_PORTS,
};

const SLOPES: [f32; 6] = [-100.0, -3.3, 0.0, 0.1, 7.7, 99.9];

fn pairs(values: &[f32]) -> Vec<(f32, f32)> {
    let paired = values
        .iter()
        .flat_map(|&a| values.iter().map(move |&b| (a, b)));
    paired.collect()
}

fn slope(from: f32, to: f32) -> Slope {
    Slope { from, to }
}

fn frame(frames: u32, offset: u32, length: u32) -> Frame {
    let (tick, grid) = (None, 0);
    Frame {
        frames,
        offset,
        length,
        tick,
        grid,
    }
}

fn event(frame: i64, key: u8) -> Event {
    Event {
        frame,
        kind: EventKind::NoteOn,
        note: 1,
        key,
        value: 0.5,
    }
}

fn empty(frames: u32, offset: u32, length: u32) -> Io<'static> {
    Io::new(frame(frames, offset, length), &[], &mut [], &[])
}

struct Bufs {
    audio_in: Vec<[Vec<f32>; 2]>,
    audio_out: Vec<[Vec<f32>; 2]>,
    events_out: Vec<EventBuf>,
    controls: Vec<f32>,
}

impl Bufs {
    fn new(ports: usize, len: usize) -> Self {
        let channel = |p: usize, c: usize| vec![(p * 10 + c + 1) as f32; len];
        Self {
            audio_in: (0..ports).map(|p| [channel(p, 0), channel(p, 1)]).collect(),
            audio_out: vec![[vec![0.0; len], vec![0.0; len]]; ports],
            events_out: (0..ports).map(|_| EventBuf::new(4)).collect(),
            controls: Vec::new(),
        }
    }

    fn with_io<R>(&mut self, f: Frame, params: &[Slope], body: impl FnOnce(&mut Io) -> R) -> R {
        let ports = self.audio_out.len();
        let events: Vec<[Event; 1]> = (0..ports).map(|p| [event(p as i64, p as u8)]).collect();
        let ins: Vec<PortIn> = (0..ports)
            .map(|p| PortIn {
                audio: [&self.audio_in[p][0], &self.audio_in[p][1]],
                control: slope(p as f32, p as f32 + 0.5),
                events: &events[p],
            })
            .collect();
        let mut outs: Vec<PortOut> = (self.audio_out.iter_mut().zip(&mut self.events_out))
            .map(|([left, right], events)| PortOut {
                audio: [left, right],
                control: -1.0,
                events,
            })
            .collect();
        let mut io = Io::new(f, &ins, &mut outs, params);
        let result = body(&mut io);
        self.controls = (0..ports).map(|p| io.control_written(p)).collect();
        result
    }
}

#[test]
fn every_accessor_is_total_on_an_io_without_ports() {
    let mut io = empty(32, 0, 32);
    for port in [0, 1, MAX_MODULE_PORTS - 1, MAX_MODULE_PORTS, usize::MAX] {
        for ch in [0, 1, 2, usize::MAX] {
            assert!(io.audio_in(port, ch).is_empty() && io.audio_out(port, ch).is_empty());
        }
        assert!(io.control_in(port) == Slope::default() && io.param(port) == Slope::default());
        assert!(io.events_in(port).is_empty() && io.control_written(port) == 0.0);
        io.control_out(port, 1.0);
        io.event_out(port, event(0, 0));
    }
    assert_eq!(io.ramp(slope(1.0, 2.0), usize::MAX), 2.0);
}

#[test]
fn ports_are_addressed_by_position_and_those_past_the_maximum_do_not_exist() {
    let last = MAX_MODULE_PORTS - 1;
    let shown = [0, 1, 2, last];
    let mut bufs = Bufs::new(MAX_MODULE_PORTS + 2, 8);
    let params = [slope(1.0, 2.0), slope(3.0, 4.0)];
    bufs.with_io(frame(8, 0, 32), &params, |io| {
        for p in shown {
            for c in 0..2 {
                assert_eq!(io.audio_in(p, c), vec![(p * 10 + c + 1) as f32; 8]);
                io.audio_out(p, c).fill((p * 100 + c) as f32);
            }
            assert!(io.audio_in(p, 2).is_empty() && io.audio_out(p, 2).is_empty());
            assert_eq!(io.control_in(p), slope(p as f32, p as f32 + 0.5));
            assert_eq!(io.events_in(p), [event(p as i64, p as u8)]);
            io.control_out(p, p as f32);
        }
        for p in [1, last, MAX_MODULE_PORTS, MAX_MODULE_PORTS + 1] {
            io.event_out(p, event(9, p as u8));
        }
        let missing = MAX_MODULE_PORTS;
        assert!(io.audio_in(missing, 0).is_empty() && io.audio_out(missing, 0).is_empty());
        assert!(io.events_in(missing).is_empty() && io.control_in(missing) == Slope::default());
        assert_eq!([io.param(0), io.param(1)], params);
        assert_eq!(io.param(2), Slope::default());
    });
    for p in shown {
        assert_eq!(bufs.audio_out[p][0], vec![(p * 100) as f32; 8]);
        assert_eq!(bufs.audio_out[p][1], vec![(p * 100 + 1) as f32; 8]);
    }
    assert_eq!(bufs.events_out[1].as_slice(), [event(9, 1)]);
    assert_eq!(bufs.events_out[last].as_slice(), [event(9, last as u8)]);
    assert!(bufs.events_out[2].as_slice().is_empty());
    assert!(bufs.events_out[MAX_MODULE_PORTS..]
        .iter()
        .all(|b| b.as_slice().is_empty()));
    assert_eq!(bufs.controls[..3], [0.0, 1.0, 2.0]);
    assert_eq!(bufs.controls[last], last as f32);
}

#[test]
fn audio_is_cut_to_the_segment_or_reads_as_empty_at_every_length_and_offset() {
    let mut bufs = Bufs::new(1, 32);
    for offset in 0..32 {
        for frames in 0..=32 - offset {
            bufs.with_io(frame(frames, offset, 32), &[], |io| {
                let lengths = (io.audio_in(0, 0).len(), io.audio_out(0, 1).len());
                assert_eq!(lengths, (frames as usize, frames as usize));
            });
        }
    }
    bufs.with_io(frame(40, 0, 64), &[], |io| {
        assert!(io.audio_in(0, 0).is_empty() && io.audio_out(0, 0).is_empty());
    });
}

#[test]
fn the_segment_stays_inside_its_period() {
    let max = u32::MAX;
    let rows = [
        ((32, 0, 32), 32),
        ((40, 0, 32), 32),
        ((10, 30, 32), 2),
        ((5, 40, 32), 1),
        ((5, 0, 0), 1),
        ((0, 0, 0), 0),
        ((max, 0, max), max),
        ((max, max, max), 1),
        ((7, 5, 8), 3),
    ];
    for ((frames, offset, length), expected) in rows {
        let io = empty(frames, offset, length);
        assert_eq!(io.frames(), expected as usize, "{frames} {offset} {length}");
    }
    let tick = Some(Tick::new(32, 1.5));
    for grid in [i64::MIN, -1, 0, i64::MAX] {
        let io = Io::new(
            Frame {
                tick,
                grid,
                ..frame(1, 0, 32)
            },
            &[],
            &mut [],
            &[],
        );
        assert_eq!((io.tick(), io.grid()), (tick, grid));
    }
    assert_eq!(empty(1, 0, 32).tick(), None);
}

#[test]
fn ramp_follows_the_formula_at_every_length_offset_and_index() {
    let shapes = [9u32, 32, 33].into_iter().flat_map(|length| {
        (0..length).flat_map(move |offset| (1..=length - offset).map(move |n| (length, offset, n)))
    });
    for (length, offset, frames) in shapes {
        let io = empty(frames, offset, length);
        let down = slope(3.0, 3.0 - length as f32);
        for i in 0..frames as usize {
            let step = (offset as usize + i + 1) as f32;
            assert_eq!(io.ramp(down, i), 3.0 - step);
            assert_eq!(io.ramp(slope(0.0, length as f32), i), step);
            for (from, to) in pairs(&SLOPES) {
                let (a, b) = (f64::from(from), f64::from(to));
                let want = a + (b - a) * f64::from(step) / f64::from(length);
                let got = f64::from(io.ramp(slope(from, to), i));
                assert!(
                    (got - want).abs() <= want.abs().max(1.0) * 1e-6,
                    "{from} {to}"
                );
            }
        }
        assert_eq!(io.ramp(down, usize::MAX), down.to);
    }
}

#[test]
fn ramp_gives_the_same_bits_for_every_partition_of_a_period() {
    let mut partitions: Vec<Vec<usize>> = (1..=32)
        .map(|k| (0..32).step_by(k).map(|start| k.min(32 - start)).collect())
        .collect();
    partitions.extend([
        vec![1, 31],
        vec![5, 9, 18],
        vec![13, 19],
        vec![2, 3, 5, 7, 15],
    ]);
    let whole = empty(32, 0, 32);
    for (from, to) in pairs(&SLOPES) {
        let s = slope(from, to);
        let expected: Vec<u32> = (0..32).map(|i| whole.ramp(s, i).to_bits()).collect();
        for pieces in &partitions {
            let mut got = Vec::new();
            for &frames in pieces {
                let io = empty(frames as u32, got.len() as u32, 32);
                got.extend((0..frames).map(|i| io.ramp(s, i).to_bits()));
            }
            assert_eq!(got, expected, "{pieces:?}");
        }
    }
}

#[test]
fn ramp_never_panics_and_stays_between_finite_endpoints() {
    type F = f32;
    let values = [
        0.0,
        -0.0,
        1.0,
        F::MAX,
        F::MIN,
        1e-40,
        F::NAN,
        F::INFINITY,
        F::NEG_INFINITY,
    ];
    let shapes = [(32, 0, 32), (1, 0, 0), (3, 7, 9), (5, 0, u32::MAX)];
    for (frames, offset, length) in shapes {
        let io = empty(frames, offset, length);
        for (from, to) in pairs(&values) {
            for i in [0, 1, 31, 32, usize::MAX] {
                let got = f64::from(io.ramp(slope(from, to), i));
                if from.is_finite() && to.is_finite() {
                    let slack = f64::from(from.abs().max(to.abs())) * 1e-6;
                    let (low, high) = (f64::from(from.min(to)), f64::from(from.max(to)));
                    assert!(got >= low - slack && got <= high + slack, "{from} {to} {i}");
                }
                assert!(
                    !(from.is_nan() || to.is_nan()) || got.is_nan(),
                    "{from} {to}"
                );
            }
        }
    }
}

#[test]
fn event_buffers_are_bounded_and_count_what_they_drop() {
    let mut buf = EventBuf::new(2);
    (0..5).for_each(|key| buf.push(event(i64::from(key), key)));
    assert_eq!(buf.as_slice(), [event(0, 0), event(1, 1)]);
    assert_eq!(buf.dropped(), 3);
    buf.clear();
    buf.push(event(7, 7));
    assert_eq!((buf.as_slice(), buf.dropped()), (&[event(7, 7)][..], 0));
    let mut none = EventBuf::new(0);
    none.push(event(0, 0));
    assert_eq!((none.as_slice().len(), none.dropped()), (0, 1));
    let mut huge = EventBuf::new(usize::MAX);
    (0..70_000).for_each(|n| huge.push(event(n, 0)));
    assert_eq!((huge.as_slice().len(), huge.dropped()), (65_536, 4_464));
    let mut bufs = Bufs::new(1, 4);
    bufs.with_io(frame(4, 0, 32), &[], |io| {
        (0..6).for_each(|key| io.event_out(0, event(0, key)))
    });
    let kept = &bufs.events_out[0];
    assert_eq!((kept.as_slice().len(), kept.dropped()), (4, 2));
}

#[test]
fn a_clone_keeps_capacity_events_and_drop_count_and_never_allocates_on_push() {
    let mut used = EventBuf::new(8);
    used.push(event(0, 0));
    for mut clone in [used.clone(), EventBuf::new(8).clone()] {
        let before = clone.as_slice().len();
        let allocations = heap_events(|| (0..8).for_each(|n| clone.push(event(n, 1))));
        assert_eq!(allocations, 0);
        assert_eq!(clone.as_slice().len(), 8);
        assert_eq!(clone.dropped() as usize, before);
    }
    let mut full = EventBuf::new(2);
    (0..5).for_each(|key| full.push(event(i64::from(key), key)));
    let clone = full.clone();
    assert_eq!((clone.as_slice(), clone.dropped()), (full.as_slice(), 3));
    assert_eq!(clone.as_slice(), [event(0, 0), event(1, 1)]);
}

#[test]
fn accessors_events_and_ramps_do_not_allocate() {
    assert!(heap_events(|| drop(std::hint::black_box(vec![1u8; 64]))) > 0);
    let mut bufs = Bufs::new(2, 32);
    let events = bufs.with_io(frame(32, 0, 32), &[slope(0.0, 1.0)], |io| {
        heap_events(|| {
            for i in 0..32 {
                let sample = io.audio_in(1, 0)[i] + io.control_in(0).to;
                io.audio_out(1, 1)[i] = io.ramp(io.param(0), i) + sample;
                io.event_out(0, event(i as i64, 1));
                std::hint::black_box((io.events_in(0), io.frames(), io.tick(), io.grid()));
            }
            io.control_out(1, 2.0);
        })
    });
    assert_eq!(events, 0);
}
