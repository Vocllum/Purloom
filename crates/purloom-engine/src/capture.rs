use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::midi::{parse_midi, MidiParse};
use crate::Telemetry;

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
    last_frames: AtomicU64,
    stop_ns: AtomicU64,
    ended: AtomicBool,
    dropped: AtomicU64,
    malformed: AtomicBool,
}

pub struct CaptureInput {
    spec: CaptureSpec,
    rate: u32,
    output: Option<Arc<Telemetry>>,
    frames: Producer<[f32; 2]>,
    status: Arc<Status>,
}

pub struct CaptureReader {
    frames: Consumer<[f32; 2]>,
    status: CaptureStatus,
}

#[derive(Clone)]
pub struct CaptureStatus {
    rate: u32,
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
        last_frames: AtomicU64::new(0),
        stop_ns: AtomicU64::new(u64::MAX),
        ended: AtomicBool::new(false),
        dropped: AtomicU64::new(0),
        malformed: AtomicBool::new(false),
    });
    (
        CaptureInput {
            spec,
            rate,
            output: None,
            frames: producer,
            status: Arc::clone(&status),
        },
        CaptureReader {
            frames: consumer,
            status: CaptureStatus { rate, status },
        },
    )
}

fn frames_before(first_ns: u64, stop_ns: u64, rate: u32) -> u128 {
    (u128::from(stop_ns.saturating_sub(first_ns)) * u128::from(rate)).div_ceil(1_000_000_000)
}

impl Telemetry {
    /// First known loss of the recording clock, including a driver replacement without a panic.
    pub fn recording_cutoff_ns(&self) -> Option<u64> {
        self.fault_time_ns()
            .into_iter()
            .chain(self.output_lost_at_ns())
            .min()
    }
}

impl CaptureInput {
    pub fn stop_on_output_fault(&mut self, output: Arc<Telemetry>) {
        self.output = Some(output);
    }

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
        let mut stop = self.status.stop_ns.load(Ordering::Acquire);
        if let Some(fault) = self
            .output
            .as_ref()
            .and_then(|output| output.recording_cutoff_ns())
        {
            stop = stop.min(fault);
        }
        let cutoff = (stop != u64::MAX).then(|| frames_before(first_sample_ns, stop, self.rate));
        let frames = cutoff.map_or(offered, |frames| frames.min(offered as u128) as usize);
        let kept = frames.min(self.frames.slots());
        let [left, right] = self.spec.channels.map(usize::from);
        for frame in samples.chunks_exact(width).take(kept) {
            let _ = self
                .frames
                .push([convert(frame[left]), convert(frame[right])]);
        }
        if kept != 0 {
            if self.status.first_ns.load(Ordering::Relaxed) == u64::MAX {
                self.status
                    .first_ns
                    .store(first_sample_ns, Ordering::Release);
            }
            self.status
                .last_frames
                .store(kept as u64, Ordering::Relaxed);
            self.status
                .last_ns
                .store(first_sample_ns, Ordering::Release);
        }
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

impl CaptureStatus {
    /// Frames already accepted past the earlier of Stop and an output interruption, after input closes.
    pub fn tail_frames_past_stop(&self, output_cutoff_ns: Option<u64>) -> u64 {
        let requested = self.status.stop_ns.load(Ordering::Acquire);
        let cutoff = requested.min(output_cutoff_ns.unwrap_or(u64::MAX));
        if cutoff == u64::MAX {
            return 0;
        }
        self.tail_frames_after(cutoff)
    }

    /// Number of frames past the cutoff in the last accepted block, read after the stream closes.
    pub fn tail_frames_after(&self, stop_ns: u64) -> u64 {
        let before = frames_before(self.last_sample_block_ns(), stop_ns, self.rate);
        let last = self.status.last_frames.load(Ordering::Relaxed);
        u128::from(last).saturating_sub(before) as u64
    }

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
}

impl CaptureReader {
    pub fn status(&self) -> CaptureStatus {
        self.status.clone()
    }

    pub fn first_sample_ns(&self) -> Option<u64> {
        self.status.first_sample_ns()
    }

    pub fn last_sample_block_ns(&self) -> u64 {
        self.status.last_sample_block_ns()
    }

    pub fn stop_at(&self, time_ns: u64) {
        self.status.stop_at(time_ns);
    }

    pub fn ended(&self) -> bool {
        self.status.ended()
    }

    pub fn dropped(&self) -> u64 {
        self.status.dropped()
    }

    pub fn malformed(&self) -> bool {
        self.status.malformed()
    }

    pub fn available(&self) -> usize {
        self.frames.slots()
    }

    pub fn pop(&mut self) -> Option<[f32; 2]> {
        self.frames.pop().ok()
    }
}

pub const DEFAULT_MIDI_CAPTURE_CAPACITY: usize = 4096;

/// One timestamped MIDI event retained for always-on retrospective Capture MIDI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturedMidiEvent {
    pub sample_pos: u64,
    pub tick_hint: i64,
    pub msg: MidiParse,
}

impl CapturedMidiEvent {
    const EMPTY: Self = Self {
        sample_pos: 0,
        tick_hint: 0,
        msg: MidiParse::Invalid,
    };
}

/// Bounded, zero-allocation-on-push retrospective Capture MIDI ring buffer.
/// Overwrites the oldest events when capacity is exceeded so the most recent
/// unrecorded performance can always be drained into a new clip.
pub struct MidiCaptureRing {
    buf: Box<[CapturedMidiEvent]>,
    write_idx: usize,
    len: usize,
    overwritten: u64,
}

impl MidiCaptureRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: vec![CapturedMidiEvent::EMPTY; capacity].into_boxed_slice(),
            write_idx: 0,
            len: 0,
            overwritten: 0,
        }
    }

    pub fn with_default_capacity() -> Self {
        Self::new(DEFAULT_MIDI_CAPTURE_CAPACITY)
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn discard(&mut self, count: usize) {
        self.len = self.len.saturating_sub(count);
    }

    pub fn overwritten(&self) -> u64 {
        self.overwritten
    }

    pub fn clear(&mut self) {
        self.write_idx = 0;
        self.len = 0;
    }

    /// Real-time safe: O(1), zero allocations, overwrites oldest event on wrap-around.
    pub fn push(&mut self, event: CapturedMidiEvent) {
        let cap = self.buf.len();
        if cap == 0 {
            self.overwritten = self.overwritten.saturating_add(1);
            return;
        }
        self.buf[self.write_idx] = event;
        self.write_idx = (self.write_idx + 1) % cap;
        if self.len < cap {
            self.len += 1;
        } else {
            self.overwritten = self.overwritten.saturating_add(1);
        }
    }

    /// Real-time safe: parses raw MIDI bytes and pushes accepted voice/expression messages.
    pub fn push_midi(&mut self, sample_pos: u64, tick_hint: i64, bytes: &[u8]) -> bool {
        let parsed = parse_midi(bytes);
        if parsed.raw_bytes().is_some() {
            self.push(CapturedMidiEvent {
                sample_pos,
                tick_hint,
                msg: parsed,
            });
            true
        } else {
            false
        }
    }

    /// Drains up to `out.len()` events in oldest-to-newest chronological order without allocating.
    pub fn drain_slice(&mut self, out: &mut [CapturedMidiEvent]) -> usize {
        let cap = self.buf.len();
        let count = self.len.min(out.len());
        if count == 0 || cap == 0 {
            return 0;
        }
        let start = (self.write_idx + cap - self.len) % cap;
        for (i, dst) in out.iter_mut().take(count).enumerate() {
            *dst = self.buf[(start + i) % cap];
        }
        self.len -= count;
        count
    }

    /// Drains all retained events in chronological order into `out`, clearing the ring.
    pub fn drain_into(&mut self, out: &mut Vec<CapturedMidiEvent>) -> usize {
        let count = self.snapshot_into(out);
        self.len = 0;
        count
    }

    /// Drains retained events at or after `min_sample_pos` in chronological order, clearing the ring.
    pub fn drain_since_into(
        &mut self,
        min_sample_pos: u64,
        out: &mut Vec<CapturedMidiEvent>,
    ) -> usize {
        let cap = self.buf.len();
        if self.len == 0 || cap == 0 {
            self.len = 0;
            return 0;
        }
        let start = (self.write_idx + cap - self.len) % cap;
        let mut kept = 0;
        for i in 0..self.len {
            let ev = self.buf[(start + i) % cap];
            if ev.sample_pos >= min_sample_pos {
                out.push(ev);
                kept += 1;
            }
        }
        self.len = 0;
        kept
    }

    /// Non-destructive chronological copy into `out`.
    pub fn snapshot_into(&self, out: &mut Vec<CapturedMidiEvent>) -> usize {
        let cap = self.buf.len();
        if self.len == 0 || cap == 0 {
            return 0;
        }
        out.reserve(self.len);
        let start = (self.write_idx + cap - self.len) % cap;
        for i in 0..self.len {
            out.push(self.buf[(start + i) % cap]);
        }
        self.len
    }

    /// Convenience helper for control/UI threads to extract all captured events into a new clip buffer.
    pub fn drain_vec(&mut self) -> Vec<CapturedMidiEvent> {
        let mut out = Vec::with_capacity(self.len);
        self.drain_into(&mut out);
        out
    }
}

/// Lock-free RT producer feeding an off-thread retrospective `MidiCaptureRing`.
pub struct MidiCaptureSender {
    producer: Producer<CapturedMidiEvent>,
    dropped: Arc<AtomicU64>,
}

impl MidiCaptureSender {
    /// Real-time safe: lock-free, zero allocations.
    pub fn push(&mut self, event: CapturedMidiEvent) -> bool {
        match self.producer.push(event) {
            Ok(()) => true,
            Err(PushError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Real-time safe: parses raw MIDI bytes and pushes accepted events.
    pub fn push_midi(&mut self, sample_pos: u64, tick_hint: i64, bytes: &[u8]) -> bool {
        let parsed = parse_midi(bytes);
        if parsed.raw_bytes().is_some() {
            self.push(CapturedMidiEvent {
                sample_pos,
                tick_hint,
                msg: parsed,
            })
        } else {
            false
        }
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Non-RT consumer that folds `rtrb` events into a wrap-around `MidiCaptureRing`.
pub struct MidiCaptureReceiver {
    consumer: Consumer<CapturedMidiEvent>,
    ring: MidiCaptureRing,
    dropped: Arc<AtomicU64>,
}

impl MidiCaptureReceiver {
    /// Moves pending RT events into the bounded retrospective ring (wrapping oldest if full).
    pub fn poll(&mut self) -> usize {
        let mut moved = 0;
        while let Ok(event) = self.consumer.pop() {
            self.ring.push(event);
            moved += 1;
        }
        moved
    }

    pub fn drain_into(&mut self, out: &mut Vec<CapturedMidiEvent>) -> usize {
        self.poll();
        self.ring.drain_into(out)
    }

    pub fn drain_vec(&mut self) -> Vec<CapturedMidiEvent> {
        self.poll();
        self.ring.drain_vec()
    }

    pub fn ring(&self) -> &MidiCaptureRing {
        &self.ring
    }

    pub fn ring_mut(&mut self) -> &mut MidiCaptureRing {
        &mut self.ring
    }

    pub fn dropped_in_transport(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Creates a lock-free SPSC RT-to-UI Capture MIDI channel backed by `rtrb` and a bounded wrap-around ring.
pub fn midi_capture_channel(
    rt_queue_capacity: usize,
    history_capacity: usize,
) -> (MidiCaptureSender, MidiCaptureReceiver) {
    let (producer, consumer) = RingBuffer::new(rt_queue_capacity.max(1));
    let dropped = Arc::new(AtomicU64::new(0));
    (
        MidiCaptureSender {
            producer,
            dropped: Arc::clone(&dropped),
        },
        MidiCaptureReceiver {
            consumer,
            ring: MidiCaptureRing::new(history_capacity),
            dropped,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetronomeConfig {
    pub sample_rate: u32,
    pub bpm: f64,
    pub beats_per_bar: u8,
    pub beat_unit: u8,
    pub enabled: bool,
    pub muted: bool,
    pub gain: f32,
    pub accent_freq_hz: f64,
    pub beat_freq_hz: f64,
    pub accent_gain: f32,
    pub beat_gain: f32,
}

impl Default for MetronomeConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            bpm: 120.0,
            beats_per_bar: 4,
            beat_unit: 4,
            enabled: false,
            muted: false,
            gain: 0.5,
            accent_freq_hz: 1500.0,
            beat_freq_hz: 1000.0,
            accent_gain: 1.0,
            beat_gain: 0.55,
        }
    }
}

/// Deterministic, zero-allocation audio-thread metronome and count-in click synthesizer.
/// Generates an accented downbeat and regular beat sine/triangle click envelope on a
/// sample-accurate tempo/time-signature phase accumulator.
#[derive(Clone, Debug)]
pub struct MetronomeSynth {
    sample_rate: u32,
    bpm: f64,
    beats_per_bar: u8,
    beat_unit: u8,
    enabled: bool,
    muted: bool,
    gain: f32,
    accent_freq_hz: f64,
    beat_freq_hz: f64,
    accent_gain: f32,
    beat_gain: f32,
    count_in_remaining: u32,
    samples_until_beat: f64,
    beat_in_bar: u8,
    total_beats: u64,
    osc_phase: f64,
    click_active: bool,
    click_downbeat: bool,
    click_sample: u32,
    click_max_samples: u32,
    env_amp: f64,
    env_decay_coeff: f64,
    attack_samples: f64,
}

impl MetronomeSynth {
    pub fn new(sample_rate: u32) -> Self {
        Self::with_config(MetronomeConfig {
            sample_rate,
            ..MetronomeConfig::default()
        })
    }

    pub fn with_config(config: MetronomeConfig) -> Self {
        let sample_rate = config.sample_rate.max(1);
        let bpm = sanitize_bpm(config.bpm);
        let beats_per_bar = config.beats_per_bar.max(1);
        let beat_unit = sanitize_beat_unit(config.beat_unit);
        let gain = sanitize_unit(config.gain);
        let accent_gain = sanitize_unit(config.accent_gain);
        let beat_gain = sanitize_unit(config.beat_gain);
        let accent_freq_hz = sanitize_freq(config.accent_freq_hz, 1500.0, sample_rate);
        let beat_freq_hz = sanitize_freq(config.beat_freq_hz, 1000.0, sample_rate);

        Self {
            sample_rate,
            bpm,
            beats_per_bar,
            beat_unit,
            enabled: config.enabled,
            muted: config.muted,
            gain,
            accent_freq_hz,
            beat_freq_hz,
            accent_gain,
            beat_gain,
            count_in_remaining: 0,
            samples_until_beat: 0.0,
            beat_in_bar: 0,
            total_beats: 0,
            osc_phase: 0.0,
            click_active: false,
            click_downbeat: false,
            click_sample: 0,
            click_max_samples: 0,
            env_amp: 0.0,
            env_decay_coeff: 0.0,
            attack_samples: (0.0005 * f64::from(sample_rate)).max(1.0),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn set_tempo(&mut self, bpm: f64) {
        self.bpm = sanitize_bpm(bpm);
    }

    pub fn tempo(&self) -> f64 {
        self.bpm
    }

    pub fn set_time_signature(&mut self, beats_per_bar: u8, beat_unit: u8) {
        self.beats_per_bar = beats_per_bar.max(1);
        self.beat_unit = sanitize_beat_unit(beat_unit);
        if self.beat_in_bar >= self.beats_per_bar {
            self.beat_in_bar %= self.beats_per_bar;
        }
    }

    pub fn time_signature(&self) -> (u8, u8) {
        (self.beats_per_bar, self.beat_unit)
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = sanitize_unit(gain);
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn start_count_in(&mut self, bars: u8) {
        self.count_in_remaining = u32::from(bars) * u32::from(self.beats_per_bar);
        self.reset_grid();
    }

    pub fn set_count_in_remaining(&mut self, beats: u32) {
        self.count_in_remaining = beats;
    }

    pub fn count_in_remaining(&self) -> u32 {
        self.count_in_remaining
    }

    pub fn beat_in_bar(&self) -> u8 {
        self.beat_in_bar
    }

    pub fn total_beats_stepped(&self) -> u64 {
        self.total_beats
    }

    pub fn is_click_active(&self) -> bool {
        self.click_active
    }

    pub fn reset_grid(&mut self) {
        self.samples_until_beat = 0.0;
        self.beat_in_bar = 0;
        self.osc_phase = 0.0;
        self.click_active = false;
        self.click_sample = 0;
        self.env_amp = 0.0;
    }

    pub fn samples_per_beat(&self) -> f64 {
        ((f64::from(self.sample_rate) * 60.0 / self.bpm) * (4.0 / f64::from(self.beat_unit)))
            .max(1.0)
    }

    pub(crate) fn trigger_click(&mut self, downbeat: bool) {
        let rate = f64::from(self.sample_rate);
        let (tau_s, max_ms) = if downbeat {
            (0.011, 40.0)
        } else {
            (0.0075, 28.0)
        };
        self.click_active = true;
        self.click_downbeat = downbeat;
        self.click_sample = 0;
        self.click_max_samples = ((max_ms * 0.001) * rate).round().max(1.0) as u32;
        self.osc_phase = 0.0;
        self.env_amp = 1.0;
        self.env_decay_coeff = (-1.0 / (tau_s * rate)).exp();
    }

    /// Real-time safe: 0 allocations, 0 locks. Mixes click audio additively into `out_l` and `out_r`.
    /// Respects `enabled`, `muted`, and `count_in_remaining` flags so disabled/muted runs remain silent.
    pub fn render_clicks(&mut self, out_l: &mut [f32], out_r: &mut [f32], transport_playing: bool) {
        let frames = out_l.len().min(out_r.len());
        if frames == 0 {
            return;
        }
        let grid_active = self.count_in_remaining > 0 || (self.enabled && transport_playing);
        if !grid_active && !self.click_active {
            return;
        }

        let spb = self.samples_per_beat();
        let inv_rate = 1.0 / f64::from(self.sample_rate);
        let audible = !self.muted && self.gain > 0.0;

        for i in 0..frames {
            let step_grid = self.count_in_remaining > 0 || (self.enabled && transport_playing);
            if step_grid {
                while self.samples_until_beat <= 0.0 {
                    let in_count_in = self.count_in_remaining > 0;
                    let should_click = self.enabled || in_count_in;
                    let downbeat = self.beat_in_bar == 0;
                    if should_click && audible {
                        self.trigger_click(downbeat);
                    }
                    if in_count_in {
                        self.count_in_remaining -= 1;
                    }
                    self.beat_in_bar = (self.beat_in_bar + 1) % self.beats_per_bar;
                    self.total_beats = self.total_beats.saturating_add(1);
                    self.samples_until_beat += spb;
                }
                self.samples_until_beat -= 1.0;
            }

            if self.click_active {
                let sample = self.next_click_sample(inv_rate, audible);
                if sample != 0.0 {
                    out_l[i] += sample;
                    out_r[i] += sample;
                }
            }
        }
    }

    pub(crate) fn mix_click_tail(&mut self, stereo: &mut [f32]) {
        let inv_rate = 1.0 / f64::from(self.sample_rate);
        let audible = !self.muted && self.gain > 0.0;
        for frame in stereo.chunks_exact_mut(2) {
            if !self.click_active {
                break;
            }
            let sample = self.next_click_sample(inv_rate, audible);
            frame[0] += sample;
            frame[1] += sample;
        }
    }

    fn next_click_sample(&mut self, inv_rate: f64, audible: bool) -> f32 {
        let sample = if audible {
            let freq = if self.click_downbeat {
                self.accent_freq_hz
            } else {
                self.beat_freq_hz
            };
            let level = f64::from(self.gain)
                * f64::from(if self.click_downbeat {
                    self.accent_gain
                } else {
                    self.beat_gain
                });
            let sine = (self.osc_phase * TAU).sin();
            let tri = 1.0 - 4.0 * (self.osc_phase - 0.5).abs();
            let wave = if self.click_downbeat {
                0.72 * sine + 0.28 * tri
            } else {
                0.88 * sine + 0.12 * tri
            };
            let attack = ((f64::from(self.click_sample) + 1.0) / self.attack_samples).min(1.0);
            let value = (wave * level * attack * self.env_amp) as f32;
            self.osc_phase += freq * inv_rate;
            if self.osc_phase >= 1.0 {
                self.osc_phase -= self.osc_phase.floor();
            }
            value
        } else {
            0.0
        };

        self.env_amp *= self.env_decay_coeff;
        self.click_sample += 1;
        if self.click_sample >= self.click_max_samples || self.env_amp < 1.0e-5 {
            self.click_active = false;
            self.env_amp = 0.0;
        }
        sample
    }
}

fn sanitize_bpm(bpm: f64) -> f64 {
    if bpm.is_finite() {
        bpm.clamp(20.0, 999.0)
    } else {
        120.0
    }
}

fn sanitize_beat_unit(unit: u8) -> u8 {
    match unit {
        1 | 2 | 4 | 8 | 16 | 32 => unit,
        _ => 4,
    }
}

fn sanitize_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn sanitize_freq(freq: f64, fallback: f64, sample_rate: u32) -> f64 {
    let nyquist = f64::from(sample_rate) * 0.45;
    if freq.is_finite() && freq > 20.0 {
        freq.min(nyquist.max(20.0))
    } else {
        fallback.min(nyquist.max(20.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()))
    }

    fn zero_crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|w| (w[0] < 0.0 && w[1] >= 0.0) || (w[0] > 0.0 && w[1] <= 0.0))
            .count()
    }

    #[test]
    fn capture_midi_ring_wraps_around_keeping_newest_events_in_order() {
        let mut ring = MidiCaptureRing::new(4);
        assert_eq!(ring.capacity(), 4);
        assert!(ring.is_empty());

        for i in 0..7_u64 {
            let note = 60 + i as u8;
            let pushed = ring.push_midi(i * 1_000, (i as i64) * 480, &[0x90, note, 100]);
            assert!(pushed);
        }
        // Invalid & unsupported bytes must be ignored cleanly
        assert!(!ring.push_midi(9_000, 999, &[0x90, 0x80, 100]));
        assert!(!ring.push_midi(9_100, 999, &[0xF8]));

        assert_eq!(ring.len(), 4);
        assert_eq!(ring.overwritten(), 3);

        // Partial 0-alloc slice drain takes the 2 oldest retained (notes 63, 64)
        let mut slice_out = [CapturedMidiEvent {
            sample_pos: 0,
            tick_hint: 0,
            msg: MidiParse::Invalid,
        }; 2];
        assert_eq!(ring.drain_slice(&mut slice_out), 2);
        assert_eq!(slice_out[0].sample_pos, 3_000);
        assert_eq!(
            slice_out[0].msg,
            MidiParse::Event {
                status: 0x90,
                data: [63, 100]
            }
        );
        assert_eq!(slice_out[1].sample_pos, 4_000);

        // Remaining 2 events (notes 65, 66) drain via drain_vec
        let rest = ring.drain_vec();
        assert_eq!(rest.len(), 2);
        assert_eq!(rest[0].sample_pos, 5_000);
        assert_eq!(rest[1].sample_pos, 6_000);
        assert!(ring.is_empty());
    }

    #[test]
    fn capture_midi_channel_streams_and_wraps_into_clip_buffer() {
        let (mut tx, mut rx) = midi_capture_channel(16, 3);
        assert!(tx.push_midi(100, 0, &[0x90, 60, 110]));
        assert!(tx.push_midi(200, 240, &[0xE0, 0x00, 0x60]));
        assert!(tx.push_midi(300, 480, &[0xB0, 74, 90]));
        assert!(tx.push_midi(400, 720, &[0x80, 60, 0]));

        let drained = rx.drain_vec();
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].sample_pos, 200);
        assert_eq!(drained[1].sample_pos, 300);
        assert_eq!(drained[2].sample_pos, 400);
        assert_eq!(rx.ring().overwritten(), 1);
        assert_eq!(rx.dropped_in_transport(), 0);
    }

    #[test]
    fn metronome_accents_downbeat_over_regular_beats() {
        let mut synth = MetronomeSynth::new(48_000);
        synth.set_tempo(120.0);
        synth.set_time_signature(4, 4);
        synth.set_enabled(true);

        // At 120 BPM & 48 kHz, 1 beat = 24,000 samples; render 1 bar (4 beats) in 480-frame chunks
        let total = 24_000 * 4;
        let mut left = vec![0.0_f32; total];
        let mut right = vec![0.0_f32; total];
        for chunk in 0..(total / 480) {
            let start = chunk * 480;
            synth.render_clicks(
                &mut left[start..start + 480],
                &mut right[start..start + 480],
                true,
            );
        }

        // Stereo mono-centered click
        assert_eq!(left, right);

        let beat0 = &left[0..2_000];
        let beat1 = &left[24_000..26_000];
        let beat2 = &left[48_000..50_000];
        let beat3 = &left[72_000..74_000];

        let p0 = peak(beat0);
        let p1 = peak(beat1);
        let p2 = peak(beat2);
        let p3 = peak(beat3);

        assert!(p0 > 0.35, "downbeat peak too low: {p0}");
        assert!(p1 > 0.15, "regular beat peak too low: {p1}");
        assert!(
            p0 > p1 * 1.4,
            "downbeat {p0} should be louder than beat1 {p1}"
        );
        assert!((p1 - p2).abs() < 1e-5 && (p2 - p3).abs() < 1e-5);

        // Downbeat (1500 Hz) has noticeably more zero-crossings than regular beat (1000 Hz)
        assert!(zero_crossings(beat0) > zero_crossings(beat1));

        // Silence between clicks after decay window
        assert_eq!(peak(&left[4_000..24_000]), 0.0);
    }

    #[test]
    fn metronome_count_in_decrements_per_beat_and_stops_when_disabled() {
        let mut synth = MetronomeSynth::new(48_000);
        synth.set_tempo(120.0);
        synth.set_time_signature(4, 4);
        synth.set_enabled(false);
        synth.start_count_in(1);
        assert_eq!(synth.count_in_remaining(), 4);

        // Render 5 beats worth of audio (count-in runs even with transport_playing = false)
        let mut left = vec![0.0_f32; 24_000 * 5];
        let mut right = vec![0.0_f32; 24_000 * 5];
        for beat in 0..5 {
            let start = beat * 24_000;
            synth.render_clicks(
                &mut left[start..start + 24_000],
                &mut right[start..start + 24_000],
                false,
            );
            let expected_rem = 4_u32.saturating_sub((beat as u32) + 1);
            assert_eq!(synth.count_in_remaining(), expected_rem);
        }

        // First 4 beats sounded (with beat 0 accented), 5th beat is completely silent
        assert!(peak(&left[0..2_000]) > peak(&left[24_000..26_000]));
        assert!(peak(&left[72_000..74_000]) > 0.15);
        assert_eq!(peak(&left[96_000..120_000]), 0.0);
    }

    #[test]
    fn metronome_stays_silent_when_disabled_or_muted() {
        let mut disabled = MetronomeSynth::new(48_000);
        let mut l = vec![0.0_f32; 48_000];
        let mut r = vec![0.0_f32; 48_000];
        disabled.render_clicks(&mut l, &mut r, true);
        assert_eq!(peak(&l), 0.0);
        assert_eq!(peak(&r), 0.0);

        // Muted mode (e.g. PURLOOM_AUDIO=null) steps count-in deterministically while staying silent
        let mut muted = MetronomeSynth::new(48_000);
        muted.set_enabled(true);
        muted.set_muted(true);
        muted.start_count_in(1);
        muted.render_clicks(&mut l, &mut r, false);
        assert_eq!(peak(&l), 0.0);
        assert_eq!(peak(&r), 0.0);
        assert_eq!(muted.count_in_remaining(), 2);
    }

    #[test]
    fn metronome_finishes_last_count_in_click_tail_across_block_boundary_and_supports_6_8() {
        let mut synth = MetronomeSynth::new(48_000);
        synth.set_tempo(120.0);
        synth.set_time_signature(6, 8);
        assert_eq!(synth.samples_per_beat(), 12_000.0);
        synth.set_count_in_remaining(1);

        let mut l1 = vec![0.0_f32; 256];
        let mut r1 = vec![0.0_f32; 256];
        synth.render_clicks(&mut l1, &mut r1, false);
        assert_eq!(synth.count_in_remaining(), 0);
        assert!(synth.is_click_active());
        assert!(peak(&l1) > 0.3);

        let mut l2 = vec![0.0_f32; 2_400];
        let mut r2 = vec![0.0_f32; 2_400];
        synth.render_clicks(&mut l2, &mut r2, false);
        assert!(peak(&l2[..200]) > 0.05);
        assert!(!synth.is_click_active());
    }
}
