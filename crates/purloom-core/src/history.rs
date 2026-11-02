use std::collections::VecDeque;
use std::rc::Rc;

use crate::{Applied, Command, Error, Project, Result};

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
}

#[derive(Debug)]
pub struct History {
    undo: VecDeque<Entry>,
    redo: Vec<Entry>,
    limit: usize,
    group: Option<Entry>,
    current: Position,
    saved: Position,
}

impl Default for History {
    fn default() -> Self {
        Self::with_limit(1_000).expect("default limit is nonzero")
    }
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limit(limit: usize) -> Result<Self> {
        if limit == 0 {
            return Err(Error::ZeroHistoryLimit);
        }
        let current = Position::new();
        Ok(Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            limit,
            group: None,
            saved: current.clone(),
            current,
        })
    }

    pub fn do_(&mut self, project: &mut Project, command: Command) -> Result<()> {
        let applied = project.apply(command)?;
        let before = self.current.clone();
        self.current = Position::new();
        self.redo.clear();
        if let Some(group) = &mut self.group {
            if !group
                .edits
                .last_mut()
                .is_some_and(|last| last.coalesce_move(&applied))
            {
                group.edits.push(applied);
            }
            group.after = self.current.clone();
        } else {
            self.push(Entry {
                edits: vec![applied],
                before,
                after: self.current.clone(),
            });
        }
        Ok(())
    }

    pub fn undo(&mut self, project: &mut Project) -> Result<bool> {
        self.require_closed_group()?;
        let Some(entry) = self.undo.back() else {
            return Ok(false);
        };
        let mut staged = project.clone();
        for applied in entry.edits.iter().rev() {
            applied.undo(&mut staged)?;
        }
        *project = staged;
        self.current = entry.before.clone();
        let entry = self.undo.pop_back().expect("undo entry validated");
        self.redo.push(entry);
        Ok(true)
    }

    pub fn redo(&mut self, project: &mut Project) -> Result<bool> {
        self.require_closed_group()?;
        let Some(entry) = self.redo.last() else {
            return Ok(false);
        };
        let mut staged = project.clone();
        for applied in &entry.edits {
            applied.redo(&mut staged)?;
        }
        *project = staged;
        self.current = entry.after.clone();
        let entry = self.redo.pop().expect("redo entry validated");
        self.push(entry);
        Ok(true)
    }

    pub fn begin_group(&mut self) -> Result<()> {
        if self.group.is_some() {
            return Err(Error::GroupAlreadyOpen);
        }
        self.group = Some(Entry {
            edits: Vec::new(),
            before: self.current.clone(),
            after: self.current.clone(),
        });
        Ok(())
    }

    pub fn end_group(&mut self) -> Result<()> {
        let group = self.group.take().ok_or(Error::NoOpenGroup)?;
        if !group.edits.is_empty() {
            self.push(group);
        }
        Ok(())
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

    pub fn mark_saved(&mut self) {
        self.saved = self.current.clone();
    }

    pub fn is_dirty(&self) -> bool {
        self.saved != self.current
    }

    fn push(&mut self, entry: Entry) {
        self.undo.push_back(entry);
        if self.undo.len() > self.limit {
            self.undo.pop_front();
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
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_moves_in_an_open_group_keep_first_inverse_and_last_forward() {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/source.wav", "a".repeat(64), 1, 1_000)
            .unwrap();
        let first = project.add_track("First").unwrap();
        let second = project.add_track("Second").unwrap();
        let clip = project.add_clip(first, asset, 10, 20, 30).unwrap();
        let before = crate::save_to_string(&project);
        let mut history = History::new();
        history.begin_group().unwrap();
        for (track, start) in [(second, 40), (first, 50), (second, 60)] {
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
            .add_asset("audio/source.wav", "a".repeat(64), 1, 1_000)
            .unwrap();
        let track = project.add_track("Main").unwrap();
        let first = project.add_clip(track, asset, 10, 20, 30).unwrap();
        let second = project.add_clip(track, asset, 40, 50, 60).unwrap();
        let before = crate::save_to_string(&project);
        let mut history = History::new();
        history.begin_group().unwrap();
        for command in [
            Command::MoveClip {
                id: first,
                track,
                start: 100,
            },
            Command::MoveClip {
                id: first,
                track,
                start: 200,
            },
            Command::MoveClip {
                id: second,
                track,
                start: 300,
            },
            Command::MoveClip {
                id: first,
                track,
                start: 400,
            },
            Command::TrimClip {
                id: first,
                start: 500,
                src_offset: 600,
                length: 100,
            },
            Command::MoveClip {
                id: first,
                track,
                start: 700,
            },
            Command::MoveClip {
                id: first,
                track,
                start: 800,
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
    fn save_point_at_oldest_reachable_state_stays_clean_after_eviction() {
        let mut project = Project::new();
        let mut history = History::with_limit(2).unwrap();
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
        let mut history = History::with_limit(1).unwrap();
        for name in ["A", "B"] {
            history
                .do_(&mut project, Command::AddTrack { name: name.into() })
                .unwrap();
        }
        while history.undo(&mut project).unwrap() {}
        assert!(history.is_dirty());
    }
}
