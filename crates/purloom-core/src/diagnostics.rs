use std::sync::atomic::{AtomicU64, Ordering};

use crate::index::Work;

#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexStats {
    pub inserts: u64,
    pub removes: u64,
    pub rebuilds: u64,
    pub rotations: u64,
    pub steps: u64,
    pub queries: u64,
    pub visits: u64,
}

impl IndexStats {
    pub fn since(self, earlier: Self) -> Self {
        Self {
            inserts: self.inserts - earlier.inserts,
            removes: self.removes - earlier.removes,
            rebuilds: self.rebuilds - earlier.rebuilds,
            rotations: self.rotations - earlier.rotations,
            steps: self.steps - earlier.steps,
            queries: self.queries - earlier.queries,
            visits: self.visits - earlier.visits,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Counters {
    inserts: AtomicU64,
    removes: AtomicU64,
    rebuilds: AtomicU64,
    rotations: AtomicU64,
    steps: AtomicU64,
    queries: AtomicU64,
    visits: AtomicU64,
}

fn add(counter: &AtomicU64, amount: u64) {
    counter.fetch_add(amount, Ordering::Relaxed);
}

impl Counters {
    pub(crate) fn inserted(&self, work: Work) {
        add(&self.inserts, 1);
        self.worked(work);
    }

    pub(crate) fn removed(&self, work: Work) {
        add(&self.removes, 1);
        self.worked(work);
    }

    pub(crate) fn rebuilt(&self) {
        add(&self.rebuilds, 1);
    }

    pub(crate) fn queried(&self, work: Work) {
        add(&self.queries, 1);
        add(&self.visits, work.steps);
    }

    pub(crate) fn snapshot(&self) -> IndexStats {
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        IndexStats {
            inserts: load(&self.inserts),
            removes: load(&self.removes),
            rebuilds: load(&self.rebuilds),
            rotations: load(&self.rotations),
            steps: load(&self.steps),
            queries: load(&self.queries),
            visits: load(&self.visits),
        }
    }

    fn worked(&self, work: Work) {
        add(&self.steps, work.steps);
        add(&self.rotations, work.rotations);
    }
}
