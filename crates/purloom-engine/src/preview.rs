use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use purloom_audio_io::Pcm;
use rtrb::{Consumer, Producer, RingBuffer};

/// Starts the control side holds until the audio thread hands them back; also the capacity of both queues.
pub const PREVIEW_IN_FLIGHT: usize = 4;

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

#[derive(Debug, Default)]
struct Shared {
    wanted: AtomicU64,
    started: AtomicU64,
    ended: AtomicU64,
}

struct Order {
    request: u64,
    pcm: Arc<Pcm>,
}

/// Control-thread end of one preview voice; requests carry increasing ids and only the newest id stays valid.
pub struct PreviewSender {
    orders: Producer<Order>,
    retired: Consumer<Order>,
    shared: Arc<Shared>,
    kept: Vec<(u64, Arc<Pcm>)>,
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
    let shared = Arc::new(Shared::default());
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
        if request <= self.last_start || request < self.wanted {
            return Err(PreviewError::Request);
        }
        self.collect();
        if self.kept.len() == PREVIEW_IN_FLIGHT {
            return Err(PreviewError::Busy);
        }
        self.shared.wanted.store(request, Ordering::Release);
        let order = Order {
            request,
            pcm: Arc::clone(&pcm),
        };
        if self.orders.push(order).is_err() {
            self.shared.wanted.store(self.wanted, Ordering::Release);
            return Err(PreviewError::Busy);
        }
        self.kept.push((request, pcm));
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

struct Voice {
    order: Order,
    total: u64,
    cursor: u64,
    down: Option<u32>,
}

impl Voice {
    fn finished(&self) -> bool {
        self.cursor >= self.total || self.down == Some(0)
    }

    // Real-time: audio thread. Adds up to the block's frames and clamps the sum; no allocation, bounded by the block length.
    fn mix(&mut self, out: &mut [f32], ramp: Ramp) -> usize {
        let channels = usize::from(self.order.pcm.channels);
        let mut used = 0;
        for frame in out.chunks_exact_mut(2) {
            if self.finished() {
                break;
            }
            let at = self.cursor as usize * channels;
            let samples = &self.order.pcm.samples;
            let left = finite(samples[at]);
            let right = if channels == 2 {
                finite(samples[at + 1])
            } else {
                left
            };
            let mut gain = ramp
                .gain(self.cursor + 1)
                .min(ramp.gain(self.total - self.cursor));
            if let Some(frames_left) = self.down.as_mut() {
                gain = gain.min(ramp.gain(u64::from(*frames_left)));
                *frames_left -= 1;
            }
            frame[0] = (frame[0] + left * gain).clamp(-1.0, 1.0);
            frame[1] = (frame[1] + right * gain).clamp(-1.0, 1.0);
            self.cursor += 1;
            used += 1;
        }
        used
    }
}

pub(crate) struct Preview {
    receiver: PreviewReceiver,
    voice: Option<Voice>,
    next: Option<Order>,
    ramp: Ramp,
}

impl Preview {
    pub(crate) fn new(receiver: PreviewReceiver, sample_rate: u32) -> Self {
        Self {
            receiver,
            voice: None,
            next: None,
            ramp: Ramp::new(sample_rate),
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
            done += voice.mix(&mut block[done * 2..frames * 2], self.ramp);
            if voice.finished() {
                if let Some(voice) = self.voice.take() {
                    self.retire(voice.order);
                }
            }
        }
    }

    fn admit(&mut self) -> bool {
        let Some(order) = self.next.take() else {
            return false;
        };
        self.receiver
            .shared
            .started
            .store(order.request, Ordering::Release);
        let total = order.pcm.available_frames();
        self.voice = Some(Voice {
            order,
            total,
            cursor: 0,
            down: None,
        });
        true
    }

    // Real-time: audio thread. The control side keeps a clone, so a refused push drops a reference, never the audio.
    fn retire(&mut self, order: Order) {
        let request = order.request;
        let _ = self.receiver.retired.push(order);
        self.receiver
            .shared
            .ended
            .fetch_max(request, Ordering::Release);
    }
}
