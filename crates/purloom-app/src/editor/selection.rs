use std::collections::BTreeSet;

use purloom_core::{ClipId, Project, Tick, TrackId, MAX_TIME};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub clips: BTreeSet<ClipId>,
    pub note_clips: BTreeSet<ClipId>,
    pub tracks: BTreeSet<TrackId>,
}

impl Selection {
    pub fn has_clips(&self) -> bool {
        !self.clips.is_empty() || !self.note_clips.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.clips.clear();
        self.note_clips.clear();
        self.tracks.clear();
    }

    pub(super) fn replace(&mut self, clips: impl IntoIterator<Item = ClipId>) {
        self.clear();
        self.clips.extend(clips);
    }

    pub(super) fn replace_note_clips(&mut self, note_clips: impl IntoIterator<Item = ClipId>) {
        self.clear();
        self.note_clips.extend(note_clips);
    }

    pub(super) fn add(&mut self, clips: impl IntoIterator<Item = ClipId>) {
        let mut clips = clips.into_iter().peekable();
        if clips.peek().is_some() {
            self.tracks.clear();
            self.clips.extend(clips);
        }
    }

    pub(super) fn add_note_clips(&mut self, note_clips: impl IntoIterator<Item = ClipId>) {
        let mut note_clips = note_clips.into_iter().peekable();
        if note_clips.peek().is_some() {
            self.tracks.clear();
            self.note_clips.extend(note_clips);
        }
    }

    pub(super) fn toggle(&mut self, clip: ClipId) -> bool {
        self.tracks.clear();
        let selected = !self.clips.remove(&clip);
        if selected {
            self.clips.insert(clip);
        }
        selected
    }

    pub(super) fn toggle_note_clip(&mut self, clip: ClipId) -> bool {
        self.tracks.clear();
        let selected = !self.note_clips.remove(&clip);
        if selected {
            self.note_clips.insert(clip);
        }
        selected
    }

    pub(super) fn only_track(&mut self, track: TrackId) {
        self.clear();
        self.tracks.insert(track);
    }

    pub(super) fn retain_existing(&mut self, project: &Project) {
        self.clips.retain(|id| project.clips().contains_key(id));
        self.note_clips
            .retain(|id| project.note_clip(*id).is_some());
        if !self.tracks.is_empty() {
            let rows = project.tracks().iter().map(|track| track.id);
            self.tracks = rows.filter(|id| self.tracks.contains(id)).collect();
        }
    }
}

pub(super) fn inside_marquee_all(
    project: &Project,
    ticks: (f64, f64),
    rows: (usize, usize),
) -> (Vec<ClipId>, Vec<ClipId>) {
    let (low, high) = (ticks.0.min(ticks.1), ticks.0.max(ticks.1));
    let tracks = project.tracks();
    let first = rows.0.min(rows.1);
    let last = rows.0.max(rows.1).min(tracks.len().saturating_sub(1));
    if low >= high || tracks.is_empty() || first > last {
        return (Vec::new(), Vec::new());
    }
    let limit = MAX_TIME as f64;
    let from = Tick(low.floor().clamp(0.0, limit) as i64);
    let to = Tick(high.ceil().clamp(0.0, limit) as i64);
    let audio = tracks[first..=last]
        .iter()
        .flat_map(|track| project.visible_clips(track.id, from, to))
        .map(|clip| clip.id)
        .collect();
    let note_clips = tracks[first..=last]
        .iter()
        .flat_map(|track| project.track_note_clips(track.id))
        .filter(|clip| {
            (clip.start.0 as f64) < high && (clip.start.0 + clip.length.0) as f64 > low
        })
        .map(|clip| clip.id)
        .collect();
    (audio, note_clips)
}

#[allow(dead_code)]
pub(super) fn inside_marquee(
    project: &Project,
    ticks: (f64, f64),
    rows: (usize, usize),
) -> Vec<ClipId> {
    inside_marquee_all(project, ticks, rows).0
}
