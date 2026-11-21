use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, RingBuffer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureSpec {
    device_channels: u16,
    channels: [u16; 2],
    width: u16,
}

impl CaptureSpec {
    pub fn new(device_channels: u16, channels: &[u16]) -> Option<Self> {
        let (first, second, width) = match *channels {
            [first] => (first, first, 1),
            [first, second] if first != second => (first, second, 2),
            _ => return None,
        };
        (first.max(second) < device_channels).then_some(Self {
            device_channels,
            channels: [first, second],
            width,
        })
    }

    pub fn channels(self) -> u16 {
        self.width
    }
}

struct Status {
    first_ns: AtomicU64,
    last_ns: AtomicU64,
    stop_ns: AtomicU64,
    ended: AtomicBool,
    dropped: AtomicU64,
    malformed: AtomicBool,
}

pub struct CaptureInput {
    spec: CaptureSpec,
    rate: u32,
    frames: Producer<[f32; 2]>,
    status: Arc<Status>,
}

pub struct CaptureReader {
    frames: Consumer<[f32; 2]>,
    status: Arc<Status>,
}

pub fn capture_queue(
    spec: CaptureSpec,
    rate: u32,
    capacity: usize,
) -> (CaptureInput, CaptureReader) {
    let (producer, consumer) = RingBuffer::new(capacity);
    let status = Arc::new(Status {
        first_ns: AtomicU64::new(u64::MAX),
        last_ns: AtomicU64::new(0),
        stop_ns: AtomicU64::new(u64::MAX),
        ended: AtomicBool::new(false),
        dropped: AtomicU64::new(0),
        malformed: AtomicBool::new(false),
    });
    (
        CaptureInput {
            spec,
            rate,
            frames: producer,
            status: Arc::clone(&status),
        },
        CaptureReader {
            frames: consumer,
            status,
        },
    )
}

impl CaptureInput {
    pub fn push<T: Copy>(
        &mut self,
        first_sample_ns: u64,
        samples: &[T],
        convert: impl Fn(T) -> f32,
    ) {
        // Real-time: no allocation, locks or IO; at most one pass over the frames that fit in the preallocated queue.
        let width = usize::from(self.spec.device_channels);
        if samples.len() % width != 0 {
            self.status.malformed.store(true, Ordering::Release);
            return;
        }
        let offered = samples.len() / width;
        if offered == 0 || self.status.ended.load(Ordering::Relaxed) {
            return;
        }
        let stop = self.status.stop_ns.load(Ordering::Acquire);
        let cutoff = (stop != u64::MAX).then(|| {
            let ns = u128::from(stop.saturating_sub(first_sample_ns));
            (ns * u128::from(self.rate)).div_ceil(1_000_000_000)
        });
        let frames = cutoff.map_or(offered, |frames| frames.min(offered as u128) as usize);
        let kept = frames.min(self.frames.slots());
        let [left, right] = self.spec.channels.map(usize::from);
        for frame in samples.chunks_exact(width).take(kept) {
            let _ = self
                .frames
                .push([convert(frame[left]), convert(frame[right])]);
        }
        if kept != 0 && self.status.first_ns.load(Ordering::Relaxed) == u64::MAX {
            self.status
                .first_ns
                .store(first_sample_ns, Ordering::Release);
        }
        self.status
            .last_ns
            .store(first_sample_ns, Ordering::Release);
        if frames != kept {
            self.status
                .dropped
                .fetch_add((frames - kept) as u64, Ordering::Release);
        }
        if cutoff.is_some_and(|frames| frames <= offered as u128) {
            self.status.ended.store(true, Ordering::Release);
        }
    }
}

impl CaptureReader {
    pub fn first_sample_ns(&self) -> Option<u64> {
        let time = self.status.first_ns.load(Ordering::Acquire);
        (time != u64::MAX).then_some(time)
    }

    pub fn last_sample_block_ns(&self) -> u64 {
        self.status.last_ns.load(Ordering::Acquire)
    }

    pub fn stop_at(&self, time_ns: u64) {
        self.status.stop_ns.store(time_ns, Ordering::Release);
    }

    pub fn ended(&self) -> bool {
        self.status.ended.load(Ordering::Acquire)
    }

    pub fn dropped(&self) -> u64 {
        self.status.dropped.load(Ordering::Acquire)
    }

    pub fn malformed(&self) -> bool {
        self.status.malformed.load(Ordering::Acquire)
    }

    pub fn available(&self) -> usize {
        self.frames.slots()
    }

    pub fn pop(&mut self) -> Option<[f32; 2]> {
        self.frames.pop().ok()
    }
}
