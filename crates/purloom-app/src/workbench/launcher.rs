use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{ClipId, Command, LauncherClip, LauncherSlot, Project, Tick, TrackId};
use purloom_ui::views::{CellState, LaunchCell, LaunchTrack, LauncherAction, SceneRow};

use super::names::{asset_name, track_color, track_name};
use crate::editor::Applied;
use crate::studio::Studio;
use crate::{LauncherSource, LauncherState};

const MIN_SCENES: u32 = 6;
const NOT_ATTACHED: &str = "Audio is not running, so clips cannot be launched.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotPick {
    CopyIn(LauncherSlot, ClipId),
    ToArranger(LauncherSlot),
    Clear(LauncherSlot),
}

pub(super) struct Grid {
    pub(super) tracks: Vec<LaunchTrack>,
    pub(super) rows: Vec<SceneRow>,
}

fn cell_state(state: LauncherState, scene: u32) -> CellState {
    if state.source == LauncherSource::Clip(scene) {
        CellState::Playing
    } else if state.queued == Some(LauncherSource::Clip(scene)) {
        CellState::Queued
    } else {
        CellState::Idle
    }
}

fn clip_name(project: &Project, clip: &LauncherClip) -> (String, bool) {
    match clip {
        LauncherClip::Audio(audio) => {
            let name = project
                .assets()
                .get(&audio.asset)
                .map_or_else(|| "Audio".to_owned(), |asset| asset_name(&asset.rel_path));
            (name, false)
        }
        LauncherClip::Notes(_) => ("Notes".to_owned(), true),
    }
}

impl Grid {
    pub(super) fn build(studio: &Studio) -> Self {
        let project = studio.project();
        let mut tracks = Vec::with_capacity(project.tracks().len());
        let mut states = BTreeMap::new();
        for track in project.tracks() {
            let state = studio.launcher_state(track.id);
            states.insert(track.id, state);
            tracks.push(LaunchTrack {
                id: track.id.0,
                name: track_name(&track.name),
                color: track_color(track.id),
                on_clip: matches!(state.source, LauncherSource::Clip(_)) || state.queued.is_some(),
            });
        }
        let mut scenes: BTreeSet<u32> = (0..MIN_SCENES).collect();
        let mut cells: BTreeMap<u32, Vec<(u64, LaunchCell)>> = BTreeMap::new();
        for (slot, clip) in project.launcher_slots() {
            let Some(state) = states.get(&slot.track).copied() else {
                continue;
            };
            scenes.insert(slot.scene);
            scenes.extend(slot.scene.checked_add(1));
            let (name, notes) = clip_name(project, clip);
            cells.entry(slot.scene).or_default().push((
                slot.track.0,
                LaunchCell {
                    name,
                    notes,
                    state: cell_state(state, slot.scene),
                },
            ));
        }
        let rows = scenes
            .into_iter()
            .map(|scene| SceneRow {
                scene,
                cells: cells.remove(&scene).unwrap_or_default(),
            })
            .collect();
        Self { tracks, rows }
    }

    pub(super) fn slot(&self, track: u64, scene: u32) -> Option<LauncherSlot> {
        let known = self.tracks.iter().any(|found| found.id == track);
        known.then_some(LauncherSlot {
            track: TrackId(track),
            scene,
        })
    }

    pub(super) fn track(&self, track: u64) -> Option<TrackId> {
        let known = self.tracks.iter().any(|found| found.id == track);
        known.then_some(TrackId(track))
    }
}

pub(super) fn act(studio: &mut Studio, grid: &Grid, action: LauncherAction) -> Applied {
    match action {
        LauncherAction::Launch { track, scene } => match grid.slot(track, scene) {
            Some(slot) => run(studio.launch_clip(slot)),
            None => Applied::default(),
        },
        LauncherAction::Scene(scene) => run(studio.launch_scene(scene)),
        LauncherAction::Stop(track) => match grid.track(track) {
            Some(id) => run(studio.stop_launcher(id)),
            None => Applied::default(),
        },
        LauncherAction::Arranger(track) => match grid.track(track) {
            Some(id) => run(studio.return_to_arranger(id)),
            None => Applied::default(),
        },
        LauncherAction::Menu { .. } => Applied::default(),
    }
}

fn run(applied: Applied) -> Applied {
    if applied
        .message
        .as_deref()
        .is_some_and(|text| text.contains("not attached") || text.contains("no audio"))
    {
        return Applied {
            message: Some(NOT_ATTACHED.to_owned()),
            ..applied
        };
    }
    applied
}

pub(super) fn pick(studio: &mut Studio, pick: SlotPick, start: Tick) -> Applied {
    match pick {
        SlotPick::CopyIn(slot, clip) => studio.commit(Command::CopyToLauncher { clip, slot }),
        SlotPick::ToArranger(slot) => studio.commit(Command::CopyToArranger {
            slot,
            track: slot.track,
            start,
        }),
        SlotPick::Clear(slot) => studio.commit(Command::ClearLauncherSlot { slot }),
    }
}
