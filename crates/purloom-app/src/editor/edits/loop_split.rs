use purloom_audio_io::resampled_frames;
use purloom_core::{Clip, ClipMixProps, Project, RateMap, ShareMode, Tick, WarpStretchMode};
use purloom_engine::{place_clip, Placement, EXPORT_RATES};

const BOUNDARY: &str = "请在循环边界分割，或先并轨到新轨道。本次未分割。";
const ROUNDING: &str = "循环起点不能精确对齐。请先并轨再分割。";

fn period(view: &RateMap, start: Tick, length: Option<Tick>, span: Placement) -> u64 {
    let Some(length) = length else {
        return span.frames;
    };
    let end = view.frame_at(Tick(start.0.saturating_add(length.0)));
    (end - span.start).max(1) as u64
}

fn offsets(clip: Placement, left: u64, period: u64, reverse: bool) -> Option<(u64, u64)> {
    let period = period.min(clip.frames);
    if left == 0 || left >= clip.frames {
        return None;
    }
    let phase = left % period;
    let right = (clip.frames - left).min(period);
    if right > period - phase {
        return None;
    }
    let base = clip.pcm_start;
    Some(if reverse {
        (
            base + (period - left.min(period)),
            base + (period - phase - right),
        )
    } else {
        (base, base + phase)
    })
}

pub(super) fn plain_loop<'p>(project: &'p Project, clip: &Clip) -> Option<&'p ClipMixProps> {
    let mix = project.clip_mix_props(clip.id)?;
    (mix.loop_enabled
        && clip.stretch_length.is_none()
        && !project
            .clip_warp_spec(clip.id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off))
    .then_some(mix)
}

pub(super) fn source_offsets(
    project: &Project,
    clip: &Clip,
    at: Tick,
    output: Option<u32>,
) -> Result<Option<(i64, i64)>, &'static str> {
    let Some(mix) = plain_loop(project, clip) else {
        return Ok(None);
    };
    if project.share_mode(clip.id) != ShareMode::Independent {
        return Err("请先取消循环片段的链接，再分割。");
    }
    if project.container_of_clip(clip.id).is_some() {
        return Err("请先把循环片段移出容器，再分割。");
    }
    if mix.pitch_semitones != 0.0 {
        return Err("请先将移调后的循环并轨到新轨道，再分割。");
    }
    let length = mix.loop_length_ticks;
    let asset = project.assets().get(&clip.asset).ok_or(ROUNDING)?;
    let map = |rate| project.tempo_map().at_rate(rate).map_err(|_| ROUNDING);
    let native = map(asset.sample_rate)?;
    let total =
        place_clip(&native, clip, asset.sample_rate, asset.frames as u64).map_err(|_| ROUNDING)?;
    let first = native.frame_at(at) - total.start;
    let (a, b) = offsets(
        total,
        first as u64,
        period(&native, clip.start, length, total),
        mix.reverse,
    )
    .ok_or(BOUNDARY)?;
    let left = Clip {
        source_frames: first,
        source_offset: a as i64,
        ..*clip
    };
    let right = Clip {
        start: at,
        source_frames: clip.source_frames - first,
        source_offset: b as i64,
        ..*clip
    };
    let preferred = project.preferred_sample_rate();
    for rate in EXPORT_RATES
        .into_iter()
        .chain(Some(preferred).filter(|r| !EXPORT_RATES.contains(r)))
        .chain(output.filter(|r| *r != preferred && !EXPORT_RATES.contains(r)))
    {
        let view = map(rate)?;
        let available = resampled_frames(asset.frames as u64, asset.sample_rate, rate);
        let place = |c| place_clip(&view, c, asset.sample_rate, available).map_err(|_| ROUNDING);
        let full = place(clip)?;
        let head = place(&left)?;
        let tail = place(&right)?;
        let span = period(&view, clip.start, length, full);
        if head.start + head.frames as i64 != tail.start
            || head.frames + tail.frames != full.frames
            || span.min(tail.frames) != period(&view, at, length, tail).min(tail.frames)
            || offsets(full, head.frames, span, mix.reverse)
                != Some((head.pcm_start, tail.pcm_start))
        {
            return Err(ROUNDING);
        }
    }
    Ok(Some((left.source_offset, right.source_offset)))
}
