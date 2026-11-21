use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::sync::Arc;

use purloom_core::{Project, TrackId};
use purloom_engine::{
    audible_errors, compile_events_within, compile_lanes, Diagnostic, DiagnosticKind, GraphDiag,
    LanePlan, LaneTable, Subject,
};

use super::source::Published;
use crate::audio::{lock, TableFn, TableJob, TableKey, TableSwap};
use crate::export::describe;

pub(super) const EVENT_LIMIT: usize = 4_000_000;

fn cut_diagnostic(project: &Project, bus: u64) -> Option<String> {
    let kind = DiagnosticKind::Graph(GraphDiag::TooLarge("events"));
    let diagnostics = [Diagnostic::new(Subject::Track(TrackId(bus)), kind)];
    audible_errors(project, &diagnostics)
        .into_iter()
        .next()
        .map(|diagnostic| describe(project, diagnostic))
}

fn lane_of(plan: &mut LanePlan, key: &TableKey) -> Option<LaneTable> {
    let table = match key {
        TableKey::Param { slot, .. } => {
            let at = plan.params.iter().position(|(found, _)| found == slot)?;
            plan.params.swap_remove(at).1
        }
        TableKey::Gain(_) => plan.bus[0].take()?,
        TableKey::Pan(_) => plan.bus[1].take()?,
        TableKey::Events(_) => return None,
    };
    (!table.points.is_empty()).then_some(table)
}

fn build(published: &Published, limit: usize, job: TableJob) -> Option<Vec<TableSwap>> {
    let project = Arc::clone(&lock(published));
    let rates = project.tempo_map().at_rate(job.rate).ok()?;
    let mut lanes: BTreeMap<u64, LanePlan> = BTreeMap::new();
    let mut swaps = Vec::with_capacity(job.keys.len());
    for key in job.keys {
        let bus = key.bus();
        if let TableKey::Events(_) = key {
            let (table, cut) = compile_events_within(&project, &rates, TrackId(bus), limit);
            let diagnostic = if cut {
                cut_diagnostic(&project, bus)
            } else {
                None
            };
            swaps.push(TableSwap::Events {
                bus,
                table,
                diagnostic,
            });
            continue;
        }
        let plan = match lanes.entry(bus) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(free) => {
                let handle = job.handles.get(&bus)?;
                free.insert(compile_lanes(&project, &rates, TrackId(bus), handle))
            }
        };
        let table = lane_of(plan, &key);
        swaps.push(TableSwap::Lanes { key, table });
    }
    Some(swaps)
}

pub(super) fn table_builder(published: Published, limit: usize) -> TableFn {
    Box::new(move |job| build(&published, limit, job))
}
