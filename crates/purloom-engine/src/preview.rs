use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use purloom_audio_io::Pcm;
use rtrb::{Consumer, Producer, RingBuffer};

/// Starts the control side holds until the audio thread hands them back; also the capacity of both queues.
pub const PREVIEW_IN_FLIGHT: usize = 4;
const START_THRESHOLD: f32 = 1.0 / 4_096.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewError {
    Busy,
    Request,
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "the audio output has not handed back earlier previews yet",
            Self::Request => "a preview request must be newer than every earlier start and not older than the last stop",
        })
    }
}

impl std::error::Error for PreviewError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewPhase {
    Queued,
    Playing,
    Ended,
    Gone,
}

struct Shared {
    wanted: AtomicU64,
    started: AtomicU64,
    ended: AtomicU64,
    ran_dry: AtomicU64,
    gain_target: AtomicU32,
    played_frames: AtomicU64,
}

struct Order {
    request: u64,
    source: Source,
    fade_in: bool,
}

enum Source {
    Whole(Arc<Pcm>),
    Stream(PreviewStream),
}

enum Held {
    Whole { _pcm: Arc<Pcm> },
    Stream { _queue: Arc<StreamQueue> },
}

struct StreamQueue {
    producer: Mutex<Producer<[f32; 2]>>,
    underrun_frames: AtomicU64,
}

pub struct PreviewStreamWriter {
    queue: Arc<StreamQueue>,
}

pub struct PreviewStream {
    frames: Consumer<[f32; 2]>,
    queue: Arc<StreamQueue>,
    total_frames: u64,
    fade_in: bool,
}

pub fn preview_stream(
    capacity: usize,
    total_frames: u64,
    first_frame: [f32; 2],
) -> (PreviewStreamWriter, PreviewStream) {
    let (producer, frames) = RingBuffer::new(capacity);
    let queue = Arc::new(StreamQueue {
        producer: Mutex::new(producer),
        underrun_frames: AtomicU64::new(0),
    });
    (
        PreviewStreamWriter {
            queue: Arc::clone(&queue),
        },
        PreviewStream {
            frames,
            queue,
            total_frames,
            fade_in: needs_fade(&first_frame),
        },
    )
}

impl PreviewStreamWriter {
    pub fn write(&mut self, frames: impl IntoIterator<Item = [f32; 2]>) -> usize {
        let mut producer = self.queue.producer.lock().unwrap();
        let slots = producer.slots();
        let mut written = 0;
        for frame in frames.into_iter().take(slots) {
            if producer.push(frame).is_err() {
                break;
            }
            written += 1;
        }
        written
    }

    pub fn buffered_frames(&self) -> usize {
        let producer = self.queue.producer.lock().unwrap();
        producer.buffer().capacity() - producer.slots()
    }

    pub fn underrun_frames(&self) -> u64 {
        self.queue.underrun_frames.load(Ordering::Acquire)
    }
}

impl PreviewStream {
    pub fn total_frames(&self) -> u64 {
        self.total_frames
    }
}

/// Control-thread end of one preview voice; requests carry increasing ids and only the newest id stays valid.
pub struct PreviewSender {
    orders: Producer<Order>,
    retired: Consumer<Order>,
    shared: Arc<Shared>,
    kept: Vec<(u64, Held)>,
    wanted: u64,
    last_start: u64,
}

/// Audio-thread end of the preview voice; attach it with `Pump::with_preview`.
pub struct PreviewReceiver {
    orders: Consumer<Order>,
    retired: Producer<Order>,
    shared: Arc<Shared>,
}

pub fn preview_channel() -> (PreviewSender, PreviewReceiver) {
    let (orders, queued) = RingBuffer::new(PREVIEW_IN_FLIGHT);
    let (handed_back, retired) = RingBuffer::new(PREVIEW_IN_FLIGHT);
    let shared = Arc::new(Shared {
        wanted: AtomicU64::new(0),
        started: AtomicU64::new(0),
        ended: AtomicU64::new(0),
        ran_dry: AtomicU64::new(0),
        gain_target: AtomicU32::new(1.0_f32.to_bits()),
        played_frames: AtomicU64::new(0),
    });
    let sender = PreviewSender {
        orders,
        retired,
        shared: Arc::clone(&shared),
        kept: Vec::with_capacity(PREVIEW_IN_FLIGHT),
        wanted: 0,
        last_start: 0,
    };
    let receiver = PreviewReceiver {
        orders: queued,
        retired: handed_back,
        shared,
    };
    (sender, receiver)
}

impl PreviewSender {
    /// Replaces whatever sounds; `request` must exceed every earlier start and not trail a stop; `Busy` until enough starts are collected.
    pub fn start(&mut self, request: u64, pcm: Arc<Pcm>) -> Result<(), PreviewError> {
        let fade_in =
            pcm.available_frames() > 0 && needs_fade(&pcm.samples[..usize::from(pcm.channels)]);
        let kept = Held::Whole {
            _pcm: Arc::clone(&pcm),
        };
        self.send(request, Source::Whole(pcm), fade_in, kept)
    }

    pub fn start_stream(
        &mut self,
        request: u64,
        stream: PreviewStream,
    ) -> Result<(), PreviewError> {
        let kept = Held::Stream {
            _queue: Arc::clone(&stream.queue),
        };
        let fade_in = stream.fade_in;
        self.send(request, Source::Stream(stream), fade_in, kept)
    }

    fn send(
        &mut self,
        request: u64,
        source: Source,
        fade_in: bool,
        kept: Held,
    ) -> Result<(), PreviewError> {
        if request <= self.last_start || request < self.wanted {
            return Err(PreviewError::Request);
        }
        self.collect();
        if self.kept.len() == PREVIEW_IN_FLIGHT {
            return Err(PreviewError::Busy);
        }
        let order = Order {
            request,
            source,
            fade_in,
        };
        self.shared.wanted.store(request, Ordering::Release);
        if self.orders.push(order).is_err() {
            self.shared.wanted.store(self.wanted, Ordering::Release);
            return Err(PreviewError::Busy);
        }
        self.kept.push((request, kept));
        self.wanted = request;
        self.last_start = request;
        Ok(())
    }

    /// Makes every start older than `request` stale; never blocks and never fails.
    pub fn stop(&mut self, request: u64) {
        if request >= self.wanted {
            self.wanted = request;
            self.shared.wanted.store(request, Ordering::Release);
        }
    }

    pub fn phase(&self, request: u64) -> PreviewPhase {
        if request == 0 || request != self.last_start {
            return PreviewPhase::Gone;
        }
        if self.shared.ended.load(Ordering::Acquire) >= request {
            PreviewPhase::Ended
        } else if self.shared.started.load(Ordering::Acquire) == request {
            PreviewPhase::Playing
        } else {
            PreviewPhase::Queued
        }
    }

    /// True once the voice of `request` ended because its stream ran dry, whatever its played position says.
    pub fn ran_dry(&self, request: u64) -> bool {
        self.phase(request) == PreviewPhase::Ended
            && self.shared.ran_dry.load(Ordering::Acquire) == request
    }

    pub fn set_gain(&self, linear: f32) {
        if linear.is_finite() {
            self.shared
                .gain_target
                .store(linear.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn played_frames(&self, request: u64) -> Option<u64> {
        if request == 0 || request != self.last_start {
            return None;
        }
        if self.shared.started.load(Ordering::Acquire) != request {
            return Some(0);
        }
        Some(self.shared.played_frames.load(Ordering::Acquire))
    }

    pub fn collect(&mut self) -> usize {
        let mut collected = 0;
        while let Ok(order) = self.retired.pop() {
            if let Some(at) = self
                .kept
                .iter()
                .position(|(request, _)| *request == order.request)
            {
                drop(self.kept.swap_remove(at));
            }
            drop(order);
            collected += 1;
        }
        collected
    }

    pub fn in_flight(&self) -> usize {
        self.kept.len()
    }
}

fn needs_fade(first_frame: &[f32]) -> bool {
    first_frame
        .iter()
        .any(|&sample| finite(sample).abs() > START_THRESHOLD)
}

fn finite(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

#[derive(Clone, Copy)]
struct Ramp {
    frames: u32,
    inverse: f32,
}

impl Ramp {
    fn new(sample_rate: u32) -> Self {
        let frames = (sample_rate.saturating_add(50) / 100).max(1);
        Self {
            frames,
            inverse: 1.0 / frames as f32,
        }
    }

    fn gain(self, distance: u64) -> f32 {
        if distance >= u64::from(self.frames) {
            1.0
        } else {
            distance as f32 * self.inverse
        }
    }
}

struct Gain {
    current: f32,
    start: f32,
    target: f32,
    remaining: u32,
}

impl Gain {
    fn new() -> Self {
        Self {
            current: 1.0,
            start: 1.0,
            target: 1.0,
            remaining: 0,
        }
    }

    fn retarget(&mut self, target: f32, frames: u32) {
        if frames == 0 {
            self.target = target;
            self.settle();
        } else if target != self.target {
            self.start = self.current;
            self.target = target;
            self.remaining = frames;
        }
    }

    fn settle(&mut self) {
        self.current = self.target;
        self.remaining = 0;
    }

    fn advance(&mut self, ramp: Ramp) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.target
            } else {
                let phase = ramp.gain(u64::from(ramp.frames - self.remaining));
                self.start + (self.target - self.start) * phase
            };
        }
        self.current
    }
}

struct Voice {
    order: Order,
    total: u64,
    cursor: u64,
    fade_in_frames: u32,
    down: Option<u32>,
    underrun: bool,
    held: [f32; 2],
}

impl Voice {
    fn finished(&self) -> bool {
        self.cursor >= self.total || self.down == Some(0) || self.underrun
    }

    // Real-time: audio thread. Adds up to the block's frames and clamps the sum; no allocation, bounded by the block length.
    fn mix(&mut self, out: &mut [f32], ramp: Ramp, volume: &mut Gain) -> usize {
        let fading = self.down.is_some();
        let mut used = 0;
        let mut missed = 0;
        for frame in out.chunks_exact_mut(2) {
            if self.finished() {
                break;
            }
            let input = match &mut self.order.source {
                Source::Whole(pcm) => {
                    let channels = usize::from(pcm.channels);
                    let at = self.cursor as usize * channels;
                    let left = pcm.samples[at];
                    let right = if channels == 2 {
                        pcm.samples[at + 1]
                    } else {
                        left
                    };
                    Some([left, right])
                }
                Source::Stream(stream) => {
                    let popped = if missed == 0 {
                        stream.frames.pop().ok()
                    } else {
                        None
                    };
                    match popped {
                        Some(next) => {
                            self.held = next;
                            Some(next)
                        }
                        None => {
                            missed += 1;
                            fading.then_some(self.held)
                        }
                    }
                }
            };
            let mut gain = ramp.gain(self.total - self.cursor);
            if self.cursor < u64::from(self.fade_in_frames) {
                gain = gain.min(self.cursor as f32 / self.fade_in_frames as f32);
            }
            if let Some(frames_left) = self.down.as_mut() {
                gain = gain.min(ramp.gain(u64::from(*frames_left)));
                *frames_left -= 1;
            }
            gain *= volume.advance(ramp);
            if let Some([left, right]) = input {
                frame[0] = (frame[0] + finite(left) * gain).clamp(-1.0, 1.0);
                frame[1] = (frame[1] + finite(right) * gain).clamp(-1.0, 1.0);
            }
            self.cursor += 1;
            used += 1;
        }
        if missed > 0 {
            if let Source::Stream(stream) = &self.order.source {
                stream
                    .queue
                    .underrun_frames
                    .fetch_add(missed, Ordering::Release);
                if !fading {
                    self.underrun = true;
                }
            }
        }
        used
    }
}

pub(crate) struct Preview {
    receiver: PreviewReceiver,
    voice: Option<Voice>,
    next: Option<Order>,
    ramp: Ramp,
    fade_in_frames: u32,
    volume: Gain,
    played: Option<(u64, u64)>,
    published_request: u64,
    ended: u64,
    ran_dry: u64,
}

impl Preview {
    pub(crate) fn new(receiver: PreviewReceiver, sample_rate: u32) -> Self {
        Self {
            receiver,
            voice: None,
            next: None,
            ramp: Ramp::new(sample_rate),
            fade_in_frames: ((u64::from(sample_rate) * 2 + 500) / 1_000).max(1) as u32,
            volume: Gain::new(),
            played: None,
            published_request: 0,
            ended: 0,
            ran_dry: 0,
        }
    }

    fn wanted(&self) -> u64 {
        self.receiver.shared.wanted.load(Ordering::Acquire)
    }

    // Real-time: audio thread. Pops at most PREVIEW_IN_FLIGHT orders and hands every dropped one back unfreed.
    pub(crate) fn begin(&mut self) {
        for _ in 0..PREVIEW_IN_FLIGHT {
            let Ok(order) = self.receiver.orders.pop() else {
                break;
            };
            if order.request == self.wanted() {
                if let Some(older) = self.next.replace(order) {
                    self.retire(older);
                }
            } else {
                self.retire(order);
            }
        }
        let wanted = self.wanted();
        if let Some(stale) = self.next.take_if(|next| next.request != wanted) {
            self.retire(stale);
        }
        if let Some(voice) = self.voice.as_mut() {
            if voice.order.request != wanted && voice.down.is_none() {
                voice.down = Some(self.ramp.frames);
            }
        }
        let target = f32::from_bits(self.receiver.shared.gain_target.load(Ordering::Relaxed));
        let frames = if self.voice.is_some() {
            self.ramp.frames
        } else {
            0
        };
        self.volume.retarget(finite(target).clamp(0.0, 1.0), frames);
    }

    // Real-time: audio thread. Mixes into a clamped stereo block; no allocation, bounded by the block length.
    pub(crate) fn mix(&mut self, block: &mut [f32]) {
        let frames = block.len() / 2;
        let mut done = 0;
        while done < frames {
            if self.voice.is_none() && !self.admit() {
                return;
            }
            let Some(voice) = self.voice.as_mut() else {
                return;
            };
            done += voice.mix(
                &mut block[done * 2..frames * 2],
                self.ramp,
                &mut self.volume,
            );
            self.played = Some((voice.order.request, voice.cursor));
            if voice.finished() {
                if let Some(voice) = self.voice.take() {
                    if voice.underrun {
                        self.ran_dry = self.ran_dry.max(voice.order.request);
                    }
                    self.retire(voice.order);
                }
            }
        }
    }

    pub(crate) fn publish_progress(&mut self) {
        let shared = &self.receiver.shared;
        if let Some((request, frames)) = self.played.take() {
            shared.played_frames.store(frames, Ordering::Release);
            if request != self.published_request {
                shared.started.store(request, Ordering::Release);
                self.published_request = request;
            }
        }
        let ran_dry = std::mem::take(&mut self.ran_dry);
        if ran_dry != 0 {
            shared.ran_dry.fetch_max(ran_dry, Ordering::Release);
        }
        let ended = std::mem::take(&mut self.ended);
        if ended != 0 {
            shared.ended.fetch_max(ended, Ordering::Release);
        }
    }

    fn admit(&mut self) -> bool {
        let Some(order) = self.next.take() else {
            return false;
        };
        let total = match &order.source {
            Source::Whole(pcm) => pcm.available_frames(),
            Source::Stream(stream) => stream.total_frames,
        };
        let fade_in_frames = if order.fade_in {
            self.fade_in_frames
        } else {
            0
        };
        self.volume.settle();
        self.voice = Some(Voice {
            order,
            total,
            cursor: 0,
            fade_in_frames,
            down: None,
            underrun: false,
            held: [0.0; 2],
        });
        true
    }

    // Real-time: audio thread. The control side keeps a clone, so a refused push drops a reference, never the audio.
    fn retire(&mut self, order: Order) {
        self.ended = self.ended.max(order.request);
        let _ = self.receiver.retired.push(order);
    }
}
