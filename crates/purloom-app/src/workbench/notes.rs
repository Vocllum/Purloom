use std::collections::BTreeSet;

use purloom_core::{
    ClipId, Command, NewNote, Note, NoteClip, NoteId, PortDir, PortDomain, Project, Tick, TrackId,
    MAX_TIME,
};
use purloom_ui::timeline::{fit_scale, snap, GridMode, SnapSettings, Viewport, MAX_SCALE};
use purloom_ui::views::{
    ClipEdge, ControlPhase, DragPhase, NoteAction, NoteLook, NotePlacement, NotesTool,
    NotesToolSet, NotesTools,
};
use purloom_ui::Modifiers;

use crate::editor::{AppAction, Applied};
use crate::studio::Studio;

const DEFAULT_VELOCITY: u8 = 100;
const OUT_OF_CLIP: &str = "Notes live inside the clip. Make the clip longer first.";
const NO_INSTRUMENT: &str =
    "No instrument on this track: add one from the browser to hear these notes";
const BAR_PADDING: f64 = 3_840.0;
const MIN_CONTENT: f64 = 15_360.0;

pub(super) struct Env {
    pub snap: SnapSettings,
    pub grid: GridMode,
    pub mac: bool,
    pub width: f64,
}

fn whole(value: f64) -> i64 {
    if value.is_nan() {
        0
    } else {
        value.round().clamp(-(MAX_TIME as f64), MAX_TIME as f64) as i64
    }
}

pub(super) fn has_instrument(project: &Project, track: TrackId) -> bool {
    let Some(found) = project
        .tracks()
        .iter()
        .find(|candidate| candidate.id == track)
    else {
        return false;
    };
    found.devices.iter().any(|device| {
        device.inner.as_ref().is_some_and(|suite| {
            suite
                .ports
                .iter()
                .any(|port| port.domain == PortDomain::Event && port.dir == PortDir::In)
        })
    })
}

#[derive(Clone, Debug)]
enum Gesture {
    Draw,
    Erase(BTreeSet<NoteId>),
    Move {
        base: Vec<Note>,
        delta: i64,
        keys: i32,
        copy: bool,
    },
    Resize {
        edge: ClipEdge,
        base: Vec<Note>,
        delta: i64,
    },
    Level {
        anchor: NoteId,
        base: Vec<Note>,
        value: u8,
    },
}

pub(super) struct NoteEditor {
    pub(super) selection: BTreeSet<NoteId>,
    pub(super) viewport: Viewport,
    pub(super) tool: NotesTool,
    default_length: Option<i64>,
    clip: Option<ClipId>,
    fitted: bool,
    center: Option<u8>,
    gesture: Option<Gesture>,
}

fn rows(clip: &NoteClip, ids: &BTreeSet<NoteId>) -> Vec<Note> {
    clip.notes()
        .iter()
        .filter(|note| ids.contains(&note.id))
        .copied()
        .collect()
}

fn moved(base: &[Note], delta: i64, keys: i32) -> Vec<Note> {
    base.iter()
        .map(|note| Note {
            start: Tick(note.start.0 + delta),
            key: (i32::from(note.key) + keys).clamp(0, 127) as u8,
            ..*note
        })
        .collect()
}

fn resized(base: &[Note], edge: ClipEdge, delta: i64) -> Vec<Note> {
    base.iter()
        .map(|note| match edge {
            ClipEdge::End => Note {
                length: Tick((note.length.0 + delta).max(1)),
                ..*note
            },
            ClipEdge::Start => Note {
                start: Tick(note.start.0 + delta),
                length: Tick((note.length.0 - delta).max(1)),
                ..*note
            },
        })
        .collect()
}

fn leveled(base: &[Note], anchor: NoteId, value: u8) -> Vec<Note> {
    let first = base
        .iter()
        .find(|note| note.id == anchor)
        .map_or(i32::from(value), |note| i32::from(note.velocity));
    let shift = i32::from(value) - first;
    base.iter()
        .map(|note| Note {
            velocity: (i32::from(note.velocity) + shift).clamp(1, 127) as u8,
            ..*note
        })
        .collect()
}

fn new_notes(base: &[Note]) -> Vec<NewNote> {
    base.iter()
        .map(|note| NewNote {
            start: note.start,
            length: note.length,
            key: note.key,
            velocity: note.velocity,
        })
        .collect()
}

fn failed(text: &str) -> Applied {
    Applied {
        message: Some(text.to_owned()),
        ..Applied::default()
    }
}

impl NoteEditor {
    pub(super) fn new() -> Self {
        Self {
            selection: BTreeSet::new(),
            viewport: Viewport {
                left: 0.0,
                scale: MAX_SCALE,
            },
            tool: NotesTool::default(),
            default_length: None,
            clip: None,
            fitted: false,
            center: None,
            gesture: None,
        }
    }

    pub(super) fn reset_project(&mut self) {
        *self = Self {
            tool: self.tool,
            default_length: self.default_length,
            ..Self::new()
        };
    }

    pub(super) fn view_tools(&self, snap_enabled: bool, shown: NotesToolSet) -> NotesTools {
        NotesTools {
            tool: self.tool,
            snap_enabled,
            default_length: self.default_length,
            shown,
        }
    }

    pub(super) fn cancel_gesture(&mut self) {
        self.gesture = None;
    }

    pub(super) fn holding(&self) -> bool {
        self.gesture.is_some()
    }

    pub(super) fn open(&mut self, project: &Project, clip: ClipId) {
        if self.clip == Some(clip) {
            return;
        }
        self.clip = Some(clip);
        self.selection.clear();
        self.gesture = None;
        self.fitted = false;
        let keys = project
            .note_clip(clip)
            .map(|found| found.notes().iter().map(|note| note.key));
        self.center = keys.map(|keys| {
            let (low, high) = keys.fold((127_u8, 0_u8), |(low, high), key| {
                (low.min(key), high.max(key))
            });
            if low > high {
                60
            } else {
                low + (high - low) / 2
            }
        });
    }

    pub(super) fn close(&mut self) {
        self.clip = None;
        self.selection.clear();
        self.gesture = None;
    }

    pub(super) fn take_center(&mut self) -> Option<u8> {
        self.center.take()
    }

    pub(super) fn prune(&mut self, project: &Project) {
        let Some(clip) = self.clip.and_then(|id| project.note_clip(id)) else {
            self.selection.clear();
            self.gesture = None;
            return;
        };
        let present: BTreeSet<NoteId> = clip.notes().iter().map(|note| note.id).collect();
        self.selection.retain(|id| present.contains(id));
    }

    pub(super) fn content(&self, project: &Project) -> f64 {
        let end = self
            .clip
            .and_then(|id| project.note_clip(id))
            .map_or(0.0, |clip| (clip.start.0 + clip.length.0) as f64);
        (end + BAR_PADDING).max(MIN_CONTENT)
    }

    pub(super) fn fit(&mut self, project: &Project, width: f64) {
        if self.fitted || width <= 0.0 {
            return;
        }
        let Some(clip) = self.clip.and_then(|id| project.note_clip(id)) else {
            return;
        };
        let span = clip.length.0 as f64 * 1.04;
        self.viewport = Viewport {
            left: (clip.start.0 as f64 - clip.length.0 as f64 * 0.02).max(0.0),
            scale: fit_scale(span.max(1.0), width),
        };
        self.fitted = true;
    }

    pub(super) fn step(&self, project: &Project, env: &Env, at: i64) -> i64 {
        let meter = project.meter_map().meter_at(Tick(at.clamp(0, MAX_TIME)));
        env.grid
            .effective(meter.beat().0, meter.bar().0, self.viewport.scale)
    }

    pub(super) fn hint(project: &Project, clip: &NoteClip) -> Option<&'static str> {
        (!has_instrument(project, clip.track)).then_some(NO_INSTRUMENT)
    }

    pub(super) fn looks(&self, clip: &NoteClip) -> Vec<NoteLook> {
        let origin = clip.start.0;
        let look = |note: &Note, id: u64, selected: bool, ghost: bool| NoteLook {
            id,
            start: origin + note.start.0,
            end: origin + note.start.0 + note.length.0,
            key: note.key,
            velocity: note.velocity,
            selected,
            ghost,
        };
        let mut shown = Vec::with_capacity(clip.notes().len());
        for note in clip.notes() {
            let selected = self.selection.contains(&note.id);
            let keeps = match (&self.gesture, selected) {
                (Some(Gesture::Move { copy, .. }), true) => *copy,
                (Some(Gesture::Resize { .. } | Gesture::Level { .. }), true) => false,
                (Some(Gesture::Erase(ids)), _) => !ids.contains(&note.id),
                _ => true,
            };
            if keeps {
                shown.push(look(note, note.id.0, selected, false));
            }
        }
        let preview = match &self.gesture {
            Some(Gesture::Move {
                base,
                delta,
                keys,
                copy,
                ..
            }) => Some((moved(base, *delta, *keys), *copy)),
            Some(Gesture::Resize {
                base, edge, delta, ..
            }) => Some((resized(base, *edge, *delta), false)),
            Some(Gesture::Level {
                base,
                anchor,
                value,
            }) => Some((leveled(base, *anchor, *value), false)),
            Some(Gesture::Draw | Gesture::Erase(_)) | None => None,
        };
        if let Some((rows, ghost)) = preview {
            for (index, note) in rows.iter().enumerate() {
                let id = if ghost {
                    u64::MAX - index as u64
                } else {
                    note.id.0
                };
                shown.push(look(note, id, true, ghost));
            }
        }
        shown
    }

    fn clip<'a>(&self, project: &'a Project) -> Option<&'a NoteClip> {
        self.clip.and_then(|id| project.note_clip(id))
    }

    fn select(&mut self, ids: impl IntoIterator<Item = NoteId>) {
        self.selection = ids.into_iter().collect();
    }

    fn commit(&mut self, studio: &mut Studio, command: Command, added: usize) -> Applied {
        let first = studio.project().next_id();
        let applied = studio.commit(command);
        if applied.changed && added > 0 {
            self.select((first..first + added as u64).map(NoteId));
        }
        applied
    }

    pub(super) fn act(&mut self, studio: &mut Studio, action: NoteAction, env: &Env) -> Applied {
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        match action {
            NoteAction::Tap { note, modifiers } => {
                let note = note.map(NoteId);
                if let Some(hit) =
                    note.and_then(|id| clip.notes().iter().find(|candidate| candidate.id == id))
                {
                    self.default_length = Some(hit.length.0);
                }
                self.tap(note, modifiers, env.mac);
                Applied::default()
            }
            NoteAction::Create { tick, key } => self.create(studio, env, whole(tick), key),
            NoteAction::Draw { phase, placement } => self.draw(studio, phase, placement),
            NoteAction::Erase { phase, note } => self.erase(studio, phase, note.map(NoteId)),
            NoteAction::SetTool { .. } | NoteAction::CustomizeTools { .. } => Applied::default(),
            NoteAction::Move {
                note,
                phase,
                delta_ticks,
                delta_keys,
                modifiers,
            } => self.drag_move(
                studio,
                env,
                (NoteId(note), phase),
                (whole(delta_ticks), delta_keys, modifiers),
            ),
            NoteAction::Resize {
                note,
                edge,
                phase,
                tick,
                modifiers,
            } => self.drag_resize(
                studio,
                env,
                (NoteId(note), edge, phase),
                (whole(tick), modifiers),
            ),
            NoteAction::DrawMarquee {
                tick_from,
                tick_to,
                key_from,
                key_to,
                additive,
            } => {
                self.marquee(
                    studio.project(),
                    (whole(tick_from), whole(tick_to)),
                    (key_from, key_to),
                    additive,
                );
                Applied::default()
            }
            NoteAction::Marquee {
                tick_from,
                tick_to,
                key_from,
                key_to,
                modifiers,
            } => {
                self.marquee(
                    studio.project(),
                    (whole(tick_from), whole(tick_to)),
                    (key_from, key_to),
                    modifiers.shift || modifiers.primary_for(env.mac),
                );
                Applied::default()
            }
            NoteAction::Velocity {
                note,
                velocity,
                phase,
            } => self.velocity(studio, NoteId(note), velocity, phase),
            NoteAction::Zoom { anchor_px, factor } => {
                let content = self.content(studio.project());
                self.viewport =
                    self.viewport
                        .zoom_at(f64::from(anchor_px), factor, content, env.width);
                Applied::default()
            }
            NoteAction::ScrollTimeline { left_ticks } => {
                let content = self.content(studio.project());
                self.viewport = Viewport {
                    left: left_ticks,
                    scale: self.viewport.scale,
                }
                .clamped(content, env.width);
                Applied::default()
            }
        }
    }

    fn tap(&mut self, note: Option<NoteId>, modifiers: Modifiers, mac: bool) {
        let additive = modifiers.shift || modifiers.primary_for(mac);
        match note {
            Some(id) if modifiers.primary_for(mac) => {
                if !self.selection.remove(&id) {
                    self.selection.insert(id);
                }
            }
            Some(id) if modifiers.shift => {
                self.selection.insert(id);
            }
            Some(id) => self.select([id]),
            None if !additive => self.selection.clear(),
            None => {}
        }
    }

    fn create(&mut self, studio: &mut Studio, env: &Env, tick: i64, key: u8) -> Applied {
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        let (start, length, id) = (clip.start.0, clip.length.0, clip.id);
        let step = self.step(studio.project(), env, tick).max(1);
        let relative = tick - start;
        let at = if env.snap.enabled {
            relative.div_euclid(step) * step
        } else {
            relative
        };
        if at < 0 || at >= length {
            return failed(OUT_OF_CLIP);
        }
        let held = step.min(length - at).max(1);
        let notes = vec![NewNote {
            start: Tick(at),
            length: Tick(held),
            key: key.min(127),
            velocity: DEFAULT_VELOCITY,
        }];
        self.commit(studio, Command::AddNotes { clip: id, notes }, 1)
    }

    fn draw(
        &mut self,
        studio: &mut Studio,
        phase: ControlPhase,
        placement: Option<NotePlacement>,
    ) -> Applied {
        match phase {
            ControlPhase::Begin => self.gesture = Some(Gesture::Draw),
            ControlPhase::Update => {}
            ControlPhase::Cancel => {
                if matches!(self.gesture, Some(Gesture::Draw)) {
                    self.cancel_gesture();
                }
            }
            ControlPhase::End if !matches!(self.gesture, Some(Gesture::Draw)) => {}
            ControlPhase::Instant | ControlPhase::End => {
                if phase == ControlPhase::End {
                    self.cancel_gesture();
                }
                let Some(placement) = placement else {
                    return failed(OUT_OF_CLIP);
                };
                let Some(clip) = self.clip(studio.project()) else {
                    return Applied::default();
                };
                let start = placement.start - clip.start.0;
                if !(0..clip.length.0).contains(&start) {
                    return failed(OUT_OF_CLIP);
                }
                let notes = vec![NewNote {
                    start: Tick(start),
                    length: Tick(placement.length.clamp(1, clip.length.0 - start)),
                    key: placement.key,
                    velocity: placement.velocity,
                }];
                return self.commit(
                    studio,
                    Command::AddNotes {
                        clip: clip.id,
                        notes,
                    },
                    1,
                );
            }
        }
        Applied::default()
    }

    fn erase(&mut self, studio: &mut Studio, phase: ControlPhase, note: Option<NoteId>) -> Applied {
        let ids = match phase {
            ControlPhase::Instant => note.into_iter().collect(),
            ControlPhase::Begin => {
                self.gesture = Some(Gesture::Erase(note.into_iter().collect()));
                return Applied::default();
            }
            ControlPhase::Update => {
                if let Some(Gesture::Erase(ids)) = &mut self.gesture {
                    ids.extend(note);
                }
                return Applied::default();
            }
            ControlPhase::Cancel => {
                if matches!(self.gesture, Some(Gesture::Erase(_))) {
                    self.cancel_gesture();
                }
                return Applied::default();
            }
            ControlPhase::End => {
                let Some(Gesture::Erase(mut ids)) = self.gesture.take() else {
                    return Applied::default();
                };
                ids.extend(note);
                ids
            }
        };
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        let present: Vec<_> = clip
            .notes()
            .iter()
            .map(|note| note.id)
            .filter(|id| ids.contains(id))
            .collect();
        if present.is_empty() {
            return Applied::default();
        }
        let applied = studio.commit(Command::RemoveNotes {
            clip: clip.id,
            ids: present,
        });
        if applied.changed {
            self.selection.retain(|id| !ids.contains(id));
        }
        applied
    }

    fn drag_move(
        &mut self,
        studio: &mut Studio,
        env: &Env,
        (anchor, phase): (NoteId, DragPhase),
        (ticks, keys, modifiers): (i64, i32, Modifiers),
    ) -> Applied {
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        if phase == DragPhase::Begin {
            if !self.selection.contains(&anchor) {
                self.select([anchor]);
            }
            let base = rows(clip, &self.selection);
            if !base.iter().any(|note| note.id == anchor) {
                return Applied::default();
            }
            self.gesture = Some(Gesture::Move {
                base,
                delta: 0,
                keys: 0,
                copy: false,
            });
        }
        let Some(Gesture::Move { base, .. }) = &self.gesture else {
            return Applied::default();
        };
        let origin = clip.start.0;
        let first = base
            .iter()
            .find(|note| note.id == anchor)
            .map_or(0, |n| n.start.0);
        let step = self.step(studio.project(), env, origin + first);
        let held = origin + first;
        let target = snap(held + ticks, step, &[], env.snap, modifiers.shift);
        let lowest = -base.iter().map(|note| note.start.0).min().unwrap_or(0);
        let highest = clip.length.0 - 1 - base.iter().map(|note| note.start.0).max().unwrap_or(0);
        let delta = (target - held).clamp(lowest, highest.max(lowest));
        let low_key = base
            .iter()
            .map(|note| i32::from(note.key))
            .min()
            .unwrap_or(0);
        let high_key = base
            .iter()
            .map(|note| i32::from(note.key))
            .max()
            .unwrap_or(0);
        let shift = keys.clamp(-low_key, 127 - high_key);
        let copy = if env.mac {
            modifiers.alt
        } else {
            modifiers.control
        };
        let clip_id = clip.id;
        let base = base.clone();
        self.gesture = Some(Gesture::Move {
            base: base.clone(),
            delta,
            keys: shift,
            copy,
        });
        match phase {
            DragPhase::Begin | DragPhase::Update => Applied::default(),
            DragPhase::Cancel => {
                self.gesture = None;
                Applied::default()
            }
            DragPhase::End => {
                self.gesture = None;
                if delta == 0 && shift == 0 && !copy {
                    return Applied::default();
                }
                let rows = moved(&base, delta, shift);
                if copy {
                    let count = rows.len();
                    let notes = new_notes(&rows);
                    let command = Command::AddNotes {
                        clip: clip_id,
                        notes,
                    };
                    return self.commit(studio, command, count);
                }
                let command = Command::EditNotes {
                    clip: clip_id,
                    notes: rows,
                };
                studio.commit(command)
            }
        }
    }

    fn drag_resize(
        &mut self,
        studio: &mut Studio,
        env: &Env,
        (anchor, edge, phase): (NoteId, ClipEdge, DragPhase),
        (tick, modifiers): (i64, Modifiers),
    ) -> Applied {
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        if phase == DragPhase::Begin {
            if !self.selection.contains(&anchor) {
                self.select([anchor]);
            }
            let base = rows(clip, &self.selection);
            if !base.iter().any(|note| note.id == anchor) {
                return Applied::default();
            }
            self.gesture = Some(Gesture::Resize {
                edge,
                base,
                delta: 0,
            });
        }
        let Some(Gesture::Resize { base, .. }) = &self.gesture else {
            return Applied::default();
        };
        let origin = clip.start.0;
        let first = base
            .iter()
            .find(|note| note.id == anchor)
            .copied()
            .unwrap_or(base[0]);
        let held = match edge {
            ClipEdge::End => origin + first.start.0 + first.length.0,
            ClipEdge::Start => origin + first.start.0,
        };
        let step = self.step(studio.project(), env, held);
        let target = snap(tick, step, &[], env.snap, modifiers.shift);
        let (lowest, highest) = match edge {
            ClipEdge::End => (
                1 - base.iter().map(|note| note.length.0).min().unwrap_or(1),
                clip.length.0
                    - base
                        .iter()
                        .map(|note| note.start.0 + note.length.0)
                        .max()
                        .unwrap_or(0),
            ),
            ClipEdge::Start => (
                -base.iter().map(|note| note.start.0).min().unwrap_or(0),
                base.iter().map(|note| note.length.0).min().unwrap_or(1) - 1,
            ),
        };
        let delta = (target - held).clamp(lowest, highest.max(lowest));
        let clip_id = clip.id;
        let base = base.clone();
        self.gesture = Some(Gesture::Resize {
            edge,
            base: base.clone(),
            delta,
        });
        match phase {
            DragPhase::Begin | DragPhase::Update => Applied::default(),
            DragPhase::Cancel => {
                self.gesture = None;
                Applied::default()
            }
            DragPhase::End => {
                self.gesture = None;
                if delta == 0 {
                    return Applied::default();
                }
                let notes = resized(&base, edge, delta);
                let length = notes
                    .iter()
                    .find(|note| note.id == anchor)
                    .map(|note| note.length.0);
                let applied = studio.commit(Command::EditNotes {
                    clip: clip_id,
                    notes,
                });
                if applied.changed {
                    self.default_length = length.or(self.default_length);
                }
                applied
            }
        }
    }

    fn marquee(
        &mut self,
        project: &Project,
        (from, to): (i64, i64),
        (low, high): (u8, u8),
        additive: bool,
    ) {
        let Some(clip) = self.clip(project) else {
            return;
        };
        let origin = clip.start.0;
        let inside = clip.notes().iter().filter(|note| {
            let start = origin + note.start.0;
            start < to && start + note.length.0 > from && (low..=high).contains(&note.key)
        });
        let found: Vec<NoteId> = inside.map(|note| note.id).collect();
        if additive {
            self.selection.extend(found);
        } else {
            self.select(found);
        }
    }

    fn velocity(
        &mut self,
        studio: &mut Studio,
        anchor: NoteId,
        value: u8,
        phase: ControlPhase,
    ) -> Applied {
        let Some(clip) = self.clip(studio.project()) else {
            return Applied::default();
        };
        let clip_id = clip.id;
        let value = value.clamp(1, 127);
        let base = || {
            let group: BTreeSet<NoteId> = if self.selection.contains(&anchor) {
                self.selection.clone()
            } else {
                BTreeSet::from([anchor])
            };
            rows(clip, &group)
        };
        match phase {
            ControlPhase::Instant => {
                let group = base();
                let notes = leveled(&group, anchor, value);
                studio.commit(Command::EditNotes {
                    clip: clip_id,
                    notes,
                })
            }
            ControlPhase::Begin => {
                let group = base();
                if !self.selection.contains(&anchor) {
                    self.select([anchor]);
                }
                self.gesture = Some(Gesture::Level {
                    anchor,
                    base: group,
                    value,
                });
                Applied::default()
            }
            ControlPhase::Update => {
                if let Some(Gesture::Level { value: held, .. }) = &mut self.gesture {
                    *held = value;
                }
                Applied::default()
            }
            ControlPhase::End => {
                let Some(Gesture::Level { base, .. }) = self.gesture.take() else {
                    return Applied::default();
                };
                let notes = leveled(&base, anchor, value);
                studio.commit(Command::EditNotes {
                    clip: clip_id,
                    notes,
                })
            }
            ControlPhase::Cancel => {
                self.gesture = None;
                Applied::default()
            }
        }
    }

    pub(super) fn key(
        &mut self,
        studio: &mut Studio,
        action: AppAction,
        env: &Env,
    ) -> Option<Applied> {
        let clip = self.clip(studio.project())?;
        let clip_id = clip.id;
        let length = clip.length.0;
        let origin = clip.start.0;
        let chosen = rows(clip, &self.selection);
        let all: Vec<NoteId> = clip.notes().iter().map(|note| note.id).collect();
        match action {
            AppAction::SelectAll if !all.is_empty() => {
                self.select(all);
                Some(Applied::default())
            }
            AppAction::Escape if !self.selection.is_empty() => {
                self.selection.clear();
                Some(Applied::default())
            }
            AppAction::DeleteSelection if !chosen.is_empty() => {
                let ids = chosen.iter().map(|note| note.id).collect();
                self.selection.clear();
                let command = Command::RemoveNotes { clip: clip_id, ids };
                Some(studio.commit(command))
            }
            AppAction::DuplicateSelection if !chosen.is_empty() => {
                let first = chosen.iter().map(|note| note.start.0).min().unwrap_or(0);
                let last = chosen
                    .iter()
                    .map(|note| note.start.0 + note.length.0)
                    .max()
                    .unwrap_or(0);
                let span = (last - first).max(1);
                if chosen.iter().any(|note| note.start.0 + span >= length) {
                    return Some(failed(OUT_OF_CLIP));
                }
                let rows = moved(&chosen, span, 0);
                let count = rows.len();
                let command = Command::AddNotes {
                    clip: clip_id,
                    notes: new_notes(&rows),
                };
                Some(self.commit(studio, command, count))
            }
            AppAction::SelectClipPrev { .. } | AppAction::SelectClipNext { .. }
                if !chosen.is_empty() =>
            {
                let forward = matches!(action, AppAction::SelectClipNext { .. });
                let step = self.step(studio.project(), env, origin);
                let lowest = -chosen.iter().map(|note| note.start.0).min().unwrap_or(0);
                let highest =
                    length - 1 - chosen.iter().map(|note| note.start.0).max().unwrap_or(0);
                let delta = (if forward { step } else { -step }).clamp(lowest, highest.max(lowest));
                if delta == 0 {
                    return Some(Applied::default());
                }
                let command = Command::EditNotes {
                    clip: clip_id,
                    notes: moved(&chosen, delta, 0),
                };
                Some(studio.commit(command))
            }
            AppAction::SelectTrackAbove | AppAction::SelectTrackBelow if !chosen.is_empty() => {
                let up = action == AppAction::SelectTrackAbove;
                let low = chosen
                    .iter()
                    .map(|note| i32::from(note.key))
                    .min()
                    .unwrap_or(0);
                let high = chosen
                    .iter()
                    .map(|note| i32::from(note.key))
                    .max()
                    .unwrap_or(0);
                let wanted = if up { 1 } else { -1 };
                let keys = wanted.clamp(-low, 127 - high);
                if keys == 0 {
                    return Some(Applied::default());
                }
                let command = Command::EditNotes {
                    clip: clip_id,
                    notes: moved(&chosen, 0, keys),
                };
                Some(studio.commit(command))
            }
            _ => None,
        }
    }
}
