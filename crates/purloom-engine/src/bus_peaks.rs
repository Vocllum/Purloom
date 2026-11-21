use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

const READY: usize = 4;
const INITIAL_BACK: usize = 0;
const INITIAL_MIDDLE: usize = 1;
const INITIAL_FRONT: usize = 2;

#[derive(Debug)]
struct Row {
    id: u64,
    frames: [AtomicU64; 3],
}

#[derive(Debug)]
struct Shared {
    rows: Box<[Row]>,
    middle: AtomicUsize,
}

#[derive(Debug)]
pub(crate) struct BusPeakWriter {
    shared: Arc<Shared>,
    back: usize,
}

pub(crate) struct BusPeakReader {
    shared: Arc<Shared>,
    front: Cell<Option<usize>>,
}

impl BusPeakWriter {
    pub(crate) fn new(ids: impl Iterator<Item = u64>) -> Self {
        let rows = ids
            .map(|id| Row {
                id,
                frames: Default::default(),
            })
            .collect();
        Self {
            shared: Arc::new(Shared {
                rows,
                middle: AtomicUsize::new(INITIAL_MIDDLE),
            }),
            back: INITIAL_BACK,
        }
    }

    pub(crate) fn reader(&self) -> BusPeakReader {
        BusPeakReader {
            shared: Arc::clone(&self.shared),
            front: Cell::new(None),
        }
    }

    pub(crate) fn publish(&mut self, peaks: impl Iterator<Item = [f32; 2]>) {
        // Real-time: a fixed pass over the plan and one atomic exchange, independent of the reader.
        for (row, [left, right]) in self.shared.rows.iter().zip(peaks) {
            let packed = (u64::from(left.to_bits()) << 32) | u64::from(right.to_bits());
            row.frames[self.back].store(packed, Ordering::Relaxed);
        }
        self.back = self.shared.middle.swap(self.back | READY, Ordering::AcqRel) & !READY;
    }
}

impl BusPeakReader {
    pub(crate) fn read(&self, mut visit: impl FnMut(u64, [f32; 2])) {
        if self.shared.middle.load(Ordering::Acquire) & READY != 0 {
            let previous = self.front.get().unwrap_or(INITIAL_FRONT);
            let newest = self.shared.middle.swap(previous, Ordering::AcqRel);
            self.front.set(Some(newest & !READY));
        }
        let Some(front) = self.front.get() else {
            return;
        };
        for row in &self.shared.rows {
            let packed = row.frames[front].load(Ordering::Relaxed);
            let peaks = [
                f32::from_bits((packed >> 32) as u32),
                f32::from_bits(packed as u32),
            ];
            visit(row.id, peaks);
        }
    }
}
