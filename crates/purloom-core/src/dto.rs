use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::clip_pool::{ClipPool, ClipPoolId, ClipPoolKind, ContainerClip, ContainerId, TakeLane};
use crate::lanes_dto::{
    build_lanes, check_lane_dto_counts, lane_dtos, lane_ids, prune_lanes, LaneDto,
};
use crate::launcher_dto::{
    build_slots, launcher_dtos, launcher_note_lengths, prune_launcher_slots, LauncherSlotDto,
    LAUNCHER_READER_VERSION,
};
use crate::model::{
    validate_mix, validate_param_value, validate_params, within_cap, CueRouting, SendSpec, SendTap,
    TrackKind, MAX_DEVICES_PER_TRACK,
};
use crate::notes::check_note_lens;
use crate::notes_dto::{
    build_note_clips, note_clip_dtos, note_dto_len, note_ids, prune_note_clips, NoteClipDto,
};
use crate::production_dto::{
    build_production, production_dto, prune_production, ProductionMetaDto,
};
use crate::project_file::{
    CLIP_MUTE_READER_VERSION, FADES_READER_VERSION, MIXING_HIERARCHY_READER_VERSION,
    NODE_POSITIONS_READER_VERSION, PRODUCTION_EXTENSIONS_READER_VERSION,
    SHARING_CONTAINER_READER_VERSION,
};
use crate::suite_dto::{build_suite, check_file_limits, prune_suite, suite_dto, SuiteDto};
use crate::suite_index::IdIndex;
use crate::validate::{check_ids, validate_entities};
use crate::{
    Asset, AssetId, Clip, ClipId, Device, DeviceId, EdgeFadeMode, EdgeFades, Error,
    InvariantViolation, LaneId, LoopRange, Meter, MeterMap, ModuleKind, ParamKey, Project, Result,
    Tempo, TempoMap, Tick, Track, TrackId, TrackMix, MAX_ASSETS, MAX_CLIPS, MAX_TEMPO_CHANGES,
    MAX_TRACKS,
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileV1 {
    pub(crate) format: String,
    pub(crate) version: u64,
    pub(crate) min_reader: u64,
    pub(crate) preferred_sample_rate: u32,
    pub(crate) next_id: u64,
    pub(crate) tempo_map: TempoMapDto,
    pub(crate) meter_map: Vec<MeterChangeDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) loop_range: Option<LoopRangeDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) edge_fades: Option<EdgeFadesDto>,
    pub(crate) assets: Vec<AssetDto>,
    pub(crate) tracks: Vec<TrackDto>,
    pub(crate) clips: Vec<ClipDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) note_clips: Vec<NoteClipDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) lanes: Vec<LaneDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) launcher_slots: Vec<LauncherSlotDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cue_routing: Option<CueRoutingDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) clip_pools: Vec<ClipPoolDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) clip_links: Vec<ClipLinkDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) containers: Vec<ContainerClipDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) take_lanes: Vec<TakeLaneDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) production: Option<ProductionMetaDto>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "crate::saved_insert_dto"
    )]
    pub(crate) saved_inserts: BTreeMap<TrackId, crate::SavedInsert>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoopRangeDto {
    pub(crate) start: i64,
    pub(crate) end: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EdgeFadesDto {
    length_us: u32,
    mode: EdgeFadeModeDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EdgeFadeModeDto {
    Always,
    OnDemand,
}

impl From<EdgeFades> for EdgeFadesDto {
    fn from(fades: EdgeFades) -> Self {
        Self {
            length_us: fades.length_us,
            mode: match fades.mode {
                EdgeFadeMode::Always => EdgeFadeModeDto::Always,
                EdgeFadeMode::OnDemand => EdgeFadeModeDto::OnDemand,
            },
        }
    }
}

impl From<&EdgeFadesDto> for EdgeFades {
    fn from(dto: &EdgeFadesDto) -> Self {
        Self {
            length_us: dto.length_us,
            mode: match dto.mode {
                EdgeFadeModeDto::Always => EdgeFadeMode::Always,
                EdgeFadeModeDto::OnDemand => EdgeFadeMode::OnDemand,
            },
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TempoMapDto {
    pub(crate) initial_milli_bpm: u32,
    pub(crate) changes: Vec<TempoChangeDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TempoChangeDto {
    pub(crate) tick: i64,
    pub(crate) milli_bpm: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MeterChangeDto {
    pub(crate) tick: i64,
    pub(crate) numerator: u8,
    pub(crate) denominator: u8,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AssetDto {
    pub(crate) id: u64,
    pub(crate) rel_path: String,
    pub(crate) content_hash: String,
    pub(crate) channels: u16,
    pub(crate) sample_rate: u32,
    pub(crate) frames: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TrackKindDto {
    #[default]
    AudioOrInstrument,
    Group,
    Return,
    Master,
}

fn is_default_track_kind(kind: &TrackKindDto) -> bool {
    *kind == TrackKindDto::AudioOrInstrument
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SendTapDto {
    PreFader,
    PostFader,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SendSpecDto {
    pub(crate) target: u64,
    pub(crate) gain: f32,
    pub(crate) tap: SendTapDto,
    pub(crate) enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CueRoutingDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output_bus: Option<u64>,
    pub(crate) gain: f32,
    pub(crate) mute: bool,
    pub(crate) solo_exclusive: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) cued_tracks: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClipPoolKindDto {
    Audio,
    Notes,
    Container,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipPoolDto {
    pub(crate) id: u64,
    pub(crate) kind: ClipPoolKindDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipLinkDto {
    pub(crate) clip: u64,
    pub(crate) pool: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContainerClipDto {
    pub(crate) id: u64,
    pub(crate) track: u64,
    pub(crate) start: i64,
    pub(crate) length: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) children: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sub_containers: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TakeLaneDto {
    pub(crate) id: u64,
    pub(crate) track: u64,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) active_ranges: Vec<CompRangeRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_clip: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct CompRangeRow(pub(crate) i64, pub(crate) i64, pub(crate) u64);

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrackDto {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) mix: MixDto,
    pub(crate) devices: Vec<DeviceDto>,
    #[serde(default, skip_serializing_if = "is_default_track_kind")]
    pub(crate) kind: TrackKindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent_group: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sends: Vec<SendSpecDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MixDto {
    pub(crate) gain: f32,
    pub(crate) pan: f32,
    pub(crate) mute: bool,
    pub(crate) solo: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceDto {
    pub(crate) id: u64,
    pub(crate) kind: String,
    pub(crate) module_version: u32,
    pub(crate) enabled: bool,
    pub(crate) params: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) assets: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) def: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) inner: Option<Box<SuiteDto>>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipDto {
    pub(crate) id: u64,
    pub(crate) track: u64,
    pub(crate) asset: u64,
    pub(crate) start: i64,
    pub(crate) source_offset: i64,
    pub(crate) source_frames: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stretch_length: Option<i64>,
}

const ROOT_KEYS: [&str; 22] = [
    "format",
    "version",
    "min_reader",
    "preferred_sample_rate",
    "next_id",
    "tempo_map",
    "meter_map",
    "loop_range",
    "edge_fades",
    "assets",
    "tracks",
    "clips",
    "note_clips",
    "lanes",
    "launcher_slots",
    "cue_routing",
    "clip_pools",
    "clip_links",
    "containers",
    "take_lanes",
    "production",
    "saved_inserts",
];
const TEMPO_MAP_KEYS: [&str; 2] = ["initial_milli_bpm", "changes"];
const TEMPO_CHANGE_KEYS: [&str; 2] = ["tick", "milli_bpm"];
const METER_CHANGE_KEYS: [&str; 3] = ["tick", "numerator", "denominator"];
const LOOP_RANGE_KEYS: [&str; 2] = ["start", "end"];
const EDGE_FADES_KEYS: [&str; 2] = ["length_us", "mode"];
const ASSET_KEYS: [&str; 6] = [
    "id",
    "rel_path",
    "content_hash",
    "channels",
    "sample_rate",
    "frames",
];
const TRACK_KEYS: [&str; 7] = [
    "id",
    "name",
    "mix",
    "devices",
    "kind",
    "parent_group",
    "sends",
];
const SEND_KEYS: [&str; 4] = ["target", "gain", "tap", "enabled"];
const CUE_ROUTING_KEYS: [&str; 5] = [
    "output_bus",
    "gain",
    "mute",
    "solo_exclusive",
    "cued_tracks",
];
const CLIP_POOL_KEYS: [&str; 2] = ["id", "kind"];
const CLIP_LINK_KEYS: [&str; 2] = ["clip", "pool"];
const CONTAINER_KEYS: [&str; 7] = [
    "id",
    "track",
    "start",
    "length",
    "children",
    "sub_containers",
    "link",
];
const TAKE_LANE_KEYS: [&str; 5] = ["id", "track", "name", "active_ranges", "source_clip"];
const COMP_RANGE_COLUMNS: usize = 3;
const MIX_KEYS: [&str; 4] = ["gain", "pan", "mute", "solo"];
const DEVICE_KEYS: [&str; 8] = [
    "id",
    "kind",
    "module_version",
    "enabled",
    "params",
    "assets",
    "def",
    "inner",
];
pub(crate) const CLIP_KEYS: [&str; 7] = [
    "id",
    "track",
    "asset",
    "start",
    "source_offset",
    "source_frames",
    "stretch_length",
];

pub(crate) fn retain_keys<'a>(
    value: &'a mut Value,
    keys: &[&str],
) -> Option<&'a mut Map<String, Value>> {
    let map = value.as_object_mut()?;
    map.retain(|key, _| keys.contains(&key.as_str()));
    Some(map)
}

pub(crate) fn items(value: Option<&mut Value>) -> impl Iterator<Item = &mut Value> {
    value.and_then(Value::as_array_mut).into_iter().flatten()
}

pub(crate) fn prune_all(value: Option<&mut Value>, keys: &[&str]) {
    for item in items(value) {
        retain_keys(item, keys);
    }
}

pub(crate) fn prune_device(device: &mut Value) {
    if let Some(map) = retain_keys(device, &DEVICE_KEYS) {
        if let Some(inner) = map.get_mut("inner") {
            prune_suite(inner);
        }
    }
}

pub(crate) fn check_before_pruning(source: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct RetainedClipMixKeys {
        #[serde(rename = "clip")]
        _clip: u64,
        #[serde(default, rename = "muted")]
        _muted: bool,
    }

    #[derive(Deserialize)]
    struct RetainedProductionKeys {
        #[serde(default, rename = "clip_mix")]
        _clip_mix: Vec<RetainedClipMixKeys>,
    }

    #[derive(Deserialize)]
    struct RetainedProjectKeys {
        #[serde(default, rename = "production")]
        _production: Option<RetainedProductionKeys>,
        #[serde(
            default,
            rename = "saved_inserts",
            deserialize_with = "crate::saved_insert_dto::deserialize"
        )]
        _inserts: BTreeMap<TrackId, crate::SavedInsert>,
    }

    serde_json::from_str::<RetainedProjectKeys>(source)?;
    Ok(())
}

pub(crate) fn prune_unknown_fields(root: &mut Value) {
    let Some(root) = retain_keys(root, &ROOT_KEYS) else {
        return;
    };
    if let Some(tempo_map) = root
        .get_mut("tempo_map")
        .and_then(|value| retain_keys(value, &TEMPO_MAP_KEYS))
    {
        prune_all(tempo_map.get_mut("changes"), &TEMPO_CHANGE_KEYS);
    }
    prune_all(root.get_mut("meter_map"), &METER_CHANGE_KEYS);
    if let Some(range) = root.get_mut("loop_range") {
        retain_keys(range, &LOOP_RANGE_KEYS);
    }
    if let Some(fades) = root.get_mut("edge_fades") {
        retain_keys(fades, &EDGE_FADES_KEYS);
    }
    prune_all(root.get_mut("assets"), &ASSET_KEYS);
    for track in items(root.get_mut("tracks")) {
        if let Some(track) = retain_keys(track, &TRACK_KEYS) {
            if let Some(mix) = track.get_mut("mix") {
                retain_keys(mix, &MIX_KEYS);
            }
            for device in items(track.get_mut("devices")) {
                prune_device(device);
            }
            prune_all(track.get_mut("sends"), &SEND_KEYS);
        }
    }
    prune_all(root.get_mut("clips"), &CLIP_KEYS);
    prune_note_clips(root.get_mut("note_clips"));
    prune_lanes(root.get_mut("lanes"));
    prune_launcher_slots(root.get_mut("launcher_slots"));
    if let Some(cue) = root.get_mut("cue_routing") {
        retain_keys(cue, &CUE_ROUTING_KEYS);
    }
    prune_all(root.get_mut("clip_pools"), &CLIP_POOL_KEYS);
    prune_all(root.get_mut("clip_links"), &CLIP_LINK_KEYS);
    prune_all(root.get_mut("containers"), &CONTAINER_KEYS);
    for lane in items(root.get_mut("take_lanes")) {
        if let Some(map) = retain_keys(lane, &TAKE_LANE_KEYS) {
            for row in items(map.get_mut("active_ranges")) {
                if let Some(cols) = row.as_array_mut() {
                    cols.truncate(COMP_RANGE_COLUMNS);
                }
            }
        }
    }
    prune_production(root.get_mut("production"));
}

impl FileV1 {
    pub(crate) fn from_project(project: &Project, format: &str, version: u64) -> Self {
        Self {
            format: format.to_owned(),
            version,
            min_reader: version,
            preferred_sample_rate: project.preferred_sample_rate,
            next_id: project.next_id,
            tempo_map: tempo_map_dto(&project.tempo_map),
            meter_map: project
                .meter_map
                .entries()
                .iter()
                .map(|(tick, meter)| MeterChangeDto {
                    tick: tick.0,
                    numerator: meter.numerator(),
                    denominator: meter.denominator(),
                })
                .collect(),
            loop_range: project.loop_range.map(|range| LoopRangeDto {
                start: range.start.0,
                end: range.end.0,
            }),
            edge_fades: (project.edge_fades != EdgeFades::LEGACY)
                .then(|| project.edge_fades.into()),
            assets: project
                .assets
                .values()
                .map(|asset| AssetDto {
                    id: asset.id.0,
                    rel_path: asset.rel_path.clone(),
                    content_hash: asset.content_hash.clone(),
                    channels: asset.channels,
                    sample_rate: asset.sample_rate,
                    frames: asset.frames,
                })
                .collect(),
            tracks: project.tracks.iter().map(track_dto).collect(),
            clips: project.clips.values().map(clip_dto).collect(),
            note_clips: note_clip_dtos(project),
            lanes: lane_dtos(project),
            launcher_slots: launcher_dtos(project),
            cue_routing: (!project.cue_routing.is_default()).then(|| CueRoutingDto {
                output_bus: project.cue_routing.output_bus.map(|id| id.0),
                gain: project.cue_routing.gain,
                mute: project.cue_routing.mute,
                solo_exclusive: project.cue_routing.solo_exclusive,
                cued_tracks: project
                    .cue_routing
                    .cued_tracks
                    .iter()
                    .map(|id| id.0)
                    .collect(),
            }),
            clip_pools: project
                .clip_pools
                .values()
                .map(|pool| ClipPoolDto {
                    id: pool.id.0,
                    kind: match pool.kind {
                        ClipPoolKind::Audio => ClipPoolKindDto::Audio,
                        ClipPoolKind::Notes => ClipPoolKindDto::Notes,
                        ClipPoolKind::Container => ClipPoolKindDto::Container,
                    },
                })
                .collect(),
            clip_links: project
                .clip_links
                .iter()
                .map(|(clip, pool)| ClipLinkDto {
                    clip: clip.0,
                    pool: pool.0,
                })
                .collect(),
            containers: project
                .containers
                .values()
                .map(|c| ContainerClipDto {
                    id: c.id.0,
                    track: c.track.0,
                    start: c.start.0,
                    length: c.length.0,
                    children: c.children.iter().map(|id| id.0).collect(),
                    sub_containers: c.sub_containers.iter().map(|id| id.0).collect(),
                    link: c.link.map(|id| id.0),
                })
                .collect(),
            take_lanes: project
                .take_lanes
                .values()
                .map(|lane| TakeLaneDto {
                    id: lane.id.0,
                    track: lane.track.0,
                    name: lane.name.clone(),
                    active_ranges: lane
                        .active_ranges
                        .iter()
                        .map(|&(s, e, cid)| CompRangeRow(s.0, e.0, cid.0))
                        .collect(),
                    source_clip: lane.source_clip.map(|cid| cid.0),
                })
                .collect(),
            production: production_dto(&project.production),
            saved_inserts: project.saved_inserts.clone(),
        }
    }

    pub(crate) fn into_project(self) -> Result<Project> {
        if self.min_reader == 0
            || self.min_reader > self.version
            || (!self.saved_inserts.is_empty()
                && self.min_reader < crate::SAVED_INSERT_READER_VERSION)
            || (self.min_reader < CLIP_MUTE_READER_VERSION
                && self
                    .production
                    .as_ref()
                    .is_some_and(ProductionMetaDto::has_muted_clips))
        {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let edge_fades = self
            .edge_fades
            .as_ref()
            .map_or(EdgeFades::LEGACY, EdgeFades::from);
        if edge_fades != EdgeFades::LEGACY && self.min_reader < FADES_READER_VERSION {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let cue_routing = self
            .cue_routing
            .as_ref()
            .map(build_cue_routing)
            .transpose()?
            .unwrap_or_default();
        let has_mixing_hierarchy = !cue_routing.is_default()
            || self.tracks.iter().any(|track| {
                track.kind != TrackKindDto::AudioOrInstrument
                    || track.parent_group.is_some()
                    || !track.sends.is_empty()
            });
        if has_mixing_hierarchy && self.min_reader < MIXING_HIERARCHY_READER_VERSION {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let has_sharing_or_containers = !self.clip_pools.is_empty()
            || !self.clip_links.is_empty()
            || !self.containers.is_empty()
            || !self.take_lanes.is_empty();
        if has_sharing_or_containers && self.min_reader < SHARING_CONTAINER_READER_VERSION {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let has_production = self
            .production
            .as_ref()
            .is_some_and(|meta| !meta.is_empty());
        if has_production && self.min_reader < PRODUCTION_EXTENSIONS_READER_VERSION {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let has_take_source_clip = self
            .take_lanes
            .iter()
            .any(|lane| lane.source_clip.is_some());
        within_cap(
            self.tracks.len(),
            MAX_TRACKS,
            InvariantViolation::TrackCount,
        )?;
        within_cap(
            self.assets.len(),
            MAX_ASSETS,
            InvariantViolation::AssetCount,
        )?;
        within_cap(self.clips.len(), MAX_CLIPS, InvariantViolation::ClipCount)?;
        check_file_limits(&self.tracks)?;
        if !self.launcher_slots.is_empty() && self.min_reader < LAUNCHER_READER_VERSION {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        if self.min_reader < NODE_POSITIONS_READER_VERSION
            && self
                .tracks
                .iter()
                .flat_map(|track| &track.devices)
                .filter_map(|device| device.inner.as_deref())
                .any(SuiteDto::has_node_positions)
        {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        check_note_lens(
            self.note_clips
                .iter()
                .map(note_dto_len)
                .chain(launcher_note_lengths(&self.launcher_slots)),
        )?;
        check_lane_dto_counts(&self.lanes)?;
        check_file_ids(&self)?;
        let tempo_map = build_tempo_map(&self.tempo_map)?;
        let meter_map = build_meter_map(&self.meter_map)?;
        let assets = self
            .assets
            .into_iter()
            .map(|dto| {
                let mut asset = Asset {
                    id: AssetId(dto.id),
                    rel_path: dto.rel_path,
                    content_hash: dto.content_hash,
                    channels: dto.channels,
                    sample_rate: dto.sample_rate,
                    frames: dto.frames,
                };
                asset.content_hash.make_ascii_lowercase();
                (asset.id, asset)
            })
            .collect();
        let tracks = self
            .tracks
            .into_iter()
            .map(build_track)
            .collect::<Result<Vec<_>>>()?;
        let clips = self
            .clips
            .into_iter()
            .map(build_clip)
            .map(|clip| (clip.id, clip))
            .collect();
        let ids = IdIndex::from_tracks(&tracks);
        let launcher_slots = build_slots(self.launcher_slots)?;
        if self.min_reader < crate::project_file::STRETCH_READER_VERSION
            && crate::project_file::has_stretch(&clips, &launcher_slots)
        {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let launcher_ids = launcher_slots
            .values()
            .flat_map(crate::LauncherClip::ids)
            .collect();
        let clip_pools = self
            .clip_pools
            .into_iter()
            .map(|dto| {
                let id = ClipPoolId(dto.id);
                let kind = match dto.kind {
                    ClipPoolKindDto::Audio => ClipPoolKind::Audio,
                    ClipPoolKindDto::Notes => ClipPoolKind::Notes,
                    ClipPoolKindDto::Container => ClipPoolKind::Container,
                };
                (id, ClipPool { id, kind })
            })
            .collect();
        let mut clip_links = BTreeMap::new();
        for dto in self.clip_links {
            if clip_links
                .insert(ClipId(dto.clip), ClipPoolId(dto.pool))
                .is_some()
            {
                return Err(Error::InvariantViolation(
                    InvariantViolation::ClipPoolMismatch,
                ));
            }
        }
        let containers = self
            .containers
            .into_iter()
            .map(|dto| {
                let id = ContainerId(dto.id);
                (
                    id,
                    ContainerClip {
                        id,
                        track: TrackId(dto.track),
                        start: Tick(dto.start),
                        length: Tick(dto.length),
                        children: dto.children.into_iter().map(ClipId).collect(),
                        sub_containers: dto.sub_containers.into_iter().map(ContainerId).collect(),
                        link: dto.link.map(ClipPoolId),
                    },
                )
            })
            .collect();
        let take_lanes = self
            .take_lanes
            .into_iter()
            .map(|dto| {
                let id = LaneId(dto.id);
                (
                    id,
                    TakeLane {
                        id,
                        track: TrackId(dto.track),
                        name: dto.name,
                        active_ranges: dto
                            .active_ranges
                            .into_iter()
                            .map(|CompRangeRow(s, e, c)| (Tick(s), Tick(e), ClipId(c)))
                            .collect(),
                        source_clip: dto.source_clip.map(ClipId),
                    },
                )
            })
            .collect();
        let production = build_production(self.production)?;
        if (production.has_studio_state() || has_take_source_clip)
            && self.min_reader < crate::project_file::STUDIO_STATE_READER_VERSION
        {
            return Err(Error::InvariantViolation(InvariantViolation::MinReader));
        }
        let mut project = Project {
            preferred_sample_rate: self.preferred_sample_rate,
            next_id: self.next_id,
            tempo_map,
            meter_map,
            loop_range: self.loop_range.map(|dto| LoopRange {
                start: Tick(dto.start),
                end: Tick(dto.end),
            }),
            edge_fades,
            assets,
            index: tracks
                .iter()
                .map(|track| (track.id, Default::default()))
                .collect(),
            tracks,
            clips,
            note_clips: build_note_clips(self.note_clips),
            lanes: build_lanes(self.lanes)?,
            launcher_slots,
            launcher_ids,
            clip_pools,
            clip_links,
            containers,
            take_lanes,
            cue_routing,
            production,
            saved_inserts: self.saved_inserts,
            asset_refs: BTreeMap::new(),
            ids,
            stats: Default::default(),
        };
        let mut placed = Vec::with_capacity(project.clips.len());
        validate_entities(&project, |entry| placed.push(entry))?;
        for entry in &placed {
            *project.asset_refs.entry(entry.clip.asset).or_default() += 1;
        }
        project.rebuild_indexes(placed);
        Ok(project)
    }
}

pub(crate) fn clip_dto(clip: &Clip) -> ClipDto {
    ClipDto {
        id: clip.id.0,
        track: clip.track.0,
        asset: clip.asset.0,
        start: clip.start.0,
        source_offset: clip.source_offset,
        source_frames: clip.source_frames,
        stretch_length: clip.stretch_length.map(|length| length.0),
    }
}

pub(crate) fn build_clip(dto: ClipDto) -> Clip {
    Clip {
        id: ClipId(dto.id),
        track: TrackId(dto.track),
        asset: AssetId(dto.asset),
        start: Tick(dto.start),
        source_offset: dto.source_offset,
        source_frames: dto.source_frames,
        stretch_length: dto.stretch_length.map(Tick),
    }
}

fn check_file_ids(file: &FileV1) -> Result<()> {
    let ids = file
        .assets
        .iter()
        .map(|asset| asset.id)
        .chain(file.tracks.iter().map(|track| track.id))
        .chain(
            file.tracks
                .iter()
                .flat_map(|track| track.devices.iter().map(|device| device.id)),
        )
        .chain(file.clips.iter().map(|clip| clip.id))
        .chain(note_ids(&file.note_clips))
        .chain(lane_ids(&file.lanes))
        .chain(file.clip_pools.iter().map(|pool| pool.id))
        .chain(file.containers.iter().map(|container| container.id))
        .chain(file.take_lanes.iter().map(|lane| lane.id));
    check_ids(ids, file.next_id)
}

fn tempo_map_dto(tempo_map: &TempoMap) -> TempoMapDto {
    let mut changes = tempo_map.changes();
    let initial_milli_bpm = changes
        .next()
        .map_or(Tempo::DEFAULT.milli_bpm(), |(_, tempo)| tempo.milli_bpm());
    TempoMapDto {
        initial_milli_bpm,
        changes: changes
            .map(|(tick, tempo)| TempoChangeDto {
                tick: tick.0,
                milli_bpm: tempo.milli_bpm(),
            })
            .collect(),
    }
}

fn build_tempo_map(dto: &TempoMapDto) -> Result<TempoMap> {
    if dto.changes.len() > MAX_TEMPO_CHANGES {
        return Err(Error::InvariantViolation(
            InvariantViolation::TempoChangeCount,
        ));
    }
    let changes = dto
        .changes
        .iter()
        .map(|change| Ok((Tick(change.tick), Tempo::from_milli_bpm(change.milli_bpm)?)))
        .collect::<Result<Vec<_>>>()?;
    TempoMap::new(Tempo::from_milli_bpm(dto.initial_milli_bpm)?, &changes)
}

fn build_meter_map(entries: &[MeterChangeDto]) -> Result<MeterMap> {
    let entries = entries
        .iter()
        .map(|entry| {
            Ok((
                Tick(entry.tick),
                Meter::new(entry.numerator, entry.denominator)?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    MeterMap::new(&entries)
}

fn build_cue_routing(dto: &CueRoutingDto) -> Result<CueRouting> {
    let cue = CueRouting {
        output_bus: dto.output_bus.map(TrackId),
        gain: dto.gain,
        mute: dto.mute,
        solo_exclusive: dto.solo_exclusive,
        cued_tracks: dto.cued_tracks.iter().copied().map(TrackId).collect(),
    };
    let normalized = crate::model::validate_cue_routing_fields(&cue)?;
    if normalized.gain.to_bits() != dto.gain.to_bits() {
        return Err(Error::InvariantViolation(InvariantViolation::CueRouting));
    }
    Ok(cue)
}

fn track_dto(track: &Track) -> TrackDto {
    TrackDto {
        id: track.id.0,
        name: track.name.clone(),
        mix: MixDto {
            gain: track.mix.gain,
            pan: track.mix.pan,
            mute: track.mix.mute,
            solo: track.mix.solo,
        },
        devices: track.devices.iter().map(device_dto).collect(),
        kind: match track.kind {
            TrackKind::AudioOrInstrument => TrackKindDto::AudioOrInstrument,
            TrackKind::Group => TrackKindDto::Group,
            TrackKind::Return => TrackKindDto::Return,
            TrackKind::Master => TrackKindDto::Master,
        },
        parent_group: track.parent_group.map(|id| id.0),
        sends: track
            .sends
            .iter()
            .map(|send| SendSpecDto {
                target: send.target.0,
                gain: send.gain,
                tap: match send.tap {
                    SendTap::PreFader => SendTapDto::PreFader,
                    SendTap::PostFader => SendTapDto::PostFader,
                },
                enabled: send.enabled,
            })
            .collect(),
    }
}

pub(crate) fn device_dto(device: &Device) -> DeviceDto {
    DeviceDto {
        id: device.id.0,
        kind: device.kind.as_str().to_owned(),
        module_version: device.module_version,
        enabled: device.enabled,
        params: device
            .params
            .iter()
            .map(|(key, value)| (key.as_str().to_owned(), *value))
            .collect(),
        assets: device
            .assets
            .iter()
            .map(|(slot, asset)| (slot.as_str().to_owned(), asset.0))
            .collect(),
        def: device.def,
        inner: device
            .inner
            .as_deref()
            .map(|inner| Box::new(suite_dto(inner))),
    }
}

fn build_track(dto: TrackDto) -> Result<Track> {
    if dto.devices.len() > MAX_DEVICES_PER_TRACK {
        return Err(Error::InvariantViolation(InvariantViolation::DeviceCount));
    }
    let mix = validate_mix(TrackMix {
        gain: dto.mix.gain,
        pan: dto.mix.pan,
        mute: dto.mix.mute,
        solo: dto.mix.solo,
    })?;
    let devices = dto
        .devices
        .into_iter()
        .map(|device| build_device_at(device, 0))
        .collect::<Result<Vec<_>>>()?;
    let kind = match dto.kind {
        TrackKindDto::AudioOrInstrument => TrackKind::AudioOrInstrument,
        TrackKindDto::Group => TrackKind::Group,
        TrackKindDto::Return => TrackKind::Return,
        TrackKindDto::Master => TrackKind::Master,
    };
    let sends = dto
        .sends
        .into_iter()
        .map(|send| SendSpec {
            target: TrackId(send.target),
            gain: send.gain,
            tap: match send.tap {
                SendTapDto::PreFader => SendTap::PreFader,
                SendTapDto::PostFader => SendTap::PostFader,
            },
            enabled: send.enabled,
        })
        .collect::<Vec<_>>();
    let normalized_sends = crate::model::validate_send_specs(&sends)?;
    if normalized_sends
        .iter()
        .zip(&sends)
        .any(|(norm, raw)| norm.gain.to_bits() != raw.gain.to_bits())
    {
        return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
    }
    Ok(Track {
        id: TrackId(dto.id),
        name: dto.name,
        mix,
        devices,
        kind,
        parent_group: dto.parent_group.map(TrackId),
        sends,
    })
}

pub(crate) fn build_device_at(dto: DeviceDto, level: usize) -> Result<Device> {
    if dto.assets.len() > crate::model::MAX_DEVICE_ASSET_SLOTS {
        return Err(Error::LimitExceeded("device asset slots"));
    }
    let inner = dto
        .inner
        .map(|inner| build_suite(*inner, level + 1).map(Box::new))
        .transpose()?;
    let mut params = BTreeMap::new();
    for (key, value) in dto.params {
        params.insert(ParamKey::new(key)?, validate_param_value(value)?);
    }
    Ok(Device {
        id: DeviceId(dto.id),
        kind: ModuleKind::new(dto.kind)?,
        module_version: dto.module_version,
        enabled: dto.enabled,
        params: validate_params(params)?,
        assets: dto
            .assets
            .into_iter()
            .map(|(slot, id)| Ok((ParamKey::new(slot)?, AssetId(id))))
            .collect::<Result<_>>()?,
        def: dto.def,
        inner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes_dto::{LANE_KEYS, PARAM_TARGET_KEYS, POINT_COLUMNS, TARGET_KEYS};
    use crate::notes_dto::{NOTE_CLIP_KEYS, NOTE_COLUMNS};
    use crate::suite_dto::{
        BINDING_KEYS, END_KEYS, EXPOSED_KEYS, ORIGIN_KEYS, PANEL_KEYS, PORT_KEYS, PRESET_KEYS,
        SUITE_KEYS, WIRE_KEYS,
    };
    use crate::{Addr, Command, LanePoint, NewNote, Shape, Target};

    fn sample() -> Value {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/a.wav", "a".repeat(64), 2, 44_100, 1_000)
            .unwrap();
        let track = project.add_track("T").unwrap();
        project.add_clip(track, asset, Tick(0), 0, 10).unwrap();
        let device = project
            .add_device(
                track,
                0,
                ModuleKind::new("gain").unwrap(),
                1,
                true,
                BTreeMap::from([(ParamKey::new("level").unwrap(), 0.5)]),
            )
            .unwrap();
        let note_clip = ClipId(project.next_id);
        let first_note = NewNote {
            start: Tick(0),
            length: Tick(1),
            key: 60,
            velocity: 100,
        };
        let point = LanePoint {
            tick: Tick(0),
            value: 0.5,
            shape: Shape::Linear,
        };
        let addr = Addr {
            device,
            key: ParamKey::new("level").unwrap(),
        };
        for command in [
            Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(10),
            },
            Command::AddNotes {
                clip: note_clip,
                notes: vec![first_note],
            },
            Command::AddLane {
                target: Target::Param(addr),
                points: vec![point],
            },
            Command::AddLane {
                target: Target::Gain(track),
                points: vec![point],
            },
            Command::AddLane {
                target: Target::Pan(track),
                points: vec![point],
            },
        ] {
            project.apply(command).unwrap();
        }
        assert_eq!(project.tempo_map.changes().count(), 1);
        project
            .set_loop_range(Some(LoopRange {
                start: Tick(0),
                end: Tick(10),
            }))
            .unwrap();
        serde_json::to_value(FileV1::from_project(&project, "purloom-project", 1)).unwrap()
    }

    #[test]
    fn a_clip_list_over_the_cap_is_refused_before_any_clip_is_checked() {
        let with_clips = |count: usize| {
            let mut file: FileV1 = serde_json::from_value(sample()).unwrap();
            file.next_id = 10 + count as u64;
            file.clips = (0..count)
                .map(|index| ClipDto {
                    id: 10 + index as u64,
                    track: 0,
                    asset: 0,
                    start: 0,
                    source_offset: 0,
                    source_frames: 1,
                    stretch_length: None,
                })
                .collect();
            file
        };
        assert!(matches!(
            with_clips(MAX_CLIPS).into_project(),
            Err(Error::MissingTrack(_))
        ));
        let mut hostile = with_clips(MAX_CLIPS + 1);
        hostile.clips[MAX_CLIPS].id = 10;
        assert!(matches!(
            hostile.into_project(),
            Err(Error::InvariantViolation(InvariantViolation::ClipCount))
        ));
    }

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn sorted(keys: &[&str]) -> Vec<String> {
        let mut keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn known_key_lists_match_the_serialized_shape_at_every_level() {
        let mut value = sample();
        value["tempo_map"]["changes"] = serde_json::json!([{ "tick": 5, "milli_bpm": 90_000 }]);
        let expect = |value: &Value, known: &[&str]| {
            assert_eq!(
                keys(value)
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                sorted(known)
            );
        };
        value["launcher_slots"] = serde_json::json!([]);
        value["edge_fades"] = serde_json::to_value(EdgeFadesDto::from(EdgeFades::LEGACY)).unwrap();
        value["clips"][0]["stretch_length"] = serde_json::json!(240);
        value["tracks"][0]["kind"] = serde_json::json!("audio_or_instrument");
        value["tracks"][0]["parent_group"] = serde_json::json!(null);
        value["tracks"][0]["sends"] = serde_json::json!([{
            "target": 2, "gain": 0.5, "tap": "post_fader", "enabled": true
        }]);
        value["cue_routing"] = serde_json::json!({
            "output_bus": null,
            "gain": 1.0,
            "mute": false,
            "solo_exclusive": false,
            "cued_tracks": []
        });
        value["clip_pools"] = serde_json::json!([{ "id": 99, "kind": "audio" }]);
        value["clip_links"] = serde_json::json!([{ "clip": 3, "pool": 99 }]);
        value["containers"] = serde_json::json!([{
            "id": 100, "track": 2, "start": 0, "length": 10,
            "children": [3], "sub_containers": [], "link": null
        }]);
        value["take_lanes"] = serde_json::json!([{
            "id": 101, "track": 2, "name": "Comp", "active_ranges": [[0, 10, 3]], "source_clip": 3
        }]);
        value["production"] = serde_json::json!({
            "clip_mix": [{
                "clip": 3, "fade_in_ticks": 10, "fade_out_ticks": 10,
                "fade_in_curve": 0.0, "fade_out_curve": 0.0, "gain_db": 0.0,
                "loop_enabled": false, "loop_length_ticks": 480, "reverse": false,
                "pitch_semitones": 0.0, "muted": true
            }],
            "note_expressions": [{
                "note": 6, "release_velocity": 64, "pitch_bend_cents": 0.0,
                "timbre": 0.5, "pressure": 0.25, "pan": 0.0, "gain_db": 0.0, "chance": 1.0,
                "pitch_envelope": [{ "offset_ticks": 0, "value": 0.0, "curve": { "kind": "curve", "tension": 0.5 } }],
                "pressure_envelope": [],
                "timbre_envelope": []
            }],
            "curve_lanes": [{
                "target": { "gain": 2 },
                "segments": [{ "tick": 0, "curve": { "kind": "s_curve", "tension": 0.25 } }]
            }],
            "clip_warps": [{
                "clip": 3, "mode": "beats",
                "pins": [{ "source_frame": 0, "song_tick": 0, "locked": true }]
            }],
            "device_surfaces": [{
                "device": 4,
                "surface": {
                    "columns": 4, "rows": 2,
                    "controls": [{
                        "kind": "knob", "col": 0, "row": 0, "col_span": 1, "row_span": 1,
                        "target_param": "level", "label": "Level"
                    }]
                }
            }],
            "panel_surfaces": [{
                "panel": 11,
                "surface": { "columns": 2, "rows": 1, "controls": [] }
            }],
            "studio_flags": {
                "metronome_enabled": true,
                "automation_write_enabled": false,
                "groove_pct": 25,
                "key_signature": { "root_pitch_class": 0, "scale_code": 0 },
                "snap_division": "1/16",
                "grid_division": "1/16",
                "comp_settings": {
                    "crossfade_ms": 12.0,
                    "curve": 0.0,
                    "zero_cross": true,
                    "auto_xfade": true,
                    "hide_unused": false
                }
            },
            "track_ui": [{
                "track": 2,
                "hue_index": 1,
                "custom_color": [255, 128, 0, 255],
                "folded": false,
                "automation_open": true,
                "active_automation_target": { "gain": 2 }
            }],
            "track_io": [{
                "track": 2,
                "input": { "kind": "all_midi", "channel": null },
                "output": { "kind": "master" },
                "sidechain_source": null
            }],
            "clip_colors": [{
                "clip": 3,
                "color": [255, 128, 0, 255]
            }]
        });
        value["saved_inserts"] = serde_json::json!([]);
        expect(&value, &ROOT_KEYS);
        expect(
            &value["production"],
            &crate::production_dto::PRODUCTION_KEYS,
        );
        expect(
            &value["production"]["clip_mix"][0],
            &crate::production_dto::CLIP_MIX_KEYS,
        );
        expect(
            &value["production"]["note_expressions"][0],
            &crate::production_dto::NOTE_EXPR_KEYS,
        );
        expect(
            &value["production"]["note_expressions"][0]["pitch_envelope"][0],
            &crate::production_dto::EXPR_BREAKPOINT_KEYS,
        );
        expect(
            &value["production"]["note_expressions"][0]["pitch_envelope"][0]["curve"],
            &crate::production_dto::SEGMENT_CURVE_KEYS,
        );
        expect(
            &value["production"]["curve_lanes"][0],
            &crate::production_dto::CURVE_LANE_KEYS,
        );
        expect(
            &value["production"]["curve_lanes"][0]["segments"][0],
            &crate::production_dto::CURVE_SEGMENT_KEYS,
        );
        expect(
            &value["production"]["clip_warps"][0],
            &crate::production_dto::CLIP_WARP_KEYS,
        );
        expect(
            &value["production"]["clip_warps"][0]["pins"][0],
            &crate::production_dto::WARP_PIN_KEYS,
        );
        expect(
            &value["production"]["device_surfaces"][0],
            &crate::production_dto::DEVICE_SURFACE_KEYS,
        );
        expect(
            &value["production"]["panel_surfaces"][0],
            &crate::production_dto::PANEL_SURFACE_KEYS,
        );
        expect(
            &value["production"]["device_surfaces"][0]["surface"],
            &crate::production_dto::SURFACE_DEF_KEYS,
        );
        expect(
            &value["production"]["device_surfaces"][0]["surface"]["controls"][0],
            &crate::production_dto::SURFACE_CONTROL_KEYS,
        );
        expect(
            &value["production"]["studio_flags"],
            &crate::production_dto::STUDIO_FLAGS_KEYS,
        );
        expect(
            &value["production"]["studio_flags"]["key_signature"],
            &crate::production_dto::KEY_SIGNATURE_KEYS,
        );
        expect(
            &value["production"]["studio_flags"]["comp_settings"],
            &crate::production_dto::COMP_SETTINGS_KEYS,
        );
        expect(
            &value["production"]["track_ui"][0],
            &crate::production_dto::TRACK_UI_KEYS,
        );
        expect(
            &value["production"]["track_io"][0],
            &crate::production_dto::TRACK_IO_KEYS,
        );
        expect(
            &value["production"]["clip_colors"][0],
            &crate::production_dto::CLIP_COLOR_KEYS,
        );
        expect(&value["tempo_map"], &TEMPO_MAP_KEYS);
        expect(&value["tempo_map"]["changes"][0], &TEMPO_CHANGE_KEYS);
        expect(&value["meter_map"][0], &METER_CHANGE_KEYS);
        expect(&value["loop_range"], &LOOP_RANGE_KEYS);
        expect(&value["edge_fades"], &EDGE_FADES_KEYS);
        expect(&value["assets"][0], &ASSET_KEYS);
        expect(&value["tracks"][0], &TRACK_KEYS);
        expect(&value["tracks"][0]["mix"], &MIX_KEYS);
        expect(&value["tracks"][0]["sends"][0], &SEND_KEYS);
        expect(&value["clips"][0], &CLIP_KEYS);
        expect(&value["cue_routing"], &CUE_ROUTING_KEYS);
        expect(&value["clip_pools"][0], &CLIP_POOL_KEYS);
        expect(&value["clip_links"][0], &CLIP_LINK_KEYS);
        expect(&value["containers"][0], &CONTAINER_KEYS);
        expect(&value["take_lanes"][0], &TAKE_LANE_KEYS);
        expect(&value["note_clips"][0], &NOTE_CLIP_KEYS);
        let row = value["note_clips"][0]["notes"][0].as_array().unwrap();
        assert_eq!(row.len(), NOTE_COLUMNS);
        expect(&value["lanes"][0], &LANE_KEYS);
        let kinds: Vec<&str> = (0..3)
            .map(|lane| keys(&value["lanes"][lane]["target"])[0])
            .collect();
        assert_eq!(kinds, TARGET_KEYS);
        expect(&value["lanes"][0]["target"]["param"], &PARAM_TARGET_KEYS);
        let row = value["lanes"][0]["points"][0].as_array().unwrap();
        assert_eq!(row.len(), POINT_COLUMNS);
    }

    fn suite_sample() -> Value {
        let device = |id: u64, kind: &str| {
            serde_json::json!({
                "id": id, "kind": kind, "module_version": 1, "enabled": true, "params": {}
            })
        };
        let mut leaf = device(3, "gain");
        leaf["def"] = serde_json::json!(5);
        let mut inner_suite = device(4, "purloom.suite");
        inner_suite["def"] = serde_json::json!(6);
        inner_suite["inner"] = serde_json::json!({
            "name": "inner", "nodes": [], "wires": [], "ports": [], "exposed": [],
            "panels": [], "presets": []
        });
        let mut top = device(2, "purloom.suite");
        top["inner"] = serde_json::json!({
            "name": "S",
            "nodes": [leaf, inner_suite],
            "node_positions": [{ "node": 3, "x": 20.0, "y": -10.0 }],
            "wires": [{ "id": 10, "from": { "node": 3, "key": "out" }, "to": { "key": "out" }, "amount": 0.5 }],
            "ports": [{ "key": "out", "domain": "audio", "dir": "out", "channels": 2 }],
            "exposed": [{ "key": "level", "name": "Level", "node": 3, "target": "gain" }],
            "panels": [{ "id": 11, "name": "P", "schema": 1,
                         "bindings": [{ "control": "knob", "exposed": "level" }], "blob": { "x": [1] } }],
            "presets": [{ "id": 12, "name": "Init", "values": { "level": 0.5 } }],
            "origin": { "kind": "purloom.basic-synth", "version": 1 }
        });
        serde_json::json!({
            "format": "purloom-project", "version": 5, "min_reader": 5,
            "preferred_sample_rate": 48_000, "next_id": 100,
            "tempo_map": { "initial_milli_bpm": 120_000, "changes": [] },
            "meter_map": [{ "tick": 0, "numerator": 4, "denominator": 4 }],
            "assets": [],
            "tracks": [{ "id": 1, "name": "T",
                         "mix": { "gain": 1.0, "pan": 0.0, "mute": false, "solo": false },
                         "devices": [top] }],
            "clips": []
        })
    }

    #[test]
    fn known_suite_key_lists_match_the_serialized_shape_at_every_level() {
        let file: FileV1 = serde_json::from_value(suite_sample()).unwrap();
        let value = serde_json::to_value(&file).unwrap();
        assert_eq!(value, suite_sample());
        let expect = |value: &Value, known: &[&str]| {
            assert_eq!(
                keys(value),
                sorted(known).iter().map(String::as_str).collect::<Vec<_>>()
            );
        };
        let top = &value["tracks"][0]["devices"][0];
        let suite = &top["inner"];
        let mut device = suite["nodes"][1].clone();
        device["assets"] = serde_json::json!({"sample": 99});
        expect(&device, &DEVICE_KEYS);
        expect(suite, &SUITE_KEYS);
        expect(&suite["wires"][0], &WIRE_KEYS);
        expect(&suite["wires"][0]["from"], &END_KEYS);
        expect(&suite["ports"][0], &PORT_KEYS);
        expect(&suite["exposed"][0], &EXPOSED_KEYS);
        expect(&suite["panels"][0], &PANEL_KEYS);
        expect(&suite["panels"][0]["bindings"][0], &BINDING_KEYS);
        expect(&suite["presets"][0], &PRESET_KEYS);
        expect(&suite["origin"], &ORIGIN_KEYS);
    }

    #[test]
    fn pruning_a_newer_suite_file_keeps_opaque_blobs_and_removes_unknown_keys() {
        let original = suite_sample();
        let mut value = original.clone();
        let extra = serde_json::json!("future");
        let suite = &mut value["tracks"][0]["devices"][0]["inner"];
        suite["extra"] = extra.clone();
        suite["nodes"][1]["extra"] = extra.clone();
        suite["wires"][0]["extra"] = extra.clone();
        suite["wires"][0]["to"]["extra"] = extra.clone();
        suite["ports"][0]["extra"] = extra.clone();
        suite["exposed"][0]["extra"] = extra.clone();
        suite["panels"][0]["extra"] = extra.clone();
        suite["panels"][0]["bindings"][0]["extra"] = extra.clone();
        suite["presets"][0]["extra"] = extra.clone();
        suite["origin"]["extra"] = extra;
        suite["panels"][0]["blob"]["kept"] = serde_json::json!({ "deep": [true] });
        let mut expected = original;
        expected["tracks"][0]["devices"][0]["inner"]["panels"][0]["blob"]["kept"] =
            serde_json::json!({ "deep": [true] });
        prune_unknown_fields(&mut value);
        assert_eq!(value, expected);
    }

    #[test]
    fn pruning_removes_unknown_keys_at_every_level_and_keeps_known_ones() {
        let mut original = sample();
        original["take_lanes"] = serde_json::json!([{
            "id": 101,
            "track": 2,
            "name": "Comp",
            "active_ranges": [[0, 10, 3]],
            "source_clip": 3
        }]);
        original["production"] = serde_json::json!({
            "studio_flags": {
                "metronome_enabled": true,
                "automation_write_enabled": false,
                "groove_pct": 25,
                "key_signature": { "root_pitch_class": 0, "scale_code": 0 },
                "snap_division": "1/16",
                "grid_division": "1/16",
                "comp_settings": {
                    "crossfade_ms": 12.0,
                    "curve": 0.0,
                    "zero_cross": true,
                    "auto_xfade": true,
                    "hide_unused": false
                }
            },
            "track_ui": [{
                "track": 2,
                "hue_index": 1,
                "custom_color": [255, 128, 0, 255],
                "folded": false,
                "automation_open": true,
                "active_automation_target": { "gain": 2 }
            }],
            "track_io": [{
                "track": 2,
                "input": { "kind": "all_midi", "channel": null },
                "output": { "kind": "master" },
                "sidechain_source": null
            }],
            "clip_colors": [{
                "clip": 3,
                "color": [255, 128, 0, 255]
            }]
        });
        let mut value = original.clone();
        let extra = serde_json::json!("future");
        value["extra"] = extra.clone();
        value["tempo_map"]["extra"] = extra.clone();
        value["meter_map"][0]["extra"] = extra.clone();
        value["loop_range"]["extra"] = extra.clone();
        value["assets"][0]["extra"] = extra.clone();
        value["tracks"][0]["extra"] = extra.clone();
        value["tracks"][0]["mix"]["extra"] = extra.clone();
        value["tracks"][0]["devices"][0]["extra"] = extra.clone();
        value["clips"][0]["extra"] = extra.clone();
        value["note_clips"][0]["extra"] = extra.clone();
        let row = value["note_clips"][0]["notes"][0].as_array_mut().unwrap();
        row.extend([extra.clone(), extra.clone()]);
        value["lanes"][0]["extra"] = extra.clone();
        value["lanes"][0]["target"]["extra"] = extra.clone();
        value["lanes"][0]["target"]["param"]["extra"] = extra.clone();
        let row = value["lanes"][0]["points"][0].as_array_mut().unwrap();
        row.extend([extra.clone(), extra.clone()]);
        value["take_lanes"][0]["extra"] = extra.clone();
        value["production"]["extra"] = extra.clone();
        value["production"]["studio_flags"]["extra"] = extra.clone();
        value["production"]["studio_flags"]["key_signature"]["extra"] = extra.clone();
        value["production"]["studio_flags"]["comp_settings"]["extra"] = extra.clone();
        value["production"]["track_ui"][0]["extra"] = extra.clone();
        value["production"]["track_ui"][0]["active_automation_target"]["extra"] = extra.clone();
        value["production"]["track_io"][0]["extra"] = extra.clone();
        value["production"]["track_io"][0]["input"]["extra"] = extra.clone();
        value["production"]["track_io"][0]["output"]["extra"] = extra.clone();
        value["production"]["clip_colors"][0]["extra"] = extra;
        prune_unknown_fields(&mut value);
        assert_eq!(value, original);
    }
}
