use crate::plan::{EventTable, PlanNoteEvent};
use purloom_devices::EventKind;

pub(crate) struct EventSwap {
    pub table: EventTable,
    pub notes: HostedNotes,
}

impl EventSwap {
    pub fn new(table: EventTable) -> Self {
        Self {
            notes: HostedNotes::new(&table),
            table,
        }
    }
}

#[derive(Default)]
pub(crate) struct HostedNotes {
    gates: Box<[Interval]>,
}

struct Interval {
    attack: u32,
    off: i64,
    latest: i64,
}

impl HostedNotes {
    pub fn new(table: &EventTable) -> Self {
        let mut gates: Vec<_> = table
            .events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.kind == EventKind::NoteOn)
            .filter_map(|(index, event)| {
                let off = table.off_at_or_after(event.note, event.frame.saturating_add(1))?;
                Some(Interval {
                    attack: index as u32,
                    off,
                    latest: off,
                })
            })
            .collect();
        index_ends(&mut gates);
        Self {
            gates: gates.into_boxed_slice(),
        }
    }

    pub fn preroll_start(&self, table: &EventTable, frame: i64) -> i64 {
        let mut start = frame;
        self.held_before(table, frame, |event| {
            start = event.frame;
            false
        });
        start
    }

    // Real-time: balanced intervals skip completed subtrees, and the host caps the number of visits.
    pub fn held_before(
        &self,
        table: &EventTable,
        frame: i64,
        mut emit: impl FnMut(&PlanNoteEvent) -> bool,
    ) {
        if frame > 0 {
            visit(&self.gates, table, frame, &mut emit);
        }
    }
}

fn index_ends(gates: &mut [Interval]) -> i64 {
    if gates.is_empty() {
        return 0;
    }
    let mid = gates.len() / 2;
    let (left, rest) = gates.split_at_mut(mid);
    let (node, right) = rest.split_first_mut().unwrap();
    node.latest = node.off.max(index_ends(left)).max(index_ends(right));
    node.latest
}

fn visit(
    nodes: &[Interval],
    table: &EventTable,
    at: i64,
    emit: &mut impl FnMut(&PlanNoteEvent) -> bool,
) -> bool {
    let mid = nodes.len() / 2;
    let Some(node) = nodes.get(mid) else {
        return true;
    };
    if node.latest <= at {
        return true;
    }
    if !visit(&nodes[..mid], table, at, emit) {
        return false;
    }
    let Some(event) = table.events.get(node.attack as usize) else {
        return false;
    };
    if event.frame >= at {
        return true;
    }
    if node.off > at && !emit(event) {
        return false;
    }
    visit(&nodes[mid + 1..], table, at, emit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_take_note_seek_never_chases_the_gap_or_duplicates_a_later_attack() {
        let events = [
            (10, EventKind::NoteOn),
            (30, EventKind::NoteOff),
            (50, EventKind::NoteOn),
            (80, EventKind::NoteOff),
            (90, EventKind::NoteOn),
            (100, EventKind::NoteOff),
        ]
        .map(|(frame, kind)| PlanNoteEvent {
            frame,
            kind,
            note: 17,
            key: 60,
            velocity: if kind == EventKind::NoteOn { 1.0 } else { 0.0 },
        });
        let table = EventTable {
            events: Box::new(events),
            offs: Box::new([(17, 30), (17, 80), (17, 100)]),
        };
        let index = HostedNotes::new(&table);
        for at in 0..110 {
            let expected = match at {
                11..=29 => Some(10),
                51..=79 => Some(50),
                91..=99 => Some(90),
                _ => None,
            };
            let mut seen = Vec::new();
            index.held_before(&table, at, |event| {
                seen.push(event.frame);
                true
            });
            assert_eq!(seen, expected.as_slice(), "seek to {at}");
            assert_eq!(
                index.preroll_start(&table, at),
                expected.unwrap_or(at),
                "seek to {at}"
            );
        }
    }

    #[test]
    fn sparse_and_nested_gates_retrigger_once_strictly_inside_the_interval() {
        let mut table = EventTable::default();
        let mut events = Vec::new();
        let mut ends = Vec::new();
        for id in 0..129_u64 {
            let frame = (id / 3) as i64 * 13;
            let off = frame + 1 + (id as i64 * 113) % 200;
            events.push(PlanNoteEvent {
                frame,
                kind: EventKind::NoteOn,
                note: id,
                key: 60,
                velocity: 1.0,
            });
            events.push(PlanNoteEvent {
                frame: off,
                kind: EventKind::NoteOff,
                note: id,
                key: 60,
                velocity: 0.0,
            });
            ends.push((id, off));
        }
        events.sort_by_key(|e| e.frame);
        table.events = events.into_boxed_slice();
        table.offs = ends.into_boxed_slice();
        let index = HostedNotes::new(&table);
        for at in 0..800 {
            let expected: Vec<_> = table
                .events
                .iter()
                .filter(|e| {
                    e.kind == EventKind::NoteOn
                        && e.frame < at
                        && table.offs[e.note as usize].1 > at
                })
                .collect();
            let mut got = Vec::new();
            index.held_before(&table, at, |e| {
                got.push(*e);
                true
            });
            assert_eq!(got.iter().collect::<Vec<_>>(), expected);
            assert_eq!(
                index.preroll_start(&table, at),
                expected.first().map_or(at, |e| e.frame)
            );
        }
    }
}
