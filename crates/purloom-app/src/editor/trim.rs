use crate::legacy_domain::views::{ClipEdge, Ghost};
use purloom_core::{Clip, ClipId, Command, Project, RateMap, Tick, MAX_TIME};

use super::geometry::{end_at, snapped, whole};
use super::{Input, Preview, Scene};

struct Outcome {
    start: i64,
    offset: i64,
    frames: i64,
    end: i64,
    guide: i64,
}

pub(super) struct Trim {
    pub(super) clip: ClipId,
    pub(super) edge: ClipEdge,
    original: Clip,
    row: usize,
    native: RateMap,
    asset_frames: i64,
    end: i64,
    pub(super) preview: Preview,
}

pub(crate) fn audio_edge_commands(
    project: &Project,
    source: Clip,
    left: bool,
    at: Tick,
    rate: Option<u32>,
) -> Result<Vec<Command>, &'static str> {
    let mut plan = plan_edge(project, source, left, at).ok_or("裁剪范围无效，请重新拖动边缘")?;
    super::edits::dormant_split::preserve_edge(project, &source, &mut plan, rate)?;
    Ok(plan)
}

fn plan_edge(project: &Project, source: Clip, left: bool, at: Tick) -> Option<Vec<Command>> {
    if project.audio_clip(source.id) != Some(&source) {
        return None;
    }
    let end = super::warped_clip_end(project, &source)?;
    let original_edge = if left { source.start } else { end };
    if at == original_edge {
        return Some(Vec::new());
    }
    if (left && at > source.start) || (!left && at < end) {
        let (first, last) = if left { (at, end) } else { (source.start, at) };
        return super::trim_warped_clip_commands(project, &source, first, last);
    }
    if source.stretch_length.is_some()
        || project
            .clip_warp_spec(source.id)
            .is_some_and(|w| w.mode != purloom_core::WarpStretchMode::Off && !w.pins.is_empty())
    {
        return Some(Vec::new());
    }

    let edge = if left { ClipEdge::Start } else { ClipEdge::End };
    let mut trim = Trim::begin(project, source.id, edge)?;
    let reversed = project.clip_mix_props(source.id).is_some_and(|m| m.reverse);
    if reversed {
        trim.original.source_offset =
            trim.asset_frames - source.source_frames - source.source_offset;
    }
    let at = at.0.clamp(0, MAX_TIME);
    let outcome = if left {
        trim.moved_start(at)
    } else {
        trim.moved_end(at)
    };
    let offset = if reversed {
        trim.asset_frames - outcome.frames - outcome.offset
    } else {
        outcome.offset
    };
    if (outcome.start, offset, outcome.frames)
        == (source.start.0, source.source_offset, source.source_frames)
    {
        return Some(Vec::new());
    }
    Some(vec![Command::TrimClip {
        id: source.id,
        start: Tick(outcome.start),
        source_offset: offset,
        source_frames: outcome.frames,
    }])
}

impl Trim {
    pub(super) fn begin(project: &Project, clip: ClipId, edge: ClipEdge) -> Option<Self> {
        let original = *project.clips().get(&clip)?;
        let asset = project.assets().get(&original.asset)?;
        Some(Self {
            clip,
            edge,
            original,
            row: project
                .tracks()
                .iter()
                .position(|t| t.id == original.track)?,
            native: project.tempo_map().at_rate(asset.sample_rate).ok()?,
            asset_frames: asset.frames,
            end: project.clip_end(clip)?.0,
            preview: Preview::default(),
        })
    }

    fn frame(&self, tick: i64) -> i128 {
        self.native.frame_at_wide(tick)
    }

    fn apart(&self, tick: i64) -> i64 {
        let gap = self.frame(tick) - self.frame(self.original.start.0);
        gap.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    fn first_tick_apart(&self, apart: i64) -> i64 {
        let frame = self.frame(self.original.start.0) + i128::from(apart);
        let reach = self.native.ceil_tick_at_wide(frame);
        let mut tick = reach.clamp(0, i128::from(MAX_TIME)) as i64;
        while tick > 0 && self.frame(tick - 1) >= frame {
            tick -= 1;
        }
        tick
    }

    fn outcome(&self, scene: &Scene, input: Input) -> Outcome {
        let target = whole(input.ticks);
        let at = snapped(scene, target, input.modifiers.shift, &|id| id == self.clip);
        if self.original.stretch_length.is_some() {
            return self.stretched_crop(at);
        }
        match self.edge {
            ClipEdge::Start => self.moved_start(at.clamp(0, MAX_TIME)),
            ClipEdge::End => self.moved_end(at.clamp(0, MAX_TIME)),
        }
    }

    fn stretched_crop(&self, wanted: i64) -> Outcome {
        let clip = &self.original;
        let first = clip.start.0;
        let (start, end) = match self.edge {
            ClipEdge::Start => (wanted.clamp(first, self.end - 1), self.end),
            ClipEdge::End => (first, wanted.clamp(first + 1, self.end)),
        };
        let mapped = clip
            .stretch_source_frame_at(Tick(start))
            .zip(clip.stretch_source_frame_at(Tick(end)));
        let (start, end, offset, frames) = match mapped {
            Some((left, right)) if left < right => (start, end, left, right - left),
            _ => (first, self.end, clip.source_offset, clip.source_frames),
        };
        let guide = match self.edge {
            ClipEdge::Start => start,
            ClipEdge::End => end,
        };
        Outcome {
            start,
            end,
            offset,
            frames,
            guide,
        }
    }

    fn moved_start(&self, wanted: i64) -> Outcome {
        let clip = &self.original;
        let behind = self.apart(wanted);
        let start = if behind < -clip.source_offset {
            self.first_tick_apart(-clip.source_offset)
        } else if behind > clip.source_frames - 1 {
            self.first_tick_apart(clip.source_frames) - 1
        } else {
            wanted
        };
        let moved = self.apart(start);
        Outcome {
            start,
            offset: clip.source_offset + moved,
            frames: clip.source_frames - moved,
            end: self.end,
            guide: start,
        }
    }

    fn moved_end(&self, wanted: i64) -> Outcome {
        let clip = &self.original;
        let asked = self.apart(wanted);
        let frames = asked.clamp(1, (self.asset_frames - clip.source_offset).max(1));
        let end = end_at(&self.native, clip.start.0, frames).unwrap_or(self.end);
        let guide = if frames == asked { wanted } else { end };
        Outcome {
            start: clip.start.0,
            offset: clip.source_offset,
            frames,
            end,
            guide,
        }
    }

    pub(super) fn show(&mut self, scene: &Scene, input: Input) {
        let outcome = self.outcome(scene, input);
        let ghost = Ghost {
            track: self.row,
            start: outcome.start,
            end: outcome.end,
            copy: false,
        };
        self.preview = Preview {
            ghosts: vec![ghost],
            guide: Some(outcome.guide),
        };
    }

    pub(super) fn commands(&self, scene: &Scene, input: Input) -> Vec<Command> {
        let Outcome {
            start,
            offset,
            frames,
            end,
            ..
        } = self.outcome(scene, input);
        let clip = &self.original;
        if clip.stretch_length.is_some() {
            return if (start, end) == (clip.start.0, self.end) {
                Vec::new()
            } else {
                vec![Command::CropStretchedClip {
                    id: clip.id,
                    start: Tick(start),
                    end: Tick(end),
                }]
            };
        }
        if (start, offset, frames) == (clip.start.0, clip.source_offset, clip.source_frames) {
            return Vec::new();
        }
        let (start, id) = (Tick(start), clip.id);
        vec![Command::TrimClip {
            id,
            start,
            source_offset: offset,
            source_frames: frames,
        }]
    }
}
