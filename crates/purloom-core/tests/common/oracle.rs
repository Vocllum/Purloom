#![allow(dead_code)]

use purloom_core::{
    save_to_string, AssetId, ClipId, Command, DeviceId, History, Project, Tick, TrackId,
};

use crate::gen::SplitMix64;
use crate::naive::{self, Model, Op, Step};

#[derive(Clone, Debug, PartialEq)]
enum Key {
    Clip(u64),
    Mix(u64),
    Param(u64, String),
}

fn key_of(command: &Command) -> Option<Key> {
    match command {
        Command::MoveClip { id, .. } => Some(Key::Clip(id.0)),
        Command::SetTrackMix { id, .. } => Some(Key::Mix(id.0)),
        Command::SetDeviceParam { id, key, .. } => Some(Key::Param(id.0, key.as_str().to_owned())),
        _ => None,
    }
}

#[derive(Clone)]
struct Edit {
    steps: Vec<Step>,
    key: Option<Key>,
}

#[derive(Clone)]
struct Entry {
    edits: Vec<Edit>,
    before: Model,
    after: Model,
    before_position: u64,
    after_position: u64,
    tainted: bool,
}

pub struct Oracle {
    pub model: Model,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    group: Option<Entry>,
    pub grouping: bool,
    limit: usize,
    pub position: u64,
    next_position: u64,
    pub saved: Option<u64>,
    pub merged: usize,
    pub failed_undos: usize,
    pub failed_redos: usize,
    pub partial_failures: usize,
    pub evictions: usize,
    pub oldest_retained_save_points_hit: usize,
    pub evicted_save_points_verified: usize,
}

impl Oracle {
    pub fn new(model: Model, limit: usize) -> Self {
        Self {
            model,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            grouping: false,
            limit,
            position: 0,
            next_position: 1,
            saved: Some(0),
            merged: 0,
            failed_undos: 0,
            failed_redos: 0,
            partial_failures: 0,
            evictions: 0,
            oldest_retained_save_points_hit: 0,
            evicted_save_points_verified: 0,
        }
    }

    pub fn restarted(self) -> Self {
        let mut fresh = Self::new(self.model, self.limit);
        fresh.merged = self.merged;
        fresh.failed_undos = self.failed_undos;
        fresh.failed_redos = self.failed_redos;
        fresh.partial_failures = self.partial_failures;
        fresh.evictions = self.evictions;
        fresh.oldest_retained_save_points_hit = self.oldest_retained_save_points_hit;
        fresh.evicted_save_points_verified = self.evicted_save_points_verified;
        fresh
    }

    pub fn has_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn has_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.position);
    }

    pub fn do_(&mut self, command: &Command) -> bool {
        let before_model = self.model.clone();
        let Some(steps) = self.model.execute(command) else {
            return false;
        };
        let edit = Edit {
            steps,
            key: key_of(command),
        };
        let before_position = self.position;
        self.position = self.next_position;
        self.next_position += 1;
        self.redo.clear();
        if let Some(group) = &mut self.group {
            match group.edits.last_mut() {
                Some(last) if edit.key.is_some() && last.key == edit.key => {
                    last.steps[0].forward = edit.steps[0].forward.clone();
                    self.merged += 1;
                }
                _ => group.edits.push(edit),
            }
            group.after = self.model.clone();
            group.after_position = self.position;
        } else {
            let entry = Entry {
                edits: vec![edit],
                before: before_model,
                after: self.model.clone(),
                before_position,
                after_position: self.position,
                tainted: self.undo.iter().any(|earlier| earlier.tainted),
            };
            if self.grouping {
                self.group = Some(entry);
            } else {
                self.push(entry);
            }
        }
        true
    }

    pub fn inject(&mut self, command: &Command) -> bool {
        let applied = self.model.execute(command).is_some();
        if applied {
            for entry in self
                .undo
                .iter_mut()
                .chain(self.redo.iter_mut())
                .chain(self.group.iter_mut())
            {
                entry.tainted = true;
            }
        }
        applied
    }

    fn push(&mut self, entry: Entry) {
        self.undo.push(entry);
        while self.undo.len() > self.limit {
            self.undo.remove(0);
            self.evictions += 1;
        }
    }

    pub fn begin_group(&mut self) {
        assert!(!self.grouping);
        self.grouping = true;
    }

    pub fn end_group(&mut self) {
        assert!(self.grouping);
        self.grouping = false;
        if let Some(entry) = self.group.take() {
            self.push(entry);
        }
    }

    pub fn undo(&mut self) -> Result<bool, ()> {
        assert!(!self.grouping);
        let Some(entry) = self.undo.pop() else {
            return Ok(false);
        };
        let saved = self.model.clone();
        let mut performed = 0;
        let failed = entry
            .edits
            .iter()
            .rev()
            .flat_map(|edit| edit.steps.iter().rev())
            .any(|step| {
                let failed = self.model.perform(&step.inverse).is_none();
                performed += usize::from(!failed);
                failed
            });
        if failed {
            self.partial_failures += usize::from(performed > 0);
            self.model = saved;
            self.undo.push(entry);
            self.failed_undos += 1;
            return Err(());
        }
        if !entry.tainted {
            self.assert_matches_snapshot(&entry.before, "undo");
        }
        self.position = entry.before_position;
        if self.undo.is_empty() && self.evictions > 0 {
            if self.saved == Some(self.position) {
                self.oldest_retained_save_points_hit += 1;
            } else if self.saved.is_some_and(|saved| saved < self.position) {
                self.evicted_save_points_verified += 1;
            }
        }
        self.redo.push(entry);
        Ok(true)
    }

    pub fn redo(&mut self) -> Result<bool, ()> {
        assert!(!self.grouping);
        let Some(entry) = self.redo.pop() else {
            return Ok(false);
        };
        let saved = self.model.clone();
        let mut performed = 0;
        let failed = entry
            .edits
            .iter()
            .flat_map(|edit| edit.steps.iter())
            .any(|step| {
                let failed = self.model.perform(&step.forward).is_none();
                performed += usize::from(!failed);
                failed
            });
        if failed {
            self.partial_failures += usize::from(performed > 0);
            self.model = saved;
            self.redo.push(entry);
            self.failed_redos += 1;
            return Err(());
        }
        if !entry.tainted {
            self.assert_matches_snapshot(&entry.after, "redo");
        }
        self.position = entry.after_position;
        self.push(entry);
        Ok(true)
    }

    pub fn sabotage(&self, random: &mut SplitMix64, redo: bool) -> Option<Command> {
        let entry = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        }?;
        let ops: Vec<&Op> = entry
            .edits
            .iter()
            .flat_map(|edit| edit.steps.iter())
            .map(|step| if redo { &step.forward } else { &step.inverse })
            .collect();
        let op = ops[random.choose(ops.len())];
        let seed = random.next();
        let cover = |track: u64, asset: u64| Command::AddClip {
            track: TrackId(track),
            asset: AssetId(asset),
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        };
        match op {
            Op::Place { id, .. } | Op::Trim { id, .. } | Op::RemoveClip { id } => {
                Some(Command::RemoveClip { id: ClipId(*id) })
            }
            Op::RestoreClip { clip } => Some(if seed % 2 == 0 {
                Command::RemoveTrack {
                    id: TrackId(clip.track),
                }
            } else {
                Command::RemoveAsset {
                    id: AssetId(clip.asset),
                }
            }),
            Op::RemoveTrack { id } => self.model.some_asset(seed).map(|asset| cover(*id, asset)),
            Op::RemoveAsset { id } => self.model.some_track(seed).map(|track| cover(track, *id)),
            Op::RestoreAsset { asset } => Some(Command::AddAsset {
                rel_path: asset.rel_path.to_uppercase(),
                content_hash: "f".repeat(64),
                channels: 1,
                sample_rate: 48_000,
                frames: 1_000,
            }),
            Op::RemoveDevice { id }
            | Op::MoveDevice { id, .. }
            | Op::Enable { id, .. }
            | Op::Param { id, .. } => Some(Command::RemoveDevice { id: DeviceId(*id) }),
            Op::RestoreDevice { track, .. } => Some(Command::RemoveTrack {
                id: TrackId(*track),
            }),
            Op::Rename { id, .. } | Op::MoveTrack { id, .. } | Op::Mix { id, .. } => {
                Some(Command::RemoveTrack { id: TrackId(*id) })
            }
            Op::RestoreTrack { .. } => self
                .model
                .some_track(seed)
                .map(|track| Command::RemoveTrack { id: TrackId(track) }),
            Op::Tempo { .. } | Op::Meter { .. } | Op::Loop { .. } => None,
        }
    }

    fn assert_matches_snapshot(&self, snapshot: &Model, direction: &str) {
        let mut expected = snapshot.clone();
        expected.set_next_id(self.model.next_id());
        assert_eq!(
            self.model.render(),
            expected.render(),
            "{direction} disagrees with the state recorded at that position"
        );
    }

    #[track_caller]
    pub fn check(&self, project: &Project, history: &History, context: &str) {
        self.check_step(project, history, context, true);
    }

    #[track_caller]
    pub fn check_step(
        &self,
        project: &Project,
        history: &History,
        context: &str,
        compare_bytes: bool,
    ) {
        if compare_bytes {
            assert_eq!(
                save_to_string(project),
                self.model.render(),
                "{context}: bytes differ"
            );
        }
        if let Err(problem) = project.check_index() {
            panic!("{context}: index invariant violated: {problem}");
        }
        assert_eq!(
            history.undo_len(),
            self.undo.len() + usize::from(self.group.is_some()),
            "{context}: undo length"
        );
        assert_eq!(
            history.redo_len(),
            self.redo.len(),
            "{context}: redo length"
        );
        assert_eq!(
            history.is_dirty(),
            self.saved != Some(self.position),
            "{context}: dirty flag at position {} saved {:?}",
            self.position,
            self.saved
        );
        let placements = self.model.placements();
        for placement in &placements {
            assert_eq!(
                project.clip_end(ClipId(placement.id)),
                Some(Tick(placement.end)),
                "{context}: end tick of clip {}",
                placement.id
            );
        }
        let mut random = SplitMix64(self.position ^ project.next_id().rotate_left(32));
        for track in project.tracks() {
            let listed: Vec<(u64, i64, i64)> = project
                .clips_on_track(track.id)
                .map(|clip| {
                    let end = project.clip_end(clip.id).expect("listed clips have ends");
                    (clip.id.0, clip.start.0, end.0)
                })
                .collect();
            assert_eq!(
                listed,
                naive::listing(&placements, track.id.0),
                "{context}: listing of {:?}",
                track.id
            );
        }
        for _ in 0..4 {
            let Some(track) = project
                .tracks()
                .get(random.choose(project.tracks().len().max(1)))
            else {
                break;
            };
            let mut windows = Vec::new();
            for _ in 0..2 {
                let t0 = random.choose(30_000) as i64 - 2_000;
                windows.push((t0, t0 + random.choose(4_000) as i64 - 500));
            }
            let on_track: Vec<_> = placements
                .iter()
                .filter(|placement| placement.track == track.id.0)
                .collect();
            for _ in 0..2 {
                if on_track.is_empty() {
                    break;
                }
                let placement = on_track[random.choose(on_track.len())];
                windows.extend([
                    (placement.start, placement.end),
                    (placement.start - 1, placement.start),
                    (placement.start - 1, placement.start + 1),
                    (placement.end - 1, placement.end),
                    (placement.end, placement.end + 1),
                    (placement.end - 1, placement.end + 1),
                    (placement.start, placement.start + 1),
                ]);
            }
            for (t0, t1) in windows {
                let actual: Vec<u64> = project
                    .visible_clips(track.id, Tick(t0), Tick(t1))
                    .iter()
                    .map(|clip| clip.id.0)
                    .collect();
                assert_eq!(
                    actual,
                    naive::visible(&placements, track.id.0, t0, t1),
                    "{context}: visible clips on {:?} in {t0}..{t1}",
                    track.id
                );
            }
        }
    }
}
