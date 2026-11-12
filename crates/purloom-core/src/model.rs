use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::asset_path::{path_key, validate_rel_path};
use crate::index::{Placed, TrackIndex};
use crate::time::{MeterMap, RateMap, TempoMap, Tick, MAX_TIME};
use crate::{Error, InvariantViolation, ModuleKind, ParamKey, Result};

pub const MIN_SAMPLE_RATE: u32 = 8_000;
pub const MAX_SAMPLE_RATE: u32 = 192_000;
pub const MAX_CHANNELS: u16 = 128;
pub const DEFAULT_PREFERRED_SAMPLE_RATE: u32 = 48_000;
pub const MAX_GAIN: f32 = 4.0;
pub const MAX_DEVICES_PER_TRACK: usize = 256;
pub const MAX_PARAMS_PER_DEVICE: usize = 1_024;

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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
    pub mix: TrackMix,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub(crate) preferred_sample_rate: u32,
    pub(crate) next_id: u64,
    pub(crate) tempo_map: TempoMap,
    pub(crate) meter_map: MeterMap,
    pub(crate) assets: BTreeMap<AssetId, Asset>,
    pub(crate) tracks: Vec<Track>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
    pub(crate) index: BTreeMap<TrackId, TrackIndex>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            preferred_sample_rate: DEFAULT_PREFERRED_SAMPLE_RATE,
            next_id: 1,
            tempo_map: TempoMap::default(),
            meter_map: MeterMap::default(),
            assets: BTreeMap::new(),
            tracks: Vec::new(),
            clips: BTreeMap::new(),
            index: BTreeMap::new(),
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

pub(crate) fn validate_track_contents(track: &Track) -> Result<()> {
    let mix = validate_mix(track.mix)?;
    if mix.gain.to_bits() != track.mix.gain.to_bits()
        || mix.pan.to_bits() != track.mix.pan.to_bits()
    {
        return Err(Error::InvariantViolation(InvariantViolation::MixGain));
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

    pub fn next_id(&self) -> u64 {
        self.next_id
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

    pub fn device(&self, id: DeviceId) -> Option<&Device> {
        let (track, device) = self.find_device(id)?;
        Some(&self.tracks[track].devices[device])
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
        let name = name.into();
        let id = TrackId(self.allocate_id()?);
        self.tracks.push(Track {
            id,
            name,
            mix: TrackMix::default(),
            devices: Vec::new(),
        });
        self.index.insert(id, TrackIndex::default());
        Ok(id)
    }

    pub fn add_clip(
        &mut self,
        track: TrackId,
        asset: AssetId,
        start: Tick,
        source_offset: i64,
        source_frames: i64,
    ) -> Result<ClipId> {
        let clip = Clip {
            id: ClipId(self.next_id),
            track,
            asset,
            start,
            source_offset,
            source_frames,
        };
        self.validate_clip(&clip)?;
        self.allocate_id()?;
        self.clips.insert(clip.id, clip);
        self.rebuild_track(track);
        Ok(clip.id)
    }

    pub fn set_clip_position(&mut self, id: ClipId, track: TrackId, start: Tick) -> Result<()> {
        let original = self.clips.get(&id).copied().ok_or(Error::MissingClip(id))?;
        let updated = Clip {
            track,
            start,
            ..original
        };
        self.validate_clip(&updated)?;
        self.clips.insert(id, updated);
        self.rebuild_track(original.track);
        if track != original.track {
            self.rebuild_track(track);
        }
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
        let updated = Clip {
            start,
            source_offset,
            source_frames,
            ..original
        };
        self.validate_clip(&updated)?;
        self.clips.insert(id, updated);
        self.rebuild_track(original.track);
        Ok(())
    }

    /// Removes a clip without recycling its identifier.
    pub fn remove_clip(&mut self, id: ClipId) -> Result<Clip> {
        let removed = self.clips.remove(&id).ok_or(Error::MissingClip(id))?;
        self.rebuild_track(removed.track);
        Ok(removed)
    }

    pub fn restore_clip(&mut self, clip: Clip) -> Result<()> {
        self.validate_restore_id(clip.id.0)?;
        self.validate_clip(&clip)?;
        self.clips.insert(clip.id, clip);
        self.rebuild_track(clip.track);
        Ok(())
    }

    /// Iterates clips in ascending (start, id) order.
    pub fn clips_on_track(&self, track: TrackId) -> impl Iterator<Item = &Clip> {
        self.index
            .get(&track)
            .into_iter()
            .flat_map(|index| index.clips())
    }

    /// Returns overlaps with [t0, t1) in O(log n + k), in deterministic tree order.
    pub fn visible_clips(&self, track: TrackId, t0: Tick, t1: Tick) -> Vec<&Clip> {
        self.index
            .get(&track)
            .map_or_else(Vec::new, |index| index.visible(t0.0, t1.0))
    }

    /// Saves through a synced temporary file, backing up an existing target.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> Result<()> {
        crate::save_atomic(self, path)
    }

    pub(crate) fn remove_track(&mut self, id: TrackId) -> Result<(Track, usize)> {
        let position = self.track_position(id)?;
        if self.clips.values().any(|clip| clip.track == id) {
            return Err(Error::TrackInUse(id));
        }
        self.index.remove(&id);
        Ok((self.tracks.remove(position), position))
    }

    pub(crate) fn remove_asset(&mut self, id: AssetId) -> Result<Asset> {
        if !self.assets.contains_key(&id) {
            return Err(Error::MissingAsset(id));
        }
        if self.clips.values().any(|clip| clip.asset == id) {
            return Err(Error::AssetInUse(id));
        }
        Ok(self.assets.remove(&id).expect("asset existence validated"))
    }

    pub(crate) fn restore_track(&mut self, track: Track, position: usize) -> Result<()> {
        self.validate_restore_id(track.id.0)?;
        validate_track_contents(&track)?;
        let mut ids = BTreeSet::from([track.id.0]);
        for device in &track.devices {
            self.validate_restore_id(device.id.0)?;
            if !ids.insert(device.id.0) {
                return Err(Error::DuplicateId { id: device.id.0 });
            }
        }
        if position > self.tracks.len() {
            return Err(Error::InvariantViolation(InvariantViolation::TrackOrder));
        }
        self.index.insert(track.id, TrackIndex::default());
        self.tracks.insert(position, track);
        Ok(())
    }

    pub(crate) fn restore_asset(&mut self, asset: Asset) -> Result<()> {
        self.validate_restore_id(asset.id.0)?;
        self.validate_new_asset(&asset)?;
        self.assets.insert(asset.id, asset);
        Ok(())
    }

    pub(crate) fn rename_track(&mut self, id: TrackId, name: String) -> Result<String> {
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

    pub(crate) fn set_tempo_map(&mut self, tempo_map: TempoMap) -> Result<TempoMap> {
        let mut views = RateViews::default();
        for clip in self.clips.values() {
            let asset = self
                .assets
                .get(&clip.asset)
                .ok_or(Error::MissingAsset(clip.asset))?;
            let view = views.get(&tempo_map, asset.sample_rate)?;
            derived_end(view, clip.start, clip.source_frames)?;
        }
        let old = std::mem::replace(&mut self.tempo_map, tempo_map);
        self.rebuild_indexes();
        Ok(old)
    }

    pub(crate) fn set_meter_map(&mut self, meter_map: MeterMap) -> MeterMap {
        std::mem::replace(&mut self.meter_map, meter_map)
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
        let id = DeviceId(self.allocate_id()?);
        self.tracks[track_position].devices.insert(
            position,
            Device {
                id,
                kind,
                module_version,
                enabled,
                params,
            },
        );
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
        check_device_slot(&self.tracks[track_position].devices, position)?;
        self.tracks[track_position].devices.insert(position, device);
        Ok(())
    }

    pub(crate) fn remove_device(&mut self, id: DeviceId) -> Result<(TrackId, usize, Device)> {
        let (track, position) = self.find_device(id).ok_or(Error::MissingDevice(id))?;
        let device = self.tracks[track].devices.remove(position);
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
        Ok((self.tracks[from_track].id, from_position))
    }

    pub(crate) fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<bool> {
        let (track, position) = self.find_device(id).ok_or(Error::MissingDevice(id))?;
        Ok(std::mem::replace(
            &mut self.tracks[track].devices[position].enabled,
            enabled,
        ))
    }

    pub(crate) fn set_device_param(
        &mut self,
        id: DeviceId,
        key: ParamKey,
        value: Option<f64>,
    ) -> Result<Option<f64>> {
        let (track, position) = self.find_device(id).ok_or(Error::MissingDevice(id))?;
        let params = &mut self.tracks[track].devices[position].params;
        match value {
            Some(value) => {
                let value = validate_param_value(value)?;
                if !params.contains_key(&key) && params.len() >= MAX_PARAMS_PER_DEVICE {
                    return Err(Error::InvariantViolation(InvariantViolation::ParamCount));
                }
                Ok(params.insert(key, value))
            }
            None => params
                .remove(&key)
                .map(Some)
                .ok_or(Error::InvariantViolation(InvariantViolation::ParamMissing)),
        }
    }

    fn find_device(&self, id: DeviceId) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(track, entry)| {
            entry
                .devices
                .iter()
                .position(|device| device.id == id)
                .map(|device| (track, device))
        })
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
        Ok(())
    }

    pub(crate) fn validate_restore_id(&self, id: u64) -> Result<()> {
        if self.clips.contains_key(&ClipId(id))
            || self.assets.contains_key(&AssetId(id))
            || self.tracks.iter().any(|track| {
                track.id.0 == id || track.devices.iter().any(|device| device.id.0 == id)
            })
        {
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

    pub(crate) fn validate_clip(&self, clip: &Clip) -> Result<()> {
        self.checked_end(clip, &mut RateViews::default())
            .map(|_| ())
    }

    pub(crate) fn checked_end(&self, clip: &Clip, views: &mut RateViews) -> Result<Tick> {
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
        let view = views.get(&self.tempo_map, asset.sample_rate)?;
        derived_end(view, clip.start, clip.source_frames)
    }

    fn placed(&self, clip: &Clip, views: &mut RateViews) -> Placed {
        let end = self
            .checked_end(clip, views)
            .map_or(clip.start.0, |end| end.0);
        Placed { clip: *clip, end }
    }

    pub(crate) fn rebuild_indexes(&mut self) {
        let mut views = RateViews::default();
        let mut grouped: BTreeMap<TrackId, Vec<Placed>> = self
            .tracks
            .iter()
            .map(|track| (track.id, Vec::new()))
            .collect();
        for clip in self.clips.values() {
            let placed = self.placed(clip, &mut views);
            grouped.entry(clip.track).or_default().push(placed);
        }
        self.index = grouped
            .into_iter()
            .map(|(track, placed)| (track, TrackIndex::new(placed)))
            .collect();
    }

    fn rebuild_track(&mut self, track: TrackId) {
        let mut views = RateViews::default();
        let placed = self
            .clips
            .values()
            .filter(|clip| clip.track == track)
            .map(|clip| self.placed(clip, &mut views))
            .collect();
        self.index.insert(track, TrackIndex::new(placed));
    }

    fn allocate_id(&mut self) -> Result<u64> {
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
