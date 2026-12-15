use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{
    AssetId, Clip, ClipId, ClipMixProps, ContainerId, Project, TrackId, WarpStretchMode,
};

type RunEnd = (Option<ContainerId>, AssetId, i64, i64, u32);

pub(super) fn merged_runs(
    project: &Project,
    track: TrackId,
    suppressed: &BTreeSet<ClipId>,
) -> Vec<Clip> {
    let mut runs: Vec<Clip> = Vec::new();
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
            runs.push(*clip);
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
                .entry((container, clip.asset, next, end.0, gain))
                .or_default();
            let at = candidates.partition_point(|&other| other < index);
            candidates.insert(at, index);
        }
    }
    runs
}
