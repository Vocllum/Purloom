use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_engine::{EngineError, EventTable, LaneSlot, LaneTable, LiveHandle};

use super::super::diagnostics::{publish_table_cut, Reported};
use super::worker::Job;
use super::{Banks, Host, Session, SessionCounters, SessionState};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TableKey {
    Events(u64),
    Param {
        bus: u64,
        slot: u32,
        device: u64,
        key: String,
    },
    Gain(u64),
    Pan(u64),
}

impl TableKey {
    pub(crate) fn bus(&self) -> u64 {
        match self {
            Self::Events(bus) | Self::Gain(bus) | Self::Pan(bus) | Self::Param { bus, .. } => *bus,
        }
    }

    fn axis(&self) -> Option<usize> {
        match self {
            Self::Gain(_) => Some(0),
            Self::Pan(_) => Some(1),
            Self::Events(_) | Self::Param { .. } => None,
        }
    }

    pub(crate) fn lane_slot(&self) -> Option<LaneSlot> {
        match self {
            Self::Events(_) => None,
            Self::Param { slot, .. } => Some(LaneSlot::Param(*slot)),
            Self::Gain(_) => Some(LaneSlot::Gain),
            Self::Pan(_) => Some(LaneSlot::Pan),
        }
    }
}

pub(crate) struct TableJob {
    pub(crate) generation: u64,
    pub(crate) rate: u32,
    pub(crate) keys: Vec<TableKey>,
    pub(crate) handles: BTreeMap<u64, LiveHandle>,
}

pub(crate) enum TableSwap {
    Events {
        bus: u64,
        table: EventTable,
        diagnostic: Option<String>,
    },
    Lanes {
        key: TableKey,
        table: Option<LaneTable>,
    },
}

impl TableSwap {
    fn installs(&self) -> bool {
        match self {
            Self::Events { .. } => true,
            Self::Lanes { table, .. } => table.is_some(),
        }
    }
}

pub(crate) struct TableDone {
    pub(crate) generation: u64,
    pub(crate) rate: u32,
    pub(crate) swaps: Option<Vec<TableSwap>>,
}

pub(crate) type TableFn = Box<dyn FnMut(TableJob) -> Option<Vec<TableSwap>> + Send>;

pub(crate) struct TableConfig {
    pub(crate) build: TableFn,
    pub(crate) reported: Reported,
    pub(crate) throttle_ns: u64,
}

struct Removal {
    swap: u64,
    bus: u64,
    device: u64,
    key: String,
}

#[derive(Default)]
pub(super) struct Tables {
    reported: Option<Reported>,
    generation: u64,
    throttle_ns: u64,
    pending: BTreeSet<TableKey>,
    last_send: Option<u64>,
    outstanding: usize,
    removals: Vec<Removal>,
    recompile: bool,
}

impl Tables {
    pub(super) fn new(config: Option<&TableConfig>) -> Self {
        Self {
            reported: config.map(|config| Arc::clone(&config.reported)),
            throttle_ns: config.map_or(0, |config| config.throttle_ns),
            ..Self::default()
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.outstanding > 0 || !self.pending.is_empty() || !self.removals.is_empty()
    }

    pub(super) fn discard(&mut self, counters: &mut SessionCounters) {
        if !self.pending.is_empty() {
            counters.table_dropped += 1;
            self.pending.clear();
        }
    }

    pub(super) fn reset(&mut self) {
        self.pending.clear();
        self.removals.clear();
        self.recompile = false;
    }

    fn due(&self, now: u64) -> bool {
        let spaced = |at: u64| now.saturating_sub(at) >= self.throttle_ns;
        self.last_send.is_none_or(spaced)
    }
}

fn keeps_lane_storage(held: [bool; 2], removed: [bool; 2], installed: [bool; 2]) -> bool {
    !installed.contains(&true) || (0..2).any(|axis| held[axis] && !removed[axis])
}

fn lanes_hold(banks: &Banks, swaps: &[TableSwap]) -> bool {
    let mut edits: BTreeMap<u64, [[bool; 2]; 2]> = BTreeMap::new();
    for swap in swaps {
        if let TableSwap::Lanes { key, table } = swap {
            if let Some(axis) = key.axis() {
                let kind = usize::from(table.is_some());
                edits.entry(key.bus()).or_default()[kind][axis] = true;
            }
        }
    }
    edits
        .into_iter()
        .all(|(bus, [removed, installed])| keeps_lane_storage(banks.axes(bus), removed, installed))
}

fn send_lane(
    (host, counters, tables): (&mut Host, &mut SessionCounters, &mut Tables),
    key: TableKey,
    table: Option<LaneTable>,
) -> Result<(), EngineError> {
    let (bus, Some(slot)) = (key.bus(), key.lane_slot()) else {
        return Ok(());
    };
    let (axis, installs) = (key.axis(), table.is_some());
    if axis.is_some() && !installs && !host.banks.has_lanes(bus) {
        return Ok(());
    }
    host.control.swap_lanes(bus, slot, table)?;
    let swap = host.banks.sent();
    counters.lane_swaps += 1;
    if let Some(axis) = axis {
        host.banks.set_axis(bus, axis, installs);
    }
    if let (TableKey::Param { device, key, .. }, false) = (key, installs) {
        tables.removals.push(Removal {
            swap,
            bus,
            device,
            key,
        });
    }
    Ok(())
}

impl Session {
    pub(crate) fn tables_open(&self) -> bool {
        self.tables.reported.is_some()
            && self.state() == SessionState::Running
            && self.building.is_none()
            && self.version == self.answered
            && self.refused_swap.is_none()
            && self.host.is_some()
    }

    pub(crate) fn has_graph(&self, bus: u64) -> bool {
        let handle = self.host.as_ref().and_then(|host| host.banks.handle(bus));
        handle.is_some()
    }

    pub(crate) fn param_slot(&self, bus: u64, device: u64, key: &str) -> Option<u32> {
        self.host.as_ref()?.banks.handle(bus)?.map.slot(device, key)
    }

    pub(crate) fn swap_limit(&self) -> usize {
        self.host.as_ref().map_or(0, |host| host.swap_limit)
    }

    pub(crate) fn has_lanes(&self, bus: u64) -> bool {
        self.host
            .as_ref()
            .is_some_and(|host| host.banks.has_lanes(bus))
    }

    pub(crate) fn discard_tables(&mut self) {
        self.tables.discard(&mut self.counters);
    }

    pub(crate) fn invalidate_tables(&mut self) {
        self.tables.generation += 1;
        self.discard_tables();
    }

    pub(crate) fn want_tables(&mut self, keys: Vec<TableKey>) {
        self.tables.pending.extend(keys);
        self.send_tables();
    }

    pub(crate) fn take_landed(&mut self) -> Vec<(u64, u64, String)> {
        let Some(host) = self.host.as_ref() else {
            self.tables.removals.clear();
            return Vec::new();
        };
        let landed = host.banks.landed(host.control.plans_in_flight());
        let removals = std::mem::take(&mut self.tables.removals);
        let (done, waiting): (Vec<_>, Vec<_>) = removals
            .into_iter()
            .partition(|removal| removal.swap <= landed);
        self.tables.removals = waiting;
        let leaf = |removal: Removal| (removal.bus, removal.device, removal.key);
        done.into_iter().map(leaf).collect()
    }

    pub(crate) fn take_recompile(&mut self) -> bool {
        std::mem::take(&mut self.tables.recompile)
    }

    pub(super) fn send_tables(&mut self) {
        if self.tables.pending.is_empty() {
            return;
        }
        if !self.tables_open() {
            self.tables.discard(&mut self.counters);
            return;
        }
        let now = self.clock.now_ns();
        let Some(host) = self.host.as_ref().filter(|_| self.tables.due(now)) else {
            return;
        };
        let keys: Vec<TableKey> = std::mem::take(&mut self.tables.pending)
            .into_iter()
            .collect();
        let lane_buses = keys.iter().filter(|key| key.lane_slot().is_some());
        let handles = lane_buses
            .filter_map(|key| Some((key.bus(), host.banks.handle(key.bus())?.clone())))
            .collect();
        let job = TableJob {
            generation: self.tables.generation,
            rate: host.choice.rate,
            keys,
            handles,
        };
        let requests = self
            .worker
            .as_ref()
            .and_then(|worker| worker.requests.as_ref());
        if requests.is_some_and(|requests| requests.send(Job::Tables(job)).is_ok()) {
            self.counters.table_requests += 1;
            self.tables.outstanding += 1;
            self.tables.last_send = Some(now);
        } else {
            self.fail("the compile thread has stopped".to_owned());
        }
    }

    pub(super) fn tables_done(&mut self, done: TableDone) {
        self.tables.outstanding = self.tables.outstanding.saturating_sub(1);
        let rate = self.host.as_ref().map(|host| host.choice.rate);
        let current = done.generation == self.tables.generation
            && self.state() == SessionState::Running
            && rate == Some(done.rate);
        if !current {
            self.counters.table_dropped += 1;
            return;
        }
        let Some(mut swaps) = done.swaps else {
            return self.refuse_tables();
        };
        if !self.fits(&swaps) {
            self.counters.refused_swaps += 1;
            self.tables.recompile = true;
            return;
        }
        swaps.sort_by_key(TableSwap::installs);
        for swap in swaps {
            if let Err(error) = self.apply_table(swap) {
                if !matches!(error, EngineError::PlanBacklog | EngineError::QueueFull) {
                    self.note(format!("cannot swap the table: {error}"));
                }
                return self.refuse_tables();
            }
        }
    }

    fn fits(&self, swaps: &[TableSwap]) -> bool {
        self.host.as_ref().is_some_and(|host| {
            let free = host
                .swap_limit
                .saturating_sub(host.control.plans_in_flight());
            swaps.len() <= free && lanes_hold(&host.banks, swaps)
        })
    }

    fn apply_table(&mut self, swap: TableSwap) -> Result<(), EngineError> {
        let Self {
            host,
            counters,
            tables,
            ..
        } = self;
        let Some(host) = host.as_mut() else {
            return Ok(());
        };
        match swap {
            TableSwap::Events {
                bus,
                table,
                diagnostic,
            } => {
                host.control.swap_events(bus, table)?;
                host.banks.sent();
                counters.event_swaps += 1;
                if let Some((reported, line)) = tables.reported.as_ref().zip(diagnostic) {
                    publish_table_cut(reported, line);
                }
                Ok(())
            }
            TableSwap::Lanes { key, table } => send_lane((host, counters, tables), key, table),
        }
    }

    fn refuse_tables(&mut self) {
        self.counters.refused_swaps += 1;
        if let Some(host) = self.host.as_ref() {
            self.refused_swap = Some(host.telemetry.callbacks());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::keeps_lane_storage;

    const T: bool = true;
    const F: bool = false;

    #[test]
    fn a_lane_install_needs_lane_storage_after_removals() {
        let cases = [
            ([T, T], [T, F], [F, F], true),
            ([T, T], [T, F], [T, F], true),
            ([T, T], [T, T], [F, F], true),
            ([T, F], [T, F], [F, T], false),
            ([T, F], [F, F], [T, F], true),
            ([F, F], [F, F], [T, F], false),
            ([F, F], [T, F], [F, F], true),
            ([T, F], [F, T], [T, F], true),
            ([T, T], [F, F], [T, T], true),
            ([T, F], [T, F], [F, F], true),
        ];
        for (held, removed, installed, wanted) in cases {
            let got = keeps_lane_storage(held, removed, installed);
            assert_eq!(got, wanted, "{held:?} {removed:?} {installed:?}");
        }
    }
}
