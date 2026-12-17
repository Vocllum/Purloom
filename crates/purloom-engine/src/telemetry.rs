use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicU8, Ordering};

use crate::panic_hook::{PanicLocation, PanicSlot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostState {
    Running,
    Faulted,
}

/// Why a pump is `Faulted`: a panic inside its callback, or a callback of another sample type than it was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultCause {
    Panic,
    Format,
}

impl FaultCause {
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::Panic => 1,
            Self::Format => 2,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Panic),
            2 => Some(Self::Format),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputAnchor {
    pub frame: i64,
    pub time_ns: u64,
}

#[derive(Debug, Default)]
pub(crate) struct OutputClock {
    version: AtomicU64,
    start_frame: AtomicI64,
    start_pdc: AtomicU32,
    pdc: AtomicU32,
    start_ns: AtomicU64,
    frame: AtomicI64,
    time_ns: AtomicU64,
    ready: AtomicBool,
}

impl OutputClock {
    pub(crate) fn publish(&self, anchor: Option<OutputAnchor>, pdc: u32) {
        let Some(anchor) = anchor else {
            self.ready.store(false, Ordering::SeqCst);
            return;
        };
        self.version.fetch_add(1, Ordering::SeqCst);
        if !self.ready.load(Ordering::SeqCst) {
            self.start_frame.store(anchor.frame, Ordering::SeqCst);
            self.start_pdc.store(pdc, Ordering::SeqCst);
            self.start_ns.store(anchor.time_ns, Ordering::SeqCst);
        }
        self.frame.store(anchor.frame, Ordering::SeqCst);
        self.pdc.store(pdc, Ordering::SeqCst);
        self.time_ns.store(anchor.time_ns, Ordering::SeqCst);
        self.ready.store(true, Ordering::SeqCst);
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn read(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        self.snapshot(false)
    }

    fn snapshot(&self, audible: bool) -> Option<(OutputAnchor, OutputAnchor)> {
        let before = self.version.load(Ordering::SeqCst);
        let ready = self.ready.load(Ordering::SeqCst);
        let anchor = |frame: &AtomicI64, time: &AtomicU64, latency: &AtomicU32| {
            let raw = frame.load(Ordering::SeqCst);
            OutputAnchor {
                frame: if audible {
                    raw.saturating_sub(i64::from(latency.load(Ordering::SeqCst)))
                } else {
                    raw
                },
                time_ns: time.load(Ordering::SeqCst),
            }
        };
        let start = anchor(&self.start_frame, &self.start_ns, &self.start_pdc);
        let latest = anchor(&self.frame, &self.time_ns, &self.pdc);
        let after = self.version.load(Ordering::SeqCst);
        (ready && before == after && before % 2 == 0).then_some((start, latest))
    }
}

/// Counters the audio callback publishes and any thread may read; shared by `Arc`.
#[derive(Debug, Default)]
pub struct Telemetry {
    pub(crate) output_clock: OutputClock,
    pub(crate) count_in: crate::count_in::CountInClock,
    pub(crate) position: AtomicI64,
    pub(crate) playing: AtomicBool,
    pub(crate) callbacks: AtomicU64,
    pub(crate) frames: AtomicU64,
    pub(crate) buffer_frames: AtomicU32,
    pub(crate) clipped: AtomicU64,
    pub(crate) deadline_misses: AtomicU64,
    pub(crate) late_callbacks: AtomicU64,
    pub(crate) max_callback_ns: AtomicU64,
    pub(crate) peak_callback_pct: AtomicU32,
    pub(crate) midi_accepted: AtomicU64,
    pub(crate) monitor_route: AtomicU64,
    pub(crate) midi_dropped: AtomicU64,
    pub(crate) midi_late: AtomicU64,
    pub(crate) midi_unsupported: AtomicU64,
    pub(crate) midi_invalid: AtomicU64,
    pub(crate) peak: [AtomicU32; 2],
    pub(crate) cue_peak: [AtomicU32; 2],
    pub(crate) faulted: AtomicBool,
    pub(crate) fault_time_ns: AtomicU64,
    pub(crate) fault_cause: AtomicU8,
    pub(crate) muted: AtomicBool,
    pub(crate) seek_pending: AtomicBool,
    pub(crate) events: AtomicU32,
    lost_ns_plus_one: AtomicU64,
    pub(crate) transport_requests: AtomicU64,
    pub(crate) transport_merged: AtomicU64,
    pub(crate) transport_executed: AtomicU64,
    pub(crate) ramped_frames: AtomicU64,
    pub(crate) plugin_faults: AtomicU64,
    pub(crate) panic: PanicSlot,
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
        self.playing.load(Ordering::Relaxed) && !self.faulted.load(Ordering::Acquire)
    }

    /// Cancel a pending recording count-in even when the transport queue is full.
    /// A completed start remains latched; stopping actual playback is a transport operation.
    pub fn cancel_count_in(&self, id: u64) {
        self.count_in.cancel(id);
    }

    /// Progress of this attempt only, once the output has accepted the request.
    pub fn count_in_progress(&self, id: u64) -> Option<crate::CountInProgress> {
        self.count_in.read(id, self.state() == HostState::Faulted)
    }

    pub fn output_anchor(&self) -> Option<OutputAnchor> {
        self.output_anchors().map(|(_, latest)| latest)
    }

    /// The first and latest anchors of the current uninterrupted output run.
    pub fn output_anchors(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        (self.state() == HostState::Running)
            .then(|| self.output_clock.read())
            .flatten()
    }

    /// Capture uses what reached the speakers, including negative frames during PDC warm-up.
    pub fn recording_anchors(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        (self.state() == HostState::Running)
            .then(|| self.output_clock.snapshot(true))
            .flatten()
    }

    /// The same latency-corrected anchors after a permanent fault, for salvaging a take.
    pub fn recording_anchors_before_fault(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        self.fault_time_ns()?;
        self.output_clock.snapshot(true)
    }

    /// The monotonic instant when this pump first entered permanent silence.
    pub fn fault_time_ns(&self) -> Option<u64> {
        self.faulted
            .load(Ordering::Acquire)
            .then(|| self.fault_time_ns.load(Ordering::Relaxed))
    }

    /// The last uninterrupted output run, retained for recording recovery only.
    pub fn anchors_before_fault(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        self.fault_time_ns()?;
        self.output_clock.read()
    }

    pub fn callbacks(&self) -> u64 {
        self.callbacks.load(Ordering::Relaxed)
    }

    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn buffer_frames(&self) -> u32 {
        self.buffer_frames.load(Ordering::Relaxed)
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

    /// Longest callback since the pump started or since the last `take_max_callback_ns`.
    pub fn max_callback_ns(&self) -> u64 {
        self.max_callback_ns.load(Ordering::Relaxed)
    }

    /// Longest callback since the previous call, which resets it to zero.
    pub fn take_max_callback_ns(&self) -> u64 {
        self.max_callback_ns.swap(0, Ordering::Relaxed)
    }

    /// Highest percentage of any callback's own frame budget since the previous read.
    pub fn take_peak_callback_pct(&self) -> f32 {
        f32::from_bits(self.peak_callback_pct.swap(0, Ordering::Relaxed))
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

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn state(&self) -> HostState {
        if self.faulted.load(Ordering::Acquire) {
            HostState::Faulted
        } else {
            HostState::Running
        }
    }

    /// Why the pump is faulted. The cause is written before `faulted` is published, so a reader that sees `Faulted` sees it.
    pub fn fault_cause(&self) -> Option<FaultCause> {
        if self.faulted.load(Ordering::Acquire) {
            FaultCause::from_code(self.fault_cause.load(Ordering::Relaxed))
        } else {
            None
        }
    }

    /// Panics recorded inside the callback guard since the pump was built, including those the DAG scheduler caught.
    pub fn panic_count(&self) -> u64 {
        self.panic.count()
    }

    pub fn panic_location(&self) -> Option<PanicLocation> {
        self.panic.location()
    }

    /// The first 160 bytes of the message of the last recorded panic.
    pub fn panic_message(&self) -> String {
        self.panic.message()
    }

    /// What the panic hook does for a panic inside the callback guard; real-time safe.
    pub fn record_panic(&self, location: Option<&std::panic::Location<'_>>, message: &str) {
        self.panic.record(location, message);
    }

    pub(crate) fn panic_slot(&self) -> *const PanicSlot {
        &self.panic
    }

    /// Largest absolute left and right sample after clamping since the previous call, which resets both to zero.
    pub fn take_peaks(&self) -> [f32; 2] {
        [0, 1].map(|side| f32::from_bits(self.peak[side].swap(0, Ordering::Relaxed)))
    }

    /// Largest absolute left and right sample on the decoupled `CueBus` since the previous call, which resets both to zero.
    pub fn take_cue_peaks(&self) -> [f32; 2] {
        [0, 1].map(|side| f32::from_bits(self.cue_peak[side].swap(0, Ordering::Relaxed)))
    }

    pub(crate) fn raise_peaks(&self, peaks: [f32; 2]) {
        for (cell, peak) in self.peak.iter().zip(peaks) {
            cell.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
    }

    pub(crate) fn raise_cue_peaks(&self, peaks: [f32; 2]) {
        for (cell, peak) in self.cue_peak.iter().zip(peaks) {
            cell.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
    }
}

/// Bits a driver error callback reports with `Telemetry::report`.
pub enum DriverEvent {}

impl DriverEvent {
    pub const LOST: u32 = 1;
    pub const REBUILD: u32 = 1 << 1;
    pub const XRUN: u32 = 1 << 2;
    pub const REROUTED: u32 = 1 << 3;
    pub const OTHER: u32 = 1 << 4;
}

impl Telemetry {
    /// Merges `event` bits into the pending driver events; any thread may call it at any time.
    pub fn report(&self, event: u32) {
        if event & (DriverEvent::LOST | DriverEvent::REBUILD) != 0 {
            // A poll can take the event before the old stream has actually stopped.
            self.count_in.invalidate();
        }
        self.events.fetch_or(event, Ordering::Release);
    }

    /// Report from a driver sharing the output clock domain. Preserve the first known cutoff.
    pub fn report_at(&self, event: u32, now_ns: u64) {
        if event & (DriverEvent::LOST | DriverEvent::REBUILD) != 0 {
            self.count_in.invalidate();
            let _ = self.lost_ns_plus_one.compare_exchange(
                0,
                now_ns.saturating_add(1),
                Ordering::Release,
                Ordering::Relaxed,
            );
        }
        self.events.fetch_or(event, Ordering::Release);
    }

    /// Clock instant at which this output was lost or invalidated, if timestamped by the driver.
    pub fn output_lost_at_ns(&self) -> Option<u64> {
        self.lost_ns_plus_one.load(Ordering::Acquire).checked_sub(1)
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub(crate) fn take_events(&self) -> u32 {
        self.events.swap(0, Ordering::Acquire)
    }

    /// True until the callback publishes the result of a seek it has taken.
    pub fn seek_pending(&self) -> bool {
        self.seek_pending.load(Ordering::Acquire)
    }

    /// Transport requests the audio thread has taken from the queue.
    pub fn transport_requests(&self) -> u64 {
        self.transport_requests.load(Ordering::Acquire)
    }

    /// Requests absorbed by a later request of the same kind before they could act.
    pub fn transport_merged(&self) -> u64 {
        self.transport_merged.load(Ordering::Relaxed)
    }

    /// Times a merged set of requests was applied to the processor.
    pub fn transport_executed(&self) -> u64 {
        self.transport_executed.load(Ordering::Relaxed)
    }

    /// Frames whose output was multiplied by a de-click gain below the steady 1.0.
    pub fn ramped_frames(&self) -> u64 {
        self.ramped_frames.load(Ordering::Relaxed)
    }

    /// Hosted plugin fault events (timeout, bad state, or crash) caught and auto-bypassed.
    pub fn plugin_faults(&self) -> u64 {
        self.plugin_faults.load(Ordering::Relaxed)
    }

    /// Increments the hosted plugin fault counter; wait-free and safe on the audio thread.
    pub fn record_plugin_fault(&self) {
        self.plugin_faults.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_faulted_host_is_never_reported_as_playing() {
        let telemetry = Telemetry::new();
        telemetry.playing.store(true, Ordering::Relaxed);
        telemetry.faulted.store(true, Ordering::Release);
        assert_eq!(telemetry.state(), HostState::Faulted);
        assert!(!telemetry.is_playing());
    }
}
