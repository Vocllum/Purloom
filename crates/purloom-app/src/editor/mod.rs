mod actions;
mod commit;
mod connections;
mod drag;
mod edits;
mod geometry;
mod loops;
mod mix;
mod navigate;
mod params;
pub mod registry;
mod selection;
mod shortcuts_config;
mod tracks;
mod trim;

use std::collections::BTreeSet;
use std::fmt::Display;

use purloom_core::{ChangeSet, ClipId, Command, History, Project, Tick, TrackId, MAX_TIME};
use purloom_gfx::Point;
use purloom_ui::timeline::{GridMode, SnapSettings, Viewport};
use purloom_ui::views::{
    ArrangementAction as Action, ArrangementView, ClipEdge, ContextTarget, DragPhase, Ghost,
};
use purloom_ui::Modifiers;

use crate::workbench::display_text;
pub use actions::AppAction;
use drag::Drag;
use geometry::whole;
use loops::LoopDrag;
use mix::Control;
pub use registry::{
    key_actions, resolve, resolve_for, ActionAvailability, ActionChord, ActionContext,
    ActionDescriptor, ActionHandlerKind, ActionId, ActionKey, ActionRegistry, ActionScope,
    ActionTrigger, ArrangementTool, DisplacedDefault, MenuPath, MouseButton, RegistryError,
    TriggerConflict, TriggerParseError, WorkbenchAction,
};
pub(crate) use registry::{DIGITS, LETTERS};
pub use selection::Selection;
pub use shortcuts_config::{shortcut_path, ShortcutConfigError};
use trim::Trim;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewContext {
    pub viewport: Viewport,
    pub width_px: f64,
    pub grid: GridMode,
    pub mac: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Applied {
    pub changed: bool,
    pub changes: ChangeSet,
    pub message: Option<String>,
    pub deferred: Option<AppAction>,
}

impl Applied {
    pub(crate) fn failed(error: &dyn Display) -> Self {
        let message = Some(display_text(&error.to_string()));
        Self {
            message,
            ..Self::default()
        }
    }

    fn merged(self, later: Self) -> Self {
        let mut changes = self.changes;
        changes.merge(later.changes);
        Self {
            changed: self.changed || later.changed,
            changes,
            message: later.message.or(self.message),
            deferred: later.deferred.or(self.deferred),
        }
    }
}

#[derive(Clone, Copy)]
struct Scene<'a> {
    project: &'a Project,
    ctx: &'a ViewContext,
    snap: SnapSettings,
}

#[derive(Clone, Copy)]
struct Input {
    ticks: f64,
    rows: i32,
    modifiers: Modifiers,
}

#[derive(Default)]
struct Preview {
    ghosts: Vec<Ghost>,
    guide: Option<i64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Move(ClipId),
    Trim(ClipId, ClipEdge),
}

enum Gesture {
    Move(Drag),
    Trim(Trim),
}

impl Gesture {
    fn begin(
        project: &Project,
        (selection, anchor): (&mut Selection, &mut Option<ClipId>),
        key: Key,
    ) -> Option<Self> {
        match key {
            Key::Move(clip) => {
                let audio = project.clips().contains_key(&clip);
                if !audio && project.note_clip(clip).is_none() {
                    return None;
                }
                if !selection.clips.contains(&clip) && !selection.note_clips.contains(&clip) {
                    if audio {
                        selection.replace([clip]);
                    } else {
                        selection.replace_note_clips([clip]);
                    }
                    *anchor = Some(clip);
                }
                Drag::begin(project, (&selection.clips, &selection.note_clips), clip).map(Self::Move)
            }
            Key::Trim(clip, edge) => Trim::begin(project, clip, edge).map(Self::Trim),
        }
    }

    fn key(&self) -> Key {
        match self {
            Self::Move(drag) => Key::Move(drag.anchor),
            Self::Trim(trim) => Key::Trim(trim.clip, trim.edge),
        }
    }

    fn preview(&self) -> &Preview {
        match self {
            Self::Move(drag) => &drag.preview,
            Self::Trim(trim) => &trim.preview,
        }
    }

    fn show(&mut self, scene: &Scene, input: Input) {
        match self {
            Self::Move(drag) => drag.show(scene, input),
            Self::Trim(trim) => trim.show(scene, input),
        }
    }

    fn commands(&self, scene: &Scene, input: Input) -> (Vec<Command>, bool) {
        match self {
            Self::Move(drag) => drag.commands(scene, input),
            Self::Trim(trim) => (trim.commands(scene, input), false),
        }
    }
}

pub struct Editor {
    pub snap: SnapSettings,
    selection: Selection,
    gesture: Option<Gesture>,
    control: Option<Control>,
    looping: Option<LoopDrag>,
    play_start: Tick,
    message: Option<String>,
    anchor: Option<ClipId>,
    track_anchor: Option<TrackId>,
    renaming: Option<TrackId>,
    context_menu: Option<(ContextTarget, Point)>,
    reveal: Option<TrackId>,
    loop_enabled: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            snap: SnapSettings {
                enabled: true,
                to_edges: false,
            },
            selection: Selection::default(),
            gesture: None,
            control: None,
            looping: None,
            play_start: Tick::ZERO,
            message: None,
            anchor: None,
            track_anchor: None,
            renaming: None,
            context_menu: None,
            reveal: None,
            loop_enabled: false,
        }
    }
}

type Run = fn(&mut History, &mut Project) -> purloom_core::Result<Option<ChangeSet>>;

impl Editor {
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn play_start(&self) -> Tick {
        self.play_start
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn set_play_start(&mut self, tick: f64) {
        self.play_start = Tick(whole(tick).clamp(0, MAX_TIME));
    }

    pub fn select_track(&mut self, track: TrackId) {
        self.gesture = None;
        self.selection.only_track(track);
        self.track_anchor = Some(track);
    }

    pub(crate) fn select_clip_preserving_play_start(&mut self, project: &Project, clip: ClipId) {
        self.gesture = None;
        self.looping = None;
        if project.clips().contains_key(&clip) {
            self.selection.replace([clip]);
            self.anchor = Some(clip);
        } else if project.note_clip(clip).is_some() {
            self.selection.replace_note_clips([clip]);
            self.anchor = Some(clip);
        }
    }

    pub fn loop_enabled(&self) -> bool {
        self.loop_enabled
    }

    pub fn renaming(&self) -> Option<TrackId> {
        self.renaming
    }

    pub fn take_context_menu(&mut self) -> Option<(ContextTarget, Point)> {
        self.context_menu.take()
    }

    pub fn take_reveal(&mut self) -> Option<TrackId> {
        self.reveal.take()
    }

    pub fn busy(&self) -> bool {
        self.gesture.is_some() || self.control.is_some() || self.looping.is_some()
    }

    fn prune(&mut self, project: &Project) {
        self.selection.retain_existing(project);
    }

    pub fn overlay(&self, view: &mut ArrangementView) {
        view.play_start = self.play_start.0;
        let dims = |id| matches!(&self.gesture, Some(Gesture::Move(drag)) if drag.dims(id));
        for clip in &mut view.clips {
            clip.selected = self.selection.clips.contains(&ClipId(clip.id))
                || self.selection.note_clips.contains(&ClipId(clip.id));
            clip.dimmed = dims(clip.id);
        }
        for track in &mut view.tracks {
            track.selected = self.selection.tracks.contains(&TrackId(track.id));
        }
        if let Some(gesture) = &self.gesture {
            view.ghosts.clone_from(&gesture.preview().ghosts);
            view.guide = gesture.preview().guide;
        }
        view.loop_enabled = self.loop_enabled;
        view.loop_preview = self.looping.as_ref().and_then(LoopDrag::preview);
    }

    pub fn apply(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: Action,
        ctx: ViewContext,
    ) -> Applied {
        self.apply_inner(project, history, action, ctx, None)
    }

    pub(crate) fn apply_with_note_clips(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: Action,
        ctx: ViewContext,
        notes: &mut BTreeSet<ClipId>,
    ) -> Applied {
        self.apply_inner(project, history, action, ctx, Some(notes))
    }

    fn apply_inner(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: Action,
        ctx: ViewContext,
        mut notes: Option<&mut BTreeSet<ClipId>>,
    ) -> Applied {
        self.prune(project);
        if let Some(ext) = notes.as_deref_mut() {
            ext.retain(|id| project.note_clip(*id).is_some());
            self.selection.note_clips = ext.clone();
        }
        let abandoned = self.abandon(project, history, &action);
        let mut copied = false;
        let applied = match action {
            Action::ClickClip { .. } | Action::ClickEmpty { .. } | Action::Marquee { .. } => {
                self.gesture = None;
                self.looping = None;
                self.select(project, action, ctx.mac);
                Applied::default()
            }
            Action::ClipDrag {
                clip,
                phase,
                delta_ticks: ticks,
                delta_rows: rows,
                modifiers,
            } => {
                let input = Input {
                    ticks,
                    rows,
                    modifiers,
                };
                self.looping = None;
                let (applied, did_copy) = self.gesture(
                    project,
                    history,
                    &ctx,
                    (Key::Move(ClipId(clip)), phase, input),
                );
                copied = did_copy;
                applied
            }
            Action::Trim {
                clip,
                edge,
                phase,
                tick: ticks,
                modifiers,
            } => {
                let input = Input {
                    ticks,
                    rows: 0,
                    modifiers,
                };
                self.looping = None;
                self.gesture(
                    project,
                    history,
                    &ctx,
                    (Key::Trim(ClipId(clip), edge), phase, input),
                )
                .0
            }
            Action::SetPlayStart { tick } => {
                self.set_play_start(tick);
                Applied::default()
            }
            Action::Loop {
                grab,
                phase,
                from_tick,
                to_tick,
                modifiers,
            } => {
                let pull = loops::Pull {
                    grab,
                    from: from_tick,
                    to: to_tick,
                    invert: modifiers.shift,
                };
                self.gesture = None;
                self.loop_gesture(project, history, &ctx, (pull, phase))
            }
            Action::ClickTrack { track, modifiers } => {
                self.click_track(project, track, modifiers, ctx.mac)
            }
            Action::RenameTrack { track } => self.request_rename(project, track),
            Action::ContextMenu { target, at } => self.context_request(project, target, at),
            Action::ToggleMute { track } => self.toggle_mute(project, history, track),
            Action::ToggleSolo { track, modifiers } => {
                self.toggle_solo(project, history, (track, modifiers.shift))
            }
            Action::SetGain { track, gain, phase } => {
                self.control(project, history, (track, mix::Level::Gain(gain)), phase)
            }
            Action::SetPan { track, pan, phase } => {
                self.control(project, history, (track, mix::Level::Pan(pan)), phase)
            }
            Action::Zoom { .. } | Action::ScrollTimeline { .. } | Action::ScrollRows { .. } => {
                return Applied::default();
            }
        };
        if let Some(ext) = notes {
            if copied {
                *ext = self.selection.note_clips.clone();
            }
        }
        let applied = abandoned.merged(applied);
        self.message.clone_from(&applied.message);
        applied
    }

    pub fn undo(&mut self, project: &mut Project, history: &mut History) -> Applied {
        self.step(project, history, History::undo_changes)
    }

    pub fn redo(&mut self, project: &mut Project, history: &mut History) -> Applied {
        self.step(project, history, History::redo_changes)
    }

    fn step(&mut self, project: &mut Project, history: &mut History, run: Run) -> Applied {
        let applied = if self.busy() {
            Applied::failed(&"finish the drag before undo or redo")
        } else {
            match run(history, project) {
                Ok(changes) => Applied {
                    changed: changes.is_some(),
                    changes: changes.unwrap_or_default(),
                    ..Applied::default()
                },
                Err(error) => Applied::failed(&error),
            }
        };
        self.prune(project);
        self.message.clone_from(&applied.message);
        applied
    }

    fn select(&mut self, project: &Project, action: Action, mac: bool) {
        let selection = &mut self.selection;
        match action {
            Action::ClickClip { clip, modifiers } => {
                let clip = ClipId(clip);
                if let Some(start) = project.clips().get(&clip).map(|c| c.start) {
                    let selected = if modifiers.primary_for(mac) {
                        selection.toggle(clip)
                    } else {
                        if modifiers.shift {
                            selection.add([clip]);
                        } else {
                            selection.replace([clip]);
                        }
                        true
                    };
                    if selected {
                        self.anchor = Some(clip);
                    }
                    if selected && selection.clips.len() == 1 && selection.note_clips.is_empty() {
                        self.play_start = start;
                    }
                } else if let Some(start) = project.note_clip(clip).map(|c| c.start) {
                    let selected = if modifiers.primary_for(mac) {
                        selection.toggle_note_clip(clip)
                    } else {
                        if modifiers.shift {
                            selection.add_note_clips([clip]);
                        } else {
                            selection.replace_note_clips([clip]);
                        }
                        true
                    };
                    if selected {
                        self.anchor = Some(clip);
                    }
                    if selected && selection.note_clips.len() == 1 && selection.clips.is_empty() {
                        self.play_start = start;
                    }
                }
            }
            Action::ClickEmpty { modifiers, .. } => {
                if !(modifiers.shift || modifiers.primary_for(mac)) {
                    selection.clear();
                }
            }
            Action::Marquee {
                tick_from,
                tick_to,
                row_from,
                row_to,
                modifiers,
            } => {
                if tick_from.is_nan() || tick_to.is_nan() {
                    return;
                }
                let (audio, note_clips) = selection::inside_marquee_all(
                    project,
                    (tick_from, tick_to),
                    (row_from, row_to),
                );
                self.anchor = note_clips
                    .last()
                    .copied()
                    .or_else(|| audio.last().copied())
                    .or(self.anchor);
                if modifiers.shift || modifiers.primary_for(mac) {
                    selection.add(audio);
                    selection.add_note_clips(note_clips);
                } else {
                    selection.clear();
                    selection.add(audio);
                    selection.add_note_clips(note_clips);
                }
            }
            _ => {}
        }
    }

    fn gesture(
        &mut self,
        project: &mut Project,
        history: &mut History,
        ctx: &ViewContext,
        (key, phase, input): (Key, DragPhase, Input),
    ) -> (Applied, bool) {
        if phase == DragPhase::Begin {
            let held = (&mut self.selection, &mut self.anchor);
            self.gesture = Gesture::begin(project, held, key);
        } else if self.gesture.as_ref().map(Gesture::key) != Some(key) {
            return (Applied::default(), false);
        }
        let Some(mut gesture) = self.gesture.take() else {
            return (Applied::default(), false);
        };
        let scene = Scene {
            project,
            ctx,
            snap: self.snap,
        };
        match phase {
            DragPhase::Begin | DragPhase::Update => {
                gesture.show(&scene, input);
                self.gesture = Some(gesture);
                (Applied::default(), false)
            }
            DragPhase::End => {
                let (commands, copies) = gesture.commands(&scene, input);
                let applied = self.commit_gesture(project, history, (commands, copies));
                let changed = applied.changed;
                (applied, copies && changed)
            }
            DragPhase::Cancel => (Applied::default(), false),
        }
    }

    fn commit_gesture(
        &mut self,
        project: &mut Project,
        history: &mut History,
        (commands, copies): (Vec<Command>, bool),
    ) -> Applied {
        match self.submit(project, history, commands) {
            Ok(done) => {
                if copies && done.applied.changed {
                    self.adopt_copies(project, &done.applied.changes.created);
                }
                done.applied
            }
            Err(refused) => refused,
        }
    }

    fn adopt_copies(&mut self, project: &Project, created: &[u64]) {
        let audio = |id: &ClipId| project.clips().contains_key(id);
        let phrase = |id: &ClipId| project.note_clip(*id).is_some();
        let made: Vec<ClipId> = created
            .iter()
            .map(|id| ClipId(*id))
            .filter(|id| audio(id) || phrase(id))
            .collect();
        self.anchor = made.last().copied();
        self.selection.clear();
        self.selection.add(made.iter().copied().filter(audio));
        self.selection.add_note_clips(made.into_iter().filter(phrase));
    }
}
