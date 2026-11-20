use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use purloom_core::{ClipId, LauncherSlot, MeterMap, RateMap, Tick, TrackId};

use crate::plan::{EventTable, PlanClip};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherAction {
    Clip { slot: LauncherSlot, clip: ClipId },
    Scene(u32),
    Stop(TrackId),
    ReturnToArranger(TrackId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchTiming {
    Immediate,
    NextBar,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LauncherSource {
    #[default]
    Arranger,
    Clip(u32),
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LauncherState {
    pub source: LauncherSource,
    pub queued: Option<LauncherSource>,
}

#[derive(Debug, Default)]
pub struct LauncherReport {
    source: AtomicU64,
    queued: AtomicU64,
}

fn encode(source: LauncherSource) -> u64 {
    match source {
        LauncherSource::Arranger => 1,
        LauncherSource::Stopped => 2,
        LauncherSource::Clip(scene) => 3 + u64::from(scene),
    }
}

fn decode(value: u64) -> Option<LauncherSource> {
    match value {
        0 => None,
        1 => Some(LauncherSource::Arranger),
        2 => Some(LauncherSource::Stopped),
        scene => Some(LauncherSource::Clip((scene - 3) as u32)),
    }
}

impl LauncherReport {
    pub fn state(&self) -> LauncherState {
        LauncherState {
            source: decode(self.source.load(Ordering::Relaxed)).unwrap_or_default(),
            queued: decode(self.queued.load(Ordering::Relaxed)),
        }
    }
}

#[derive(Debug)]
pub(crate) struct LaunchGrid {
    pub(crate) rate: RateMap,
    pub(crate) meter: MeterMap,
}

impl LaunchGrid {
    pub(crate) fn next_bar(&self, position: i64) -> i64 {
        let tick = self.rate.tick_at(position);
        let entries = self.meter.entries();
        let next = entries.partition_point(|entry| entry.0 <= tick).max(1);
        let (anchor, meter) = entries[next - 1];
        let bar = meter.bar().0;
        let bars = tick
            .0
            .saturating_sub(anchor.0)
            .div_euclid(bar)
            .saturating_add(1);
        let boundary = anchor.0.saturating_add(bars.saturating_mul(bar));
        let boundary = entries
            .get(next)
            .map_or(boundary, |entry| entry.0 .0.min(boundary));
        self.rate.frame_at(Tick(boundary))
    }
}

pub(crate) enum Content {
    Audio(PlanClip),
    Notes(EventTable),
    Silent,
}

pub(crate) struct CompiledSlot {
    pub(crate) id: ClipId,
    pub(crate) scene: u32,
    pub(crate) length: i64,
    pub(crate) content: Content,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Source {
    #[default]
    Arranger,
    Clip {
        scene: u32,
        clip: ClipId,
    },
    Stopped,
}

impl From<Source> for LauncherSource {
    fn from(source: Source) -> Self {
        match source {
            Source::Arranger => Self::Arranger,
            Source::Stopped => Self::Stopped,
            Source::Clip { scene, .. } => Self::Clip(scene),
        }
    }
}

#[derive(Clone, Copy)]
struct Pending {
    at: i64,
    source: Source,
}

#[derive(Default)]
pub(crate) struct Launcher {
    slots: Box<[CompiledSlot]>,
    report: Option<Arc<LauncherReport>>,
    source: Source,
    pending: Option<Pending>,
    started: i64,
    active: Option<usize>,
    clock_offset: Option<i64>,
}

impl Launcher {
    pub(crate) fn new(slots: Vec<CompiledSlot>) -> Self {
        Self {
            slots: slots.into_boxed_slice(),
            report: Some(Arc::new(LauncherReport::default())),
            ..Self::default()
        }
    }

    pub(crate) fn report(&self) -> Option<&Arc<LauncherReport>> {
        self.report.as_ref()
    }

    fn slot_index(&self, scene: u32) -> Option<usize> {
        self.slots
            .binary_search_by_key(&scene, |slot| slot.scene)
            .ok()
    }

    fn index(&self, source: Source) -> Option<usize> {
        let Source::Clip { scene, clip } = source else {
            return None;
        };
        self.slot_index(scene)
            .filter(|&index| self.slots[index].id == clip)
    }

    pub(crate) fn target(&self, track: u64, action: LauncherAction) -> Option<Source> {
        match action {
            LauncherAction::Clip { slot, clip } if slot.track.0 == track => {
                let source = Source::Clip {
                    scene: slot.scene,
                    clip,
                };
                self.index(source).map(|_| source)
            }
            LauncherAction::Scene(scene) => Some(self.slot_index(scene).map_or(
                Source::Stopped,
                |index| Source::Clip {
                    scene,
                    clip: self.slots[index].id,
                },
            )),
            LauncherAction::Stop(id) if id.0 == track => Some(Source::Stopped),
            LauncherAction::ReturnToArranger(id) if id.0 == track => Some(Source::Arranger),
            _ => None,
        }
    }

    pub(crate) fn schedule(&mut self, at: i64, source: Source) {
        self.pending = Some(Pending { at, source });
        self.publish();
    }

    pub(crate) fn reset(&mut self, frame: i64) {
        self.pending = None;
        self.started = frame;
        self.publish();
    }

    pub(crate) fn boundary(
        &mut self,
        (frame, rendered, grid): (i64, i64, i64),
        playing: bool,
    ) -> bool {
        if let Some(pending) = self.pending.filter(|pending| pending.at <= frame) {
            self.pending = None;
            self.active = self.index(pending.source);
            self.source = pending.source;
            self.started = frame;
            if self.source != Source::Arranger {
                self.clock_offset
                    .get_or_insert(grid.saturating_sub(rendered));
            }
            self.publish();
            return true;
        }
        playing
            && self.current().is_some_and(|clip| {
                matches!(clip.content, Content::Notes(_))
                    && frame > self.started
                    && self.position(frame, clip) == 0
            })
    }

    pub(crate) fn span(&self, frame: i64, limit: usize) -> usize {
        let mut span = limit as i64;
        if let Some(pending) = self.pending {
            span = span.min(pending.at.saturating_sub(frame));
        }
        if let Some(clip) = self
            .current()
            .filter(|clip| !matches!(clip.content, Content::Silent))
        {
            span = span.min(clip.length - self.position(frame, clip));
        }
        span.max(1) as usize
    }

    pub(crate) fn is_arranger(&self) -> bool {
        self.source == Source::Arranger
    }

    pub(crate) fn graph_frame(&self, rendered: i64) -> Option<i64> {
        self.clock_offset
            .map(|offset| rendered.saturating_add(offset))
    }

    pub(crate) fn current(&self) -> Option<&CompiledSlot> {
        self.active.and_then(|index| self.slots.get(index))
    }

    pub(crate) fn position(&self, frame: i64, clip: &CompiledSlot) -> i64 {
        frame.saturating_sub(self.started).rem_euclid(clip.length)
    }

    pub(crate) fn adopt(&mut self, old: &Self) {
        if self.report.is_none() {
            return;
        }
        self.source = old.source;
        self.started = old.started;
        self.clock_offset = old.clock_offset;
        self.active = self.index(self.source);
        if self.active.is_none() && matches!(self.source, Source::Clip { .. }) {
            self.source = Source::Stopped;
        }
        self.pending = old.pending.filter(|pending| {
            !matches!(pending.source, Source::Clip { .. }) || self.index(pending.source).is_some()
        });
        self.publish();
    }

    fn publish(&self) {
        if let Some(report) = &self.report {
            report
                .source
                .store(encode(self.source.into()), Ordering::Relaxed);
            let queued = self
                .pending
                .map_or(0, |pending| encode(pending.source.into()));
            report.queued.store(queued, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_core::{Meter, Tempo, TempoMap, PPQ};

    #[test]
    fn quantization_uses_meter_change_boundaries_and_the_engine_rate_map() {
        let changes = [(Tick(PPQ), Tempo::from_milli_bpm(90_000).unwrap())];
        let tempo = TempoMap::new(Tempo::DEFAULT, &changes).unwrap();
        let triple = Meter::new(3, 4).unwrap();
        let meter = MeterMap::new(&[(Tick::ZERO, Meter::COMMON), (Tick(2 * PPQ), triple)]).unwrap();
        let grid = LaunchGrid {
            rate: tempo.at_rate(44_100).unwrap(),
            meter,
        };
        let frame = |ticks| grid.rate.frame_at(Tick(ticks));
        assert_eq!(grid.next_bar(frame(PPQ) + 9), frame(2 * PPQ));
        assert_eq!(grid.next_bar(frame(2 * PPQ) - 1), frame(2 * PPQ));
        assert_eq!(grid.next_bar(frame(2 * PPQ)), frame(5 * PPQ));
        assert_eq!(grid.next_bar(frame(5 * PPQ) + 1), frame(8 * PPQ));
    }
}
