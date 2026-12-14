use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::asset_path::{path_key, validate_rel_path};
use crate::clip_pool::{ClipPool, ClipPoolId, ContainerClip, ContainerId, TakeLane};
use crate::diagnostics::{Counters, IndexStats};
use crate::index::{Placed, TrackIndex};
use crate::lanes::Lane;
use crate::notes::NoteClip;
use crate::production::ProductionMeta;
use crate::suite::Suite;
use crate::suite_check::{check_leaf_kind, validate_device_full};
use crate::suite_index::{device_entries, IdIndex, Place, Slot};
use crate::time::{MeterMap, RateMap, TempoMap, Tick, MAX_TIME};
use crate::{
    validate_track_name, Error, InvariantViolation, LaneId, LauncherClip, LauncherSlot, ModuleKind,
    ParamKey, Result, MAX_GROUP_DEPTH, MAX_SENDS_PER_TRACK,
};

pub const MIN_SAMPLE_RATE: u32 = 8_000;
pub const MAX_SAMPLE_RATE: u32 = 192_000;
pub const MAX_CHANNELS: u16 = 128;
pub const DEFAULT_PREFERRED_SAMPLE_RATE: u32 = 48_000;
pub const MAX_GAIN: f32 = 4.0;
pub const MAX_DEVICES_PER_TRACK: usize = 256;
pub const MAX_PARAMS_PER_DEVICE: usize = 1_024;
pub const MAX_ASSET_RATES: usize = 64;
pub const MAX_TRACKS: usize = 4_096;
pub const MAX_CLIPS: usize = 2_000_000;
pub const MAX_ASSETS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClipId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrackId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(pub u64);

/// Source audio metadata; `frames` counts native frames at `sample_rate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub id: AssetId,
    pub rel_path: String,
    pub content_hash: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: i64,
}

/// A source range in native asset frames placed at a tick; its end tick is derived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    pub asset: AssetId,
    pub start: Tick,
    pub source_offset: i64,
    pub source_frames: i64,
    pub stretch_length: Option<Tick>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopRange {
    pub start: Tick,
    pub end: Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeFadeMode {
    Always,
    OnDemand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeFades {
    pub length_us: u32,
    pub mode: EdgeFadeMode,
}

impl EdgeFades {
    pub const LEGACY: Self = Self {
        length_us: 4_000,
        mode: EdgeFadeMode::Always,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackMix {
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
}

impl Default for TrackMix {
    fn default() -> Self {
        Self {
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: DeviceId,
    pub kind: ModuleKind,
    pub module_version: u32,
    pub enabled: bool,
    pub params: BTreeMap<ParamKey, f64>,
    pub assets: BTreeMap<ParamKey, AssetId>,
    pub def: u32,
    pub inner: Option<Box<Suite>>,
}

pub(crate) const MAX_DEVICE_ASSET_SLOTS: usize = 16;

impl Device {
    pub(crate) fn uses_asset(&self, id: AssetId) -> bool {
        self.assets.values().any(|&asset| asset == id)
            || self
                .inner
                .as_deref()
                .is_some_and(|suite| suite.nodes.iter().any(|node| node.uses_asset(id)))
    }

    pub(crate) fn has_asset_bindings(&self) -> bool {
        !self.assets.is_empty()
            || self
                .inner
                .as_deref()
                .is_some_and(|suite| suite.nodes.iter().any(Device::has_asset_bindings))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrackKind {
    #[default]
    AudioOrInstrument,
    Group,
    Return,
    Master,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SendTap {
    PreFader,
    #[default]
    PostFader,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendSpec {
    pub target: TrackId,
    pub gain: f32,
    pub tap: SendTap,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CueRouting {
    pub output_bus: Option<TrackId>,
    pub gain: f32,
    pub mute: bool,
    pub solo_exclusive: bool,
    pub cued_tracks: BTreeSet<TrackId>,
}

impl Default for CueRouting {
    fn default() -> Self {
        Self {
            output_bus: None,
            gain: 1.0,
            mute: false,
            solo_exclusive: false,
            cued_tracks: BTreeSet::new(),
        }
    }
}

impl CueRouting {
    pub fn is_default(&self) -> bool {
        self.output_bus.is_none()
            && self.gain == 1.0
            && !self.mute
            && !self.solo_exclusive
            && self.cued_tracks.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub mix: TrackMix,
    pub devices: Vec<Device>,
    pub kind: TrackKind,
    pub parent_group: Option<TrackId>,
    pub sends: Vec<SendSpec>,
}

#[derive(Debug)]
pub struct Project {
    pub(crate) preferred_sample_rate: u32,
    pub(crate) next_id: u64,
    pub(crate) tempo_map: TempoMap,
    pub(crate) meter_map: MeterMap,
    pub(crate) loop_range: Option<LoopRange>,
    pub(crate) edge_fades: EdgeFades,
    pub(crate) assets: BTreeMap<AssetId, Asset>,
    pub(crate) tracks: Vec<Track>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
    pub(crate) note_clips: BTreeMap<ClipId, NoteClip>,
    pub(crate) lanes: BTreeMap<LaneId, Lane>,
    pub(crate) launcher_slots: BTreeMap<LauncherSlot, LauncherClip>,
    pub(crate) launcher_ids: BTreeSet<u64>,
    pub(crate) clip_pools: BTreeMap<ClipPoolId, ClipPool>,
    pub(crate) clip_links: BTreeMap<ClipId, ClipPoolId>,
    pub(crate) containers: BTreeMap<ContainerId, ContainerClip>,
    pub(crate) take_lanes: BTreeMap<LaneId, TakeLane>,
    pub(crate) cue_routing: CueRouting,
    pub(crate) production: ProductionMeta,
    pub(crate) saved_inserts: BTreeMap<TrackId, crate::SavedInsert>,
    pub(crate) index: BTreeMap<TrackId, TrackIndex>,
    pub(crate) asset_refs: BTreeMap<AssetId, usize>,
    pub(crate) ids: IdIndex,
    pub(crate) stats: Counters,
}

impl PartialEq for Project {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            preferred_sample_rate,
            next_id,
            tempo_map,
            meter_map,
            loop_range,
            edge_fades,
            assets,
            tracks,
            clips,
            note_clips,
            lanes,
            launcher_slots,
            launcher_ids: _,
            clip_pools,
            clip_links,
            containers,
            take_lanes,
            cue_routing,
            production,
            saved_inserts,
            index: _,
            asset_refs: _,
            ids: _,
            stats: _,
        } = self;
        *preferred_sample_rate == other.preferred_sample_rate
            && *next_id == other.next_id
            && *tempo_map == other.tempo_map
            && *meter_map == other.meter_map
            && *loop_range == other.loop_range
            && *edge_fades == other.edge_fades
            && *assets == other.assets
            && *tracks == other.tracks
            && *clips == other.clips
            && *note_clips == other.note_clips
            && *lanes == other.lanes
            && *launcher_slots == other.launcher_slots
            && *clip_pools == other.clip_pools
            && *clip_links == other.clip_links
            && *containers == other.containers
            && *take_lanes == other.take_lanes
            && *cue_routing == other.cue_routing
            && *production == other.production
            && *saved_inserts == other.saved_inserts
    }
}

impl Default for Project {
    fn default() -> Self {
        Self {
            preferred_sample_rate: DEFAULT_PREFERRED_SAMPLE_RATE,
            next_id: 1,
            tempo_map: TempoMap::default(),
            meter_map: MeterMap::default(),
            loop_range: None,
            edge_fades: EdgeFades::LEGACY,
            assets: BTreeMap::new(),
            tracks: Vec::new(),
            clips: BTreeMap::new(),
            note_clips: BTreeMap::new(),
            lanes: BTreeMap::new(),
            launcher_slots: BTreeMap::new(),
            launcher_ids: BTreeSet::new(),
            clip_pools: BTreeMap::new(),
            clip_links: BTreeMap::new(),
            containers: BTreeMap::new(),
            take_lanes: BTreeMap::new(),
            cue_routing: CueRouting::default(),
            production: ProductionMeta::default(),
            saved_inserts: BTreeMap::new(),
            index: BTreeMap::new(),
            asset_refs: BTreeMap::new(),
            ids: IdIndex::default(),
            stats: Counters::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct RateViews(BTreeMap<u32, RateMap>);

impl RateViews {
    pub(crate) fn get(&mut self, tempo_map: &TempoMap, rate: u32) -> Result<&RateMap> {
        match self.0.entry(rate) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => Ok(entry.insert(tempo_map.at_rate(rate)?)),
        }
    }
}

fn derived_end(view: &RateMap, start: Tick, source_frames: i64) -> Result<Tick> {
    let frame = view.frame_at_wide(start.0) + i128::from(source_frames);
    i64::try_from(view.ceil_tick_at_wide(frame))
        .ok()
        .filter(|end| *end <= MAX_TIME)
        .map(Tick)
        .ok_or(Error::InvariantViolation(InvariantViolation::ClipEnd))
}

fn normalize_f32(value: f32) -> f32 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn normalize_f64(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

pub(crate) fn within_cap(count: usize, cap: usize, violation: InvariantViolation) -> Result<()> {
    if count <= cap {
        Ok(())
    } else {
        Err(Error::InvariantViolation(violation))
    }
}

pub(crate) fn validate_mix(mix: TrackMix) -> Result<TrackMix> {
    if !(0.0..=MAX_GAIN).contains(&mix.gain) {
        return Err(Error::InvariantViolation(InvariantViolation::MixGain));
    }
    if !(-1.0..=1.0).contains(&mix.pan) {
        return Err(Error::InvariantViolation(InvariantViolation::MixPan));
    }
    Ok(TrackMix {
        gain: normalize_f32(mix.gain),
        pan: normalize_f32(mix.pan),
        ..mix
    })
}

pub(crate) fn validate_gain_value(value: f64) -> Result<f64> {
    if (0.0..=f64::from(MAX_GAIN)).contains(&value) {
        Ok(normalize_f64(value))
    } else {
        Err(Error::InvariantViolation(InvariantViolation::MixGain))
    }
}

pub(crate) fn validate_pan_value(value: f64) -> Result<f64> {
    if (-1.0..=1.0).contains(&value) {
        Ok(normalize_f64(value))
    } else {
        Err(Error::InvariantViolation(InvariantViolation::MixPan))
    }
}

pub(crate) fn validate_loop_range(range: LoopRange) -> Result<LoopRange> {
    if range.start.0 < 0 || range.end <= range.start || range.end.0 > MAX_TIME {
        return Err(Error::InvariantViolation(InvariantViolation::LoopRange));
    }
    Ok(range)
}

pub(crate) fn validate_param_value(value: f64) -> Result<f64> {
    if (0.0..=1.0).contains(&value) {
        Ok(normalize_f64(value))
    } else {
        Err(Error::InvariantViolation(InvariantViolation::ParamValue))
    }
}

pub(crate) fn validate_params(params: BTreeMap<ParamKey, f64>) -> Result<BTreeMap<ParamKey, f64>> {
    if params.len() > MAX_PARAMS_PER_DEVICE {
        return Err(Error::InvariantViolation(InvariantViolation::ParamCount));
    }
    params
        .into_iter()
        .map(|(key, value)| Ok((key, validate_param_value(value)?)))
        .collect()
}

pub(crate) fn validate_device(device: &Device) -> Result<()> {
    validate_device_full(device)
}

pub(crate) fn validate_device_params(device: &Device) -> Result<()> {
    if device.params.len() > MAX_PARAMS_PER_DEVICE {
        return Err(Error::InvariantViolation(InvariantViolation::ParamCount));
    }
    for value in device.params.values() {
        if validate_param_value(*value)?.to_bits() != value.to_bits() {
            return Err(Error::InvariantViolation(InvariantViolation::ParamValue));
        }
    }
    Ok(())
}

pub(crate) fn validate_send_specs(sends: &[SendSpec]) -> Result<Vec<SendSpec>> {
    if sends.len() > MAX_SENDS_PER_TRACK {
        return Err(Error::LimitExceeded("sends per track"));
    }
    let mut normalized = Vec::with_capacity(sends.len());
    for send in sends {
        if !(0.0..=MAX_GAIN).contains(&send.gain) {
            return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
        }
        normalized.push(SendSpec {
            gain: normalize_f32(send.gain),
            ..*send
        });
    }
    Ok(normalized)
}

pub(crate) fn validate_cue_routing_fields(cue: &CueRouting) -> Result<CueRouting> {
    if !(0.0..=MAX_GAIN).contains(&cue.gain) {
        return Err(Error::InvariantViolation(InvariantViolation::CueRouting));
    }
    Ok(CueRouting {
        gain: normalize_f32(cue.gain),
        ..cue.clone()
    })
}

pub(crate) fn validate_track_contents(track: &Track) -> Result<()> {
    let mix = validate_mix(track.mix)?;
    if mix.gain.to_bits() != track.mix.gain.to_bits()
        || mix.pan.to_bits() != track.mix.pan.to_bits()
    {
        return Err(Error::InvariantViolation(InvariantViolation::MixGain));
    }
    let sends = validate_send_specs(&track.sends)?;
    if sends
        .iter()
        .zip(&track.sends)
        .any(|(norm, raw)| norm.gain.to_bits() != raw.gain.to_bits())
    {
        return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
    }
    if track.devices.len() > MAX_DEVICES_PER_TRACK {
        return Err(Error::InvariantViolation(InvariantViolation::DeviceCount));
    }
    track.devices.iter().try_for_each(validate_device)
}

pub(crate) fn validate_asset(asset: &Asset) -> Result<()> {
    validate_rel_path(&asset.rel_path)?;
    if asset.channels == 0 || asset.channels > MAX_CHANNELS {
        return Err(Error::InvariantViolation(InvariantViolation::AssetChannels));
    }
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&asset.sample_rate) {
        return Err(Error::InvariantViolation(InvariantViolation::SampleRate));
    }
    if !(0..=MAX_TIME).contains(&asset.frames) {
        return Err(Error::InvariantViolation(InvariantViolation::AssetFrames));
    }
    if asset.content_hash.len() != 64
        || !asset
            .content_hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::InvariantViolation(InvariantViolation::ContentHash));
    }
    Ok(())
}

pub(crate) fn validate_source_range(clip: &Clip, asset: &Asset) -> Result<()> {
    if clip.source_frames <= 0 {
        return Err(Error::InvariantViolation(InvariantViolation::ClipLength));
    }
    if clip.source_offset < 0 {
        return Err(Error::InvariantViolation(InvariantViolation::SourceOffset));
    }
    if clip
        .source_offset
        .checked_add(clip.source_frames)
        .is_none_or(|end| end > asset.frames)
    {
        return Err(Error::InvariantViolation(InvariantViolation::SourceRange));
    }
    Ok(())
}

pub(crate) fn validate_preferred_rate(rate: u32) -> Result<()> {
    if (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&rate) {
        Ok(())
    } else {
        Err(Error::InvariantViolation(InvariantViolation::SampleRate))
    }
}

pub(crate) fn check_unique_paths<'a>(assets: impl Iterator<Item = &'a Asset>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for asset in assets {
        if !seen.insert(path_key(&asset.rel_path)) {
            return Err(Error::InvariantViolation(
                InvariantViolation::AssetPathDuplicate,
            ));
        }
    }
    Ok(())
}

impl Project {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_preferred_sample_rate(rate: u32) -> Result<Self> {
        validate_preferred_rate(rate)?;
        Ok(Self {
            preferred_sample_rate: rate,
            ..Self::default()
        })
    }

    pub fn preferred_sample_rate(&self) -> u32 {
        self.preferred_sample_rate
    }

    pub fn tempo_map(&self) -> &TempoMap {
        &self.tempo_map
    }

    pub fn meter_map(&self) -> &MeterMap {
        &self.meter_map
    }

    pub fn loop_range(&self) -> Option<LoopRange> {
        self.loop_range
    }

    pub fn edge_fades(&self) -> EdgeFades {
        self.edge_fades
    }

    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    pub fn snapshot(&self) -> Self {
        Self {
            preferred_sample_rate: self.preferred_sample_rate,
            next_id: self.next_id,
            tempo_map: self.tempo_map.clone(),
            meter_map: self.meter_map.clone(),
            loop_range: self.loop_range,
            edge_fades: self.edge_fades,
            assets: self.assets.clone(),
            tracks: self.tracks.clone(),
            clips: self.clips.clone(),
            note_clips: self.note_clips.clone(),
            lanes: self.lanes.clone(),
            launcher_slots: self.launcher_slots.clone(),
            launcher_ids: self.launcher_ids.clone(),
            clip_pools: self.clip_pools.clone(),
            clip_links: self.clip_links.clone(),
            containers: self.containers.clone(),
            take_lanes: self.take_lanes.clone(),
            cue_routing: self.cue_routing.clone(),
            production: self.production.clone(),
            saved_inserts: self.saved_inserts.clone(),
            index: self.index.clone(),
            asset_refs: self.asset_refs.clone(),
            ids: self.ids.clone(),
            stats: Counters::default(),
        }
    }

    pub fn assets(&self) -> &BTreeMap<AssetId, Asset> {
        &self.assets
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn clips(&self) -> &BTreeMap<ClipId, Clip> {
        &self.clips
    }

    /// The derived end tick of a clip under the current tempo map.
    pub fn clip_end(&self, id: ClipId) -> Option<Tick> {
        let clip = self.clips.get(&id)?;
        self.index.get(&clip.track)?.end_of(clip).map(Tick)
    }

    pub fn add_asset(
        &mut self,
        rel_path: impl Into<String>,
        content_hash: impl Into<String>,
        channels: u16,
        sample_rate: u32,
        frames: i64,
    ) -> Result<AssetId> {
        within_cap(
            self.assets.len() + 1,
            MAX_ASSETS,
            InvariantViolation::AssetCount,
        )?;
        let mut asset = Asset {
            id: AssetId(self.next_id),
            rel_path: rel_path.into(),
            content_hash: content_hash.into(),
            channels,
            sample_rate,
            frames,
        };
        self.validate_new_asset(&asset)?;
        asset.content_hash.make_ascii_lowercase();
        self.allocate_id()?;
        let id = asset.id;
        self.assets.insert(id, asset);
        Ok(id)
    }

    pub fn add_track(&mut self, name: impl Into<String>) -> Result<TrackId> {
        self.add_track_with_kind(name, TrackKind::AudioOrInstrument, None)
    }

    pub fn add_track_with_kind(
        &mut self,
        name: impl Into<String>,
        kind: TrackKind,
        parent_group: Option<TrackId>,
    ) -> Result<TrackId> {
        let name = name.into();
        validate_track_name(&name)?;
        within_cap(
            self.tracks.len() + 1,
            MAX_TRACKS,
            InvariantViolation::TrackCount,
        )?;
        if kind == TrackKind::Master
            && self
                .tracks
                .iter()
                .any(|track| track.kind == TrackKind::Master)
        {
            return Err(Error::InvariantViolation(
                InvariantViolation::MasterTrackCount,
            ));
        }
        if let Some(pid) = parent_group {
            if matches!(kind, TrackKind::Return | TrackKind::Master) {
                return Err(Error::InvariantViolation(InvariantViolation::TrackKind));
            }
            let parent = self.track(pid).ok_or(Error::MissingTrack(pid))?;
            if parent.kind != TrackKind::Group {
                return Err(Error::InvariantViolation(InvariantViolation::TrackKind));
            }
            if self.group_depth(pid)? + 1 > MAX_GROUP_DEPTH {
                return Err(Error::LimitExceeded("track group nesting depth"));
            }
        }
        let id = TrackId(self.allocate_id()?);
        self.tracks.push(Track {
            id,
            name,
            mix: TrackMix::default(),
            devices: Vec::new(),
            kind,
            parent_group,
            sends: Vec::new(),
        });
        self.index.insert(id, TrackIndex::default());
        Ok(id)
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.iter().find(|track| track.id == id)
    }

    pub fn child_tracks(&self, group: TrackId) -> impl Iterator<Item = &Track> {
        self.tracks
            .iter()
            .filter(move |track| track.parent_group == Some(group))
    }

    pub fn cue_routing(&self) -> &CueRouting {
        &self.cue_routing
    }

    pub fn topological_mix_order(&self) -> Result<Vec<TrackId>> {
        validate_tracks_routing_slice(&self.tracks)
    }

    pub fn add_clip(
        &mut self,
        track: TrackId,
        asset: AssetId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    ) -> Result<ClipId> {
        self.add_audio_clip(Clip {
            id: ClipId(self.next_id),
            track,
            asset,
            start,
            source_offset,
            source_frames,
            stretch_length: None,
        })
    }

    pub(crate) fn add_audio_clip(&mut self, clip: Clip) -> Result<ClipId> {
        within_cap(
            self.clips.len() + 1,
            MAX_CLIPS,
            InvariantViolation::ClipCount,
        )?;
        let clip = Clip {
            id: ClipId(self.next_id),
            ..clip
        };
        let end = self.checked_end(&clip, &mut RateViews::default())?;
        self.allocate_id()?;
        self.clips.insert(clip.id, clip);
        self.attach(Placed { clip, end: end.0 });
        Ok(clip.id)
    }

    pub fn set_clip_position(&mut self, id: ClipId, track: TrackId, start: Tick) -> Result<()> {
        let original = self.clips.get(&id).copied().ok_or(Error::MissingClip(id))?;
        let updated = Clip {
            track,
            start,
            ..original
        };
        let end = self.checked_end(&updated, &mut RateViews::default())?;
        self.replace_clip(original, updated, end);
        Ok(())
    }

    pub fn set_clip_trim(
        &mut self,
        id: ClipId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    ) -> Result<()> {
        let original = self.clips.get(&id).copied().ok_or(Error::MissingClip(id))?;
        if original.stretch_length.is_some() {
            return Err(Error::StretchedClipTrim(id));
        }
        let updated = Clip {
            start,
            source_offset,
            source_frames,
            ..original
        };
        let end = self.checked_end(&updated, &mut RateViews::default())?;
        self.replace_clip(original, updated, end);
        Ok(())
    }

    /// Removes a clip without recycling its identifier.
    pub fn remove_clip(&mut self, id: ClipId) -> Result<Clip> {
        let removed = self.clips.remove(&id).ok_or(Error::MissingClip(id))?;
        self.detach(&removed);
        Ok(removed)
    }

    pub fn restore_clip(&mut self, clip: Clip) -> Result<()> {
        within_cap(
            self.clips.len() + 1,
            MAX_CLIPS,
            InvariantViolation::ClipCount,
        )?;
        self.validate_restore_id(clip.id.0)?;
        let end = self.checked_end(&clip, &mut RateViews::default())?;
        self.clips.insert(clip.id, clip);
        self.attach(Placed { clip, end: end.0 });
        Ok(())
    }

    /// Iterates clips in ascending (start, id) order.
    pub fn clips_on_track(&self, track: TrackId) -> impl Iterator<Item = &Clip> {
        self.index
            .get(&track)
            .into_iter()
            .flat_map(|index| index.clips())
    }

    /// Returns clips overlapping [t0, t1) in ascending (start, id) order, in O(log n + k log(n / k + 1)).
    pub fn visible_clips(&self, track: TrackId, t0: Tick, t1: Tick) -> Vec<&Clip> {
        let Some(index) = self.index.get(&track) else {
            return Vec::new();
        };
        let (found, work) = index.visible(t0.0, t1.0);
        self.stats.queried(work);
        found
    }

    #[doc(hidden)]
    pub fn index_stats(&self) -> IndexStats {
        self.stats.snapshot()
    }

    #[doc(hidden)]
    pub fn index_height(&self, track: TrackId) -> Option<usize> {
        self.index.get(&track).map(TrackIndex::height)
    }

    #[doc(hidden)]
    pub fn check_index(&self) -> std::result::Result<(), String> {
        if !self
            .launcher_slots
            .values()
            .flat_map(LauncherClip::ids)
            .collect::<BTreeSet<_>>()
            .eq(&self.launcher_ids)
        {
            return Err("the launcher id index differs from the launcher clips".to_owned());
        }
        if self.ids != IdIndex::from_tracks(&self.tracks) {
            return Err("the device id index differs from the devices".to_owned());
        }
        if self.index.len() != self.tracks.len()
            || self
                .tracks
                .iter()
                .any(|track| !self.index.contains_key(&track.id))
        {
            return Err("the indexed tracks differ from the tracks".to_owned());
        }
        for (track, index) in &self.index {
            index
                .check()
                .map_err(|problem| format!("track {}: {problem}", track.0))?;
        }
        let mut views = RateViews::default();
        let mut references: BTreeMap<AssetId, usize> = BTreeMap::new();
        for clip in self.clips.values() {
            let placed = self
                .index
                .get(&clip.track)
                .and_then(|index| index.get(clip.start.0, clip.id))
                .ok_or_else(|| format!("clip {} is missing from its track index", clip.id.0))?;
            if placed.clip != *clip {
                return Err(format!("clip {} is stale in its track index", clip.id.0));
            }
            let end = self
                .checked_end(clip, &mut views)
                .map_err(|error| format!("clip {} fails validation: {error:?}", clip.id.0))?;
            if placed.end != end.0 {
                return Err(format!(
                    "clip {} is indexed to end at {} but ends at {}",
                    clip.id.0, placed.end, end.0
                ));
            }
            *references.entry(clip.asset).or_default() += 1;
        }
        let indexed: usize = self.index.values().map(TrackIndex::len).sum();
        if indexed != self.clips.len() {
            return Err(format!(
                "the indexes hold {indexed} entries for {} clips",
                self.clips.len()
            ));
        }
        if references != self.asset_refs {
            return Err("the asset reference counts differ from the clips".to_owned());
        }
        Ok(())
    }

    /// Saves through a synced temporary file, backing up an existing target.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> Result<()> {
        crate::save_atomic(self, path)
    }

    pub(crate) fn remove_track(&mut self, id: TrackId) -> Result<(Track, usize)> {
        let position = self.track_position(id)?;
        if self.index.get(&id).is_some_and(|index| !index.is_empty())
            || self.saved_inserts.contains_key(&id)
            || self.note_clips.values().any(|clip| clip.track == id)
            || self.launcher_on_track(id).next().is_some()
            || self
                .containers
                .values()
                .any(|container| container.track == id)
            || self.take_lanes.values().any(|lane| lane.track == id)
            || self
                .tracks
                .iter()
                .any(|track| track.parent_group == Some(id))
            || self
                .tracks
                .iter()
                .any(|track| track.sends.iter().any(|send| send.target == id))
            || self.cue_routing.output_bus == Some(id)
            || self.cue_routing.cued_tracks.contains(&id)
        {
            return Err(Error::TrackInUse(id));
        }
        self.index.remove(&id);
        let track = self.tracks.remove(position);
        let mut entries = Vec::new();
        for device in &track.devices {
            device_entries(device, Place::Track(id), &mut entries);
        }
        self.ids.remove(&entries);
        Ok((track, position))
    }

    pub(crate) fn remove_asset(&mut self, id: AssetId) -> Result<Asset> {
        if !self.assets.contains_key(&id) {
            return Err(Error::MissingAsset(id));
        }
        if self.asset_refs.contains_key(&id)
            || self
                .launcher_slots
                .values()
                .any(|clip| matches!(clip, LauncherClip::Audio(clip) if clip.asset == id))
            || self
                .tracks
                .iter()
                .flat_map(|track| &track.devices)
                .any(|device| device.uses_asset(id))
        {
            return Err(Error::AssetInUse(id));
        }
        Ok(self.assets.remove(&id).expect("asset existence validated"))
    }

    pub(crate) fn restore_track(&mut self, track: Track, position: usize) -> Result<()> {
        within_cap(
            self.tracks.len() + 1,
            MAX_TRACKS,
            InvariantViolation::TrackCount,
        )?;
        self.validate_restore_id(track.id.0)?;
        validate_track_contents(&track)?;
        if track.kind == TrackKind::Master
            && self
                .tracks
                .iter()
                .any(|existing| existing.kind == TrackKind::Master)
        {
            return Err(Error::InvariantViolation(
                InvariantViolation::MasterTrackCount,
            ));
        }
        track
            .devices
            .iter()
            .try_for_each(|device| self.validate_device_assets(device))?;
        if position > self.tracks.len() {
            return Err(Error::InvariantViolation(InvariantViolation::TrackOrder));
        }
        let mut candidate = self.tracks.clone();
        candidate.insert(position, track.clone());
        validate_tracks_routing_slice(&candidate)?;
        let mut entries = Vec::new();
        for device in &track.devices {
            device_entries(device, Place::Track(track.id), &mut entries);
        }
        if entries.iter().any(|(id, _)| *id == track.id.0) {
            return Err(Error::DuplicateId { id: track.id.0 });
        }
        self.index_entries(entries)?;
        self.index.insert(track.id, TrackIndex::default());
        self.tracks.insert(position, track);
        Ok(())
    }

    pub(crate) fn restore_asset(&mut self, asset: Asset) -> Result<()> {
        within_cap(
            self.assets.len() + 1,
            MAX_ASSETS,
            InvariantViolation::AssetCount,
        )?;
        self.validate_restore_id(asset.id.0)?;
        self.validate_new_asset(&asset)?;
        self.assets.insert(asset.id, asset);
        Ok(())
    }

    pub(crate) fn rename_track(&mut self, id: TrackId, name: String) -> Result<String> {
        validate_track_name(&name)?;
        let position = self.track_position(id)?;
        Ok(std::mem::replace(&mut self.tracks[position].name, name))
    }

    pub(crate) fn move_track(&mut self, id: TrackId, position: usize) -> Result<usize> {
        let from = self.track_position(id)?;
        if position >= self.tracks.len() {
            return Err(Error::InvariantViolation(InvariantViolation::TrackOrder));
        }
        let track = self.tracks.remove(from);
        self.tracks.insert(position, track);
        Ok(from)
    }

    pub(crate) fn set_track_mix(&mut self, id: TrackId, mix: TrackMix) -> Result<TrackMix> {
        let mix = validate_mix(mix)?;
        let position = self.track_position(id)?;
        Ok(std::mem::replace(&mut self.tracks[position].mix, mix))
    }

    pub(crate) fn set_track_kind(&mut self, id: TrackId, kind: TrackKind) -> Result<TrackKind> {
        let position = self.track_position(id)?;
        let old = self.tracks[position].kind;
        if old == kind {
            return Ok(old);
        }
        let mut candidate = self.tracks.clone();
        candidate[position].kind = kind;
        validate_tracks_routing_slice(&candidate)?;
        self.tracks[position].kind = kind;
        Ok(old)
    }

    pub(crate) fn set_track_parent(
        &mut self,
        id: TrackId,
        parent: Option<TrackId>,
    ) -> Result<Option<TrackId>> {
        let position = self.track_position(id)?;
        let old = self.tracks[position].parent_group;
        if old == parent {
            return Ok(old);
        }
        let mut candidate = self.tracks.clone();
        candidate[position].parent_group = parent;
        validate_tracks_routing_slice(&candidate)?;
        self.tracks[position].parent_group = parent;
        Ok(old)
    }

    pub(crate) fn set_track_sends(
        &mut self,
        id: TrackId,
        sends: Vec<SendSpec>,
    ) -> Result<Vec<SendSpec>> {
        let sends = validate_send_specs(&sends)?;
        let position = self.track_position(id)?;
        let mut candidate = self.tracks.clone();
        candidate[position].sends = sends.clone();
        validate_tracks_routing_slice(&candidate)?;
        Ok(std::mem::replace(&mut self.tracks[position].sends, sends))
    }

    pub(crate) fn set_cue_routing(&mut self, cue: CueRouting) -> Result<CueRouting> {
        let cue = validate_cue_routing_fields(&cue)?;
        if let Some(bus) = cue.output_bus {
            let _ = self.track_position(bus)?;
        }
        for &track in &cue.cued_tracks {
            let _ = self.track_position(track)?;
        }
        Ok(std::mem::replace(&mut self.cue_routing, cue))
    }

    pub(crate) fn group_depth(&self, mut id: TrackId) -> Result<usize> {
        let mut depth = 0_usize;
        let mut visited = BTreeSet::new();
        loop {
            if !visited.insert(id) {
                return Err(Error::InvariantViolation(
                    InvariantViolation::TrackGroupCycle,
                ));
            }
            depth += 1;
            if depth > MAX_GROUP_DEPTH {
                return Err(Error::LimitExceeded("track group nesting depth"));
            }
            let track = self.track(id).ok_or(Error::MissingTrack(id))?;
            match track.parent_group {
                Some(parent) => id = parent,
                None => return Ok(depth),
            }
        }
    }

    pub(crate) fn set_tempo_map(&mut self, tempo_map: TempoMap) -> Result<TempoMap> {
        let mut views = RateViews::default();
        let mut placed = Vec::with_capacity(self.clips.len());
        for clip in self.clips.values() {
            let end = self.checked_end_with_tempo(clip, &mut views, &tempo_map)?;
            placed.push(Placed {
                clip: *clip,
                end: end.0,
            });
        }
        let old = std::mem::replace(&mut self.tempo_map, tempo_map);
        self.rebuild_indexes(placed);
        Ok(old)
    }

    pub(crate) fn set_meter_map(&mut self, meter_map: MeterMap) -> MeterMap {
        std::mem::replace(&mut self.meter_map, meter_map)
    }

    pub(crate) fn set_loop_range(&mut self, range: Option<LoopRange>) -> Result<Option<LoopRange>> {
        let range = range.map(validate_loop_range).transpose()?;
        Ok(std::mem::replace(&mut self.loop_range, range))
    }

    pub(crate) fn set_edge_fades(&mut self, fades: EdgeFades) -> Result<EdgeFades> {
        crate::validate::validate_edge_fades(fades)?;
        Ok(std::mem::replace(&mut self.edge_fades, fades))
    }

    pub(crate) fn add_device(
        &mut self,
        track: TrackId,
        position: usize,
        kind: ModuleKind,
        module_version: u32,
        enabled: bool,
        params: BTreeMap<ParamKey, f64>,
    ) -> Result<DeviceId> {
        let track_position = self.track_position(track)?;
        check_device_slot(&self.tracks[track_position].devices, position)?;
        let params = validate_params(params)?;
        check_leaf_kind(&kind)?;
        let id = DeviceId(self.allocate_id()?);
        self.tracks[track_position].devices.insert(
            position,
            Device {
                id,
                kind,
                module_version,
                enabled,
                params,
                assets: BTreeMap::new(),
                def: 0,
                inner: None,
            },
        );
        self.ids.add(vec![(id.0, Slot::Node(Place::Track(track)))]);
        Ok(id)
    }

    pub(crate) fn restore_device(
        &mut self,
        track: TrackId,
        position: usize,
        device: Device,
    ) -> Result<()> {
        let track_position = self.track_position(track)?;
        self.validate_restore_id(device.id.0)?;
        validate_device(&device)?;
        self.validate_device_assets(&device)?;
        check_device_slot(&self.tracks[track_position].devices, position)?;
        let mut entries = Vec::new();
        device_entries(&device, Place::Track(track), &mut entries);
        self.index_entries(entries)?;
        self.tracks[track_position].devices.insert(position, device);
        Ok(())
    }

    pub(crate) fn remove_device(&mut self, id: DeviceId) -> Result<(TrackId, usize, Device)> {
        let (track, position) = self.find_device(id).ok_or(Error::MissingDevice(id))?;
        let device = self.tracks[track].devices.remove(position);
        let mut entries = Vec::new();
        device_entries(&device, Place::Track(self.tracks[track].id), &mut entries);
        self.ids.remove(&entries);
        Ok((self.tracks[track].id, position, device))
    }

    pub(crate) fn move_device(
        &mut self,
        id: DeviceId,
        track: TrackId,
        position: usize,
    ) -> Result<(TrackId, usize)> {
        let (from_track, from_position) = self.find_device(id).ok_or(Error::MissingDevice(id))?;
        let to_track = self.track_position(track)?;
        let mut remaining = self.tracks[to_track].devices.len();
        if to_track == from_track {
            remaining -= 1;
        } else if remaining >= MAX_DEVICES_PER_TRACK {
            return Err(Error::InvariantViolation(InvariantViolation::DeviceCount));
        }
        if position > remaining {
            return Err(Error::InvariantViolation(
                InvariantViolation::DevicePosition,
            ));
        }
        let device = self.tracks[from_track].devices.remove(from_position);
        self.tracks[to_track].devices.insert(position, device);
        self.ids.set_place(id, Place::Track(track));
        Ok((self.tracks[from_track].id, from_position))
    }

    pub(crate) fn set_device_enabled(
        &mut self,
        id: DeviceId,
        enabled: bool,
    ) -> Result<(TrackId, bool)> {
        let track = self.owner_track(id).ok_or(Error::MissingDevice(id))?;
        let device = self.device_mut(id).ok_or(Error::MissingDevice(id))?;
        Ok((track, std::mem::replace(&mut device.enabled, enabled)))
    }

    pub(crate) fn set_device_param(
        &mut self,
        id: DeviceId,
        key: ParamKey,
        value: Option<f64>,
    ) -> Result<(TrackId, Option<f64>)> {
        let owner = self.owner_track(id).ok_or(Error::MissingDevice(id))?;
        let device = self.device_mut(id).ok_or(Error::MissingDevice(id))?;
        if device.inner.is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::SuiteDevice));
        }
        let params = &mut device.params;
        let old = match value {
            Some(value) => {
                let value = validate_param_value(value)?;
                if !params.contains_key(&key) && params.len() >= MAX_PARAMS_PER_DEVICE {
                    return Err(Error::InvariantViolation(InvariantViolation::ParamCount));
                }
                params.insert(key, value)
            }
            None => Some(
                params
                    .remove(&key)
                    .ok_or(Error::InvariantViolation(InvariantViolation::ParamMissing))?,
            ),
        };
        Ok((owner, old))
    }

    pub(crate) fn validate_device_assets(&self, device: &Device) -> Result<()> {
        for &asset in device.assets.values() {
            if !self.assets.contains_key(&asset) {
                return Err(Error::MissingAsset(asset));
            }
        }
        if let Some(suite) = device.inner.as_deref() {
            suite
                .nodes
                .iter()
                .try_for_each(|node| self.validate_device_assets(node))?;
        }
        Ok(())
    }

    pub(crate) fn set_device_asset(
        &mut self,
        id: DeviceId,
        slot: &ParamKey,
        asset: Option<AssetId>,
    ) -> Result<(TrackId, Option<AssetId>)> {
        let owner = self.owner_track(id).ok_or(Error::MissingDevice(id))?;
        if let Some(asset) = asset {
            if !self.assets.contains_key(&asset) {
                return Err(Error::MissingAsset(asset));
            }
        }
        let device = self.device_mut(id).ok_or(Error::MissingDevice(id))?;
        if device.inner.is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::SuiteDevice));
        }
        let assets = &mut device.assets;
        let previous = match asset {
            Some(asset) => {
                if assets.len() >= MAX_DEVICE_ASSET_SLOTS && !assets.contains_key(slot) {
                    return Err(Error::LimitExceeded("device asset slots"));
                }
                assets.insert(slot.clone(), asset)
            }
            None => assets.remove(slot),
        };
        Ok((owner, previous))
    }

    fn find_device(&self, id: DeviceId) -> Option<(usize, usize)> {
        let Place::Track(track) = self.ids.place(id)? else {
            return None;
        };
        let track = self.tracks.iter().position(|entry| entry.id == track)?;
        let device = self.tracks[track]
            .devices
            .iter()
            .position(|device| device.id == id)?;
        Some((track, device))
    }

    fn track_position(&self, id: TrackId) -> Result<usize> {
        self.tracks
            .iter()
            .position(|track| track.id == id)
            .ok_or(Error::MissingTrack(id))
    }

    fn validate_new_asset(&self, asset: &Asset) -> Result<()> {
        validate_asset(asset)?;
        let key = path_key(&asset.rel_path);
        if self
            .assets
            .values()
            .any(|other| other.id != asset.id && path_key(&other.rel_path) == key)
        {
            return Err(Error::InvariantViolation(
                InvariantViolation::AssetPathDuplicate,
            ));
        }
        self.check_asset_rate(asset.sample_rate)
    }

    fn check_asset_rate(&self, rate: u32) -> Result<()> {
        if self.assets.values().any(|other| other.sample_rate == rate) {
            return Ok(());
        }
        let distinct: BTreeSet<u32> = self
            .assets
            .values()
            .map(|other| other.sample_rate)
            .collect();
        if distinct.len() >= MAX_ASSET_RATES {
            return Err(Error::InvariantViolation(
                InvariantViolation::AssetRateCount,
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_restore_id(&self, id: u64) -> Result<()> {
        if self.id_in_use(id) {
            return Err(Error::DuplicateId { id });
        }
        if id >= self.next_id {
            return Err(Error::IdNotBelowNextId {
                id,
                next_id: self.next_id,
            });
        }
        Ok(())
    }

    pub(crate) fn checked_end(&self, clip: &Clip, views: &mut RateViews) -> Result<Tick> {
        self.checked_end_with_tempo(clip, views, &self.tempo_map)
    }

    fn checked_end_with_tempo(
        &self,
        clip: &Clip,
        views: &mut RateViews,
        tempo: &TempoMap,
    ) -> Result<Tick> {
        if !self.index.contains_key(&clip.track) {
            return Err(Error::MissingTrack(clip.track));
        }
        let asset = self
            .assets
            .get(&clip.asset)
            .ok_or(Error::MissingAsset(clip.asset))?;
        if !(0..=MAX_TIME).contains(&clip.start.0) {
            return Err(Error::InvariantViolation(InvariantViolation::ClipStart));
        }
        validate_source_range(clip, asset)?;
        if let Some(end) = clip.checked_stretch_end()? {
            return Ok(end);
        }
        let view = views.get(tempo, asset.sample_rate)?;
        derived_end(view, clip.start, clip.source_frames)
    }

    pub(crate) fn rebuild_indexes(&mut self, placed: Vec<Placed>) {
        let mut grouped: BTreeMap<TrackId, Vec<Placed>> = self
            .tracks
            .iter()
            .map(|track| (track.id, Vec::new()))
            .collect();
        for entry in placed {
            grouped.entry(entry.clip.track).or_default().push(entry);
        }
        self.index = grouped
            .into_iter()
            .map(|(track, mut entries)| {
                entries.sort_unstable_by_key(Placed::key);
                self.stats.rebuilt();
                (track, TrackIndex::from_sorted(entries))
            })
            .collect();
    }

    fn attach(&mut self, placed: Placed) {
        let index = self
            .index
            .get_mut(&placed.clip.track)
            .expect("clip tracks are validated before they are indexed");
        let (_, work) = index.insert(placed);
        self.stats.inserted(work);
        *self.asset_refs.entry(placed.clip.asset).or_default() += 1;
    }

    fn detach(&mut self, clip: &Clip) {
        let index = self
            .index
            .get_mut(&clip.track)
            .expect("clips sit on tracks that have an index");
        let (_, work) = index.remove(clip.start.0, clip.id);
        self.stats.removed(work);
        if let Entry::Occupied(mut references) = self.asset_refs.entry(clip.asset) {
            if *references.get() > 1 {
                *references.get_mut() -= 1;
            } else {
                references.remove();
            }
        }
    }

    pub(crate) fn replace_clip(&mut self, original: Clip, updated: Clip, end: Tick) {
        self.detach(&original);
        self.clips.insert(updated.id, updated);
        self.attach(Placed {
            clip: updated,
            end: end.0,
        });
    }

    pub(crate) fn allocate_id(&mut self) -> Result<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::IdExhausted)?;
        Ok(id)
    }
}

fn check_device_slot(devices: &[Device], position: usize) -> Result<()> {
    if devices.len() >= MAX_DEVICES_PER_TRACK {
        return Err(Error::InvariantViolation(InvariantViolation::DeviceCount));
    }
    if position > devices.len() {
        return Err(Error::InvariantViolation(
            InvariantViolation::DevicePosition,
        ));
    }
    Ok(())
}

pub(crate) fn validate_tracks_routing_slice(tracks: &[Track]) -> Result<Vec<TrackId>> {
    let mut index_by_id = BTreeMap::new();
    let mut master_count = 0_usize;
    for (idx, track) in tracks.iter().enumerate() {
        index_by_id.insert(track.id, idx);
        if track.kind == TrackKind::Master {
            master_count += 1;
        }
    }
    if master_count > 1 {
        return Err(Error::InvariantViolation(
            InvariantViolation::MasterTrackCount,
        ));
    }

    // Validate parent_group & sends per track.
    for track in tracks {
        if let Some(pid) = track.parent_group {
            if matches!(track.kind, TrackKind::Return | TrackKind::Master) {
                return Err(Error::InvariantViolation(InvariantViolation::TrackKind));
            }
            if pid == track.id {
                return Err(Error::InvariantViolation(
                    InvariantViolation::TrackGroupCycle,
                ));
            }
            let Some(&p_idx) = index_by_id.get(&pid) else {
                return Err(Error::MissingTrack(pid));
            };
            if tracks[p_idx].kind != TrackKind::Group {
                return Err(Error::InvariantViolation(InvariantViolation::TrackKind));
            }
        }

        if track.kind == TrackKind::Master && !track.sends.is_empty() {
            return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
        }
        let sends = validate_send_specs(&track.sends)?;
        if sends
            .iter()
            .zip(&track.sends)
            .any(|(norm, raw)| norm.gain.to_bits() != raw.gain.to_bits())
        {
            return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
        }
        let mut seen_targets = BTreeSet::new();
        for send in &track.sends {
            if send.target == track.id {
                return Err(Error::InvariantViolation(
                    InvariantViolation::TrackRoutingCycle,
                ));
            }
            let Some(&t_idx) = index_by_id.get(&send.target) else {
                return Err(Error::MissingTrack(send.target));
            };
            if tracks[t_idx].kind != TrackKind::Return {
                return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
            }
            if !seen_targets.insert(send.target) {
                return Err(Error::InvariantViolation(InvariantViolation::TrackSend));
            }
        }
    }

    // Validate parent_group acyclicity and depth <= MAX_GROUP_DEPTH.
    for track in tracks {
        let mut cur = track.parent_group;
        let mut depth = 0_usize;
        let mut visited = BTreeSet::from([track.id]);
        while let Some(pid) = cur {
            if !visited.insert(pid) {
                return Err(Error::InvariantViolation(
                    InvariantViolation::TrackGroupCycle,
                ));
            }
            depth += 1;
            if depth > MAX_GROUP_DEPTH {
                return Err(Error::LimitExceeded("track group nesting depth"));
            }
            cur = tracks[index_by_id[&pid]].parent_group;
        }
    }

    // Topological sort over unified routing graph (track -> parent_group, track -> send.target, non-master -> master).
    let n = tracks.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_degree: Vec<usize> = vec![0; n];
    let master_idx = tracks.iter().position(|t| t.kind == TrackKind::Master);

    for (u, track) in tracks.iter().enumerate() {
        let mut targets = BTreeSet::new();
        if let Some(pid) = track.parent_group {
            targets.insert(index_by_id[&pid]);
        }
        for send in &track.sends {
            targets.insert(index_by_id[&send.target]);
        }
        if let Some(m) = master_idx {
            if u != m {
                targets.insert(m);
            }
        }
        for v in targets {
            adj[u].push(v);
            in_degree[v] += 1;
        }
    }

    let mut ready: BTreeSet<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(u) = ready.pop_first() {
        order.push(tracks[u].id);
        for &v in &adj[u] {
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                ready.insert(v);
            }
        }
    }

    if order.len() != n {
        return Err(Error::InvariantViolation(
            InvariantViolation::TrackRoutingCycle,
        ));
    }
    Ok(order)
}
