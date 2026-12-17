use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_core::{ClipId, LauncherSlot, Meter, MeterMap, RateMap, Tick, TrackId, PPQ};
use purloom_dsp::Ramp;

use crate::plan::{EventTable, PlanClip};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LauncherAction {
    Clip { slot: LauncherSlot, clip: ClipId },
    Scene(u32),
    Stop(TrackId),
    ReturnToArranger(TrackId),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LaunchTiming {
    Immediate,
    Sixteenth,
    Eighth,
    Quarter,
    Half,
    #[default]
    NextBar,
    TwoBars,
    FourBars,
}

impl LaunchTiming {
    #[allow(dead_code)]
    pub const fn is_immediate(self) -> bool {
        matches!(self, Self::Immediate)
    }

    #[allow(dead_code)]
    pub fn step_ticks(self, meter: Meter) -> Option<Tick> {
        match self {
            Self::Immediate => None,
            Self::Sixteenth => Some(Tick(PPQ / 4)),
            Self::Eighth => Some(Tick(PPQ / 2)),
            Self::Quarter => Some(Tick(PPQ)),
            Self::Half => Some(Tick(PPQ * 2)),
            Self::NextBar => Some(meter.bar()),
            Self::TwoBars => Some(Tick(meter.bar().0.saturating_mul(2))),
            Self::FourBars => Some(Tick(meter.bar().0.saturating_mul(4))),
        }
    }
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

/// 3-state playback arbitration owner (D24).
#[allow(dead_code)] // Re-exported at M2 verification seam in `purloom-engine/src/lib.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ArbitrationOwner {
    #[default]
    Arranger,
    Launcher,
    Mixed,
}

/// Per-track playback owner for RT launcher arbitration switching.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackArbitrationOwner {
    #[default]
    Arranger,
    Launcher {
        scene: u32,
    },
    Stopped,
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

    #[allow(dead_code)]
    pub fn track_arbitration(&self) -> TrackArbitrationOwner {
        match self.state().source {
            LauncherSource::Arranger => TrackArbitrationOwner::Arranger,
            LauncherSource::Clip(scene) => TrackArbitrationOwner::Launcher { scene },
            LauncherSource::Stopped => TrackArbitrationOwner::Stopped,
        }
    }

    #[allow(dead_code)]
    pub fn arbitration_owner(&self) -> ArbitrationOwner {
        match self.state().source {
            LauncherSource::Arranger => ArbitrationOwner::Arranger,
            LauncherSource::Clip(_) | LauncherSource::Stopped => ArbitrationOwner::Launcher,
        }
    }

    #[allow(dead_code)]
    pub fn aggregate_arbitration(reports: &[&Self]) -> ArbitrationOwner {
        let mut has_arranger = false;
        let mut has_launcher = false;
        for report in reports {
            match report.state().source {
                LauncherSource::Arranger => has_arranger = true,
                LauncherSource::Clip(_) | LauncherSource::Stopped => has_launcher = true,
            }
            if has_arranger && has_launcher {
                return ArbitrationOwner::Mixed;
            }
        }
        if has_launcher {
            ArbitrationOwner::Launcher
        } else {
            ArbitrationOwner::Arranger
        }
    }
}

#[derive(Debug)]
pub(crate) struct LaunchGrid {
    pub(crate) rate: RateMap,
    pub(crate) meter: MeterMap,
}

#[derive(Clone, Copy)]
pub(crate) struct GridBeat {
    pub(crate) frame: i64,
    pub(crate) accent: bool,
}

impl LaunchGrid {
    pub(crate) fn beat_at_or_after(&self, position: i64) -> GridBeat {
        let tick = self.rate.ceil_tick_at(position).max(Tick::ZERO);
        let entries = self.meter.entries();
        let index = entries.partition_point(|(start, _)| *start <= tick);
        let (anchor, meter) = entries[index - 1];
        let wait = (anchor.0 - tick.0).rem_euclid(meter.beat().0);
        let boundary = Tick(tick.0.saturating_add(wait));
        let frame = self.rate.frame_at(boundary);
        if let Some(&(change, _)) = entries.get(index) {
            let restart = self.rate.frame_at(change);
            if restart <= frame {
                return GridBeat {
                    frame: restart,
                    accent: true,
                };
            }
        }
        GridBeat {
            frame,
            accent: (boundary.0 - anchor.0) % meter.bar().0 == 0,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn next_bar(&self, position: i64) -> i64 {
        self.next_boundary(position, LaunchTiming::NextBar)
    }

    pub(crate) fn next_boundary(&self, position: i64, timing: LaunchTiming) -> i64 {
        if timing == LaunchTiming::Immediate {
            return position;
        }
        let tick = self.rate.tick_at(position);
        let entries = self.meter.entries();
        let next = entries.partition_point(|entry| entry.0 <= tick).max(1);
        let (anchor, meter) = entries[next - 1];
        let bar = meter.bar().0;
        let boundary = match timing {
            LaunchTiming::Immediate => tick.0,
            LaunchTiming::Sixteenth
            | LaunchTiming::Eighth
            | LaunchTiming::Quarter
            | LaunchTiming::Half => {
                let bar_idx = tick.0.saturating_sub(anchor.0).div_euclid(bar);
                let bar_start = anchor.0.saturating_add(bar_idx.saturating_mul(bar));
                let next_bar = bar_start.saturating_add(bar);
                let step = timing.step_ticks(meter).map_or(bar, |t| t.0).max(1);
                let rel = tick.0.saturating_sub(bar_start);
                let next_sub = bar_start
                    .saturating_add(rel.div_euclid(step).saturating_add(1).saturating_mul(step));
                next_sub.min(next_bar)
            }
            LaunchTiming::NextBar | LaunchTiming::TwoBars | LaunchTiming::FourBars => {
                let mult = match timing {
                    LaunchTiming::TwoBars => 2_i64,
                    LaunchTiming::FourBars => 4_i64,
                    _ => 1_i64,
                };
                let span = bar.saturating_mul(mult);
                let steps = tick
                    .0
                    .saturating_sub(anchor.0)
                    .div_euclid(span)
                    .saturating_add(1);
                anchor.0.saturating_add(steps.saturating_mul(span))
            }
        };
        let boundary = entries
            .get(next)
            .map_or(boundary, |entry| entry.0 .0.min(boundary));
        self.rate.frame_at(Tick(boundary))
    }
}

/// Deterministic, zero-allocation SplitMix64 PRNG for RT Follow Action & per-cycle operators.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CyclePrng {
    state: u64,
}

impl Default for CyclePrng {
    fn default() -> Self {
        Self::new(0x9E37_79B9_7F4A_7C15)
    }
}

impl CyclePrng {
    #[allow(dead_code)]
    pub const fn new(seed: u64) -> Self {
        let mixed = seed ^ 0x9E37_79B9_7F4A_7C15;
        Self {
            state: if mixed == 0 {
                0xA076_1D64_78BD_642F
            } else {
                mixed
            },
        }
    }

    #[allow(dead_code)]
    pub fn from_cycle(base_seed: u64, item_id: u64, scene: u32, cycle: u64) -> Self {
        let mut x = base_seed
            ^ item_id.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ u64::from(scene).wrapping_mul(0xBF58_476D_1CE4_E5B9)
            ^ cycle.wrapping_mul(0x94D0_49BB_1331_11EB);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Self::new(x ^ (x >> 31))
    }

    #[allow(dead_code)]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[allow(dead_code)]
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1_u64 << 24) as f32)
    }

    #[allow(dead_code)]
    pub fn next_index(&mut self, len: usize) -> usize {
        if len <= 1 {
            return 0;
        }
        ((u128::from(self.next_u64()) * (len as u128)) >> 64) as usize
    }
}

/// Runtime Follow Action target transition kind.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FollowActionKind {
    #[default]
    None,
    Next,
    Prev,
    First,
    Last,
    Any,
    Other,
    Stop,
    PlayAgain,
}

/// Runtime dual-probability Follow Action specification.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FollowAction {
    pub enabled: bool,
    pub action_a: FollowActionKind,
    pub action_b: FollowActionKind,
    pub chance_a: f32,
    pub chance_b: f32,
}

impl Default for FollowAction {
    fn default() -> Self {
        Self {
            enabled: false,
            action_a: FollowActionKind::None,
            action_b: FollowActionKind::None,
            chance_a: 1.0,
            chance_b: 0.0,
        }
    }
}

impl FollowAction {
    #[allow(dead_code)]
    pub fn new(
        action_a: FollowActionKind,
        chance_a: f32,
        action_b: FollowActionKind,
        chance_b: f32,
    ) -> Self {
        Self {
            enabled: action_a != FollowActionKind::None || action_b != FollowActionKind::None,
            action_a,
            action_b,
            chance_a: if chance_a.is_finite() && chance_a > 0.0 {
                chance_a
            } else {
                0.0
            },
            chance_b: if chance_b.is_finite() && chance_b > 0.0 {
                chance_b
            } else {
                0.0
            },
        }
    }

    #[allow(dead_code)]
    pub fn select(&self, unit_random: f32) -> FollowActionKind {
        if !self.enabled {
            return FollowActionKind::None;
        }
        let a = if self.chance_a.is_finite() && self.chance_a > 0.0 {
            self.chance_a
        } else {
            0.0
        };
        let b = if self.chance_b.is_finite() && self.chance_b > 0.0 {
            self.chance_b
        } else {
            0.0
        };
        let total = a + b;
        if total <= 0.0 {
            return FollowActionKind::None;
        }
        let u = if unit_random.is_finite() {
            unit_random.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if u < a / total {
            self.action_a
        } else {
            self.action_b
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SlotFollowState {
    pub(crate) action: FollowAction,
    pub(crate) duration_frames: i64,
}

/// Occurrence condition evaluated per loop cycle on the RT path.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OccurrenceCondition {
    #[default]
    Always,
    First,
    NotFirst,
    Fill,
    NotFill,
    PrevTriggered,
    PrevNotTriggered,
}

/// Recurrence bitmask over a cycle of `1..=32` passes.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecurrenceRule {
    pub cycle_length: u8,
    pub mask: u32,
}

impl Default for RecurrenceRule {
    fn default() -> Self {
        Self {
            cycle_length: 1,
            mask: 1,
        }
    }
}

/// Note Repeats / ratchet operator specification.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RepeatsSpec {
    pub count: u8,
    pub velocity_slope: f32,
}

impl Default for RepeatsSpec {
    fn default() -> Self {
        Self {
            count: 1,
            velocity_slope: 0.0,
        }
    }
}

/// Per-cycle operator bundle (`Chance`, `Occurrence`, `Recurrence`, `Repeats`).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CycleOperators {
    pub chance: f32,
    pub occurrence: OccurrenceCondition,
    pub recurrence: Option<RecurrenceRule>,
    pub repeats: Option<RepeatsSpec>,
}

impl Default for CycleOperators {
    fn default() -> Self {
        Self {
            chance: 1.0,
            occurrence: OccurrenceCondition::Always,
            recurrence: None,
            repeats: None,
        }
    }
}

/// Zero-allocation RT evaluation context for per-cycle generative operators.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CycleEvalContext {
    pub cycle: u64,
    pub fill_active: bool,
    pub prev_triggered: bool,
    pub seed: u64,
}

/// Output of per-cycle operator evaluation for one note.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EvaluatedNoteAction {
    pub triggered: bool,
    pub repeat_count: u8,
    pub velocity_scale: f32,
}

/// Zero-allocation RT hook evaluating `Occurrence`, `Recurrence`, `Chance`, and `Repeats` per cycle.
#[allow(dead_code)]
pub fn evaluate_cycle_operators(
    ops: CycleOperators,
    note_id: u64,
    ctx: &CycleEvalContext,
) -> EvaluatedNoteAction {
    let occ_pass = match ops.occurrence {
        OccurrenceCondition::Always => true,
        OccurrenceCondition::First => ctx.cycle == 0,
        OccurrenceCondition::NotFirst => ctx.cycle > 0,
        OccurrenceCondition::Fill => ctx.fill_active,
        OccurrenceCondition::NotFill => !ctx.fill_active,
        OccurrenceCondition::PrevTriggered => ctx.prev_triggered,
        OccurrenceCondition::PrevNotTriggered => !ctx.prev_triggered,
    };
    if !occ_pass {
        return EvaluatedNoteAction {
            triggered: false,
            repeat_count: 0,
            velocity_scale: 0.0,
        };
    }

    if let Some(rec) = ops.recurrence {
        let len = u64::from(rec.cycle_length.clamp(1, 32));
        let bit = (ctx.cycle % len) as u32;
        if (rec.mask & (1_u32 << bit)) == 0 {
            return EvaluatedNoteAction {
                triggered: false,
                repeat_count: 0,
                velocity_scale: 0.0,
            };
        }
    }

    let chance = if ops.chance.is_finite() {
        ops.chance.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if chance <= 0.0 {
        return EvaluatedNoteAction {
            triggered: false,
            repeat_count: 0,
            velocity_scale: 0.0,
        };
    }
    if chance < 1.0 {
        let mut prng = CyclePrng::from_cycle(ctx.seed, note_id, 0, ctx.cycle);
        if prng.next_f32() >= chance {
            return EvaluatedNoteAction {
                triggered: false,
                repeat_count: 0,
                velocity_scale: 0.0,
            };
        }
    }

    let repeat_count = ops.repeats.map_or(1, |rep| rep.count.clamp(1, 16));
    EvaluatedNoteAction {
        triggered: true,
        repeat_count,
        velocity_scale: 1.0,
    }
}

/// Computes `(sub_on_frame, sub_off_frame, velocity_scale)` for one ratchet step inside a note.
#[allow(dead_code)]
pub fn repeat_sub_step(
    repeat_index: u8,
    repeat_count: u8,
    note_start_frame: i64,
    note_length_frames: i64,
    slope: f32,
) -> (i64, i64, f32) {
    let count = i64::from(repeat_count.clamp(1, 16));
    let idx = i64::from(repeat_index).min(count - 1);
    let len = note_length_frames.max(count);
    let on = note_start_frame.saturating_add(len * idx / count);
    let off = note_start_frame
        .saturating_add(len * (idx + 1) / count)
        .max(on + 1);
    let vel_scale = if count <= 1 || !slope.is_finite() {
        1.0
    } else {
        let t = (idx as f32) / ((count - 1) as f32);
        let s = slope.clamp(-1.0, 1.0);
        if s >= 0.0 {
            (1.0 - s * (1.0 - t)).clamp(0.05, 1.0)
        } else {
            (1.0 + s * t).clamp(0.05, 1.0)
        }
    };
    (on, off, vel_scale)
}

pub(crate) struct SlotAudio {
    pub(crate) clip: PlanClip,
    pub(crate) tail: Option<Arc<Pcm>>,
}

pub(crate) enum Content {
    Audio(Box<SlotAudio>),
    Notes(EventTable),
    Silent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioOrigin {
    pub(crate) digest: [u8; 32],
    pub(crate) first: i64,
    pub(crate) frames: i64,
    pub(crate) stretch: Option<i64>,
}

pub(crate) struct CompiledSlot {
    pub(crate) id: ClipId,
    pub(crate) scene: u32,
    pub(crate) length: i64,
    pub(crate) content: Content,
    pub(crate) muted: bool,
    pub(crate) audio_origin: Option<AudioOrigin>,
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
    follow_actions: Box<[SlotFollowState]>,
    report: Option<Arc<LauncherReport>>,
    source: Source,
    pending: Option<Pending>,
    started: i64,
    follow_anchor: i64,
    active: Option<usize>,
    clock_offset: Option<i64>,
    prng: CyclePrng,
    cycle: u64,
    clip_gain: Option<Ramp>,
    pub(crate) outgoing: Option<Box<SlotAudio>>,
    audio_rendered: bool,
}

impl Launcher {
    pub(crate) fn new(slots: Vec<CompiledSlot>) -> Self {
        let follow_actions = vec![SlotFollowState::default(); slots.len()].into_boxed_slice();
        Self {
            slots: slots.into_boxed_slice(),
            follow_actions,
            report: Some(Arc::new(LauncherReport::default())),
            ..Self::default()
        }
    }

    #[allow(dead_code)]
    pub(crate) fn with_seed(mut self, seed: u64) -> Self {
        self.prng = CyclePrng::new(seed);
        self
    }

    #[allow(dead_code)]
    pub(crate) fn set_seed(&mut self, seed: u64) {
        self.prng = CyclePrng::new(seed);
    }

    #[allow(dead_code)]
    pub(crate) fn set_slot_follow_action(
        &mut self,
        scene: u32,
        action: FollowAction,
        duration_frames: i64,
    ) -> bool {
        let Some(index) = self.slot_index(scene) else {
            return false;
        };
        if let Some(entry) = self.follow_actions.get_mut(index) {
            *entry = SlotFollowState {
                action,
                duration_frames,
            };
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn slots(&self) -> &[CompiledSlot] {
        &self.slots
    }

    pub(crate) fn slots_mut(&mut self) -> &mut [CompiledSlot] {
        &mut self.slots
    }

    pub(crate) fn report(&self) -> Option<&Arc<LauncherReport>> {
        self.report.as_ref()
    }

    #[allow(dead_code)]
    pub(crate) fn cycle(&self) -> u64 {
        self.cycle
    }

    #[allow(dead_code)]
    pub(crate) fn track_arbitration(&self) -> TrackArbitrationOwner {
        match self.source {
            Source::Arranger => TrackArbitrationOwner::Arranger,
            Source::Clip { scene, .. } => TrackArbitrationOwner::Launcher { scene },
            Source::Stopped => TrackArbitrationOwner::Stopped,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn arbitration_owner(&self) -> ArbitrationOwner {
        match self.source {
            Source::Arranger => ArbitrationOwner::Arranger,
            Source::Clip { .. } | Source::Stopped => ArbitrationOwner::Launcher,
        }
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

    #[allow(dead_code)]
    pub(crate) fn launch_clip(&mut self, scene: u32, clip: ClipId, at: i64) -> bool {
        let source = Source::Clip { scene, clip };
        if self.index(source).is_none() {
            return false;
        }
        self.schedule(at, source);
        true
    }

    #[allow(dead_code)]
    pub(crate) fn stop_track(&mut self, at: i64) {
        self.schedule(at, Source::Stopped);
    }

    #[allow(dead_code)]
    pub(crate) fn return_to_arranger(&mut self, at: i64) {
        self.schedule(at, Source::Arranger);
    }

    pub(crate) fn schedule(&mut self, at: i64, source: Source) {
        self.pending = Some(Pending { at, source });
        self.publish();
    }

    pub(crate) fn reset(&mut self, frame: i64) {
        self.reset_audio_fade();
        self.pending = None;
        self.started = frame;
        self.follow_anchor = frame;
        self.publish();
    }

    fn resolve_follow_target(
        &mut self,
        current_idx: usize,
        kind: FollowActionKind,
    ) -> Option<Source> {
        let len = self.slots.len();
        if len == 0 {
            return None;
        }
        match kind {
            FollowActionKind::None => None,
            FollowActionKind::Stop => Some(Source::Stopped),
            FollowActionKind::PlayAgain => {
                let slot = &self.slots[current_idx];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::First => {
                let slot = &self.slots[0];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::Last => {
                let slot = &self.slots[len - 1];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::Next => {
                let next_idx = (current_idx + 1) % len;
                let slot = &self.slots[next_idx];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::Prev => {
                let prev_idx = (current_idx + len - 1) % len;
                let slot = &self.slots[prev_idx];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::Any => {
                let pick = self.prng.next_index(len);
                let slot = &self.slots[pick];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
            FollowActionKind::Other => {
                if len <= 1 {
                    return None;
                }
                let raw = self.prng.next_index(len - 1);
                let pick = if raw >= current_idx { raw + 1 } else { raw };
                let slot = &self.slots[pick];
                Some(Source::Clip {
                    scene: slot.scene,
                    clip: slot.id,
                })
            }
        }
    }

    /// Evaluates Follow Action at `frame` without heap allocation. Returns `Some(next_source)` if a transition occurred.
    pub(crate) fn evaluate_follow_action(&mut self, frame: i64) -> Option<Source> {
        let idx = self.active?;
        let state = *self.follow_actions.get(idx)?;
        if !state.action.enabled {
            return None;
        }
        let dur = if state.duration_frames > 0 {
            state.duration_frames
        } else {
            self.slots[idx].length.max(1)
        };
        let due = self.follow_anchor.saturating_add(dur);
        if frame < due {
            return None;
        }
        self.cycle = self.cycle.saturating_add(1);
        let draw = self.prng.next_f32();
        let kind = state.action.select(draw);
        let Some(next_source) = self.resolve_follow_target(idx, kind) else {
            self.follow_anchor = frame;
            return None;
        };
        self.reset_audio_fade();
        self.active = self.index(next_source);
        self.source = next_source;
        self.started = frame;
        self.follow_anchor = frame;
        self.publish();
        Some(next_source)
    }

    pub(crate) fn boundary(
        &mut self,
        (frame, rendered, grid): (i64, i64, i64),
        playing: bool,
    ) -> bool {
        if let Some(pending) = self.pending.filter(|pending| pending.at <= frame) {
            self.reset_audio_fade();
            self.pending = None;
            self.active = self.index(pending.source);
            self.source = pending.source;
            self.started = frame;
            self.follow_anchor = frame;
            self.cycle = 0;
            if self.source != Source::Arranger {
                self.clock_offset
                    .get_or_insert(grid.saturating_sub(rendered));
            }
            self.publish();
            return true;
        }
        if playing && self.pending.is_none() && self.evaluate_follow_action(frame).is_some() {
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
        } else if let Some(idx) = self.active {
            if let Some(state) = self.follow_actions.get(idx) {
                if state.action.enabled {
                    let dur = if state.duration_frames > 0 {
                        state.duration_frames
                    } else {
                        self.slots[idx].length.max(1)
                    };
                    let due = self.follow_anchor.saturating_add(dur);
                    span = span.min(due.saturating_sub(frame));
                }
            }
        }
        if let Some(clip) = self.current().filter(|clip| {
            !matches!(clip.content, Content::Silent) || self.fading_muted_audio(clip)
        }) {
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

    pub(crate) fn has_audio(&self) -> bool {
        self.slots.iter().any(|slot| {
            matches!(slot.content, Content::Audio(_)) || (slot.muted && slot.audio_origin.is_some())
        })
    }

    pub(crate) fn current(&self) -> Option<&CompiledSlot> {
        self.active.and_then(|index| self.slots.get(index))
    }

    pub(crate) fn position(&self, frame: i64, clip: &CompiledSlot) -> i64 {
        frame.saturating_sub(self.started).rem_euclid(clip.length)
    }

    fn reset_audio_fade(&mut self) {
        self.clip_gain = None;
        self.audio_rendered = false;
        // RT: the processor returns completed clips to the control thread.
    }

    pub(crate) fn fading_out(&self) -> bool {
        self.clip_gain
            .is_some_and(|gain| gain.value() > 0.0 && gain.target() == 0.0)
    }

    fn fading_muted_audio(&self, slot: &CompiledSlot) -> bool {
        slot.muted && self.fading_out()
    }

    pub(crate) fn audio_at(&mut self, frame: i64) -> Option<(&SlotAudio, i64, Option<&mut Ramp>)> {
        let slot = self.slots.get(self.active?)?;
        self.audio_rendered = slot.audio_origin.is_some();
        let clip = match &slot.content {
            Content::Audio(clip) => clip,
            Content::Silent if self.fading_muted_audio(slot) => self.outgoing.as_ref()?,
            _ => return None,
        };
        let position = frame.saturating_sub(self.started).rem_euclid(slot.length);
        let gain = self
            .clip_gain
            .as_mut()
            .filter(|gain| gain.value() != gain.target());
        Some((clip, position, gain))
    }

    fn adopt_audio_fade(&mut self, old: &mut Self, fade_frames: u32) {
        self.reset_audio_fade();
        if fade_frames == 0 || !old.audio_rendered || self.source != old.source {
            return;
        }
        let (Some(next), Some(previous)) = (self.active, old.active) else {
            return;
        };
        let (next, previous) = (&self.slots[next], &mut old.slots[previous]);
        if next.audio_origin.is_none()
            || next.audio_origin != previous.audio_origin
            || next.length != previous.length
        {
            return;
        }
        let muted = next.muted;
        let was_muted = previous.muted;
        let mut gain = old
            .clip_gain
            .unwrap_or_else(|| Ramp::new(if was_muted { 0.0 } else { 1.0 }));
        self.audio_rendered = true;
        if muted {
            if gain.value() == 0.0 || self.outgoing.is_some() {
                return;
            }
            self.outgoing = if was_muted {
                old.outgoing.take()
            } else if let Content::Audio(_) = previous.content {
                match std::mem::replace(&mut previous.content, Content::Silent) {
                    Content::Audio(clip) => Some(clip),
                    _ => unreachable!(),
                }
            } else {
                None
            };
            if self.outgoing.is_none() {
                return;
            }
        } else if !matches!(next.content, Content::Audio(_)) {
            return;
        }
        if muted != was_muted {
            gain.set_target(if muted { 0.0 } else { 1.0 }, fade_frames);
        }
        self.clip_gain = Some(gain);
    }

    pub(crate) fn adopt(&mut self, old: &mut Self, fade_frames: u32) {
        if self.report.is_none() {
            return;
        }
        self.source = old.source;
        self.started = old.started;
        self.follow_anchor = old.follow_anchor;
        self.clock_offset = old.clock_offset;
        self.prng = old.prng;
        self.cycle = old.cycle;
        self.active = self.index(self.source);
        if self.active.is_none() && matches!(self.source, Source::Clip { .. }) {
            self.source = Source::Stopped;
        }
        self.pending = old.pending.filter(|pending| {
            !matches!(pending.source, Source::Clip { .. }) || self.index(pending.source).is_some()
        });
        self.adopt_audio_fade(old, fade_frames);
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
    use purloom_core::{Tempo, TempoMap};

    mod monitor_click;

    fn silent_slot(id: u64, scene: u32, length: i64) -> CompiledSlot {
        CompiledSlot {
            id: ClipId(id),
            scene,
            length,
            content: Content::Silent,
            muted: false,
            audio_origin: None,
        }
    }

    #[test]
    fn sub_bar_and_multi_bar_quantization_is_sample_accurate() {
        let tempo = TempoMap::constant(Tempo::DEFAULT);
        let triple = Meter::new(3, 4).unwrap();
        let meter = MeterMap::new(&[(Tick::ZERO, Meter::COMMON), (Tick(4 * PPQ), triple)]).unwrap();
        let grid = LaunchGrid {
            rate: tempo.at_rate(48_000).unwrap(),
            meter,
        };
        let frame = |ticks: i64| grid.rate.frame_at(Tick(ticks));

        assert_eq!(grid.next_boundary(123, LaunchTiming::Immediate), 123);
        assert_eq!(
            grid.next_boundary(frame(0) + 1, LaunchTiming::Sixteenth),
            frame(PPQ / 4)
        );
        assert_eq!(
            grid.next_boundary(frame(PPQ / 4), LaunchTiming::Sixteenth),
            frame(PPQ / 2)
        );
        assert_eq!(
            grid.next_boundary(frame(PPQ / 4) + 5, LaunchTiming::Eighth),
            frame(PPQ / 2)
        );
        assert_eq!(
            grid.next_boundary(frame(PPQ) + 1, LaunchTiming::Quarter),
            frame(2 * PPQ)
        );
        assert_eq!(
            grid.next_boundary(frame(10), LaunchTiming::Half),
            frame(2 * PPQ)
        );
        // Crossing meter boundary at 4*PPQ clamps sub-bar & bar steps to meter change
        assert_eq!(
            grid.next_boundary(frame(3 * PPQ) + 1, LaunchTiming::TwoBars),
            frame(4 * PPQ)
        );
        assert_eq!(
            grid.next_boundary(frame(4 * PPQ), LaunchTiming::TwoBars),
            frame(10 * PPQ)
        );
        assert_eq!(
            grid.next_boundary(frame(4 * PPQ), LaunchTiming::FourBars),
            frame(16 * PPQ)
        );
    }

    #[test]
    fn track_arbitration_switching_and_3_state_aggregation() {
        let mut l1 = Launcher::new(vec![silent_slot(10, 0, 1_000), silent_slot(11, 1, 1_000)]);
        let mut l2 = Launcher::new(vec![silent_slot(20, 0, 1_000)]);
        let r1 = Arc::clone(l1.report().unwrap());
        let r2 = Arc::clone(l2.report().unwrap());

        assert_eq!(l1.arbitration_owner(), ArbitrationOwner::Arranger);
        assert_eq!(
            LauncherReport::aggregate_arbitration(&[&r1, &r2]),
            ArbitrationOwner::Arranger
        );

        // Launch on l1 -> Launcher; l2 remains Arranger -> aggregate Mixed
        assert!(l1.launch_clip(0, ClipId(10), 100));
        assert!(l1.boundary((100, 100, 0), true));
        assert_eq!(l1.arbitration_owner(), ArbitrationOwner::Launcher);
        assert_eq!(
            l1.track_arbitration(),
            TrackArbitrationOwner::Launcher { scene: 0 }
        );
        assert_eq!(
            LauncherReport::aggregate_arbitration(&[&r1, &r2]),
            ArbitrationOwner::Mixed
        );

        // Launch on l2 -> both in Launcher -> aggregate Launcher
        assert!(l2.launch_clip(0, ClipId(20), 100));
        assert!(l2.boundary((100, 100, 0), true));
        assert_eq!(
            LauncherReport::aggregate_arbitration(&[&r1, &r2]),
            ArbitrationOwner::Launcher
        );

        // Stop l1 -> Stopped (still overridden by launcher)
        l1.stop_track(200);
        assert!(l1.boundary((200, 200, 0), true));
        assert_eq!(l1.track_arbitration(), TrackArbitrationOwner::Stopped);
        assert_eq!(l1.arbitration_owner(), ArbitrationOwner::Launcher);

        // Return l1 and l2 to Arranger
        l1.return_to_arranger(300);
        assert!(l1.boundary((300, 300, 0), true));
        assert_eq!(l1.arbitration_owner(), ArbitrationOwner::Arranger);
        assert_eq!(
            LauncherReport::aggregate_arbitration(&[&r1, &r2]),
            ArbitrationOwner::Mixed
        );

        l2.return_to_arranger(300);
        assert!(l2.boundary((300, 300, 0), true));
        assert_eq!(
            LauncherReport::aggregate_arbitration(&[&r1, &r2]),
            ArbitrationOwner::Arranger
        );
    }

    #[test]
    fn runtime_follow_actions_are_deterministic_and_cover_all_variants() {
        let make_launcher = || {
            Launcher::new(vec![
                silent_slot(1, 0, 500),
                silent_slot(2, 1, 500),
                silent_slot(3, 2, 500),
            ])
            .with_seed(42)
        };

        // Next -> Prev -> First -> Last -> PlayAgain -> Stop
        let mut l = make_launcher();
        assert!(l.set_slot_follow_action(
            0,
            FollowAction::new(FollowActionKind::Next, 1.0, FollowActionKind::None, 0.0),
            500,
        ));
        assert!(l.set_slot_follow_action(
            1,
            FollowAction::new(FollowActionKind::Last, 1.0, FollowActionKind::None, 0.0),
            500,
        ));
        assert!(l.set_slot_follow_action(
            2,
            FollowAction::new(FollowActionKind::Prev, 1.0, FollowActionKind::None, 0.0),
            500,
        ));

        assert!(l.launch_clip(0, ClipId(1), 0));
        assert!(l.boundary((0, 0, 0), true));
        assert_eq!(l.span(0, 2_000), 500);
        assert!(l.boundary((500, 500, 0), true));
        assert_eq!(
            l.track_arbitration(),
            TrackArbitrationOwner::Launcher { scene: 1 }
        );
        assert!(l.boundary((1_000, 1_000, 0), true));
        assert_eq!(
            l.track_arbitration(),
            TrackArbitrationOwner::Launcher { scene: 2 }
        );
        assert!(l.boundary((1_500, 1_500, 0), true));
        assert_eq!(
            l.track_arbitration(),
            TrackArbitrationOwner::Launcher { scene: 1 }
        );

        // First, PlayAgain, Stop, Other, Any determinism check
        let mut a = make_launcher();
        let mut b = make_launcher();
        for l in [&mut a, &mut b] {
            assert!(l.set_slot_follow_action(
                0,
                FollowAction::new(FollowActionKind::Other, 0.5, FollowActionKind::Any, 0.5),
                200,
            ));
            assert!(l.set_slot_follow_action(
                1,
                FollowAction::new(FollowActionKind::First, 1.0, FollowActionKind::None, 0.0),
                200,
            ));
            assert!(l.set_slot_follow_action(
                2,
                FollowAction::new(FollowActionKind::Stop, 1.0, FollowActionKind::None, 0.0),
                200,
            ));
            assert!(l.launch_clip(0, ClipId(1), 0));
            assert!(l.boundary((0, 0, 0), true));
        }
        let mut seq_a = Vec::new();
        let mut seq_b = Vec::new();
        for step in 1..=6 {
            let f = step * 200;
            let _ = a.boundary((f, f, 0), true);
            let _ = b.boundary((f, f, 0), true);
            seq_a.push(a.track_arbitration());
            seq_b.push(b.track_arbitration());
        }
        assert_eq!(seq_a, seq_b);

        // PlayAgain stays on same scene and resets started frame
        let mut replay = make_launcher();
        assert!(replay.set_slot_follow_action(
            0,
            FollowAction::new(
                FollowActionKind::PlayAgain,
                1.0,
                FollowActionKind::None,
                0.0
            ),
            300,
        ));
        assert!(replay.launch_clip(0, ClipId(1), 0));
        assert!(replay.boundary((0, 0, 0), true));
        assert!(replay.boundary((300, 300, 0), true));
        assert_eq!(
            replay.track_arbitration(),
            TrackArbitrationOwner::Launcher { scene: 0 }
        );
        assert_eq!(replay.cycle(), 1);
    }

    #[test]
    fn per_cycle_chance_occurrence_recurrence_and_repeats_hooks() {
        let ops_occ = CycleOperators {
            occurrence: OccurrenceCondition::First,
            ..CycleOperators::default()
        };
        assert!(
            evaluate_cycle_operators(
                ops_occ,
                1,
                &CycleEvalContext {
                    cycle: 0,
                    ..CycleEvalContext::default()
                }
            )
            .triggered
        );
        assert!(
            !evaluate_cycle_operators(
                ops_occ,
                1,
                &CycleEvalContext {
                    cycle: 1,
                    ..CycleEvalContext::default()
                }
            )
            .triggered
        );

        let ops_fill = CycleOperators {
            occurrence: OccurrenceCondition::Fill,
            ..CycleOperators::default()
        };
        assert!(
            !evaluate_cycle_operators(
                ops_fill,
                1,
                &CycleEvalContext {
                    fill_active: false,
                    ..CycleEvalContext::default()
                }
            )
            .triggered
        );
        assert!(
            evaluate_cycle_operators(
                ops_fill,
                1,
                &CycleEvalContext {
                    fill_active: true,
                    ..CycleEvalContext::default()
                }
            )
            .triggered
        );

        let ops_rec = CycleOperators {
            recurrence: Some(RecurrenceRule {
                cycle_length: 4,
                mask: 0b0101,
            }),
            repeats: Some(RepeatsSpec {
                count: 4,
                velocity_slope: 0.5,
            }),
            ..CycleOperators::default()
        };
        let r0 = evaluate_cycle_operators(
            ops_rec,
            7,
            &CycleEvalContext {
                cycle: 0,
                ..CycleEvalContext::default()
            },
        );
        let r1 = evaluate_cycle_operators(
            ops_rec,
            7,
            &CycleEvalContext {
                cycle: 1,
                ..CycleEvalContext::default()
            },
        );
        let r2 = evaluate_cycle_operators(
            ops_rec,
            7,
            &CycleEvalContext {
                cycle: 2,
                ..CycleEvalContext::default()
            },
        );
        assert!(r0.triggered && r0.repeat_count == 4);
        assert!(!r1.triggered && r1.repeat_count == 0);
        assert!(r2.triggered && r2.repeat_count == 4);

        // Chance varies across cycles deterministically
        let ops_chance = CycleOperators {
            chance: 0.5,
            ..CycleOperators::default()
        };
        let mut hits = 0_u32;
        for cycle in 0..32 {
            let ctx = CycleEvalContext {
                cycle,
                seed: 1234,
                ..CycleEvalContext::default()
            };
            let first = evaluate_cycle_operators(ops_chance, 99, &ctx);
            let second = evaluate_cycle_operators(ops_chance, 99, &ctx);
            assert_eq!(first.triggered, second.triggered);
            if first.triggered {
                hits += 1;
            }
        }
        assert!(hits > 0 && hits < 32);

        // Ratchet repeat sub-steps split note length evenly with velocity ramp
        let (on0, off0, v0) = repeat_sub_step(0, 4, 1_000, 400, 0.5);
        let (on3, off3, v3) = repeat_sub_step(3, 4, 1_000, 400, 0.5);
        assert_eq!((on0, off0), (1_000, 1_100));
        assert_eq!((on3, off3), (1_300, 1_400));
        assert!(v0 < v3 && (v3 - 1.0).abs() < 1e-6);
    }
}
