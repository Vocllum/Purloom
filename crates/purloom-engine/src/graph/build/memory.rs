use std::mem::size_of;
use std::sync::atomic::{AtomicU32, AtomicU64};

use purloom_devices::{Dir, Domain, Event, ModuleDescription, Slope, MAX_MODULE_PORTS};

use super::super::params::{ParamBank, Slot};
use super::super::voices::{AllocLink, Region, VoiceSlot};
use super::super::EVENT_CAP_GLOBAL;
use super::{
    event_input_capacity, event_limit, GraphPlan, InPort, Link, Node, OutPort, PortInfo,
    PreparedGraph, Route, Source,
};
use crate::pdc_delay::PdcDelay;

const NODE_ARENA_BYTES: u64 = 12 << 10;

fn bytes<T>(count: usize) -> u64 {
    count as u64 * size_of::<T>() as u64
}

fn node_bytes(description: &ModuleDescription, voiced: bool) -> u64 {
    let ports = description.ports.iter().take(MAX_MODULE_PORTS);
    let arena = bytes::<Node>(1)
        + bytes::<InPort>(MAX_MODULE_PORTS)
        + bytes::<OutPort>(MAX_MODULE_PORTS)
        + bytes::<PortInfo>(ports.clone().count());
    let params = description.params.definitions().len();
    let events: usize = ports
        .filter(|port| port.domain == Domain::Event)
        .map(|port| {
            let limit = event_limit(voiced);
            if port.dir == Dir::In {
                event_input_capacity(limit)
            } else {
                limit
            }
        })
        .sum();
    arena.max(NODE_ARENA_BYTES)
        + bytes::<Slope>(params)
        + bytes::<(usize, usize)>(params)
        + bytes::<Event>(events)
}

fn map_entry_bytes(key: &str) -> u64 {
    2 * (bytes::<(u64, Box<str>, u32)>(1) + key.len() as u64)
}

impl PreparedGraph<'_> {
    pub(crate) fn estimated_runtime_bytes(&self) -> u64 {
        let mut total = bytes::<GraphPlan>(1)
            + bytes::<ParamBank>(1)
            + bytes::<Event>(EVENT_CAP_GLOBAL)
            + self.state_bytes;
        let mut slots = 0;
        for &index in &self.order {
            let description = &self.resolver.protos[index].def.description;
            let voiced = self.layout.region_of(index).is_some();
            total += self.layout.count(index) as u64 * node_bytes(description, voiced);
            total += bytes::<u32>(usize::from(voiced));
            let definitions = description.params.definitions();
            slots += definitions.len();
            let live = definitions.iter().filter(|def| def.is_live());
            total += live
                .map(|def| map_entry_bytes(def.id().as_str()))
                .sum::<u64>();
        }
        total += bytes::<Slot>(slots)
            + bytes::<AtomicU32>(slots)
            + bytes::<AtomicU64>(slots.div_ceil(64));
        total += self
            .graph
            .aliases
            .iter()
            .map(|(key, _)| map_entry_bytes(&key.key))
            .sum::<u64>();

        let voice_counts = self.layout.voice_counts();
        total +=
            bytes::<Region>(voice_counts.len()) + bytes::<VoiceSlot>(voice_counts.iter().sum());
        let event_wire_bytes = bytes::<Link>(1) + bytes::<AllocLink>(1) + bytes::<(u32, u16)>(2);
        let wire_bytes = event_wire_bytes.max(bytes::<Route>(1));
        for edge in &self.edges {
            let target = self.layout.region_of(edge.dst);
            let sources = match edge.src {
                Source::Node(from, _) if self.layout.region_of(from) != target => {
                    self.layout.count(from)
                }
                _ => 1,
            };
            total += (sources * self.layout.count(edge.dst)) as u64 * wire_bytes;
            if edge.pdc_delay > 0 {
                total = total.saturating_add(
                    (sources * self.layout.count(edge.dst)) as u64
                        * PdcDelay::estimate_bytes(edge.pdc_delay),
                );
            }
        }
        total = total.saturating_add(PdcDelay::estimate_bytes(self.root_in_align));
        total
    }
}
