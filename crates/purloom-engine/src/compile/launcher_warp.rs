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
pub(super) fn finish_track<'a>(
    sources: &mut Sources<'a>,
    budget: &mut Budget,
    edges: ClipFades,
    view: &RateMap,
    track: TrackId,
    launcher: &mut Launcher,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(usize, &'a Clip)> {
    let mut deferred = Vec::new();
    for (index, ((_, source), slot)) in sources
        .project
        .launcher_on_track(track)
        .zip(launcher.slots_mut())
        .enumerate()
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
        let result = match slot_timing(sources.project, view, clip, &audio.clip) {
            Ok(timing) if sources.stretches.defer_for_prefix(&audio.clip, &timing) => {
                deferred.push((index, clip));
                continue;
            }
            Ok(timing) => {
                sources
                    .stretches
                    .prepare_warp(Some(budget), sources.store, &mut audio.clip, timing)
            }
            Err(kind) => Err(kind),
        };
        finalize_slot(
            sources.project,
            edges,
            view,
            clip,
            slot,
            result,
            diagnostics,
        );
    }
    deferred
}

pub(super) fn finish_tail(
    sources: &mut Sources<'_>,
    budget: &mut Budget,
    edges: ClipFades,
    view: &RateMap,
    clip: &Clip,
    slot: &mut crate::launcher::CompiledSlot,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Content::Audio(audio) = &mut slot.content else {
        return;
    };
    let result = slot_timing(sources.project, view, clip, &audio.clip).and_then(|timing| {
        sources
            .stretches
            .prepare_slot_tail(budget, sources.store, audio, timing)
    });
    finalize_slot(
        sources.project,
        edges,
        view,
        clip,
        slot,
        result,
        diagnostics,
    );
}

fn slot_timing(
    project: &Project,
    view: &RateMap,
    clip: &Clip,
    audio: &PlanClip,
) -> Result<WarpTiming, DiagnosticKind> {
    let asset = project
        .assets()
        .get(&clip.asset)
        .ok_or(DiagnosticKind::ClipOutOfRange)?;
    let slice = place_clip(view, clip, asset.sample_rate, audio.pcm.available_frames())?;
    WarpTiming::new(project, view, clip, slice).ok_or(DiagnosticKind::ClipOutOfRange)
}

fn finalize_slot(
    project: &Project,
    edges: ClipFades,
    view: &RateMap,
    clip: &Clip,
    slot: &mut crate::launcher::CompiledSlot,
    result: Result<(), DiagnosticKind>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Err(kind) = result {
        slot.content = Content::Silent;
        diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
    } else if let Content::Audio(audio) = &mut slot.content {
        let fallback = edges.for_edges(view.rate(), audio.clip.frames, |at| {
            let head = &audio.clip.pcm;
            let split = head.available_frames();
            match audio.tail.as_deref() {
                Some(tail) if at >= split => super::needs_edge_fade(tail, at - split),
                _ => super::needs_edge_fade(head, at),
            }
        });
        let mix = project
            .clip_mix_props(clip.id)
            .copied()
            .unwrap_or_default()
            .sanitized();
        super::sources::apply_fades(view, clip, &mut audio.clip, mix, fallback);
    }
}

pub(super) struct SharedPrefix {
    head: Arc<Pcm>,
    tail: Option<Arc<Pcm>>,
}

fn independent_suffix(clip: &PlanClip, timing: &WarpTiming) -> bool {
    timing.algorithm == WarpAlgorithm::RePitch
        && clip.loop_frames.is_none()
        && clip.pitch_semitones == 0.0
}

fn source_key(clip: &PlanClip, timing: &WarpTiming, frames: u64) -> (usize, ContentDigest) {
    (
        Arc::as_ptr(&clip.pcm) as usize,
        render_key_for_frames(clip, timing, frames),
    )
}

/// Decide whether an excluded Warp neighbor could keep a seam without opening its media.
pub(super) fn admits_omitted(
    sources: &Sources<'_>,
    view: &RateMap,
    id: purloom_core::ClipId,
    frames: u64,
    minimum: u64,
    fades: ClipFades,
) -> bool {
    let pass = &sources.stretches;
    if pass.bytes.saturating_add(minimum.saturating_mul(8)) <= MAX_PCM_BYTES {
        return true;
    }
    if pass.warps.is_empty() {
        return false;
    }
    let Some(window) = sources.take_context else {
        return false;
    };
    let Some(clip) = window.timing.clips().get(&id) else {
        return false;
    };
    let mut context = Sources::new(window.timing, sources.store, view.rate());
    let Some((audio, Some(timing))) = context.plan_audio(view, clip, &mut Vec::new(), fades) else {
        return false;
    };
    let shared = |n| pass.warps.contains_key(&source_key(&audio, &timing, n));
    shared(frames) || (minimum != frames && shared(minimum))
}

impl StretchPass<'_> {
    fn defer_for_prefix(&self, clip: &PlanClip, timing: &WarpTiming) -> bool {
        independent_suffix(clip, timing)
            && self.bytes.saturating_add(clip.frames.saturating_mul(8)) > MAX_PCM_BYTES
            && !self
                .warps
                .contains_key(&source_key(clip, timing, clip.frames))
            && self
                .prefixes
                .as_ref()
                .and_then(|p| p.get(&source_key(clip, timing, 0)))
                .is_some_and(|prefix| {
                    let from = prefix.head.available_frames();
                    from != 0 && from < clip.frames
                })
    }

    fn prepare_slot_tail(
        &mut self,
        graph: &mut Budget,
        store: &AssetStore,
        audio: &mut crate::launcher::SlotAudio,
        timing: WarpTiming,
    ) -> Result<(), DiagnosticKind> {
        let clip = &mut audio.clip;
        let key = source_key(clip, &timing, 0);
        let Some(prefix) = self.prefixes.as_mut().and_then(|p| p.get_mut(&key)) else {
            return self.prepare_warp(Some(graph), store, clip, timing);
        };
        let from = prefix.head.available_frames();
        if !independent_suffix(clip, &timing) || from == 0 || from >= clip.frames {
            return self.prepare_warp(Some(graph), store, clip, timing);
        }
        let frames = clip.frames - from;
        let tail = if let Some(tail) = &prefix.tail {
            if tail.available_frames() != frames {
                return self.prepare_warp(Some(graph), store, clip, timing);
            }
            Arc::clone(tail)
        } else {
            let bytes = frames.saturating_mul(8);
            let needed = self.bytes.saturating_add(bytes);
            if needed > MAX_PCM_BYTES {
                return Err(StretchFailure::PcmBudget {
                    needed,
                    limit: MAX_PCM_BYTES,
                }
                .into());
            }
            let mut available = graph.clone();
            available
                .admit_bytes(bytes)
                .map_err(|_| DiagnosticKind::Graph(GraphDiag::TooLarge("launcher warp")))?;
            let mut range = [0_u8; 48];
            range[..32].copy_from_slice(key.1.as_bytes());
            range[32..40].copy_from_slice(&from.to_le_bytes());
            range[40..].copy_from_slice(&frames.to_le_bytes());
            let tail = baked_pcm(
                &mut self.work,
                store,
                &clip.pcm,
                ContentDigest::from_bytes(&range),
                frames,
                |work| render_range(clip, timing, work, from, frames),
            )?;
            self.bytes = needed;
            *graph = available;
            prefix.tail = Some(Arc::clone(&tail));
            tail
        };
        install_warp_pcm(clip, Arc::clone(&prefix.head));
        audio.tail = Some(tail);
        Ok(())
    }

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
        let key = (Arc::as_ptr(&clip.pcm) as usize, render_key(clip, &timing));
        let take_key =
            (graph.is_none() && self.prefixes.is_some() && independent_suffix(clip, &timing))
                .then(|| source_key(clip, &timing, 0));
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
            let pcm = baked_pcm(
                &mut self.work,
                store,
                &clip.pcm,
                key.1,
                clip.frames,
                |work| render(clip, timing, work),
            )?;
            self.warps.insert(key, Arc::clone(&pcm));
            self.bytes = needed;
            if let (Some(graph), Some(available)) = (graph, reserved) {
                *graph = available;
            }
            pcm
        };
        if let (Some(prefixes), Some(key)) = (&mut self.prefixes, take_key) {
            let entry = prefixes.entry(key).or_insert_with(|| SharedPrefix {
                head: Arc::clone(&pcm),
                tail: None,
            });
            if entry.head.available_frames() < clip.frames {
                entry.head = Arc::clone(&pcm);
            }
        }
        install_warp_pcm(clip, pcm);
        Ok(())
    }
}

fn baked_pcm(
    spent: &mut u64,
    store: &AssetStore,
    source: &Arc<Pcm>,
    signature: ContentDigest,
    frames: u64,
    render: impl FnOnce(&Cell<u64>) -> Result<(Pcm, u64), StretchFailure>,
) -> Result<Arc<Pcm>, StretchFailure> {
    let work = Cell::new(*spent);
    let (pcm, cost) = match store.launcher_warp_pcm(source, signature, frames, || render(&work)) {
        Ok(value) => value,
        Err(err) => {
            *spent = work.get().min(MAX_SAMPLE_COMPARISONS);
            return Err(err);
        }
    };
    let total = spent.saturating_add(cost);
    *spent = total.min(MAX_SAMPLE_COMPARISONS);
    admit_work(total)?;
    Ok(pcm)
}

fn install_warp_pcm(clip: &mut PlanClip, pcm: Arc<Pcm>) {
    clip.pcm = pcm;
    clip.pcm_start = 0;
    clip.reverse = false;
    clip.pitch_semitones = 0.0;
    clip.loop_frames = None;
}

fn render_key(clip: &PlanClip, timing: &WarpTiming) -> ContentDigest {
    render_key_for_frames(clip, timing, clip.frames)
}

fn render_key_for_frames(clip: &PlanClip, timing: &WarpTiming, frames: u64) -> ContentDigest {
    let map = &timing.map;
    let mut bytes = Vec::with_capacity(64 + map.anchors().len() * 16);
    bytes.extend_from_slice(&clip.pcm_start.to_le_bytes());
    bytes.extend_from_slice(&frames.to_le_bytes());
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
    render_range(clip, timing, work, 0, clip.frames)
}

fn render_range(
    clip: &PlanClip,
    timing: WarpTiming,
    work: &Cell<u64>,
    start: u64,
    frames: u64,
) -> Result<(Pcm, u64), StretchFailure> {
    debug_assert!(start == 0 || independent_suffix(clip, &timing));
    let frames = usize::try_from(frames).map_err(|_| StretchFailure::Allocation)?;
    let samples = frames.checked_mul(2).ok_or(StretchFailure::Allocation)?;
    let mut data = Vec::new();
    data.try_reserve_exact(samples)
        .map_err(|_| StretchFailure::Allocation)?;
    data.resize(samples, 0.);
    let used = work.get();
    let mut player = timing.player_with(clip, |source| Metered { source, work });
    if start != 0 {
        player.seek(start);
    }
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

    #[test]
    fn short_work_free_prefix_and_tail_share_only_actual_admitted_memory() {
        use crate::launcher::SlotAudio;

        let origin = small();
        let store = AssetStore::new(Default::default(), 1024);
        let head_frames = 3013;
        let extra = (origin.frames - head_frames) * 8;
        let minimum = MAX_PCM_BYTES - origin.frames * 8;
        let build = || {
            let mut pass = StretchPass::default();
            pass.bytes = minimum;
            pass.work = MAX_SAMPLE_COMPARISONS;
            pass.prefixes = Some(Default::default());
            let mut take = origin.clone();
            take.frames = head_frames;
            pass.prepare_warp(None, &store, &mut take, timing(WarpAlgorithm::RePitch))
                .unwrap();
            assert_eq!(pass.bytes, minimum + head_frames * 8);
            (pass, take)
        };

        let slot = || SlotAudio {
            clip: origin.clone(),
            tail: None,
        };
        let (mut pass, take) = build();
        let mut refused = slot();
        let mut graph = Budget::remaining(MAX_PLAN_BYTES - extra + 1);
        let before = graph.clone();
        assert!(matches!(
            pass.prepare_slot_tail(
                &mut graph,
                &store,
                &mut refused,
                timing(WarpAlgorithm::RePitch)
            ),
            Err(DiagnosticKind::Graph(GraphDiag::TooLarge("launcher warp")))
        ));
        assert_eq!(graph, before);
        assert_eq!(pass.bytes, minimum + head_frames * 8);
        assert!(refused.tail.is_none() && Arc::ptr_eq(&refused.clip.pcm, &origin.pcm));

        let mut first = slot();
        let mut graph = Budget::remaining(MAX_PLAN_BYTES - extra);
        pass.prepare_slot_tail(
            &mut graph,
            &store,
            &mut first,
            timing(WarpAlgorithm::RePitch),
        )
        .unwrap();
        assert_eq!(graph, Budget::remaining(MAX_PLAN_BYTES));
        assert_eq!(pass.bytes, MAX_PCM_BYTES);
        assert_eq!(pass.work, MAX_SAMPLE_COMPARISONS);
        assert!(Arc::ptr_eq(&first.clip.pcm, &take.pcm));
        assert_eq!(first.clip.frames, origin.frames);
        let tail = first.tail.as_ref().unwrap();
        assert_eq!(tail.available_frames(), origin.frames - head_frames);
        let (full, _) = render(&origin, timing(WarpAlgorithm::RePitch), &Cell::new(0)).unwrap();
        let i = head_frames as usize * 2;
        assert_eq!(first.clip.pcm.samples.as_ref(), &full.samples[..i]);
        assert_eq!(tail.samples.as_ref(), &full.samples[i..]);

        let mut borrowed = slot();
        pass.prepare_slot_tail(
            &mut graph,
            &store,
            &mut borrowed,
            timing(WarpAlgorithm::RePitch),
        )
        .unwrap();
        assert_eq!(graph, Budget::remaining(MAX_PLAN_BYTES));
        assert_eq!(pass.bytes, MAX_PCM_BYTES);
        assert!(Arc::ptr_eq(&borrowed.clip.pcm, &first.clip.pcm));
        assert!(Arc::ptr_eq(borrowed.tail.as_ref().unwrap(), tail));

        let (mut warm, prepared) = build();
        assert!(Arc::ptr_eq(&prepared.pcm, &take.pcm));
        let mut second = slot();
        assert!(matches!(
            warm.prepare_slot_tail(
                &mut graph,
                &store,
                &mut second,
                timing(WarpAlgorithm::RePitch)
            ),
            Err(DiagnosticKind::Graph(GraphDiag::TooLarge("launcher warp")))
        ));
        assert!(second.tail.is_none());
        let mut graph = Budget::remaining(MAX_PLAN_BYTES - extra);
        warm.prepare_slot_tail(
            &mut graph,
            &store,
            &mut second,
            timing(WarpAlgorithm::RePitch),
        )
        .unwrap();
        assert_eq!(warm.work, MAX_SAMPLE_COMPARISONS);
        assert!(Arc::ptr_eq(second.tail.as_ref().unwrap(), tail));
        assert_eq!(graph, Budget::remaining(MAX_PLAN_BYTES));

        let weak_head = Arc::downgrade(&take.pcm);
        let weak_tail = Arc::downgrade(tail);
        drop((pass, warm, take, prepared, first, borrowed, second));
        assert!(weak_head.upgrade().is_none());
        assert!(weak_tail.upgrade().is_none());
    }
    #[test]
    fn cache_busy_tail_retains_the_take_and_leaves_graph_reservation_available() {
        use crate::launcher::SlotAudio;

        let origin = small();
        let store = AssetStore::new(Default::default(), 1024);
        let mut take = origin.clone();
        take.frames = 3187;
        let extra = (origin.frames - take.frames) * 8;
        let minimum = MAX_PCM_BYTES - origin.frames * 8;
        let mut pass = StretchPass::default();
        pass.bytes = minimum;
        pass.prefixes = Some(Default::default());
        pass.prepare_warp(None, &store, &mut take, timing(WarpAlgorithm::RePitch))
            .unwrap();
        let mut loaded = Vec::new();
        for n in 0..2048_u64 {
            match store.launcher_warp_pcm(
                &origin.pcm,
                ContentDigest::from_bytes(&n.to_le_bytes()),
                8,
                || Ok((Pcm::new(2, vec![0.25; 16].into_boxed_slice()).unwrap(), 0)),
            ) {
                Ok((warm, _)) => loaded.push(warm),
                Err(StretchFailure::CacheBusy) => break,
                Err(other) => panic!("unexpected cache failure: {other}"),
            }
        }
        assert!(!loaded.is_empty() && loaded.len() < 2048);

        let mut graph = Budget::remaining(MAX_PLAN_BYTES - extra);
        let before = graph.clone();
        let mut slot = SlotAudio {
            clip: origin.clone(),
            tail: None,
        };
        assert!(pass.defer_for_prefix(&slot.clip, &timing(WarpAlgorithm::RePitch)));
        assert_eq!(
            pass.prepare_slot_tail(
                &mut graph,
                &store,
                &mut slot,
                timing(WarpAlgorithm::RePitch)
            ),
            Err(DiagnosticKind::Stretch(StretchFailure::CacheBusy))
        );
        assert_eq!(graph, before);
        assert_eq!(pass.bytes, MAX_PCM_BYTES - extra);
        assert!(slot.tail.is_none());
        assert!(Arc::ptr_eq(&slot.clip.pcm, &origin.pcm));

        drop(loaded.pop().unwrap());
        pass.prepare_slot_tail(
            &mut graph,
            &store,
            &mut slot,
            timing(WarpAlgorithm::RePitch),
        )
        .unwrap();
        assert!(Arc::ptr_eq(&slot.clip.pcm, &take.pcm));
        assert_eq!(slot.tail.as_ref().unwrap().available_frames() * 8, extra);
        assert_eq!(graph, Budget::remaining(MAX_PLAN_BYTES));
    }
}
