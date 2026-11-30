use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_core::{AssetId, Clip, ClipId, ContainerId, Project, RateMap, Tick, Track, TrackId};

use super::overlap;
use super::seam;
use super::sources::Sources;
use super::time::Placement;
use super::{ClipFades, Diagnostic, DiagnosticKind, Subject};
use crate::plan::{BusWarpClip, PlanClip, MAX_PLAN_FRAMES};
use crate::warp_player::{ClipWarpSource, WarpedAudioPlayer};

pub(super) struct Placed {
    pub(super) clips: Vec<PlanClip>,
    pub(super) warps: Vec<BusWarpClip>,
    pub(super) end: i64,
}

struct CompSlice {
    clip_id: ClipId,
    orig_start: i64,
    orig_end: i64,
    f_start: i64,
    f_end: i64,
    audio_start: i64,
    audio_end: i64,
    fade_in: Option<(u32, f32)>,
    fade_out: Option<(u32, f32)>,
}

struct PlacedCandidate {
    subject: Subject,
    clip: PlanClip,
    warp: Option<WarpedAudioPlayer<ClipWarpSource>>,
}

fn comp_crossfade_frames(project: &Project, rate: u32) -> (u64, f32) {
    let settings = project.studio_flags().comp_settings.sanitized();
    let frames = if settings.auto_xfade && settings.crossfade_ms > 0.0 {
        (f64::from(rate) * f64::from(settings.crossfade_ms) / 1_000.0)
            .round()
            .max(0.0) as u64
    } else {
        0
    };
    (frames, settings.curve)
}

fn clamp_slice_fades(
    frames: u64,
    raw_in: u64,
    raw_out: u64,
    has_seam_in: bool,
    has_seam_out: bool,
) -> (u32, u32) {
    let max_u32 = u64::from(u32::MAX);
    let mut fade_in = raw_in.min(frames).min(max_u32) as u32;
    let mut fade_out = raw_out.min(frames).min(max_u32) as u32;
    if u64::from(fade_in) + u64::from(fade_out) > frames {
        match (has_seam_in, has_seam_out) {
            (true, false) => {
                fade_out = (frames - u64::from(fade_in)).min(max_u32) as u32;
            }
            (false, true) => {
                fade_in = (frames - u64::from(fade_out)).min(max_u32) as u32;
            }
            _ => {
                let half = (frames / 2).min(max_u32) as u32;
                fade_in = fade_in.min(half);
                fade_out = fade_out.min((frames - u64::from(fade_in)).min(max_u32) as u32);
            }
        }
    }
    (fade_in, fade_out)
}

fn merged_non_take_runs(
    project: &Project,
    track: TrackId,
    suppressed: &BTreeSet<ClipId>,
) -> Vec<Clip> {
    let mut runs: Vec<Clip> = Vec::new();
    let mut waiting: BTreeMap<(Option<ContainerId>, AssetId, i64, i64), Vec<usize>> =
        BTreeMap::new();
    for clip in project.clips_on_track(track) {
        if suppressed.contains(&clip.id) {
            continue;
        }
        if clip.stretch_length.is_some() {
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

fn apply_comp_seam_crossfades(slices: &mut [CompSlice], comp_xfade_frames: u64, comp_curve: f32) {
    if comp_xfade_frames == 0 || slices.len() < 2 {
        return;
    }
    let n = slices.len();
    let mut has_left_seam = vec![false; n];
    let mut has_right_seam = vec![false; n];
    for i in 0..(n - 1) {
        if slices[i].orig_end == slices[i + 1].orig_start {
            has_right_seam[i] = true;
            has_left_seam[i + 1] = true;
        }
    }
    let interior_budget: Vec<u64> = (0..n)
        .map(|idx| {
            let len = (slices[idx].orig_end - slices[idx].orig_start) as u64;
            if has_left_seam[idx] && has_right_seam[idx] {
                len / 2
            } else {
                len
            }
        })
        .collect();
    let half_right = comp_xfade_frames / 2;
    let half_left = comp_xfade_frames - half_right;
    for i in 0..(n - 1) {
        if !has_right_seam[i] {
            continue;
        }
        let right_handle = (slices[i].audio_end - slices[i].orig_end).max(0) as u64;
        let left_handle = (slices[i + 1].orig_start - slices[i + 1].audio_start).max(0) as u64;
        let ext_right = half_right.min(right_handle).min(interior_budget[i + 1]);
        let ext_left = half_left.min(left_handle).min(interior_budget[i]);
        let overlap = ext_left + ext_right;
        if overlap > 0 {
            slices[i].f_end = slices[i].orig_end + ext_right as i64;
            slices[i + 1].f_start = slices[i + 1].orig_start - ext_left as i64;
            let fade = overlap.min(u64::from(u32::MAX)) as u32;
            slices[i].fade_out = Some((fade, comp_curve));
            slices[i + 1].fade_in = Some((fade, comp_curve));
        } else {
            let fade = comp_xfade_frames
                .min(interior_budget[i])
                .min(interior_budget[i + 1])
                .min(u64::from(u32::MAX)) as u32;
            if fade > 0 {
                slices[i].fade_out = Some((fade, comp_curve));
                slices[i + 1].fade_in = Some((fade, comp_curve));
            }
        }
    }
}

pub(super) fn place_track(
    project: &Project,
    track: &Track,
    view: &RateMap,
    sources: &mut Sources<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    edge_fades: ClipFades,
) -> Placed {
    let mut take_owned_clips: BTreeSet<ClipId> = BTreeSet::new();
    let mut raw_take_ranges: Vec<(Tick, Tick, ClipId)> = Vec::new();
    for lane in project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track.id)
    {
        if let Some(source_clip) = lane.source_clip {
            take_owned_clips.insert(source_clip);
        }
        for &(r_start, r_end, r_clip) in &lane.active_ranges {
            take_owned_clips.insert(r_clip);
            if r_end > r_start {
                raw_take_ranges.push((r_start, r_end, r_clip));
            }
        }
    }

    let mut layers = overlap::Layers::new();
    let mut placed = Placed {
        clips: Vec::new(),
        warps: Vec::new(),
        end: 0,
    };

    if take_owned_clips.is_empty() {
        for clip in &seam::merged_runs(project, track.id) {
            let subject = Subject::Clip(clip.id);
            if clip.stretch_length.is_some() && !layers.has_room(view.frame_at(clip.start)) {
                diagnostics.push(Diagnostic::new(
                    subject,
                    DiagnosticKind::OverlapDepthExceeded,
                ));
                continue;
            }
            let Some((audio, warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
            else {
                continue;
            };
            let end = audio.end();
            if !layers.admit(audio.start, end) {
                diagnostics.push(Diagnostic::new(
                    subject,
                    DiagnosticKind::OverlapDepthExceeded,
                ));
                continue;
            }
            placed.end = placed.end.max(end);
            let clip_index = placed.clips.len() as u32;
            placed.clips.push(audio);
            if let Some(player) = warp_player {
                placed.warps.push(BusWarpClip {
                    clip_index,
                    player,
                    last_timeline: None,
                });
            }
        }
        return placed;
    }

    let mut candidates: Vec<PlacedCandidate> = Vec::new();
    for clip in &merged_non_take_runs(project, track.id, &take_owned_clips) {
        let subject = Subject::Clip(clip.id);
        let Some((audio, warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
        else {
            continue;
        };
        candidates.push(PlacedCandidate {
            subject,
            clip: audio,
            warp: warp_player,
        });
    }

    raw_take_ranges.sort_by_key(|&(start, end, clip_id)| (start, end, clip_id));
    let mut comp_ranges: Vec<(Tick, Tick, ClipId)> = Vec::with_capacity(raw_take_ranges.len());
    for (start, end, clip_id) in raw_take_ranges {
        if let Some(last) = comp_ranges.last_mut() {
            if last.1 == start && last.2 == clip_id {
                last.1 = end;
                continue;
            }
        }
        comp_ranges.push((start, end, clip_id));
    }

    let mut planned_takes: BTreeMap<ClipId, PlanClip> = BTreeMap::new();
    for &(_, _, clip_id) in &comp_ranges {
        if planned_takes.contains_key(&clip_id) {
            continue;
        }
        let Some(clip) = project
            .clips()
            .get(&clip_id)
            .filter(|clip| clip.track == track.id)
        else {
            continue;
        };
        if let Some((audio, _warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
        {
            planned_takes.insert(clip_id, audio);
        }
    }

    let mut slices: Vec<CompSlice> = Vec::with_capacity(comp_ranges.len());
    for &(r_start, r_end, r_clip) in &comp_ranges {
        let Some(audio) = planned_takes.get(&r_clip) else {
            continue;
        };
        let max_pcm_frames = audio.pcm.available_frames().saturating_sub(audio.pcm_start);
        let audio_end = audio
            .end()
            .min(
                audio
                    .start
                    .saturating_add(i64::try_from(max_pcm_frames).unwrap_or(i64::MAX)),
            )
            .min(MAX_PLAN_FRAMES);
        let f_start = view.frame_at(r_start).max(audio.start);
        let f_end = view.frame_at(r_end).min(audio_end);
        if f_end <= f_start {
            continue;
        }
        slices.push(CompSlice {
            clip_id: r_clip,
            orig_start: f_start,
            orig_end: f_end,
            f_start,
            f_end,
            audio_start: audio.start,
            audio_end,
            fade_in: None,
            fade_out: None,
        });
    }

    let (comp_xfade_frames, comp_curve) = comp_crossfade_frames(project, view.rate());
    apply_comp_seam_crossfades(&mut slices, comp_xfade_frames, comp_curve);

    for comp in slices {
        let Some(audio) = planned_takes.get(&comp.clip_id) else {
            continue;
        };
        let delta = (comp.f_start - audio.start) as u64;
        let frames = (comp.f_end - comp.f_start) as u64;
        let pcm_start = audio.pcm_start + delta;
        let slice = Placement {
            start: comp.f_start,
            pcm_start,
            frames,
        };
        let (edge_in, edge_out) = edge_fades.for_slice(view.rate(), &audio.pcm, slice);
        let (raw_in, fade_in_curve) = match comp.fade_in {
            Some((fade, curve)) => (u64::from(fade), curve),
            None => (u64::from(edge_in), audio.fade_in_curve),
        };
        let (raw_out, fade_out_curve) = match comp.fade_out {
            Some((fade, curve)) => (u64::from(fade), curve),
            None => (u64::from(edge_out), audio.fade_out_curve),
        };
        let (fade_in, fade_out) = clamp_slice_fades(
            frames,
            raw_in,
            raw_out,
            comp.fade_in.is_some(),
            comp.fade_out.is_some(),
        );
        let available = audio.pcm.available_frames();
        let loop_frames = audio
            .loop_frames
            .map(|l| l.min(frames).min(available.saturating_sub(pcm_start)))
            .filter(|&l| l > 0);
        let comp_clip = PlanClip {
            pcm: Arc::clone(&audio.pcm),
            start: comp.f_start,
            pcm_start,
            frames,
            fade_in,
            fade_out,
            gain: audio.gain,
            fade_in_curve,
            fade_out_curve,
            reverse: audio.reverse,
            loop_frames,
            pitch_semitones: audio.pitch_semitones,
        };
        candidates.push(PlacedCandidate {
            subject: Subject::Clip(comp.clip_id),
            clip: comp_clip,
            warp: None,
        });
    }

    candidates.sort_by_key(|candidate| candidate.clip.start);
    for candidate in candidates {
        let end = candidate.clip.end();
        if !layers.admit(candidate.clip.start, end) {
            diagnostics.push(Diagnostic::new(
                candidate.subject,
                DiagnosticKind::OverlapDepthExceeded,
            ));
            continue;
        }
        placed.end = placed.end.max(end);
        let clip_index = placed.clips.len() as u32;
        placed.clips.push(candidate.clip);
        if let Some(player) = candidate.warp {
            placed.warps.push(BusWarpClip {
                clip_index,
                player,
                last_timeline: None,
            });
        }
    }
    placed
}
