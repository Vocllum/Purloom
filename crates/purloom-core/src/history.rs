use std::collections::VecDeque;
use std::rc::Rc;

use crate::command::{Direction, Edit, Reverts};
use crate::{
    Applied, Asset, ChangeSet, Command, Error, Project, Result, TrackId, DEFAULT_HISTORY_BYTES,
    DEFAULT_HISTORY_ENTRIES,
};

#[derive(Clone, Debug)]
struct Position(Rc<()>);

impl Position {
    fn new() -> Self {
        Self(Rc::new(()))
    }
}

impl PartialEq for Position {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Position {}

#[derive(Debug)]
struct Entry {
    edits: Vec<Applied>,
    before: Position,
    after: Position,
    bytes: usize,
}

impl Entry {
    fn removes_track(&self, id: TrackId, direction: Direction) -> bool {
        let mut edits = self
            .edits
            .iter()
            .flat_map(|edit| edit.track_lifetime_edits(id, direction));
        let Some(first) = edits.next() else {
            return false;
        };
        let last = edits.next_back().unwrap_or(first);
        matches!(
            (first, last),
            (Edit::RemoveTrack { .. }, Edit::RemoveTrack { .. })
        )
    }
}

fn edits_bytes(edits: &[Applied]) -> usize {
    let held = edits
        .iter()
        .map(Applied::approx_bytes)
        .fold(0, usize::saturating_add);
    std::mem::size_of::<Entry>().saturating_add(held)
}

#[derive(Debug)]
pub struct History {
    undo: VecDeque<Entry>,
    redo: Vec<Entry>,
    parked: Vec<Entry>,
    limit: usize,
    byte_budget: usize,
    bytes: usize,
    group: Option<Entry>,
    current: Position,
    saved: Position,
}

impl Default for History {
    fn default() -> Self {
        Self::with_byte_budget(DEFAULT_HISTORY_ENTRIES, DEFAULT_HISTORY_BYTES)
    }
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limit(limit: usize) -> Self {
        Self::with_byte_budget(limit, DEFAULT_HISTORY_BYTES)
    }

    pub fn with_byte_budget(entries: usize, bytes: usize) -> Self {
        let current = Position::new();
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            parked: Vec::new(),
            limit: entries,
            byte_budget: bytes,
            bytes: 0,
            group: None,
            saved: current.clone(),
            current,
        }
    }

    pub fn do_(&mut self, project: &mut Project, command: Command) -> Result<()> {
        self.do_changes(project, command).map(drop)
    }

    pub fn do_changes(&mut self, project: &mut Project, command: Command) -> Result<ChangeSet> {
        Ok(self.commit_changes(project, command)?.unwrap_or_default())
    }

    pub fn commit_changes(
        &mut self,
        project: &mut Project,
        command: Command,
    ) -> Result<Option<ChangeSet>> {
        let applied = project.apply(command)?;
        if !applied.has_steps() {
            return Ok(None);
        }
        let mut changes = ChangeSet::default();
        applied.classify(Direction::Redo, &mut changes);
        changes.keep_last_params();
        let before = self.current.clone();
        self.current = Position::new();
        if let Some(group) = &mut self.group {
            self.parked.append(&mut self.redo);
            if !group
                .edits
                .last_mut()
                .is_some_and(|last| last.coalesce(&applied))
            {
                group.edits.push(applied);
            }
            group.after = self.current.clone();
        } else {
            self.redo.clear();
            self.push(Entry {
                edits: vec![applied],
                before,
                after: self.current.clone(),
                bytes: 0,
            });
        }
        Ok(Some(changes))
    }

    pub fn undo(&mut self, project: &mut Project) -> Result<bool> {
        self.undo_changes(project).map(|changes| changes.is_some())
    }

    pub fn undo_changes(&mut self, project: &mut Project) -> Result<Option<ChangeSet>> {
        self.require_closed_group()?;
        let Some(entry) = self.undo.back() else {
            return Ok(None);
        };
        replay_entry(project, &entry.edits, Direction::Undo)?;
        let changes = entry_changes(&entry.edits, Direction::Undo);
        self.current = entry.before.clone();
        let entry = self.undo.pop_back().expect("undo entry validated");
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        self.redo.push(entry);
        Ok(Some(changes))
    }

    pub fn redo(&mut self, project: &mut Project) -> Result<bool> {
        self.redo_changes(project).map(|changes| changes.is_some())
    }

    pub fn redo_changes(&mut self, project: &mut Project) -> Result<Option<ChangeSet>> {
        self.require_closed_group()?;
        let Some(entry) = self.redo.last() else {
            return Ok(None);
        };
        replay_entry(project, &entry.edits, Direction::Redo)?;
        let changes = entry_changes(&entry.edits, Direction::Redo);
        self.current = entry.after.clone();
        let entry = self.redo.pop().expect("redo entry validated");
        self.push(entry);
        Ok(Some(changes))
    }

    pub fn has_open_group(&self) -> bool {
        self.group.is_some()
    }

    pub fn begin_group(&mut self) -> Result<()> {
        if self.group.is_some() {
            return Err(Error::GroupAlreadyOpen);
        }
        self.group = Some(Entry {
            edits: Vec::new(),
            before: self.current.clone(),
            after: self.current.clone(),
            bytes: 0,
        });
        Ok(())
    }

    pub fn end_group(&mut self) -> Result<()> {
        let group = self.group.take().ok_or(Error::NoOpenGroup)?;
        self.record(group);
        Ok(())
    }

    pub fn cancel_group(&mut self, project: &mut Project) -> Result<()> {
        let group = self.group.take().ok_or(Error::NoOpenGroup)?;
        match replay_entry(project, &group.edits, Direction::Undo) {
            Ok(()) => {
                self.current = group.before;
                self.redo.append(&mut self.parked);
                Ok(())
            }
            Err(error) => {
                self.record(group);
                Err(error)
            }
        }
    }

    /// True only when the next available undo takes the track from present to absent.
    pub fn undo_removes_track(&self, id: TrackId) -> bool {
        self.group.is_none()
            && self
                .undo
                .back()
                .is_some_and(|entry| entry.removes_track(id, Direction::Undo))
    }

    /// True only when the next available redo takes the track from present to absent.
    pub fn redo_removes_track(&self, id: TrackId) -> bool {
        self.group.is_none()
            && self
                .redo
                .last()
                .is_some_and(|entry| entry.removes_track(id, Direction::Redo))
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
            + usize::from(
                self.group
                    .as_ref()
                    .is_some_and(|group| !group.edits.is_empty()),
            )
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Includes redo entries that cancelling an open group would restore. Paths can repeat.
    pub fn restorable_assets(&self) -> impl Iterator<Item = &Asset> {
        let undo = self.undo.iter().chain(&self.group);
        let redo = self.redo.iter().chain(&self.parked);
        undo.flat_map(|entry| &entry.edits)
            .flat_map(|edit| edit.restored_assets(Direction::Undo))
            .chain(
                redo.flat_map(|entry| &entry.edits)
                    .flat_map(|edit| edit.restored_assets(Direction::Redo)),
            )
    }

    /// Estimated payload bytes of the undo entries and the open group, without allocator overhead.
    pub fn approx_bytes(&self) -> usize {
        let open = match &self.group {
            Some(group) if !group.edits.is_empty() => edits_bytes(&group.edits),
            _ => 0,
        };
        self.bytes.saturating_add(open)
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.current.clone();
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != self.current
    }

    fn record(&mut self, group: Entry) {
        self.parked.clear();
        if !group.edits.is_empty() {
            self.push(group);
        }
    }

    fn push(&mut self, mut entry: Entry) {
        entry.bytes = edits_bytes(&entry.edits);
        self.bytes = self.bytes.saturating_add(entry.bytes);
        self.undo.push_back(entry);
        while self.undo.len() > self.limit || (self.bytes > self.byte_budget && self.undo.len() > 1)
        {
            if let Some(evicted) = self.undo.pop_front() {
                self.bytes = self.bytes.saturating_sub(evicted.bytes);
            }
        }
    }

    fn require_closed_group(&self) -> Result<()> {
        if self.group.is_some() {
            Err(Error::GroupOpen)
        } else {
            Ok(())
        }
    }
}

impl Direction {
    fn apply(self, applied: &Applied, project: &mut Project) -> Result<Reverts> {
        match self {
            Self::Undo => applied.undo_logged(project),
            Self::Redo => applied.redo_logged(project),
        }
    }
}

fn entry_changes(edits: &[Applied], direction: Direction) -> ChangeSet {
    let mut changes = ChangeSet::default();
    match direction {
        Direction::Redo => edits
            .iter()
            .for_each(|applied| applied.classify(direction, &mut changes)),
        Direction::Undo => edits
            .iter()
            .rev()
            .for_each(|applied| applied.classify(direction, &mut changes)),
    }
    changes.keep_last_params();
    changes
}

fn replay_entry(project: &mut Project, edits: &[Applied], direction: Direction) -> Result<()> {
    let ordered: Vec<&Applied> = match direction {
        Direction::Undo => edits.iter().rev().collect(),
        Direction::Redo => edits.iter().collect(),
    };
    let mut done = Reverts::default();
    for applied in ordered {
        match direction.apply(applied, project) {
            Ok(reverts) => done.append(reverts),
            Err(error) => {
                done.apply(project)?;
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod coalescing;

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::*;
    use crate::command::Step;
    use crate::Tick;

    #[test]
    fn track_removal_preview_only_reads_the_next_closed_entry() {
        let mut project = Project::new();
        let existing = project.add_track("Voice").unwrap();
        let added = TrackId(project.next_id());
        let mut history = History::new();
        assert!(!history.undo_removes_track(existing));
        assert!(!history.redo_removes_track(existing));
        history
            .do_(
                &mut project,
                Command::AddTrack {
                    name: "Bass".into(),
                },
            )
            .unwrap();
        assert!(history.undo_removes_track(added));
        history.begin_group().unwrap();
        assert!(!history.undo_removes_track(added));
        history.cancel_group(&mut project).unwrap();
        history
            .do_(
                &mut project,
                Command::RenameTrack {
                    id: added,
                    name: "Sub".into(),
                },
            )
            .unwrap();
        assert!(!history.undo_removes_track(added));
        history.undo(&mut project).unwrap();
        assert!(!history.redo_removes_track(added));
        history.mark_saved();
        assert!(history.undo_removes_track(added));
        assert!(!history.undo_removes_track(existing));
        assert_eq!((history.undo_len(), history.redo_len()), (1, 1));
        assert!(!history.is_dirty());
        assert!(history.undo(&mut project).unwrap());
        assert!(project.track(added).is_none());
        assert!(!history.redo_removes_track(added));
    }

    #[test]
    fn track_removal_preview_matches_group_and_batch_net_changes_in_both_directions() {
        let mut project = Project::new();
        let kept = project.add_track("Keep").unwrap();
        let deleted = project.add_track("Old").unwrap();
        let mut history = History::new();
        history.begin_group().unwrap();
        let temporary = TrackId(project.next_id());
        history
            .do_(
                &mut project,
                Command::AddTrack {
                    name: "Scratch".into(),
                },
            )
            .unwrap();
        let first = TrackId(project.next_id());
        history
            .do_(
                &mut project,
                Command::Batch(vec![
                    Command::RemoveTrack { id: deleted },
                    Command::AddTrack { name: "New".into() },
                    Command::MoveTrack {
                        id: kept,
                        position: 1,
                    },
                    Command::RemoveTrack { id: temporary },
                ]),
            )
            .unwrap();
        let second = TrackId(project.next_id());
        history
            .do_(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Aux".into(),
                    kind: crate::TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap();
        history.end_group().unwrap();
        let ids = [kept, deleted, temporary, first, second];
        assert_eq!(
            ids.map(|id| history.undo_removes_track(id)),
            [false, false, false, true, true]
        );
        assert!(history.undo(&mut project).unwrap());
        history.begin_group().unwrap();
        assert!(!history.redo_removes_track(deleted));
        history.cancel_group(&mut project).unwrap();
        assert_eq!(
            ids.map(|id| history.redo_removes_track(id)),
            [false, true, false, false, false]
        );
        assert!(history.redo(&mut project).unwrap());
        assert_eq!(
            ids.map(|id| project.track(id).is_some()),
            [true, false, false, true, true]
        );
    }

    #[test]
    fn an_entry_counts_its_own_size_and_that_of_its_command_and_every_step() {
        let fixed = size_of::<Entry>() + size_of::<Applied>();
        for steps in [1, 2, 5] {
            let mut history = History::new();
            let batch = Command::Batch(vec![Command::SetLoopRange(None); steps]);
            history.do_(&mut Project::new(), batch).unwrap();
            assert_eq!(history.approx_bytes(), fixed + steps * size_of::<Step>());
        }
    }

    #[test]
    fn consecutive_moves_in_an_open_group_keep_first_inverse_and_last_forward() {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/source.wav", "a".repeat(64), 1, 48_000, 1_000)
            .unwrap();
        let first = project.add_track("First").unwrap();
        let second = project.add_track("Second").unwrap();
        let clip = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
        let before = crate::save_to_string(&project);
        let mut history = History::new();
        history.begin_group().unwrap();
        for (track, start) in [(second, Tick(40)), (first, Tick(50)), (second, Tick(60))] {
            history
                .do_(
                    &mut project,
                    Command::MoveClip {
                        id: clip,
                        track,
                        start,
                    },
                )
                .unwrap();
            assert_eq!(history.group.as_ref().unwrap().edits.len(), 1);
        }
        let after = crate::save_to_string(&project);
        history.end_group().unwrap();
        history.undo(&mut project).unwrap();
        assert_eq!(crate::save_to_string(&project), before);
        history.redo(&mut project).unwrap();
        assert_eq!(crate::save_to_string(&project), after);
    }

    #[test]
    fn another_clip_or_trim_breaks_a_move_coalescing_run() {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/source.wav", "a".repeat(64), 1, 48_000, 1_000)
            .unwrap();
        let track = project.add_track("Main").unwrap();
        let first = project.add_clip(track, asset, Tick(10), 20, 30).unwrap();
        let second = project.add_clip(track, asset, Tick(40), 50, 60).unwrap();
        let before = crate::save_to_string(&project);
        let mut history = History::new();
        history.begin_group().unwrap();
        for command in [
            Command::MoveClip {
                id: first,
                track,
                start: Tick(100),
            },
            Command::MoveClip {
                id: first,
                track,
                start: Tick(200),
            },
            Command::MoveClip {
                id: second,
                track,
                start: Tick(300),
            },
            Command::MoveClip {
                id: first,
                track,
                start: Tick(400),
            },
            Command::TrimClip {
                id: first,
                start: Tick(500),
                source_offset: 600,
                source_frames: 100,
            },
            Command::MoveClip {
                id: first,
                track,
                start: Tick(700),
            },
            Command::MoveClip {
                id: first,
                track,
                start: Tick(800),
            },
        ] {
            history.do_(&mut project, command).unwrap();
        }
        assert_eq!(history.group.as_ref().unwrap().edits.len(), 5);
        let after = crate::save_to_string(&project);
        history.end_group().unwrap();
        history.undo(&mut project).unwrap();
        assert_eq!(crate::save_to_string(&project), before);
        history.redo(&mut project).unwrap();
        assert_eq!(crate::save_to_string(&project), after);
    }

    #[test]
    fn restorable_assets_include_both_outcomes_of_an_open_group() {
        let mut history = History::new();
        let mut project = Project::new();
        let id = project
            .add_asset("old.wav", "a".repeat(64), 1, 48_000, 32)
            .unwrap();
        history
            .do_(
                &mut project,
                Command::AddAsset {
                    rel_path: "new.wav".into(),
                    content_hash: "b".repeat(64),
                    channels: 1,
                    sample_rate: 48_000,
                    frames: 32,
                },
            )
            .unwrap();
        assert!(history.undo(&mut project).unwrap());
        history.begin_group().unwrap();
        history
            .do_(&mut project, Command::RemoveAsset { id })
            .unwrap();
        let mut paths: Vec<_> = history
            .restorable_assets()
            .map(|a| a.rel_path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, ["new.wav", "old.wav"]);
        history.end_group().unwrap();
        assert_eq!(
            history
                .restorable_assets()
                .map(|a| a.id)
                .collect::<Vec<_>>(),
            [id]
        );
        assert!(history.undo(&mut project).unwrap());
        assert_eq!(project.assets()[&id].rel_path, "old.wav");
    }

    #[test]
    fn save_point_at_oldest_reachable_state_stays_clean_after_eviction() {
        let mut project = Project::new();
        let mut history = History::with_limit(2);
        for name in ["A", "B", "C"] {
            history
                .do_(&mut project, Command::AddTrack { name: name.into() })
                .unwrap();
            if name == "A" {
                history.mark_saved();
            }
        }
        assert!(history.is_dirty());
        assert!(history.undo(&mut project).unwrap());
        assert!(history.undo(&mut project).unwrap());
        assert!(!history.undo(&mut project).unwrap());
        assert!(!history.is_dirty());
    }

    #[test]
    fn save_point_before_evicted_entry_is_permanently_dirty() {
        let mut project = Project::new();
        let mut history = History::with_limit(1);
        for name in ["A", "B"] {
            history
                .do_(&mut project, Command::AddTrack { name: name.into() })
                .unwrap();
        }
        while history.undo(&mut project).unwrap() {}
        assert!(history.is_dirty());
    }
}
