use std::collections::{BTreeMap, BTreeSet, VecDeque};

use purloom_engine::{LiveHandle, PlanBus, RenderPlan};

pub(super) type Fixes = Vec<(u64, [f32; 2])>;

pub(crate) type SyncFn = Box<dyn FnOnce(&RenderPlan) -> Vec<(u64, [f32; 2])> + Send>;

pub struct Built {
    pub plan: RenderPlan,
    pub sync: Option<SyncFn>,
}

impl From<RenderPlan> for Built {
    fn from(plan: RenderPlan) -> Self {
        Self { plan, sync: None }
    }
}

pub(super) struct Accepted {
    pub(super) plan: RenderPlan,
    pub(super) banks: Banks,
    pub(super) fixes: Fixes,
}

impl Accepted {
    pub(super) fn of(built: Built) -> Self {
        let Built { plan, sync } = built;
        let fixes = sync.map_or_else(Vec::new, |sync| sync(&plan));
        let banks = Banks::new(&plan);
        Self { plan, banks, fixes }
    }
}

pub(super) struct Banks {
    buses: BTreeSet<u64>,
    handles: BTreeMap<u64, LiveHandle>,
    retiring: VecDeque<(u64, BTreeMap<u64, LiveHandle>)>,
    swaps: u64,
}

impl Banks {
    fn new(plan: &RenderPlan) -> Self {
        let handle = |bus: &PlanBus| Some((bus.id, bus.live.clone()?));
        Self {
            buses: plan.buses().iter().map(|bus| bus.id).collect(),
            handles: plan.buses().iter().filter_map(handle).collect(),
            retiring: VecDeque::new(),
            swaps: 0,
        }
    }

    pub(super) fn has_bus(&self, bus: u64) -> bool {
        self.buses.contains(&bus)
    }

    pub(super) fn set(&self, bus: u64, (device, key): (u64, &str), value: f32) -> bool {
        let replaced = self.retiring.iter().map(|(_, handles)| handles);
        let mut written = false;
        for (index, handles) in std::iter::once(&self.handles).chain(replaced).enumerate() {
            let Some(handle) = handles.get(&bus) else {
                continue;
            };
            if let Some(slot) = handle.map.slot(device, key) {
                handle.bank.set(slot, value);
                written |= index == 0;
            }
        }
        written
    }

    pub(super) fn replace(&mut self, next: Self, in_flight: usize) {
        self.swaps += 1;
        self.buses = next.buses;
        let old = std::mem::replace(&mut self.handles, next.handles);
        self.retiring.push_back((self.swaps, old));
        self.reap(in_flight);
    }

    pub(super) fn reap(&mut self, in_flight: usize) {
        let collected = self.swaps.saturating_sub(in_flight as u64);
        while self
            .retiring
            .front()
            .is_some_and(|(swap, _)| *swap <= collected)
        {
            self.retiring.pop_front();
        }
    }
}
