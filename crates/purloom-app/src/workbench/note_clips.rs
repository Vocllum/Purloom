use std::collections::BTreeSet;

use purloom_core::{Clip, ClipId, Command, NoteClip, Project, Tick, TrackId, MAX_TIME};
use purloom_gfx::Point;
use purloom_ui::timeline::snap;
use purloom_ui::views::{
    ArrangementAction, ArrangementView, ClipEdge, ContextTarget, DragPhase, Ghost,
};
use purloom_ui::Modifiers;

use crate::editor::{AppAction, Applied, ViewContext};
use crate::studio::Studio;

const NO_ROOM: &str = "The copy would run past the end of the project.";

fn whole(value: f64) -> i64 {
    if value.is_nan() {
        0
    } else {
        value.round().clamp(-(MAX_TIME as f64), MAX_TIME as f64) as i64
    }
}

#[derive(Clone, Debug)]
struct Item {
    clip: NoteClip,
    row: usize,
}

#[derive(Clone, Debug)]
enum Gesture {
    Move {
        items: Vec<Item>,
        delta: i64,
        rows: i64,
        copy: bool,
    },
    Trim {
        item: Item,
        end: i64,
    },
}

#[derive(Default)]
pub(super) struct NoteClips {
    pub(super) selection: BTreeSet<ClipId>,
    gesture: Option<Gesture>,
}

pub(super) struct Handled {
    pub(super) applied: Applied,
    pub(super) track: Option<TrackId>,
    pub(super) menu: Option<(ClipId, Point)>,
}

impl Handled {
    fn quiet() -> Self {
        Self {
            applied: Applied::default(),
            track: None,
            menu: None,
        }
    }
}

fn items_of(project: &Project, ids: &BTreeSet<ClipId>) -> Vec<Item> {
    let rows: std::collections::HashMap<TrackId, usize> = project
        .tracks()
        .iter()
        .enumerate()
        .map(|(row, track)| (track.id, row))
        .collect();
    ids.iter()
        .filter_map(|id| {
            let clip = project.note_clip(*id)?.clone();
            let row = *rows.get(&clip.track)?;
            Some(Item { clip, row })
        })
        .collect()
}

fn copy_commands(items: &[(TrackId, i64, &NoteClip)]) -> Vec<Command> {
    items
        .iter()
        .map(|(track, start, source)| Command::DuplicateNoteClip {
            id: source.id,
            track: *track,
            start: Tick(*start),
        })
        .collect()
}

fn created_note_clips(project: &Project, created: &[u64]) -> BTreeSet<ClipId> {
    created
        .iter()
        .map(|id| ClipId(*id))
        .filter(|id| project.note_clip(*id).is_some())
        .collect()
}

impl NoteClips {
    pub(super) fn owns(project: &Project, id: u64) -> bool {
        project.note_clip(ClipId(id)).is_some()
    }

    pub(super) fn prune(&mut self, project: &Project) {
        self.selection.retain(|id| project.note_clip(*id).is_some());
        let stale = match &self.gesture {
            Some(Gesture::Move { items, .. }) => items
                .iter()
                .any(|item| project.note_clip(item.clip.id).is_none()),
            Some(Gesture::Trim { item, .. }) => project.note_clip(item.clip.id).is_none(),
            None => false,
        };
        if stale {
            self.gesture = None;
        }
    }

    pub(super) fn is_clear(&self) -> bool {
        self.selection.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.selection.clear();
    }

    pub(super) fn overlay(&self, view: &mut ArrangementView) {
        for clip in &mut view.clips {
            if self.selection.contains(&ClipId(clip.id)) {
                clip.selected = true;
            }
        }
        match &self.gesture {
            Some(Gesture::Move {
                items,
                delta,
                rows,
                copy,
                ..
            }) => {
                let tracks = view.tracks.len() as i64;
                for item in items {
                    let row = (item.row as i64 + rows).clamp(0, (tracks - 1).max(0));
                    let start = item.clip.start.0 + delta;
                    view.ghosts.push(Ghost {
                        track: row as usize,
                        start,
                        end: start + item.clip.length.0,
                        copy: *copy,
                    });
                    if !copy {
                        for clip in view.clips.iter_mut().filter(|c| c.id == item.clip.id.0) {
                            clip.dimmed = true;
                        }
                    }
                }
            }
            Some(Gesture::Trim { item, end }) => {
                view.ghosts.push(Ghost {
                    track: item.row,
                    start: item.clip.start.0,
                    end: *end,
                    copy: false,
                });
            }
            None => {}
        }
    }

    pub(super) fn handle(
        &mut self,
        studio: &mut Studio,
        action: ArrangementAction,
        ctx: &ViewContext,
    ) -> Option<Handled> {
        match action {
            ArrangementAction::ClickClip { clip, modifiers } if self.owned(studio, clip) => {
                let id = ClipId(clip);
                let handled = self.click(studio.project(), id, modifiers, ctx.mac);
                if self.selection.contains(&id) {
                    studio.anchor_on(id);
                }
                Some(handled)
            }
            ArrangementAction::ClipDrag {
                clip,
                phase,
                delta_ticks,
                delta_rows,
                modifiers,
            } if self.owned(studio, clip) => {
                let input = (whole(delta_ticks), delta_rows, modifiers);
                Some(self.drag(studio, ctx, (ClipId(clip), phase), input))
            }
            ArrangementAction::Trim {
                clip,
                edge,
                phase,
                tick,
                modifiers,
            } if self.owned(studio, clip) => {
                let input = (whole(tick), modifiers);
                Some(self.trim(studio, ctx, (ClipId(clip), edge, phase), input))
            }
            ArrangementAction::ContextMenu {
                target: ContextTarget::Clip(clip),
                at,
            } if self.owned(studio, clip) => {
                let id = ClipId(clip);
                if !self.selection.contains(&id) {
                    self.selection = BTreeSet::from([id]);
                    studio.anchor_on(id);
                }
                let mut handled = Handled::quiet();
                handled.menu = Some((id, at));
                Some(handled)
            }
            _ => None,
        }
    }

    fn owned(&self, studio: &Studio, clip: u64) -> bool {
        Self::owns(studio.project(), clip)
    }

    fn click(
        &mut self,
        project: &Project,
        clip: ClipId,
        modifiers: Modifiers,
        mac: bool,
    ) -> Handled {
        let mut handled = Handled::quiet();
        if modifiers.primary_for(mac) {
            if !self.selection.remove(&clip) {
                self.selection.insert(clip);
            }
        } else if modifiers.shift {
            self.selection.insert(clip);
        } else {
            self.selection = BTreeSet::from([clip]);
            handled.track = project.note_clip(clip).map(|found| found.track);
        }
        handled
    }

    fn drag(
        &mut self,
        studio: &mut Studio,
        ctx: &ViewContext,
        (anchor, phase): (ClipId, DragPhase),
        (ticks, rows, modifiers): (i64, i32, Modifiers),
    ) -> Handled {
        if phase == DragPhase::Begin && !self.selection.contains(&anchor) {
            self.selection = BTreeSet::from([anchor]);
            studio.anchor_on(anchor);
        }
        let project = studio.project();
        if phase == DragPhase::Begin {
            let items = items_of(project, &self.selection);
            if !items.iter().any(|item| item.clip.id == anchor) {
                return Handled::quiet();
            }
            self.gesture = Some(Gesture::Move {
                items,
                delta: 0,
                rows: 0,
                copy: false,
            });
        }
        let Some(Gesture::Move { items, .. }) = &self.gesture else {
            return Handled::quiet();
        };
        let held = items
            .iter()
            .find(|item| item.clip.id == anchor)
            .map_or(0, |item| item.clip.start.0);
        let meter = project.meter_map().meter_at(Tick(held.clamp(0, MAX_TIME)));
        let step = ctx
            .grid
            .effective(meter.beat().0, meter.bar().0, ctx.viewport.scale);
        let settings = studio.editor().snap;
        let target = snap(held + ticks, step, &[], settings, modifiers.shift);
        let lowest = -items
            .iter()
            .map(|item| item.clip.start.0)
            .min()
            .unwrap_or(0);
        let latest = items
            .iter()
            .map(|item| item.clip.start.0 + item.clip.length.0)
            .max()
            .unwrap_or(0);
        let delta = (target - held).clamp(lowest, (MAX_TIME - latest).max(lowest));
        let top = items.iter().map(|item| item.row as i64).min().unwrap_or(0);
        let bottom = items.iter().map(|item| item.row as i64).max().unwrap_or(0);
        let tracks = project.tracks().len() as i64;
        let moved_rows = i64::from(rows).clamp(-top, (tracks - 1 - bottom).max(0));
        let copy = if ctx.mac {
            modifiers.alt
        } else {
            modifiers.control
        };
        let items = items.clone();
        self.gesture = Some(Gesture::Move {
            items: items.clone(),
            delta,
            rows: moved_rows,
            copy,
        });
        match phase {
            DragPhase::Begin | DragPhase::Update => Handled::quiet(),
            DragPhase::Cancel => {
                self.gesture = None;
                Handled::quiet()
            }
            DragPhase::End => {
                self.gesture = None;
                Handled {
                    applied: self.finish_move(studio, &items, (delta, moved_rows, copy)),
                    track: None,
                    menu: None,
                }
            }
        }
    }

    fn finish_move(
        &mut self,
        studio: &mut Studio,
        items: &[Item],
        (delta, rows, copy): (i64, i64, bool),
    ) -> Applied {
        if delta == 0 && rows == 0 && !copy {
            return Applied::default();
        }
        let tracks = studio.project().tracks();
        let placed: Option<Vec<(TrackId, i64, &NoteClip)>> = items
            .iter()
            .map(|item| {
                let row = usize::try_from(item.row as i64 + rows).ok()?;
                let track = tracks.get(row)?.id;
                Some((track, item.clip.start.0 + delta, &item.clip))
            })
            .collect();
        let Some(placed) = placed else {
            return Applied::default();
        };
        if copy {
            let commands = copy_commands(&placed);
            let applied = studio.commit(Command::Batch(commands));
            if applied.changed {
                self.selection = created_note_clips(studio.project(), &applied.changes.created);
            }
            return applied;
        }
        let moves = placed
            .iter()
            .zip(items)
            .map(|((track, start, _), item)| Command::MoveNoteClipTo {
                id: item.clip.id,
                track: *track,
                start: Tick(*start),
            })
            .collect();
        studio.commit(Command::Batch(moves))
    }

    fn trim(
        &mut self,
        studio: &mut Studio,
        ctx: &ViewContext,
        (clip, edge, phase): (ClipId, ClipEdge, DragPhase),
        (tick, modifiers): (i64, Modifiers),
    ) -> Handled {
        if edge == ClipEdge::Start {
            return Handled::quiet();
        }
        let project = studio.project();
        if phase == DragPhase::Begin {
            let items = items_of(project, &BTreeSet::from([clip]));
            let Some(item) = items.into_iter().next() else {
                return Handled::quiet();
            };
            let end = item.clip.start.0 + item.clip.length.0;
            self.gesture = Some(Gesture::Trim { item, end });
        }
        let Some(Gesture::Trim { item, .. }) = &self.gesture else {
            return Handled::quiet();
        };
        let item = item.clone();
        let start = item.clip.start.0;
        let meter = project.meter_map().meter_at(Tick(start.clamp(0, MAX_TIME)));
        let step = ctx
            .grid
            .effective(meter.beat().0, meter.bar().0, ctx.viewport.scale);
        let settings = studio.editor().snap;
        let end = snap(tick, step, &[], settings, modifiers.shift).clamp(start + 1, MAX_TIME);
        self.gesture = Some(Gesture::Trim {
            item: item.clone(),
            end,
        });
        match phase {
            DragPhase::Begin | DragPhase::Update => Handled::quiet(),
            DragPhase::Cancel => {
                self.gesture = None;
                Handled::quiet()
            }
            DragPhase::End => {
                self.gesture = None;
                let length = end - start;
                if length == item.clip.length.0 {
                    return Handled::quiet();
                }
                let command = Command::ResizeNoteClip {
                    id: item.clip.id,
                    length: Tick(length),
                };
                Handled {
                    applied: studio.commit(command),
                    track: None,
                    menu: None,
                }
            }
        }
    }

    pub(super) fn marquee(
        &mut self,
        studio: &mut Studio,
        ticks: (f64, f64),
        rows: (usize, usize),
        additive: bool,
    ) {
        let project = studio.project();
        let (low, high) = (ticks.0.min(ticks.1), ticks.0.max(ticks.1));
        let tracks = project.tracks();
        if low.is_nan() || high.is_nan() || low >= high || tracks.is_empty() {
            return;
        }
        let first = rows.0.min(rows.1);
        let last = rows.0.max(rows.1).min(tracks.len() - 1);
        if first > last {
            return;
        }
        let found: Vec<ClipId> = tracks[first..=last]
            .iter()
            .flat_map(|track| project.track_note_clips(track.id))
            .filter(|clip| {
                (clip.start.0 as f64) < high && (clip.start.0 + clip.length.0) as f64 > low
            })
            .map(|clip| clip.id)
            .collect();
        let lead = found.last().copied();
        if additive {
            self.selection.extend(found);
        } else {
            self.selection = found.into_iter().collect();
        }
        if let Some(lead) = lead {
            studio.anchor_on(lead);
        }
    }

    pub(super) fn select_all(&mut self, project: &Project) {
        self.selection = project.note_clips().keys().copied().collect();
    }

    pub(super) fn perform(
        &mut self,
        studio: &mut Studio,
        action: AppAction,
        ctx: &ViewContext,
    ) -> Option<Applied> {
        match action {
            AppAction::SelectAll => {
                if studio.editor().selection().tracks.is_empty() {
                    self.select_all(studio.project());
                } else {
                    self.clear();
                }
                return None;
            }
            AppAction::Escape => {
                self.gesture = None;
                self.clear();
                return None;
            }
            _ => {}
        }
        if self.selection.is_empty() {
            return None;
        }
        let project = studio.project();
        let chosen = items_of(project, &self.selection);
        let audio: Vec<Clip> = studio
            .editor()
            .selection()
            .clips
            .iter()
            .filter_map(|id| project.clips().get(id).copied())
            .collect();
        match action {
            AppAction::DeleteSelection => {
                let mut removals: Vec<Command> = audio
                    .iter()
                    .map(|clip| Command::RemoveClip { id: clip.id })
                    .collect();
                removals.extend(
                    chosen
                        .iter()
                        .map(|item| Command::RemoveNoteClip { id: item.clip.id }),
                );
                self.selection.clear();
                Some(studio.commit(Command::Batch(removals)))
            }
            AppAction::DuplicateSelection => {
                let audio_end = |clip: &Clip| project.clip_end(clip.id).map(|end| end.0);
                let first = chosen
                    .iter()
                    .map(|item| item.clip.start.0)
                    .chain(audio.iter().map(|clip| clip.start.0))
                    .min()?;
                let last = chosen
                    .iter()
                    .map(|item| item.clip.start.0 + item.clip.length.0)
                    .chain(audio.iter().filter_map(audio_end))
                    .max()?;
                let span = last - first;
                if last + span > MAX_TIME {
                    return Some(Applied {
                        message: Some(NO_ROOM.to_owned()),
                        ..Applied::default()
                    });
                }
                let tracks = project.tracks();
                let placed: Vec<(TrackId, i64, &NoteClip)> = chosen
                    .iter()
                    .filter_map(|item| {
                        let track = tracks.get(item.row)?.id;
                        Some((track, item.clip.start.0 + span, &item.clip))
                    })
                    .collect();
                let mut commands = copy_commands(&placed);
                commands.extend(audio.iter().map(|clip| Command::AddClip {
                    track: clip.track,
                    asset: clip.asset,
                    start: Tick(clip.start.0 + span),
                    source_offset: clip.source_offset,
                    source_frames: clip.source_frames,
                }));
                let play = studio.editor().play_start();
                let applied = studio.commit(Command::Batch(commands));
                if applied.changed {
                    let project = studio.project();
                    self.selection = created_note_clips(project, &applied.changes.created);
                    let made: Vec<u64> = applied
                        .changes
                        .created
                        .iter()
                        .copied()
                        .filter(|id| project.clips().contains_key(&ClipId(*id)))
                        .collect();
                    if let Some(last) = self.selection.last().copied() {
                        studio.anchor_on(last);
                    }
                    let mut modifiers = Modifiers::default();
                    for (index, clip) in made.into_iter().enumerate() {
                        modifiers.shift = index > 0;
                        let click = ArrangementAction::ClickClip { clip, modifiers };
                        studio.apply(click, *ctx);
                    }
                    studio.set_play_start(play.0 as f64);
                }
                Some(applied)
            }
            _ => None,
        }
    }
}
