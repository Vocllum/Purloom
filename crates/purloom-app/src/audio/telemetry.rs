use std::sync::atomic::{AtomicU64, Ordering};

use super::backend::BackendEvent;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallbackEventKind {
    Xrun = 1,
    DeadlineMiss = 2,
    LateCallback = 3,
    Overrun = 4,
    Lost = 5,
    Rebuild = 6,
    Rerouted = 7,
    RealtimeDenied = 8,
    DriverOther = 9,
    ParkedCallback = 10,
}

impl CallbackEventKind {
    const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::Xrun),
            2 => Some(Self::DeadlineMiss),
            3 => Some(Self::LateCallback),
            4 => Some(Self::Overrun),
            5 => Some(Self::Lost),
            6 => Some(Self::Rebuild),
            7 => Some(Self::Rerouted),
            8 => Some(Self::RealtimeDenied),
            9 => Some(Self::DriverOther),
            10 => Some(Self::ParkedCallback),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TelemetryEntry {
    pub seq: u64,
    pub time_ns: u64,
    pub kind: CallbackEventKind,
    pub value: u32,
}

const fn pack_payload(kind: CallbackEventKind, value: u32) -> u64 {
    ((kind as u64) << 32) | (value as u64)
}

const fn unpack_payload(packed: u64) -> Option<(CallbackEventKind, u32)> {
    let kind_raw = (packed >> 32) as u8;
    let Some(kind) = CallbackEventKind::from_u8(kind_raw) else {
        return None;
    };
    Some((kind, packed as u32))
}

/// Fixed-size, zero-allocation lock-free ringbuffer of recent callback/driver telemetry events.
pub(crate) struct AtomicTelemetryRing<const N: usize = 64> {
    write_seq: AtomicU64,
    slots_seq: [AtomicU64; N],
    slots_event_seq: [AtomicU64; N],
    slots_time: [AtomicU64; N],
    slots_payload: [AtomicU64; N],
}

impl<const N: usize> Default for AtomicTelemetryRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> AtomicTelemetryRing<N> {
    pub(crate) const fn new() -> Self {
        Self {
            write_seq: AtomicU64::new(0),
            slots_seq: [const { AtomicU64::new(0) }; N],
            slots_event_seq: [const { AtomicU64::new(0) }; N],
            slots_time: [const { AtomicU64::new(0) }; N],
            slots_payload: [const { AtomicU64::new(0) }; N],
        }
    }

    pub(crate) fn push(&self, time_ns: u64, kind: CallbackEventKind, value: u32) {
        if N == 0 {
            return;
        }
        let seq = self.write_seq.fetch_add(1, Ordering::Relaxed);
        let idx = (seq as usize) % N;
        let payload = pack_payload(kind, value);

        // Claim per-slot ownership via odd/even monotonic state transition without resetting to 0.
        let mut cur = self.slots_seq[idx].load(Ordering::Acquire);
        let mut spins = 0_u32;
        loop {
            if (cur & 1) == 1 {
                spins = spins.saturating_add(1);
                if spins < 32 {
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
                cur = self.slots_seq[idx].load(Ordering::Acquire);
                continue;
            }
            match self.slots_seq[idx].compare_exchange_weak(
                cur,
                cur.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.slots_event_seq[idx].store(seq, Ordering::Relaxed);
                    self.slots_time[idx].store(time_ns, Ordering::Relaxed);
                    self.slots_payload[idx].store(payload, Ordering::Relaxed);
                    self.slots_seq[idx].store(cur.wrapping_add(2), Ordering::Release);
                    break;
                }
                Err(observed) => {
                    cur = observed;
                }
            }
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<TelemetryEntry> {
        if N == 0 {
            return Vec::new();
        }
        let total = self.write_seq.load(Ordering::Acquire);
        let min_seq = total.saturating_sub(N as u64);
        let mut entries = Vec::with_capacity(N);
        for idx in 0..N {
            let tag1 = self.slots_seq[idx].load(Ordering::Acquire);
            if tag1 == 0 || (tag1 & 1) == 1 {
                continue;
            }
            let seq = self.slots_event_seq[idx].load(Ordering::Relaxed);
            let time_ns = self.slots_time[idx].load(Ordering::Relaxed);
            let packed = self.slots_payload[idx].load(Ordering::Relaxed);
            std::sync::atomic::fence(Ordering::Acquire);
            let tag2 = self.slots_seq[idx].load(Ordering::Relaxed);
            if tag1 != tag2 {
                continue;
            }
            if seq < min_seq || seq >= total {
                continue;
            }
            if let Some((kind, value)) = unpack_payload(packed) {
                entries.push(TelemetryEntry {
                    seq,
                    time_ns,
                    kind,
                    value,
                });
            }
        }
        entries.sort_unstable_by_key(|entry| entry.seq);
        entries
    }
}

/// Lock-free atomic callback and driver telemetry shared safely across audio/error/control threads.
#[derive(Default)]
pub(crate) struct CallbackTelemetry {
    driver_xrun_events: AtomicU64,
    driver_lost_events: AtomicU64,
    driver_rebuild_events: AtomicU64,
    driver_rerouted_events: AtomicU64,
    driver_other_events: AtomicU64,
    realtime_denied_events: AtomicU64,
    underruns: AtomicU64,
    overruns: AtomicU64,
    max_callback_ns_lifetime: AtomicU64,
    last_callback_ns: AtomicU64,
    parked_callbacks: AtomicU64,
    ring: AtomicTelemetryRing<64>,
}

impl CallbackTelemetry {
    pub(crate) const fn new() -> Self {
        Self {
            driver_xrun_events: AtomicU64::new(0),
            driver_lost_events: AtomicU64::new(0),
            driver_rebuild_events: AtomicU64::new(0),
            driver_rerouted_events: AtomicU64::new(0),
            driver_other_events: AtomicU64::new(0),
            realtime_denied_events: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            overruns: AtomicU64::new(0),
            max_callback_ns_lifetime: AtomicU64::new(0),
            last_callback_ns: AtomicU64::new(0),
            parked_callbacks: AtomicU64::new(0),
            ring: AtomicTelemetryRing::new(),
        }
    }

    pub(crate) fn record_backend_event(&self, event: BackendEvent, time_ns: u64) {
        let kind = match event {
            BackendEvent::Xrun => {
                self.driver_xrun_events.fetch_add(1, Ordering::Relaxed);
                self.underruns.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::Xrun
            }
            BackendEvent::Lost => {
                self.driver_lost_events.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::Lost
            }
            BackendEvent::Rebuild => {
                self.driver_rebuild_events.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::Rebuild
            }
            BackendEvent::Rerouted => {
                self.driver_rerouted_events.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::Rerouted
            }
            BackendEvent::RealtimeDenied => {
                self.realtime_denied_events.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::RealtimeDenied
            }
            BackendEvent::Other => {
                self.driver_other_events.fetch_add(1, Ordering::Relaxed);
                CallbackEventKind::DriverOther
            }
        };
        self.ring.push(time_ns, kind, 1);
    }

    pub(crate) fn observe_max_callback_ns(&self, ns: u64) {
        if ns > 0 {
            self.last_callback_ns.store(ns, Ordering::Relaxed);
            self.max_callback_ns_lifetime
                .fetch_max(ns, Ordering::Relaxed);
        }
    }

    pub(crate) fn fold_engine_metrics(
        &self,
        max_callback_ns: u64,
        deadline_misses_delta: u64,
        late_callbacks_delta: u64,
        time_ns: u64,
    ) {
        self.observe_max_callback_ns(max_callback_ns);
        if deadline_misses_delta > 0 {
            self.underruns
                .fetch_add(deadline_misses_delta, Ordering::Relaxed);
            self.ring.push(
                time_ns,
                CallbackEventKind::DeadlineMiss,
                u32::try_from(deadline_misses_delta).unwrap_or(u32::MAX),
            );
        }
        if late_callbacks_delta > 0 {
            self.underruns
                .fetch_add(late_callbacks_delta, Ordering::Relaxed);
            self.ring.push(
                time_ns,
                CallbackEventKind::LateCallback,
                u32::try_from(late_callbacks_delta).unwrap_or(u32::MAX),
            );
        }
    }

    #[allow(dead_code)]
    pub(crate) fn record_overrun(&self, frames: u32, time_ns: u64) {
        self.overruns.fetch_add(1, Ordering::Relaxed);
        self.ring.push(time_ns, CallbackEventKind::Overrun, frames);
    }

    #[allow(dead_code)]
    pub(crate) fn record_parked_callback(&self, time_ns: u64) {
        self.parked_callbacks.fetch_add(1, Ordering::Relaxed);
        self.overruns.fetch_add(1, Ordering::Relaxed);
        self.ring
            .push(time_ns, CallbackEventKind::ParkedCallback, 1);
    }

    pub(crate) fn driver_xrun_events(&self) -> u64 {
        self.driver_xrun_events.load(Ordering::Relaxed)
    }

    pub(crate) fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    pub(crate) fn overruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed)
    }

    pub(crate) fn max_callback_ns_lifetime(&self) -> u64 {
        self.max_callback_ns_lifetime.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub(crate) fn parked_callbacks(&self) -> u64 {
        self.parked_callbacks.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub(crate) fn recent_events(&self) -> Vec<TelemetryEntry> {
        self.ring.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;

    #[test]
    fn concurrent_xrun_bursts_record_exact_counts_lock_free() {
        let telemetry = Arc::new(CallbackTelemetry::new());
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let tel = Arc::clone(&telemetry);
                thread::spawn(move || {
                    for i in 0..25_u64 {
                        tel.record_backend_event(BackendEvent::Xrun, (t as u64) * 1000 + i);
                    }
                })
            })
            .collect();
        for handle in threads {
            handle.join().unwrap();
        }
        assert_eq!(telemetry.driver_xrun_events(), 100);
        assert_eq!(telemetry.underruns(), 100);
        let recent = telemetry.recent_events();
        assert_eq!(recent.len(), 64);
        assert!(recent.windows(2).all(|w| w[0].seq < w[1].seq));
        assert_eq!(recent.first().unwrap().seq, 36);
        assert_eq!(recent.last().unwrap().seq, 99);
    }

    #[test]
    fn lifetime_peak_and_overrun_counters_persist_and_fold_deltas() {
        let telemetry = CallbackTelemetry::new();
        telemetry.fold_engine_metrics(420_000, 2, 1, 100);
        telemetry.fold_engine_metrics(150_000, 0, 0, 200);
        telemetry.record_overrun(128, 300);
        telemetry.record_parked_callback(400);

        assert_eq!(telemetry.max_callback_ns_lifetime(), 420_000);
        assert_eq!(telemetry.underruns(), 3);
        assert_eq!(telemetry.overruns(), 2);
        assert_eq!(telemetry.parked_callbacks(), 1);
        let kinds: Vec<_> = telemetry
            .recent_events()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                CallbackEventKind::DeadlineMiss,
                CallbackEventKind::LateCallback,
                CallbackEventKind::Overrun,
                CallbackEventKind::ParkedCallback,
            ]
        );
    }

    #[test]
    fn concurrent_multi_writer_push_and_snapshot_produces_zero_torn_reads() {
        use std::sync::atomic::AtomicBool;

        const WRITERS: usize = 6;
        const PUSHES_PER_WRITER: u32 = 8_000;
        let ring = Arc::new(AtomicTelemetryRing::<64>::new());
        let done = Arc::new(AtomicBool::new(false));

        let kind_for = |tid: usize| -> CallbackEventKind {
            match tid % 4 {
                0 => CallbackEventKind::Xrun,
                1 => CallbackEventKind::DeadlineMiss,
                2 => CallbackEventKind::LateCallback,
                _ => CallbackEventKind::Overrun,
            }
        };

        let readers: Vec<_> = (0..2)
            .map(|_| {
                let ring = Arc::clone(&ring);
                let done = Arc::clone(&done);
                thread::spawn(move || {
                    let mut snapshots = 0_usize;
                    loop {
                        let entries = ring.snapshot();
                        assert!(
                            entries.windows(2).all(|w| w[0].seq < w[1].seq),
                            "snapshot sequences were not strictly increasing"
                        );
                        for entry in entries {
                            let tid = (entry.time_ns >> 32) as usize;
                            let ctr = (entry.time_ns & 0xFFFF_FFFF) as u32;
                            assert!(tid < WRITERS, "invalid writer tid in time_ns: {entry:?}");
                            assert_eq!(
                                entry.value >> 24,
                                tid as u32,
                                "torn read: tid mismatch between time_ns and value: {entry:?}"
                            );
                            assert_eq!(
                                entry.value & 0x00FF_FFFF,
                                ctr & 0x00FF_FFFF,
                                "torn read: counter mismatch between time_ns and value: {entry:?}"
                            );
                            assert_eq!(
                                entry.kind,
                                kind_for(tid),
                                "torn read: kind mismatch for tid {tid}: {entry:?}"
                            );
                        }
                        snapshots += 1;
                        if done.load(Ordering::Acquire) && snapshots >= 64 {
                            break;
                        }
                    }
                })
            })
            .collect();

        let writers: Vec<_> = (0..WRITERS)
            .map(|tid| {
                let ring = Arc::clone(&ring);
                thread::spawn(move || {
                    let kind = kind_for(tid);
                    for ctr in 0..PUSHES_PER_WRITER {
                        let time_ns = ((tid as u64) << 32) | u64::from(ctr);
                        let value = ((tid as u32) << 24) | (ctr & 0x00FF_FFFF);
                        ring.push(time_ns, kind, value);
                    }
                })
            })
            .collect();

        for w in writers {
            w.join().unwrap();
        }
        done.store(true, Ordering::Release);
        for r in readers {
            r.join().unwrap();
        }

        let final_entries = ring.snapshot();
        assert!(!final_entries.is_empty());
        assert!(final_entries.len() <= 64);
        assert!(final_entries.windows(2).all(|w| w[0].seq < w[1].seq));
    }
}
