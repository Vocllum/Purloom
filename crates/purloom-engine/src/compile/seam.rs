use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{AssetId, Clip, ClipId, ContainerId, Project, TrackId};

pub(super) fn merged_runs(project: &Project, track: TrackId) -> Vec<Clip> {
    let take_clips: BTreeSet<ClipId> = project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track)
        .flat_map(|lane| lane.active_ranges.iter().map(|&(_, _, id)| id))
        .collect();
    let mut runs: Vec<Clip> = Vec::new();
    let mut waiting: BTreeMap<(Option<ContainerId>, AssetId, i64, i64), Vec<usize>> =
        BTreeMap::new();
    for clip in project.clips_on_track(track) {
        if clip.stretch_length.is_some() || take_clips.contains(&clip.id) {
            runs.push(*clip);
            continue;
        }
        let container = project.container_of_clip(clip.id);
        let wanted = (container, clip.asset, clip.source_offset, clip.start.0);
        let joined = waiting
            .get_mut(&wanted)
            .filter(|candidates| !candidates.is_empty())
            .map(|candidates| candidates.remove(0));
        let index = match joined {
            Some(index) => {
                let run = &mut runs[index];
                run.source_frames = run.source_frames.saturating_add(clip.source_frames);
                index
            }
            None => {
                runs.push(*clip);
                runs.len() - 1
            }
        };
        if let Some(end) = project.clip_end(clip.id) {
            let next = clip.source_offset.saturating_add(clip.source_frames);
            let candidates = waiting
                .entry((container, clip.asset, next, end.0))
                .or_default();
            let at = candidates.partition_point(|&other| other < index);
            candidates.insert(at, index);
        }
    }
    runs
}
