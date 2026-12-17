use std::collections::BTreeMap;
use std::sync::Arc;

use purloom_audio_io::{
    resampled_frames, AssetStore, ContentDigest, Pcm, StretchFailure, StretchMap,
};
use purloom_core::{Asset, Clip, RateMap, Tempo, TempoMap, Tick, TrackId, PPQ};

use super::time::source_slice;
use super::{DiagnosticKind, Placement};
use crate::plan::MAX_PLAN_FRAMES;

const MAX_SECONDS: u32 = 60;
const MIN_MILLISECONDS: u32 = 20;
const MAX_CHANGES: usize = 64;
pub(super) const MAX_PCM_BYTES: u64 = 48 << 20;
pub(super) const MAX_SAMPLE_COMPARISONS: u64 = 56_000_000;

pub(super) struct Stretch {
    pub(super) slice: Placement,
    pub(super) map: StretchMap,
}

impl Stretch {
    pub(super) fn plan(
        tempo: &TempoMap,
        view: &RateMap,
        clip: &Clip,
        asset: &Asset,
        length: Tick,
    ) -> Result<Self, DiagnosticKind> {
        let start = view.frame_at(clip.start);
        let end_tick = Tick(clip.start.0 + length.0);
        let end = view.frame_at(end_tick);
        if !(0..=MAX_PLAN_FRAMES).contains(&end) {
            return Err(DiagnosticKind::ClipOutOfRange);
        }
        let frames = (end - start) as u64;
        let rate = view.rate();
        if clip.source_frames > i64::from(asset.sample_rate) * i64::from(MAX_SECONDS) {
            return Err(StretchFailure::SourceTooLong.into());
        }
        if frames > u64::from(rate) * u64::from(MAX_SECONDS) {
            return Err(StretchFailure::TargetTooLong.into());
        }
        let available = resampled_frames(asset.frames as u64, asset.sample_rate, rate);
        let (pcm_start, source_frames) = source_slice(clip, rate, asset.sample_rate, available)
            .map_err(|kind| match kind {
                DiagnosticKind::ClipTooShort => DiagnosticKind::Stretch(StretchFailure::TooShort),
                kind => kind,
            })?;
        let minimum = (u64::from(rate) * u64::from(MIN_MILLISECONDS)).div_ceil(1_000);
        if frames == 0 {
            return Err(StretchFailure::TooShort.into());
        }
        let mut anchors = vec![(0, 0)];
        let mut previous = tempo.tempo_at(clip.start);
        check_ratio(clip, asset, length, previous)?;
        for (index, (tick, next)) in tempo.changes_between(clip.start, end_tick).enumerate() {
            if index >= MAX_CHANGES {
                return Err(StretchFailure::TempoChanges.into());
            }
            if next != previous {
                check_ratio(clip, asset, length, next)?;
                let frame = (view.frame_at(tick) - start) as usize;
                if frame > anchors.last().expect("the start anchor exists").0
                    && frame < frames as usize
                {
                    anchors.push((frame, (tick.0 - clip.start.0) as u64));
                }
                previous = next;
            }
        }
        anchors.push((frames as usize, length.0 as u64));
        let map = StretchMap::new(rate, pcm_start, source_frames, anchors.into_boxed_slice())
            .ok_or(DiagnosticKind::ClipOutOfRange)?;
        if frames.min(source_frames) < minimum && !map.is_identity() {
            return Err(StretchFailure::TooShort.into());
        }
        if !map.is_identity() {
            admit_cost(map.cost(asset.channels.min(2) as u8))?;
        }
        let slice = Placement {
            start,
            pcm_start,
            frames,
        };
        Ok(Self { slice, map })
    }
}

fn admit_cost((bytes, work): (u64, u64)) -> Result<(), StretchFailure> {
    if bytes > MAX_PCM_BYTES {
        return Err(StretchFailure::PcmBudget {
            needed: bytes,
            limit: MAX_PCM_BYTES,
        });
    }
    if work > MAX_SAMPLE_COMPARISONS {
        return Err(StretchFailure::WorkBudget {
            needed: work,
            limit: MAX_SAMPLE_COMPARISONS,
        });
    }
    Ok(())
}

fn check_ratio(
    clip: &Clip,
    asset: &Asset,
    length: Tick,
    tempo: Tempo,
) -> Result<(), StretchFailure> {
    let target = length.0 as u128 * 60_000 * u128::from(asset.sample_rate);
    let source = clip.source_frames as u128 * PPQ as u128 * u128::from(tempo.milli_bpm());
    if target * 2 < source || target > source * 2 {
        return Err(StretchFailure::Ratio);
    }
    Ok(())
}

type Key<'a> = (&'a str, StretchMap);

type Reservation = (Option<TrackId>, (u64, u64));

#[derive(Default)]
struct Pending<'a> {
    owners: BTreeMap<Key<'a>, Reservation>,
    groups: BTreeMap<Option<TrackId>, (u64, u64)>,
    bytes: u64,
    work: u64,
}

impl Pending<'_> {
    fn release(&mut self, group: Option<TrackId>, (bytes, work): (u64, u64)) {
        if let Some(cost) = self.groups.get_mut(&group) {
            cost.0 -= bytes;
            cost.1 -= work;
            self.bytes -= bytes;
            self.work -= work;
        }
    }
}

#[derive(Default)]
pub(super) struct StretchPass<'a> {
    pub(super) bytes: u64,
    pub(super) work: u64,
    pub(super) warps: BTreeMap<(usize, ContentDigest), Arc<Pcm>>,
    pub(super) prefixes:
        Option<BTreeMap<(usize, ContentDigest), super::launcher_warp::SharedPrefix>>,
    pending: Pending<'a>,
    ready: BTreeMap<Key<'a>, Result<Arc<Pcm>, StretchFailure>>,
}

impl<'a> StretchPass<'a> {
    pub(super) fn reserve(
        &mut self,
        group: Option<TrackId>,
        asset: &'a Asset,
        channels: u8,
        map: StretchMap,
    ) {
        let cost = map.cost(channels);
        let pending = &mut self.pending;
        if let Some((old, held)) = pending
            .owners
            .insert((asset.content_hash.as_str(), map), (group, cost))
        {
            pending.release(old, held);
        }
        let total = pending.groups.entry(group).or_default();
        total.0 += cost.0;
        total.1 += cost.1;
        pending.bytes += cost.0;
        pending.work += cost.1;
    }
    pub(super) fn finish_track(&mut self, id: TrackId) {
        if let Some((bytes, work)) = self.pending.groups.remove(&Some(id)) {
            self.pending.bytes -= bytes;
            self.pending.work -= work;
        }
    }
    /// Only take rendering sees the forecast; ordinary clips retain their original admission order.
    pub(super) fn with_headroom<T>(&mut self, prepare: impl FnOnce(&mut Self) -> T) -> T {
        let bytes = self
            .pending
            .bytes
            .min(MAX_PCM_BYTES.saturating_sub(self.bytes));
        let work = self
            .pending
            .work
            .min(MAX_SAMPLE_COMPARISONS.saturating_sub(self.work));
        self.bytes += bytes;
        self.work += work;
        let result = prepare(self);
        self.bytes -= bytes;
        self.work -= work;
        result
    }

    fn charge(&mut self, (bytes, work): (u64, u64)) -> Result<(), StretchFailure> {
        let needed = self.bytes.saturating_add(bytes);
        let comparisons = self.work.saturating_add(work);
        admit_cost((needed, comparisons))?;
        self.bytes = needed;
        self.work = comparisons;
        Ok(())
    }

    pub(super) fn audio(
        &mut self,
        store: &AssetStore,
        asset: &'a Asset,
        source: &Arc<Pcm>,
        map: StretchMap,
    ) -> Result<Arc<Pcm>, StretchFailure> {
        let key = (asset.content_hash.as_str(), map);
        if let Some(result) = self.ready.get(&key) {
            return result.clone();
        }
        let cost = key.1.cost(source.channels);
        if let Some((group, held)) = self.pending.owners.remove(&key) {
            self.pending.release(group, held);
        }
        self.charge(cost)?;
        let result = store.stretched_pcm(source, &key.1);
        self.ready.insert(key, result.clone());
        result
    }
}

impl From<StretchFailure> for DiagnosticKind {
    fn from(failure: StretchFailure) -> Self {
        Self::Stretch(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_budget_refuses_before_rendering_or_caching_a_variant() {
        let mut project = purloom_core::Project::new();
        let id = project
            .add_asset("take.wav", "a".repeat(64), 2, 48_000, 2_000)
            .unwrap();
        let asset = &project.assets()[&id];
        let source = Arc::new(Pcm::new(2, Box::new([])).unwrap());
        let store = AssetStore::new(Default::default(), 1024);
        let map = StretchMap::new(48_000, 0, 1_600, Box::new([(0, 0), (2_000, 80)])).unwrap();
        let (bytes, work) = map.cost(2);
        let mut pass = StretchPass {
            bytes: MAX_PCM_BYTES - bytes + 1,
            ..StretchPass::default()
        };
        assert_eq!(
            pass.audio(&store, asset, &source, map.clone()),
            Err(StretchFailure::PcmBudget {
                needed: MAX_PCM_BYTES + 1,
                limit: MAX_PCM_BYTES
            })
        );
        assert!(pass.ready.is_empty());
        let mut pass = StretchPass {
            work: MAX_SAMPLE_COMPARISONS - work + 1,
            ..StretchPass::default()
        };
        assert_eq!(
            pass.audio(&store, asset, &source, map),
            Err(StretchFailure::WorkBudget {
                needed: MAX_SAMPLE_COMPARISONS + 1,
                limit: MAX_SAMPLE_COMPARISONS
            })
        );
        assert!(pass.ready.is_empty());
    }
}
