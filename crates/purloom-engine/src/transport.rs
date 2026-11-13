use std::sync::atomic::Ordering;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::live::LiveEvent;
use crate::midi::take_events;
use crate::plan::MAX_PLAN_FRAMES;
use crate::{EngineError, Processor, Telemetry};

pub const TRANSPORT_QUEUE_CAPACITY: usize = 16;
pub const MAX_TRANSPORT_PER_CALLBACK: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Play,
    Stop,
    Seek(i64),
}

/// Control-thread end of the transport queue.
pub struct TransportSender {
    queue: Producer<Transport>,
}

/// Audio-thread end of the transport queue; attach it with `Pump::with_transport`.
pub struct TransportReceiver {
    queue: Consumer<Transport>,
}

/// A queue holding `capacity` requests (at least one).
pub fn transport_queue(capacity: usize) -> (TransportSender, TransportReceiver) {
    let (producer, consumer) = RingBuffer::new(capacity.max(1));
    (
        TransportSender { queue: producer },
        TransportReceiver { queue: consumer },
    )
}

impl TransportSender {
    /// Rejects a seek outside the plan range with `Seek` and a full queue with `QueueFull`; never blocks.
    pub fn send(&mut self, request: Transport) -> Result<(), EngineError> {
        if let Transport::Seek(frame) = request {
            if !(0..=MAX_PLAN_FRAMES).contains(&frame) {
                return Err(EngineError::Seek);
            }
        }
        self.queue.push(request).map_err(|_| EngineError::QueueFull)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pending {
    seek: Option<i64>,
    run: Option<bool>,
}

impl Pending {
    fn push(&mut self, request: Transport) -> bool {
        match request {
            Transport::Seek(frame) => self.seek.replace(frame).is_some(),
            Transport::Play => self.run.replace(true).is_some(),
            Transport::Stop => self.run.replace(false).is_some(),
        }
    }

    fn absorb(&mut self, later: Pending) -> u64 {
        let mut merged = 0;
        if let Some(frame) = later.seek {
            merged += u64::from(self.seek.replace(frame).is_some());
        }
        if let Some(run) = later.run {
            merged += u64::from(self.run.replace(run).is_some());
        }
        merged
    }

    fn disturbs(&self) -> bool {
        self.seek.is_some() || self.run == Some(false)
    }

    fn apply(self, processor: &mut Processor) {
        if let Some(frame) = self.seek {
            processor.apply_transport(Transport::Seek(frame));
        }
        match self.run {
            Some(true) => processor.apply_transport(Transport::Play),
            Some(false) => processor.apply_transport(Transport::Stop),
            None => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Steady,
    Down,
    Up,
}

pub(crate) struct Declick {
    queue: Option<TransportReceiver>,
    enabled: bool,
    ramp: u32,
    level: u32,
    phase: Phase,
    pending: Pending,
}

impl Declick {
    pub(crate) fn new(sample_rate: u32, enabled: bool) -> Self {
        let ramp = sample_rate.saturating_add(50) / 100;
        Self {
            queue: None,
            enabled,
            ramp,
            level: ramp,
            phase: Phase::Steady,
            pending: Pending::default(),
        }
    }

    pub(crate) fn attach(&mut self, queue: TransportReceiver) {
        self.queue = Some(queue);
    }

    // Real-time: audio thread. Pops at most MAX_TRANSPORT_PER_CALLBACK requests; no allocation or locks.
    pub(crate) fn drain(&mut self, processor: &mut Processor, telemetry: &Telemetry) {
        let enabled = self.enabled;
        let Some(queue) = self.queue.as_mut() else {
            return;
        };
        let mut batch = Pending::default();
        let mut taken = 0_u64;
        let mut merged = 0_u64;
        while taken < MAX_TRANSPORT_PER_CALLBACK as u64 {
            let Ok(request) = queue.queue.pop() else {
                break;
            };
            taken += 1;
            if enabled {
                merged += u64::from(batch.push(request));
            } else {
                processor.apply_transport(request);
            }
        }
        if taken == 0 {
            return;
        }
        if enabled && batch.seek.is_some() {
            telemetry.seek_pending.store(true, Ordering::Release);
        }
        telemetry
            .transport_requests
            .fetch_add(taken, Ordering::Release);
        if !enabled {
            telemetry
                .transport_executed
                .fetch_add(taken, Ordering::Relaxed);
            return;
        }
        telemetry
            .transport_merged
            .fetch_add(merged, Ordering::Relaxed);
        self.admit(batch, processor, telemetry);
        telemetry
            .seek_pending
            .store(self.pending.seek.is_some(), Ordering::Release);
    }

    fn admit(&mut self, batch: Pending, processor: &mut Processor, telemetry: &Telemetry) {
        if self.phase == Phase::Down {
            let merged = self.pending.absorb(batch);
            telemetry
                .transport_merged
                .fetch_add(merged, Ordering::Relaxed);
            return;
        }
        let was_playing = processor.is_playing();
        if was_playing && batch.disturbs() {
            self.pending = batch;
            self.phase = Phase::Down;
            if self.level == 0 {
                self.execute(processor, telemetry);
            }
            return;
        }
        batch.apply(processor);
        telemetry.transport_executed.fetch_add(1, Ordering::Relaxed);
        if !was_playing && processor.is_playing() && self.phase == Phase::Steady {
            self.level = 0;
            self.phase = Phase::Up;
        }
    }

    fn execute(&mut self, processor: &mut Processor, telemetry: &Telemetry) {
        std::mem::take(&mut self.pending).apply(processor);
        telemetry.transport_executed.fetch_add(1, Ordering::Relaxed);
        telemetry.seek_pending.store(false, Ordering::Release);
        self.phase = Phase::Up;
    }

    // Real-time: audio thread. Cuts `block` where a ramp ends and hands each piece its share of `events`;
    // no allocation, bounded by the block length.
    pub(crate) fn process(
        &mut self,
        processor: &mut Processor,
        block: &mut [f32],
        events: &mut [(usize, LiveEvent)],
        telemetry: &Telemetry,
    ) {
        let frames = block.len() / 2;
        let mut done = 0;
        let mut taken = 0;
        while done < frames {
            match self.phase {
                Phase::Steady => {
                    let rest = take_events(events, &mut taken, done, frames - done);
                    processor.process_with(&mut block[done * 2..frames * 2], rest);
                    return;
                }
                Phase::Down => {
                    let span = (frames - done).min(self.level as usize);
                    let piece = &mut block[done * 2..(done + span) * 2];
                    let batch = take_events(events, &mut taken, done, span);
                    processor.process_with(piece, batch);
                    self.fade_down(piece);
                    telemetry
                        .ramped_frames
                        .fetch_add(span as u64, Ordering::Relaxed);
                    done += span;
                    if self.level == 0 {
                        self.execute(processor, telemetry);
                    }
                }
                Phase::Up => {
                    let span = (frames - done).min((self.ramp - self.level) as usize);
                    let piece = &mut block[done * 2..(done + span) * 2];
                    let batch = take_events(events, &mut taken, done, span);
                    processor.process_with(piece, batch);
                    self.fade_up(piece);
                    telemetry
                        .ramped_frames
                        .fetch_add(span as u64, Ordering::Relaxed);
                    done += span;
                    if self.level == self.ramp {
                        self.phase = Phase::Steady;
                    }
                }
            }
        }
    }

    fn fade_down(&mut self, piece: &mut [f32]) {
        let ramp = self.ramp as f32;
        for frame in piece.chunks_exact_mut(2) {
            self.level -= 1;
            let gain = self.level as f32 / ramp;
            frame[0] = frame[0] * gain + 0.0;
            frame[1] = frame[1] * gain + 0.0;
        }
    }

    fn fade_up(&mut self, piece: &mut [f32]) {
        let ramp = self.ramp as f32;
        for frame in piece.chunks_exact_mut(2) {
            self.level += 1;
            let gain = self.level as f32 / ramp;
            frame[0] = frame[0] * gain + 0.0;
            frame[1] = frame[1] * gain + 0.0;
        }
    }
}
