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
struct Resize {
    item: Item,
    end: i64,
}

#[derive(Default)]
pub(super) struct NoteClips {
    pub(super) selection: BTreeSet<ClipId>,
    implicit: Option<TrackId>,
    gesture: Option<Resize>,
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

    pub(super) fn prune(&mut self, project: &Project, selected_track: Option<TrackId>) {
        self.selection.retain(|id| project.note_clip(*id).is_some());
        if self.selection.is_empty() || self.implicit != selected_track {
            self.implicit = None;
        }
        let stale = self
            .gesture
            .as_ref()
            .is_some_and(|resize| project.note_clip(resize.item.clip.id).is_none());
        if stale {
            self.gesture = None;
        }
    }

    pub(super) fn is_clear(&self) -> bool {
        self.selection.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.selection.clear();
        self.implicit = None;
    }

    pub(super) fn select_only(&mut self, clip: ClipId, track: TrackId) {
        self.selection = BTreeSet::from([clip]);
        self.implicit = Some(track);
    }

    pub(super) fn implicit_track(&self) -> Option<TrackId> {
        self.implicit
    }

    pub(super) fn overlay(&self, view: &mut ArrangementView) {
        for clip in &mut view.clips {
            if self.selection.contains(&ClipId(clip.id)) {
                clip.selected = true;
            }
        }
        if let Some(Resize { item, end }) = &self.gesture {
            view.ghosts.push(Ghost {
                track: item.row,
                start: item.clip.start.0,
                end: *end,
                copy: false,
            });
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
                let mut handled = Handled::quiet();
                if !self.selection.contains(&id) {
                    self.selection = BTreeSet::from([id]);
                    studio.anchor_on(id);
                    handled.track = studio.project().note_clip(id).map(|found| found.track);
                    self.implicit = handled.track;
                }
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
            self.implicit = handled.track;
        }
        handled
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
            self.gesture = Some(Resize { item, end });
        }
        let Some(Resize { item, .. }) = &self.gesture else {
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
        self.gesture = Some(Resize {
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
                let running = self.gesture.take().is_some() || studio.editor().busy();
                if !running {
                    self.clear();
                }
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
                let applied = studio.commit(Command::Batch(removals));
                if applied.changed {
                    self.selection.clear();
                }
                Some(applied)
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
