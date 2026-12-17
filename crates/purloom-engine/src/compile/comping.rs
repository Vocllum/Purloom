use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;

use purloom_core::{ClipId, Project, RateMap, Tick, Track};

use super::overlap;
use super::seam;
use super::sources::{Sources, WarpTiming};
use super::{ClipFades, ClipOrigins, Diagnostic, DiagnosticKind, Placement, Subject};
use crate::bus::clip_switch::TakeRead;
use crate::plan::{BusWarpClip, PlanClip, MAX_PLAN_FRAMES};

#[derive(Default)]
pub(super) struct Placed {
    pub(super) clips: Vec<PlanClip>,
    pub(super) identities: ClipOrigins,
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

struct PlannedTake {
    audio: PlanClip,
    transformed: bool,
    warp: Option<WarpTiming>,
}

impl PlannedTake {
    fn place(&self, comp: &CompSlice, rate: u32, fades: ClipFades) -> (PlanClip, Option<TakeRead>) {
        let audio = &self.audio;
        let offset = (comp.f_start - audio.start) as u64;
        let frames = (comp.f_end - comp.f_start) as u64;
        let read = NonZeroU64::new(audio.frames)
            .filter(|_| self.transformed && (offset != 0 || frames != audio.frames))
            .map(|frames| TakeRead { offset, frames });
        let mut clip = PlanClip {
            start: comp.f_start,
            frames,
            fade_in: 0,
            fade_out: 0,
            gain: 1.0,
            ..audio.clone()
        };
        if read.is_none() {
            clip.pcm_start += offset;
            let available = clip.pcm.available_frames().saturating_sub(clip.pcm_start);
            clip.loop_frames = clip
                .loop_frames
                .map(|l| l.min(frames).min(available))
                .filter(|&l| l > 0);
        }
        let (edge_in, edge_out) = fades.for_edges(rate, frames, |at| {
            let relative = offset + at;
            if read.is_some() && relative != 0 && relative + 1 != audio.frames {
                crate::bus::mixed_edge_peak(&clip, read, at) > super::EDGE_FADE_PEAK
            } else {
                super::needs_edge_fade(&audio.pcm, audio.pcm_start + relative)
            }
        });
        let (raw_in, in_curve) = comp.fade_in.unwrap_or((edge_in, audio.fade_in_curve));
        let (raw_out, out_curve) = comp.fade_out.unwrap_or((edge_out, audio.fade_out_curve));
        (clip.fade_in, clip.fade_out) = clamp_slice_fades(
            frames,
            u64::from(raw_in),
            u64::from(raw_out),
            comp.fade_in.is_some(),
            comp.fade_out.is_some(),
        );
        clip.fade_in_curve = in_curve;
        clip.fade_out_curve = out_curve;
        clip.gain = audio.gain;
        (clip, read)
    }
}

enum CandidateOrigin {
    Run(usize),
    Take {
        id: ClipId,
        release_end: i64,
        read: Option<TakeRead>,
    },
}

struct PlacedCandidate {
    subject: Subject,
    clip: PlanClip,
    origin: CandidateOrigin,
    warp: Option<WarpTiming>,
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

fn take_slices(
    sources: &Sources<'_>,
    view: &RateMap,
    comp_ranges: &[(Tick, Tick, ClipId)],
    planned_takes: &BTreeMap<ClipId, PlannedTake>,
    omitted: &BTreeMap<ClipId, Placement>,
) -> Vec<CompSlice> {
    let mut slices: Vec<CompSlice> = Vec::with_capacity(comp_ranges.len());
    for &(r_start, r_end, r_clip) in comp_ranges {
        let (audio_start, audio_end) =
            if let Some(PlannedTake { audio, warp, .. }) = planned_takes.get(&r_clip) {
                let end = if warp.is_some() {
                    audio.end()
                } else {
                    let available = audio.pcm.available_frames().saturating_sub(audio.pcm_start);
                    audio.start + audio.frames.min(available) as i64
                }
                .min(MAX_PLAN_FRAMES);
                (audio.start, end)
            } else if let Some(span) = omitted.get(&r_clip) {
                (span.start, span.start + span.frames as i64)
            } else {
                continue;
            };
        let f_start = view.frame_at(r_start).max(audio_start);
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
            audio_start,
            audio_end,
            fade_in: None,
            fade_out: None,
        });
    }

    let (comp_xfade_frames, comp_curve) = comp_crossfade_frames(sources.project, view.rate());
    apply_comp_seam_crossfades(&mut slices, comp_xfade_frames, comp_curve);

    slices
}

/// Refusal can remove a seam, letting an adjacent slice use the whole opposite handle.
fn prepare_selected_warps(
    sources: &mut Sources<'_>,
    view: &RateMap,
    diagnostics: &mut Vec<Diagnostic>,
    slices: &mut Vec<CompSlice>,
    takes: &mut BTreeMap<ClipId, PlannedTake>,
    fades: ClipFades,
) {
    if !takes.values().any(|t| t.warp.is_some())
        && (sources.take_context.is_none() || sources.stretches.bytes == 0)
    {
        return;
    }
    let (width, curve) = comp_crossfade_frames(sources.project, sources.rate);
    let half_right = (width / 2) as i64;
    let half_left = (width - width / 2) as i64;
    let stop = sources.take_context.map_or(MAX_PLAN_FRAMES, |c| c.frame);
    let edge = fades
        .for_edges(sources.rate, MAX_PLAN_FRAMES as u64, |_| true)
        .0;
    let mut after = BTreeMap::new();
    let mut before = BTreeMap::new();
    for comp in slices.iter() {
        let len = comp.orig_end - comp.orig_start;
        let right = after.entry(comp.orig_start).or_insert(0);
        *right = (*right).max(len.min(half_right));
        let left = before.entry(comp.orig_end).or_insert(0);
        *left = (*left).max(len.min(half_left));
    }
    let boundary = |comp: &CompSlice| {
        let pad = |seam: bool| {
            if seam {
                i64::from(edge).max(width as i64)
            } else {
                i64::from(edge)
            }
        };
        let padding =
            pad(before.contains_key(&comp.orig_start)) + pad(after.contains_key(&comp.orig_end));
        stop.saturating_add(padding).min(MAX_PLAN_FRAMES)
    };
    let mut last = BTreeMap::new();
    for comp in slices.iter() {
        let limit = match takes.get(&comp.clip_id) {
            Some(take) if take.warp.is_some() => {
                let earliest = comp.orig_start - before.get(&comp.orig_start).copied().unwrap_or(0);
                if earliest.max(comp.audio_start) >= stop {
                    continue;
                }
                boundary(comp)
            }
            None if sources.take_context.is_some_and(|window| {
                window
                    .timing
                    .clip_warp_spec(comp.clip_id)
                    .is_some_and(|w| w.mode != purloom_core::WarpStretchMode::Off)
            }) =>
            {
                MAX_PLAN_FRAMES
            }
            _ => continue,
        };
        let end = (comp.orig_end + after.get(&comp.orig_end).copied().unwrap_or(0))
            .min(comp.audio_end)
            .min(limit);
        let required = comp.orig_end.min(limit);
        let last = last.entry(comp.clip_id).or_insert((end, required));
        last.0 = last.0.max(end);
        last.1 = last.1.max(required);
    }
    let mut rejected = BTreeSet::new();
    let mut capped = BTreeMap::new();
    for comp in slices.iter() {
        let id = comp.clip_id;
        let Some((end, required)) = last.remove(&id) else {
            continue;
        };
        let Some(take) = takes.get_mut(&id) else {
            if !super::launcher_warp::admits_omitted(
                sources,
                view,
                id,
                (end - comp.audio_start) as u64,
                (required - comp.audio_start) as u64,
                fades,
            ) {
                rejected.insert(id);
            }
            continue;
        };
        let Some(timing) = take.warp.take() else {
            continue;
        };
        take.audio.frames = (end - take.audio.start) as u64;
        let minimum = (required - take.audio.start) as u64;
        let store = sources.store;
        if sources
            .stretches
            .fit_handles(&mut take.audio, &timing, minimum)
        {
            capped.insert(id, take.audio.end());
        }
        let prepared = sources
            .stretches
            .prepare_warp(None, store, &mut take.audio, timing);
        if let Err(kind) = prepared {
            takes.remove(&id);
            diagnostics.push(Diagnostic::new(Subject::Clip(id), kind));
            rejected.insert(id);
        }
    }
    if !rejected.is_empty() || !capped.is_empty() {
        slices.retain(|s| !rejected.contains(&s.clip_id));
        for comp in slices.iter_mut() {
            if let Some(&end) = capped.get(&comp.clip_id) {
                comp.audio_end = comp.audio_end.min(end.max(comp.orig_end));
            }
            comp.f_start = comp.orig_start;
            comp.f_end = comp.orig_end;
            comp.fade_in = None;
            comp.fade_out = None;
        }
        apply_comp_seam_crossfades(slices, width, curve);
    }
    if sources.take_context.is_some() {
        for comp in slices {
            if sources
                .project
                .clip_warp_spec(comp.clip_id)
                .is_some_and(|w| w.mode != purloom_core::WarpStretchMode::Off)
            {
                comp.f_end = comp.f_end.min(boundary(comp));
            }
        }
    }
}

fn prune_warp_picks(
    sources: &Sources<'_>,
    candidates: &[PlacedCandidate],
    takes: &BTreeMap<ClipId, PlannedTake>,
    slices: &mut Vec<CompSlice>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if candidates.len() < crate::plan::MAX_OVERLAP
        || !takes.values().any(|take| take.warp.is_some())
    {
        return;
    }
    let (width, curve) = comp_crossfade_frames(sources.project, sources.rate);
    let stop = sources
        .take_context
        .map_or(MAX_PLAN_FRAMES, |window| window.frame);
    let possible_span = |slice: &CompSlice| {
        (
            (slice.orig_start - width.div_ceil(2) as i64).max(slice.audio_start),
            (slice.orig_end + (width / 2) as i64).min(slice.audio_end),
        )
    };
    let full = overlap::certain_saturation(
        candidates
            .iter()
            .map(|entry| (entry.clip.start, entry.clip.end()))
            .collect(),
        slices
            .iter()
            .filter(|slice| takes.contains_key(&slice.clip_id))
            .map(possible_span)
            .filter(|&(start, _)| start < stop)
            .collect(),
    );
    if full.is_empty() {
        return;
    }
    let original_len = slices.len();
    slices.retain(|slice| {
        if slice.orig_start >= stop {
            return true;
        }
        if takes
            .get(&slice.clip_id)
            .is_none_or(|take| take.warp.is_none())
        {
            return true;
        }
        let (earliest, _) = possible_span(slice);
        let latest = slice.orig_start;
        let reject = earliest <= latest
            && full
                .partition_point(|&(start, _)| start <= earliest)
                .checked_sub(1)
                .is_some_and(|at| full[at].1 > latest);
        if reject {
            diagnostics.push(Diagnostic::new(
                Subject::Clip(slice.clip_id),
                DiagnosticKind::OverlapDepthExceeded,
            ));
        }
        !reject
    });
    if slices.len() != original_len {
        for slice in slices.iter_mut() {
            slice.f_start = slice.orig_start;
            slice.f_end = slice.orig_end;
            slice.fade_in = None;
            slice.fade_out = None;
        }
        apply_comp_seam_crossfades(slices, width, curve);
    }
}

pub(super) enum TrackPreparation {
    Ready(Placed),
    Comp(CompInputs),
}

pub(super) struct CompInputs {
    runs: Vec<seam::SeamRun>,
    candidates: Vec<PlacedCandidate>,
    comp_ranges: Vec<(Tick, Tick, ClipId)>,
    planned_takes: BTreeMap<ClipId, PlannedTake>,
    omitted: BTreeMap<ClipId, Placement>,
}

pub(super) fn prepare_track(
    track: &Track,
    view: &RateMap,
    sources: &mut Sources<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    edge_fades: ClipFades,
) -> TrackPreparation {
    let project = sources.project;
    let mut take_owned_clips: BTreeSet<ClipId> = BTreeSet::new();
    let mut raw_take_ranges: Vec<(Tick, Tick, ClipId)> = Vec::new();
    for lane in sources
        .take_context
        .map_or(project, |window| window.timing)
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

    let runs = seam::merged_runs(project, track.id, &take_owned_clips);
    let print = track.intact_freeze_print(project);
    let run_fades = |id| {
        if Some(id) == print {
            edge_fades.for_print()
        } else {
            edge_fades
        }
    };
    if take_owned_clips.is_empty() {
        let mut layers = overlap::Layers::new();
        let mut placed = Placed::default();
        for run in runs {
            let clip = &run.clip;
            let edge_fades = run_fades(clip.id);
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
            run.write_origins(project, view.rate(), &audio, &mut placed.identities);
            placed.clips.push(audio);
            if let Some(player) = warp_player {
                placed.warps.push(BusWarpClip::new(clip_index, player));
            }
        }
        return TrackPreparation::Ready(placed);
    }

    let mut candidates = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        let clip = &run.clip;
        let subject = Subject::Clip(clip.id);
        let edge_fades = run_fades(clip.id);
        let Some((audio, warp)) = sources.plan_audio(view, clip, diagnostics, edge_fades) else {
            continue;
        };
        candidates.push(PlacedCandidate {
            subject,
            origin: CandidateOrigin::Run(index),
            clip: audio,
            warp,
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

    let mut planned_takes = BTreeMap::new();
    let mut omitted = BTreeMap::new();
    let mut picks = BTreeMap::<_, Vec<_>>::new();
    for &(start, end, id) in &comp_ranges {
        picks.entry(id).or_default().push((start, end));
    }
    for &(_, _, clip_id) in &comp_ranges {
        let Some(ranges) = picks.remove(&clip_id) else {
            continue;
        };
        let Some(clip) = project
            .clips()
            .get(&clip_id)
            .filter(|clip| clip.track == track.id)
        else {
            if let Some(span) = sources.omitted_take(view, track.id, clip_id, &ranges) {
                omitted.insert(clip_id, span);
            }
            continue;
        };
        if super::sources::clip_muted(project, clip_id)
            || ranges.iter().all(|&(_, hi)| hi <= clip.start)
        {
            continue;
        }
        let active_warp = project
            .clip_warp_spec(clip_id)
            .is_some_and(|w| w.mode != purloom_core::WarpStretchMode::Off);
        let prefix = super::sources::take_extent(project, view, clip, &ranges).and_then(|n| {
            if active_warp && sources.take_context.is_none() {
                if let Some(kind) = super::launcher_warp::pcm_failure(n) {
                    return Err(kind);
                }
            }
            Ok(n)
        });
        match prefix {
            Ok(0) => continue,
            Ok(_) => (),
            Err(kind) => {
                diagnostics.push(Diagnostic::new(Subject::Clip(clip_id), kind));
                continue;
            }
        }
        let Some((audio, warp)) = sources.plan_audio(view, clip, diagnostics, edge_fades) else {
            continue;
        };
        let transformed = warp.is_none()
            && clip.stretch_length.is_none()
            && (audio.reverse || audio.loop_frames.is_some() || audio.pitch_semitones != 0.0);
        planned_takes.insert(
            clip_id,
            PlannedTake {
                audio,
                transformed,
                warp,
            },
        );
    }

    TrackPreparation::Comp(CompInputs {
        runs,
        candidates,
        comp_ranges,
        planned_takes,
        omitted,
    })
}

impl TrackPreparation {
    pub(super) fn place(
        self,
        view: &RateMap,
        sources: &mut Sources<'_>,
        diagnostics: &mut Vec<Diagnostic>,
        edge_fades: ClipFades,
    ) -> Placed {
        let CompInputs {
            runs,
            mut candidates,
            comp_ranges,
            mut planned_takes,
            omitted,
        } = match self {
            Self::Ready(placed) => return placed,
            Self::Comp(inputs) => inputs,
        };
        let project = sources.project;
        let mut layers = overlap::Layers::new();
        let mut placed = Placed::default();
        let mut slices = take_slices(sources, view, &comp_ranges, &planned_takes, &omitted);
        prune_warp_picks(
            sources,
            &candidates,
            &planned_takes,
            &mut slices,
            diagnostics,
        );
        prepare_selected_warps(
            sources,
            view,
            diagnostics,
            &mut slices,
            &mut planned_takes,
            edge_fades,
        );
        for comp in slices {
            if sources
                .take_context
                .is_some_and(|window| comp.f_start >= window.frame)
            {
                continue;
            }
            let Some(take) = planned_takes.get(&comp.clip_id) else {
                continue;
            };
            if take.warp.is_some() {
                diagnostics.push(Diagnostic::new(
                    Subject::Clip(comp.clip_id),
                    DiagnosticKind::ClipOutOfRange,
                ));
                continue;
            }
            let (comp_clip, read) = take.place(&comp, view.rate(), edge_fades);
            candidates.push(PlacedCandidate {
                subject: Subject::Clip(comp.clip_id),
                origin: CandidateOrigin::Take {
                    id: comp.clip_id,
                    release_end: comp.orig_end,
                    read,
                },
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
            match candidate.origin {
                CandidateOrigin::Run(index) => runs[index].write_origins(
                    project,
                    view.rate(),
                    &candidate.clip,
                    &mut placed.identities,
                ),
                CandidateOrigin::Take {
                    id,
                    release_end,
                    read,
                } => {
                    placed
                        .identities
                        .push_comp((candidate.clip.start, id.0), release_end, read);
                }
            }
            if let Some(timing) = candidate.warp {
                placed
                    .warps
                    .push(BusWarpClip::new(clip_index, timing.player(&candidate.clip)));
            }
            placed.clips.push(candidate.clip);
        }
        placed
    }
}

#[cfg(test)]
mod provenance_tests {
    use std::path::PathBuf;

    use purloom_audio_io::{resampled_frames, AssetStore, Pcm};
    use purloom_core::{
        AssetId, ClipMixProps, ClipWarpSpec, Command, LaneId, TrackId, WarpStretchMode,
    };

    use super::*;

    fn asset(
        project: &mut Project,
        store: &mut AssetStore,
        serial: u64,
        native_frames: i64,
        resident_frames: i64,
        native_rate: u32,
        rate: u32,
    ) -> AssetId {
        let hash = format!("{serial:064x}");
        let id = project
            .add_asset(
                format!("source-{serial}.wav"),
                hash.clone(),
                1,
                native_rate,
                native_frames,
            )
            .unwrap();
        let frames = resampled_frames(resident_frames as u64, native_rate, rate) as usize;
        let pcm = Pcm::new(1, vec![0.25; frames].into_boxed_slice()).unwrap();
        store.insert_synthetic(&hash, rate, pcm);
        id
    }

    fn place(
        project: &Project,
        store: &AssetStore,
        track: TrackId,
        rate: u32,
    ) -> (Placed, Vec<Diagnostic>) {
        let view = project.tempo_map().at_rate(rate).unwrap();
        let mut diagnostics = Vec::new();
        let mut sources = Sources::new(project, store, rate);
        let track = project.track(track).unwrap();
        let edge_fades = ClipFades::OverrideMs(0.0);
        let placed = prepare_track(track, &view, &mut sources, &mut diagnostics, edge_fades).place(
            &view,
            &mut sources,
            &mut diagnostics,
            edge_fades,
        );
        assert_eq!(placed.identities.len(), placed.clips.len());
        (placed, diagnostics)
    }

    fn assert_origins(table: &ClipOrigins, expected: &[&[(i64, ClipId)]]) {
        assert_eq!(table.len(), expected.len());
        for (index, row) in expected.iter().enumerate() {
            assert!(table
                .row(index as u32)
                .iter()
                .copied()
                .eq(row.iter().map(|(at, id)| (*at, id.0))));
        }
        assert!(table.row(expected.len() as u32).is_empty());
        assert!(table.row(u32::MAX).is_empty());
    }

    #[test]
    fn independent_clips_have_contiguous_single_member_rows() {
        const COUNT: u32 = 2_048;
        let mut project = Project::new();
        let mut store = AssetStore::new(PathBuf::new(), 1 << 20);
        let rate = 48_000;
        let track = project.add_track("Audio").unwrap();
        let sound = asset(&mut project, &mut store, 1, 100, 100, rate, rate);
        let ids: Vec<_> = (0..COUNT)
            .map(|i| {
                project
                    .add_clip(track, sound, Tick(i64::from(i) * 8), 0, 100)
                    .unwrap()
            })
            .collect();
        let (placed, diagnostics) = place(&project, &store, track, rate);
        assert!(diagnostics.is_empty());
        assert_eq!(placed.identities.len(), COUNT as usize);
        let first = placed.identities.row(0).as_ptr();
        for (index, id) in ids.into_iter().enumerate() {
            let stored = placed.identities.row(index as u32);
            assert_eq!(stored, &[(index as i64 * 200, id.0)]);
            assert_eq!(stored.as_ptr(), first.wrapping_add(index));
        }
    }

    #[test]
    fn source_id_changes_at_the_merged_pcm_boundary_not_the_quantized_song_tick() {
        let mut project = Project::new();
        let mut store = AssetStore::new(PathBuf::new(), 1 << 20);
        let rate = 44_100;
        let track = project.add_track("Audio").unwrap();
        let sound = asset(&mut project, &mut store, 1, 8_000, 8_000, 48_000, rate);
        let first = project.add_clip(track, sound, Tick(0), 4_000, 50).unwrap();
        let seam = project.clip_end(first).unwrap();
        let second = project.add_clip(track, sound, seam, 4_050, 50).unwrap();
        let (placed, diagnostics) = place(&project, &store, track, rate);
        assert!(diagnostics.is_empty());
        assert_eq!(
            project.tempo_map().at_rate(rate).unwrap().frame_at(seam),
            45
        );
        assert_eq!(placed.clips[0].frames, 92);
        assert_eq!(placed.identities.release_end(0), i64::MAX);
        assert_eq!(placed.identities.release_end(1), i64::MAX);
        assert_origins(&placed.identities, &[&[(0, first), (46, second)]]);
    }

    #[test]
    fn members_that_have_no_frame_after_resampling_do_not_own_samples() {
        let mut project = Project::new();
        let mut store = AssetStore::new(PathBuf::new(), 1 << 20);
        let rate = 8_000;
        let track = project.add_track("Audio").unwrap();
        let sound = asset(&mut project, &mut store, 1, 96, 96, 192_000, rate);
        let first = project.add_clip(track, sound, Tick(0), 0, 1).unwrap();
        let center = project
            .add_clip(track, sound, project.clip_end(first).unwrap(), 1, 48)
            .unwrap();
        project
            .add_clip(track, sound, project.clip_end(center).unwrap(), 49, 1)
            .unwrap();
        let (placed, diagnostics) = place(&project, &store, track, rate);
        assert!(diagnostics.is_empty());
        assert_eq!(placed.clips[0].frames, 2);
        assert_origins(&placed.identities, &[&[(0, center)]]);
    }

    #[test]
    fn comp_sources_include_real_crossfade_handles_and_warp_slots_stay_aligned() {
        let mut project = Project::new();
        let mut store = AssetStore::new(PathBuf::new(), 1 << 20);
        let rate = 48_000;
        let track = project.add_track("Audio").unwrap();
        let sound = asset(&mut project, &mut store, 1, 4_000, 4_000, rate, rate);
        let short = asset(&mut project, &mut store, 2, 4_000, 1, rate, rate);
        let first = project.add_clip(track, sound, Tick(0), 0, 4_000).unwrap();
        let second = project.add_clip(track, sound, Tick(0), 0, 4_000).unwrap();
        let bad = project.add_clip(track, short, Tick(100), 0, 100).unwrap();
        let warped = project.add_clip(track, sound, Tick(200), 0, 4_000).unwrap();
        project
            .apply(Command::SetClipWarpSpec {
                clip: warped,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: Vec::new(),
                }),
            })
            .unwrap();
        let lane = LaneId(project.next_id());
        project
            .apply(Command::AddTakeLane {
                track,
                name: "Pick".into(),
            })
            .unwrap();
        project
            .apply(Command::SetCompRegion {
                take_lane: lane,
                active_ranges: vec![(Tick(0), Tick(40), first), (Tick(40), Tick(80), second)],
            })
            .unwrap();
        let mut flags = project.studio_flags().clone();
        flags.comp_settings.auto_xfade = true;
        flags.comp_settings.crossfade_ms = 10.0;
        project
            .apply(Command::SetProjectStudioFlags { flags })
            .unwrap();

        let (placed, diagnostics) = place(&project, &store, track, rate);
        assert_origins(
            &placed.identities,
            &[&[(0, first)], &[(760, second)], &[(5_000, warped)]],
        );
        assert_eq!(placed.warps.len(), 1);
        assert_eq!(placed.warps[0].clip_index, 2);
        assert_eq!(placed.clips[0].end(), 1_240);
        assert_eq!(placed.identities.release_end(0), 1_000);
        assert_eq!(placed.identities.release_end(1), 2_000);
        assert_eq!(placed.identities.release_end(2), i64::MAX);
        assert!(diagnostics
            .iter()
            .any(|diag| diag.subject == Subject::Clip(bad)));

        project
            .set_clip_mix_props(
                second,
                Some(ClipMixProps {
                    muted: true,
                    ..Default::default()
                }),
            )
            .unwrap();
        let (placed, _) = place(&project, &store, track, rate);
        assert_origins(&placed.identities, &[&[(0, first)], &[(5_000, warped)]]);
        assert_eq!(placed.clips[0].end(), 1_000);
        assert_eq!(placed.identities.release_end(0), 1_000);
        assert_eq!(placed.identities.release_end(1), i64::MAX);
        assert_eq!(placed.warps[0].clip_index, 1);
    }

    #[test]
    fn overlap_rejection_never_leaves_an_identity_row() {
        let mut project = Project::new();
        let mut store = AssetStore::new(PathBuf::new(), 1 << 20);
        let rate = 48_000;
        let track = project.add_track("Audio").unwrap();
        let sound = asset(&mut project, &mut store, 1, 1_000, 1_000, rate, rate);
        let ids: Vec<_> = (0..=crate::MAX_OVERLAP)
            .map(|_| project.add_clip(track, sound, Tick(0), 0, 1_000).unwrap())
            .collect();
        let (placed, diagnostics) = place(&project, &store, track, rate);
        assert_eq!(placed.identities.len(), crate::MAX_OVERLAP);
        for (index, &id) in ids[..crate::MAX_OVERLAP].iter().enumerate() {
            assert_eq!(placed.identities.row(index as u32), &[(0, id.0)]);
        }
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].subject,
            Subject::Clip(ids[crate::MAX_OVERLAP])
        );
        assert_eq!(diagnostics[0].kind, DiagnosticKind::OverlapDepthExceeded);
    }
}
