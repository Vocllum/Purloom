use std::{collections::BTreeMap, sync::Arc};

use purloom_core::{Clip, Project, RateMap, Tick, WarpStretchMode, MAX_TIME};

pub const AUDIO_EDGE_STALE_NOTICE: &str = "拖动期间工程已变化，裁剪未应用。请重新拖动。";

#[derive(Clone, Debug)]
pub struct AudioTrimVm {
    pub(crate) source: Clip,
    pub(super) extension: Option<(Arc<RateMap>, i64, i64)>,
    pub(super) blocks: [Option<TrimBlock>; 2],
}

#[derive(Clone, Copy, Debug)]
pub(super) enum TrimBlock {
    Loop,
    PinnedTempo,
}

impl TrimBlock {
    fn message(self) -> &'static str {
        match self {
            Self::Loop => "这个边缘会改变循环播放。请先关闭片段循环，再裁剪此边缘。",
            Self::PinnedTempo => "变速锚点跨过了速度变化，直接裁剪会错位。此次未裁剪。",
        }
    }
}

fn blocked_edges(project: &Project, source: Clip, pin_end: Option<Tick>) -> [Option<TrimBlock>; 2] {
    if pin_end.is_some_and(|end| !project.tempo_map().is_constant_between(source.start, end)) {
        return [Some(TrimBlock::PinnedTempo); 2];
    }
    let Some(mix) = project
        .clip_mix_props(source.id)
        .filter(|mix| mix.loop_enabled)
    else {
        return [None; 2];
    };
    let block = Some(TrimBlock::Loop);
    if mix.pitch_semitones != 0.0
        || source.stretch_length.is_some()
        || project
            .clip_warp_spec(source.id)
            .is_some_and(|warp| warp.mode != WarpStretchMode::Off)
    {
        return [block; 2];
    }
    if mix.loop_length_ticks.is_none() {
        return [None; 2];
    }
    // A short cycle restarts at the source edge; the model has no separate phase offset.
    [block, mix.reverse.then_some(TrimBlock::Loop)]
}

impl AudioTrimVm {
    pub fn blocked_reason(project: &Project, source: Clip, left: bool) -> Option<&'static str> {
        let pin_end = project.complete_warp_clip_end(source.id, None);
        blocked_edges(project, source, pin_end)[usize::from(!left)].map(TrimBlock::message)
    }

    pub(crate) fn edge_issue(&self, left: bool) -> Option<&'static str> {
        self.blocks[usize::from(!left)].map(TrimBlock::message)
    }

    pub(super) fn from_project(
        project: &Project,
        source: Clip,
        pin_end: Option<Tick>,
        clocks: &mut BTreeMap<u32, Arc<RateMap>>,
    ) -> Self {
        let mut out = Self {
            source,
            extension: None,
            blocks: blocked_edges(project, source, pin_end),
        };
        if source.stretch_length.is_some()
            || project
                .clip_warp_spec(source.id)
                .is_some_and(|w| w.mode != WarpStretchMode::Off && !w.pins.is_empty())
        {
            return out;
        }
        let Some(asset) = project.assets().get(&source.asset) else {
            return out;
        };
        if asset.frames <= source.source_frames {
            return out;
        }
        let mut lead = source.source_offset;
        let mut tail = asset.frames - lead - source.source_frames;
        if project.clip_mix_props(source.id).is_some_and(|m| m.reverse) {
            std::mem::swap(&mut lead, &mut tail);
        }
        let native = match clocks.entry(asset.sample_rate) {
            std::collections::btree_map::Entry::Occupied(o) => o.get().clone(),
            std::collections::btree_map::Entry::Vacant(v) => {
                let Ok(map) = project.tempo_map().at_rate(asset.sample_rate) else {
                    return out;
                };
                v.insert(Arc::new(map)).clone()
            }
        };
        out.extension = Some((native, lead, tail));
        out
    }

    pub(crate) fn limits(&self, end: i64) -> (i64, i64) {
        let start = self.source.start.0;
        let Some((clock, before, after)) = &self.extension else {
            return (start, end);
        };
        let first = clock.frame_at_wide(start);
        let min = clock.ceil_tick_at_wide(first - i128::from(*before));
        let max = clock
            .ceil_tick_at_wide(first + i128::from(self.source.source_frames) + i128::from(*after));
        (
            min.clamp(0, i128::from(start)) as i64,
            max.clamp(i128::from(end), i128::from(MAX_TIME)) as i64,
        )
    }
}
