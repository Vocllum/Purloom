use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};

use crate::legacy_domain::views::Ghost;
use purloom_core::{Clip, ClipId, Command, Project, RateMap, Tick, TrackId, MAX_TIME};

use super::geometry::{end_at, snapped, whole};
use super::{Input, Preview, Scene};

enum Body {
    Audio { clip: Clip, rate: u32 },
    Note { length: i64 },
}

struct Moving {
    id: ClipId,
    start: i64,
    row: usize,
    body: Body,
}

#[derive(Clone, Copy)]
struct Plan {
    delta: i64,
    rows: i64,
    copy: bool,
}

pub(super) struct Drag {
    pub(super) anchor: ClipId,
    moving: Vec<Moving>,
    rates: HashMap<u32, RateMap>,
    copy: bool,
    pub(super) preview: Preview,
}

fn row_of(moving: &Moving, plan: Plan) -> usize {
    usize::try_from(moving.row as i64 + plan.rows).unwrap_or(0)
}

impl Drag {
    pub(super) fn begin(
        project: &Project,
        (audio, notes): (&BTreeSet<ClipId>, &BTreeSet<ClipId>),
        anchor: ClipId,
    ) -> Option<Self> {
        let tracks = project.tracks().iter().enumerate();
        let rows: HashMap<TrackId, usize> = tracks.map(|(row, track)| (track.id, row)).collect();
        let mut ids: Vec<ClipId> = audio.iter().chain(notes).copied().collect();
        ids.sort_unstable();
        ids.dedup();
        let (mut rates, mut moving) = (HashMap::new(), Vec::with_capacity(ids.len()));
        for id in ids {
            let item = if audio.contains(&id) {
                let clip = *project.clips().get(&id)?;
                let rate = project.assets().get(&clip.asset)?.sample_rate;
                if let Entry::Vacant(slot) = rates.entry(rate) {
                    slot.insert(project.tempo_map().at_rate(rate).ok()?);
                }
                Moving {
                    id,
                    start: clip.start.0,
                    row: *rows.get(&clip.track)?,
                    body: Body::Audio { clip, rate },
                }
            } else {
                let clip = project.note_clip(id)?;
                Moving {
                    id,
                    start: clip.start.0,
                    row: *rows.get(&clip.track)?,
                    body: Body::Note {
                        length: clip.length.0,
                    },
                }
            };
            moving.push(item);
        }
        let found = moving.iter().any(|m| m.id == anchor);
        found.then(|| Self {
            anchor,
            moving,
            rates,
            copy: false,
            preview: Preview::default(),
        })
    }

    fn anchor_start(&self) -> i64 {
        let anchor = self.moving.iter().find(|m| m.id == self.anchor);
        anchor.map_or(0, |m| m.start)
    }

    fn is_moving(&self, id: ClipId) -> bool {
        self.moving.binary_search_by_key(&id, |m| m.id).is_ok()
    }

    fn end_of(&self, moving: &Moving, start: i64) -> Option<i64> {
        match &moving.body {
            Body::Audio { clip, .. } if clip.stretch_length.is_some() => {
                start.checked_add(clip.stretch_length?.0)
            }
            Body::Audio { clip, rate } => end_at(&self.rates[rate], start, clip.source_frames),
            Body::Note { length } => start.checked_add(*length),
        }
    }

    fn fits(&self, moving: &Moving, start: i64) -> bool {
        (0..=MAX_TIME).contains(&start)
            && self
                .end_of(moving, start)
                .is_some_and(|end| end <= MAX_TIME)
    }

    pub(super) fn limit_delta(&self, wanted: i64) -> i64 {
        let lowest = -self.moving.iter().map(|m| m.start).min().unwrap_or(0);
        let mut delta = wanted;
        for moving in &self.moving {
            let start = moving.start;
            if self.fits(moving, start + delta) {
                continue;
            }
            let (mut good, mut bad) = (lowest, delta);
            while bad - good > 1 {
                let middle = good + (bad - good) / 2;
                if self.fits(moving, start + middle) {
                    good = middle;
                } else {
                    bad = middle;
                }
            }
            delta = good;
        }
        delta
    }

    fn limit_rows(&self, tracks: usize, wanted: i32) -> i64 {
        let rows = self.moving.iter().map(|m| m.row as i64);
        let (top, bottom) = (rows.clone().min().unwrap_or(0), rows.max().unwrap_or(0));
        i64::from(wanted).clamp(-top, (tracks as i64 - 1 - bottom).max(0))
    }

    fn plan(&self, scene: &Scene, input: Input) -> Plan {
        let start = self.anchor_start();
        let copy = if scene.ctx.mac {
            input.modifiers.alt
        } else {
            input.modifiers.control
        };
        let skip = |id| !copy && self.is_moving(id);
        let at = snapped(
            scene,
            start + whole(input.ticks),
            input.modifiers.shift,
            &skip,
        );
        Plan {
            delta: self.limit_delta(at - start),
            rows: self.limit_rows(scene.project.tracks().len(), input.rows),
            copy,
        }
    }

    pub(super) fn show(&mut self, scene: &Scene, input: Input) {
        let plan = self.plan(scene, input);
        let ghost = |m: &Moving| {
            let start = m.start + plan.delta;
            Ghost {
                track: row_of(m, plan),
                start,
                end: self.end_of(m, start).unwrap_or(start),
                copy: plan.copy,
            }
        };
        let ghosts = self.moving.iter().map(ghost).collect();
        let guide = Some(self.anchor_start() + plan.delta);
        self.copy = plan.copy;
        self.preview = Preview { ghosts, guide };
    }

    #[allow(dead_code)]
    pub(super) fn dims(&self, id: u64) -> bool {
        !self.copy && self.is_moving(ClipId(id))
    }

    pub(super) fn commands(&self, scene: &Scene, input: Input) -> (Vec<Command>, bool) {
        self.commands_for(scene.project, self.plan(scene, input))
    }

    fn commands_for(&self, project: &Project, plan: Plan) -> (Vec<Command>, bool) {
        if !plan.copy && plan.delta == 0 && plan.rows == 0 {
            return (Vec::new(), false);
        }
        let tracks = project.tracks();
        let command = |m: &Moving| {
            let track = tracks.get(row_of(m, plan))?.id;
            let start = Tick(m.start + plan.delta);
            Some(match (&m.body, plan.copy) {
                (Body::Audio { .. }, true) => Command::DuplicateAudioClip {
                    id: m.id,
                    track,
                    start,
                },
                (Body::Audio { .. }, false) => Command::MoveClip {
                    id: m.id,
                    track,
                    start,
                },
                (Body::Note { .. }, true) => Command::DuplicateNoteClip {
                    id: m.id,
                    track,
                    start,
                },
                (Body::Note { .. }, false) => Command::MoveNoteClipTo {
                    id: m.id,
                    track,
                    start,
                },
            })
        };
        let commands = self.moving.iter().map(command).collect::<Option<Vec<_>>>();
        (commands.unwrap_or_default(), plan.copy)
    }
}

impl super::Editor {
    pub(crate) fn drop_clips(
        &mut self,
        project: &mut Project,
        history: &mut purloom_core::History,
        anchor: ClipId,
        target: TrackId,
        delta: i64,
        copy: bool,
    ) -> super::Applied {
        let Some(drag) = Drag::begin(
            project,
            (&self.selection.clips, &self.selection.note_clips),
            anchor,
        ) else {
            return super::Applied::failed(&"选中的片段已不可用");
        };
        let Some(row) = project.tracks().iter().position(|t| t.id == target) else {
            return super::Applied::failed(&"目标轨道已不可用");
        };
        let source = drag
            .moving
            .iter()
            .find(|m| m.id == anchor)
            .expect("drag contains its anchor");
        let rows = row as i64 - source.row as i64;
        if drag.moving.iter().any(|m| {
            let index = m.row as i64 + rows;
            index < 0
                || project.tracks().get(index as usize).is_none_or(|track| {
                    matches!(
                        track.kind,
                        purloom_core::TrackKind::Group | purloom_core::TrackKind::Master
                    )
                })
        }) {
            return super::Applied::failed(&"目标轨道无法容纳所选片段");
        }
        let plan = Plan {
            delta: drag.limit_delta(delta.clamp(-MAX_TIME, MAX_TIME)),
            rows,
            copy,
        };
        self.commit_gesture(project, history, drag.commands_for(project, plan))
    }
}
