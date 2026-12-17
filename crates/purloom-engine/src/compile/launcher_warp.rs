use std::cell::Cell;
use std::sync::Arc;

use purloom_audio_io::{AssetStore, ContentDigest, Pcm, StretchFailure, WarpAlgorithm, WarpSource};
use purloom_core::{Clip, LauncherClip, Project, RateMap, TrackId, WarpStretchMode};

use super::sources::{Sources, WarpTiming};
use super::stretch::{StretchPass, MAX_PCM_BYTES, MAX_SAMPLE_COMPARISONS};
use super::{place_clip, Budget, ClipFades, Diagnostic, DiagnosticKind, Subject};
use crate::graph::GraphDiag;
use crate::launcher::{Content, Launcher};
use crate::plan::PlanClip;
use crate::warp_player::{ClipWarpSource, DEFAULT_WARP_CROSSFADE_FRAMES};

pub(super) fn rejection(
    project: &Project,
    view: &RateMap,
    clip: &Clip,
) -> Option<(i64, DiagnosticKind)> {
    if project.clip_warp_spec(clip.id)?.mode == WarpStretchMode::Off {
        return None;
    }
    let slice = match super::sources::take_placement(project, view, clip) {
        Ok(v) => v,
        Err(kind) => return Some((1, kind)),
    };
    pcm_failure(slice.frames).map(|kind| (slice.frames as i64, kind))
}

pub(super) fn pcm_failure(frames: u64) -> Option<DiagnosticKind> {
    let needed = frames.saturating_mul(8);
    (needed > MAX_PCM_BYTES).then(|| {
        StretchFailure::PcmBudget {
            needed,
            limit: MAX_PCM_BYTES,
        }
        .into()
    })
}

/// Reserve mixer, click and cue delays with all sources present before spending PCM bytes.
pub(super) fn finish_track(
    sources: &mut Sources<'_>,
    budget: &mut Budget,
    edges: ClipFades,
    view: &RateMap,
    track: TrackId,
    launcher: &mut Launcher,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for ((_, source), slot) in sources
        .project
        .launcher_on_track(track)
        .zip(launcher.slots_mut())
    {
        let (LauncherClip::Audio(clip), Content::Audio(audio)) = (source, &mut slot.content) else {
            continue;
        };
        if sources
            .project
            .clip_warp_spec(clip.id)
            .is_none_or(|spec| spec.mode == WarpStretchMode::Off)
        {
            continue;
        }
        let result = sources
            .project
            .assets()
            .get(&clip.asset)
            .ok_or(DiagnosticKind::ClipOutOfRange)
            .and_then(|asset| {
                place_clip(view, clip, asset.sample_rate, audio.pcm.available_frames())
            })
            .and_then(|slice| {
                WarpTiming::new(sources.project, view, clip, slice)
                    .ok_or(DiagnosticKind::ClipOutOfRange)
            })
            .and_then(|timing| {
                sources
                    .stretches
                    .prepare_warp(Some(budget), sources.store, audio, timing)
            });
        if let Err(kind) = result {
            slot.content = Content::Silent;
            diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
        } else {
            let fallback = edges.for_edges(view.rate(), audio.frames, |at| {
                super::needs_edge_fade(&audio.pcm, at)
            });
            let mix = sources
                .project
                .clip_mix_props(clip.id)
                .copied()
                .unwrap_or_default()
                .sanitized();
            super::sources::apply_fades(view, clip, audio, mix, fallback);
        }
    }
}

impl StretchPass<'_> {
    pub(super) fn fit_handles(
        &self,
        clip: &mut PlanClip,
        timing: &WarpTiming,
        minimum: u64,
    ) -> bool {
        let available = MAX_PCM_BYTES.saturating_sub(self.bytes) / 8;
        if minimum >= clip.frames || clip.frames <= available {
            return false;
        }
        let key = (Arc::as_ptr(&clip.pcm) as usize, render_key(clip, timing));
        if self.warps.contains_key(&key) {
            return false;
        }
        clip.frames = available.max(minimum);
        true
    }
    pub(super) fn prepare_warp(
        &mut self,
        graph: Option<&mut Budget>,
        store: &AssetStore,
        clip: &mut PlanClip,
        timing: WarpTiming,
    ) -> Result<(), DiagnosticKind> {
        let signature = render_key(clip, &timing);
        let key = (Arc::as_ptr(&clip.pcm) as usize, signature);
        let pcm = if let Some(pcm) = self.warps.get(&key) {
            Arc::clone(pcm)
        } else {
            let bytes = clip.frames.saturating_mul(8);
            let needed = self.bytes.saturating_add(bytes);
            if needed > MAX_PCM_BYTES {
                return Err(StretchFailure::PcmBudget {
                    needed,
                    limit: MAX_PCM_BYTES,
                }
                .into());
            }
            let mut reserved = graph.as_deref().cloned();
            if let Some(budget) = reserved.as_mut() {
                budget
                    .admit_bytes(bytes)
                    .map_err(|_| DiagnosticKind::Graph(GraphDiag::TooLarge("launcher warp")))?;
            }
            if self.work >= MAX_SAMPLE_COMPARISONS
                && matches!(
                    timing.algorithm,
                    WarpAlgorithm::Beats | WarpAlgorithm::Monophonic | WarpAlgorithm::Polyphonic
                )
            {
                return Err(StretchFailure::WorkBudget {
                    needed: self.work + 1,
                    limit: MAX_SAMPLE_COMPARISONS,
                }
                .into());
            }
            let work = Cell::new(self.work);
            let result = store.launcher_warp_pcm(&clip.pcm, signature, clip.frames, || {
                render(clip, timing, &work)
            });
            let (pcm, cost) = match result {
                Ok(value) => value,
                Err(e) => {
                    self.work = work.get().min(MAX_SAMPLE_COMPARISONS);
                    return Err(e.into());
                }
            };
            let total = self.work.saturating_add(cost);
            self.work = total.min(MAX_SAMPLE_COMPARISONS);
            admit_work(total)?;
            self.warps.insert(key, Arc::clone(&pcm));
            self.bytes = needed;
            if let (Some(graph), Some(available)) = (graph, reserved) {
                *graph = available;
            }
            pcm
        };
        clip.pcm = pcm;
        clip.pcm_start = 0;
        clip.reverse = false;
        clip.pitch_semitones = 0.0;
        clip.loop_frames = None;
        Ok(())
    }
}

fn render_key(clip: &PlanClip, timing: &WarpTiming) -> ContentDigest {
    let map = &timing.map;
    let mut bytes = Vec::with_capacity(64 + map.anchors().len() * 16);
    bytes.extend_from_slice(&clip.pcm_start.to_le_bytes());
    bytes.extend_from_slice(&clip.frames.to_le_bytes());
    bytes.extend_from_slice(&clip.loop_frames.unwrap_or_default().to_le_bytes());
    bytes.extend_from_slice(&clip.pitch_semitones.to_le_bytes());
    bytes.push(u8::from(clip.reverse));
    bytes.push(timing.algorithm as u8);
    bytes.extend_from_slice(&timing.playback_bpm.to_le_bytes());
    bytes.extend_from_slice(&map.sample_rate().to_le_bytes());
    bytes.extend_from_slice(&map.source_frames().to_le_bytes());
    bytes.extend_from_slice(&map.nominal_bpm().to_le_bytes());
    for anchor in map.anchors() {
        bytes.extend_from_slice(&anchor.source_frame.to_le_bytes());
        bytes.extend_from_slice(&anchor.beat.to_le_bytes());
    }
    ContentDigest::from_bytes(&bytes)
}

struct Metered<'a> {
    source: ClipWarpSource,
    work: &'a Cell<u64>,
}

impl WarpSource for Metered<'_> {
    fn channels(&self) -> u8 {
        self.source.channels()
    }
    fn total_frames(&self) -> u64 {
        self.source.total_frames()
    }
    fn frame_stereo(&self, frame: u64) -> (f32, f32) {
        self.source.frame_stereo(frame)
    }
    fn read_stereo_range(&self, start: u64, left: &mut [f32], right: &mut [f32]) {
        self.source.read_stereo_range(start, left, right);
    }
    fn account_analysis(&self, cost: u64) {
        self.work.set(self.work.get().saturating_add(cost));
    }
}

fn admit_work(needed: u64) -> Result<(), StretchFailure> {
    if needed > MAX_SAMPLE_COMPARISONS {
        return Err(StretchFailure::WorkBudget {
            needed,
            limit: MAX_SAMPLE_COMPARISONS,
        });
    }
    Ok(())
}

/// Once the outgoing tail is independent of the last played sample, each wrap forgets
/// one more period of the original crossfade. Preserve the cold prefix verbatim.
fn prefix(frames: usize, period: usize, total: u64) -> usize {
    let fade = DEFAULT_WARP_CROSSFADE_FRAMES;
    if period == 0 || (frames as u64) > total || total < (period as u64).saturating_add(fade as u64)
    {
        return frames;
    }
    period.saturating_mul(fade.div_ceil(period) + 2).min(frames)
}

fn render(
    clip: &PlanClip,
    timing: WarpTiming,
    work: &Cell<u64>,
) -> Result<(Pcm, u64), StretchFailure> {
    let frames = usize::try_from(clip.frames).map_err(|_| StretchFailure::Allocation)?;
    let samples = frames.checked_mul(2).ok_or(StretchFailure::Allocation)?;
    let mut data = Vec::new();
    data.try_reserve_exact(samples)
        .map_err(|_| StretchFailure::Allocation)?;
    data.resize(samples, 0.);
    let used = work.get();
    let mut player = timing.player_with(clip, |source| Metered { source, work });
    let period = clip.loop_frames.unwrap_or(0) as usize;
    let first = prefix(frames, period, player.total_timeline_frames());
    for chunk in data[..2 * first].chunks_mut(128) {
        let rendered = player.render_interleaved(chunk);
        admit_work(work.get())?;
        if rendered != chunk.len() / 2 || player.sanitized_samples() != 0 {
            return Err(StretchFailure::InvalidPcm);
        }
    }
    if first < frames {
        let base = 2 * (first - period);
        let mut written = 2 * first;
        while written < samples {
            let n = (samples - written).min(written - base);
            data.copy_within(base..base + n, written);
            written += n;
        }
    }
    let pcm = Pcm::new(2, data.into_boxed_slice()).ok_or(StretchFailure::InvalidPcm)?;
    Ok((pcm, work.get() - used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_PLAN_BYTES;
    use purloom_audio_io::WarpMap;
    use purloom_core::ClipMixProps;

    fn small() -> PlanClip {
        let seq = (0..4800)
            .map(|i| (((i * 5) % 67) as f32 - 30.) / 80.)
            .collect();
        PlanClip {
            pcm: Arc::new(Pcm::new(1, seq).unwrap()),
            start: 0,
            pcm_start: 0,
            frames: 4800,
            fade_in: 0,
            fade_out: 0,
            gain: 1.,
            fade_in_curve: ClipMixProps::default().fade_in_curve,
            fade_out_curve: ClipMixProps::default().fade_out_curve,
            reverse: false,
            loop_frames: None,
            pitch_semitones: 0.,
        }
    }

    fn timing(algorithm: WarpAlgorithm) -> WarpTiming {
        WarpTiming {
            map: WarpMap::new(48_000, 4800, 120.).unwrap(),
            algorithm,
            playback_bpm: 120.,
            resize: false,
        }
    }

    #[test]
    fn repeated_warp_reuses_only_a_fully_warmed_period() {
        use WarpAlgorithm::*;
        let fixture = small();
        assert_eq!(prefix(137, 1, 1), 137);
        assert_eq!(prefix(137, 1, 137), 130);
        for mode in [RePitch, Beats, Monophonic, Polyphonic, Texture] {
            let mut clip = small();
            clip.pcm = Arc::clone(&fixture.pcm);
            clip.reverse = true;
            clip.pitch_semitones = 2.;
            for len in [25, 127, 792] {
                clip.loop_frames = Some(len);
                let mut reference = timing(mode).player(&clip);
                let mut data = vec![0.; 9600];
                assert_eq!(reference.render_interleaved(&mut data), 4800);
                let (actual, _) = render(&clip, timing(mode), &Cell::new(0)).unwrap();
                assert!(
                    actual
                        .samples
                        .iter()
                        .zip(&data)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{mode:?} loop {len}"
                );
            }
        }
    }

    #[test]
    fn duplicate_live_warps_charge_the_graph_once_and_cannot_bypass_it_on_a_warm_hit() {
        let store = AssetStore::new(Default::default(), 1024);
        let origin = small();
        let clone_source = || {
            let mut clip = small();
            clip.pcm = Arc::clone(&origin.pcm);
            clip
        };
        let cost = origin.frames * 8;
        let mut first = StretchPass::default();
        let mut budget = Budget::remaining(MAX_PLAN_BYTES - cost);
        let mut a = clone_source();
        first
            .prepare_warp(
                Some(&mut budget),
                &store,
                &mut a,
                timing(WarpAlgorithm::RePitch),
            )
            .unwrap();
        let mut b = clone_source();
        first
            .prepare_warp(
                Some(&mut budget),
                &store,
                &mut b,
                timing(WarpAlgorithm::RePitch),
            )
            .unwrap();
        assert_eq!(first.bytes, cost);
        assert!(Arc::ptr_eq(&a.pcm, &b.pcm));
        let mut third = clone_source();
        third.reverse = true;
        assert!(matches!(
            first.prepare_warp(
                Some(&mut budget),
                &store,
                &mut third,
                timing(WarpAlgorithm::RePitch)
            ),
            Err(DiagnosticKind::Graph(_))
        ));
        assert!(Arc::ptr_eq(&third.pcm, &origin.pcm));
        let mut clipped = StretchPass::default();
        let mut budget = Budget::remaining(MAX_PLAN_BYTES - cost + 1);
        assert!(matches!(
            clipped.prepare_warp(
                Some(&mut budget),
                &store,
                &mut clone_source(),
                timing(WarpAlgorithm::RePitch)
            ),
            Err(DiagnosticKind::Graph(_))
        ));
    }

    #[test]
    fn shared_pcm_and_analysis_ceilings_apply_to_warm_and_cold_variants() {
        let store = AssetStore::new(Default::default(), 1024);
        let origin = small();
        let copy = || {
            let mut clip = small();
            clip.pcm = Arc::clone(&origin.pcm);
            clip
        };
        let mut budget = Budget::new();
        let start = |bytes, work| {
            let mut state = StretchPass::default();
            state.bytes = bytes;
            state.work = work;
            state
        };
        let bytes = MAX_PCM_BYTES - origin.frames * 8 + 1;
        assert!(matches!(
            start(bytes, 0).prepare_warp(
                Some(&mut budget),
                &store,
                &mut copy(),
                timing(WarpAlgorithm::Beats)
            ),
            Err(DiagnosticKind::Stretch(StretchFailure::PcmBudget { .. }))
        ));
        let mut pass = start(0, MAX_SAMPLE_COMPARISONS - 1);
        let mut silent = copy();
        assert!(matches!(
            pass.prepare_warp(
                Some(&mut budget),
                &store,
                &mut silent,
                timing(WarpAlgorithm::Beats)
            ),
            Err(DiagnosticKind::Stretch(StretchFailure::WorkBudget { .. }))
        ));
        assert!(Arc::ptr_eq(&silent.pcm, &origin.pcm));
        assert_eq!(pass.bytes, 0);
        assert_eq!(pass.work, MAX_SAMPLE_COMPARISONS);
        for algo in [
            WarpAlgorithm::Monophonic,
            WarpAlgorithm::Beats,
            WarpAlgorithm::Polyphonic,
        ] {
            assert_eq!(
                pass.prepare_warp(Some(&mut budget), &store, &mut copy(), timing(algo)),
                Err(DiagnosticKind::Stretch(StretchFailure::WorkBudget {
                    needed: MAX_SAMPLE_COMPARISONS + 1,
                    limit: MAX_SAMPLE_COMPARISONS
                }))
            );
        }
        let mut good = copy();
        let mut pass = start(0, 0);
        pass.prepare_warp(
            Some(&mut budget),
            &store,
            &mut good,
            timing(WarpAlgorithm::Beats),
        )
        .unwrap();
        assert!(pass.work > 0);
        let used = MAX_SAMPLE_COMPARISONS - pass.work;
        let mut exact = start(0, used);
        let mut same = copy();
        exact
            .prepare_warp(
                Some(&mut budget),
                &store,
                &mut same,
                timing(WarpAlgorithm::Beats),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&good.pcm, &same.pcm));
        assert_eq!(exact.work, MAX_SAMPLE_COMPARISONS);
        assert!(matches!(
            start(0, used + 1).prepare_warp(
                Some(&mut budget),
                &store,
                &mut copy(),
                timing(WarpAlgorithm::Beats)
            ),
            Err(DiagnosticKind::Stretch(StretchFailure::WorkBudget { .. }))
        ));
    }
}
