use purloom_audio_io::resampled_frames;
use purloom_core::{
    Clip, ClipId, ClipMixProps, ClipWarpSpec, Command, Project, ShareMode, Tick, WarpPin,
    WarpStretchMode, PPQ,
};
use purloom_engine::{place_clip, EXPORT_RATES};

use super::build_split;

const KEEP: &str = "Warp 锚点或接缝会改变。未分割，可先手动并轨。";
const LINK: &str = "关联片段有 Warp 锚点。请普通复制后再分割。";

fn dormant(project: &Project, id: ClipId) -> bool {
    project
        .clip_warp_spec(id)
        .is_some_and(|w| w.mode == WarpStretchMode::Off && !w.pins.is_empty())
}

fn linked_dormant(project: &Project, id: ClipId) -> bool {
    let ShareMode::Linked(pool) = project.share_mode(id) else {
        return false;
    };
    project
        .clip_links()
        .iter()
        .any(|(&peer, &p)| p == pool && dormant(project, peer))
}

pub(super) fn guarded(project: &Project, clip: &Clip) -> bool {
    dormant(project, clip.id)
        || (clip.stretch_length.is_none()
            && !project
                .clip_warp_spec(clip.id)
                .is_some_and(|w| w.mode != WarpStretchMode::Off)
            && linked_dormant(project, clip.id))
}

/// Active edits derive BPM from integer spans; re-enabling dormant pins uses the project BPM.
fn aligned(
    project: &Project,
    clip: &Clip,
    sides: [&[WarpPin]; 2],
    output: Option<u32>,
) -> Option<()> {
    let asset = project.assets().get(&clip.asset)?;
    let preferred = project.preferred_sample_rate();
    let bpm = project.tempo_map().tempo_at(clip.start).bpm();
    for rate in EXPORT_RATES
        .into_iter()
        .chain(Some(preferred).filter(|r| !EXPORT_RATES.contains(r)))
        .chain(output.filter(|r| *r != preferred && !EXPORT_RATES.contains(r)))
    {
        let view = project.tempo_map().at_rate(rate).ok()?;
        let available = resampled_frames(asset.frames as u64, asset.sample_rate, rate);
        for side in sides {
            let first = side.first()?;
            let last = side.last()?;
            let part = Clip {
                start: first.song_tick,
                source_offset: first.source_frame as i64,
                source_frames: (last.source_frame - first.source_frame) as i64,
                ..*clip
            };
            let placed = place_clip(&view, &part, asset.sample_rate, available).ok()?;
            let span = view.frame_at(last.song_tick) - placed.start;
            let beats = (last.song_tick.0 - first.song_tick.0) as f64 / PPQ as f64;
            if span != placed.frames as i64 {
                return None;
            }
            let effective = beats * 60.0 * f64::from(rate) / span as f64;
            if effective.to_bits() != bpm.to_bits() {
                return None;
            }
            let mut previous = 0;
            for pin in &side[1..side.len() - 1] {
                let local = u128::from(pin.source_frame - first.source_frame);
                let frame = (local * u128::from(rate) + u128::from(asset.sample_rate / 2))
                    / u128::from(asset.sample_rate);
                if frame <= previous || frame >= u128::from(placed.frames) {
                    return None;
                }
                previous = frame;
            }
        }
    }
    Some(())
}

fn plain(project: &Project, clip: &Clip) -> bool {
    clip.stretch_length.is_none()
        && project.container_of_clip(clip.id).is_none()
        && project.clip_mix_props(clip.id).is_none_or(|&m| {
            ClipMixProps {
                gain_db: 0.,
                muted: false,
                ..m
            }
            .is_default()
        })
}

fn split_pins(
    project: &Project,
    clip: &Clip,
    at: Tick,
    end: Tick,
    rate: Option<u32>,
    copy_source: Option<ClipId>,
) -> Option<[ClipWarpSpec; 2]> {
    if !plain(project, clip) || !project.tempo_map().is_constant_between(clip.start, end) {
        return None;
    }
    let pins = &project.clip_warp_spec(clip.id)?.pins;
    let first = pins.first()?;
    let last = pins.last()?;
    let base = u64::try_from(clip.source_offset).ok()?;
    if (first.source_frame != 0 && first.source_frame != base)
        || last.source_frame - first.source_frame != clip.source_frames as u64
        || last.song_tick.0 - first.song_tick.0 != end.0 - clip.start.0
    {
        return None;
    }
    let target = Tick(first.song_tick.0 + (at.0 - clip.start.0));
    let i = pins.binary_search_by_key(&target, |p| p.song_tick).ok()?;
    let native = project
        .tempo_map()
        .at_rate(project.assets().get(&clip.asset)?.sample_rate)
        .ok()?;
    if native.ceil_tick_at(native.frame_at(at)) != at {
        return None;
    }
    let local = native.frame_at(at) - native.frame_at(clip.start);
    if pins[i].source_frame - first.source_frame != local as u64 {
        return None;
    }
    // The dry halves must join each other, not a competing run of the same asset.
    let source = clip.source_offset + local;
    if project.clips_on_track(clip.track).any(|other| {
        other.id != clip.id
            && Some(other.id) != copy_source
            && other.asset == clip.asset
            && other.start <= at
            && project.clip_end(other.id).is_some_and(|last| last >= at)
            && other.source_offset <= source
            && other.source_offset + other.source_frames >= source
    }) {
        return None;
    }
    let side = |part: &[WarpPin]| ClipWarpSpec {
        mode: WarpStretchMode::Off,
        pins: part
            .iter()
            .map(|pin| WarpPin {
                source_frame: base + (pin.source_frame - first.source_frame),
                song_tick: Tick(clip.start.0 + (pin.song_tick.0 - first.song_tick.0)),
                locked: pin.locked,
            })
            .collect(),
    };
    let pair = [side(&pins[..=i]), side(&pins[i..])];
    aligned(project, clip, [&pair[0].pins, &pair[1].pins], rate)?;
    Some(pair)
}

pub(super) fn preserve(
    project: &Project,
    clip: &Clip,
    at: Tick,
    end: Tick,
    next_id: &mut u64,
    rate: Option<u32>,
    copy_source: Option<ClipId>,
) -> Result<Vec<Command>, &'static str> {
    if project.share_mode(clip.id) != ShareMode::Independent {
        return Err(LINK);
    }
    let [left, right] = split_pins(project, clip, at, end, rate, copy_source).ok_or(KEEP)?;
    let right_id = ClipId(*next_id);
    let mut plan = build_split(project, clip, at, end, next_id, None).ok_or(KEEP)?;
    plan.push(Command::SetClipWarpSpec {
        clip: clip.id,
        warp: Some(left),
    });
    plan.push(Command::SetClipWarpSpec {
        clip: right_id,
        warp: Some(right),
    });
    Ok(plan)
}

const EDGE: &str = "裁剪会改变 Warp 锚点。请对齐已有锚点或先手动并轨。";
const POOLED: &str = "关联片段有 Warp 锚点。请普通复制后再裁剪。";

/// Restrict the proof to visible pins, not the stored map: dragging the edge back must restore the outer pins too.
fn visible<'a>(clip: &Clip, spec: &'a ClipWarpSpec) -> Option<&'a [WarpPin]> {
    let locate = |s| spec.pins.binary_search_by_key(&s, |p| p.source_frame).ok();
    let from = locate(u64::try_from(clip.source_offset).ok()?)?;
    let to = locate(u64::try_from(clip.source_offset.checked_add(clip.source_frames)?).ok()?)?;
    if from >= to {
        return None;
    }
    let pins = &spec.pins[from..=to];
    (pins[0].song_tick == clip.start).then_some(pins)
}

fn retained(
    project: &Project,
    clip: &Clip,
    next: &Clip,
    rate: Option<u32>,
) -> Option<ClipWarpSpec> {
    let asset = project.assets().get(&clip.asset)?;
    let map = project.tempo_map().at_rate(asset.sample_rate).ok()?;
    let end = |c: &Clip| map.ceil_tick_at(map.frame_at(c.start).saturating_add(c.source_frames));
    let old_end = end(clip);
    let next_end = end(next);
    if !plain(project, clip)
        || !project
            .tempo_map()
            .is_constant_between(clip.start.min(next.start), old_end.max(next_end))
        || map.frame_at(next.start) - map.frame_at(clip.start)
            != next.source_offset - clip.source_offset
    {
        return None;
    }
    let mut full = project.clip_warp_spec(clip.id)?.clone();
    let base = u64::try_from(clip.source_offset).ok()?;
    let length = u64::try_from(clip.source_frames).ok()?;
    if base > 0
        && full.pins.first()?.source_frame < base
        && full.pins.last()?.source_frame <= length
    {
        for pin in &mut full.pins {
            pin.source_frame = pin.source_frame.checked_add(base)?;
        }
        full.validate().ok()?;
    }
    if full.pins.last()?.source_frame > asset.frames as u64 {
        return None;
    }
    let current = visible(clip, &full)?;
    let after = visible(next, &full)?;
    if current.last()?.song_tick != old_end || after.last()?.song_tick != next_end {
        return None;
    }
    aligned(project, clip, [current, after], rate)?;
    Some(full)
}

pub(in crate::editor) fn preserve_edge(
    project: &Project,
    clip: &Clip,
    plan: &mut Vec<Command>,
    rate: Option<u32>,
) -> Result<(), &'static str> {
    if plan.is_empty() || matches!(plan.first(),Some(Command::MakeClipUnique{id}) if *id==clip.id) {
        return Ok(());
    }
    if linked_dormant(project, clip.id) {
        return Err(POOLED);
    }
    if !dormant(project, clip.id) {
        return Ok(());
    }
    let [Command::TrimClip {
        id,
        start,
        source_offset,
        source_frames,
    }] = plan.as_slice()
    else {
        return Err(EDGE);
    };
    if *id != clip.id {
        return Err(EDGE);
    }
    let next = Clip {
        start: *start,
        source_offset: *source_offset,
        source_frames: *source_frames,
        ..*clip
    };
    let full = retained(project, clip, &next, rate).ok_or(EDGE)?;
    if project.clip_warp_spec(clip.id) != Some(&full) {
        plan.push(Command::SetClipWarpSpec {
            clip: clip.id,
            warp: Some(full),
        });
    }
    Ok(())
}
