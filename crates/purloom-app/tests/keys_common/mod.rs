#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use purloom_app::{AppAction, Applied};
use purloom_core::{
    Asset, AssetId, Clip, ClipId, Command, History, LoopRange, ModuleKind, Project, Track, TrackId,
    TrackMix,
};
use purloom_ui::views::{ArrangementAction as Act, ControlPhase, DragPhase, LoopGrab};
use purloom_ui::Modifiers;

use crate::editor_common::Rig;

#[derive(Debug, PartialEq)]
pub struct World {
    pub tracks: Vec<Track>,
    pub clips: BTreeMap<ClipId, Clip>,
    pub assets: BTreeMap<AssetId, Asset>,
    pub loop_range: Option<LoopRange>,
}

pub fn world(project: &Project) -> World {
    World {
        tracks: project.tracks().to_vec(),
        clips: project.clips().clone(),
        assets: project.assets().clone(),
        loop_range: project.loop_range(),
    }
}

pub trait Keys {
    fn perform(&mut self, action: AppAction) -> Applied;
    fn commit(&mut self, command: Command) -> Applied;
    fn rows(&self) -> Vec<TrackId>;
    fn mix(&self, row: usize) -> TrackMix;
    fn names(&self) -> Vec<String>;
    fn selected_rows(&self) -> Vec<usize>;
    fn selected_clips(&self) -> BTreeSet<ClipId>;
}

impl Keys for Rig {
    fn perform(&mut self, action: AppAction) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        self.editor.perform(project, history, action, self.ctx)
    }

    fn commit(&mut self, command: Command) -> Applied {
        let (project, history) = (&mut self.project, &mut self.history);
        self.editor.commit(project, history, command)
    }

    fn rows(&self) -> Vec<TrackId> {
        self.project.tracks().iter().map(|t| t.id).collect()
    }

    fn mix(&self, row: usize) -> TrackMix {
        self.project.tracks()[row].mix
    }

    fn names(&self) -> Vec<String> {
        self.project
            .tracks()
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }

    fn selected_rows(&self) -> Vec<usize> {
        let selected = &self.editor.selection().tracks;
        let rows = self.project.tracks().iter().enumerate();
        rows.filter(|(_, t)| selected.contains(&t.id))
            .map(|(row, _)| row)
            .collect()
    }

    fn selected_clips(&self) -> BTreeSet<ClipId> {
        self.editor.selection().clips.clone()
    }
}

pub fn click_track(track: usize, modifiers: Modifiers) -> Act {
    Act::ClickTrack { track, modifiers }
}

pub fn solo(track: usize, modifiers: Modifiers) -> Act {
    Act::ToggleSolo { track, modifiers }
}

pub fn gain(track: usize, gain: f32, phase: ControlPhase) -> Act {
    Act::SetGain { track, gain, phase }
}

pub fn pan(track: usize, pan: f32, phase: ControlPhase) -> Act {
    Act::SetPan { track, pan, phase }
}

pub fn pull(grab: LoopGrab, phase: DragPhase, ticks: (f64, f64), modifiers: Modifiers) -> Act {
    let (from_tick, to_tick) = ticks;
    Act::Loop {
        grab,
        phase,
        from_tick,
        to_tick,
        modifiers,
    }
}

pub fn add_device(project: &mut Project, track: TrackId) {
    let command = Command::AddDevice {
        track,
        position: 0,
        kind: ModuleKind::new("gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::new(),
    };
    History::new().do_(project, command).unwrap();
}

pub fn walk(rig: &mut Rig, steps: &[(AppAction, &[ClipId])]) {
    for (index, (action, want)) in steps.iter().enumerate() {
        rig.perform(*action);
        let mut want = want.to_vec();
        want.sort();
        let found: Vec<ClipId> = rig.selected_clips().into_iter().collect();
        assert_eq!(found, want, "step {index} {action:?}");
    }
}

pub fn hold(rig: &mut Rig, row: usize, steps: &[(ControlPhase, f32)]) -> Applied {
    drive(rig, gain, row, steps)
}

pub fn turn(rig: &mut Rig, row: usize, steps: &[(ControlPhase, f32)]) -> Applied {
    drive(rig, pan, row, steps)
}

fn drive(
    rig: &mut Rig,
    make: fn(usize, f32, ControlPhase) -> Act,
    row: usize,
    steps: &[(ControlPhase, f32)],
) -> Applied {
    let mut last = Applied::default();
    for (phase, value) in steps {
        last = rig.act(make(row, *value, *phase));
    }
    last
}
