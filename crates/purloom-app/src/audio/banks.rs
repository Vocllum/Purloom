use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use purloom_engine::{BusMix, LauncherReport, LauncherState, LiveHandle, PlanBus, RenderPlan};

use super::diagnostics::PlanDiagnostics;

pub(super) type MixUpdates = Vec<(u64, BusMix)>;

pub(crate) type SyncFn = Box<dyn FnOnce(&RenderPlan) -> MixUpdates + Send>;

pub struct Built {
    pub plan: RenderPlan,
    pub pdc_latency_frames: u32,
    pub sync: Option<SyncFn>,
    pub(crate) diagnostics: Option<PlanDiagnostics>,
}

impl From<RenderPlan> for Built {
    fn from(plan: RenderPlan) -> Self {
        Self {
            plan,
            pdc_latency_frames: 0,
            sync: None,
            diagnostics: None,
        }
    }
}

pub(super) struct Accepted {
    pub(super) plan: RenderPlan,
    pub(super) pdc_latency_frames: u32,
    pub(super) banks: Banks,
    pub(super) fixes: MixUpdates,
    pub(super) diagnostics: Option<PlanDiagnostics>,
}

impl Accepted {
    pub(super) fn of(built: Built) -> Self {
        let Built {
            plan,
            pdc_latency_frames,
            sync,
            diagnostics,
        } = built;
        let fixes = sync.map_or_else(Vec::new, |sync| sync(&plan));
        let banks = Banks::new(&plan);
        Self {
            plan,
            pdc_latency_frames,
            banks,
            fixes,
            diagnostics,
        }
    }
}

fn points_of(bus: &PlanBus) -> Option<[bool; 2]> {
    let lanes = bus.lanes.as_ref()?;
    Some(
        lanes
            .tables
            .each_ref()
            .map(|table| table.as_ref().is_some_and(|table| !table.points.is_empty())),
    )
}

pub(super) struct Banks {
    buses: BTreeSet<u64>,
    note_inputs: BTreeSet<u64>,
    handles: BTreeMap<u64, LiveHandle>,
    lanes: BTreeMap<u64, [bool; 2]>,
    launcher: BTreeMap<u64, Arc<LauncherReport>>,
    retiring: VecDeque<(u64, BTreeMap<u64, LiveHandle>)>,
    sent: u64,
}

impl Banks {
    fn new(plan: &RenderPlan) -> Self {
        let handle = |bus: &PlanBus| Some((bus.id, bus.live.clone()?));
        let lanes = |bus: &PlanBus| Some((bus.id, points_of(bus)?));
        Self {
            buses: plan.buses().iter().map(|bus| bus.id).collect(),
            note_inputs: plan
                .buses()
                .iter()
                .filter(|bus| {
                    bus.graph
                        .as_ref()
                        .is_some_and(|graph| graph.accepts_notes())
                })
                .map(|bus| bus.id)
                .collect(),
            handles: plan.buses().iter().filter_map(handle).collect(),
            lanes: plan.buses().iter().filter_map(lanes).collect(),
            launcher: plan
                .buses()
                .iter()
                .filter_map(|bus| Some((bus.id, Arc::clone(bus.launcher_report()?))))
                .collect(),
            retiring: VecDeque::new(),
            sent: 0,
        }
    }

    pub(super) fn has_bus(&self, bus: u64) -> bool {
        self.buses.contains(&bus)
    }

    pub(super) fn launcher_state(&self, bus: u64) -> LauncherState {
        self.launcher
            .get(&bus)
            .map_or_else(LauncherState::default, |report| report.state())
    }

    pub(super) fn accepts_notes(&self, bus: u64) -> bool {
        self.note_inputs.contains(&bus)
    }

    pub(super) fn handle(&self, bus: u64) -> Option<&LiveHandle> {
        self.handles.get(&bus)
    }

    pub(super) fn axes(&self, bus: u64) -> [bool; 2] {
        self.lanes.get(&bus).copied().unwrap_or_default()
    }

    pub(super) fn has_lanes(&self, bus: u64) -> bool {
        self.axes(bus).contains(&true)
    }

    pub(super) fn set_axis(&mut self, bus: u64, axis: usize, points: bool) {
        if let Some(axes) = self.lanes.get_mut(&bus) {
            axes[axis] = points;
            if !axes.contains(&true) {
                self.lanes.remove(&bus);
            }
        }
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

    pub(super) fn sent(&mut self) -> u64 {
        self.sent += 1;
        self.sent
    }

    pub(super) fn landed(&self, in_flight: usize) -> u64 {
        self.sent.saturating_sub(in_flight as u64)
    }

    pub(super) fn replace(&mut self, next: Self, in_flight: usize) {
        let swap = self.sent();
        self.buses = next.buses;
        self.note_inputs = next.note_inputs;
        self.lanes = next.lanes;
        self.launcher = next.launcher;
        let old = std::mem::replace(&mut self.handles, next.handles);
        self.retiring.push_back((swap, old));
        self.reap(in_flight);
    }

    pub(super) fn reap(&mut self, in_flight: usize) {
        let landed = self.landed(in_flight);
        while self
            .retiring
            .front()
            .is_some_and(|(swap, _)| *swap <= landed)
        {
            self.retiring.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Banks {
        Banks {
            buses: BTreeSet::new(),
            note_inputs: BTreeSet::new(),
            handles: BTreeMap::new(),
            lanes: BTreeMap::new(),
            launcher: BTreeMap::new(),
            retiring: VecDeque::new(),
            sent: 0,
        }
    }

    #[test]
    fn a_replaced_set_is_dropped_when_its_swap_landed_whatever_swap_follows_it() {
        let mut banks = empty();
        banks.replace(empty(), 1);
        assert_eq!(banks.retiring.len(), 1);
        banks.sent();
        banks.reap(1);
        assert!(banks.retiring.is_empty());
    }

    #[test]
    fn a_replaced_set_stays_while_a_swap_before_it_or_its_own_is_in_flight() {
        let mut banks = empty();
        banks.sent();
        banks.replace(empty(), 2);
        banks.reap(1);
        assert_eq!(banks.retiring.len(), 1);
        banks.reap(0);
        assert!(banks.retiring.is_empty());
    }
}
