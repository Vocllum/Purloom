use crate::modulator::{Tick, CONTROL_FRAMES};
use crate::{
    Build, Dir, Domain, Event, EventBuf, Frame, Io, ModuleDescription, ModuleRuntime, PortDesc,
    PortIn, PortOut, Slope,
};

const PERIOD: usize = CONTROL_FRAMES as usize;
const EVENT_CAPACITY: usize = 256;
const MAX_RUN_FRAMES: usize = 1 << 20;

/// Drives one module the way the executor will: periods of 32 frames, segments split at event frames.
pub struct Rig {
    rate: u32,
    ports: Box<[PortDesc]>,
    audio_in: Vec<[Vec<f32>; 2]>,
    audio_out: Vec<[Vec<f32>; 2]>,
    events_in: Vec<Vec<Event>>,
    events_out: Vec<EventBuf>,
    params: Vec<Vec<f32>>,
    cuts: Option<u64>,
    position: usize,
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn scheduled(schedule: &[f32], period: usize) -> f32 {
    schedule
        .get(period)
        .or(schedule.last())
        .copied()
        .unwrap_or(0.0)
}

impl Rig {
    pub fn new(description: &ModuleDescription, rate: u32) -> Self {
        let ports = description.ports.len();
        let capacity = |port: &PortDesc| match (port.dir, port.domain) {
            (Dir::Out, Domain::Event) => EVENT_CAPACITY,
            _ => 0,
        };
        Self {
            rate,
            ports: description.ports.clone(),
            audio_in: vec![[Vec::new(), Vec::new()]; ports],
            audio_out: vec![[Vec::new(), Vec::new()]; ports],
            events_in: vec![Vec::new(); ports],
            events_out: (description.ports.iter())
                .map(|port| EventBuf::new(capacity(port)))
                .collect(),
            params: description
                .params
                .definitions()
                .iter()
                .map(|definition| vec![definition.spec().default_value()])
                .collect(),
            cuts: None,
            position: 0,
        }
    }

    /// Also cuts every period into pieces of 1 to 32 frames drawn from this seed.
    pub fn cuts(mut self, seed: u64) -> Self {
        self.cuts = Some(seed);
        self
    }

    /// Builds the module at the rig's rate with the first value of every parameter schedule.
    pub fn build(&self, build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>) -> Box<dyn ModuleRuntime> {
        let values: Vec<f32> = self
            .params
            .iter()
            .map(|schedule| schedule.first().copied().unwrap_or(0.0))
            .collect();
        build(&Build {
            rate: self.rate,
            values: &values,
            instance: 0,
            voice: 0,
            assets: &[],
        })
    }

    fn width(&self, port: usize, dir: Dir, domain: Domain) -> usize {
        let live = |desc: &&PortDesc| desc.dir == dir && desc.domain == domain;
        self.ports
            .get(port)
            .filter(live)
            .map_or(0, |desc| usize::from(desc.channels).min(2))
    }

    /// Appends samples to an input channel that exists; frames past the fed samples read as silence.
    pub fn feed_audio(&mut self, port: usize, ch: usize, samples: &[f32]) {
        if ch < self.width(port, Dir::In, Domain::Audio) {
            self.audio_in[port][ch].extend_from_slice(samples);
        }
    }

    /// An event reaches the segment that starts at its frame; earlier frames are never delivered.
    pub fn push_event(&mut self, port: usize, e: Event) {
        if self.width(port, Dir::In, Domain::Event) > 0 {
            let events = &mut self.events_in[port];
            let at = events.partition_point(|queued| queued.frame <= e.frame);
            events.insert(at, e);
        }
    }

    /// The value a parameter reaches at the end of each period; the last one repeats.
    pub fn set_param(&mut self, index: usize, per_period: &[f32]) {
        if let Some(schedule) = self.params.get_mut(index) {
            *schedule = per_period.to_vec();
        }
    }

    pub fn audio_out(&self, port: usize, ch: usize) -> &[f32] {
        self.audio_out
            .get(port)
            .and_then(|channels| channels.get(ch))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The events a module wrote to an Out Event port in the last segment of a run.
    pub fn events_out(&self, port: usize) -> &[Event] {
        self.events_out.get(port).map_or(&[], EventBuf::as_slice)
    }

    pub fn run(&mut self, module: &mut dyn ModuleRuntime, frames: usize) {
        let end = self.position.saturating_add(frames.min(MAX_RUN_FRAMES));
        for port in 0..self.ports.len() {
            let ins = self.width(port, Dir::In, Domain::Audio);
            let outs = self.width(port, Dir::Out, Domain::Audio);
            let live = [
                (&mut self.audio_in[port], ins),
                (&mut self.audio_out[port], outs),
            ];
            for (buffers, channels) in live {
                for buffer in buffers.iter_mut().take(channels) {
                    buffer.resize(buffer.len().max(end), 0.0);
                }
            }
        }
        while self.position < end {
            let count = self.segment_frames(end);
            self.segment(module, count);
            self.position += count;
        }
    }

    fn segment_frames(&mut self, end: usize) -> usize {
        let position = self.position as i64;
        let mut count = (PERIOD - self.position % PERIOD).min(end - self.position);
        for events in &self.events_in {
            let next = events.partition_point(|queued| queued.frame <= position);
            if let Some(queued) = events.get(next) {
                count = count.min((queued.frame - position) as usize);
            }
        }
        if let Some(state) = &mut self.cuts {
            count = count.min(1 + (splitmix64(state) % PERIOD as u64) as usize);
        }
        count
    }

    fn segment(&mut self, module: &mut dyn ModuleRuntime, count: usize) {
        let position = self.position;
        let range = position..position + count;
        let period = position / PERIOD;
        let slopes: Vec<Slope> = self
            .params
            .iter()
            .map(|schedule| Slope {
                from: scheduled(schedule, period.saturating_sub(1)),
                to: scheduled(schedule, period),
            })
            .collect();
        let ins: Vec<PortIn<'_>> = self
            .audio_in
            .iter()
            .zip(&self.events_in)
            .map(|(audio, events)| {
                let first = events.partition_point(|queued| queued.frame < position as i64);
                let last = events.partition_point(|queued| queued.frame <= position as i64);
                let cut = |ch: usize| audio[ch].get(range.clone()).unwrap_or(&[]);
                PortIn {
                    audio: [cut(0), cut(1)],
                    control: Slope::default(),
                    events: &events[first..last],
                }
            })
            .collect();
        let mut outs: Vec<PortOut<'_>> = self
            .audio_out
            .iter_mut()
            .zip(&mut self.events_out)
            .map(|(audio, events)| {
                events.clear();
                let [left, right] = audio;
                PortOut {
                    audio: [
                        left.get_mut(range.clone()).unwrap_or(&mut []),
                        right.get_mut(range.clone()).unwrap_or(&mut []),
                    ],
                    control: 0.0,
                    events,
                }
            })
            .collect();
        let frame = Frame {
            frames: count as u32,
            offset: (position % PERIOD) as u32,
            length: CONTROL_FRAMES,
            tick: (position % PERIOD == 0).then(|| Tick::free(CONTROL_FRAMES)),
            grid: position as i64,
        };
        module.process(&mut Io::new(frame, &ins, &mut outs, &slopes));
    }
}

/// The first difference between one pass and every seeded cutting of it, over the Audio outputs.
pub fn partition_mismatch(
    description: &ModuleDescription,
    rate: u32,
    build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
    setup: &dyn Fn(&mut Rig),
    frames: usize,
    seeds: &[u64],
) -> Option<String> {
    let render = |seed: Option<u64>| {
        let mut rig = Rig::new(description, rate);
        rig.cuts = seed;
        setup(&mut rig);
        let mut module = rig.build(build);
        rig.run(module.as_mut(), frames);
        rig
    };
    let single = render(None);
    for &seed in seeds {
        let cut = render(Some(seed));
        for (port, desc) in description.ports.iter().enumerate() {
            if desc.dir != Dir::Out || desc.domain != Domain::Audio {
                continue;
            }
            for ch in 0..usize::from(desc.channels) {
                let (one, many) = (single.audio_out(port, ch), cut.audio_out(port, ch));
                if let Some(frame) = one
                    .iter()
                    .zip(many)
                    .position(|(a, b)| a.to_bits() != b.to_bits())
                {
                    return Some(format!(
                        "seed {seed}: port {port} channel {ch} frame {frame}: {:#x} against {:#x}",
                        one[frame].to_bits(),
                        many[frame].to_bits()
                    ));
                }
            }
        }
    }
    None
}
