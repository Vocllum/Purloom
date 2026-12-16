use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{
    AssetId, Clip, ClipId, ClipMixProps, ContainerId, Project, TrackId, WarpStretchMode,
};

use super::time::source_slice;
use super::{ClipOrigins, DiagnosticKind};
use crate::plan::PlanClip;

pub(super) struct SeamRun {
    pub(super) clip: Clip,
    following: Vec<(i64, ClipId)>,
}

impl SeamRun {
    fn new(clip: Clip) -> Self {
        Self {
            clip,
            following: Vec::new(),
        }
    }

    pub(super) fn write_origins(
        &self,
        project: &Project,
        engine_rate: u32,
        audio: &PlanClip,
        origins: &mut ClipOrigins,
    ) {
        if self.following.is_empty() {
            origins.push((audio.start, self.clip.id.0), std::iter::empty());
            return;
        }
        let native_rate = project
            .assets()
            .get(&self.clip.asset)
            .map(|asset| asset.sample_rate);
        let following = self.following.iter().map_while(|&(offset, id)| {
            let prefix = Clip {
                source_frames: offset - self.clip.source_offset,
                ..self.clip
            };
            let frames = match source_slice(
                &prefix,
                engine_rate,
                native_rate?,
                audio.pcm.available_frames(),
            ) {
                Ok((_, frames)) => frames,
                Err(DiagnosticKind::ClipTooShort) => 0,
                Err(_) => return None,
            };
            (frames < audio.frames).then_some((audio.start + frames as i64, id.0))
        });
        origins.push((audio.start, self.clip.id.0), following);
    }
}

/// Check that the given clips retain independent input edges on a lane-free arrangement track.
pub fn keeps_arrangement_edges(project: &Project, track: TrackId, ids: &BTreeSet<ClipId>) -> bool {
    !project
        .take_lanes()
        .values()
        .any(|lane| lane.track == track)
        && merged_runs(project, track, &BTreeSet::new())
            .iter()
            .all(|run| {
                run.following.is_empty()
                    || (!ids.contains(&run.clip.id)
                        && run.following.iter().all(|(_, id)| !ids.contains(id)))
            })
}

type RunEnd = (Option<ContainerId>, AssetId, i64, i64, u32);

pub(super) fn merged_runs(
    project: &Project,
    track: TrackId,
    suppressed: &BTreeSet<ClipId>,
) -> Vec<SeamRun> {
    let mut runs: Vec<SeamRun> = Vec::new();
    let mut waiting: BTreeMap<RunEnd, Vec<usize>> = BTreeMap::new();
    for clip in project.clips_on_track(track) {
        let mix = project
            .clip_mix_props(clip.id)
            .copied()
            .unwrap_or_default()
            .sanitized();
        if suppressed.contains(&clip.id) || mix.muted {
            continue;
        }
        let same_as_plain = ClipMixProps {
            gain_db: 0.0,
            ..mix
        }
        .is_default();
        if !same_as_plain
            || clip.stretch_length.is_some()
            || project
                .clip_warp_spec(clip.id)
                .is_some_and(|spec| spec.mode != WarpStretchMode::Off)
        {
            runs.push(SeamRun::new(*clip));
            continue;
        }
        let container = project.container_of_clip(clip.id);
        let gain = if mix.gain_db == 0.0 {
            0
        } else {
            mix.gain_db.to_bits()
        };
        let wanted = (
            container,
            clip.asset,
            clip.source_offset,
            clip.start.0,
            gain,
        );
        let joined = waiting
            .get_mut(&wanted)
            .filter(|candidates| !candidates.is_empty())
            .map(|candidates| candidates.remove(0));
        let index = match joined {
            Some(index) => {
                let run = &mut runs[index];
                run.following.push((clip.source_offset, clip.id));
                run.clip.source_frames = run.clip.source_frames.saturating_add(clip.source_frames);
                index
            }
            None => {
                runs.push(SeamRun::new(*clip));
                runs.len() - 1
            }
        };
        if let Some(end) = project.clip_end(clip.id) {
            let next = clip.source_offset.saturating_add(clip.source_frames);
            let candidates = waiting
                .entry((container, clip.asset, next, end.0, gain))
                .or_default();
            let at = candidates.partition_point(|&other| other < index);
            candidates.insert(at, index);
        }
    }
    runs
}
