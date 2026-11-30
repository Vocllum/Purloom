use std::collections::BTreeMap;
use std::ops::Range;

use crate::command::{owned_step, step, Edit, Step};
use crate::lanes::LanePoint;
use crate::model::{validate_source_range, RateViews};
use crate::notes::{check_clip_span, check_note_counts, check_rows};
use crate::production::CurveLaneExt;
use crate::{
    Clip, ClipId, Command, Error, InvariantViolation, Meter, MeterMap, NewNote, Note, NoteClip,
    NoteId, Project, Result, Target, Tick, TrackId, MAX_TIME, PPQ,
};

pub const MAX_LAUNCHER_SLOTS: usize = 16_384;

/// Project-wide 3-state playback arbitration between Arranger and Clip Launcher (Bitwig D24).
#[allow(dead_code)] // Re-exported at M2 verification seam in `purloom-core/src/lib.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ArbitrationOwner {
    #[default]
    Arranger,
    Launcher,
    Mixed,
}

impl ArbitrationOwner {
    #[allow(dead_code)]
    pub const fn is_overridden(self) -> bool {
        !matches!(self, Self::Arranger)
    }

    #[allow(dead_code)]
    pub fn from_track_owners(owners: impl IntoIterator<Item = TrackArbitrationOwner>) -> Self {
        let mut has_arranger = false;
        let mut has_launcher = false;
        for owner in owners {
            if owner.is_overridden() {
                has_launcher = true;
            } else {
                has_arranger = true;
            }
            if has_arranger && has_launcher {
                return Self::Mixed;
            }
        }
        if has_launcher {
            Self::Launcher
        } else {
            Self::Arranger
        }
    }
}

/// Per-track playback owner for Bitwig-style Launcher vs Arranger arbitration.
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

impl TrackArbitrationOwner {
    #[allow(dead_code)]
    pub const fn is_overridden(self) -> bool {
        !matches!(self, Self::Arranger)
    }

    #[allow(dead_code)]
    pub const fn active_scene(self) -> Option<u32> {
        match self {
            Self::Launcher { scene } => Some(scene),
            Self::Arranger | Self::Stopped => None,
        }
    }
}

/// Per-track arbitration state tracking active owner and queued quantized transition.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrackArbitration {
    pub owner: TrackArbitrationOwner,
    pub queued: Option<TrackArbitrationOwner>,
}

impl TrackArbitration {
    #[allow(dead_code)]
    pub fn launch_clip(&mut self, scene: u32, immediate: bool) {
        let target = TrackArbitrationOwner::Launcher { scene };
        if immediate {
            self.owner = target;
            self.queued = None;
        } else {
            self.queued = Some(target);
        }
    }

    #[allow(dead_code)]
    pub fn stop_track(&mut self, immediate: bool) {
        if immediate {
            self.owner = TrackArbitrationOwner::Stopped;
            self.queued = None;
        } else {
            self.queued = Some(TrackArbitrationOwner::Stopped);
        }
    }

    /// Bitwig "Back to Arranger" (`return_to_arranger`) transition.
    #[allow(dead_code)]
    pub fn return_to_arranger(&mut self, immediate: bool) {
        if immediate {
            self.owner = TrackArbitrationOwner::Arranger;
            self.queued = None;
        } else {
            self.queued = Some(TrackArbitrationOwner::Arranger);
        }
    }

    #[allow(dead_code)]
    pub fn commit_queued(&mut self) -> bool {
        let Some(next) = self.queued.take() else {
            return false;
        };
        let changed = self.owner != next;
        self.owner = next;
        changed
    }

    #[allow(dead_code)]
    pub fn cancel_queued(&mut self) -> bool {
        self.queued.take().is_some()
    }

    #[allow(dead_code)]
    pub const fn is_overridden(&self) -> bool {
        self.owner.is_overridden()
            || matches!(
                self.queued,
                Some(TrackArbitrationOwner::Launcher { .. } | TrackArbitrationOwner::Stopped)
            )
    }
}

/// Multi-track Clip Launcher arbitration coordinator with project-level 3-state `ArbitrationOwner`.
#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LauncherArbitration {
    pub tracks: BTreeMap<TrackId, TrackArbitration>,
}

impl LauncherArbitration {
    #[allow(dead_code)]
    pub fn track(&self, track: TrackId) -> TrackArbitration {
        self.tracks.get(&track).copied().unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn overall_owner(&self) -> ArbitrationOwner {
        ArbitrationOwner::from_track_owners(self.tracks.values().map(|state| state.owner))
    }

    #[allow(dead_code)]
    pub fn overridden_count(&self) -> usize {
        self.tracks
            .values()
            .filter(|state| state.is_overridden())
            .count()
    }

    #[allow(dead_code)]
    pub fn launch_clip(&mut self, track: TrackId, scene: u32, immediate: bool) {
        self.tracks
            .entry(track)
            .or_default()
            .launch_clip(scene, immediate);
    }

    #[allow(dead_code)]
    pub fn launch_scene(
        &mut self,
        scene: u32,
        populated_tracks: impl IntoIterator<Item = TrackId>,
        all_tracks: impl IntoIterator<Item = TrackId>,
        immediate: bool,
    ) {
        for track in all_tracks {
            self.tracks
                .entry(track)
                .or_default()
                .stop_track(immediate);
        }
        for track in populated_tracks {
            self.tracks
                .entry(track)
                .or_default()
                .launch_clip(scene, immediate);
        }
    }

    #[allow(dead_code)]
    pub fn stop_track(&mut self, track: TrackId, immediate: bool) {
        self.tracks
            .entry(track)
            .or_default()
            .stop_track(immediate);
    }

    #[allow(dead_code)]
    pub fn return_to_arranger(&mut self, track: TrackId, immediate: bool) {
        self.tracks
            .entry(track)
            .or_default()
            .return_to_arranger(immediate);
    }

    #[allow(dead_code)]
    pub fn return_all_to_arranger(&mut self, immediate: bool) -> usize {
        let mut returned = 0usize;
        for state in self.tracks.values_mut() {
            if state.is_overridden() {
                state.return_to_arranger(immediate);
                returned += 1;
            }
        }
        returned
    }

    #[allow(dead_code)]
    pub fn commit_all(&mut self) -> usize {
        let mut committed = 0usize;
        for state in self.tracks.values_mut() {
            if state.commit_queued() {
                committed += 1;
            }
        }
        committed
    }
}

/// Sub-bar and multi-bar Clip Launcher quantization grid.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LaunchQuantize {
    None,
    Sixteenth,
    Eighth,
    Quarter,
    Half,
    #[default]
    OneBar,
    TwoBars,
    FourBars,
}

impl LaunchQuantize {
    #[allow(dead_code)]
    pub fn step_ticks(self, meter: Meter) -> Option<Tick> {
        match self {
            Self::None => None,
            Self::Sixteenth => Some(Tick(PPQ / 4)),
            Self::Eighth => Some(Tick(PPQ / 2)),
            Self::Quarter => Some(Tick(PPQ)),
            Self::Half => Some(Tick(PPQ * 2)),
            Self::OneBar => Some(meter.bar()),
            Self::TwoBars => Some(Tick(meter.bar().0.saturating_mul(2))),
            Self::FourBars => Some(Tick(meter.bar().0.saturating_mul(4))),
        }
    }

    #[allow(dead_code)]
    pub fn next_boundary_tick(self, tick: Tick, meter_map: &MeterMap) -> Tick {
        if self == Self::None {
            return tick;
        }
        let entries = meter_map.entries();
        let next = entries.partition_point(|entry| entry.0 <= tick).max(1);
        let (anchor, meter) = entries[next - 1];
        let bar = meter.bar().0;
        let boundary = match self {
            Self::None => tick.0,
            Self::Sixteenth | Self::Eighth | Self::Quarter | Self::Half => {
                let bar_idx = tick.0.saturating_sub(anchor.0).div_euclid(bar);
                let bar_start = anchor.0.saturating_add(bar_idx.saturating_mul(bar));
                let next_bar = bar_start.saturating_add(bar);
                let step = self.step_ticks(meter).map_or(bar, |t| t.0).max(1);
                let rel = tick.0.saturating_sub(bar_start);
                let next_sub = bar_start.saturating_add(
                    rel.div_euclid(step).saturating_add(1).saturating_mul(step),
                );
                next_sub.min(next_bar)
            }
            Self::OneBar | Self::TwoBars | Self::FourBars => {
                let mult = match self {
                    Self::TwoBars => 2_i64,
                    Self::FourBars => 4_i64,
                    _ => 1_i64,
                };
                let span = bar.saturating_mul(mult);
                let steps = tick.0.saturating_sub(anchor.0).div_euclid(span).saturating_add(1);
                anchor.0.saturating_add(steps.saturating_mul(span))
            }
        };
        let boundary = entries
            .get(next)
            .map_or(boundary, |entry| entry.0 .0.min(boundary));
        Tick(boundary)
    }
}

/// Target transition kind for Clip Launcher Follow Actions.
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

/// Musical trigger duration for a Clip Launcher Follow Action.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FollowActionDuration {
    ClipLoops(u32),
    BarsBeats { bars: u32, beats: u32 },
}

impl Default for FollowActionDuration {
    fn default() -> Self {
        Self::ClipLoops(1)
    }
}

impl FollowActionDuration {
    #[allow(dead_code)]
    pub fn to_ticks(self, clip_length: Tick, meter: Meter) -> Tick {
        match self {
            Self::ClipLoops(loops) => {
                Tick(clip_length.0.max(1).saturating_mul(i64::from(loops.max(1))))
            }
            Self::BarsBeats { bars, beats } => {
                if bars == 0 && beats == 0 {
                    Tick(clip_length.0.max(1))
                } else {
                    let bar_ticks = meter.bar().0.saturating_mul(i64::from(bars));
                    let beat_ticks = meter.beat().0.saturating_mul(i64::from(beats));
                    Tick(bar_ticks.saturating_add(beat_ticks).max(1))
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn validate(self) -> Result<()> {
        match self {
            Self::ClipLoops(0) => {
                Err(Error::InvariantViolation(InvariantViolation::LauncherSlot))
            }
            Self::BarsBeats { bars: 0, beats: 0 } => {
                Err(Error::InvariantViolation(InvariantViolation::LauncherSlot))
            }
            _ => Ok(()),
        }
    }
}

/// Dual A/B weighted Follow Action configuration for a launcher clip slot.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FollowAction {
    pub enabled: bool,
    pub action_a: FollowActionKind,
    pub action_b: FollowActionKind,
    pub chance_a: f32,
    pub chance_b: f32,
    pub duration: FollowActionDuration,
}

impl Default for FollowAction {
    fn default() -> Self {
        Self {
            enabled: false,
            action_a: FollowActionKind::None,
            action_b: FollowActionKind::None,
            chance_a: 1.0,
            chance_b: 0.0,
            duration: FollowActionDuration::ClipLoops(1),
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
        duration: FollowActionDuration,
    ) -> Self {
        Self {
            enabled: action_a != FollowActionKind::None || action_b != FollowActionKind::None,
            action_a,
            action_b,
            chance_a,
            chance_b,
            duration,
        }
        .sanitized()
    }

    #[allow(dead_code)]
    pub fn sanitized(mut self) -> Self {
        let clean = |v: f32| -> f32 {
            if !v.is_finite() || v <= 0.0 {
                0.0
            } else {
                v
            }
        };
        self.chance_a = clean(self.chance_a);
        self.chance_b = clean(self.chance_b);
        self
    }

    #[allow(dead_code)]
    pub fn validate(&self) -> Result<()> {
        if !self.chance_a.is_finite()
            || self.chance_a < 0.0
            || !self.chance_b.is_finite()
            || self.chance_b < 0.0
        {
            return Err(Error::InvariantViolation(InvariantViolation::LauncherSlot));
        }
        self.duration.validate()
    }

    #[allow(dead_code)]
    pub fn probability_a(&self) -> f32 {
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
            0.0
        } else {
            (a / total).clamp(0.0, 1.0)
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

/// Bitwig-style per-note Occurrence condition evaluated on each loop pass.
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

/// Bitwig-style Recurrence bitmask over a repeating cycle of `1..=32` loop passes.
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

/// Bitwig-style note Repeats / ratchet operator specification.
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

/// Per-cycle generative operator bundle (`Chance`, `Occurrence`, `Recurrence`, `Repeats`).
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

/// Link mode for Ableton/Bitwig-style clip automation envelopes.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipEnvelopeLinkMode {
    #[default]
    Linked,
    Unlinked,
}

/// Clip-scoped automation envelope (linked to clip length or unlinked with independent loop length).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub struct ClipEnvelope {
    pub target: Target,
    pub link_mode: ClipEnvelopeLinkMode,
    pub length: Tick,
    pub points: Vec<LanePoint>,
    pub curves: CurveLaneExt,
}

impl ClipEnvelope {
    #[allow(dead_code)]
    pub fn validate(&self) -> Result<()> {
        if self.length.0 < 1 || self.length.0 > MAX_TIME {
            return Err(Error::LimitExceeded("clip envelope length"));
        }
        let mut prev: Option<Tick> = None;
        for point in &self.points {
            if !(0..self.length.0).contains(&point.tick.0) {
                return Err(Error::InvariantViolation(InvariantViolation::LaneTick));
            }
            if prev.is_some_and(|tick| tick >= point.tick) {
                return Err(Error::InvariantViolation(InvariantViolation::LaneOrder));
            }
            prev = Some(point.tick);
        }
        self.curves.validate()
    }

    /// Materializes this clip envelope onto an arranger clip span `[dest_start, dest_start + clip_length)`.
    #[allow(dead_code)]
    pub fn project_to_arranger(
        &self,
        source_track: TrackId,
        dest_track: TrackId,
        dest_start: Tick,
        clip_length: Tick,
    ) -> (Target, Vec<LanePoint>, CurveLaneExt) {
        let dest_target = match &self.target {
            Target::Gain(t) if *t == source_track => Target::Gain(dest_track),
            Target::Pan(t) if *t == source_track => Target::Pan(dest_track),
            other => other.clone(),
        };
        let span = clip_length.0.max(1);
        let tile = match self.link_mode {
            ClipEnvelopeLinkMode::Linked => span,
            ClipEnvelopeLinkMode::Unlinked => self.length.0.max(1),
        };
        let mut points: Vec<LanePoint> = Vec::new();
        let mut curves = CurveLaneExt::default();
        let mut offset = 0_i64;
        while offset < span {
            for point in &self.points {
                if point.tick.0 < 0 || point.tick.0 >= tile {
                    continue;
                }
                let local = offset.saturating_add(point.tick.0);
                if local >= span {
                    break;
                }
                let abs_tick = Tick(dest_start.0.saturating_add(local).min(MAX_TIME));
                if let Some(last) = points.last_mut() {
                    if last.tick == abs_tick {
                        *last = LanePoint {
                            tick: abs_tick,
                            ..*point
                        };
                        continue;
                    }
                }
                points.push(LanePoint {
                    tick: abs_tick,
                    ..*point
                });
            }
            for (&seg_tick, &curve) in &self.curves.segments {
                if seg_tick.0 < 0 || seg_tick.0 >= tile {
                    continue;
                }
                let local = offset.saturating_add(seg_tick.0);
                if local >= span {
                    break;
                }
                let abs_tick = Tick(dest_start.0.saturating_add(local).min(MAX_TIME));
                curves.segments.insert(abs_tick, curve);
            }
            if self.link_mode == ClipEnvelopeLinkMode::Linked {
                break;
            }
            offset = offset.saturating_add(tile);
        }
        (dest_target, points, curves)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LauncherSlot {
    pub track: TrackId,
    pub scene: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherClip {
    Audio(Clip),
    Notes(NoteClip),
}

impl LauncherClip {
    pub fn id(&self) -> ClipId {
        match self {
            Self::Audio(clip) => clip.id,
            Self::Notes(clip) => clip.id,
        }
    }

    pub(crate) fn notes(&self) -> &[Note] {
        match self {
            Self::Audio(_) => &[],
            Self::Notes(clip) => clip.notes(),
        }
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.id().0).chain(self.notes().iter().map(|note| note.id.0))
    }
}

impl Project {
    pub fn launcher_slots(&self) -> &BTreeMap<LauncherSlot, LauncherClip> {
        &self.launcher_slots
    }

    pub fn launcher_on_track(
        &self,
        track: TrackId,
    ) -> impl Iterator<Item = (LauncherSlot, &LauncherClip)> {
        let first = LauncherSlot { track, scene: 0 };
        let last = LauncherSlot {
            track,
            scene: u32::MAX,
        };
        self.launcher_slots
            .range(first..=last)
            .map(|(&slot, clip)| (slot, clip))
    }

    pub(crate) fn validate_launcher_clip(
        &self,
        slot: LauncherSlot,
        clip: &LauncherClip,
    ) -> Result<()> {
        if !self.index.contains_key(&slot.track) {
            return Err(Error::MissingTrack(slot.track));
        }
        let (track, start) = match clip {
            LauncherClip::Audio(clip) => {
                let asset = self
                    .assets
                    .get(&clip.asset)
                    .ok_or(Error::MissingAsset(clip.asset))?;
                validate_source_range(clip, asset)?;
                clip.checked_stretch_end()?;
                (clip.track, clip.start)
            }
            LauncherClip::Notes(clip) => {
                check_clip_span(Tick::ZERO, clip.length)?;
                check_rows(clip.notes())?;
                (clip.track, clip.start)
            }
        };
        if track != slot.track || start != Tick::ZERO {
            return Err(Error::InvariantViolation(InvariantViolation::LauncherSlot));
        }
        Ok(())
    }

    pub(crate) fn apply_launcher_edit(
        &mut self,
        slot: LauncherSlot,
        clip: Option<LauncherClip>,
    ) -> Result<Edit> {
        if !self.index.contains_key(&slot.track) {
            return Err(Error::MissingTrack(slot.track));
        }
        if let Some(clip) = &clip {
            self.validate_launcher_clip(slot, clip)?;
            let old = self.launcher_slots.get(&slot);
            if old.is_none() && self.launcher_slots.len() >= MAX_LAUNCHER_SLOTS {
                return Err(Error::LimitExceeded("launcher slots"));
            }
            let replaced = old.map_or(0, |clip| clip.notes().len());
            let count = self.note_clip_count()
                + usize::from(matches!(clip, LauncherClip::Notes(_)))
                - usize::from(matches!(old, Some(LauncherClip::Notes(_))));
            let notes = self.note_count() - replaced + clip.notes().len();
            check_note_counts(count, clip.notes().len(), notes)?;
            self.validate_restore_id(clip.id().0)?;
            if self
                .note_clips
                .values()
                .any(|arranged| arranged.notes().iter().any(|note| note.id.0 == clip.id().0))
            {
                return Err(Error::DuplicateId { id: clip.id().0 });
            }
            self.check_new_note_ids(clip.notes(), None, Some(clip.id()))?;
        }
        let old = match clip {
            Some(clip) => {
                self.launcher_ids.extend(clip.ids());
                self.launcher_slots.insert(slot, clip)
            }
            None => self.launcher_slots.remove(&slot),
        };
        for id in old.iter().flat_map(LauncherClip::ids) {
            self.launcher_ids.remove(&id);
        }
        Ok(Edit::LauncherSlot { slot, clip: old })
    }

    pub(crate) fn copy_to_launcher(&mut self, source: ClipId, slot: LauncherSlot) -> Result<Step> {
        let next = self.next_id;
        let result = self
            .copy_launcher_clip(source, slot.track)
            .and_then(|clip| {
                let inverse = self.apply_launcher_edit(slot, Some(clip.clone()))?;
                let forward = Edit::LauncherSlot {
                    slot,
                    clip: Some(clip),
                };
                Ok(owned_step(slot.track, forward, inverse))
            });
        if result.is_err() {
            self.next_id = next;
        }
        result
    }

    /// Copies a clip to a launcher slot while preserving mix props, warp spec, color, and note expressions.
    #[allow(dead_code)]
    pub(crate) fn copy_to_launcher_with_metadata(
        &mut self,
        source: ClipId,
        slot: LauncherSlot,
    ) -> Result<Vec<Step>> {
        let next = self.next_id;
        let orig_note_ids: Vec<NoteId> = self
            .note_clip(source)
            .map(|clip| clip.notes().iter().map(|note| note.id).collect())
            .unwrap_or_default();
        let main_step = self.copy_to_launcher(source, slot)?;
        let (new_id, new_note_ids): (ClipId, Vec<NoteId>) = match &main_step.forward {
            Edit::LauncherSlot {
                clip: Some(LauncherClip::Audio(clip)),
                ..
            } => (clip.id, Vec::new()),
            Edit::LauncherSlot {
                clip: Some(LauncherClip::Notes(clip)),
                ..
            } => (clip.id, clip.notes().iter().map(|note| note.id).collect()),
            _ => unreachable!("copy_to_launcher produces LauncherSlot(Some(_))"),
        };
        let mut steps = vec![main_step];
        let apply_meta = |project: &mut Project, steps: &mut Vec<Step>| -> Result<()> {
            if let Some(&props) = project.clip_mix_props(source) {
                let forward = Edit::SetClipMixProps {
                    clip: new_id,
                    props: Some(props),
                };
                let inverse = forward.apply(project)?;
                steps.push(owned_step(slot.track, forward, inverse));
            }
            if let Some(warp) = project.clip_warp_spec(source).cloned() {
                let forward = Edit::SetClipWarpSpec {
                    clip: new_id,
                    warp: Some(warp),
                };
                let inverse = forward.apply(project)?;
                steps.push(owned_step(slot.track, forward, inverse));
            }
            if let Some(color) = project.clip_color(source) {
                let forward = Edit::SetClipColor {
                    clip: new_id,
                    color: Some(color),
                };
                let inverse = forward.apply(project)?;
                steps.push(owned_step(slot.track, forward, inverse));
            }
            for (orig_nid, new_nid) in orig_note_ids.into_iter().zip(new_note_ids) {
                if let Some(expr) = project.note_expression(orig_nid).cloned() {
                    let forward = Edit::SetNoteExpression {
                        note: new_nid,
                        expression: Some(expr),
                    };
                    let inverse = forward.apply(project)?;
                    steps.push(step(forward, inverse));
                }
            }
            Ok(())
        };
        if let Err(err) = apply_meta(self, &mut steps) {
            for done in steps.iter().rev() {
                let _ = done.inverse.apply(self);
            }
            self.next_id = next;
            return Err(err);
        }
        Ok(steps)
    }

    fn copy_launcher_clip(&mut self, source: ClipId, track: TrackId) -> Result<LauncherClip> {
        if let Some(clip) = self.clips.get(&source).copied() {
            let id = ClipId(self.allocate_id()?);
            return Ok(LauncherClip::Audio(Clip {
                id,
                track,
                start: Tick::ZERO,
                ..clip
            }));
        }
        let clip = self
            .note_clip(source)
            .cloned()
            .ok_or(Error::MissingClip(source))?;
        self.allocate_note_clip_copy(clip, track, Tick::ZERO)
            .map(LauncherClip::Notes)
    }

    pub(crate) fn arranger_copy(
        &self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
    ) -> Result<Command> {
        let clip = self
            .launcher_slots
            .get(&slot)
            .ok_or(Error::MissingLauncherSlot(slot))?;
        let new_clip_id = ClipId(self.next_id);
        match clip {
            LauncherClip::Audio(clip) => {
                let mut commands = vec![Command::DuplicateAudioClip {
                    id: clip.id,
                    track,
                    start,
                }];
                if let Some(&props) = self.clip_mix_props(clip.id) {
                    commands.push(Command::SetClipMixProps {
                        clip: new_clip_id,
                        props: Some(props),
                    });
                }
                if let Some(warp) = self.clip_warp_spec(clip.id) {
                    commands.push(Command::SetClipWarpSpec {
                        clip: new_clip_id,
                        warp: Some(warp.clone()),
                    });
                }
                if let Some(color) = self.clip_color(clip.id) {
                    commands.push(Command::SetClipColor {
                        clip: new_clip_id,
                        color: Some(color),
                    });
                }
                if commands.len() == 1 {
                    Ok(commands.pop().expect("single command"))
                } else {
                    Ok(Command::Batch(commands))
                }
            }
            LauncherClip::Notes(clip) => {
                let mut commands = vec![
                    Command::AddNoteClip {
                        track,
                        start,
                        length: clip.length,
                    },
                    Command::AddNotes {
                        clip: new_clip_id,
                        notes: clip
                            .notes()
                            .iter()
                            .map(|note| NewNote {
                                start: note.start,
                                length: note.length,
                                key: note.key,
                                velocity: note.velocity,
                            })
                            .collect(),
                    },
                ];
                if let Some(&props) = self.clip_mix_props(clip.id) {
                    commands.push(Command::SetClipMixProps {
                        clip: new_clip_id,
                        props: Some(props),
                    });
                }
                if let Some(color) = self.clip_color(clip.id) {
                    commands.push(Command::SetClipColor {
                        clip: new_clip_id,
                        color: Some(color),
                    });
                }
                for (index, note) in clip.notes().iter().enumerate() {
                    if let Some(expr) = self.note_expression(note.id) {
                        commands.push(Command::SetNoteExpression {
                            note: NoteId(new_clip_id.0 + 1 + index as u64),
                            expression: Some(expr.clone()),
                        });
                    }
                }
                Ok(Command::Batch(commands))
            }
        }
    }

    /// Copies a launcher slot to the arranger while preserving clip metadata and materializing
    /// linked or unlinked clip automation envelopes into track automation lanes.
    #[allow(dead_code)]
    pub fn arranger_copy_with_envelopes(
        &self,
        slot: LauncherSlot,
        track: TrackId,
        start: Tick,
        envelopes: &[ClipEnvelope],
    ) -> Result<Command> {
        let base = self.arranger_copy(slot, track, start)?;
        if envelopes.is_empty() {
            return Ok(base);
        }
        let clip_length = self
            .launcher_length(slot)
            .ok_or(Error::MissingLauncherSlot(slot))?;
        let mut commands = match base {
            Command::Batch(cmds) => cmds,
            single => vec![single],
        };
        let span_end = Tick(start.0.saturating_add(clip_length.0).min(MAX_TIME));
        for env in envelopes {
            env.validate()?;
            let (dest_target, points, curves) =
                env.project_to_arranger(slot.track, track, start, clip_length);
            if !points.is_empty() {
                if let Some(existing) = self.lanes_of_target(&dest_target).next() {
                    let remove_start = existing.points().partition_point(|p| p.tick < start);
                    let remove_end = existing.points().partition_point(|p| p.tick < span_end);
                    commands.push(Command::EditLane {
                        id: existing.id,
                        remove: Range {
                            start: remove_start,
                            end: remove_end,
                        },
                        insert: points,
                    });
                } else {
                    commands.push(Command::AddLane {
                        target: dest_target.clone(),
                        points,
                    });
                }
            }
            for (tick, curve) in curves.segments {
                commands.push(Command::SetSegmentCurve {
                    target: dest_target.clone(),
                    tick,
                    curve: Some(curve),
                });
            }
        }
        Ok(Command::Batch(commands))
    }

    pub fn launcher_length(&self, slot: LauncherSlot) -> Option<Tick> {
        match self.launcher_slots.get(&slot)? {
            LauncherClip::Audio(clip) => self.checked_end(clip, &mut RateViews::default()).ok(),
            LauncherClip::Notes(clip) => Some(clip.length),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::production::SegmentCurve;
    use crate::{
        load_from_str, required_reader, save_to_string, validate_project, ClipMixProps,
        ClipWarpSpec, History, NoteExpression, Shape, WarpPin, WarpStretchMode,
    };

    #[test]
    fn launcher_files_require_their_reader_and_validate_references_atomically() {
        let mut project = Project::new();
        let track = project.add_track("Audio").unwrap();
        let asset = project
            .add_asset("audio/shared.wav", "a".repeat(64), 1, 48_000, 3_000)
            .unwrap();
        let clip = project.add_clip(track, asset, Tick(120), 200, 500).unwrap();
        let slot = LauncherSlot { track, scene: 14 };
        let mut history = History::new();
        let copy = Command::CopyToLauncher { clip, slot };
        let bad = Command::CopyToLauncher {
            clip,
            slot: LauncherSlot {
                track: TrackId(99),
                scene: 0,
            },
        };
        let before = save_to_string(&project);
        assert!(history
            .do_(&mut project, Command::Batch(vec![copy.clone(), bad]))
            .is_err());
        assert_eq!(save_to_string(&project), before);
        history.do_(&mut project, copy).unwrap();
        history
            .do_(&mut project, Command::RemoveClip { id: clip })
            .unwrap();
        assert!(
            matches!(project.apply(Command::RemoveAsset { id: asset }), Err(Error::AssetInUse(id)) if id == asset)
        );
        assert_eq!(required_reader(&project), 4);
        let serialized = save_to_string(&project);
        let loaded = load_from_str(&serialized).unwrap();
        assert_eq!(loaded, project);
        validate_project(&loaded).unwrap();
        let downgraded = serialized.replace("\"min_reader\": 4", "\"min_reader\": 3");
        assert!(matches!(
            load_from_str(&downgraded),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
        let duplicate = serialized.replace("\"id\": 4,", "\"id\": 2,");
        assert!(matches!(
            load_from_str(&duplicate),
            Err(Error::DuplicateId { id: 2 })
        ));
        assert!(history.undo(&mut project).unwrap());
        assert!(history.undo(&mut project).unwrap());
        assert_eq!(required_reader(&project), 1);
    }

    #[test]
    fn three_state_arbitration_transitions_and_return_to_arranger() {
        let t1 = TrackId(1);
        let t2 = TrackId(2);
        let mut arb = LauncherArbitration::default();
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Arranger);
        assert_eq!(arb.overridden_count(), 0);

        // Launch on t1 (quantized -> queued until committed)
        arb.launch_clip(t1, 0, false);
        assert_eq!(arb.track(t1).owner, TrackArbitrationOwner::Arranger);
        assert_eq!(
            arb.track(t1).queued,
            Some(TrackArbitrationOwner::Launcher { scene: 0 })
        );
        assert!(arb.track(t1).is_overridden());
        assert_eq!(arb.commit_all(), 1);
        assert_eq!(
            arb.track(t1).owner,
            TrackArbitrationOwner::Launcher { scene: 0 }
        );

        // t2 stays in Arranger -> project arbitration is Mixed
        arb.return_to_arranger(t2, true);
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Mixed);

        // Launching t2 switches overall owner to Launcher
        arb.launch_clip(t2, 2, true);
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Launcher);

        // Stopping t1 keeps t1 overridden (Stopped) while return_to_arranger restores Arranger
        arb.stop_track(t1, true);
        assert_eq!(arb.track(t1).owner, TrackArbitrationOwner::Stopped);
        assert!(arb.track(t1).is_overridden());
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Launcher);

        arb.return_to_arranger(t1, true);
        assert_eq!(arb.track(t1).owner, TrackArbitrationOwner::Arranger);
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Mixed);

        assert_eq!(arb.return_all_to_arranger(true), 1);
        assert_eq!(arb.overall_owner(), ArbitrationOwner::Arranger);
        assert_eq!(arb.overridden_count(), 0);
    }

    #[test]
    fn sub_bar_launch_quantization_boundaries_respect_meter_changes() {
        let triple = Meter::new(3, 4).unwrap();
        let meter_map =
            MeterMap::new(&[(Tick::ZERO, Meter::COMMON), (Tick(4 * PPQ), triple)]).unwrap();

        assert_eq!(
            LaunchQuantize::None.next_boundary_tick(Tick(123), &meter_map),
            Tick(123)
        );
        assert_eq!(
            LaunchQuantize::Sixteenth.next_boundary_tick(Tick(123), &meter_map),
            Tick(240)
        );
        assert_eq!(
            LaunchQuantize::Sixteenth.next_boundary_tick(Tick(240), &meter_map),
            Tick(480)
        );
        assert_eq!(
            LaunchQuantize::Eighth.next_boundary_tick(Tick(240), &meter_map),
            Tick(480)
        );
        assert_eq!(
            LaunchQuantize::Quarter.next_boundary_tick(Tick(960), &meter_map),
            Tick(1920)
        );
        assert_eq!(
            LaunchQuantize::Half.next_boundary_tick(Tick(100), &meter_map),
            Tick(1920)
        );
        // In 3/4 starting at 4*PPQ, Half (1920) at tick 6*PPQ clamps to next bar (7*PPQ)
        assert_eq!(
            LaunchQuantize::Half.next_boundary_tick(Tick(6 * PPQ), &meter_map),
            Tick(7 * PPQ)
        );
        assert_eq!(
            LaunchQuantize::OneBar.next_boundary_tick(Tick(PPQ), &meter_map),
            Tick(4 * PPQ)
        );
        assert_eq!(
            LaunchQuantize::TwoBars.next_boundary_tick(Tick(4 * PPQ), &meter_map),
            Tick(10 * PPQ)
        );
        assert_eq!(
            LaunchQuantize::FourBars.next_boundary_tick(Tick(4 * PPQ + 1), &meter_map),
            Tick(16 * PPQ)
        );
    }

    #[test]
    fn follow_action_dual_probability_and_duration_validation() {
        let fa = FollowAction::new(
            FollowActionKind::Next,
            75.0,
            FollowActionKind::PlayAgain,
            25.0,
            FollowActionDuration::BarsBeats { bars: 2, beats: 1 },
        );
        assert!(fa.validate().is_ok());
        assert!((fa.probability_a() - 0.75).abs() < 1e-6);
        assert_eq!(fa.select(0.0), FollowActionKind::Next);
        assert_eq!(fa.select(0.74), FollowActionKind::Next);
        assert_eq!(fa.select(0.76), FollowActionKind::PlayAgain);
        assert_eq!(
            fa.duration.to_ticks(Tick(960), Meter::COMMON),
            Tick(2 * 4 * PPQ + PPQ)
        );

        let all_kinds = [
            FollowActionKind::Next,
            FollowActionKind::Prev,
            FollowActionKind::First,
            FollowActionKind::Last,
            FollowActionKind::Any,
            FollowActionKind::Other,
            FollowActionKind::Stop,
            FollowActionKind::PlayAgain,
        ];
        for kind in all_kinds {
            let single = FollowAction::new(
                kind,
                1.0,
                FollowActionKind::None,
                0.0,
                FollowActionDuration::ClipLoops(2),
            );
            assert_eq!(single.select(0.5), kind);
        }
    }

    #[test]
    fn arranger_copy_preserves_audio_and_note_metadata_and_linked_unlinked_envelopes() {
        let mut project = Project::new();
        let mut history = History::new();
        let t1 = project.add_track("Audio").unwrap();
        let t2 = project.add_track("Audio 2").unwrap();
        let asset = project
            .add_asset("audio/loop.wav", "b".repeat(64), 2, 48_000, 48_000)
            .unwrap();
        let audio_clip = project.add_clip(t1, asset, Tick(0), 0, 48_000).unwrap();

        let mix_props = ClipMixProps {
            fade_in_ticks: Tick(120),
            fade_out_ticks: Tick(240),
            fade_in_curve: 0.25,
            fade_out_curve: -0.5,
            gain_db: -3.5,
            loop_enabled: true,
            loop_length_ticks: Some(Tick(1_920)),
            reverse: true,
            pitch_semitones: 5.0,
        };
        let warp_spec = ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: Tick(0),
                    locked: true,
                },
                WarpPin {
                    source_frame: 24_000,
                    song_tick: Tick(1_920),
                    locked: false,
                },
            ],
        };
        let color = [0x33, 0x99, 0xFF, 0xFF];
        project
            .set_clip_mix_props(audio_clip, Some(mix_props))
            .unwrap();
        project
            .set_clip_warp_spec(audio_clip, Some(warp_spec.clone()))
            .unwrap();
        project.set_clip_color(audio_clip, Some(color)).unwrap();

        let audio_slot = LauncherSlot { track: t1, scene: 0 };
        let steps = project
            .copy_to_launcher_with_metadata(audio_clip, audio_slot)
            .unwrap();
        assert!(!steps.is_empty());

        let linked_env = ClipEnvelope {
            target: Target::Gain(t1),
            link_mode: ClipEnvelopeLinkMode::Linked,
            length: Tick(1_920),
            points: vec![
                LanePoint {
                    tick: Tick(0),
                    value: 0.5,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(960),
                    value: 1.0,
                    shape: Shape::Hold,
                },
            ],
            curves: CurveLaneExt {
                segments: BTreeMap::from([(Tick(0), SegmentCurve::Curve { tension: 0.4 })]),
            },
        };
        let unlinked_env = ClipEnvelope {
            target: Target::Pan(t1),
            link_mode: ClipEnvelopeLinkMode::Unlinked,
            length: Tick(480),
            points: vec![
                LanePoint {
                    tick: Tick(0),
                    value: -0.5,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(240),
                    value: 0.5,
                    shape: Shape::Linear,
                },
            ],
            curves: CurveLaneExt::default(),
        };

        let copy_cmd = project
            .arranger_copy_with_envelopes(
                audio_slot,
                t2,
                Tick(3_840),
                &[linked_env, unlinked_env],
            )
            .unwrap();
        let changes = history.do_changes(&mut project, copy_cmd).unwrap();
        let copied_audio_id = ClipId(changes.created[0]);
        assert_eq!(project.clip_mix_props(copied_audio_id), Some(&mix_props));
        assert_eq!(project.clip_warp_spec(copied_audio_id), Some(&warp_spec));
        assert_eq!(project.clip_color(copied_audio_id), Some(color));

        // Linked envelope retargeted to t2 & shifted to start=3840
        let gain_target = Target::Gain(t2);
        let gain_lanes: Vec<_> = project.lanes_of_target(&gain_target).collect();
        assert_eq!(gain_lanes.len(), 1);
        assert_eq!(gain_lanes[0].points()[0].tick, Tick(3_840));
        assert_eq!(gain_lanes[0].points()[1].tick, Tick(3_840 + 960));
        assert_eq!(
            project.segment_curve(&Target::Gain(t2), Tick(3_840)),
            Some(SegmentCurve::Curve { tension: 0.4 })
        );

        // Unlinked 480-tick envelope tiled across the audio clip length
        let pan_target = Target::Pan(t2);
        let pan_lanes: Vec<_> = project.lanes_of_target(&pan_target).collect();
        assert_eq!(pan_lanes.len(), 1);
        assert!(pan_lanes[0].points().len() >= 4);
        assert_eq!(pan_lanes[0].points()[0].tick, Tick(3_840));
        assert_eq!(pan_lanes[0].points()[2].tick, Tick(3_840 + 480));

        // Note clip + NoteExpression preservation across arranger_copy
        let note_slot = LauncherSlot { track: t1, scene: 1 };
        let midi_clip = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddNoteClip {
                        track: t1,
                        start: Tick(0),
                        length: Tick(960),
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::AddNotes {
                    clip: midi_clip,
                    notes: vec![NewNote {
                        start: Tick(0),
                        length: Tick(480),
                        key: 60,
                        velocity: 100,
                    }],
                },
            )
            .unwrap();
        let src_note_id = project.note_clip(midi_clip).unwrap().notes()[0].id;
        let expr = NoteExpression {
            chance: 0.65,
            timbre: 0.8,
            pitch_bend_cents: 120.0,
            ..NoteExpression::default()
        };
        project
            .set_note_expression(src_note_id, Some(expr.clone()))
            .unwrap();
        project.set_clip_mix_props(midi_clip, Some(mix_props)).unwrap();
        project.set_clip_color(midi_clip, Some(color)).unwrap();
        project
            .copy_to_launcher_with_metadata(midi_clip, note_slot)
            .unwrap();

        let copy_notes_changes = history
            .do_changes(
                &mut project,
                Command::CopyToArranger {
                    slot: note_slot,
                    track: t2,
                    start: Tick(1_920),
                },
            )
            .unwrap();
        let copied_note_clip_id = ClipId(copy_notes_changes.created[0]);
        assert_eq!(project.clip_mix_props(copied_note_clip_id), Some(&mix_props));
        assert_eq!(project.clip_color(copied_note_clip_id), Some(color));
        let copied_note_id = project
            .note_clip(copied_note_clip_id)
            .unwrap()
            .notes()[0]
            .id;
        assert_eq!(project.note_expression(copied_note_id), Some(&expr));
        validate_project(&project).unwrap();
    }
}
