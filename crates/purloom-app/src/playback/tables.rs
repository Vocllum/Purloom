use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::sync::Arc;

use purloom_core::{Project, TrackId};
use purloom_engine::{
    audible_errors, compile_events_within, compile_lanes, Diagnostic, DiagnosticKind, GraphDiag,
    LanePlan, LaneTable, Subject,
};

use super::source::{lock, Published, Reported};
use crate::audio::{TableFn, TableJob, TableKey, TableSwap};
use crate::export::describe;

pub(super) const EVENT_LIMIT: usize = 4_000_000;
const LISTED: usize = 7;

fn report_cut(reported: &Reported, project: &Project, bus: u64) {
    let kind = DiagnosticKind::Graph(GraphDiag::TooLarge("events"));
    let diagnostics = [Diagnostic::new(Subject::Track(TrackId(bus)), kind)];
    let mut lines = lock(reported);
    for diagnostic in audible_errors(project, &diagnostics) {
        let line = describe(project, diagnostic);
        if !lines.contains(&line) && lines.len() <= LISTED {
            lines.push(line);
            lines.sort();
        }
    }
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

fn build(
    (published, reported): (&Published, &Reported),
    limit: usize,
    job: TableJob,
) -> Option<Vec<TableSwap>> {
    let project = Arc::clone(&lock(published));
    let rates = project.tempo_map().at_rate(job.rate).ok()?;
    let mut lanes: BTreeMap<u64, LanePlan> = BTreeMap::new();
    let mut swaps = Vec::with_capacity(job.keys.len());
    for key in job.keys {
        let bus = key.bus();
        if let TableKey::Events(_) = key {
            let (table, cut) = compile_events_within(&project, &rates, TrackId(bus), limit);
            if cut {
                report_cut(reported, &project, bus);
            }
            swaps.push(TableSwap::Events { bus, table });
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

pub(super) fn table_builder(published: Published, reported: Reported, limit: usize) -> TableFn {
    Box::new(move |job| build((&published, &reported), limit, job))
}
