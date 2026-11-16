mod drag;
mod geometry;
mod selection;
mod trim;

use std::fmt::Display;

use purloom_core::{ClipId, Command, History, Project, Tick, TrackId, MAX_TIME};
use purloom_ui::timeline::{GridMode, SnapSettings, Viewport};
use purloom_ui::views::{ArrangementAction as Action, ArrangementView, ClipEdge, DragPhase, Ghost};
use purloom_ui::Modifiers;

use crate::workbench::display_text;
use drag::Drag;
use geometry::whole;
pub use selection::Selection;
use trim::Trim;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewContext {
    pub viewport: Viewport,
    pub width_px: f64,
    pub grid: GridMode,
    pub mac: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub changed: bool,
    pub message: Option<String>,
}

impl Applied {
    fn failed(error: &dyn Display) -> Self {
        let message = Some(display_text(&error.to_string()));
        Self {
            changed: false,
            message,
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
    fn begin(project: &Project, selection: &mut Selection, key: Key) -> Option<Self> {
        match key {
            Key::Move(clip) => {
                if !project.clips().contains_key(&clip) {
                    return None;
                }
                if !selection.clips.contains(&clip) {
                    selection.replace([clip]);
                }
                Drag::begin(project, &selection.clips, clip).map(Self::Move)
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
    play_start: Tick,
    message: Option<String>,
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
            play_start: Tick::ZERO,
            message: None,
        }
    }
}

type Run = fn(&mut History, &mut Project) -> purloom_core::Result<bool>;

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
    }

    pub(crate) fn prune(&mut self, project: &Project) {
        self.selection.retain_existing(project);
    }

    pub fn overlay(&self, view: &mut ArrangementView) {
        view.play_start = self.play_start.0;
        let dims = |id| matches!(&self.gesture, Some(Gesture::Move(drag)) if drag.dims(id));
        for clip in &mut view.clips {
            clip.selected = self.selection.clips.contains(&ClipId(clip.id));
            clip.dimmed = dims(clip.id);
        }
        for track in &mut view.tracks {
            track.selected = self.selection.tracks.contains(&TrackId(track.id));
        }
        if let Some(gesture) = &self.gesture {
            view.ghosts.clone_from(&gesture.preview().ghosts);
            view.guide = gesture.preview().guide;
        }
    }

    pub fn apply(
        &mut self,
        project: &mut Project,
        history: &mut History,
        action: Action,
        ctx: ViewContext,
    ) -> Applied {
        self.prune(project);
        let applied = match action {
            Action::ClickClip { .. } | Action::ClickEmpty { .. } | Action::Marquee { .. } => {
                self.gesture = None;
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
                self.gesture(
                    project,
                    history,
                    &ctx,
                    (Key::Move(ClipId(clip)), phase, input),
                )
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
                self.gesture(
                    project,
                    history,
                    &ctx,
                    (Key::Trim(ClipId(clip), edge), phase, input),
                )
            }
            _ => return Applied::default(),
        };
        self.message.clone_from(&applied.message);
        applied
    }

    pub fn undo(&mut self, project: &mut Project, history: &mut History) -> Applied {
        self.step(project, history, History::undo)
    }

    pub fn redo(&mut self, project: &mut Project, history: &mut History) -> Applied {
        self.step(project, history, History::redo)
    }

    fn step(&mut self, project: &mut Project, history: &mut History, run: Run) -> Applied {
        let applied = if self.gesture.is_some() {
            Applied::failed(&"finish the drag before undo or redo")
        } else {
            match run(history, project) {
                Ok(changed) => Applied {
                    changed,
                    message: None,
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
                let Some(start) = project.clips().get(&clip).map(|clip| clip.start) else {
                    return;
                };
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
                if selected && selection.clips.len() == 1 {
                    self.play_start = start;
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
                let found =
                    selection::inside_marquee(project, (tick_from, tick_to), (row_from, row_to));
                if modifiers.shift || modifiers.primary_for(mac) {
                    selection.add(found);
                } else {
                    selection.replace(found);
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
    ) -> Applied {
        if phase == DragPhase::Begin {
            self.gesture = Gesture::begin(project, &mut self.selection, key);
        } else if self.gesture.as_ref().map(Gesture::key) != Some(key) {
            return Applied::default();
        }
        let Some(mut gesture) = self.gesture.take() else {
            return Applied::default();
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
                Applied::default()
            }
            DragPhase::End => {
                let (commands, copies) = gesture.commands(&scene, input);
                self.commit(project, history, commands, copies)
            }
            DragPhase::Cancel => Applied::default(),
        }
    }

    fn commit(
        &mut self,
        project: &mut Project,
        history: &mut History,
        mut commands: Vec<Command>,
        copies: bool,
    ) -> Applied {
        let command = match commands.len() {
            0 => return Applied::default(),
            1 => commands.remove(0),
            _ => Command::Batch(commands),
        };
        let first_new = ClipId(project.next_id());
        if let Err(error) = history.do_(project, command) {
            return Applied::failed(&error);
        }
        if copies {
            let made = project.clips().range(first_new..).map(|(id, _)| *id);
            self.selection.replace(made.collect::<Vec<_>>());
        }
        Applied {
            changed: true,
            message: None,
        }
    }
}
