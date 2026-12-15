use std::collections::BTreeMap;
use std::ops::Range;

use crate::changes::ChangeSet;
use crate::clip_pool::{
    ClipCopyMode, ClipPool, ClipPoolId, ContainerChild, ContainerClip, ContainerId, TakeLane,
};
use crate::lanes::{Lane, LanePoint};
use crate::model::{validate_mix, validate_param_value, CueRouting, SendSpec, TrackKind};
use crate::notes::{NewNote, Note, NoteClip};
use crate::production::{
    ClipMixProps, ClipWarpSpec, CurveLaneExt, NoteExpression, ProjectStudioFlags, SegmentCurve,
    SurfaceDef, TrackIoRoute, TrackUiMeta,
};
use crate::replace::Instance;
use crate::stretch::AudioRange;
use crate::suite::{End, Exposed, Panel, Preset, Suite, SuiteInit, SuitePort, Wire};
use crate::suite_ops::Lists;
use crate::{
    Addr, Asset, AssetId, Clip, ClipId, Device, DeviceId, EdgeFades, Error, InvariantViolation,
    LaneId, LauncherClip, LauncherSlot, LoopRange, MeterMap, ModuleKind, NodePosition, NoteId,
    PanelId, ParamKey, Project, Result, Target, TempoMap, Tick, Track, TrackId, TrackMix, WireId,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    AddTrack {
        name: String,
    },
    RemoveTrack {
        id: TrackId,
    },
    RenameTrack {
        id: TrackId,
        name: String,
    },
    MoveTrack {
        id: TrackId,
        position: usize,
    },
    SetTrackMix {
        id: TrackId,
        mix: TrackMix,
    },
    AddAsset {
        rel_path: String,
        content_hash: String,
        channels: u16,
        sample_rate: u32,
        frames: i64,
    },
    RemoveAsset {
        id: AssetId,
    },
    AddClip {
        track: TrackId,
        asset: AssetId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    },
    RemoveClip {
        id: ClipId,
    },
    MoveClip {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    TrimClip {
        id: ClipId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    },
    SetClipStretch {
        id: ClipId,
        length: Option<Tick>,
    },
    CropStretchedClip {
        id: ClipId,
        start: Tick,
        end: Tick,
    },
    SplitStretchedClip {
        id: ClipId,
        at: Tick,
    },
    DuplicateAudioClip {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    SetTempoMap {
        tempo_map: TempoMap,
    },
    SetMeterMap {
        meter_map: MeterMap,
    },
    SetLoopRange(Option<LoopRange>),
    SetEdgeFades(EdgeFades),
    AddDevice {
        track: TrackId,
        position: usize,
        kind: ModuleKind,
        module_version: u32,
        enabled: bool,
        params: BTreeMap<ParamKey, f64>,
    },
    RemoveDevice {
        id: DeviceId,
    },
    MoveDevice {
        id: DeviceId,
        track: TrackId,
        position: usize,
    },
    SetDeviceEnabled {
        id: DeviceId,
        enabled: bool,
    },
    SetDeviceParam {
        id: DeviceId,
        key: ParamKey,
        value: f64,
    },
    SetDeviceAsset {
        id: DeviceId,
        slot: ParamKey,
        asset: Option<AssetId>,
    },
    AddSuiteDevice {
        track: TrackId,
        position: usize,
        kind: ModuleKind,
        module_version: u32,
        params: BTreeMap<ParamKey, f64>,
        inner: SuiteInit,
    },
    AddNode {
        owner: DeviceId,
        kind: ModuleKind,
        module_version: u32,
        params: BTreeMap<ParamKey, f64>,
        inner: Option<SuiteInit>,
    },
    RemoveNode {
        id: DeviceId,
    },
    SetNodePosition {
        owner: DeviceId,
        node: DeviceId,
        position: Option<NodePosition>,
    },
    Connect {
        owner: DeviceId,
        from: End,
        to: End,
        amount: f64,
    },
    Disconnect {
        id: WireId,
    },
    SetWireAmount {
        id: WireId,
        amount: f64,
    },
    SetSuitePorts {
        owner: DeviceId,
        ports: Vec<SuitePort>,
    },
    SetExposed {
        owner: DeviceId,
        exposed: Vec<Exposed>,
    },
    SetPresets {
        owner: DeviceId,
        presets: Vec<Preset>,
    },
    SetPanel {
        owner: DeviceId,
        panel: Panel,
    },
    RemovePanel {
        owner: DeviceId,
        id: PanelId,
    },
    DuplicateDevice {
        id: DeviceId,
        track: TrackId,
        position: usize,
        with_lanes: bool,
    },
    ReplaceInstance {
        id: DeviceId,
        kind: ModuleKind,
        module_version: u32,
        params: BTreeMap<ParamKey, f64>,
        inner: Option<Box<Suite>>,
    },
    AddNoteClip {
        track: TrackId,
        start: Tick,
        length: Tick,
    },
    DuplicateNoteClip {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    MoveNoteClip {
        id: ClipId,
        start: Tick,
    },
    MoveNoteClipTo {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    ResizeNoteClip {
        id: ClipId,
        length: Tick,
    },
    SplitNoteClip {
        id: ClipId,
        at: Tick,
    },
    RemoveNoteClip {
        id: ClipId,
    },
    AddNotes {
        clip: ClipId,
        notes: Vec<NewNote>,
    },
    RemoveNotes {
        clip: ClipId,
        ids: Vec<NoteId>,
    },
    SetNotes {
        clip: ClipId,
        notes: Vec<NewNote>,
    },
    EditNotes {
        clip: ClipId,
        notes: Vec<Note>,
    },
    AddLane {
        target: Target,
        points: Vec<LanePoint>,
    },
    RemoveLane {
        id: LaneId,
    },
    RetargetLane {
        id: LaneId,
        target: Target,
    },
    EditLane {
        id: LaneId,
        remove: Range<usize>,
        insert: Vec<LanePoint>,
    },
    CopyToLauncher {
        clip: ClipId,
        slot: LauncherSlot,
    },
    CopyToArranger {
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
    },
    ClearLauncherSlot {
        slot: LauncherSlot,
    },
    DuplicateClipLinked {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    LinkClips {
        source: ClipId,
        target: ClipId,
    },
    MakeClipUnique {
        id: ClipId,
    },
    CopyToLauncherMode {
        clip: ClipId,
        slot: LauncherSlot,
        mode: ClipCopyMode,
    },
    CopyToArrangerMode {
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        mode: ClipCopyMode,
    },
    NestClipsToContainer {
        track: TrackId,
        children: Vec<ClipId>,
    },
    AddContainerChild {
        container: ContainerId,
        child: ContainerChild,
    },
    RemoveContainerChild {
        container: ContainerId,
        child: ContainerChild,
    },
    MoveContainer {
        id: ContainerId,
        track: TrackId,
        start: Tick,
    },
    ResizeContainer {
        id: ContainerId,
        length: Tick,
    },
    UnpackContainer {
        id: ContainerId,
    },
    AddTakeLane {
        track: TrackId,
        name: String,
    },
    SetTakeLaneSourceClip {
        id: LaneId,
        source_clip: Option<ClipId>,
    },
    SetCompRegion {
        take_lane: LaneId,
        active_ranges: Vec<(Tick, Tick, ClipId)>,
    },
    RemoveTakeLane {
        id: LaneId,
    },
    AddTrackWithKind {
        name: String,
        kind: TrackKind,
        parent_group: Option<TrackId>,
    },
    SetTrackKind {
        id: TrackId,
        kind: TrackKind,
    },
    SetTrackParent {
        id: TrackId,
        parent: Option<TrackId>,
    },
    SetTrackSends {
        id: TrackId,
        sends: Vec<SendSpec>,
    },
    SetCueRouting {
        cue: CueRouting,
    },
    SetClipMixProps {
        clip: ClipId,
        props: Option<ClipMixProps>,
    },
    SetNoteExpression {
        note: NoteId,
        expression: Option<NoteExpression>,
    },
    SetSegmentCurve {
        target: Target,
        tick: Tick,
        curve: Option<SegmentCurve>,
    },
    SetCurveLane {
        target: Target,
        curves: Option<CurveLaneExt>,
    },
    SetClipWarpSpec {
        clip: ClipId,
        warp: Option<ClipWarpSpec>,
    },
    SetDeviceSurface {
        device: DeviceId,
        surface: Option<SurfaceDef>,
    },
    SetPanelSurface {
        panel: PanelId,
        surface: Option<SurfaceDef>,
    },
    SetProjectStudioFlags {
        flags: ProjectStudioFlags,
    },
    SetSavedInsert {
        track: TrackId,
        insert: Option<crate::SavedInsert>,
    },
    SetTrackUiMeta {
        track: TrackId,
        meta: Option<TrackUiMeta>,
    },
    SetTrackIo {
        id: TrackId,
        io: TrackIoRoute,
    },
    SetClipColor {
        clip: ClipId,
        color: Option<[u8; 4]>,
    },
    Batch(Vec<Command>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    steps: Vec<Step>,
    key: Option<MergeKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MergeKey {
    Clip(ClipId),
    Mix(TrackId),
    Param(DeviceId, ParamKey),
    Wire(WireId),
}

impl MergeKey {
    fn of(command: &Command) -> Option<Self> {
        match command {
            Command::MoveClip { id, .. }
            | Command::MoveNoteClip { id, .. }
            | Command::MoveNoteClipTo { id, .. } => Some(Self::Clip(*id)),
            Command::SetTrackMix { id, .. } => Some(Self::Mix(*id)),
            Command::SetDeviceParam { id, key, .. } => Some(Self::Param(*id, key.clone())),
            Command::SetWireAmount { id, .. } => Some(Self::Wire(*id)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Step {
    pub(crate) forward: Edit,
    pub(crate) inverse: Edit,
    pub(crate) track: Option<TrackId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Undo,
    Redo,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Edit {
    SetAudioRange {
        id: ClipId,
        range: AudioRange,
    },
    LauncherSlot {
        slot: LauncherSlot,
        clip: Option<LauncherClip>,
    },
    RestoreTrack {
        track: Track,
        position: usize,
    },
    RemoveTrack {
        id: TrackId,
    },
    RenameTrack {
        id: TrackId,
        name: String,
    },
    MoveTrack {
        id: TrackId,
        position: usize,
    },
    SetTrackMix {
        id: TrackId,
        mix: TrackMix,
    },
    RestoreAsset {
        asset: Asset,
    },
    RemoveAsset {
        id: AssetId,
    },
    RestoreClip {
        clip: Clip,
    },
    RemoveClip {
        id: ClipId,
    },
    MoveClip {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    TrimClip {
        id: ClipId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    },
    SetTempoMap {
        tempo_map: TempoMap,
    },
    SetMeterMap {
        meter_map: MeterMap,
    },
    SetLoopRange(Option<LoopRange>),
    SetEdgeFades(EdgeFades),
    RestoreDevice {
        track: TrackId,
        position: usize,
        device: Device,
    },
    RemoveDevice {
        id: DeviceId,
    },
    MoveDevice {
        id: DeviceId,
        track: TrackId,
        position: usize,
    },
    SetDeviceEnabled {
        id: DeviceId,
        enabled: bool,
    },
    SetDeviceParam {
        id: DeviceId,
        key: ParamKey,
        value: Option<f64>,
    },
    SetDeviceAsset {
        id: DeviceId,
        slot: ParamKey,
        asset: Option<AssetId>,
    },
    NodeSlot {
        owner: DeviceId,
        id: DeviceId,
        index: usize,
        node: Option<Device>,
        position: Option<NodePosition>,
        wires: Vec<(usize, Wire)>,
    },
    SetNodePosition {
        owner: DeviceId,
        node: DeviceId,
        position: Option<NodePosition>,
    },
    WireSlot {
        owner: DeviceId,
        id: WireId,
        index: usize,
        wire: Option<Wire>,
    },
    PanelSlot {
        owner: DeviceId,
        id: PanelId,
        index: usize,
        panel: Option<Panel>,
    },
    SetLists {
        owner: DeviceId,
        lists: Lists,
    },
    ReplaceInstance {
        id: DeviceId,
        instance: Instance,
    },
    RestoreNoteClip {
        clip: NoteClip,
    },
    RemoveNoteClip {
        id: ClipId,
    },
    MoveNoteClip {
        id: ClipId,
        track: TrackId,
        start: Tick,
    },
    ResizeNoteClip {
        id: ClipId,
        length: Tick,
    },
    RestoreNotes {
        clip: ClipId,
        notes: Vec<Note>,
    },
    RemoveNotes {
        clip: ClipId,
        ids: Vec<NoteId>,
    },
    ReplaceNotes {
        clip: ClipId,
        notes: Vec<Note>,
    },
    UpdateNotes {
        clip: ClipId,
        notes: Vec<Note>,
    },
    RestoreLane {
        lane: Lane,
    },
    RemoveLane {
        id: LaneId,
    },
    RetargetLane {
        id: LaneId,
        target: Target,
    },
    SpliceLane {
        id: LaneId,
        remove: Range<usize>,
        insert: Vec<LanePoint>,
    },
    RestoreClipPool {
        pool: ClipPool,
    },
    RemoveClipPool {
        id: ClipPoolId,
    },
    SetClipPoolLink {
        clip: ClipId,
        pool: Option<ClipPoolId>,
    },
    SetAudioContent {
        id: ClipId,
        asset: AssetId,
        source_offset: i64,
        source_frames: i64,
        stretch_length: Option<Tick>,
    },
    RestoreContainer {
        container: ContainerClip,
    },
    RemoveContainer {
        id: ContainerId,
    },
    SetContainer {
        container: ContainerClip,
    },
    RestoreTakeLane {
        lane: TakeLane,
    },
    RemoveTakeLane {
        id: LaneId,
    },
    SetTakeLaneSourceClip {
        id: LaneId,
        source_clip: Option<ClipId>,
    },
    SetCompRegion {
        id: LaneId,
        active_ranges: Vec<(Tick, Tick, ClipId)>,
    },
    SetTrackKind {
        id: TrackId,
        kind: TrackKind,
    },
    SetTrackParent {
        id: TrackId,
        parent: Option<TrackId>,
    },
    SetTrackSends {
        id: TrackId,
        sends: Vec<SendSpec>,
    },
    SetCueRouting {
        cue: CueRouting,
    },
    SetClipMixProps {
        clip: ClipId,
        props: Option<ClipMixProps>,
    },
    SetNoteExpression {
        note: NoteId,
        expression: Option<NoteExpression>,
    },
    SetSegmentCurve {
        target: Target,
        tick: Tick,
        curve: Option<SegmentCurve>,
    },
    SetCurveLane {
        target: Target,
        curves: Option<CurveLaneExt>,
    },
    SetClipWarpSpec {
        clip: ClipId,
        warp: Option<ClipWarpSpec>,
    },
    SetDeviceSurface {
        device: DeviceId,
        surface: Option<SurfaceDef>,
    },
    SetPanelSurface {
        panel: PanelId,
        surface: Option<SurfaceDef>,
    },
    SetProjectStudioFlags {
        flags: ProjectStudioFlags,
    },
    SetSavedInsert {
        track: TrackId,
        insert: Option<crate::SavedInsert>,
    },
    SetTrackUiMeta {
        track: TrackId,
        meta: Option<TrackUiMeta>,
    },
    SetTrackIo {
        id: TrackId,
        io: Option<TrackIoRoute>,
    },
    SetClipColor {
        clip: ClipId,
        color: Option<[u8; 4]>,
    },
}

impl Applied {
    pub(crate) fn into_steps(self) -> Vec<Step> {
        self.steps
    }

    pub(crate) fn has_steps(&self) -> bool {
        !self.steps.is_empty()
    }

    pub(crate) fn track_lifetime_edits(
        &self,
        id: TrackId,
        direction: Direction,
    ) -> impl DoubleEndedIterator<Item = &Edit> {
        self.steps.iter().filter_map(move |step| {
            let edit = match direction {
                Direction::Undo => &step.inverse,
                Direction::Redo => &step.forward,
            };
            match edit {
                Edit::RestoreTrack { track, .. } if track.id == id => Some(edit),
                Edit::RemoveTrack { id: removed } if *removed == id => Some(edit),
                _ => None,
            }
        })
    }

    pub(crate) fn restored_assets(&self, direction: Direction) -> impl Iterator<Item = &Asset> {
        self.steps.iter().filter_map(move |step| {
            let edit = match direction {
                Direction::Undo => &step.inverse,
                Direction::Redo => &step.forward,
            };
            match edit {
                Edit::RestoreAsset { asset } => Some(asset),
                _ => None,
            }
        })
    }

    pub fn undo(&self, project: &mut Project) -> Result<()> {
        self.undo_logged(project).map(drop)
    }

    pub fn redo(&self, project: &mut Project) -> Result<()> {
        self.redo_logged(project).map(drop)
    }

    pub(crate) fn approx_bytes(&self) -> usize {
        let key = match &self.key {
            Some(MergeKey::Param(_, key)) => key.as_str().len(),
            _ => 0,
        };
        let steps = self
            .steps
            .iter()
            .map(Step::approx_bytes)
            .fold(0, usize::saturating_add);
        std::mem::size_of::<Self>()
            .saturating_add(steps)
            .saturating_add(key)
    }

    pub(crate) fn classify(&self, direction: Direction, out: &mut ChangeSet) {
        match direction {
            Direction::Redo => self
                .steps
                .iter()
                .for_each(|step| step.classify(direction, out)),
            Direction::Undo => self
                .steps
                .iter()
                .rev()
                .for_each(|step| step.classify(direction, out)),
        }
    }

    pub(crate) fn undo_logged(&self, project: &mut Project) -> Result<Reverts> {
        replay(project, self.steps.iter().rev().map(|step| &step.inverse))
    }

    pub(crate) fn redo_logged(&self, project: &mut Project) -> Result<Reverts> {
        replay(project, self.steps.iter().map(|step| &step.forward))
    }

    pub(crate) fn coalesce(&mut self, later: &Self) -> bool {
        match (
            &self.key,
            &later.key,
            self.steps.as_mut_slice(),
            later.steps.as_slice(),
        ) {
            (Some(first_key), Some(last_key), [first], [last]) if first_key == last_key => {
                first.forward = last.forward.clone();
                true
            }
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Reverts(Vec<Edit>);

impl Reverts {
    pub(crate) fn append(&mut self, later: Self) {
        self.0.extend(later.0);
    }

    pub(crate) fn apply(self, project: &mut Project) -> Result<()> {
        for edit in self.0.into_iter().rev() {
            edit.apply(project)?;
        }
        Ok(())
    }
}

fn replay<'a>(project: &mut Project, edits: impl Iterator<Item = &'a Edit>) -> Result<Reverts> {
    let mut done = Reverts::default();
    for edit in edits {
        match edit.apply(project) {
            Ok(revert) => done.0.push(revert),
            Err(error) => {
                done.apply(project)?;
                return Err(error);
            }
        }
    }
    Ok(done)
}

impl Edit {
    pub(crate) fn apply(&self, project: &mut Project) -> Result<Edit> {
        Ok(match self {
            Self::LauncherSlot { slot, clip } => {
                project.apply_launcher_edit(*slot, clip.clone())?
            }
            Self::RestoreTrack { track, position } => {
                project.restore_track(track.clone(), *position)?;
                Self::RemoveTrack { id: track.id }
            }
            Self::RemoveTrack { id } => {
                let (track, position) = project.remove_track(*id)?;
                Self::RestoreTrack { track, position }
            }
            Self::RenameTrack { id, name } => Self::RenameTrack {
                id: *id,
                name: project.rename_track(*id, name.clone())?,
            },
            Self::MoveTrack { id, position } => Self::MoveTrack {
                id: *id,
                position: project.move_track(*id, *position)?,
            },
            Self::SetTrackMix { id, mix } => Self::SetTrackMix {
                id: *id,
                mix: project.set_track_mix(*id, *mix)?,
            },
            Self::RestoreAsset { asset } => {
                project.restore_asset(asset.clone())?;
                Self::RemoveAsset { id: asset.id }
            }
            Self::RemoveAsset { id } => Self::RestoreAsset {
                asset: project.remove_asset(*id)?,
            },
            Self::RestoreClip { clip } => {
                project.restore_clip(*clip)?;
                Self::RemoveClip { id: clip.id }
            }
            Self::RemoveClip { id } => Self::RestoreClip {
                clip: project.remove_clip(*id)?,
            },
            Self::MoveClip { id, track, start } => {
                let old = project.clip(*id)?;
                project.set_clip_position(*id, *track, *start)?;
                Self::MoveClip {
                    id: *id,
                    track: old.track,
                    start: old.start,
                }
            }
            Self::TrimClip {
                id,
                start,
                source_offset,
                source_frames,
            } => {
                let old = project.clip(*id)?;
                project.set_clip_trim(*id, *start, *source_offset, *source_frames)?;
                Self::TrimClip {
                    id: *id,
                    start: old.start,
                    source_offset: old.source_offset,
                    source_frames: old.source_frames,
                }
            }
            Self::SetAudioRange { id, range } => Self::SetAudioRange {
                id: *id,
                range: project.replace_audio_range(*id, *range)?,
            },
            Self::SetTempoMap { tempo_map } => Self::SetTempoMap {
                tempo_map: project.set_tempo_map(tempo_map.clone())?,
            },
            Self::SetMeterMap { meter_map } => Self::SetMeterMap {
                meter_map: project.set_meter_map(meter_map.clone()),
            },
            Self::SetLoopRange(range) => Self::SetLoopRange(project.set_loop_range(*range)?),
            Self::SetEdgeFades(fades) => Self::SetEdgeFades(project.set_edge_fades(*fades)?),
            Self::RestoreDevice {
                track,
                position,
                device,
            } => {
                project.restore_device(*track, *position, device.clone())?;
                Self::RemoveDevice { id: device.id }
            }
            Self::RemoveDevice { id } => {
                let (track, position, device) = project.remove_device(*id)?;
                Self::RestoreDevice {
                    track,
                    position,
                    device,
                }
            }
            Self::MoveDevice {
                id,
                track,
                position,
            } => {
                let (track, position) = project.move_device(*id, *track, *position)?;
                Self::MoveDevice {
                    id: *id,
                    track,
                    position,
                }
            }
            Self::SetDeviceEnabled { id, enabled } => Self::SetDeviceEnabled {
                id: *id,
                enabled: project.set_device_enabled(*id, *enabled)?.1,
            },
            Self::SetDeviceParam { id, key, value } => Self::SetDeviceParam {
                id: *id,
                key: key.clone(),
                value: project.set_device_param(*id, key.clone(), *value)?.1,
            },
            Self::SetDeviceAsset { id, slot, asset } => Self::SetDeviceAsset {
                id: *id,
                slot: slot.clone(),
                asset: project.set_device_asset(*id, slot, *asset)?.1,
            },
            Self::NodeSlot {
                owner,
                id,
                index,
                node,
                position,
                wires,
            } => project.apply_node_slot(
                *owner,
                *id,
                *index,
                node.clone(),
                *position,
                wires.clone(),
            )?,
            Self::SetNodePosition {
                owner,
                node,
                position,
            } => Self::SetNodePosition {
                owner: *owner,
                node: *node,
                position: project.replace_node_position(*owner, *node, *position)?,
            },
            Self::WireSlot {
                owner,
                id,
                index,
                wire,
            } => project.apply_wire_slot(*owner, *id, *index, wire.clone())?,
            Self::PanelSlot {
                owner,
                id,
                index,
                panel,
            } => project.apply_panel_slot(*owner, *id, *index, panel.clone())?,
            Self::SetLists { owner, lists } => project.apply_lists(*owner, lists.clone())?,
            Self::ReplaceInstance { id, instance } => Self::ReplaceInstance {
                id: *id,
                instance: project.replace_instance(*id, instance.clone())?,
            },
            Self::RestoreNoteClip { .. }
            | Self::RemoveNoteClip { .. }
            | Self::MoveNoteClip { .. }
            | Self::ResizeNoteClip { .. }
            | Self::RestoreNotes { .. }
            | Self::RemoveNotes { .. }
            | Self::ReplaceNotes { .. }
            | Self::UpdateNotes { .. } => project.apply_note_edit(self, false)?,
            Self::RestoreLane { .. }
            | Self::RemoveLane { .. }
            | Self::RetargetLane { .. }
            | Self::SpliceLane { .. } => project.apply_lane_edit(self, false)?,
            Self::RestoreClipPool { .. }
            | Self::RemoveClipPool { .. }
            | Self::SetClipPoolLink { .. }
            | Self::SetAudioContent { .. }
            | Self::RestoreContainer { .. }
            | Self::RemoveContainer { .. }
            | Self::SetContainer { .. }
            | Self::RestoreTakeLane { .. }
            | Self::RemoveTakeLane { .. }
            | Self::SetTakeLaneSourceClip { .. }
            | Self::SetCompRegion { .. } => project.apply_clip_pool_edit(self)?,
            Self::SetTrackKind { id, kind } => Self::SetTrackKind {
                id: *id,
                kind: project.set_track_kind(*id, *kind)?,
            },
            Self::SetTrackParent { id, parent } => Self::SetTrackParent {
                id: *id,
                parent: project.set_track_parent(*id, *parent)?,
            },
            Self::SetTrackSends { id, sends } => Self::SetTrackSends {
                id: *id,
                sends: project.set_track_sends(*id, sends.clone())?,
            },
            Self::SetCueRouting { cue } => Self::SetCueRouting {
                cue: project.set_cue_routing(cue.clone())?,
            },
            Self::SetClipMixProps { clip, props } => Self::SetClipMixProps {
                clip: *clip,
                props: project.set_clip_mix_props(*clip, *props)?,
            },
            Self::SetNoteExpression { note, expression } => Self::SetNoteExpression {
                note: *note,
                expression: project.set_note_expression(*note, expression.clone())?,
            },
            Self::SetSegmentCurve {
                target,
                tick,
                curve,
            } => Self::SetSegmentCurve {
                target: target.clone(),
                tick: *tick,
                curve: project.set_segment_curve(target.clone(), *tick, *curve)?,
            },
            Self::SetCurveLane { target, curves } => Self::SetCurveLane {
                target: target.clone(),
                curves: project.set_curve_lane(target.clone(), curves.clone())?,
            },
            Self::SetClipWarpSpec { clip, warp } => Self::SetClipWarpSpec {
                clip: *clip,
                warp: project.set_clip_warp_spec(*clip, warp.clone())?,
            },
            Self::SetDeviceSurface { device, surface } => Self::SetDeviceSurface {
                device: *device,
                surface: project.set_device_surface(*device, surface.clone())?,
            },
            Self::SetPanelSurface { panel, surface } => Self::SetPanelSurface {
                panel: *panel,
                surface: project.set_panel_surface(*panel, surface.clone())?,
            },
            Self::SetProjectStudioFlags { flags } => Self::SetProjectStudioFlags {
                flags: project.set_studio_flags(flags.clone())?,
            },
            Self::SetSavedInsert { track, insert } => Self::SetSavedInsert {
                track: *track,
                insert: project.set_saved_insert(*track, insert.clone())?,
            },
            Self::SetTrackUiMeta { track, meta } => Self::SetTrackUiMeta {
                track: *track,
                meta: project.set_track_ui_meta(*track, meta.clone())?,
            },
            Self::SetTrackIo { id, io } => Self::SetTrackIo {
                id: *id,
                io: project.set_track_io_route(*id, *io)?,
            },
            Self::SetClipColor { clip, color } => Self::SetClipColor {
                clip: *clip,
                color: project.set_clip_color(*clip, *color)?,
            },
        })
    }
}

pub(crate) fn step(forward: Edit, inverse: Edit) -> Step {
    Step {
        forward,
        inverse,
        track: None,
    }
}

pub(crate) fn owned_step(track: TrackId, forward: Edit, inverse: Edit) -> Step {
    Step {
        forward,
        inverse,
        track: Some(track),
    }
}

impl Project {
    fn clip(&self, id: ClipId) -> Result<Clip> {
        self.clips.get(&id).copied().ok_or(Error::MissingClip(id))
    }

    pub fn apply(&mut self, command: Command) -> Result<Applied> {
        match command {
            cmd @ Command::DuplicateAudioClip { id, start, .. } => {
                self.place_audio_clip(cmd, id, start)
            }
            cmd @ Command::MoveClip { id, start, .. }
                if self
                    .clip_warp_spec(id)
                    .is_some_and(|spec| !spec.pins.is_empty()) =>
            {
                self.place_audio_clip(cmd, id, start)
            }
            Command::Batch(commands) => self.apply_batch(commands),
            Command::CopyToArranger { slot, track, start } => Ok(Applied {
                steps: self.apply_copy_to_arranger_mode(slot, track, start, ClipCopyMode::Copy)?,
                key: None,
            }),
            Command::CopyToArrangerMode {
                slot,
                track,
                start,
                mode,
            } => Ok(Applied {
                steps: self.apply_copy_to_arranger_mode(slot, track, start, mode)?,
                key: None,
            }),
            Command::CopyToLauncher { clip, slot } => Ok(Applied {
                steps: self.apply_copy_to_launcher_mode(clip, slot, ClipCopyMode::Copy)?,
                key: None,
            }),
            Command::CopyToLauncherMode { clip, slot, mode } => Ok(Applied {
                steps: self.apply_copy_to_launcher_mode(clip, slot, mode)?,
                key: None,
            }),
            Command::ClearLauncherSlot { slot } => Ok(Applied {
                steps: self.apply_clear_launcher_slot_with_pool(slot)?,
                key: None,
            }),
            Command::DuplicateClipLinked { id, track, start } => Ok(Applied {
                steps: self.apply_duplicate_clip_linked(id, track, start)?,
                key: None,
            }),
            Command::LinkClips { source, target } => Ok(Applied {
                steps: self.apply_link_clips(source, target)?,
                key: None,
            }),
            Command::MakeClipUnique { id } => Ok(Applied {
                steps: self.apply_make_clip_unique(id)?,
                key: None,
            }),
            Command::DuplicateDevice {
                id,
                track,
                position,
                with_lanes,
            } => Ok(Applied {
                steps: self.duplicate_device(id, track, position, with_lanes)?,
                key: None,
            }),
            Command::RemoveClip { id } => {
                let mut steps = self.clear_clip_production_steps(id);
                match self.apply_remove_clip_with_pool(id) {
                    Ok(mut remove_steps) => {
                        steps.append(&mut remove_steps);
                        Ok(Applied { steps, key: None })
                    }
                    Err(error) => {
                        Applied { steps, key: None }.undo(self)?;
                        Err(error)
                    }
                }
            }
            Command::TrimClip {
                id,
                start,
                source_offset,
                source_frames,
            } => Ok(Applied {
                steps: self.apply_trim_clip_with_pool(id, start, source_offset, source_frames)?,
                key: None,
            }),
            Command::SplitStretchedClip { id, at } => Ok(Applied {
                steps: self.apply_split_stretched_with_pool(id, at)?,
                key: None,
            }),
            Command::SetClipStretch { id, length } => Ok(Applied {
                steps: self.apply_set_stretch_with_pool(id, length)?,
                key: None,
            }),
            Command::CropStretchedClip { id, start, end } => Ok(Applied {
                steps: self.apply_crop_stretched_with_pool(id, start, end)?,
                key: None,
            }),
            command @ (Command::DuplicateNoteClip { .. }
            | Command::MoveNoteClip { .. }
            | Command::MoveNoteClipTo { .. }
            | Command::ResizeNoteClip { .. }
            | Command::SplitNoteClip { .. }
            | Command::RemoveNoteClip { .. }
            | Command::AddNotes { .. }
            | Command::RemoveNotes { .. }
            | Command::SetNotes { .. }
            | Command::EditNotes { .. }) => {
                let key = MergeKey::of(&command);
                let mut pre_steps = self.clear_note_production_steps(&command);
                match self.apply_note_command_with_pool(command) {
                    Ok(mut steps) => {
                        pre_steps.append(&mut steps);
                        Ok(Applied {
                            steps: pre_steps,
                            key,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            command @ (Command::NestClipsToContainer { .. }
            | Command::AddContainerChild { .. }
            | Command::RemoveContainerChild { .. }
            | Command::MoveContainer { .. }
            | Command::ResizeContainer { .. }
            | Command::UnpackContainer { .. }) => Ok(Applied {
                steps: self.apply_container_command(command)?,
                key: None,
            }),
            command @ (Command::AddTakeLane { .. }
            | Command::SetTakeLaneSourceClip { .. }
            | Command::SetCompRegion { .. }
            | Command::RemoveTakeLane { .. }) => Ok(Applied {
                steps: self.apply_take_lane_command(command)?,
                key: None,
            }),
            Command::SetNodePosition {
                owner,
                node,
                position,
            } => {
                let old = self.replace_node_position(owner, node, position)?;
                let steps = if old == position {
                    Vec::new()
                } else {
                    let edit = |position| Edit::SetNodePosition {
                        owner,
                        node,
                        position,
                    };
                    vec![step(edit(position), edit(old))]
                };
                Ok(Applied { steps, key: None })
            }
            Command::RemoveDevice { id } => {
                let mut pre_steps = self.clear_device_production_steps(id);
                match self.apply_single(Command::RemoveDevice { id }) {
                    Ok(step) => {
                        pre_steps.push(step);
                        Ok(Applied {
                            steps: pre_steps,
                            key: None,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            Command::RemoveNode { id } => {
                let mut pre_steps = self.clear_device_production_steps(id);
                match self.apply_single(Command::RemoveNode { id }) {
                    Ok(step) => {
                        pre_steps.push(step);
                        Ok(Applied {
                            steps: pre_steps,
                            key: None,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            Command::RemovePanel { owner, id } => {
                let mut pre_steps = self.clear_panel_production_steps(id);
                match self.apply_single(Command::RemovePanel { owner, id }) {
                    Ok(step) => {
                        pre_steps.push(step);
                        Ok(Applied {
                            steps: pre_steps,
                            key: None,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            Command::RemoveLane { id } => {
                let mut pre_steps = self.clear_lane_production_steps(id);
                match self.apply_single(Command::RemoveLane { id }) {
                    Ok(step) => {
                        pre_steps.push(step);
                        Ok(Applied {
                            steps: pre_steps,
                            key: None,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            Command::SetSavedInsert { track, ref insert }
                if self.index.contains_key(&track)
                    && self.saved_insert(track) == insert.as_ref() =>
            {
                Ok(Applied {
                    steps: Vec::new(),
                    key: None,
                })
            }
            Command::RemoveTrack { id } => {
                let mut pre_steps = self.clear_track_production_steps(id);
                match self.apply_single(Command::RemoveTrack { id }) {
                    Ok(step) => {
                        pre_steps.push(step);
                        Ok(Applied {
                            steps: pre_steps,
                            key: None,
                        })
                    }
                    Err(error) => {
                        Applied {
                            steps: pre_steps,
                            key: None,
                        }
                        .undo(self)?;
                        Err(error)
                    }
                }
            }
            command => {
                let key = MergeKey::of(&command);
                Ok(Applied {
                    steps: vec![self.apply_single(command)?],
                    key,
                })
            }
        }
    }

    fn place_audio_clip(&mut self, command: Command, id: ClipId, start: Tick) -> Result<Applied> {
        let original = self.audio_clip(id).ok_or(Error::MissingClip(id))?.start;
        let steps = self.run_atomic_steps(|project, steps| {
            let placement = project.apply_single(command)?;
            let clip = match &placement.forward {
                Edit::RestoreClip { clip } => clip.id,
                _ => id,
            };
            steps.push(placement);
            if clip != id {
                if let Some(props) = project.clip_mix_props(id).copied() {
                    steps.push(project.apply_single(Command::SetClipMixProps {
                        clip,
                        props: Some(props),
                    })?);
                }
                if let Some(color) = project.clip_color(id) {
                    steps.push(project.apply_single(Command::SetClipColor {
                        clip,
                        color: Some(color),
                    })?);
                }
            }
            if let Some(mut warp) = project.clip_warp_spec(id).cloned() {
                for pin in &mut warp.pins {
                    pin.song_tick = Tick(
                        pin.song_tick
                            .0
                            .checked_add(start.0 - original.0)
                            .ok_or(Error::LimitExceeded("warp pin time"))?,
                    );
                }
                steps.push(project.apply_single(Command::SetClipWarpSpec {
                    clip,
                    warp: Some(warp),
                })?);
            }
            Ok(())
        })?;
        Ok(Applied { steps, key: None })
    }

    fn apply_batch(&mut self, commands: Vec<Command>) -> Result<Applied> {
        if commands.is_empty() {
            return Err(Error::InvariantViolation(InvariantViolation::EmptyBatch));
        }
        let next_id = self.next_id;
        let mut steps = Vec::new();
        for command in commands {
            match self.apply(command) {
                Ok(applied) => steps.extend(applied.steps),
                Err(error) => {
                    Applied { steps, key: None }.undo(self)?;
                    self.next_id = next_id;
                    return Err(error);
                }
            }
        }
        Ok(Applied { steps, key: None })
    }

    fn apply_single(&mut self, command: Command) -> Result<Step> {
        Ok(match command {
            Command::AddTrack { name } => {
                let id = self.add_track(name)?;
                let position = self.tracks.len() - 1;
                step(
                    Edit::RestoreTrack {
                        track: self.tracks[position].clone(),
                        position,
                    },
                    Edit::RemoveTrack { id },
                )
            }
            Command::AddTrackWithKind {
                name,
                kind,
                parent_group,
            } => {
                let id = self.add_track_with_kind(name, kind, parent_group)?;
                let position = self.tracks.len() - 1;
                step(
                    Edit::RestoreTrack {
                        track: self.tracks[position].clone(),
                        position,
                    },
                    Edit::RemoveTrack { id },
                )
            }
            Command::SetTrackKind { id, kind } => {
                let old = self.set_track_kind(id, kind)?;
                step(
                    Edit::SetTrackKind { id, kind },
                    Edit::SetTrackKind { id, kind: old },
                )
            }
            Command::SetTrackParent { id, parent } => {
                let old = self.set_track_parent(id, parent)?;
                step(
                    Edit::SetTrackParent { id, parent },
                    Edit::SetTrackParent { id, parent: old },
                )
            }
            Command::SetTrackSends { id, sends } => {
                let old = self.set_track_sends(id, sends)?;
                let new_sends = self
                    .track(id)
                    .expect("track existence validated")
                    .sends
                    .clone();
                step(
                    Edit::SetTrackSends {
                        id,
                        sends: new_sends,
                    },
                    Edit::SetTrackSends { id, sends: old },
                )
            }
            Command::SetCueRouting { cue } => {
                let old = self.set_cue_routing(cue)?;
                let new_cue = self.cue_routing.clone();
                step(
                    Edit::SetCueRouting { cue: new_cue },
                    Edit::SetCueRouting { cue: old },
                )
            }
            Command::SetClipMixProps { clip, props } => {
                let track = self.clip_track(clip);
                let old = self.set_clip_mix_props(clip, props)?;
                Step {
                    forward: Edit::SetClipMixProps { clip, props },
                    inverse: Edit::SetClipMixProps { clip, props: old },
                    track,
                }
            }
            Command::SetNoteExpression { note, expression } => {
                let old = self.set_note_expression(note, expression.clone())?;
                step(
                    Edit::SetNoteExpression { note, expression },
                    Edit::SetNoteExpression {
                        note,
                        expression: old,
                    },
                )
            }
            Command::SetSegmentCurve {
                target,
                tick,
                curve,
            } => {
                let old = self.set_segment_curve(target.clone(), tick, curve)?;
                step(
                    Edit::SetSegmentCurve {
                        target: target.clone(),
                        tick,
                        curve,
                    },
                    Edit::SetSegmentCurve {
                        target,
                        tick,
                        curve: old,
                    },
                )
            }
            Command::SetCurveLane { target, curves } => {
                let old = self.set_curve_lane(target.clone(), curves.clone())?;
                step(
                    Edit::SetCurveLane {
                        target: target.clone(),
                        curves,
                    },
                    Edit::SetCurveLane {
                        target,
                        curves: old,
                    },
                )
            }
            Command::SetClipWarpSpec { clip, warp } => {
                let track = self.clip_track(clip);
                let old = self.set_clip_warp_spec(clip, warp.clone())?;
                Step {
                    forward: Edit::SetClipWarpSpec { clip, warp },
                    inverse: Edit::SetClipWarpSpec { clip, warp: old },
                    track,
                }
            }
            Command::SetDeviceSurface { device, surface } => {
                let old = self.set_device_surface(device, surface.clone())?;
                step(
                    Edit::SetDeviceSurface { device, surface },
                    Edit::SetDeviceSurface {
                        device,
                        surface: old,
                    },
                )
            }
            Command::SetPanelSurface { panel, surface } => {
                let old = self.set_panel_surface(panel, surface.clone())?;
                step(
                    Edit::SetPanelSurface { panel, surface },
                    Edit::SetPanelSurface {
                        panel,
                        surface: old,
                    },
                )
            }
            Command::SetProjectStudioFlags { flags } => {
                let old = self.set_studio_flags(flags.clone())?;
                step(
                    Edit::SetProjectStudioFlags { flags },
                    Edit::SetProjectStudioFlags { flags: old },
                )
            }
            Command::SetSavedInsert { track, insert } => {
                let old = self.set_saved_insert(track, insert.clone())?;
                owned_step(
                    track,
                    Edit::SetSavedInsert { track, insert },
                    Edit::SetSavedInsert { track, insert: old },
                )
            }
            Command::SetTrackUiMeta { track, meta } => {
                let normalized = meta.filter(|m| !m.is_default());
                let old = self.set_track_ui_meta(track, normalized.clone())?;
                owned_step(
                    track,
                    Edit::SetTrackUiMeta {
                        track,
                        meta: normalized,
                    },
                    Edit::SetTrackUiMeta { track, meta: old },
                )
            }
            Command::SetTrackIo { id, io } => {
                let normalized = (!io.is_default()).then_some(io);
                let old = self.set_track_io_route(id, normalized)?;
                owned_step(
                    id,
                    Edit::SetTrackIo { id, io: normalized },
                    Edit::SetTrackIo { id, io: old },
                )
            }
            Command::SetClipColor { clip, color } => {
                let track = self.clip_track(clip);
                let old = self.set_clip_color(clip, color)?;
                Step {
                    forward: Edit::SetClipColor { clip, color },
                    inverse: Edit::SetClipColor { clip, color: old },
                    track,
                }
            }
            Command::RemoveTrack { id } => {
                let (track, position) = self.remove_track(id)?;
                step(
                    Edit::RemoveTrack { id },
                    Edit::RestoreTrack { track, position },
                )
            }
            Command::RenameTrack { id, name } => {
                let old = self.rename_track(id, name.clone())?;
                step(
                    Edit::RenameTrack { id, name },
                    Edit::RenameTrack { id, name: old },
                )
            }
            Command::MoveTrack { id, position } => {
                let old = self.move_track(id, position)?;
                step(
                    Edit::MoveTrack { id, position },
                    Edit::MoveTrack { id, position: old },
                )
            }
            Command::SetTrackMix { id, mix } => {
                let mix = validate_mix(mix)?;
                let old = self.set_track_mix(id, mix)?;
                step(
                    Edit::SetTrackMix { id, mix },
                    Edit::SetTrackMix { id, mix: old },
                )
            }
            Command::AddAsset {
                rel_path,
                content_hash,
                channels,
                sample_rate,
                frames,
            } => {
                let id = self.add_asset(rel_path, content_hash, channels, sample_rate, frames)?;
                step(
                    Edit::RestoreAsset {
                        asset: self.assets[&id].clone(),
                    },
                    Edit::RemoveAsset { id },
                )
            }
            Command::RemoveAsset { id } => {
                let asset = self.remove_asset(id)?;
                step(Edit::RemoveAsset { id }, Edit::RestoreAsset { asset })
            }
            Command::AddClip {
                track,
                asset,
                start,
                source_offset,
                source_frames,
            } => self.insert_audio(Clip {
                id: ClipId(self.next_id),
                track,
                asset,
                start,
                source_offset,
                source_frames,
                stretch_length: None,
            })?,
            Command::DuplicateAudioClip { id, track, start } => {
                self.duplicate_audio(id, track, start)?
            }
            Command::MoveClip { id, track, start } => {
                let old = self.clip(id)?;
                if track != old.track && self.clip_referenced_by_take_lane(id) {
                    return Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange));
                }
                if self.container_of_clip(id).is_some() {
                    let preview = Clip {
                        track,
                        start,
                        ..old
                    };
                    let end =
                        self.checked_end(&preview, &mut crate::model::RateViews::default())?;
                    self.check_clip_container_bounds(id, track, start, end)?;
                }
                self.set_clip_position(id, track, start)?;
                owned_step(
                    old.track,
                    Edit::MoveClip { id, track, start },
                    Edit::MoveClip {
                        id,
                        track: old.track,
                        start: old.start,
                    },
                )
            }
            Command::SetTempoMap { tempo_map } => {
                let old = self.set_tempo_map(tempo_map.clone())?;
                step(
                    Edit::SetTempoMap { tempo_map },
                    Edit::SetTempoMap { tempo_map: old },
                )
            }
            Command::SetMeterMap { meter_map } => {
                let old = self.set_meter_map(meter_map.clone());
                step(
                    Edit::SetMeterMap { meter_map },
                    Edit::SetMeterMap { meter_map: old },
                )
            }
            Command::SetLoopRange(range) => {
                let old = self.set_loop_range(range)?;
                step(Edit::SetLoopRange(range), Edit::SetLoopRange(old))
            }
            Command::SetEdgeFades(fades) => {
                let old = self.set_edge_fades(fades)?;
                step(Edit::SetEdgeFades(fades), Edit::SetEdgeFades(old))
            }
            Command::AddDevice {
                track,
                position,
                kind,
                module_version,
                enabled,
                params,
            } => {
                let id = self.add_device(track, position, kind, module_version, enabled, params)?;
                let device = self.device(id).cloned().ok_or(Error::MissingDevice(id))?;
                owned_step(
                    track,
                    Edit::RestoreDevice {
                        track,
                        position,
                        device,
                    },
                    Edit::RemoveDevice { id },
                )
            }
            Command::RemoveDevice { id } => {
                let (track, position, device) = self.remove_device(id)?;
                owned_step(
                    track,
                    Edit::RemoveDevice { id },
                    Edit::RestoreDevice {
                        track,
                        position,
                        device,
                    },
                )
            }
            Command::MoveDevice {
                id,
                track,
                position,
            } => {
                let (old_track, old_position) = self.move_device(id, track, position)?;
                owned_step(
                    old_track,
                    Edit::MoveDevice {
                        id,
                        track,
                        position,
                    },
                    Edit::MoveDevice {
                        id,
                        track: old_track,
                        position: old_position,
                    },
                )
            }
            Command::SetDeviceEnabled { id, enabled } => {
                let (track, old) = self.set_device_enabled(id, enabled)?;
                owned_step(
                    track,
                    Edit::SetDeviceEnabled { id, enabled },
                    Edit::SetDeviceEnabled { id, enabled: old },
                )
            }
            Command::SetDeviceParam { id, key, value } => {
                let value = validate_param_value(value)?;
                self.device(id).ok_or(Error::MissingDevice(id))?;
                let leaf = self
                    .resolve(&Addr { device: id, key })
                    .ok_or(Error::InvariantViolation(InvariantViolation::ParamMissing))?;
                let (id, key) = (leaf.device, leaf.key);
                let (track, old) = self.set_device_param(id, key.clone(), Some(value))?;
                owned_step(
                    track,
                    Edit::SetDeviceParam {
                        id,
                        key: key.clone(),
                        value: Some(value),
                    },
                    Edit::SetDeviceParam {
                        id,
                        key,
                        value: old,
                    },
                )
            }
            Command::SetDeviceAsset { id, slot, asset } => {
                let (track, old) = self.set_device_asset(id, &slot, asset)?;
                owned_step(
                    track,
                    Edit::SetDeviceAsset {
                        id,
                        slot: slot.clone(),
                        asset,
                    },
                    Edit::SetDeviceAsset {
                        id,
                        slot,
                        asset: old,
                    },
                )
            }
            command @ (Command::AddSuiteDevice { .. }
            | Command::AddNode { .. }
            | Command::RemoveNode { .. }
            | Command::Connect { .. }
            | Command::Disconnect { .. }
            | Command::SetWireAmount { .. }
            | Command::SetSuitePorts { .. }
            | Command::SetExposed { .. }
            | Command::SetPresets { .. }
            | Command::SetPanel { .. }
            | Command::RemovePanel { .. }) => self.apply_suite_command(command)?,
            Command::ReplaceInstance {
                id,
                kind,
                module_version,
                params,
                inner,
            } => {
                let device = self.device(id).ok_or(Error::MissingDevice(id))?;
                let assets = if device.kind == kind {
                    device.assets.clone()
                } else {
                    BTreeMap::new()
                };
                let instance = Instance {
                    kind,
                    module_version,
                    params,
                    assets,
                    inner,
                };
                self.apply_replace(id, instance)?
            }
            Command::AddNoteClip { .. } => self.apply_note_command(command)?,
            command @ (Command::AddLane { .. }
            | Command::RemoveLane { .. }
            | Command::RetargetLane { .. }
            | Command::EditLane { .. }) => self.apply_lane_command(command)?,
            Command::CopyToArranger { .. }
            | Command::CopyToArrangerMode { .. }
            | Command::CopyToLauncher { .. }
            | Command::CopyToLauncherMode { .. }
            | Command::ClearLauncherSlot { .. }
            | Command::DuplicateClipLinked { .. }
            | Command::LinkClips { .. }
            | Command::MakeClipUnique { .. }
            | Command::DuplicateDevice { .. }
            | Command::RemoveClip { .. }
            | Command::TrimClip { .. }
            | Command::SplitStretchedClip { .. }
            | Command::SetClipStretch { .. }
            | Command::CropStretchedClip { .. }
            | Command::DuplicateNoteClip { .. }
            | Command::MoveNoteClip { .. }
            | Command::MoveNoteClipTo { .. }
            | Command::ResizeNoteClip { .. }
            | Command::SplitNoteClip { .. }
            | Command::RemoveNoteClip { .. }
            | Command::AddNotes { .. }
            | Command::RemoveNotes { .. }
            | Command::SetNotes { .. }
            | Command::EditNotes { .. }
            | Command::NestClipsToContainer { .. }
            | Command::AddContainerChild { .. }
            | Command::RemoveContainerChild { .. }
            | Command::MoveContainer { .. }
            | Command::ResizeContainer { .. }
            | Command::UnpackContainer { .. }
            | Command::AddTakeLane { .. }
            | Command::SetTakeLaneSourceClip { .. }
            | Command::SetCompRegion { .. }
            | Command::RemoveTakeLane { .. }
            | Command::SetNodePosition { .. }
            | Command::Batch(_) => {
                unreachable!("this command is applied directly")
            }
        })
    }

    pub(crate) fn clear_clip_production_steps(&mut self, clip: ClipId) -> Vec<Step> {
        let mut steps = Vec::new();
        let track = self.clip_track(clip);
        if let Some(old) = self.production.clip_mix.remove(&clip) {
            steps.push(Step {
                forward: Edit::SetClipMixProps { clip, props: None },
                inverse: Edit::SetClipMixProps {
                    clip,
                    props: Some(old),
                },
                track,
            });
        }
        if let Some(old) = self.production.clip_warps.remove(&clip) {
            steps.push(Step {
                forward: Edit::SetClipWarpSpec { clip, warp: None },
                inverse: Edit::SetClipWarpSpec {
                    clip,
                    warp: Some(old),
                },
                track,
            });
        }
        if let Some(old) = self.production.clip_colors.remove(&clip) {
            steps.push(Step {
                forward: Edit::SetClipColor { clip, color: None },
                inverse: Edit::SetClipColor {
                    clip,
                    color: Some(old),
                },
                track,
            });
        }
        steps
    }

    fn clear_note_production_steps(&mut self, command: &Command) -> Vec<Step> {
        let mut steps = Vec::new();
        match command {
            Command::RemoveNoteClip { id } => {
                let note_ids: Vec<NoteId> = self
                    .note_clip(*id)
                    .map(|clip| clip.notes().iter().map(|note| note.id).collect())
                    .unwrap_or_default();
                for note in note_ids {
                    if let Some(old) = self.production.note_expressions.remove(&note) {
                        steps.push(step(
                            Edit::SetNoteExpression {
                                note,
                                expression: None,
                            },
                            Edit::SetNoteExpression {
                                note,
                                expression: Some(old),
                            },
                        ));
                    }
                }
                steps.extend(self.clear_clip_production_steps(*id));
            }
            Command::RemoveNotes { ids, .. } => {
                for &note in ids {
                    if let Some(old) = self.production.note_expressions.remove(&note) {
                        steps.push(step(
                            Edit::SetNoteExpression {
                                note,
                                expression: None,
                            },
                            Edit::SetNoteExpression {
                                note,
                                expression: Some(old),
                            },
                        ));
                    }
                }
            }
            Command::SetNotes { clip, .. } => {
                let note_ids: Vec<NoteId> = self
                    .note_clip(*clip)
                    .map(|clip| clip.notes().iter().map(|note| note.id).collect())
                    .unwrap_or_default();
                for note in note_ids {
                    if let Some(old) = self.production.note_expressions.remove(&note) {
                        steps.push(step(
                            Edit::SetNoteExpression {
                                note,
                                expression: None,
                            },
                            Edit::SetNoteExpression {
                                note,
                                expression: Some(old),
                            },
                        ));
                    }
                }
            }
            _ => {}
        }
        steps
    }

    fn clear_device_production_steps(&mut self, id: DeviceId) -> Vec<Step> {
        let Some(device) = self.device(id) else {
            return Vec::new();
        };
        let (device_ids, panel_ids) = self.device_subtree_ids(device);
        let mut steps = Vec::new();
        for &device in &device_ids {
            if let Some(old) = self.production.device_surfaces.remove(&device) {
                steps.push(step(
                    Edit::SetDeviceSurface {
                        device,
                        surface: None,
                    },
                    Edit::SetDeviceSurface {
                        device,
                        surface: Some(old),
                    },
                ));
            }
        }
        for panel in panel_ids {
            if let Some(old) = self.production.panel_surfaces.remove(&panel) {
                steps.push(step(
                    Edit::SetPanelSurface {
                        panel,
                        surface: None,
                    },
                    Edit::SetPanelSurface {
                        panel,
                        surface: Some(old),
                    },
                ));
            }
        }
        let tracks_to_update: Vec<TrackId> = self
            .production
            .track_ui
            .iter()
            .filter_map(|(&track, ui)| match &ui.active_automation_target {
                Some(Target::Param(addr)) if device_ids.contains(&addr.device) => Some(track),
                _ => None,
            })
            .collect();
        for track in tracks_to_update {
            if let Some(old) = self.production.track_ui.get(&track).cloned() {
                let mut next = old.clone();
                next.active_automation_target = None;
                let normalized = (!next.is_default()).then_some(next);
                match &normalized {
                    Some(ui) => {
                        self.production.track_ui.insert(track, ui.clone());
                    }
                    None => {
                        self.production.track_ui.remove(&track);
                    }
                }
                steps.push(owned_step(
                    track,
                    Edit::SetTrackUiMeta {
                        track,
                        meta: normalized,
                    },
                    Edit::SetTrackUiMeta {
                        track,
                        meta: Some(old),
                    },
                ));
            }
        }
        steps
    }

    fn clear_panel_production_steps(&mut self, panel: PanelId) -> Vec<Step> {
        let mut steps = Vec::new();
        if let Some(old) = self.production.panel_surfaces.remove(&panel) {
            steps.push(step(
                Edit::SetPanelSurface {
                    panel,
                    surface: None,
                },
                Edit::SetPanelSurface {
                    panel,
                    surface: Some(old),
                },
            ));
        }
        steps
    }

    fn clear_lane_production_steps(&mut self, id: LaneId) -> Vec<Step> {
        let Some(target) = self.lanes.get(&id).map(|lane| lane.target.clone()) else {
            return Vec::new();
        };
        let remaining_same_target = self
            .lanes
            .values()
            .filter(|lane| lane.id != id && lane.target == target)
            .count();
        if remaining_same_target > 0 {
            return Vec::new();
        }
        let mut steps = Vec::new();
        if let Some(old) = self.production.curve_lanes.remove(&target) {
            steps.push(step(
                Edit::SetCurveLane {
                    target: target.clone(),
                    curves: None,
                },
                Edit::SetCurveLane {
                    target,
                    curves: Some(old),
                },
            ));
        }
        steps
    }

    fn clear_track_production_steps(&mut self, id: TrackId) -> Vec<Step> {
        let device_ids: Vec<DeviceId> = self
            .track(id)
            .map(|track| track.devices.iter().map(|device| device.id).collect())
            .unwrap_or_default();
        let mut steps = Vec::new();
        for device in device_ids {
            steps.extend(self.clear_device_production_steps(device));
        }
        if let Some(old) = self.saved_inserts.remove(&id) {
            steps.push(owned_step(
                id,
                Edit::SetSavedInsert {
                    track: id,
                    insert: None,
                },
                Edit::SetSavedInsert {
                    track: id,
                    insert: Some(old),
                },
            ));
        }
        if let Some(old) = self.production.track_ui.remove(&id) {
            steps.push(owned_step(
                id,
                Edit::SetTrackUiMeta {
                    track: id,
                    meta: None,
                },
                Edit::SetTrackUiMeta {
                    track: id,
                    meta: Some(old),
                },
            ));
        }
        if let Some(old) = self.production.track_io.remove(&id) {
            steps.push(owned_step(
                id,
                Edit::SetTrackIo { id, io: None },
                Edit::SetTrackIo { id, io: Some(old) },
            ));
        }
        let referencing_tracks: Vec<TrackId> = self
            .production
            .track_io
            .iter()
            .filter_map(|(&other, io)| {
                let refs_id = matches!(
                    io.input,
                    crate::TrackInputSource::TrackOutput { track } if track == id
                ) || matches!(io.output, crate::TrackOutputDest::Track(t) if t == id)
                    || io.sidechain_source == Some(id);
                refs_id.then_some(other)
            })
            .collect();
        for other in referencing_tracks {
            if let Some(old) = self.production.track_io.get(&other).copied() {
                let mut next = old;
                if matches!(next.input, crate::TrackInputSource::TrackOutput { track } if track == id)
                {
                    next.input = crate::TrackInputSource::None;
                }
                if matches!(next.output, crate::TrackOutputDest::Track(t) if t == id) {
                    next.output = crate::TrackOutputDest::ParentOrMaster;
                }
                if next.sidechain_source == Some(id) {
                    next.sidechain_source = None;
                }
                let normalized = (!next.is_default()).then_some(next);
                match normalized {
                    Some(io) => {
                        self.production.track_io.insert(other, io);
                    }
                    None => {
                        self.production.track_io.remove(&other);
                    }
                }
                steps.push(owned_step(
                    other,
                    Edit::SetTrackIo {
                        id: other,
                        io: normalized,
                    },
                    Edit::SetTrackIo {
                        id: other,
                        io: Some(old),
                    },
                ));
            }
        }
        steps
    }
}
