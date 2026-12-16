use super::{CompOverlap, CompSegment, CompingError, FlattenedCompClip, PlannedClip};
use purloom_audio_io::resampled_frames;
use purloom_core::{
    Clip, ClipMixProps, Command, EdgeFadeMode, Project, RateMap, ShareMode, Tick, TrackId,
    WarpStretchMode,
};
use purloom_engine::{place_clip, Placement, EXPORT_RATES};
use std::collections::BTreeSet;

fn refusal() -> CompingError {
    CompingError::CommitFailed(
        "无法保真，分轨未改。手动「拼接为新片段」会另存混音，可能叠播。".into(),
    )
}

fn transformed(mix: &ClipMixProps) -> bool {
    mix.reverse || mix.loop_enabled || mix.pitch_semitones != 0.0
}

/// Only an expressly re-partitioned stack has no single auditioned slice to match.
pub(super) fn requires_repartition(
    project: &Project,
    raw: &[CompSegment],
    overlap: CompOverlap,
) -> Result<bool, CompingError> {
    if let Some(seg) = raw.iter().find(|s| {
        project
            .audio_clip(s.clip_id)
            .is_some_and(|c| c.stretch_length.is_some())
    }) {
        return Err(CompingError::StretchedTakeClipUnsupported(seg.clip_id));
    }
    if raw.iter().any(|s| {
        project
            .clip_warp_spec(s.clip_id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off)
    }) {
        return Err(CompingError::CommitFailed(
            "含 Warp 的录音不能直接固化，分轨未改。请先关闭 Warp。".into(),
        ));
    }
    if raw.iter().any(|seg| {
        project.share_mode(seg.clip_id) != ShareMode::Independent
            || project.container_of_clip(seg.clip_id).is_some()
    }) {
        return Err(refusal());
    }
    let stacked = raw.windows(2).any(|pair| pair[0].end > pair[1].start);
    if stacked
        && (overlap == CompOverlap::PreserveLayers
            || raw
                .iter()
                .any(|s| project.clip_mix_props(s.clip_id).is_some_and(transformed)))
    {
        return Err(refusal());
    }
    Ok(stacked)
}

fn period(view: &RateMap, span: Placement, tick: Tick, mix: ClipMixProps) -> u64 {
    if mix.loop_enabled {
        if let Some(length) = mix.loop_length_ticks {
            let end = view.frame_at(Tick(tick.0.saturating_add(length.0)));
            return ((end - span.start).max(1) as u64).min(span.frames);
        }
    }
    span.frames
}

/// A clipped cycle must fit one contiguous source window with the same subsequent wrap.
fn projected(
    view: &RateMap,
    source: &Clip,
    full: Placement,
    part: &PlannedClip,
) -> Option<Placement> {
    let start = view.frame_at(part.start);
    let end = view.frame_at(part.end).min(full.start + full.frames as i64);
    if start < full.start || end <= start {
        return None;
    }
    let mut slice = Placement {
        start,
        frames: (end - start) as u64,
        pcm_start: full.pcm_start,
    };
    let clock = period(view, full, source.start, part.mix_props);
    let width = period(view, slice, part.start, part.mix_props);
    let offset = (start - full.start) as u64;
    let phase = offset % clock;
    if width != slice.frames.min(clock) || width > clock - phase {
        return None;
    }
    if part.mix_props.pitch_semitones != 0.0 && (offset != 0 || width != clock) {
        return None;
    }
    slice.pcm_start += if part.mix_props.reverse {
        clock - phase - width
    } else {
        phase
    };
    Some(slice)
}

pub(super) fn align(
    project: &Project,
    output: Option<u32>,
    requested_fade: i64,
    segments: &[CompSegment],
    planned: &mut [PlannedClip],
) -> Result<bool, CompingError> {
    let has_transforms = planned.iter().any(|p| transformed(&p.mix_props));
    let settings = project.studio_flags().comp_settings.sanitized();
    let check_seams = requested_fade > 0 || (settings.auto_xfade && settings.crossfade_ms > 0.0);
    if has_transforms
        && check_seams
        && planned
            .windows(2)
            .any(|pair| pair[0].orig_end == pair[1].orig_start)
    {
        return Err(refusal());
    }
    let view = |rate| project.tempo_map().at_rate(rate).map_err(|_| refusal());
    let views = EXPORT_RATES
        .into_iter()
        .chain([project.preferred_sample_rate()])
        .chain(output)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(view)
        .collect::<Result<Vec<_>, _>>()?;
    let mut last_ends = vec![None; views.len()];
    let has_plain = planned.iter().any(|p| !transformed(&p.mix_props));
    let mut previous_tick = None;
    for (seg, item) in segments.iter().zip(planned) {
        let source = project.audio_clip(seg.clip_id).ok_or_else(refusal)?;
        let asset = project.assets().get(&source.asset).ok_or_else(refusal)?;
        let place = |v: &RateMap, c: &Clip| {
            let available = resampled_frames(asset.frames as u64, asset.sample_rate, v.rate());
            place_clip(v, c, asset.sample_rate, available).map_err(|_| refusal())
        };
        let native = view(item.sample_rate)?;
        let expected =
            projected(&native, source, place(&native, source)?, item).ok_or_else(refusal)?;
        let target = Clip {
            start: item.start,
            source_offset: i64::try_from(expected.pcm_start).map_err(|_| refusal())?,
            source_frames: item.source_frames,
            ..*source
        };
        if target.source_offset < source.source_offset
            || target.source_offset.saturating_add(target.source_frames) > item.clip_source_end
        {
            return Err(refusal());
        }
        let edges = project.edge_fades();
        for (rate, last) in views.iter().zip(&mut last_ends) {
            let full = place(rate, source)?;
            let wanted = projected(rate, source, full, item).ok_or_else(refusal)?;
            let unexpected_seam = has_transforms || previous_tick != Some(item.orig_start);
            if (check_seams && unexpected_seam && *last == Some(wanted.start))
                || place(rate, &target)? != wanted
                || (has_transforms
                    && edges.mode == EdgeFadeMode::OnDemand
                    && edges.length_us > 0
                    && wanted != full)
            {
                return Err(refusal());
            }
            *last = Some(wanted.start + wanted.frames as i64);
        }
        item.source_offset = target.source_offset;
        previous_tick = Some(item.orig_end);
    }
    Ok(has_plain)
}

pub(super) fn check_joins(
    project: &Project,
    track: TrackId,
    batch: &Command,
    clips: &[FlattenedCompClip],
) -> Result<(), CompingError> {
    let mut preview = project.snapshot();
    preview
        .apply(batch.clone())
        .map_err(|e| CompingError::CommitFailed(e.to_string()))?;
    let ids = clips.iter().map(|c| c.clip_id).collect();
    if !purloom_engine::keeps_arrangement_edges(&preview, track, &ids) {
        return Err(refusal());
    }
    Ok(())
}
