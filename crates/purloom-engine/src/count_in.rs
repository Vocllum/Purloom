use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use crate::{ClickMix, ClickRoute, CueMix, MetronomeSynth, OutputAnchor};

const INVALIDATED: u64 = 1 << 63;
const STARTED: u64 = 1 << 62;
const CANCELLED: u64 = 1 << 61;
const IDS: u64 = CANCELLED - 1;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// One recording attempt, at the tempo and meter of its entry marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountInSpec {
    id: u64,
    milli_bpm: u32,
    numerator: u8,
    denominator: u8,
    beats: u64,
}

impl CountInSpec {
    pub fn new(bars: u8, milli_bpm: u32, numerator: u8, denominator: u8) -> Option<Self> {
        if !(1..=8).contains(&bars)
            || !(10_000..=999_000).contains(&milli_bpm)
            || numerator == 0
            || !matches!(denominator, 1 | 2 | 4 | 8 | 16 | 32)
        {
            return None;
        }
        let id = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n <= IDS).then_some(n + 1)
            })
            .ok()?;
        Some(Self {
            id,
            milli_bpm,
            numerator,
            denominator,
            beats: u64::from(bars) * u64::from(numerator),
        })
    }

    pub fn id(self) -> u64 {
        self.id
    }

    fn frame(self, beat: u64, rate: u32) -> u64 {
        // DSP: absolute beat boundaries, not a sum of truncated beat lengths.
        beat * u64::from(rate) * 240_000 / (u64::from(self.milli_bpm) * u64::from(self.denominator))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountInProgress {
    /// DAC time through which the output has actually rendered the pre-roll.
    pub heartbeat_ns: u64,
    /// First music sample at the DAC clock, with the project frame already adjusted for PDC.
    pub start: Option<OutputAnchor>,
    pub cancelled: bool,
}

#[derive(Debug, Default)]
pub(crate) struct CountInClock {
    // Attempt id and outcome must change together: a driver loss or an explicit cancellation
    // can race the callback which hands off the first song buffer.
    gate: AtomicU64,
    cancelled_through: AtomicU64,
    heartbeat: AtomicU64,
    frame: AtomicI64,
    time: AtomicU64,
}

impl CountInClock {
    pub(crate) fn cancel(&self, id: u64) {
        if id != 0 && id < NEXT_ID.load(Ordering::Relaxed) {
            self.cancelled_through.fetch_max(id, Ordering::Release);
            let _ =
                self.gate
                    .compare_exchange(id, id | CANCELLED, Ordering::SeqCst, Ordering::SeqCst);
        }
    }

    pub(crate) fn invalidate(&self) {
        self.gate.fetch_or(INVALIDATED, Ordering::SeqCst);
    }

    pub(crate) fn invalidated(&self) -> bool {
        self.gate.load(Ordering::SeqCst) & INVALIDATED != 0
    }

    pub(crate) fn cancelled(&self, id: u64) -> bool {
        self.invalidated() || self.cancelled_through.load(Ordering::Acquire) >= id
    }

    // RT: one callback writer. A nonzero id is never reused; the start pair is written once.
    pub(crate) fn begin(&self, id: u64) {
        self.gate.fetch_and(INVALIDATED, Ordering::SeqCst);
        self.heartbeat.store(0, Ordering::SeqCst);
        self.gate.fetch_or(id, Ordering::SeqCst);
    }

    pub(crate) fn read(&self, id: u64, faulted: bool) -> Option<CountInProgress> {
        let gate = self.gate.load(Ordering::SeqCst);
        if id == 0 || gate & IDS != id {
            return None;
        }
        let cancelled = faulted || gate & (CANCELLED | INVALIDATED) != 0;
        let start = (gate & STARTED != 0).then(|| OutputAnchor {
            frame: self.frame.load(Ordering::SeqCst),
            time_ns: self.time.load(Ordering::SeqCst),
        });
        let heartbeat_ns = self.heartbeat.load(Ordering::SeqCst);
        let cancelled = start.is_none() && cancelled;
        if heartbeat_ns == 0 && !cancelled && start.is_none() {
            return None;
        }
        (self.gate.load(Ordering::SeqCst) & IDS == id).then_some(CountInProgress {
            heartbeat_ns,
            start,
            cancelled,
        })
    }
}

pub(crate) fn audible(click: ClickMix, cue: CueMix, channels: usize) -> bool {
    let pair = usize::from(cue.output_pair.unwrap_or(0));
    click.gain > 0.0
        && (click.route != ClickRoute::Cue
            || (cue.clamped_gain() > 0.0 && (pair == 0 || (pair + 1) * 2 <= channels)))
}

pub(crate) enum Handoff {
    Pending,
    Complete,
    Cancelled,
}

pub(crate) struct CountIn {
    spec: CountInSpec,
    pub(crate) marker: i64,
    rate: u32,
    latency: u32,
    duration: u64,
    elapsed: u64,
    next: u64,
    voice: MetronomeSynth,
    // The graph runs Q frames ahead of the DAC. Its first timestamp is provisional until audible.
    entry_ns: u64,
    pub(crate) started: bool,
}

impl CountIn {
    pub(crate) fn new(spec: CountInSpec, marker: i64, rate: u32, latency: u32) -> Self {
        Self {
            spec,
            marker,
            rate,
            latency,
            duration: spec.frame(spec.beats, rate),
            elapsed: 0,
            next: 0,
            voice: MetronomeSynth::new(rate),
            entry_ns: 0,
            started: false,
        }
    }

    pub(crate) fn id(&self) -> u64 {
        self.spec.id
    }

    pub(crate) fn prepare(&mut self, latency: u32, gain: f32) -> bool {
        self.voice.set_gain(gain);
        self.latency == latency
    }

    pub(crate) fn prefix(&self, frames: usize) -> usize {
        self.duration
            .saturating_sub(self.elapsed)
            .min(frames as u64) as usize
    }

    // RT: the pre-roll and the song share the same physical delay, not the same click state.
    pub(crate) fn mix(&mut self, stereo: &mut [f32]) {
        let mut at = self.elapsed;
        self.elapsed += (stereo.len() / 2) as u64;
        let end = self.elapsed.min(self.duration + u64::from(self.latency));
        let mut rest = stereo;
        while at < end {
            let beat = self.spec.frame(self.next, self.rate) + u64::from(self.latency);
            if beat == at {
                self.voice
                    .trigger_click(self.next % u64::from(self.spec.numerator) == 0);
                self.next += 1;
                continue;
            }
            let until = beat.min(end);
            let (part, tail) = rest.split_at_mut((until - at) as usize * 2);
            if self.voice.is_click_active() {
                self.voice.mix_click_tail(part);
            }
            rest = tail;
            at = until;
        }
    }

    /// Called once per complete device callback, not once per staging buffer.
    pub(crate) fn publish(&mut self, clock: &CountInClock, dac_ns: u64, frames: u64) -> Handoff {
        let before = self.elapsed - frames;
        let time = |offset: u64| {
            dac_ns.saturating_add(offset.saturating_mul(1_000_000_000) / u64::from(self.rate))
        };
        let id = self.id();
        if clock.cancelled(id) {
            clock.cancel(id);
            return Handoff::Cancelled;
        }
        if before <= self.duration && self.started {
            self.entry_ns = time(self.duration - before);
        }
        let audible = self.duration + u64::from(self.latency);
        let complete = self.elapsed > audible;
        if complete {
            clock
                .frame
                .store(self.marker - i64::from(self.latency), Ordering::SeqCst);
            clock.time.store(self.entry_ns, Ordering::SeqCst);
            if clock
                .gate
                .compare_exchange(id, id | STARTED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return Handoff::Cancelled;
            }
        }
        if before < audible {
            clock
                .heartbeat
                .store(time((audible - before).min(frames)), Ordering::SeqCst);
        }
        if complete {
            Handoff::Complete
        } else {
            Handoff::Pending
        }
    }
}
