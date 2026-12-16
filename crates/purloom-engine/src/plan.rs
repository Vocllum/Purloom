use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_devices::{Event, EventKind, StereoEffect};

use crate::bus::{carry_staged, lane_target, release_unheld, steady_target, BusState, ClipMap};
use crate::bus_peaks::BusPeakWriter;
use crate::cue::CuePlan;
use crate::graph::{BeatMap, GraphPlan, LaneTable, LiveHandle, EVENT_CAP_GLOBAL};
use crate::launcher::{LaunchGrid, Launcher, LauncherReport};
use crate::mix::BusMix;
use crate::pdc::{DelayPlan, GraphCompileSummary};
use crate::pdc_delay::{adopt_delay_slot, PdcDelay};
use crate::plugin_node::HostedPluginSlot;
use crate::scheduler::DagLevels;
use crate::warp_player::{ClipWarpSource, WarpedAudioPlayer};

pub(crate) const MIX_BLOCK_FRAMES: usize = 1024;

pub const MAX_PLAN_FRAMES: i64 = 1 << 40;
pub const MAX_OVERLAP: usize = 16;
pub const MIN_ENGINE_RATE: u32 = 8_000;
pub const MAX_ENGINE_RATE: u32 = 384_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Instrument {
    Bell,
    Pluck,
    Pad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanNote {
    pub start: i64,
    pub length: i64,
    pub pitch: u8,
    pub velocity: f32,
}

impl PlanNote {
    pub fn end(&self) -> i64 {
        self.start.saturating_add(self.length)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanTrack {
    pub instrument: Instrument,
    pub gain: f32,
    pub pan: f32,
    pub notes: Vec<PlanNote>,
}

/// Fades use audible frames; compiled take read origins and Warp voices belong to the owning `PlanBus`.
#[derive(Clone, Debug)]
pub struct PlanClip {
    pub pcm: Arc<Pcm>,
    pub start: i64,
    pub pcm_start: u64,
    pub frames: u64,
    pub fade_in: u32,
    pub fade_out: u32,
    pub gain: f32,
    pub fade_in_curve: f32,
    pub fade_out_curve: f32,
    pub reverse: bool,
    pub loop_frames: Option<u64>,
    pub pitch_semitones: f32,
}

pub(crate) struct BusWarpClip {
    pub(crate) clip_index: u32,
    pub(crate) voice: Option<Box<WarpVoice>>,
}

pub(crate) struct WarpVoice {
    pub(crate) player: WarpedAudioPlayer<ClipWarpSource>,
    pub(crate) key: crate::warp_key::WarpKey,
    pub(crate) last_timeline: Option<i64>,
}

impl fmt::Debug for BusWarpClip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusWarpClip")
            .field("clip_index", &self.clip_index)
            .field(
                "last_timeline",
                &self.voice.as_deref().and_then(|v| v.last_timeline),
            )
            .finish()
    }
}

impl PlanClip {
    pub fn end(&self) -> i64 {
        self.start
            .saturating_add(i64::try_from(self.frames).unwrap_or(i64::MAX))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanNoteEvent {
    pub frame: i64,
    pub kind: EventKind,
    pub note: u64,
    pub key: u8,
    pub velocity: f32,
}

/// Note events ordered by frame and releases ordered by (note ID, frame), including split takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventTable {
    pub events: Box<[PlanNoteEvent]>,
    pub offs: Box<[(u64, i64)]>,
}

impl EventTable {
    pub(crate) fn off_at_or_after(&self, note: u64, frame: i64) -> Option<i64> {
        let at = self.offs.partition_point(|&end| end < (note, frame));
        let &(id, off) = self.offs.get(at)?;
        (id == note).then_some(off)
    }
}

/// Gain and pan lane tables of one bus, the manual values they replace when only one of them exists, and whether the track is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct BusLanes {
    pub tables: [Option<LaneTable>; 2],
    pub base: [f32; 2],
    pub audible: bool,
}

impl BusLanes {
    pub(crate) fn has_points(&self) -> bool {
        let mut tables = self.tables.iter().flatten();
        tables.any(|table| !table.points.is_empty())
    }
}

/// `Param` is a `ParamMap::slot` number of the bus's graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneSlot {
    Param(u32),
    Gain,
    Pan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Carried {
    pub(crate) healed: u64,
    pub(crate) staged_lost: u64,
}

pub(crate) struct CompressorTap {
    pub(crate) device_id: u64,
    pub(crate) device_idx: u16,
    pub(crate) source_idx: u16,
}

/// One track's audio: clips summed, device chain or graph, then the L/R `target` multipliers.
pub struct PlanBus {
    pub id: u64,
    pub clips: Box<[PlanClip]>,
    pub map: ClipMap,
    pub chain: Vec<Box<dyn StereoEffect>>,
    pub graph: Option<Box<GraphPlan>>,
    pub live: Option<LiveHandle>,
    pub events: EventTable,
    pub(crate) hosted_notes: Option<crate::hosted_notes::HostedNotes>,
    pub lanes: Option<BusLanes>,
    pub target: [f32; 2],
    pub(crate) feed: Vec<Event>,
    pub(crate) staged: Vec<Event>,
    pub(crate) launcher: Launcher,
    pub(crate) switches: crate::bus::clip_switch::ClipSwitches,
    pub(crate) warps: Box<[BusWarpClip]>,
    pub(crate) warp_scratch_l: Box<[f32]>,
    pub(crate) warp_scratch_r: Box<[f32]>,
    pub(crate) plugin_slots: Vec<HostedPluginSlot>,
    pub(crate) upstream_latency_frames: u32,
    pub(crate) native_insert_latency_frames: u32,
    pub(crate) compressor_taps: Box<[CompressorTap]>,
}

mod bus_alloc {
    use super::*;

    pub(super) fn new(
        id: u64,
        clips: Vec<PlanClip>,
        warps: Option<Vec<BusWarpClip>>,
        chain: Vec<Box<dyn StereoEffect>>,
        target: [f32; 2],
        hosted_feed: bool,
    ) -> Result<PlanBus, PlanError> {
        check_target(target)?;
        let capacity = if hosted_feed { EVENT_CAP_GLOBAL } else { 0 };
        let clips = clips.into_boxed_slice();
        let (warps, map, warp_scratch_l, warp_scratch_r) = match warps {
            None => (
                Box::new([]) as Box<[BusWarpClip]>,
                ClipMap::build(&clips)?,
                Box::new([]) as Box<[f32]>,
                Box::new([]) as Box<[f32]>,
            ),
            Some(mut warps) => {
                warps.sort_unstable_by_key(|warp| warp.clip_index);
                let map = ClipMap::build_with_warps(&clips, &warps)?;
                let (scratch_l, scratch_r) = if warps.is_empty() {
                    (Box::new([]) as Box<[f32]>, Box::new([]) as Box<[f32]>)
                } else {
                    (
                        vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
                        vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
                    )
                };
                (warps.into_boxed_slice(), map, scratch_l, scratch_r)
            }
        };
        let native_insert_latency_frames = chain
            .iter()
            .map(|effect| effect.latency_samples())
            .fold(0u32, u32::saturating_add);
        Ok(PlanBus {
            id,
            clips,
            map,
            chain,
            graph: None,
            live: None,
            events: EventTable::default(),
            hosted_notes: None,
            lanes: None,
            target,
            feed: Vec::with_capacity(capacity),
            staged: Vec::with_capacity(capacity),
            launcher: Launcher::default(),
            switches: Default::default(),
            warps,
            warp_scratch_l,
            warp_scratch_r,
            plugin_slots: Vec::new(),
            upstream_latency_frames: 0,
            native_insert_latency_frames,
            compressor_taps: Box::default(),
        })
    }
}

impl PlanBus {
    pub fn new(
        id: u64,
        clips: Vec<PlanClip>,
        chain: Vec<Box<dyn StereoEffect>>,
        target: [f32; 2],
    ) -> Result<Self, PlanError> {
        bus_alloc::new(id, clips, None, chain, target, false)
    }

    pub(crate) fn new_with_warps(
        id: u64,
        clips: Vec<PlanClip>,
        warps: Vec<BusWarpClip>,
        chain: Vec<Box<dyn StereoEffect>>,
        target: [f32; 2],
        hosted_feed: bool,
    ) -> Result<Self, PlanError> {
        bus_alloc::new(id, clips, Some(warps), chain, target, hosted_feed)
    }

    pub fn launcher_report(&self) -> Option<&Arc<LauncherReport>> {
        self.launcher.report()
    }

    pub fn with_graph(mut self, graph: Box<GraphPlan>, live: LiveHandle) -> Self {
        self.native_insert_latency_frames = graph.latency_samples();
        self.graph = Some(graph);
        self.live = Some(live);
        self.feed = Vec::with_capacity(EVENT_CAP_GLOBAL);
        self.staged = Vec::with_capacity(EVENT_CAP_GLOBAL);
        self
    }

    /// The compiled note routing intent, including slots inserted later by the audio thread.
    pub fn accepts_notes(&self) -> bool {
        self.hosted_notes.is_some()
            || self
                .graph
                .as_ref()
                .is_some_and(|graph| graph.accepts_notes())
    }

    pub(crate) fn hosts_notes(&self) -> bool {
        self.feed.capacity() > 0
            && self
                .plugin_slots
                .iter()
                .any(|s| s.descriptor().supports_note_input)
    }

    pub(crate) fn with_lanes(mut self, lanes: BusLanes) -> Self {
        self.lanes = Some(lanes);
        self
    }

    pub(crate) fn compressor_samples(&self) -> impl Iterator<Item = (&CompressorTap, f32)> + '_ {
        self.compressor_taps.iter().filter_map(|tap| {
            let source = usize::from(tap.source_idx);
            let gr_db = match self.graph.as_deref() {
                Some(graph) => graph.node_gr_db(source),
                None => self.chain.get(source)?.gain_reduction_db(),
            }?;
            Some((tap, gr_db))
        })
    }

    pub(crate) fn sanitized(&self) -> u64 {
        self.graph
            .as_deref()
            .map_or(0, |graph| graph.stats().sanitized)
    }

    pub(crate) fn validate(&self) -> Result<(), PlanError> {
        check_target(self.target)?;
        if ClipMap::build_with_warps(&self.clips, &self.warps)? != self.map {
            return Err(PlanError::ClipRange);
        }
        Ok(())
    }
}

impl fmt::Debug for PlanBus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlanBus")
            .field("id", &self.id)
            .field("clips", &self.clips.len())
            .field("chain", &self.chain.len())
            .field("graph", &self.graph.is_some())
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Gain,
    Pan,
    NoteStart,
    NoteLength,
    Velocity,
    Pitch,
    BusRate,
    BusGain,
    ClipRange,
    ClipFade,
    BusOverlap,
    BusIds,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gain => "track gain must be finite and not negative",
            Self::Pan => "track pan must be between -1 and 1",
            Self::NoteStart => "notes cannot start before frame 0",
            Self::NoteLength => "notes must last at least one frame",
            Self::Velocity => "note velocity must be between 0 and 1",
            Self::Pitch => "note pitch must be between 0 and 127",
            Self::BusRate => "the bus rate must be between 8000 and 384000 Hz",
            Self::BusGain => "bus multipliers must be finite and not negative",
            Self::ClipRange => {
                "a clip must lie inside its audio and the first 2^40 frames and agree with its clip map"
            }
            Self::ClipFade => "the fade-in and the fade-out of a clip must fit inside the clip together",
            Self::BusOverlap => "at most 16 clips of one bus may sound at the same frame",
            Self::BusIds => "bus ids must be unique",
        })
    }
}

impl std::error::Error for PlanError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixDest {
    Output,
    Bus(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixSendTap {
    PreFader,
    PostFader,
}

#[derive(Debug)]
pub(crate) struct CompiledSend {
    pub(crate) target_bus: u32,
    pub(crate) target_id: u64,
    pub(crate) gain: purloom_dsp::Ramp,
    pub(crate) tap: MixSendTap,
    pub(crate) enabled: bool,
    pub(crate) delay: Option<PdcDelay>,
}

impl CompiledSend {
    fn adopt(&mut self, previous: &mut Self, fade_frames: u32) {
        if !self.enabled || !previous.enabled || self.tap != previous.tap {
            return;
        }
        let target = self.gain.target();
        self.gain = previous.gain;
        if self.gain.target() != target || fade_frames == 0 {
            self.gain.set_target(target, fade_frames);
        }
        adopt_delay_slot(&mut self.delay, &mut previous.delay, fade_frames);
    }
}

#[derive(Debug)]
pub(crate) struct CompiledSidechainSend {
    pub(crate) target_bus: u32,
    pub(crate) tap: MixSendTap,
    pub(crate) delay: Option<PdcDelay>,
}

#[derive(Debug)]
pub(crate) struct BusMixRoute {
    pub(crate) id: u64,
    pub(crate) dest: MixDest,
    pub(crate) solo_safe: bool,
    pub(crate) track_muted: bool,
    pub(crate) soloed: bool,
    pub(crate) solo_safe_state: Option<BusState>,
    pub(crate) solo_safe_target: [f32; 2],
    pub(crate) root_delay: Option<PdcDelay>,
    pub(crate) edge_delay: Option<PdcDelay>,
    pub(crate) cue_delay: Option<Box<PdcDelay>>,
    pub(crate) sends: Box<[CompiledSend]>,
    pub(crate) send_order: Box<[u32]>,
    pub(crate) sidechain_sends: Box<[CompiledSidechainSend]>,
}

impl BusMixRoute {
    pub(crate) fn lane_gate(&self, lanes: &BusLanes) -> bool {
        if self.solo_safe {
            !self.track_muted
        } else {
            lanes.audible
        }
    }

    fn safe_target_at(&self, bus: &PlanBus, position: i64) -> [f32; 2] {
        bus.lanes.as_ref().map_or(self.solo_safe_target, |lanes| {
            crate::bus::lane_target_for(lanes, position, self.lane_gate(lanes))
        })
    }
}

#[derive(Debug)]
pub(crate) struct MixPlan {
    pub(crate) topo_order: Box<[u32]>,
    pub(crate) dag_levels: DagLevels,
    pub(crate) routes: Box<[BusMixRoute]>,
    pub(crate) route_order: Box<[u32]>,
    pub(crate) accum_left: Box<[Box<[f32]>]>,
    pub(crate) accum_right: Box<[Box<[f32]>]>,
    pub(crate) sc_left: Box<[Box<[f32]>]>,
    pub(crate) sc_right: Box<[Box<[f32]>]>,
    pub(crate) post_left: Box<[f32]>,
    pub(crate) post_right: Box<[f32]>,
    pub(crate) cue_left: Box<[f32]>,
    pub(crate) cue_right: Box<[f32]>,
    pub(crate) any_solo: bool,
}

impl MixPlan {
    fn has_active_delays(&self) -> bool {
        self.routes
            .iter()
            .flat_map(|route| route.root_delay.iter().chain(&route.edge_delay))
            .any(|delay| delay.delay_frames() > 0 || delay.is_crossfading())
    }
}

/// Per-track notes in sample frames, sorted by start, and audio buses.
#[derive(Debug)]
pub struct RenderPlan {
    pub(crate) tracks: Vec<PlanTrack>,
    pub(crate) cursors: Vec<usize>,
    pub(crate) buses: Box<[PlanBus]>,
    pub(crate) bus_runtime: Box<BusRuntime>,
    pub(crate) bus_order: Box<[u32]>,
    pub(crate) beats: BeatMap,
    pub(crate) launcher_grid: Option<LaunchGrid>,
    pub(crate) rate: Option<u32>,
    pub(crate) delay_plan: DelayPlan,
    pub(crate) click_delay: Option<PdcDelay>,
    pub(crate) summary: GraphCompileSummary,
    pub(crate) cue_plan: Option<CuePlan>,
    pub(crate) mix_plan: Option<Box<MixPlan>>,
    pub(crate) flat_routes: Option<Box<MixPlan>>,
}

#[derive(Debug)]
pub(crate) struct BusRuntime {
    pub(crate) state: Box<[BusState]>,
    pub(crate) peaks: Option<BusPeakWriter>,
}

impl RenderPlan {
    pub fn new(mut tracks: Vec<PlanTrack>) -> Result<Self, PlanError> {
        for track in &mut tracks {
            validate(track)?;
            track.notes.sort_by_key(|note| note.start);
        }
        let cursors = vec![0; tracks.len()];
        Ok(Self {
            tracks,
            cursors,
            ..Self::empty()
        })
    }

    pub fn empty() -> Self {
        Self {
            tracks: Vec::new(),
            cursors: Vec::new(),
            buses: Box::new([]),
            bus_runtime: Box::new(BusRuntime {
                state: Box::new([]),
                peaks: None,
            }),
            bus_order: Box::new([]),
            beats: BeatMap::new(Vec::new()),
            launcher_grid: None,
            rate: None,
            delay_plan: DelayPlan::default(),
            click_delay: None,
            summary: GraphCompileSummary::default(),
            cue_plan: None,
            mix_plan: None,
            flat_routes: None,
        }
    }

    /// A live grid with enough memory for a latency-aligned monitoring click.
    pub fn monitor_click_available(&self) -> bool {
        self.launcher_grid.is_some()
            && (self.delay_plan.total_latency_frames == 0 || self.click_delay.is_some())
    }

    /// False only when the selected track Cue mix could not reserve its latency compensation.
    pub fn monitor_cue_available(&self) -> bool {
        !self
            .cue_plan
            .as_ref()
            .is_some_and(|cue| cue.delay_budget_exceeded)
    }

    pub fn delay_plan(&self) -> &DelayPlan {
        &self.delay_plan
    }

    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }

    pub fn with_beats(mut self, beats: BeatMap) -> Self {
        self.beats = beats;
        self
    }

    pub fn beats(&self) -> &BeatMap {
        &self.beats
    }

    /// Replaces the buses; the plan is then compiled for `rate` and only runs at that rate.
    pub fn with_buses(mut self, rate: u32, buses: Vec<PlanBus>) -> Result<Self, PlanError> {
        if !(MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate) {
            return Err(PlanError::BusRate);
        }
        for bus in &buses {
            bus.validate()?;
        }
        let count = u32::try_from(buses.len()).map_err(|_| PlanError::BusIds)?;
        let mut order: Vec<u32> = (0..count).collect();
        order.sort_unstable_by_key(|&index| buses[index as usize].id);
        if order
            .windows(2)
            .any(|pair| buses[pair[0] as usize].id == buses[pair[1] as usize].id)
        {
            return Err(PlanError::BusIds);
        }
        self.bus_runtime.state = buses.iter().map(|bus| BusState::new(bus.target)).collect();
        self.bus_runtime.peaks =
            (!buses.is_empty()).then(|| BusPeakWriter::new(buses.iter().map(|bus| bus.id)));
        self.buses = buses.into_boxed_slice();
        self.bus_order = order.into_boxed_slice();
        self.rate = Some(rate);
        Ok(self)
    }

    pub fn tracks(&self) -> &[PlanTrack] {
        &self.tracks
    }

    pub fn buses(&self) -> &[PlanBus] {
        &self.buses
    }

    pub fn rate(&self) -> Option<u32> {
        self.rate
    }

    pub fn end(&self) -> i64 {
        let notes = self
            .tracks
            .iter()
            .flat_map(|track| &track.notes)
            .map(PlanNote::end)
            .max();
        let clips = self
            .buses
            .iter()
            .flat_map(|bus| bus.clips.iter())
            .map(PlanClip::end)
            .max();
        notes.max(clips).unwrap_or(0)
    }

    /// Real-time: O(buses of both plans) plus the graph adopts and the release rule of each pair, no allocation.
    pub(crate) fn inherit_from(
        &mut self,
        previous: &mut RenderPlan,
        fade_frames: u32,
        (position, launcher_frame, playing): (i64, i64, bool),
        steps: &mut u64,
    ) -> Carried {
        let (mut old, mut new, mut carried) = (0, 0, Carried::default());
        while old < previous.bus_order.len() && new < self.bus_order.len() {
            let (before, after) = (
                previous.bus_order[old] as usize,
                self.bus_order[new] as usize,
            );
            match previous.buses[before].id.cmp(&self.buses[after].id) {
                Ordering::Less => old += 1,
                Ordering::Greater => new += 1,
                Ordering::Equal => {
                    let mut state = previous.bus_runtime.state[before];
                    let (was, is) = (&previous.buses[before], &self.buses[after]);
                    carry_multipliers(&mut state, was, is, position, fade_frames);
                    self.bus_runtime.state[after] = state;
                    let moved = adopt_bus(
                        &mut self.buses[after],
                        &mut previous.buses[before],
                        (position, launcher_frame),
                        if playing { fade_frames } else { 0 },
                        steps,
                    );
                    carried.healed = carried.healed.saturating_add(moved.healed);
                    carried.staged_lost = carried.staged_lost.saturating_add(moved.staged_lost);
                    old += 1;
                    new += 1;
                }
            }
        }
        if self.mix_plan.is_none()
            && previous
                .mix_plan
                .as_deref()
                .is_some_and(MixPlan::has_active_delays)
        {
            self.mix_plan = self.flat_routes.take();
        }
        if let (Some(new_mix), Some(old_mix)) = (
            self.mix_plan.as_deref_mut(),
            previous
                .mix_plan
                .as_deref_mut()
                .or(previous.flat_routes.as_deref_mut()),
        ) {
            let (mut old_r, mut new_r) = (0, 0);
            while old_r < old_mix.route_order.len() && new_r < new_mix.route_order.len() {
                let old_idx = old_mix.route_order[old_r] as usize;
                let new_idx = new_mix.route_order[new_r] as usize;
                let (Some(old_route), Some(new_route)) = (
                    old_mix.routes.get_mut(old_idx),
                    new_mix.routes.get_mut(new_idx),
                ) else {
                    break;
                };
                match old_route.id.cmp(&new_route.id) {
                    Ordering::Less => old_r += 1,
                    Ordering::Greater => new_r += 1,
                    Ordering::Equal => {
                        adopt_delay_slot(
                            &mut new_route.root_delay,
                            &mut old_route.root_delay,
                            fade_frames,
                        );
                        adopt_delay_slot(
                            &mut new_route.edge_delay,
                            &mut old_route.edge_delay,
                            fade_frames,
                        );
                        if self.cue_plan.as_ref().is_some_and(|c| c.cues(new_idx))
                            && previous.cue_plan.as_ref().is_some_and(|c| c.cues(old_idx))
                        {
                            adopt_delay_slot(
                                &mut new_route.cue_delay,
                                &mut old_route.cue_delay,
                                fade_frames,
                            );
                        }
                        let (mut old_s, mut new_s) = (0, 0);
                        while old_s < old_route.send_order.len()
                            && new_s < new_route.send_order.len()
                        {
                            let old_si = old_route.send_order[old_s] as usize;
                            let new_si = new_route.send_order[new_s] as usize;
                            let (Some(old_send), Some(new_send)) = (
                                old_route.sends.get_mut(old_si),
                                new_route.sends.get_mut(new_si),
                            ) else {
                                break;
                            };
                            match old_send.target_id.cmp(&new_send.target_id) {
                                Ordering::Less => old_s += 1,
                                Ordering::Greater => new_s += 1,
                                Ordering::Equal => {
                                    new_send.adopt(old_send, fade_frames);
                                    old_s += 1;
                                    new_s += 1;
                                }
                            }
                        }
                        if let (true, Some(mut state)) =
                            (new_route.solo_safe, old_route.solo_safe_state)
                        {
                            let was = &previous.buses[old_idx];
                            let is = &self.buses[new_idx];
                            let target = new_route.safe_target_at(is, position);
                            let same = was.lanes.is_some()
                                && is.lanes.is_some()
                                && old_route.safe_target_at(was, position) == target;
                            if !same {
                                state.retarget(target, fade_frames);
                            }
                            new_route.solo_safe_state = Some(state);
                        }
                        old_r += 1;
                        new_r += 1;
                    }
                }
            }
        }
        carried
    }

    /// Real-time: O(log buses) plus one graph adopt and the release rule, no allocation.
    pub(crate) fn exchange_bus(
        &mut self,
        incoming: &mut PlanBus,
        fade_frames: u32,
        (position, launcher_frame, playing): (i64, i64, bool),
        steps: &mut u64,
    ) -> Option<Carried> {
        let at = self.index_of(incoming.id)?;
        incoming.upstream_latency_frames = self.buses[at].upstream_latency_frames;
        let carried = adopt_bus(
            incoming,
            &mut self.buses[at],
            (position, launcher_frame),
            if playing { fade_frames } else { 0 },
            steps,
        );
        let state = &mut self.bus_runtime.state[at];
        carry_multipliers(state, &self.buses[at], incoming, position, fade_frames);
        std::mem::swap(&mut self.buses[at], incoming);
        Some(carried)
    }

    /// Real-time: O(log buses) plus the release rule, no allocation.
    pub(crate) fn exchange_events(
        &mut self,
        bus: u64,
        incoming: &mut crate::hosted_notes::EventSwap,
        position: i64,
        steps: &mut u64,
    ) -> bool {
        let Some(target) = self.index_of(bus).and_then(|at| self.buses.get_mut(at)) else {
            return false;
        };
        std::mem::swap(&mut target.events, &mut incoming.table);
        if let Some(index) = target.hosted_notes.as_mut() {
            std::mem::swap(index, &mut incoming.notes);
        }
        if target.launcher.is_arranger() {
            release_unheld(target, position, 0, steps);
        }
        true
    }

    /// Real-time: O(log buses), no allocation; the emptied `BusLanes` it drops owns no heap block.
    pub(crate) fn exchange_lane(
        &mut self,
        bus: u64,
        slot: LaneSlot,
        mut table: Box<LaneTable>,
    ) -> (Option<Box<LaneTable>>, bool) {
        let Some(at) = self.index_of(bus) else {
            return (Some(table), false);
        };
        let (Some(target), Some(state)) =
            (self.buses.get_mut(at), self.bus_runtime.state.get_mut(at))
        else {
            return (Some(table), false);
        };
        match slot {
            LaneSlot::Param(index) => match target.graph.as_deref_mut() {
                Some(graph) if graph.has_slot(index) => (graph.set_lane(index, Some(table)), true),
                _ => (Some(table), false),
            },
            LaneSlot::Gain | LaneSlot::Pan => {
                let which = usize::from(slot == LaneSlot::Pan);
                let lanes = target.lanes.as_mut();
                let Some(held) = lanes.and_then(|lanes| lanes.tables.get_mut(which)) else {
                    return (Some(table), false);
                };
                std::mem::swap(held.get_or_insert_with(LaneTable::default), &mut *table);
                if target
                    .lanes
                    .as_ref()
                    .is_some_and(|lanes| !lanes.has_points())
                {
                    target.lanes = None;
                    state.follow_manual(target.target);
                    if let Some(route) = self
                        .mix_plan
                        .as_deref_mut()
                        .and_then(|mix| mix.routes.get_mut(at))
                    {
                        if let Some(safe) = route.solo_safe_state.as_mut() {
                            safe.follow_manual(route.solo_safe_target);
                        }
                    }
                }
                (Some(table), true)
            }
        }
    }

    /// Real-time: O(log buses), no allocation.
    pub(crate) fn retarget_bus(&mut self, id: u64, target: [f32; 2], fade_frames: u32) -> bool {
        let Some(at) = self.index_of(id) else {
            return false;
        };
        self.bus_runtime.state[at].retarget(target, fade_frames);
        true
    }

    pub(crate) fn exchange_plugins(&mut self, id: u64, slots: &mut Vec<HostedPluginSlot>) -> bool {
        let Some(at) = self.index_of(id) else {
            return false;
        };
        std::mem::swap(&mut self.buses[at].plugin_slots, slots);
        true
    }

    pub(crate) fn set_bus_mix(
        &mut self,
        id: u64,
        mix: BusMix,
        lane_frame: i64,
        fade_frames: u32,
    ) -> bool {
        let Some(at) = self.index_of(id) else {
            return false;
        };
        let bus = &mut self.buses[at];
        bus.target = mix.multipliers();
        if let Some(lanes) = &mut bus.lanes {
            if lanes.base != [mix.gain, mix.pan] || lanes.audible != mix.audible {
                let before = lane_target(lanes, lane_frame);
                lanes.base = [mix.gain, mix.pan];
                lanes.audible = mix.audible;
                let after = lane_target(lanes, lane_frame);
                if before != after {
                    self.bus_runtime.state[at].retarget(after, fade_frames);
                }
            }
        } else {
            self.bus_runtime.state[at].retarget(bus.target, fade_frames);
        }
        if let Some(mix_plan) = self.mix_plan.as_deref_mut() {
            if let Some(route) = mix_plan.routes.get_mut(at) {
                if route.solo_safe {
                    if !mix_plan.any_solo {
                        route.track_muted = !mix.audible;
                    }
                    let target = crate::mix::bus_target(
                        f64::from(mix.gain),
                        f64::from(mix.pan),
                        !route.track_muted,
                    );
                    route.solo_safe_target = target;
                    let target = route.safe_target_at(bus, lane_frame);
                    if let Some(state) = route.solo_safe_state.as_mut() {
                        state.retarget(target, fade_frames);
                    }
                }
            }
        }
        true
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        let order = &self.bus_order;
        let found = order.binary_search_by_key(&id, |&index| self.buses[index as usize].id);
        found.ok().map(|at| order[at] as usize)
    }
}

fn carry_multipliers(
    state: &mut BusState,
    old: &PlanBus,
    new: &PlanBus,
    position: i64,
    fade_frames: u32,
) {
    let target = steady_target(new, position);
    let same_lanes =
        old.lanes.is_some() && new.lanes.is_some() && steady_target(old, position) == target;
    if !same_lanes {
        state.retarget(target, fade_frames);
    }
}

fn adopt_bus(
    new: &mut PlanBus,
    old: &mut PlanBus,
    (position, launcher_frame): (i64, i64),
    clip_fade_frames: u32,
    steps: &mut u64,
) -> Carried {
    new.launcher.adopt(&mut old.launcher, clip_fade_frames);
    crate::bus::clip_switch::adopt(new, old, position, clip_fade_frames);
    if new.plugin_slots.is_empty() && !old.plugin_slots.is_empty() {
        std::mem::swap(&mut new.plugin_slots, &mut old.plugin_slots);
    }
    let healed = match (new.graph.as_deref_mut(), old.graph.as_deref_mut()) {
        (Some(new), Some(old)) => {
            let healed = old.stats().sanitized;
            new.adopt(old);
            healed
        }
        _ => 0,
    };
    let staged_lost = carry_staged(new, old);
    release_unheld(new, position, launcher_frame, steps);
    Carried {
        healed,
        staged_lost,
    }
}

pub(crate) fn check_target(target: [f32; 2]) -> Result<(), PlanError> {
    if target.iter().all(|gain| gain.is_finite() && *gain >= 0.0) {
        Ok(())
    } else {
        Err(PlanError::BusGain)
    }
}

fn validate(track: &PlanTrack) -> Result<(), PlanError> {
    if !track.gain.is_finite() || track.gain < 0.0 {
        return Err(PlanError::Gain);
    }
    if !(-1.0..=1.0).contains(&track.pan) {
        return Err(PlanError::Pan);
    }
    for note in &track.notes {
        if note.start < 0 {
            return Err(PlanError::NoteStart);
        }
        if note.length <= 0 {
            return Err(PlanError::NoteLength);
        }
        if !(0.0..=1.0).contains(&note.velocity) {
            return Err(PlanError::Velocity);
        }
        if note.pitch > 127 {
            return Err(PlanError::Pitch);
        }
    }
    Ok(())
}
