use std::collections::BTreeMap;

use purloom_core::{AssetId, Clip, Project, TrackId};

pub(super) fn merged_runs(project: &Project, track: TrackId) -> Vec<Clip> {
    let mut runs: Vec<Clip> = Vec::new();
    let mut waiting: BTreeMap<(AssetId, i64, i64), Vec<usize>> = BTreeMap::new();
    for clip in project.clips_on_track(track) {
        if clip.stretch_length.is_some() {
            runs.push(*clip);
            continue;
        }
        let wanted = (clip.asset, clip.source_offset, clip.start.0);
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
            let candidates = waiting.entry((clip.asset, next, end.0)).or_default();
            let at = candidates.partition_point(|&other| other < index);
            candidates.insert(at, index);
        }
    }
    runs
}
