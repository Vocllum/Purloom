use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_devices::{Event, EventKind, StereoEffect};

use crate::bus::{BusState, ClipMap};
use crate::graph::{BeatMap, GraphPlan, LaneTable, LiveHandle, EVENT_CAP_GLOBAL};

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

/// `fade_in` and `fade_out` are linear gain ramps in frames over the first and last frames of the clip.
#[derive(Clone, Debug)]
pub struct PlanClip {
    pub pcm: Arc<Pcm>,
    pub start: i64,
    pub pcm_start: u64,
    pub frames: u64,
    pub fade_in: u32,
    pub fade_out: u32,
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

/// Note events of one bus ordered by frame, and the frame each note was released at by note id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventTable {
    pub events: Box<[PlanNoteEvent]>,
    pub offs: Box<[(u64, i64)]>,
}

/// Gain and pan lane tables of one bus, the manual values they replace when only one of them exists, and whether the track is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct BusLanes {
    pub tables: [Option<LaneTable>; 2],
    pub base: [f32; 2],
    pub audible: bool,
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
    pub lanes: Option<BusLanes>,
    pub target: [f32; 2],
    pub(crate) feed: Vec<Event>,
    pub(crate) staged: Vec<Event>,
}

impl PlanBus {
    pub fn new(
        id: u64,
        clips: Vec<PlanClip>,
        chain: Vec<Box<dyn StereoEffect>>,
        target: [f32; 2],
    ) -> Result<Self, PlanError> {
        check_target(target)?;
        let clips = clips.into_boxed_slice();
        let map = ClipMap::build(&clips)?;
        Ok(Self {
            id,
            clips,
            map,
            chain,
            graph: None,
            live: None,
            events: EventTable::default(),
            lanes: None,
            target,
            feed: Vec::new(),
            staged: Vec::new(),
        })
    }

    pub fn with_graph(mut self, graph: Box<GraphPlan>, live: LiveHandle) -> Self {
        self.graph = Some(graph);
        self.live = Some(live);
        self.feed = Vec::with_capacity(EVENT_CAP_GLOBAL);
        self.staged = Vec::with_capacity(EVENT_CAP_GLOBAL);
        self
    }

    pub(crate) fn with_lanes(mut self, lanes: BusLanes) -> Self {
        self.lanes = Some(lanes);
        self
    }

    pub(crate) fn sanitized(&self) -> u64 {
        self.graph
            .as_deref()
            .map_or(0, |graph| graph.stats().sanitized)
    }

    pub(crate) fn validate(&self) -> Result<(), PlanError> {
        check_target(self.target)?;
        if ClipMap::build(&self.clips)? != self.map {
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

/// Per-track notes in sample frames, sorted by start, and audio buses.
#[derive(Debug)]
pub struct RenderPlan {
    pub(crate) tracks: Vec<PlanTrack>,
    pub(crate) cursors: Vec<usize>,
    pub(crate) buses: Box<[PlanBus]>,
    pub(crate) bus_state: Box<[BusState]>,
    pub(crate) bus_order: Box<[u32]>,
    pub(crate) beats: BeatMap,
    pub(crate) rate: Option<u32>,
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
            bus_state: Box::new([]),
            bus_order: Box::new([]),
            beats: BeatMap::new(Vec::new()),
            rate: None,
        }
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
        self.bus_state = buses.iter().map(|bus| BusState::new(bus.target)).collect();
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

    /// Real-time: O(buses of both plans) plus the graph adopts, no allocation.
    pub(crate) fn inherit_from(&mut self, previous: &mut RenderPlan, fade_frames: u32) -> u64 {
        let (mut old, mut new, mut carried) = (0, 0, 0_u64);
        while old < previous.bus_order.len() && new < self.bus_order.len() {
            let (before, after) = (
                previous.bus_order[old] as usize,
                self.bus_order[new] as usize,
            );
            match previous.buses[before].id.cmp(&self.buses[after].id) {
                Ordering::Less => old += 1,
                Ordering::Greater => new += 1,
                Ordering::Equal => {
                    let mut state = previous.bus_state[before];
                    state.retarget(self.buses[after].target, fade_frames);
                    if self.buses[after].lanes.is_some() && previous.buses[before].lanes.is_none() {
                        state.fade_in(fade_frames);
                    }
                    self.bus_state[after] = state;
                    let moved = adopt_bus(&mut self.buses[after], &mut previous.buses[before]);
                    carried = carried.saturating_add(moved);
                    old += 1;
                    new += 1;
                }
            }
        }
        carried
    }

    /// Real-time: O(log buses) plus one graph adopt, no allocation.
    pub(crate) fn exchange_bus(&mut self, incoming: &mut PlanBus, fade_frames: u32) -> Option<u64> {
        let at = self.index_of(incoming.id)?;
        let moved = adopt_bus(incoming, &mut self.buses[at]);
        std::mem::swap(&mut self.buses[at], incoming);
        let target = self.buses[at].target;
        self.bus_state[at].retarget(target, fade_frames);
        if self.buses[at].lanes.is_some() && incoming.lanes.is_none() {
            self.bus_state[at].fade_in(fade_frames);
        }
        Some(incoming.sanitized().saturating_sub(moved))
    }

    /// Real-time: O(log buses), no allocation.
    pub(crate) fn retarget_bus(&mut self, id: u64, target: [f32; 2], fade_frames: u32) -> bool {
        let Some(at) = self.index_of(id) else {
            return false;
        };
        self.bus_state[at].retarget(target, fade_frames);
        true
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        let order = &self.bus_order;
        let found = order.binary_search_by_key(&id, |&index| self.buses[index as usize].id);
        found.ok().map(|at| order[at] as usize)
    }
}

fn adopt_bus(new: &mut PlanBus, old: &mut PlanBus) -> u64 {
    match (new.graph.as_deref_mut(), old.graph.as_deref_mut()) {
        (Some(new), Some(old)) => {
            let healed = old.stats().sanitized;
            new.adopt(old);
            healed
        }
        _ => 0,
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
