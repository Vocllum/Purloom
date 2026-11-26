use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use purloom_audio_io::{channels_dropped, AssetFailure, AssetStore, Pcm};
use purloom_core::{
    Asset, AssetId, Clip, Device, DeviceId, EdgeFadeMode, EdgeFades, LauncherClip, Project,
    RateMap, Target, Track, TrackId,
};
use purloom_devices::ModuleRegistry;

use crate::graph::{GraphDiag, LaneTable, LiveHandle};
use crate::launcher::{CompiledSlot, Content, LaunchGrid, Launcher};
use crate::mix::{audible, bus_target};
use crate::plan::{
    BusLanes, EventTable, PlanBus, PlanClip, MAX_ENGINE_RATE, MAX_PLAN_FRAMES, MIN_ENGINE_RATE,
};
use crate::RenderPlan;

mod chain;
mod connection;
mod diagnostics;
mod events;
mod flatten;
mod graph;
mod lanes;
mod overlap;
mod seam;
mod stretch;
mod time;
mod upgrade;

pub use connection::check_connection;
pub use diagnostics::{Diagnostic, DiagnosticKind, Severity, Subject};
use events::MAX_TABLE_EVENTS;
pub use events::{compile_events, compile_events_within};
pub use flatten::flatten;
pub use graph::Budget;
pub use lanes::{compile_lanes, LanePlan};
use stretch::{Stretch, StretchPass};
pub use time::{place_clip, Placement};
pub use upgrade::{
    drum_kit, factory_def, factory_definitions, plan_expand, plan_expand_report, plan_upgrade,
    plan_upgrade_report, plan_upgrade_to, plan_upgrade_with, template_def, Dropped, Planned,
    UpgradeError,
};

const MAX_TAIL_SECONDS: u64 = 10;
pub const EDGE_FADE_MS: f64 = EdgeFades::LEGACY.length_us as f64 / 1_000.0;

#[derive(Clone, Copy)]
enum ClipFades {
    Project(EdgeFades),
    OverrideMs(f64),
}

impl ClipFades {
    fn for_slice(self, rate: u32, pcm: &Pcm, slice: Placement) -> (u32, u32) {
        let (frames, mode) = match self {
            Self::Project(fades) => (
                time::edge_fade_frames(rate, fades.length_us, slice.frames),
                fades.mode,
            ),
            Self::OverrideMs(ms) => (
                time::edge_fade_override_frames(rate, ms, slice.frames),
                EdgeFadeMode::Always,
            ),
        };
        match mode {
            EdgeFadeMode::OnDemand if frames > 0 => {
                let fade = |frame| {
                    if needs_edge_fade(pcm, frame) {
                        frames
                    } else {
                        0
                    }
                };
                (
                    fade(slice.pcm_start),
                    fade(slice.pcm_start + slice.frames - 1),
                )
            }
            EdgeFadeMode::Always | EdgeFadeMode::OnDemand => (frames, frames),
        }
    }

    fn for_launcher(self) -> Self {
        match self {
            Self::Project(fades) => Self::Project(EdgeFades {
                length_us: fades.length_us.min(EdgeFades::LEGACY.length_us),
                ..fades
            }),
            Self::OverrideMs(_) => self,
        }
    }
}

const EDGE_FADE_PEAK: f32 = 1.0 / 4_096.0;

fn needs_edge_fade(pcm: &Pcm, frame: u64) -> bool {
    let channels = usize::from(pcm.channels);
    let first = frame as usize * channels;
    let peak = pcm.samples[first..first + channels]
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0_f32, f32::max);
    peak > EDGE_FADE_PEAK
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileError {
    Rate(u32),
    UnknownTrack(TrackId),
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rate(rate) => write!(
                f,
                "the engine rate {rate} Hz is outside {MIN_ENGINE_RATE} to {MAX_ENGINE_RATE} Hz"
            ),
            Self::UnknownTrack(track) => write!(f, "the project has no track {}", track.0),
        }
    }
}

impl std::error::Error for CompileError {}

#[derive(Debug)]
pub struct Compiled {
    pub plan: RenderPlan,
    pub diagnostics: Vec<Diagnostic>,
    pub live: BTreeMap<u64, LiveHandle>,
    /// Budget bytes `TrackBuild::cost` reports for each bus in `live`.
    pub costs: BTreeMap<u64, u64>,
    pub content_end: i64,
    pub tail_frames: u64,
}

#[derive(Debug)]
pub struct TrackBuild {
    pub bus: PlanBus,
    pub live: Option<LiveHandle>,
    pub diagnostics: Vec<Diagnostic>,
    pub end: i64,
    pub tail: u64,
    /// Estimated graph runtime bytes charged, or 0 for a bypass or legacy chain.
    pub cost: u64,
    /// `end` and `tail` count toward the project's content end and tail only for a heard track.
    pub heard: bool,
}

/// Prepares clip and device audio together so that loading one cannot evict another.
pub fn prepare_assets(
    project: &Project,
    store: &mut AssetStore,
    rate: u32,
) -> Result<(), CompileError> {
    prepare(project, store, rate, false)
}

fn prepare(
    project: &Project,
    store: &mut AssetStore,
    rate: u32,
    launcher: bool,
) -> Result<(), CompileError> {
    check_rate(rate)?;
    let mut view = None;
    let mut usable = |clip: &Clip| {
        let Some(length) = clip.stretch_length else {
            return true;
        };
        let Some(asset) = project.assets().get(&clip.asset) else {
            return false;
        };
        let view = view.get_or_insert_with(|| {
            project
                .tempo_map()
                .at_rate(rate)
                .expect("the rate is valid")
        });
        Stretch::plan(project.tempo_map(), view, clip, asset, length).is_ok()
    };
    let arranger_assets: BTreeSet<_> = project
        .clips()
        .values()
        .filter(|clip| usable(clip))
        .map(|clip| clip.asset)
        .collect();
    let launcher_assets: BTreeSet<_> = if launcher {
        project
            .launcher_slots()
            .values()
            .filter_map(|clip| match clip {
                LauncherClip::Audio(clip) if usable(clip) => Some(clip.asset),
                _ => None,
            })
            .collect()
    } else {
        BTreeSet::new()
    };
    let mut device_assets = BTreeSet::new();
    for track in project.tracks() {
        collect_device_assets(&track.devices, &mut device_assets);
    }
    let launcher_only = launcher_assets
        .difference(&arranger_assets)
        .filter(|id| !device_assets.contains(id));
    let ordered = arranger_assets
        .iter()
        .chain(device_assets.difference(&arranger_assets))
        .chain(launcher_only);
    let mut held = Vec::new();
    for asset in ordered.filter_map(|id| project.assets().get(id)) {
        let pcm = if device_assets.contains(&asset.id) {
            store.ensure_verified(asset, rate).or_else(|failure| {
                if arranger_assets.contains(&asset.id) || launcher_assets.contains(&asset.id) {
                    store.get(asset, rate)
                } else {
                    Err(failure)
                }
            })
        } else {
            store.ensure(asset, rate)
        };
        held.extend(pcm.ok());
    }
    Ok(())
}

fn collect_device_assets(devices: &[Device], assets: &mut BTreeSet<AssetId>) {
    for device in devices.iter().filter(|device| device.enabled) {
        assets.extend(device.assets.values().copied());
        if let Some(suite) = &device.inner {
            collect_device_assets(&suite.nodes, assets);
        }
    }
}

/// Compiles a render plan from prepared assets without reading disk.
pub fn compile(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Result<Compiled, CompileError> {
    compile_with_event_limit(project, store, registry, rate, MAX_TABLE_EVENTS)
}

pub fn compile_live(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Result<Compiled, CompileError> {
    prepare(project, store, rate, true)?;
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
        true,
    )
}

#[doc(hidden)]
pub fn compile_with_edge_fade(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    edge_fade_ms: f64,
) -> Result<Compiled, CompileError> {
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::OverrideMs(edge_fade_ms),
        MAX_TABLE_EVENTS,
        false,
    )
}

#[doc(hidden)]
pub fn compile_with_event_limit(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    event_limit: usize,
) -> Result<Compiled, CompileError> {
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        event_limit,
        false,
    )
}

fn compile_limited(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    edge_fades: ClipFades,
    event_limit: usize,
    launcher: bool,
) -> Result<Compiled, CompileError> {
    let mut pass = Pass::new(project, store, registry, rate, edge_fades, event_limit)?;
    let mut diagnostics = Vec::new();
    let mut buses = Vec::with_capacity(project.tracks().len());
    let (mut live, mut costs) = (BTreeMap::new(), BTreeMap::new());
    let mut budget = Budget::new();
    let (mut content_end, mut tail) = (0_i64, 0_u64);
    for track in project.tracks() {
        let built = pass.build(track, &mut budget);
        if built.heard {
            content_end = content_end.max(built.end);
            tail = tail.max(built.tail);
        }
        if let Some(handle) = built.live {
            live.insert(track.id.0, handle);
            costs.insert(track.id.0, built.cost);
        }
        diagnostics.extend(built.diagnostics);
        buses.push(built.bus);
    }
    if launcher {
        for (track, bus) in project.tracks().iter().zip(&mut buses) {
            bus.launcher = pass.build_launcher(track.id, &mut diagnostics);
        }
    }
    let mut plan = RenderPlan::empty()
        .with_buses(rate, buses)
        .expect("the rate was checked and every track gives one bus with its own id")
        .with_beats(graph::beat_map(project, &pass.view));
    if launcher {
        plan.launcher_grid = Some(LaunchGrid {
            rate: pass.view,
            meter: project.meter_map().clone(),
        });
    }
    report_dangling_lanes(project, &mut diagnostics);
    diagnostics::sort(&mut diagnostics);
    Ok(Compiled {
        plan,
        diagnostics,
        live,
        costs,
        content_end,
        tail_frames: tail.min(MAX_TAIL_SECONDS * u64::from(rate)),
    })
}

/// Compiles one track against `budget`, as `compile` does for it; the track's mute and solo state reads the whole project.
pub fn compile_track(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    track: TrackId,
    budget: &mut Budget,
) -> Result<TrackBuild, CompileError> {
    let mut pass = Pass::new(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
    )?;
    let track = project
        .tracks()
        .iter()
        .find(|candidate| candidate.id == track)
        .ok_or(CompileError::UnknownTrack(track))?;
    Ok(pass.build(track, budget))
}

struct Pass<'a> {
    project: &'a Project,
    registry: &'a ModuleRegistry,
    edge_fades: ClipFades,
    view: RateMap,
    any_solo: bool,
    dangling: BTreeMap<TrackId, BTreeSet<DeviceId>>,
    lane_owners: BTreeMap<TrackId, Vec<lanes::Owned<'a>>>,
    event_limit: usize,
    sources: Sources<'a>,
}

impl<'a> Pass<'a> {
    fn new(
        project: &'a Project,
        store: &'a AssetStore,
        registry: &'a ModuleRegistry,
        rate: u32,
        edge_fades: ClipFades,
        event_limit: usize,
    ) -> Result<Self, CompileError> {
        check_rate(rate)?;
        let view = project
            .tempo_map()
            .at_rate(rate)
            .map_err(|_| CompileError::Rate(rate))?;
        Ok(Self {
            project,
            registry,
            edge_fades,
            view,
            any_solo: project.tracks().iter().any(|track| track.mix.solo),
            dangling: graph::dangling(project),
            lane_owners: lanes::by_owner(project),
            event_limit,
            sources: Sources {
                project,
                store,
                rate,
                resolved: BTreeMap::new(),
                stretches: StretchPass::default(),
            },
        })
    }

    fn build(&mut self, track: &Track, budget: &mut Budget) -> TrackBuild {
        let mut diagnostics = Vec::new();
        let placed = place_track(
            self.project,
            track,
            &self.view,
            &mut self.sources,
            &mut diagnostics,
            self.edge_fades,
        );
        let mut effects = graph::effects(
            track,
            self.registry,
            &self.sources,
            budget,
            &mut diagnostics,
        );
        let owned = self
            .lane_owners
            .get(&track.id)
            .map_or(&[][..], Vec::as_slice);
        let bus_lanes = install_lanes(&self.view, track, owned, &mut effects, &mut diagnostics);
        let owners = self.dangling.get(&track.id).into_iter().flatten();
        diagnostics.extend(
            owners.map(|&owner| {
                Diagnostic::new(Subject::Device(owner), DiagnosticKind::DanglingTarget)
            }),
        );
        let (events, cut) = if effects.graph.is_some() {
            events::compile_events_within(self.project, &self.view, track.id, self.event_limit)
        } else {
            (EventTable::default(), false)
        };
        if cut {
            let too_large = DiagnosticKind::Graph(GraphDiag::TooLarge("events"));
            diagnostics.push(Diagnostic::new(Subject::Track(track.id), too_large));
        }
        let end = placed
            .end
            .max(events.events.last().map_or(0, |last| last.frame));
        let heard = audible(self.any_solo, track.mix.solo, track.mix.mute);
        let target = bus_target(f64::from(track.mix.gain), f64::from(track.mix.pan), heard);
        let bus = PlanBus::new(track.id.0, placed.clips, effects.chain, target)
            .expect("every clip of the bus was checked against its audio and the timeline");
        let (mut bus, live) = match effects.graph {
            Some((plan, handle)) => (bus.with_graph(plan, handle.clone()), Some(handle)),
            None => (bus, None),
        };
        bus.events = events;
        if bus_lanes.iter().any(Option::is_some) {
            bus = bus.with_lanes(BusLanes {
                tables: bus_lanes,
                base: [track.mix.gain, track.mix.pan],
                audible: heard,
            });
        }
        diagnostics::sort(&mut diagnostics);
        TrackBuild {
            bus,
            live,
            diagnostics,
            end,
            tail: effects.tail,
            cost: effects.cost,
            heard,
        }
    }

    fn build_launcher(&mut self, track: TrackId, diagnostics: &mut Vec<Diagnostic>) -> Launcher {
        let edge_fades = self.edge_fades.for_launcher();
        let slots = self
            .project
            .launcher_on_track(track)
            .map(|(slot, clip)| {
                let (length, content) = match clip {
                    LauncherClip::Audio(clip) => {
                        let audio =
                            self.sources
                                .plan_clip(&self.view, clip, diagnostics, edge_fades);
                        audio.map_or((1, Content::Silent), |audio| {
                            (audio.frames as i64, Content::Audio(audio))
                        })
                    }
                    LauncherClip::Notes(clip) => {
                        let length = self.view.frame_at(clip.length).clamp(1, MAX_PLAN_FRAMES);
                        let (events, cut) =
                            events::compile_launcher_notes(clip, &self.view, self.event_limit);
                        if cut {
                            let kind =
                                DiagnosticKind::Graph(GraphDiag::TooLarge("launcher events"));
                            diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
                        }
                        (length, Content::Notes(events))
                    }
                };
                CompiledSlot {
                    id: clip.id(),
                    scene: slot.scene,
                    length,
                    content,
                }
            })
            .collect();
        Launcher::new(slots)
    }
}

fn report_dangling_lanes(project: &Project, diagnostics: &mut Vec<Diagnostic>) {
    for dangling in project.dangling_lanes() {
        let subject = match dangling.target {
            Target::Param(addr) => Subject::Device(addr.device),
            Target::Gain(track) | Target::Pan(track) => Subject::Track(track),
        };
        let found = Diagnostic::new(subject, DiagnosticKind::DanglingTarget);
        if !diagnostics.contains(&found) {
            diagnostics.push(found);
        }
    }
}

fn install_lanes(
    view: &RateMap,
    track: &Track,
    owned: &[lanes::Owned<'_>],
    effects: &mut graph::Effects,
    diagnostics: &mut Vec<Diagnostic>,
) -> [Option<LaneTable>; 2] {
    let empty = LiveHandle::empty();
    let handle = effects.graph.as_ref().map_or(&empty, |(_, handle)| handle);
    let mut lanes = lanes::compile_owned(view, track.id, owned, handle);
    if let Some((plan, _)) = effects.graph.as_mut() {
        for (slot, table) in std::mem::take(&mut lanes.params) {
            plan.set_lane(slot, Some(Box::new(table)));
        }
    }
    diagnostics.append(&mut lanes.diagnostics);
    lanes.bus
}

fn check_rate(rate: u32) -> Result<(), CompileError> {
    if (MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate) {
        Ok(())
    } else {
        Err(CompileError::Rate(rate))
    }
}

struct Source<'a> {
    asset: &'a Asset,
    pcm: Arc<Pcm>,
}

struct Sources<'a> {
    project: &'a Project,
    store: &'a AssetStore,
    rate: u32,
    resolved: BTreeMap<AssetId, Option<Source<'a>>>,
    stretches: StretchPass<'a>,
}

impl<'a> Sources<'a> {
    fn resolve(&mut self, id: AssetId, diagnostics: &mut Vec<Diagnostic>) -> Option<&Source<'a>> {
        let (project, store, rate) = (self.project, self.store, self.rate);
        self.resolved
            .entry(id)
            .or_insert_with(|| load(project, store, rate, id, diagnostics))
            .as_ref()
    }

    fn plan_clip(
        &mut self,
        view: &RateMap,
        clip: &Clip,
        diagnostics: &mut Vec<Diagnostic>,
        edge_fades: ClipFades,
    ) -> Option<PlanClip> {
        match self.clip_audio(view, clip, diagnostics) {
            Ok(audio) => audio.map(|(pcm, slice)| {
                let (fade_in, fade_out) = edge_fades.for_slice(view.rate(), &pcm, slice);
                PlanClip {
                    pcm,
                    start: slice.start,
                    pcm_start: slice.pcm_start,
                    frames: slice.frames,
                    fade_in,
                    fade_out,
                }
            }),
            Err(kind) => {
                diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
                None
            }
        }
    }

    fn clip_audio(
        &mut self,
        view: &RateMap,
        clip: &Clip,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Result<Option<(Arc<Pcm>, Placement)>, DiagnosticKind> {
        let stretch = clip
            .stretch_length
            .zip(self.project.assets().get(&clip.asset))
            .map(|(length, asset)| {
                Stretch::plan(self.project.tempo_map(), view, clip, asset, length)
            })
            .transpose()?;
        let Some(source) = self.resolve(clip.asset, diagnostics) else {
            return Ok(None);
        };
        let (asset, pcm) = (source.asset, Arc::clone(&source.pcm));
        let Some(Stretch { mut slice, map }) = stretch else {
            let slice = place_clip(view, clip, asset.sample_rate, pcm.available_frames())?;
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

struct Placed {
    clips: Vec<PlanClip>,
    end: i64,
}

fn place_track(
    project: &Project,
    track: &Track,
    view: &RateMap,
    sources: &mut Sources<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    edge_fades: ClipFades,
) -> Placed {
    let mut layers = overlap::Layers::new();
    let mut placed = Placed {
        clips: Vec::new(),
        end: 0,
    };
    for clip in &seam::merged_runs(project, track.id) {
        let subject = Subject::Clip(clip.id);
        if clip.stretch_length.is_some() && !layers.has_room(view.frame_at(clip.start)) {
            diagnostics.push(Diagnostic::new(
                subject,
                DiagnosticKind::OverlapDepthExceeded,
            ));
            continue;
        }
        let Some(audio) = sources.plan_clip(view, clip, diagnostics, edge_fades) else {
            continue;
        };
        let end = audio.end();
        if !layers.admit(audio.start, end) {
            diagnostics.push(Diagnostic::new(
                subject,
                DiagnosticKind::OverlapDepthExceeded,
            ));
            continue;
        }
        placed.end = placed.end.max(end);
        placed.clips.push(audio);
    }
    placed
}

#[cfg(test)]
mod tests {
    use purloom_core::{Meter, MeterMap, Tempo, TempoMap, Tick, PPQ};

    use super::LaunchGrid;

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
