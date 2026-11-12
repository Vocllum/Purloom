#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{save_to_string, Asset, AssetId, Clip, ClipId, Project, Tick, Track, TrackId};

#[track_caller]
pub fn assert_index_valid(project: &Project) {
    if let Err(problem) = project.check_index() {
        panic!("index invariant violated: {problem}");
    }
}

pub struct Frozen {
    bytes: String,
    next_id: u64,
    assets: BTreeMap<AssetId, Asset>,
    tracks: Vec<Track>,
    clips: BTreeMap<ClipId, Clip>,
    listings: BTreeMap<TrackId, Vec<(Clip, Option<Tick>)>>,
    overlaps: BTreeMap<TrackId, Vec<Clip>>,
}

impl Frozen {
    #[track_caller]
    pub fn of(project: &Project) -> Self {
        assert_index_valid(project);
        let listing = |track: TrackId| {
            project
                .clips_on_track(track)
                .map(|clip| (*clip, project.clip_end(clip.id)))
                .collect()
        };
        let overlap = |track: TrackId| {
            project
                .visible_clips(track, Tick(i64::MIN), Tick(i64::MAX))
                .into_iter()
                .copied()
                .collect()
        };
        Self {
            bytes: save_to_string(project),
            next_id: project.next_id(),
            assets: project.assets().clone(),
            tracks: project.tracks().to_vec(),
            clips: project.clips().clone(),
            listings: project
                .tracks()
                .iter()
                .map(|track| (track.id, listing(track.id)))
                .collect(),
            overlaps: project
                .tracks()
                .iter()
                .map(|track| (track.id, overlap(track.id)))
                .collect(),
        }
    }

    pub fn bytes(&self) -> &str {
        &self.bytes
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

    pub fn clips_on_track(&self, track: TrackId) -> Vec<Clip> {
        self.listings
            .get(&track)
            .map(|listing| listing.iter().map(|(clip, _)| *clip).collect())
            .unwrap_or_default()
    }

    pub fn overlapping(&self, track: TrackId, t0: i64, t1: i64) -> Vec<Clip> {
        if t0 >= t1 {
            return Vec::new();
        }
        self.listings
            .get(&track)
            .into_iter()
            .flatten()
            .filter(|(clip, end)| clip.start.0 < t1 && end.is_some_and(|end| end.0 > t0))
            .map(|(clip, _)| *clip)
            .collect()
    }

    pub fn overlaps(&self, track: TrackId) -> Vec<Clip> {
        self.overlaps.get(&track).cloned().unwrap_or_default()
    }

    #[track_caller]
    pub fn assert_unchanged(&self, project: &Project) {
        assert_index_valid(project);
        assert_eq!(save_to_string(project), self.bytes, "saved bytes differ");
        assert_eq!(project.next_id(), self.next_id, "next_id differs");
        assert_eq!(*project.assets(), self.assets, "assets differ");
        assert_eq!(project.tracks(), self.tracks.as_slice(), "tracks differ");
        assert_eq!(*project.clips(), self.clips, "clips differ");
        for (track, listing) in &self.listings {
            let live: Vec<(Clip, Option<Tick>)> = project
                .clips_on_track(*track)
                .map(|clip| (*clip, project.clip_end(clip.id)))
                .collect();
            assert_eq!(&live, listing, "listing of {track:?} differs");
        }
        for (track, overlap) in &self.overlaps {
            let live: Vec<Clip> = project
                .visible_clips(*track, Tick(i64::MIN), Tick(i64::MAX))
                .into_iter()
                .copied()
                .collect();
            assert_eq!(&live, overlap, "overlaps of {track:?} differ");
        }
        assert_eq!(
            project.tracks().len(),
            self.listings.len(),
            "track count differs"
        );
    }
}
