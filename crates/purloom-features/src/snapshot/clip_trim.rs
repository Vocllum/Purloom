use std::{collections::BTreeMap, sync::Arc};

use purloom_core::{Clip, Project, RateMap, WarpStretchMode, MAX_TIME};

#[derive(Clone, Debug)]
pub struct AudioTrimVm {
    pub(crate) source: Clip,
    pub(super) extension: Option<(Arc<RateMap>, i64, i64)>,
}

impl AudioTrimVm {
    pub(super) fn from_project(
        project: &Project,
        source: Clip,
        clocks: &mut BTreeMap<u32, Arc<RateMap>>,
    ) -> Self {
        let mut out = Self {
            source,
            extension: None,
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
