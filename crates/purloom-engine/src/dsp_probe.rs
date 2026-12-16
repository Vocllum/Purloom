use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, PushError, RingBuffer};

/// Number of stereo frames per fixed-size [`DspProbePacket::MasterPcmChunk`].
pub const DSP_PROBE_PCM_FRAMES: usize = 64;

/// Number of log-spaced spectral bands per [`DspProbePacket::EqSpectrumFrame`].
pub const DSP_PROBE_SPECTRUM_BANDS: usize = 32;

/// Default bounded SPSC probe ring capacity (in packets).
pub const DEFAULT_DSP_PROBE_CAPACITY: usize = 512;

/// Fixed-size, stack-allocated DSP telemetry packet transferred lock-free from the audio thread to the UI thread.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DspProbePacket {
    MasterPcmChunk {
        frames: [[f32; 2]; DSP_PROBE_PCM_FRAMES],
        len: u16,
        sample_rate: u32,
    },
    CompressorGrSample {
        track_id: u64,
        device_idx: u16,
        gr_db: f32,
        input_db: f32,
    },
    EqSpectrumFrame {
        track_id: u64,
        bands_db: [f32; DSP_PROBE_SPECTRUM_BANDS],
    },
    ModulatorProbeSample {
        track_id: u64,
        slot_idx: u16,
        value: f32,
    },
}

impl DspProbePacket {
    /// Builds a stack-allocated [`DspProbePacket::MasterPcmChunk`] from up to 64 interleaved stereo samples.
    pub fn master_pcm_from_interleaved(interleaved: &[f32], sample_rate: u32) -> Self {
        let mut frames = [[0.0_f32; 2]; DSP_PROBE_PCM_FRAMES];
        let count = (interleaved.len() / 2).min(DSP_PROBE_PCM_FRAMES);
        for (dst, pair) in frames[..count]
            .iter_mut()
            .zip(interleaved.chunks_exact(2).take(count))
        {
            dst[0] = if pair[0].is_finite() { pair[0] } else { 0.0 };
            dst[1] = if pair[1].is_finite() { pair[1] } else { 0.0 };
        }
        Self::MasterPcmChunk {
            frames,
            len: count as u16,
            sample_rate,
        }
    }
}

#[derive(Debug)]
struct QueuedProbe {
    packet: DspProbePacket,
    /// Project IDs are strictly below next_id, but zero is valid.
    device_id_plus_one: Option<NonZeroU64>,
}

#[derive(Debug, Default)]
struct DspProbeMetrics {
    pushed: AtomicU64,
    dropped: AtomicU64,
}

/// Bounded lock-free SPSC ring factory for RT-to-UI [`DspProbePacket`] streaming.
pub struct DspProbeRing;

impl DspProbeRing {
    /// Allocates a bounded SPSC ring holding at least one [`DspProbePacket`].
    #[allow(clippy::new_ret_no_self)]
    pub fn new(capacity: usize) -> (DspProbeProducer, DspProbeConsumer) {
        let (queue_tx, queue_rx) = RingBuffer::new(capacity.max(1));
        let metrics = Arc::new(DspProbeMetrics::default());
        (
            DspProbeProducer {
                queue: queue_tx,
                metrics: Arc::clone(&metrics),
            },
            DspProbeConsumer {
                queue: queue_rx,
                metrics,
            },
        )
    }
}

/// Audio-thread producer half of [`DspProbeRing`].
///
/// Strict RT-safety invariant: zero heap allocations, zero locks, and zero syscalls on every push method.
#[derive(Debug)]
pub struct DspProbeProducer {
    queue: Producer<QueuedProbe>,
    metrics: Arc<DspProbeMetrics>,
}

impl DspProbeProducer {
    /// Attempts to push `packet` without blocking, allocating, or locking.
    ///
    /// On ring overflow, increments `dropped()` and returns `Err(packet)`.
    #[allow(clippy::result_large_err)]
    pub fn try_push(&mut self, packet: DspProbePacket) -> Result<(), DspProbePacket> {
        self.try_push_with_device(packet, None)
    }

    #[allow(clippy::result_large_err)]
    fn try_push_with_device(
        &mut self,
        packet: DspProbePacket,
        device_id: Option<u64>,
    ) -> Result<(), DspProbePacket> {
        let device_id_plus_one = device_id
            .and_then(|id| id.checked_add(1))
            .and_then(NonZeroU64::new);
        match self.queue.push(QueuedProbe {
            packet,
            device_id_plus_one,
        }) {
            Ok(()) => {
                self.metrics.pushed.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(PushError::Full(returned)) => {
                self.metrics.dropped.fetch_add(1, Ordering::Relaxed);
                Err(returned.packet)
            }
        }
    }

    /// Non-blocking RT push with clean overflow drop.
    pub fn push_drop_oldest(&mut self, packet: DspProbePacket) -> bool {
        self.try_push(packet).is_ok()
    }

    /// Splits interleaved stereo PCM frames into fixed 64-frame stack chunks and pushes them without blocking.
    pub fn push_master_pcm(&mut self, interleaved: &[f32], sample_rate: u32) -> usize {
        let total_frames = interleaved.len() / 2;
        if total_frames == 0 {
            return 0;
        }
        let mut pushed_chunks = 0;
        let mut offset = 0;
        while offset < total_frames {
            let take_frames = (total_frames - offset).min(DSP_PROBE_PCM_FRAMES);
            let slice = &interleaved[offset * 2..(offset + take_frames) * 2];
            let packet = DspProbePacket::master_pcm_from_interleaved(slice, sample_rate);
            if !self.push_drop_oldest(packet) {
                break;
            }
            pushed_chunks += 1;
            offset += take_frames;
        }
        pushed_chunks
    }

    /// Pushes a compressor/limiter gain-reduction telemetry sample without allocating or blocking.
    pub fn push_compressor_gr(
        &mut self,
        track_id: u64,
        device_idx: u16,
        gr_db: f32,
        input_db: f32,
    ) -> bool {
        self.push_compressor_gr_for(track_id, device_idx, None, gr_db, input_db)
    }

    /// Queues a measurement with the top-level project device ID, if known.
    /// Consumers displaying per-device telemetry must ignore unbound packets.
    pub fn push_compressor_gr_for(
        &mut self,
        track_id: u64,
        device_idx: u16,
        device_id: Option<u64>,
        gr_db: f32,
        input_db: f32,
    ) -> bool {
        let packet = DspProbePacket::CompressorGrSample {
            track_id,
            device_idx,
            gr_db,
            input_db,
        };
        self.try_push_with_device(packet, device_id).is_ok()
    }

    /// Pushes a 32-band EQ spectrum frame without allocating or blocking.
    pub fn push_eq_spectrum(
        &mut self,
        track_id: u64,
        bands_db: [f32; DSP_PROBE_SPECTRUM_BANDS],
    ) -> bool {
        self.push_drop_oldest(DspProbePacket::EqSpectrumFrame { track_id, bands_db })
    }

    /// Pushes a modulator output sample without allocating or blocking.
    pub fn push_modulator(&mut self, track_id: u64, slot_idx: u16, value: f32) -> bool {
        self.push_drop_oldest(DspProbePacket::ModulatorProbeSample {
            track_id,
            slot_idx,
            value,
        })
    }

    pub fn capacity(&self) -> usize {
        self.queue.buffer().capacity()
    }

    pub fn available_slots(&self) -> usize {
        self.queue.slots()
    }

    pub fn is_full(&self) -> bool {
        self.queue.is_full()
    }

    pub fn pushed(&self) -> u64 {
        self.metrics.pushed.load(Ordering::Relaxed)
    }

    pub fn dropped(&self) -> u64 {
        self.metrics.dropped.load(Ordering::Relaxed)
    }
}

/// UI/control-thread consumer half of [`DspProbeRing`].
#[derive(Debug)]
pub struct DspProbeConsumer {
    queue: Consumer<QueuedProbe>,
    metrics: Arc<DspProbeMetrics>,
}

impl DspProbeConsumer {
    pub fn try_pop(&mut self) -> Option<DspProbePacket> {
        self.queue.pop().ok().map(|item| item.packet)
    }

    pub fn pop(&mut self) -> Option<DspProbePacket> {
        self.try_pop()
    }

    /// Pops up to `max_packets` packets into `visit` without blocking and returns the count drained.
    pub fn drain_with(
        &mut self,
        max_packets: usize,
        mut visit: impl FnMut(DspProbePacket),
    ) -> usize {
        self.drain_with_device(max_packets, |packet, _| visit(packet))
    }

    /// Provides the compiled top-level device ID for GR; other and manually pushed packets have no ID.
    pub fn drain_with_device(
        &mut self,
        max_packets: usize,
        mut visit: impl FnMut(DspProbePacket, Option<u64>),
    ) -> usize {
        let mut drained = 0;
        while drained < max_packets {
            let Ok(item) = self.queue.pop() else {
                break;
            };
            visit(item.packet, item.device_id_plus_one.map(|id| id.get() - 1));
            drained += 1;
        }
        drained
    }

    /// Pops all currently buffered packets into `visit` and returns the count drained.
    pub fn drain_all(&mut self, visit: impl FnMut(DspProbePacket)) -> usize {
        let count = self.queue.slots();
        self.drain_with(count, visit)
    }

    /// Like [`Self::drain_with_device`], limited to the number of packets buffered on entry.
    pub fn drain_all_with_device(
        &mut self,
        visit: impl FnMut(DspProbePacket, Option<u64>),
    ) -> usize {
        let count = self.queue.slots();
        self.drain_with_device(count, visit)
    }

    pub fn len(&self) -> usize {
        self.queue.slots()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.queue.buffer().capacity()
    }

    pub fn pushed(&self) -> u64 {
        self.metrics.pushed.load(Ordering::Relaxed)
    }

    pub fn dropped(&self) -> u64 {
        self.metrics.dropped.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceFormat, Engine, EngineConfig, ManualClock, Pump, PumpConfig, RenderPlan};

    #[test]
    fn bound_devices_include_zero_and_the_highest_valid_project_id() {
        assert_eq!(
            std::mem::size_of::<QueuedProbe>(),
            std::mem::size_of::<DspProbePacket>() + std::mem::size_of::<u64>()
        );
        let (mut tx, mut rx) = DspProbeRing::new(2);
        for id in [0, u64::MAX - 1] {
            assert!(tx.push_compressor_gr_for(1, 0, Some(id), 2.0, 0.0));
        }
        let mut ids = Vec::new();
        rx.drain_all_with_device(|_, id| ids.push(id));
        assert_eq!(ids, [Some(0), Some(u64::MAX - 1)]);
    }

    #[test]
    fn dsp_probe_ring_bounded_push_and_pop_preserves_fifo_order() {
        let (mut tx, mut rx) = DspProbeRing::new(4);
        assert_eq!(tx.capacity(), 4);
        assert_eq!(rx.capacity(), 4);
        assert_eq!(tx.available_slots(), 4);
        assert!(rx.is_empty());

        let p0 = DspProbePacket::master_pcm_from_interleaved(&[0.25, -0.25, 0.5, -0.5], 48_000);
        let p1 = DspProbePacket::CompressorGrSample {
            track_id: 7,
            device_idx: 2,
            gr_db: -4.5,
            input_db: -12.0,
        };
        let mut bands = [-96.0_f32; DSP_PROBE_SPECTRUM_BANDS];
        bands[10] = -6.0;
        let p2 = DspProbePacket::EqSpectrumFrame {
            track_id: 7,
            bands_db: bands,
        };
        let p3 = DspProbePacket::ModulatorProbeSample {
            track_id: 7,
            slot_idx: 1,
            value: 0.75,
        };

        assert!(tx.try_push(p0).is_ok());
        assert!(tx.try_push(p1).is_ok());
        assert!(tx.try_push(p2).is_ok());
        assert!(tx.try_push(p3).is_ok());
        assert!(tx.is_full());
        assert_eq!(tx.available_slots(), 0);
        assert_eq!(tx.pushed(), 4);
        assert_eq!(tx.dropped(), 0);
        assert_eq!(rx.len(), 4);

        assert_eq!(rx.try_pop(), Some(p0));
        assert_eq!(rx.try_pop(), Some(p1));
        assert_eq!(rx.try_pop(), Some(p2));
        assert_eq!(rx.try_pop(), Some(p3));
        assert_eq!(rx.try_pop(), None);
        assert!(rx.is_empty());
    }

    #[test]
    fn dsp_probe_ring_overflow_drops_cleanly_without_blocking() {
        let (mut tx, mut rx) = DspProbeRing::new(2);
        let first = DspProbePacket::ModulatorProbeSample {
            track_id: 1,
            slot_idx: 0,
            value: 0.1,
        };
        let second = DspProbePacket::ModulatorProbeSample {
            track_id: 1,
            slot_idx: 1,
            value: 0.2,
        };
        let third = DspProbePacket::ModulatorProbeSample {
            track_id: 1,
            slot_idx: 2,
            value: 0.3,
        };

        assert!(tx.try_push(first).is_ok());
        assert!(tx.try_push(second).is_ok());
        assert_eq!(tx.try_push(third), Err(third));
        assert!(!tx.push_drop_oldest(third));
        assert_eq!(tx.pushed(), 2);
        assert_eq!(tx.dropped(), 2);
        assert_eq!(rx.dropped(), 2);

        assert_eq!(rx.pop(), Some(first));
        assert_eq!(rx.pop(), Some(second));
        assert!(tx.push_drop_oldest(third));
        assert_eq!(tx.pushed(), 3);
        assert_eq!(rx.pop(), Some(third));
        assert_eq!(rx.pop(), None);
    }

    #[test]
    fn dsp_probe_master_pcm_chunks_and_zero_capacity_clamp_without_panics_under_null_audio() {
        let (tx, mut rx) = DspProbeRing::new(0);
        assert_eq!(tx.capacity(), 1);
        assert_eq!(rx.try_pop(), None);

        let (mut tx, mut rx) = DspProbeRing::new(8);
        let mut stereo = Vec::with_capacity(130 * 2);
        for i in 0..130 {
            let v = i as f32 / 130.0;
            stereo.push(v);
            stereo.push(-v);
        }
        let chunks = tx.push_master_pcm(&stereo, 48_000);
        assert_eq!(chunks, 3);

        let mut reconstructed = Vec::new();
        let drained = rx.drain_all(|packet| {
            if let DspProbePacket::MasterPcmChunk {
                frames,
                len,
                sample_rate,
            } = packet
            {
                assert_eq!(sample_rate, 48_000);
                for frame in &frames[..usize::from(len)] {
                    reconstructed.push(frame[0]);
                    reconstructed.push(frame[1]);
                }
            }
        });
        assert_eq!(drained, 3);
        assert_eq!(reconstructed, stereo);

        // Verify Pump + Processor with attached DspProbeProducer renders silently with zero panics
        // (equivalent to PURLOOM_AUDIO=null headless execution).
        let (tx, mut rx) = DspProbeRing::new(32);
        let (mut engine, processor) = Engine::new(EngineConfig::new(48_000), RenderPlan::empty())
            .expect("engine should initialize");
        engine.play().expect("play command should queue");
        let processor = processor.with_dsp_probe(tx);
        let clock = Arc::new(ManualClock::new(0));
        let mut pump = Pump::new(
            processor,
            48_000,
            PumpConfig::new(DeviceFormat::F32, 2),
            clock,
        )
        .expect("pump should initialize");

        let mut out = vec![0.0_f32; 256 * 2];
        pump.render(&mut out);
        assert_eq!(pump.telemetry().callbacks(), 1);
        assert_eq!(pump.telemetry().frames(), 256);

        let mut pcm_frames = 0_usize;
        rx.drain_all(|packet| {
            if let DspProbePacket::MasterPcmChunk { len, .. } = packet {
                pcm_frames += usize::from(len);
            }
        });
        assert_eq!(pcm_frames, 256);
    }
}
