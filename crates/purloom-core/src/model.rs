use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::index::TrackIndex;
use crate::{Error, InvariantViolation, Result};

/// The fixed project rate in sample frames per second.
pub const SAMPLE_RATE: u32 = 48_000;

/// A project-wide clip identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClipId(pub u64);

/// A project-wide track identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackId(pub u64);

/// A project-wide asset identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AssetId(pub u64);

/// Source audio metadata; frames are measured at the project rate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub id: AssetId,
    pub rel_path: String,
    pub content_hash: String,
    pub channels: u16,
    pub frames: i64,
}

/// A source range placed on the timeline, in sample frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub id: ClipId,
    pub track: TrackId,
    pub asset: AssetId,
    pub start: i64,
    pub src_offset: i64,
    pub length: i64,
}

/// An ordered timeline track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub id: TrackId,
    pub name: String,
}

/// A validated timeline with a persistent shared identifier allocator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub(crate) sample_rate: u32,
    pub(crate) next_id: u64,
    pub(crate) assets: BTreeMap<AssetId, Asset>,
    pub(crate) tracks: Vec<Track>,
    pub(crate) clips: BTreeMap<ClipId, Clip>,
    pub(crate) index: BTreeMap<TrackId, TrackIndex>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            sample_rate: SAMPLE_RATE,
            next_id: 1,
            assets: BTreeMap::new(),
            tracks: Vec::new(),
            clips: BTreeMap::new(),
            index: BTreeMap::new(),
        }
    }
}

impl Project {
    /// Creates an empty project at 48 kHz.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the project rate in sample frames per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Returns the next unallocated project-wide identifier.
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Returns assets keyed by identifier.
    pub fn assets(&self) -> &BTreeMap<AssetId, Asset> {
        &self.assets
    }

    /// Returns tracks in timeline order.
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// Returns clips keyed by identifier.
    pub fn clips(&self) -> &BTreeMap<ClipId, Clip> {
        &self.clips
    }

    /// Validates and adds source audio metadata.
    pub fn add_asset(
        &mut self,
        rel_path: impl Into<String>,
        content_hash: impl Into<String>,
        channels: u16,
        frames: i64,
    ) -> Result<AssetId> {
        let asset = Asset {
            id: AssetId(self.next_id),
            rel_path: rel_path.into(),
            content_hash: content_hash.into(),
            channels,
            frames,
        };
        validate_asset(&asset)?;
        self.allocate_id()?;
        let id = asset.id;
        self.assets.insert(id, asset);
        Ok(id)
    }

    /// Appends a track to the timeline.
    pub fn add_track(&mut self, name: impl Into<String>) -> Result<TrackId> {
        let name = name.into();
        let id = TrackId(self.allocate_id()?);
        self.tracks.push(Track { id, name });
        self.index.insert(id, TrackIndex::default());
        Ok(id)
    }

    /// Validates and adds a source range to a track.
    pub fn add_clip(
        &mut self,
        track: TrackId,
        asset: AssetId,
        start: i64,
        src_offset: i64,
        length: i64,
    ) -> Result<ClipId> {
        let clip = Clip {
            id: ClipId(self.next_id),
            track,
            asset,
            start,
            src_offset,
            length,
        };
        self.validate_clip(&clip)?;
        self.allocate_id()?;
        self.clips.insert(clip.id, clip);
        self.rebuild_track(track);
        Ok(clip.id)
    }

    /// Sets only the clip's track and timeline start.
    pub fn set_clip_position(&mut self, id: ClipId, track: TrackId, start: i64) -> Result<()> {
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

    /// Sets only the clip's timeline start and source range.
    pub fn set_clip_trim(
        &mut self,
        id: ClipId,
        start: i64,
        src_offset: i64,
        length: i64,
    ) -> Result<()> {
        let original = self.clips.get(&id).copied().ok_or(Error::MissingClip(id))?;
        let updated = Clip {
            start,
            src_offset,
            length,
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
        let id = clip.id.0;
        if self.clips.contains_key(&clip.id)
            || self.assets.contains_key(&AssetId(id))
            || self.tracks.iter().any(|track| track.id.0 == id)
        {
            return Err(Error::DuplicateId { id });
        }
        if id >= self.next_id {
            return Err(Error::IdNotBelowNextId {
                id,
                next_id: self.next_id,
            });
        }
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
            .flat_map(|index| index.clips().iter())
    }

    /// Returns overlaps with [t0, t1) in O(log n + k), in deterministic tree order.
    pub fn visible_clips(&self, track: TrackId, t0: i64, t1: i64) -> Vec<&Clip> {
        self.index
            .get(&track)
            .map_or_else(Vec::new, |index| index.visible(t0, t1))
    }

    /// Saves through a synced temporary file, backing up an existing target.
    pub fn save_atomic(&self, path: impl AsRef<Path>) -> Result<()> {
        crate::save_atomic(self, path)
    }

    pub(crate) fn validate_clip(&self, clip: &Clip) -> Result<()> {
        if !self.tracks.iter().any(|track| track.id == clip.track) {
            return Err(Error::MissingTrack(clip.track));
        }
        let asset = self
            .assets
            .get(&clip.asset)
            .ok_or(Error::MissingAsset(clip.asset))?;
        if clip.start < 0 {
            return Err(Error::InvariantViolation(InvariantViolation::ClipStart));
        }
        if clip.length <= 0 {
            return Err(Error::InvariantViolation(InvariantViolation::ClipLength));
        }
        if clip.src_offset < 0 {
            return Err(Error::InvariantViolation(InvariantViolation::SourceOffset));
        }
        if clip
            .src_offset
            .checked_add(clip.length)
            .is_none_or(|end| end > asset.frames)
        {
            return Err(Error::InvariantViolation(InvariantViolation::SourceRange));
        }
        Ok(())
    }

    pub(crate) fn rebuild_indexes(&mut self) {
        let mut grouped: BTreeMap<TrackId, Vec<Clip>> = self
            .tracks
            .iter()
            .map(|track| (track.id, Vec::new()))
            .collect();
        for clip in self.clips.values() {
            grouped.entry(clip.track).or_default().push(*clip);
        }
        self.index = grouped
            .into_iter()
            .map(|(track, clips)| (track, TrackIndex::new(clips)))
            .collect();
    }

    fn rebuild_track(&mut self, track: TrackId) {
        let clips = self
            .clips
            .values()
            .filter(|clip| clip.track == track)
            .copied()
            .collect();
        self.index.insert(track, TrackIndex::new(clips));
    }

    fn allocate_id(&mut self) -> Result<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::IdExhausted)?;
        Ok(id)
    }
}

pub(crate) fn validate_asset(asset: &Asset) -> Result<()> {
    if asset.channels == 0 {
        return Err(Error::InvariantViolation(InvariantViolation::AssetChannels));
    }
    if asset.frames < 0 {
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
