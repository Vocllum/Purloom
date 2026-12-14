use std::sync::atomic::Ordering;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::count_in::{CountIn, CountInSpec};
use crate::cue::MonitorBuffers;
use crate::launcher::LauncherAction;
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

#[derive(Clone, Copy)]
enum Request {
    Transport(Transport),
    StartLauncher { frame: i64, action: LauncherAction },
}

impl Request {
    fn seek_frame(self) -> Option<i64> {
        match self {
            Self::Transport(Transport::Seek(frame)) | Self::StartLauncher { frame, .. } => {
                Some(frame)
            }
            _ => None,
        }
    }

    fn apply(self, processor: &mut Processor) {
        match self {
            Self::Transport(request) => processor.apply_transport(request),
            Self::StartLauncher { frame, action } => processor.start_launcher(frame, action),
        }
    }
}

enum Queued {
    Ordinary(Request),
    CountIn { frame: i64, spec: CountInSpec },
}

pub struct TransportSender {
    queue: Producer<Queued>,
}

/// Audio-thread end of the transport queue; attach it with `Pump::with_transport`.
pub struct TransportReceiver {
    queue: Consumer<Queued>,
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
        self.push(Request::Transport(request))
    }

    pub(crate) fn launch_from(
        &mut self,
        frame: i64,
        action: LauncherAction,
    ) -> Result<(), EngineError> {
        self.push(Request::StartLauncher { frame, action })
    }

    pub(crate) fn count_in(&mut self, frame: i64, spec: CountInSpec) -> Result<(), EngineError> {
        if !(0..=MAX_PLAN_FRAMES).contains(&frame) {
            return Err(EngineError::Seek);
        }
        self.queue
            .push(Queued::CountIn { frame, spec })
            .map_err(|_| EngineError::QueueFull)
    }

    fn push(&mut self, request: Request) -> Result<(), EngineError> {
        if let Some(frame) = request.seek_frame() {
            if !(0..=MAX_PLAN_FRAMES).contains(&frame) {
                return Err(EngineError::Seek);
            }
        }
        self.queue
            .push(Queued::Ordinary(request))
            .map_err(|_| EngineError::QueueFull)
    }
}

#[derive(Default)]
struct Pending {
    seek: Option<(i64, Option<LauncherAction>)>,
    run: Option<bool>,
}

impl Pending {
    fn push(&mut self, request: Request) -> bool {
        match request {
            Request::Transport(Transport::Seek(frame)) => {
                self.seek.replace((frame, None)).is_some()
            }
            Request::Transport(Transport::Play) => self.run.replace(true).is_some(),
            Request::Transport(Transport::Stop) => self.run.replace(false).is_some(),
            Request::StartLauncher { frame, action } => {
                let seek = self.seek.replace((frame, Some(action)));
                let run = self.run.replace(true);
                seek.is_some() || run.is_some()
            }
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
        if let Some((frame, launcher)) = self.seek {
            if let Some(action) = launcher.filter(|_| self.run == Some(true)) {
                processor.start_launcher(frame, action);
                return;
            }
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
    rate: u32,
    pub(crate) count_in: Option<CountIn>,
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
            rate: sample_rate,
            count_in: None,
        }
    }

    pub(crate) fn attach(&mut self, queue: TransportReceiver) {
        self.queue = Some(queue);
    }

    pub(crate) fn abort_count_in(&mut self, processor: &mut Processor) {
        if let Some(count) = self.count_in.take().filter(|c| c.started) {
            processor.apply_transport(Transport::Stop);
            processor.apply_transport(Transport::Seek(count.marker));
            self.phase = Phase::Steady;
            self.level = self.ramp;
        }
    }

    pub(crate) fn seek_pending(&self) -> bool {
        self.pending.seek.is_some()
    }

    // Real-time: audio thread. Pops at most MAX_TRANSPORT_PER_CALLBACK requests; no allocation or locks.
    pub(crate) fn drain(&mut self, processor: &mut Processor, telemetry: &Telemetry) {
        let enabled = self.enabled;
        let mut batch = Pending::default();
        let mut taken = 0_u64;
        let mut merged = 0_u64;
        let mut seeks = false;
        while taken < MAX_TRANSPORT_PER_CALLBACK as u64 {
            let Some(queue) = self.queue.as_mut() else {
                return;
            };
            let Ok(request) = queue.queue.pop() else {
                break;
            };
            taken += 1;
            if let Some(active) = &self.count_in {
                telemetry.cancel_count_in(active.id());
                // Discard inaudible PDC history before applying the user's replacement command.
                self.abort_count_in(processor);
            }
            let request = match request {
                Queued::Ordinary(request) => request,
                Queued::CountIn { frame, spec } => {
                    seeks = true;
                    telemetry.count_in.begin(spec.id());
                    if taken != 1
                        || processor.is_playing()
                        || self.phase == Phase::Down
                        || telemetry.count_in.cancelled(spec.id())
                    {
                        telemetry.cancel_count_in(spec.id());
                    } else {
                        processor.apply_transport(Transport::Seek(frame));
                        self.count_in = Some(CountIn::new(
                            spec,
                            frame,
                            self.rate,
                            processor.monitor_latency_frames(),
                        ));
                    }
                    continue;
                }
            };
            seeks |= request.seek_frame().is_some();
            if enabled {
                merged += u64::from(batch.push(request));
            } else {
                request.apply(processor);
            }
        }
        if taken == 0 {
            return;
        }
        if seeks {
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
        self.process_with_cue(processor, block, None, events, telemetry);
    }

    pub(crate) fn process_with_cue(
        &mut self,
        processor: &mut Processor,
        block: &mut [f32],
        mut monitors: Option<MonitorBuffers<'_>>,
        events: &mut [(usize, LiveEvent)],
        telemetry: &Telemetry,
    ) {
        let frames = block.len() / 2;
        let mut done = 0;
        let mut taken = 0;
        if let Some(count) = self.count_in.as_mut().filter(|c| !c.started) {
            let prefix = count.prefix(frames);
            if prefix != 0 {
                let cue = monitors.as_mut().map(|m| m.slice(0..prefix));
                let batch = take_events(events, &mut taken, 0, prefix);
                processor.render_with_cue::<true>(&mut block[..prefix * 2], cue, batch);
                done = prefix;
            }
            if done < frames && !telemetry.count_in.cancelled(count.id()) {
                processor.apply_transport(Transport::Play);
                count.started = true;
                if self.enabled {
                    self.level = 0;
                    self.phase = Phase::Up;
                }
            }
        }
        while done < frames {
            match self.phase {
                Phase::Steady => {
                    let rest = take_events(events, &mut taken, done, frames - done);
                    let cue_piece = monitors.as_mut().map(|m| m.slice(done..frames));
                    processor.render_with_cue::<true>(
                        &mut block[done * 2..frames * 2],
                        cue_piece,
                        rest,
                    );
                    break;
                }
                Phase::Down => {
                    let span = (frames - done).min(self.level as usize);
                    let piece = &mut block[done * 2..(done + span) * 2];
                    let cue_piece = monitors.as_mut().map(|m| m.slice(done..done + span));
                    let batch = take_events(events, &mut taken, done, span);
                    processor.render_with_cue::<true>(piece, cue_piece, batch);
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
                    let cue_piece = monitors.as_mut().map(|m| m.slice(done..done + span));
                    let batch = take_events(events, &mut taken, done, span);
                    processor.render_with_cue::<true>(piece, cue_piece, batch);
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
        if let (Some(count), Some(monitor)) = (&mut self.count_in, monitors) {
            count.mix(monitor.click);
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
