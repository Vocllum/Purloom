use crate::arranger::{ArrangerLayout, SmartClipZone};
use crate::snapshot::{ClipVm, StudioViewModel, V2Action, AUDIO_EDGE_STALE_NOTICE};
use purloom_core::Clip;
use purloom_gfx::{Color, HighFreqOverlay, Rect};

#[derive(Clone, Copy, Debug)]
pub(super) struct AudioEdge {
    source: Clip,
    scope: (u64, u64),
    edit_block: Option<&'static str>,
    left: bool,
    start: i64,
    end: i64,
    min: f64,
    max: f64,
    tick: i64,
}

impl AudioEdge {
    pub(super) fn new(clip: &ClipVm, zone: SmartClipZone, scope: (u64, u64)) -> Option<Self> {
        let left = match zone {
            SmartClipZone::TrimLeft => true,
            SmartClipZone::TrimRight => false,
            _ => return None,
        };
        let trim = clip.audio_trim.as_ref()?;
        let start = trim.source.start.0;
        let end = start.saturating_add((clip.length_ticks.round() as i64).max(1));
        let (earliest, latest) = trim.limits(end);
        let (min, max, tick) = if left {
            (earliest, end - 1, start)
        } else {
            (start + 1, latest, end)
        };
        Some(Self {
            source: trim.source,
            scope,
            edit_block: trim.edge_issue(left),
            left,
            start,
            end,
            min: min as f64,
            max: max as f64,
            tick,
        })
    }

    pub(super) fn tick(self) -> f64 {
        self.tick as f64
    }

    pub(super) fn inside(&self, at: f64) -> bool {
        at > self.min && at < self.max && at.round() as i64 != self.origin()
    }

    pub(super) fn problem(self, vm: &StudioViewModel) -> Option<&'static str> {
        let same_source = vm.clips.iter().any(|clip| {
            clip.id == self.source.id.0
                && clip
                    .audio_trim
                    .as_ref()
                    .is_some_and(|trim| trim.source == self.source)
        });
        if self.scope != vm.audio_edge_scope || !same_source {
            return Some(AUDIO_EDGE_STALE_NOTICE);
        }
        self.edit_block
    }

    pub(super) fn update(&mut self, vm: &StudioViewModel, at: f64) -> String {
        self.tick = at.clamp(self.min, self.max).round() as i64;
        if let Some(problem) = self.problem(vm) {
            return format!("片段 › {problem}");
        }
        let (s, e) = if self.left {
            (self.tick, self.end)
        } else {
            (self.start, self.tick)
        };
        let label = match (self.left, self.tick < self.start || self.tick > self.end) {
            (true, false) => "裁剪开头",
            (false, false) => "裁剪结尾",
            (true, true) => "展开开头",
            (false, true) => "展开结尾",
        };
        format!(
            "片段 › {label}  {} · 保留 {} · Shift 精调 · Esc 取消",
            vm.musical_position(self.tick as f64),
            vm.timecode_between(s as f64, e as f64)
        )
    }

    pub(super) fn action(self) -> Option<V2Action> {
        (self.tick != self.origin()).then_some(V2Action::TrimAudioEdge {
            source: self.source,
            scope: self.scope,
            left: self.left,
            at_tick: self.tick,
        })
    }

    fn origin(&self) -> i64 {
        if self.left {
            self.start
        } else {
            self.end
        }
    }

    pub(super) fn paint(
        self,
        layout: &ArrangerLayout,
        overlay: &mut HighFreqOverlay,
        accent: Color,
    ) {
        let Some((_, r)) = layout
            .clip_rects
            .iter()
            .find(|(id, _)| *id == self.source.id.0)
        else {
            return;
        };
        let x = layout.viewport.tick_to_x(self.tick as f64);
        let from = layout.viewport.tick_to_x(self.origin() as f64);
        let changed = Rect::new(x.min(from), r.y, (x - from).abs(), r.height);
        let removed = if self.left {
            self.tick > self.start
        } else {
            self.tick < self.end
        };
        let fill = if removed {
            Color::rgb(0x15, 0x19, 0x1d).with_alpha(0.58)
        } else {
            accent.with_alpha(0.42)
        };
        overlay.push_highlight(changed.intersect(layout.timeline_rect), 1., fill);
        let edge = Rect::new(x - 1., r.y, 2., r.height);
        overlay.push_highlight(
            edge.intersect(layout.timeline_rect),
            0.,
            accent.with_alpha(1.),
        );
    }
}
