use std::any::Any;

use crate::modulator::Tick;

pub const MAX_MODULE_PORTS: usize = 16;
const MAX_EVENT_CAPACITY: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    NoteOn,
    NoteOff,
    Sustain,
    AllNotesOff,
    AllSoundOff,
    Trigger,
    PitchBend,
    Timbre,
    Pressure,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub frame: i64,
    pub kind: EventKind,
    pub note: u64,
    pub key: u8,
    pub value: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slope {
    pub from: f32,
    pub to: f32,
}

#[derive(Debug)]
pub struct EventBuf {
    events: Vec<Event>,
    capacity: usize,
    dropped: u32,
}

impl Clone for EventBuf {
    fn clone(&self) -> Self {
        let mut clone = Self::new(self.capacity);
        clone.events.extend_from_slice(&self.events);
        clone.dropped = self.dropped;
        clone
    }
}

impl EventBuf {
    /// Capacity is limited to 65536 events; `push` never allocates after this.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.min(MAX_EVENT_CAPACITY);
        Self {
            events: Vec::with_capacity(capacity),
            capacity,
            dropped: 0,
        }
    }

    /// A full buffer drops the event and counts it in `dropped`.
    pub fn push(&mut self, e: Event) {
        if self.events.len() < self.capacity {
            self.events.push(e);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.dropped = 0;
    }

    pub fn as_slice(&self) -> &[Event] {
        &self.events
    }

    /// Events dropped by `push` since the last `clear`.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub frames: u32,
    pub offset: u32,
    pub length: u32,
    pub tick: Option<Tick>,
    pub grid: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct PortIn<'a> {
    pub audio: [&'a [f32]; 2],
    pub control: Slope,
    pub events: &'a [Event],
}

#[derive(Debug)]
pub struct PortOut<'a> {
    pub audio: [&'a mut [f32]; 2],
    pub control: f32,
    pub events: &'a mut EventBuf,
}

/// The only way a module touches buffers; `ins` and `outs` are indexed by the position in `ports`.
pub struct Io<'a> {
    frame: Frame,
    ins: &'a [PortIn<'a>],
    outs: &'a mut [PortOut<'a>],
    params: &'a [Slope],
    sidechain: Option<(&'a [f32], &'a [f32])>,
}

impl<'a> Io<'a> {
    /// Keeps the segment inside its period and at most `MAX_MODULE_PORTS` ports per direction.
    pub fn new(
        f: Frame,
        ins: &'a [PortIn<'a>],
        outs: &'a mut [PortOut<'a>],
        params: &'a [Slope],
    ) -> Io<'a> {
        let length = f.length.max(1);
        let offset = f.offset.min(length - 1);
        let frame = Frame {
            frames: f.frames.min(length - offset),
            offset,
            length,
            ..f
        };
        let out_count = outs.len().min(MAX_MODULE_PORTS);
        Io {
            frame,
            ins: &ins[..ins.len().min(MAX_MODULE_PORTS)],
            outs: &mut outs[..out_count],
            params,
            sidechain: None,
        }
    }

    pub fn with_sidechain(mut self, sidechain: Option<(&'a [f32], &'a [f32])>) -> Self {
        self.sidechain = sidechain;
        self
    }

    pub fn sidechain_in(&self) -> Option<(&'a [f32], &'a [f32])> {
        self.sidechain
    }

    pub fn frames(&self) -> usize {
        self.frame.frames as usize
    }

    pub fn tick(&self) -> Option<Tick> {
        self.frame.tick
    }

    pub fn grid(&self) -> i64 {
        self.frame.grid
    }

    /// A channel shorter than `frames()` reads as empty.
    pub fn audio_in(&self, port: usize, ch: usize) -> &'a [f32] {
        self.ins
            .get(port)
            .and_then(|port| port.audio.get(ch))
            .and_then(|samples| samples.get(..self.frames()))
            .unwrap_or(&[])
    }

    pub fn audio_out(&mut self, port: usize, ch: usize) -> &mut [f32] {
        let frames = self.frames();
        self.outs
            .get_mut(port)
            .and_then(|port| port.audio.get_mut(ch))
            .and_then(|samples| samples.get_mut(..frames))
            .unwrap_or(&mut [])
    }

    pub fn stereo_out(&mut self, port: usize) -> [&mut [f32]; 2] {
        let frames = self.frames();
        match self.outs.get_mut(port) {
            Some(port) => port
                .audio
                .each_mut()
                .map(|samples| samples.get_mut(..frames).unwrap_or_default()),
            None => [&mut [], &mut []],
        }
    }

    pub fn control_in(&self, port: usize) -> Slope {
        self.ins
            .get(port)
            .map(|port| port.control)
            .unwrap_or_default()
    }

    pub fn control_out(&mut self, port: usize, v: f32) {
        if let Some(port) = self.outs.get_mut(port) {
            port.control = v;
        }
    }

    /// The last `control_out` value.
    pub fn control_written(&self, port: usize) -> f32 {
        self.outs.get(port).map_or(0.0, |port| port.control)
    }

    pub fn events_in(&self, port: usize) -> &'a [Event] {
        self.ins.get(port).map(|port| port.events).unwrap_or(&[])
    }

    pub fn event_out(&mut self, port: usize, e: Event) {
        if let Some(port) = self.outs.get_mut(port) {
            port.events.push(e);
        }
    }

    pub fn param(&self, i: usize) -> Slope {
        self.params.get(i).copied().unwrap_or_default()
    }

    pub(crate) fn slopes(&self) -> &'a [Slope] {
        self.params
    }

    pub(crate) fn period_position(&self) -> (u32, u32) {
        (self.frame.offset, self.frame.length)
    }

    /// `from + (to - from) * (offset + i + 1) / length` in f64, with the fraction capped at 1.
    #[inline]
    pub fn ramp(&self, s: Slope, i: usize) -> f32 {
        self.frame.ramp(s, i)
    }

    pub(crate) fn segment(&self) -> Frame {
        self.frame
    }
}

impl Frame {
    #[inline]
    pub(crate) fn ramp(&self, s: Slope, i: usize) -> f32 {
        if s.from.to_bits() == s.to.to_bits() && (s.from.is_normal() || s.from.to_bits() == 0) {
            return s.from;
        }
        let length = u64::from(self.length);
        let step = u64::from(self.offset)
            .saturating_add(i as u64)
            .saturating_add(1)
            .min(length);
        let (from, to) = (f64::from(s.from), f64::from(s.to));
        (from + (to - from) * step as f64 / length as f64) as f32
    }
}

pub trait AsAnyMut {
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Any> AsAnyMut for T {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

pub trait ModuleRuntime: Send + AsAnyMut {
    fn process(&mut self, io: &mut Io<'_>);

    fn reset(&mut self);

    fn tail_frames(&self) -> u64 {
        0
    }

    /// Optional compile-time bound in native parameter units; defaults to the runtime estimate.
    fn tail_frames_with_controls(&self, _maximum: &dyn Fn(usize) -> Option<f32>) -> u64 {
        self.tail_frames()
    }

    fn latency_samples(&self) -> u32 {
        0
    }

    fn gain_reduction_db(&self) -> Option<f32> {
        None
    }

    fn active(&self) -> bool {
        false
    }

    /// Callers pass `&mut *boxed`: `as_any_mut` on the `Box` itself names the box and never downcasts.
    fn adopt(&mut self, _previous: &mut dyn ModuleRuntime) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_and_moving_ramps_follow_the_original_f64_segment_rule() {
        let tiny = f32::from_bits(1);
        let cases = [
            0.0,
            -0.0,
            tiny,
            -tiny,
            120.25,
            -0.7,
            f32::MAX,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        for (offset, length) in [(0, 0), (5, 32), (28, 64), (u32::MAX - 1, u32::MAX)] {
            let io = Io::new(
                Frame {
                    frames: 8,
                    offset,
                    length,
                    tick: None,
                    grid: 0,
                },
                &[],
                &mut [],
                &[],
            );
            for from in cases {
                for to in cases {
                    for i in [0usize, 1, 31, usize::MAX] {
                        let step = (u64::from(io.frame.offset)
                            .saturating_add(i as u64)
                            .saturating_add(1))
                        .min(u64::from(io.frame.length));
                        let expected = (f64::from(from)
                            + (f64::from(to) - f64::from(from)) * step as f64
                                / f64::from(io.frame.length))
                            as f32;
                        let actual = io.ramp(Slope { from, to }, i);
                        if expected.is_nan() {
                            assert!(actual.is_nan())
                        } else {
                            assert_eq!(actual.to_bits(), expected.to_bits())
                        }
                    }
                }
            }
        }
    }
}
