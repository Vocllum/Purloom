use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostState {
    Running,
    Faulted,
}

/// Counters the audio callback publishes and any thread may read; shared by `Arc`.
#[derive(Debug, Default)]
pub struct Telemetry {
    pub(crate) position: AtomicI64,
    pub(crate) playing: AtomicBool,
    pub(crate) callbacks: AtomicU64,
    pub(crate) frames: AtomicU64,
    pub(crate) clipped: AtomicU64,
    pub(crate) deadline_misses: AtomicU64,
    pub(crate) late_callbacks: AtomicU64,
    pub(crate) max_callback_ns: AtomicU64,
    pub(crate) midi_accepted: AtomicU64,
    pub(crate) midi_dropped: AtomicU64,
    pub(crate) midi_late: AtomicU64,
    pub(crate) midi_unsupported: AtomicU64,
    pub(crate) midi_invalid: AtomicU64,
    pub(crate) peak: [AtomicU32; 2],
    pub(crate) faulted: AtomicBool,
}

impl Telemetry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Playhead after the last completed callback; reading it makes that callback's other counters visible.
    pub fn position(&self) -> i64 {
        self.position.load(Ordering::Acquire)
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    pub fn callbacks(&self) -> u64 {
        self.callbacks.load(Ordering::Relaxed)
    }

    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Frames in which either side went beyond full scale and was clamped.
    pub fn clipped(&self) -> u64 {
        self.clipped.load(Ordering::Relaxed)
    }

    pub fn deadline_misses(&self) -> u64 {
        self.deadline_misses.load(Ordering::Relaxed)
    }

    pub fn late_callbacks(&self) -> u64 {
        self.late_callbacks.load(Ordering::Relaxed)
    }

    pub fn max_callback_ns(&self) -> u64 {
        self.max_callback_ns.load(Ordering::Relaxed)
    }

    /// MIDI messages queued for the audio thread.
    pub fn midi_accepted(&self) -> u64 {
        self.midi_accepted.load(Ordering::Relaxed)
    }

    /// Well formed messages lost because their queue was full.
    pub fn midi_dropped(&self) -> u64 {
        self.midi_dropped.load(Ordering::Relaxed)
    }

    /// Messages applied although they were older than twice the previous callback's budget.
    pub fn midi_late(&self) -> u64 {
        self.midi_late.load(Ordering::Relaxed)
    }

    /// Well formed messages the engine does not play.
    pub fn midi_unsupported(&self) -> u64 {
        self.midi_unsupported.load(Ordering::Relaxed)
    }

    pub fn midi_invalid(&self) -> u64 {
        self.midi_invalid.load(Ordering::Relaxed)
    }

    pub fn state(&self) -> HostState {
        if self.faulted.load(Ordering::Acquire) {
            HostState::Faulted
        } else {
            HostState::Running
        }
    }

    /// Largest absolute left and right sample after clamping since the previous call, which resets both to zero.
    pub fn take_peaks(&self) -> [f32; 2] {
        [0, 1].map(|side| f32::from_bits(self.peak[side].swap(0, Ordering::Relaxed)))
    }

    // Real-time: the bit patterns of non-negative floats order like integers, so one atomic max keeps the peak.
    pub(crate) fn raise_peaks(&self, peaks: [f32; 2]) {
        for (cell, peak) in self.peak.iter().zip(peaks) {
            cell.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
    }
}
