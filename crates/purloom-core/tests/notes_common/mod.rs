#![allow(dead_code)]

use purloom_core::*;

pub type Row = (u64, i64, i64, u8, u8);

#[rustfmt::skip]
pub fn new_note(start: i64, length: i64, key: u8, velocity: u8) -> NewNote { NewNote { start: Tick(start), length: Tick(length), key, velocity } }
#[rustfmt::skip]
pub fn notes_of(items: &[Item]) -> Vec<NewNote> { items.iter().map(|&(start, length, key, velocity)| new_note(start, length, key, velocity)).collect() }

pub type Item = (i64, i64, u8, u8);

#[rustfmt::skip]
pub fn clip_on(track: u64, start: i64, length: i64) -> Command { Command::AddNoteClip { track: TrackId(track), start: Tick(start), length: Tick(length) } }
#[rustfmt::skip]
pub fn mv(id: u64, start: i64) -> Command { Command::MoveNoteClip { id: ClipId(id), start: Tick(start) } }
#[rustfmt::skip]
pub fn resize(id: u64, length: i64) -> Command { Command::ResizeNoteClip { id: ClipId(id), length: Tick(length) } }
#[rustfmt::skip]
pub fn drop_clip(id: u64) -> Command { Command::RemoveNoteClip { id: ClipId(id) } }
#[rustfmt::skip]
pub fn add(clip: u64, items: &[Item]) -> Command { Command::AddNotes { clip: ClipId(clip), notes: notes_of(items) } }
#[rustfmt::skip]
pub fn remove(clip: u64, ids: &[u64]) -> Command { Command::RemoveNotes { clip: ClipId(clip), ids: ids.iter().map(|&id| NoteId(id)).collect() } }
#[rustfmt::skip]
pub fn set(clip: u64, items: &[Item]) -> Command { Command::SetNotes { clip: ClipId(clip), notes: notes_of(items) } }

#[rustfmt::skip]
pub fn rows(project: &Project, clip: ClipId) -> Vec<Row> {
    project.note_clips()[&clip].notes().iter().map(|n| (n.id.0, n.start.0, n.length.0, n.key, n.velocity)).collect()
}

pub fn same_modulo_next_id(left: &Project, right: &Project) -> bool {
    left.tracks() == right.tracks()
        && left.clips() == right.clips()
        && left.note_clips() == right.note_clips()
        && left.assets() == right.assets()
        && left.tempo_map() == right.tempo_map()
        && left.meter_map() == right.meter_map()
        && left.loop_range() == right.loop_range()
        && left.preferred_sample_rate() == right.preferred_sample_rate()
}

#[rustfmt::skip]
pub fn changes(notes: &[u64], created: &[u64]) -> ChangeSet {
    ChangeSet { notes: notes.iter().map(|&id| ClipId(id)).collect(), created: created.to_vec(), ..ChangeSet::default() }
}

pub struct World {
    pub project: Project,
    pub history: History,
}

impl World {
    pub fn new(tracks: usize) -> Self {
        let mut world = Self {
            project: Project::new(),
            history: History::new(),
        };
        for index in 0..tracks {
            world.run(Command::AddTrack {
                name: format!("Track {index}"),
            });
        }
        world
    }

    pub fn run(&mut self, command: Command) -> ChangeSet {
        let changes = self.history.do_changes(&mut self.project, command).unwrap();
        validate_project(&self.project).unwrap();
        changes
    }

    pub fn clip(&mut self, track: u64, start: i64, length: i64) -> ClipId {
        let changes = self.run(Command::AddNoteClip {
            track: TrackId(track),
            start: Tick(start),
            length: Tick(length),
        });
        ClipId(changes.created[0])
    }

    pub fn add(&mut self, clip: ClipId, items: &[(i64, i64, u8, u8)]) -> Vec<NoteId> {
        let notes = notes_of(items);
        let changes = self.run(Command::AddNotes { clip, notes });
        changes.created.into_iter().map(NoteId).collect()
    }

    pub fn roundtrip(&mut self, command: Command, expected: ChangeSet) {
        let before = self.project.snapshot();
        let applied = self.run(command);
        assert_eq!(applied, expected);
        let after = self.project.snapshot();
        let undone = self
            .history
            .undo_changes(&mut self.project)
            .unwrap()
            .unwrap();
        assert!(same_modulo_next_id(&self.project, &before));
        assert_eq!(self.project.next_id(), after.next_id());
        validate_project(&self.project).unwrap();
        assert_eq!(
            undone,
            ChangeSet {
                created: Vec::new(),
                ..expected.clone()
            }
        );
        let redone = self
            .history
            .redo_changes(&mut self.project)
            .unwrap()
            .unwrap();
        assert!(self.project == after);
        validate_project(&self.project).unwrap();
        assert_eq!(redone, expected);
    }

    pub fn fails(&mut self, command: Command) -> String {
        let before = self.project.snapshot();
        let (undo_len, redo_len) = (self.history.undo_len(), self.history.redo_len());
        let error = self.history.do_(&mut self.project, command).unwrap_err();
        assert!(self.project == before);
        assert_eq!(self.project.next_id(), before.next_id());
        assert_eq!(self.history.undo_len(), undo_len);
        assert_eq!(self.history.redo_len(), redo_len);
        validate_project(&self.project).unwrap();
        format!("{error:?}")
    }
}
