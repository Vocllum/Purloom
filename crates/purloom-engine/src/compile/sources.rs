use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_audio_io::{
    channels_dropped, resampled_frames, AssetFailure, AssetStore, Pcm, WarpAlgorithm, WarpAnchor,
    WarpBoundary, WarpConfig, WarpMap, WarpSource,
};
use purloom_core::{
    clamp_fade_curve, Asset, AssetId, Clip, ClipId, ClipPoolId, Project, RateMap, Tick, WarpPin,
    WarpStretchMode, MAX_TIME, PPQ,
};

use super::stretch::{Stretch, StretchPass};
use super::time::{place_clip, Placement};
use super::{ClipFades, Diagnostic, DiagnosticKind, Subject};
use crate::plan::{PlanClip, MAX_PLAN_FRAMES, MIX_BLOCK_FRAMES};
use crate::warp_player::{ClipWarpSource, WarpedAudioPlayer, WarpedPlayerConfig};

struct Source<'a> {
    asset: &'a Asset,
    pcm: Arc<Pcm>,
}

struct CachedPoolClip {
    pcm: Arc<Pcm>,
    pcm_start: u64,
    frames: u64,
}

pub(super) struct WarpTiming {
    pub(super) map: WarpMap,
    pub(super) algorithm: WarpAlgorithm,
    pub(super) playback_bpm: f64,
    pub(super) resize: bool,
}

impl WarpTiming {
    pub(super) fn new(
        project: &Project,
        view: &RateMap,
        clip: &Clip,
        slice: Placement,
    ) -> Option<WarpTiming> {
        let warp_spec = project
            .clip_warp_spec(clip.id)
            .filter(|spec| spec.mode != WarpStretchMode::Off)?;
        let algo = match warp_spec.mode {
            WarpStretchMode::Off => unreachable!(),
            WarpStretchMode::Uniform | WarpStretchMode::Polyphonic => WarpAlgorithm::Polyphonic,
            WarpStretchMode::RePitch => WarpAlgorithm::RePitch,
            WarpStretchMode::Beats => WarpAlgorithm::Beats,
            WarpStretchMode::Monophonic => WarpAlgorithm::Monophonic,
            WarpStretchMode::Texture => WarpAlgorithm::Texture,
        };
        let nominal_bpm = project.tempo_map().tempo_at(clip.start).bpm();
        let asset_rate = project
            .assets()
            .get(&clip.asset)
            .map_or(view.rate(), |asset| asset.sample_rate);
        let has_tempo_changes = clip.stretch_length.is_some_and(|length| {
            project
                .tempo_map()
                .changes_between(clip.start, Tick(clip.start.0.saturating_add(length.0)))
                .next()
                .is_some()
        });
        let target_frames = clip.stretch_length.map(|length| {
            let end_frame = view.frame_at(Tick(clip.start.0.saturating_add(length.0)));
            let max_frames = (MAX_PLAN_FRAMES - slice.start).max(1) as u64;
            u64::try_from(end_frame.saturating_sub(slice.start))
                .unwrap_or(0)
                .clamp(1, max_frames)
        });
        let anchors = build_warp_anchors(
            &warp_spec.pins,
            clip,
            asset_rate,
            view,
            slice.start,
            slice.frames,
            nominal_bpm,
            has_tempo_changes,
        );
        let warp_map = if anchors.is_empty() {
            WarpMap::new(view.rate(), slice.frames, nominal_bpm)
        } else {
            WarpMap::from_anchors(view.rate(), slice.frames, nominal_bpm, anchors)
                .or_else(|_| WarpMap::new(view.rate(), slice.frames, nominal_bpm))
        };
        let warp_map = warp_map.ok()?;
        let playback_bpm = match target_frames {
            Some(target) if !has_tempo_changes && target > 0 => {
                let origin_beat = warp_map.beat_at_frame(0.0, WarpBoundary::Extrapolate);
                let end_beat =
                    warp_map.beat_at_frame(slice.frames as f64, WarpBoundary::Extrapolate);
                let total_beats = end_beat - origin_beat;
                let bpm = (total_beats * 60.0 * f64::from(view.rate())) / (target as f64);
                if total_beats > 0.0 && bpm.is_finite() && bpm > 0.0 {
                    bpm
                } else {
                    nominal_bpm
                }
            }
            _ => nominal_bpm,
        };
        Some(WarpTiming {
            map: warp_map,
            algorithm: algo,
            playback_bpm,
            resize: clip.stretch_length.is_some() || !warp_spec.pins.is_empty(),
        })
    }

    pub(super) fn frames(&self, slice: Placement) -> u64 {
        if !self.resize {
            return slice.frames;
        }
        let origin = self.map.beat_at_frame(0.0, WarpBoundary::Extrapolate);
        let end = self
            .map
            .beat_at_frame(slice.frames as f64, WarpBoundary::Extrapolate);
        let frames_per_beat =
            (60.0 / self.playback_bpm.clamp(1.0, 9_999.0)) * f64::from(self.map.sample_rate());
        let frames = ((end - origin).max(0.0) * frames_per_beat).round() as u64;
        frames.clamp(1, (MAX_PLAN_FRAMES - slice.start).max(1) as u64)
    }

    pub(super) fn player(self, clip: &PlanClip) -> WarpedAudioPlayer<ClipWarpSource> {
        self.player_with(clip, |source| source)
    }

    pub(super) fn player_with<S: WarpSource>(
        self,
        clip: &PlanClip,
        wrap: impl FnOnce(ClipWarpSource) -> S,
    ) -> WarpedAudioPlayer<S> {
        let source = ClipWarpSource {
            pcm: Arc::clone(&clip.pcm),
            start: clip.pcm_start,
            frames: self.map.source_frames(),
            reverse: clip.reverse,
        };
        let mut player = WarpedAudioPlayer::new(
            wrap(source),
            self.map,
            self.algorithm,
            WarpedPlayerConfig {
                warp: WarpConfig {
                    playback_bpm: Some(self.playback_bpm),
                    pitch_semitones: clip.pitch_semitones,
                    max_block_size: MIX_BLOCK_FRAMES,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        if let Some(loop_frames) = clip.loop_frames {
            player.set_loop_frames(0, loop_frames);
        }
        player
    }
}

pub(super) fn take_placement(
    project: &Project,
    view: &RateMap,
    clip: &Clip,
) -> Result<Placement, DiagnosticKind> {
    let asset = project
        .assets()
        .get(&clip.asset)
        .ok_or(DiagnosticKind::ClipOutOfRange)?;
    let warp = project
        .clip_warp_spec(clip.id)
        .is_some_and(|w| w.mode != WarpStretchMode::Off);
    if !warp {
        if let Some(len) = clip.stretch_length {
            return Stretch::plan(project.tempo_map(), view, clip, asset, len)
                .map(|plan| plan.slice);
        }
    }
    let available = resampled_frames(asset.frames as u64, asset.sample_rate, view.rate());
    let mut slice = place_clip(view, clip, asset.sample_rate, available)?;
    if warp {
        let timing =
            WarpTiming::new(project, view, clip, slice).ok_or(DiagnosticKind::ClipOutOfRange)?;
        slice.frames = timing.frames(slice);
    }
    Ok(slice)
}

/// End of the half-open audio span on the engine clock, including extrapolated Warp pins.
pub fn playback_clip_end(project: &Project, id: ClipId, clock: Option<&RateMap>) -> Option<Tick> {
    if project
        .clip_warp_spec(id)
        .is_none_or(|spec| spec.mode == WarpStretchMode::Off)
    {
        return project.clip_end(id);
    }
    let clip = project.clips().get(&id)?;
    let owned;
    let view = match clock {
        Some(view) => view,
        None => {
            owned = project
                .tempo_map()
                .at_rate(project.preferred_sample_rate())
                .ok()?;
            &owned
        }
    };
    let slice = take_placement(project, view, clip).ok()?;
    let end = view.ceil_tick_at(slice.start + slice.frames as i64);
    Some(Tick(
        end.0.max(clip.start.0.saturating_add(1)).min(MAX_TIME),
    ))
}

pub(super) fn take_extent(
    project: &Project,
    view: &RateMap,
    clip: &Clip,
    ranges: &[(Tick, Tick)],
) -> Result<u64, DiagnosticKind> {
    if ranges.is_empty() {
        return Ok(0);
    }
    let slice = take_placement(project, view, clip)?;
    Ok(referenced_prefix(view, slice, ranges))
}

fn referenced_prefix(view: &RateMap, slice: Placement, ranges: &[(Tick, Tick)]) -> u64 {
    let end = slice.start + slice.frames as i64;
    ranges
        .iter()
        .filter_map(|&(lo, hi)| {
            let a = view.frame_at(lo).max(slice.start);
            let b = view.frame_at(hi).min(end);
            (b > a).then_some((b - slice.start) as u64)
        })
        .max()
        .unwrap_or(0)
}

pub(super) fn clip_muted(project: &Project, id: ClipId) -> bool {
    project.clip_mix_props(id).is_some_and(|mix| mix.muted)
}

/// Exclusive boundary for ordinary, active arrangement loops before inserts and PDC.
pub struct OfflineLoopEnd {
    pub frame: i64,
    pub clips: BTreeSet<ClipId>,
}

impl OfflineLoopEnd {
    pub(crate) fn valid_for(&self, project: &Project) -> bool {
        self.clips.iter().all(|&id| {
            project
                .clips()
                .get(&id)
                .is_some_and(|c| c.stretch_length.is_none())
                && project
                    .clip_mix_props(id)
                    .is_some_and(|mix| mix.loop_enabled && !mix.muted)
                && project
                    .clip_warp_spec(id)
                    .is_none_or(|w| w.mode == WarpStretchMode::Off)
        }) && !project.take_lanes().values().any(|lane| {
            lane.source_clip.is_some_and(|id| self.clips.contains(&id))
                || lane
                    .active_ranges
                    .iter()
                    .any(|(_, _, id)| self.clips.contains(id))
        })
    }
}

/// Take lanes as selected before range masking, and their exclusive output-frame stop.
#[derive(Clone, Copy)]
pub struct OfflineTakeEnd<'a> {
    pub timing: &'a Project,
    pub frame: i64,
}

pub(super) struct Sources<'a> {
    pub(super) loop_end: Option<OfflineLoopEnd>,
    pub(super) take_context: Option<OfflineTakeEnd<'a>>,
    pub(super) project: &'a Project,
    pub(super) store: &'a AssetStore,
    pub(super) rate: u32,
    resolved: BTreeMap<AssetId, Option<Source<'a>>>,
    pub(super) stretches: StretchPass<'a>,
    pool_cache: BTreeMap<(ClipPoolId, u64, i64, i64), CachedPoolClip>,
}

impl<'a> Sources<'a> {
    pub(super) fn new(project: &'a Project, store: &'a AssetStore, rate: u32) -> Self {
        Self {
            project,
            store,
            rate,
            loop_end: None,
            take_context: None,
            resolved: BTreeMap::new(),
            stretches: StretchPass::default(),
            pool_cache: BTreeMap::new(),
        }
    }

    pub(super) fn omitted_take(
        &self,
        view: &RateMap,
        track: purloom_core::TrackId,
        id: ClipId,
        ranges: &[(Tick, Tick)],
    ) -> Option<Placement> {
        let context = self.take_context?.timing;
        if self.project.clips().contains_key(&id) || clip_muted(context, id) {
            return None;
        }
        let clip = context.clips().get(&id)?;
        let warp = context
            .clip_warp_spec(id)
            .is_some_and(|w| w.mode != WarpStretchMode::Off);
        if clip.track != track || (clip.stretch_length.is_some() && !warp) {
            return None;
        }
        let slice = take_placement(context, view, clip).ok()?;
        if warp
            && super::launcher_warp::pcm_failure(referenced_prefix(view, slice, ranges)).is_some()
        {
            return None;
        }
        Some(slice)
    }

    fn resolve(&mut self, id: AssetId, diagnostics: &mut Vec<Diagnostic>) -> Option<&Source<'a>> {
        let (project, store, rate) = (self.project, self.store, self.rate);
        self.resolved
            .entry(id)
            .or_insert_with(|| load(project, store, rate, id, diagnostics))
            .as_ref()
    }

    pub(super) fn plan_clip(
        &mut self,
        view: &RateMap,
        clip: &Clip,
        diagnostics: &mut Vec<Diagnostic>,
        edge_fades: ClipFades,
    ) -> Option<(PlanClip, Option<WarpedAudioPlayer<ClipWarpSource>>)> {
        let (audio, timing) = self.plan_audio(view, clip, diagnostics, edge_fades)?;
        let player = timing.map(|spec| spec.player(&audio));
        Some((audio, player))
    }

    pub(super) fn plan_audio(
        &mut self,
        view: &RateMap,
        clip: &Clip,
        diagnostics: &mut Vec<Diagnostic>,
        edge_fades: ClipFades,
    ) -> Option<(PlanClip, Option<WarpTiming>)> {
        if clip_muted(self.project, clip.id) {
            return None;
        }
        if let Some(end) = &mut self.loop_end {
            if end.frame == view.frame_at(clip.start) && end.clips.remove(&clip.id) {
                return None;
            }
        }
        match self.clip_audio(view, clip, diagnostics) {
            Ok(audio) => audio.map(|(pcm, slice)| {
                let mix = self
                    .project
                    .clip_mix_props(clip.id)
                    .copied()
                    .unwrap_or_default()
                    .sanitized();
                let gain = if mix.gain_db == 0.0 {
                    1.0
                } else {
                    10.0_f32.powf(mix.gain_db / 20.0)
                };
                let fade_in_curve = clamp_fade_curve(mix.fade_in_curve);
                let fade_out_curve = clamp_fade_curve(mix.fade_out_curve);

                let warp = WarpTiming::new(self.project, view, clip, slice);
                let mut timeline_frames = warp
                    .as_ref()
                    .map_or(slice.frames, |warp| warp.frames(slice));
                let loop_frames = if mix.loop_enabled {
                    if let Some(len_ticks) = mix.loop_length_ticks {
                        let loop_end =
                            view.frame_at(Tick(clip.start.0.saturating_add(len_ticks.0)));
                        let frames =
                            u64::try_from(loop_end.saturating_sub(slice.start)).unwrap_or(0);
                        Some(frames.clamp(1, timeline_frames))
                    } else {
                        Some(timeline_frames)
                    }
                } else {
                    None
                };
                let full_frames = timeline_frames;
                if let Some(end) = &mut self.loop_end {
                    if end.frame > slice.start && end.clips.remove(&clip.id) {
                        timeline_frames =
                            timeline_frames.min(end.frame.saturating_sub(slice.start) as u64);
                    }
                }
                let mut plan = PlanClip {
                    pcm,
                    start: slice.start,
                    pcm_start: slice.pcm_start,
                    frames: timeline_frames,
                    fade_in: 0,
                    fade_out: 0,
                    gain: 1.0,
                    fade_in_curve,
                    fade_out_curve,
                    reverse: mix.reverse,
                    loop_frames,
                    pitch_semitones: mix.pitch_semitones,
                };
                let (legacy_in, legacy_out) = if timeline_frames < full_frames {
                    edge_fades.for_edges(view.rate(), timeline_frames, |at| {
                        if at == 0 {
                            super::needs_edge_fade(&plan.pcm, slice.pcm_start)
                        } else {
                            crate::bus::mixed_edge_peak(&plan, None, at) > super::EDGE_FADE_PEAK
                        }
                    })
                } else {
                    edge_fades.for_slice(view.rate(), &plan.pcm, slice)
                };
                plan.gain = gain;
                apply_fades(view, clip, &mut plan, mix, (legacy_in, legacy_out));
                (plan, warp)
            }),
            Err(kind) => {
                diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
                None
            }
        }
    }

    pub(super) fn muted_slot_frames(&self, view: &RateMap, clip: &Clip) -> i64 {
        let has_warp = self
            .project
            .clip_warp_spec(clip.id)
            .is_some_and(|spec| spec.mode != WarpStretchMode::Off);
        let start = view.frame_at(clip.start);
        let stretched_length = clip.stretch_length.map(|length| {
            view.frame_at(Tick(clip.start.0.saturating_add(length.0)))
                .saturating_sub(start)
                .clamp(1, MAX_PLAN_FRAMES)
        });
        if !has_warp {
            if let Some(length) = stretched_length {
                return length;
            }
        }
        let Some(asset) = self.project.assets().get(&clip.asset) else {
            return stretched_length.unwrap_or(1);
        };
        let available = resampled_frames(asset.frames as u64, asset.sample_rate, view.rate());
        let Ok(slice) = place_clip(view, clip, asset.sample_rate, available) else {
            return stretched_length.unwrap_or(1);
        };
        WarpTiming::new(self.project, view, clip, slice)
            .map_or(slice.frames as i64, |timing| timing.frames(slice) as i64)
    }

    fn clip_audio(
        &mut self,
        view: &RateMap,
        clip: &Clip,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Option<(Arc<Pcm>, Placement)>, DiagnosticKind> {
        let has_active_warp = self
            .project
            .clip_warp_spec(clip.id)
            .is_some_and(|spec| spec.mode != WarpStretchMode::Off);
        if has_active_warp {
            if let Some(length) = clip.stretch_length {
                if length.0 <= 0 {
                    return Err(purloom_audio_io::StretchFailure::TooShort.into());
                }
                let stretched_end = view.frame_at(Tick(clip.start.0.saturating_add(length.0)));
                if !(0..=MAX_PLAN_FRAMES).contains(&stretched_end) {
                    return Err(DiagnosticKind::ClipOutOfRange);
                }
            }
        }
        if clip.stretch_length.is_none() || has_active_warp {
            if let purloom_core::ShareMode::Linked(pool_id) = self.project.share_mode(clip.id) {
                let key = (
                    pool_id,
                    clip.asset.0,
                    clip.source_offset,
                    clip.source_frames,
                );
                if let Some(cached) = self.pool_cache.get(&key) {
                    let start = view.frame_at(clip.start);
                    if start < 0
                        || i128::from(start) + i128::from(cached.frames)
                            > i128::from(MAX_PLAN_FRAMES)
                    {
                        return Err(DiagnosticKind::ClipOutOfRange);
                    }
                    return Ok(Some((
                        Arc::clone(&cached.pcm),
                        Placement {
                            start,
                            pcm_start: cached.pcm_start,
                            frames: cached.frames,
                        },
                    )));
                }
            }
        }
        let stretch = if has_active_warp {
            None
        } else {
            clip.stretch_length
                .zip(self.project.assets().get(&clip.asset))
                .map(|(length, asset)| {
                    Stretch::plan(self.project.tempo_map(), view, clip, asset, length)
                })
                .transpose()?
        };
        let Some(source) = self.resolve(clip.asset, diagnostics) else {
            return Ok(None);
        };
        let (asset, pcm) = (source.asset, Arc::clone(&source.pcm));
        let Some(Stretch { mut slice, map }) = stretch else {
            let slice = place_clip(view, clip, asset.sample_rate, pcm.available_frames())?;
            if let purloom_core::ShareMode::Linked(pool_id) = self.project.share_mode(clip.id) {
                let key = (
                    pool_id,
                    clip.asset.0,
                    clip.source_offset,
                    clip.source_frames,
                );
                self.pool_cache.insert(
                    key,
                    CachedPoolClip {
                        pcm: Arc::clone(&pcm),
                        pcm_start: slice.pcm_start,
                        frames: slice.frames,
                    },
                );
            }
            return Ok(Some((pcm, slice)));
        };
        if map.is_identity() {
            if slice.pcm_start + slice.frames > pcm.available_frames() {
                return Err(purloom_audio_io::StretchFailure::InvalidPcm.into());
            }
            return Ok(Some((pcm, slice)));
        }
        let pcm = self.stretches.audio(self.store, asset, &pcm, map)?;
        slice.pcm_start = 0;
        Ok(Some((pcm, slice)))
    }
}

pub(super) fn apply_fades(
    view: &RateMap,
    clip: &Clip,
    plan: &mut PlanClip,
    mix: purloom_core::ClipMixProps,
    (legacy_in, legacy_out): (u32, u32),
) {
    let timeline_frames = plan.frames;
    let raw_in = if mix.fade_in_ticks.0 > 0 {
        let f_end = view.frame_at(Tick(clip.start.0.saturating_add(mix.fade_in_ticks.0)));
        u64::try_from(f_end.saturating_sub(plan.start)).unwrap_or(0)
    } else {
        u64::from(legacy_in)
    };
    let raw_out = if mix.fade_out_ticks.0 > 0 {
        let clip_end_frame = plan.start.saturating_add(timeline_frames as i64);
        let end_tick = view.tick_at(clip_end_frame);
        let start_tick = Tick(
            end_tick
                .0
                .saturating_sub(mix.fade_out_ticks.0)
                .max(clip.start.0),
        );
        u64::try_from(clip_end_frame.saturating_sub(view.frame_at(start_tick))).unwrap_or(0)
    } else {
        u64::from(legacy_out)
    };
    let fade_in = raw_in.min(timeline_frames).min(u64::from(u32::MAX)) as u32;
    let fade_out = raw_out
        .min(timeline_frames.saturating_sub(u64::from(fade_in)))
        .min(u64::from(u32::MAX)) as u32;

    plan.fade_in = fade_in;
    plan.fade_out = fade_out;
}

fn load<'a>(
    project: &'a Project,
    store: &AssetStore,
    rate: u32,
    id: AssetId,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Source<'a>> {
    let unavailable = |failure| {
        Diagnostic::new(
            Subject::Asset(id),
            DiagnosticKind::AssetUnavailable(failure),
        )
    };
    let Some(asset) = project.assets().get(&id) else {
        diagnostics.push(unavailable(AssetFailure::Missing));
        return None;
    };
    match store.get(asset, rate) {
        Ok(pcm) => {
            if channels_dropped(asset) {
                diagnostics.push(Diagnostic::new(
                    Subject::Asset(id),
                    DiagnosticKind::ChannelsDropped,
                ));
            }
            Some(Source { asset, pcm })
        }
        Err(failure) => {
            diagnostics.push(unavailable(failure));
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_warp_anchors(
    pins: &[WarpPin],
    clip: &Clip,
    asset_rate: u32,
    view: &RateMap,
    slice_start_frame: i64,
    source_frames: u64,
    nominal_bpm: f64,
    has_tempo_changes: bool,
) -> Vec<WarpAnchor> {
    if asset_rate == 0 || source_frames == 0 {
        return Vec::new();
    }
    let engine_rate = view.rate();
    let asset_abs = clip.source_offset > 0
        && (pins
            .iter()
            .all(|pin| pin.source_frame >= clip.source_offset as u64)
            || pins
                .iter()
                .any(|pin| pin.source_frame > clip.source_frames as u64));

    let map_pin_frame = |pin: &WarpPin| -> Option<u64> {
        let native_local = if asset_abs {
            pin.source_frame.checked_sub(clip.source_offset as u64)?
        } else {
            pin.source_frame
        };
        if native_local > clip.source_frames as u64 {
            return None;
        }
        if native_local == 0 {
            return Some(0);
        }
        if native_local == clip.source_frames as u64 {
            return Some(source_frames);
        }
        let frame = ((u128::from(native_local) * u128::from(engine_rate)
            + u128::from(asset_rate / 2))
            / u128::from(asset_rate)) as u64;
        (frame <= source_frames).then_some(frame)
    };

    let beat_for_rel_tick = |rel_tick: f64| -> Option<f64> {
        if !rel_tick.is_finite() {
            return None;
        }
        if !has_tempo_changes {
            return Some(rel_tick / PPQ as f64);
        }
        let whole = rel_tick.floor();
        let frac = rel_tick - whole;
        let t0 = Tick(clip.start.0.saturating_add(whole as i64));
        let f0 = (view.frame_at(t0) - slice_start_frame) as f64;
        let frame_rel = if frac > 0.0 {
            let t1 = Tick(t0.0.saturating_add(1));
            let f1 = (view.frame_at(t1) - slice_start_frame) as f64;
            f0 + (f1 - f0) * frac
        } else {
            f0
        };
        let beat = frame_rel * nominal_bpm / (60.0 * f64::from(engine_rate));
        beat.is_finite().then_some(beat)
    };

    let Some(stretch_length) = clip.stretch_length.filter(|length| length.0 > 0) else {
        if pins.is_empty() {
            return Vec::new();
        }
        let mut anchors: Vec<WarpAnchor> = Vec::with_capacity(pins.len());
        for pin in pins {
            let Some(frame) = map_pin_frame(pin) else {
                continue;
            };
            let anchor = WarpAnchor::from_ticks(frame, pin.song_tick.0 - clip.start.0);
            if let Some(prev) = anchors.last() {
                if anchor.source_frame <= prev.source_frame || anchor.beat <= prev.beat {
                    continue;
                }
            }
            anchors.push(anchor);
        }
        return anchors;
    };

    let stretch_ticks = stretch_length.0;
    let Some(end_beat) = beat_for_rel_tick(stretch_ticks as f64).filter(|&b| b > 0.0) else {
        return Vec::new();
    };
    let push_endpoint_pair = || {
        let Ok(start_anchor) = WarpAnchor::new(0, 0.0) else {
            return Vec::new();
        };
        let Ok(end_anchor) = WarpAnchor::new(source_frames, end_beat) else {
            return Vec::new();
        };
        vec![start_anchor, end_anchor]
    };

    if pins.is_empty() {
        return push_endpoint_pair();
    }

    let mut raw: Vec<(u64, i64)> = Vec::with_capacity(pins.len());
    for pin in pins {
        let Some(frame) = map_pin_frame(pin) else {
            continue;
        };
        let rel_tick = pin.song_tick.0 - clip.start.0;
        if let Some(&(prev_f, prev_t)) = raw.last() {
            if frame <= prev_f || rel_tick <= prev_t {
                continue;
            }
        }
        raw.push((frame, rel_tick));
    }
    if raw.is_empty() {
        return push_endpoint_pair();
    }

    let first = raw[0];
    let last = raw[raw.len() - 1];
    let needs_remap = raw.iter().any(|&(frame, rel_tick)| {
        rel_tick < 0
            || (frame < source_frames && rel_tick >= stretch_ticks)
            || (frame == source_frames && rel_tick != stretch_ticks)
            || (frame == 0 && rel_tick != 0)
    });

    let mut anchors: Vec<WarpAnchor> = Vec::with_capacity(raw.len() + 2);
    if !needs_remap {
        if first.0 > 0 {
            if let Ok(anchor) = WarpAnchor::new(0, 0.0) {
                anchors.push(anchor);
            }
        }
        for &(frame, rel_tick) in &raw {
            let Some(beat) = beat_for_rel_tick(rel_tick as f64) else {
                continue;
            };
            let Ok(anchor) = WarpAnchor::new(frame, beat) else {
                continue;
            };
            if let Some(prev) = anchors.last() {
                if anchor.source_frame <= prev.source_frame || anchor.beat <= prev.beat {
                    continue;
                }
            }
            anchors.push(anchor);
        }
    } else {
        let pin_t0 = if first.0 == 0 {
            first.1
        } else {
            0.min(first.1)
        };
        let natural_ticks =
            (view.tick_at(slice_start_frame + source_frames as i64).0 - clip.start.0).max(1);
        let pin_t1 = if last.0 == source_frames {
            last.1
        } else {
            natural_ticks.max(last.1.saturating_add(1))
        };
        if pin_t1 <= pin_t0 {
            return push_endpoint_pair();
        }
        let span = (pin_t1 - pin_t0) as f64;
        if first.0 > 0 {
            if let Ok(anchor) = WarpAnchor::new(0, 0.0) {
                anchors.push(anchor);
            }
        }
        for &(frame, rel_tick) in &raw {
            let mapped_tick = ((rel_tick - pin_t0) as f64 / span) * (stretch_ticks as f64);
            if frame < source_frames && mapped_tick >= stretch_ticks as f64 {
                continue;
            }
            let Some(beat) = beat_for_rel_tick(mapped_tick) else {
                continue;
            };
            let Ok(anchor) = WarpAnchor::new(frame, beat) else {
                continue;
            };
            if let Some(prev) = anchors.last() {
                if anchor.source_frame <= prev.source_frame || anchor.beat <= prev.beat {
                    continue;
                }
            }
            anchors.push(anchor);
        }
    }

    if anchors
        .last()
        .is_none_or(|prev| prev.source_frame < source_frames)
    {
        while anchors.len() > 1 && anchors.last().is_some_and(|prev| prev.beat >= end_beat) {
            anchors.pop();
        }
        if let Ok(end_anchor) = WarpAnchor::new(source_frames, end_beat) {
            if anchors.last().is_none_or(|prev| {
                end_anchor.source_frame > prev.source_frame && end_anchor.beat > prev.beat
            }) {
                anchors.push(end_anchor);
            }
        }
    }
    anchors
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_audio_io::{encode_wav, AssetStore, Dither, OutputFormat, WarpBoundary};
    use purloom_core::{
        hash_file, AssetId, Clip, ClipId, ClipWarpSpec, Command, History, Project, Tick, TrackId,
        WarpPin, WarpStretchMode, PPQ,
    };
    use purloom_devices::ModuleRegistry;

    use super::{build_warp_anchors, WarpMap};
    use crate::compile::{compile, prepare_assets};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-compile-sources-{label}-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_wav(
        project: &mut Project,
        history: &mut History,
        dir: &TempDir,
        name: &str,
        rate: u32,
        frames: usize,
    ) -> AssetId {
        let samples: Vec<f32> = (0..frames * 2)
            .map(|i| ((i as f32) * 0.01).sin() * 0.3)
            .collect();
        let bytes = encode_wav(&samples, 2, rate, OutputFormat::Float32, Dither::None).unwrap();
        let path = dir.0.join(name);
        fs::write(&path, bytes).unwrap();
        let hash = hash_file(&path).unwrap();
        let changes = history
            .do_changes(
                project,
                Command::AddAsset {
                    rel_path: name.to_owned(),
                    content_hash: hash,
                    channels: 2,
                    sample_rate: rate,
                    frames: frames as i64,
                },
            )
            .unwrap();
        AssetId(changes.created[0])
    }

    #[test]
    fn build_warp_anchors_unifies_stretch_length_and_pins_monotonically() {
        let project = Project::new();
        let view = project.tempo_map().at_rate(48_000).unwrap();
        let clip = Clip {
            id: ClipId(1),
            track: TrackId(1),
            asset: AssetId(1),
            start: Tick(960),
            source_offset: 12_000,
            source_frames: 48_000,
            stretch_length: Some(Tick(PPQ * 4)),
        };
        let slice_start = view.frame_at(clip.start);

        // 1. Stretched clip with empty pins produces monotonic endpoint anchors.
        let empty =
            build_warp_anchors(&[], &clip, 48_000, &view, slice_start, 48_000, 120.0, false);
        assert_eq!(empty.len(), 2);
        assert_eq!((empty[0].source_frame, empty[0].beat), (0, 0.0));
        assert_eq!((empty[1].source_frame, empty[1].beat), (48_000, 4.0));

        // 2. Interior pins in stretched tick space get boundary anchors prepended/appended.
        let interior = [
            WarpPin {
                source_frame: 24_000,
                song_tick: Tick(960 + PPQ),
                locked: true,
            },
            WarpPin {
                source_frame: 48_000,
                song_tick: Tick(960 + PPQ * 3),
                locked: false,
            },
        ];
        let anchors = build_warp_anchors(
            &interior,
            &clip,
            48_000,
            &view,
            slice_start,
            48_000,
            120.0,
            false,
        );
        assert_eq!(anchors.len(), 4);
        assert_eq!((anchors[0].source_frame, anchors[0].beat), (0, 0.0));
        assert_eq!((anchors[1].source_frame, anchors[1].beat), (12_000, 1.0));
        assert_eq!((anchors[2].source_frame, anchors[2].beat), (36_000, 3.0));
        assert_eq!((anchors[3].source_frame, anchors[3].beat), (48_000, 4.0));
        assert!(
            anchors
                .windows(2)
                .all(|pair| pair[0].source_frame < pair[1].source_frame
                    && pair[0].beat < pair[1].beat)
        );
        let map = WarpMap::from_anchors(48_000, 48_000, 120.0, anchors).unwrap();
        assert!((map.frame_at_tick(Tick(PPQ), WarpBoundary::Extrapolate) - 12_000.0).abs() < 1e-6);

        // 3. Natural-span pins stretched 2x via stretch_length remap proportionally.
        let natural_pins = [
            WarpPin {
                source_frame: 12_000,
                song_tick: Tick(960),
                locked: true,
            },
            WarpPin {
                source_frame: 36_000,
                song_tick: Tick(960 + 720),
                locked: false,
            },
            WarpPin {
                source_frame: 60_000,
                song_tick: Tick(960 + 1_920),
                locked: true,
            },
        ];
        let remapped = build_warp_anchors(
            &natural_pins,
            &clip,
            48_000,
            &view,
            slice_start,
            48_000,
            120.0,
            false,
        );
        assert_eq!(remapped.len(), 3);
        assert_eq!((remapped[0].source_frame, remapped[0].beat), (0, 0.0));
        assert_eq!((remapped[1].source_frame, remapped[1].beat), (24_000, 1.5));
        assert_eq!((remapped[2].source_frame, remapped[2].beat), (48_000, 4.0));
    }

    #[test]
    fn compile_composes_stretch_length_with_clip_warp_spec_and_pins() {
        let dir = TempDir::new("unified-warp-stretch");
        let mut project = Project::new();
        let mut history = History::new();
        let rate = 48_000;
        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: "Warped".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let asset = write_wav(
            &mut project,
            &mut history,
            &dir,
            "tone.wav",
            rate,
            rate as usize,
        );
        let clip = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: rate as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::SetClipStretch {
                    id: clip,
                    length: Some(Tick(PPQ * 4)),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetClipWarpSpec {
                    clip,
                    warp: Some(ClipWarpSpec {
                        mode: WarpStretchMode::Beats,
                        pins: vec![
                            WarpPin {
                                source_frame: 0,
                                song_tick: Tick(0),
                                locked: true,
                            },
                            WarpPin {
                                source_frame: 12_000,
                                song_tick: Tick(PPQ * 2),
                                locked: true,
                            },
                            WarpPin {
                                source_frame: rate as u64,
                                song_tick: Tick(PPQ * 4),
                                locked: true,
                            },
                        ],
                    }),
                },
            )
            .unwrap();

        let mut store = AssetStore::new(dir.0.clone(), 16 * 1024 * 1024);
        prepare_assets(&project, &mut store, rate).unwrap();
        let compiled = compile(&project, &store, &ModuleRegistry::builtin(), rate).unwrap();
        assert_eq!(compiled.diagnostics, []);
        let bus = &compiled.plan.buses()[0];
        assert_eq!(bus.clips[0].frames, u64::from(rate) * 2);
        assert_eq!(bus.warps.len(), 1);

        // Also verify stretch_length composes with active WarpStretchMode even when pins are empty.
        let clip_no_pins = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset,
                        start: Tick(PPQ * 4),
                        source_offset: 0,
                        source_frames: rate as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::SetClipStretch {
                    id: clip_no_pins,
                    length: Some(Tick(PPQ * 4)),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetClipWarpSpec {
                    clip: clip_no_pins,
                    warp: Some(ClipWarpSpec {
                        mode: WarpStretchMode::Polyphonic,
                        pins: Vec::new(),
                    }),
                },
            )
            .unwrap();
        let compiled2 = compile(&project, &store, &ModuleRegistry::builtin(), rate).unwrap();
        assert_eq!(compiled2.diagnostics, []);
        let bus2 = &compiled2.plan.buses()[0];
        assert_eq!(bus2.clips.len(), 2);
        assert_eq!(bus2.clips[1].frames, u64::from(rate) * 2);
        assert_eq!(bus2.warps.len(), 2);
    }
}
