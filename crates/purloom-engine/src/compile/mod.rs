use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use purloom_audio_io::{
    channels_dropped, AssetFailure, AssetStore, Pcm, WarpAlgorithm, WarpAnchor, WarpConfig, WarpMap,
};
use purloom_core::{
    clamp_fade_curve, Asset, AssetId, Clip, ClipId, ClipPoolId, ContainerId, Device, DeviceId,
    EdgeFadeMode, EdgeFades, LauncherClip, Project, RateMap, Target, Tick, Track, TrackId,
    TrackKind, WarpStretchMode,
};
use purloom_devices::ModuleRegistry;

use crate::bus::BusState;
use crate::cue::CuePlan;
use crate::graph::{GraphDiag, LaneTable, LiveHandle};
use crate::launcher::{CompiledSlot, Content, LaunchGrid, Launcher};
use crate::mix::{audible, bus_target};
use crate::pdc_delay::PdcDelay;
use crate::plan::{
    BusLanes, BusMixRoute, BusWarpClip, CompiledSend, EventTable, MixDest, MixPlan, PlanBus,
    PlanClip, MAX_ENGINE_RATE, MAX_PLAN_FRAMES, MIN_ENGINE_RATE, MIX_BLOCK_FRAMES,
};
use crate::warp_player::{ClipWarpSource, WarpedAudioPlayer, WarpedPlayerConfig};
use crate::RenderPlan;

mod chain;
mod connection;
mod diagnostics;
mod events;
mod flatten;
mod graph;
mod lanes;
mod overlap;
pub(crate) mod pdc;
mod seam;
mod stretch;
mod time;
mod upgrade;

pub use connection::check_connection;
pub use diagnostics::{Diagnostic, DiagnosticKind, Severity, Subject};
use events::MAX_TABLE_EVENTS;
pub use events::{compile_events, compile_events_within};
pub use flatten::flatten;
use flatten::BypassLatency;
pub use graph::Budget;
pub use lanes::{compile_lanes, LanePlan};
use pdc::{BusCompileSummary, BypassPolicy, GraphCompileSummary};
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
    pub(crate) summary: GraphCompileSummary,
}

impl Compiled {
    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }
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
    pub(crate) bypass_chain_latency: u32,
    pub(crate) summary: GraphCompileSummary,
}

impl TrackBuild {
    pub fn summary(&self) -> &GraphCompileSummary {
        &self.summary
    }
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
    compile_with_policy(
        project,
        store,
        registry,
        rate,
        BypassPolicy::LatencyPreservingBypass,
    )
}

/// Compiles a render plan using an explicit PDC `BypassPolicy`.
pub fn compile_with_policy(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    bypass_policy: BypassPolicy,
) -> Result<Compiled, CompileError> {
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
        false,
        bypass_policy,
        &BTreeMap::new(),
    )
}

/// Compiles a render plan while incorporating live hosted plugin latencies per bus into
/// the mixer DAG PDC solver (`DelayPlan` and `GraphCompileSummary`).
pub fn compile_with_plugin_latencies(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    bypass_policy: BypassPolicy,
    plugin_latencies: &BTreeMap<u64, u32>,
) -> Result<Compiled, CompileError> {
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
        false,
        bypass_policy,
        plugin_latencies,
    )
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
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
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
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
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
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
    )
}

#[allow(clippy::too_many_arguments)]
fn compile_limited(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    edge_fades: ClipFades,
    event_limit: usize,
    launcher: bool,
    bypass_policy: BypassPolicy,
    plugin_latencies: &BTreeMap<u64, u32>,
) -> Result<Compiled, CompileError> {
    let mut pass = Pass::new(
        project,
        store,
        registry,
        rate,
        edge_fades,
        event_limit,
        bypass_policy,
    )?;
    let mut diagnostics = Vec::new();
    let mut buses = Vec::with_capacity(project.tracks().len());
    let mut bypass_latencies = Vec::with_capacity(project.tracks().len());
    let (mut live, mut costs) = (BTreeMap::new(), BTreeMap::new());
    let mut budget = Budget::new();
    let (mut content_end, mut tail) = (0_i64, 0_u64);
    let mut project_summary = GraphCompileSummary {
        bypass_policy,
        ..GraphCompileSummary::default()
    };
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
        project_summary.has_audio_rate_subgraphs |= built.summary.has_audio_rate_subgraphs;
        project_summary.feedback_scc_count = project_summary
            .feedback_scc_count
            .saturating_add(built.summary.feedback_scc_count);
        project_summary
            .feedback_pairs
            .extend(built.summary.feedback_pairs.iter().copied());
        project_summary
            .nodes
            .extend(built.summary.nodes.iter().map(|(&k, v)| (k, v.clone())));
        let feedback_cut_frames = built
            .summary
            .feedback_pairs
            .iter()
            .map(|p| match p.domain {
                purloom_devices::FeedbackDomain::BlockCut { period_frames } => period_frames,
                purloom_devices::FeedbackDomain::SampleCut { .. } => 1,
            })
            .max()
            .unwrap_or(0);
        project_summary.buses.insert(
            track.id.0,
            BusCompileSummary {
                bus_id: track.id.0,
                intrinsic_latency_frames: built.summary.total_latency_frames,
                pdc_compensation_frames: 0,
                total_path_latency_frames: built.summary.total_latency_frames,
                feedback_cut_frames,
                send_delays: Vec::new(),
            },
        );
        diagnostics.extend(built.diagnostics);
        bypass_latencies.push(BypassLatency {
            wire_latencies: BTreeMap::new(),
            chain_latency_frames: built.bypass_chain_latency,
        });
        buses.push(built.bus);
    }
    if launcher {
        for (track, bus) in project.tracks().iter().zip(&mut buses) {
            bus.launcher = pass.build_launcher(track.id, &mut diagnostics);
        }
    }

    let mixer_pdc = pdc::solve_mixer_pdc(
        project,
        &buses,
        &bypass_latencies,
        plugin_latencies,
        bypass_policy,
        &mut budget,
        &mut project_summary,
        &mut diagnostics,
    );

    let cue_routing = project.cue_routing();
    let id_to_idx: BTreeMap<u64, u32> = buses
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id, i as u32))
        .collect();
    let mut cued_flags = vec![false; buses.len()];
    let mut cued_bus_indices = Vec::new();
    for track_id in &cue_routing.cued_tracks {
        if let Some(&idx) = id_to_idx.get(&track_id.0) {
            cued_flags[idx as usize] = true;
            cued_bus_indices.push(idx);
        }
    }
    let cue_output_pair = cue_routing
        .output_bus
        .and_then(|id| id_to_idx.get(&id.0).map(|_| 1u16));
    let cue_plan = (!cue_routing.is_default() || !cued_bus_indices.is_empty()).then(|| CuePlan {
        gain: cue_routing.gain,
        mute: cue_routing.mute,
        solo_exclusive: cue_routing.solo_exclusive,
        output_pair: cue_output_pair,
        cued_bus_indices: cued_bus_indices.into_boxed_slice(),
        cued_flags: cued_flags.into_boxed_slice(),
    });

    let has_hierarchy = project.tracks().iter().any(|t| {
        t.kind != TrackKind::AudioOrInstrument || t.parent_group.is_some() || !t.sends.is_empty()
    });
    let needs_mix_plan =
        has_hierarchy || mixer_pdc.delay_plan.has_delays() || !cue_routing.cued_tracks.is_empty();
    let mix_plan = if needs_mix_plan && !buses.is_empty() {
        let topo_ids = project
            .topological_mix_order()
            .unwrap_or_else(|_| project.tracks().iter().map(|t| t.id).collect());
        let topo_order: Box<[u32]> = topo_ids
            .iter()
            .filter_map(|id| id_to_idx.get(&id.0).copied())
            .collect();
        let master_idx = project
            .tracks()
            .iter()
            .position(|t| t.kind == TrackKind::Master)
            .map(|i| i as u32);
        let mut receives = vec![false; buses.len()];
        let mut routes = Vec::with_capacity(buses.len());
        for (i, track) in project.tracks().iter().enumerate() {
            let dest = if Some(i as u32) == master_idx {
                MixDest::Output
            } else if let Some(parent_idx) = track
                .parent_group
                .and_then(|id| id_to_idx.get(&id.0).copied())
            {
                receives[parent_idx as usize] = true;
                MixDest::Bus(parent_idx)
            } else if let Some(m) = master_idx {
                receives[m as usize] = true;
                MixDest::Bus(m)
            } else {
                MixDest::Output
            };
            let mut compiled_sends = Vec::new();
            for (s_i, send) in track.sends.iter().enumerate() {
                if let Some(&target_idx) = id_to_idx.get(&send.target.0) {
                    if send.enabled {
                        receives[target_idx as usize] = true;
                    }
                    let delay_frames = mixer_pdc.send_delays[i]
                        .iter()
                        .find(|&&(idx, _)| idx == s_i)
                        .map_or(0, |&(_, d)| d);
                    compiled_sends.push(CompiledSend {
                        target_bus: target_idx,
                        target_id: send.target.0,
                        gain: send.gain,
                        tap: match send.tap {
                            purloom_core::SendTap::PreFader => crate::plan::MixSendTap::PreFader,
                            purloom_core::SendTap::PostFader => crate::plan::MixSendTap::PostFader,
                        },
                        enabled: send.enabled,
                        delay: (delay_frames > 0).then(|| PdcDelay::new(delay_frames)),
                    });
                }
            }
            let solo_safe = matches!(
                track.kind,
                TrackKind::Master | TrackKind::Return | TrackKind::Group
            );
            let solo_safe_target = bus_target(
                f64::from(track.mix.gain),
                f64::from(track.mix.pan),
                !track.mix.mute,
            );
            let mut send_order: Vec<u32> = (0..compiled_sends.len() as u32).collect();
            send_order.sort_unstable_by_key(|&idx| (compiled_sends[idx as usize].target_id, idx));
            routes.push(BusMixRoute {
                id: track.id.0,
                dest,
                solo_safe,
                track_muted: track.mix.mute,
                soloed: track.mix.solo,
                solo_safe_state: solo_safe.then(|| BusState::new(solo_safe_target)),
                solo_safe_target,
                root_delay: (mixer_pdc.root_delays[i] > 0)
                    .then(|| PdcDelay::new(mixer_pdc.root_delays[i])),
                edge_delay: (mixer_pdc.edge_delays[i] > 0)
                    .then(|| PdcDelay::new(mixer_pdc.edge_delays[i])),
                sends: compiled_sends.into_boxed_slice(),
                send_order: send_order.into_boxed_slice(),
            });
        }
        let accum_left: Box<[Box<[f32]>]> = receives
            .iter()
            .map(|&recv| {
                if recv {
                    vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice()
                } else {
                    Box::new([])
                }
            })
            .collect();
        let accum_right: Box<[Box<[f32]>]> = receives
            .iter()
            .map(|&recv| {
                if recv {
                    vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice()
                } else {
                    Box::new([])
                }
            })
            .collect();
        let cue_buf_len = if cue_routing.cued_tracks.is_empty() {
            0
        } else {
            MIX_BLOCK_FRAMES
        };
        let bus_ids: Vec<u64> = buses.iter().map(|b| b.id).collect();
        let mut dag_edges: Vec<(usize, usize)> = Vec::new();
        for (i, route) in routes.iter().enumerate() {
            if let MixDest::Bus(parent_idx) = route.dest {
                let target = parent_idx as usize;
                if target != i && target < buses.len() {
                    dag_edges.push((i, target));
                }
            }
            for send in route.sends.iter() {
                if send.enabled {
                    let target = send.target_bus as usize;
                    if target != i && target < buses.len() {
                        dag_edges.push((i, target));
                    }
                }
            }
        }
        let dag_levels =
            crate::scheduler::DagLevels::build(&bus_ids, &dag_edges).unwrap_or_else(|_| {
                let seq: Vec<usize> = topo_order.iter().map(|&idx| idx as usize).collect();
                crate::scheduler::DagLevels::sequential(&bus_ids, &seq)
                    .expect("topo_order matches bus count")
            });
        let topo_order: Box<[u32]> = dag_levels
            .canonical_topo_order()
            .into_iter()
            .map(|idx| idx as u32)
            .collect();
        let mut route_order: Vec<u32> = (0..routes.len() as u32).collect();
        route_order.sort_unstable_by_key(|&idx| routes[idx as usize].id);
        Some(Box::new(MixPlan {
            topo_order,
            dag_levels,
            routes: routes.into_boxed_slice(),
            route_order: route_order.into_boxed_slice(),
            accum_left,
            accum_right,
            post_left: vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
            post_right: vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
            cue_left: vec![0.0; cue_buf_len].into_boxed_slice(),
            cue_right: vec![0.0; cue_buf_len].into_boxed_slice(),
            any_solo: pass.any_solo,
        }))
    } else {
        None
    };

    let mut plan = RenderPlan::empty()
        .with_buses(rate, buses)
        .expect("the rate was checked and every track gives one bus with its own id")
        .with_beats(graph::beat_map(project, &pass.view));
    plan.delay_plan = mixer_pdc.delay_plan;
    plan.summary = project_summary.clone();
    plan.cue_plan = cue_plan;
    plan.mix_plan = mix_plan;
    if launcher {
        plan.launcher_grid = Some(LaunchGrid {
            rate: pass.view,
            meter: project.meter_map().clone(),
        });
    }
    report_dangling_lanes(project, &mut diagnostics);
    diagnostics::sort(&mut diagnostics);
    let tail_frames = tail
        .min(MAX_TAIL_SECONDS * u64::from(rate))
        .saturating_add(u64::from(project_summary.total_latency_frames));
    Ok(Compiled {
        plan,
        diagnostics,
        live,
        costs,
        content_end,
        tail_frames,
        summary: project_summary,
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
        BypassPolicy::LatencyPreservingBypass,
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
    bypass_policy: BypassPolicy,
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
        bypass_policy: BypassPolicy,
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
            bypass_policy,
            dangling: graph::dangling(project),
            lane_owners: lanes::by_owner(project),
            event_limit,
            sources: Sources {
                project,
                store,
                rate,
                resolved: BTreeMap::new(),
                stretches: StretchPass::default(),
                pool_cache: BTreeMap::new(),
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
            self.bypass_policy,
            &mut diagnostics,
        );
        let owned = self
            .lane_owners
            .get(&track.id)
            .map_or(&[][..], Vec::as_slice);
        let bus_lanes = install_lanes(
            self.project,
            &self.view,
            track,
            owned,
            &mut effects,
            &mut diagnostics,
        );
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
        let bus = PlanBus::new_with_warps(
            track.id.0,
            placed.clips,
            placed.warps,
            effects.chain,
            target,
        )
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
            bypass_chain_latency: effects.bypass_chain_latency,
            summary: effects.summary,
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
                        let audio = self
                            .sources
                            .plan_clip(&self.view, clip, diagnostics, edge_fades)
                            .map(|(plan_clip, _)| plan_clip);
                        audio.map_or((1, Content::Silent), |audio| {
                            (audio.frames as i64, Content::Audio(audio))
                        })
                    }
                    LauncherClip::Notes(clip) => {
                        let length = self.view.frame_at(clip.length).clamp(1, MAX_PLAN_FRAMES);
                        let (events, cut) = events::compile_launcher_notes(
                            self.project,
                            clip,
                            &self.view,
                            self.event_limit,
                        );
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
    project: &Project,
    view: &RateMap,
    track: &Track,
    owned: &[lanes::Owned<'_>],
    effects: &mut graph::Effects,
    diagnostics: &mut Vec<Diagnostic>,
) -> [Option<LaneTable>; 2] {
    let empty = LiveHandle::empty();
    let handle = effects.graph.as_ref().map_or(&empty, |(_, handle)| handle);
    let mut lanes = lanes::compile_owned(project, view, track.id, owned, handle);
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

struct CachedPoolClip {
    pcm: Arc<Pcm>,
    pcm_start: u64,
    frames: u64,
}

struct Sources<'a> {
    project: &'a Project,
    store: &'a AssetStore,
    rate: u32,
    resolved: BTreeMap<AssetId, Option<Source<'a>>>,
    stretches: StretchPass<'a>,
    pool_cache: BTreeMap<(ClipPoolId, u64, i64, i64), CachedPoolClip>,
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
    ) -> Option<(PlanClip, Option<WarpedAudioPlayer<ClipWarpSource>>)> {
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
                let loop_frames = if mix.loop_enabled {
                    if let Some(len_ticks) = mix.loop_length_ticks {
                        let loop_end =
                            view.frame_at(Tick(clip.start.0.saturating_add(len_ticks.0)));
                        let frames =
                            u64::try_from(loop_end.saturating_sub(slice.start)).unwrap_or(0);
                        Some(frames.clamp(1, slice.frames))
                    } else {
                        Some(slice.frames)
                    }
                } else {
                    None
                };

                let mut warped_player = None;
                let mut timeline_frames = slice.frames;
                if clip.stretch_length.is_none() {
                    if let Some(warp_spec) = self
                        .project
                        .clip_warp_spec(clip.id)
                        .filter(|spec| spec.mode != WarpStretchMode::Off)
                    {
                        let algo = match warp_spec.mode {
                            WarpStretchMode::Off => unreachable!(),
                            WarpStretchMode::Uniform | WarpStretchMode::Polyphonic => {
                                WarpAlgorithm::Polyphonic
                            }
                            WarpStretchMode::RePitch => WarpAlgorithm::RePitch,
                            WarpStretchMode::Beats => WarpAlgorithm::Beats,
                            WarpStretchMode::Monophonic => WarpAlgorithm::Monophonic,
                            WarpStretchMode::Texture => WarpAlgorithm::Texture,
                        };
                        let nominal_bpm = self.project.tempo_map().tempo_at(clip.start).bpm();
                        let asset_rate = self
                            .project
                            .assets()
                            .get(&clip.asset)
                            .map_or(view.rate(), |asset| asset.sample_rate);
                        let source = ClipWarpSource {
                            pcm: Arc::clone(&pcm),
                            start: slice.pcm_start,
                            frames: slice.frames,
                            reverse: mix.reverse,
                        };
                        let anchors = build_warp_anchors(
                            &warp_spec.pins,
                            clip,
                            asset_rate,
                            view.rate(),
                            slice.frames,
                        );
                        let warp_map = if anchors.is_empty() {
                            WarpMap::new(view.rate(), slice.frames, nominal_bpm)
                        } else {
                            WarpMap::from_anchors(view.rate(), slice.frames, nominal_bpm, anchors)
                                .or_else(|_| WarpMap::new(view.rate(), slice.frames, nominal_bpm))
                        };
                        if let Ok(warp_map) = warp_map {
                            let mut player = WarpedAudioPlayer::new(
                                source,
                                warp_map,
                                algo,
                                WarpedPlayerConfig {
                                    warp: WarpConfig {
                                        playback_bpm: Some(nominal_bpm),
                                        pitch_semitones: mix.pitch_semitones,
                                        max_block_size: MIX_BLOCK_FRAMES,
                                        ..Default::default()
                                    },
                                    auto_play: true,
                                    ..Default::default()
                                },
                            );
                            if !warp_spec.pins.is_empty() {
                                let max_frames = (MAX_PLAN_FRAMES - slice.start).max(1) as u64;
                                timeline_frames =
                                    player.total_timeline_frames().clamp(1, max_frames);
                            }
                            if let Some(loop_len) = loop_frames {
                                player.set_loop_frames(0, loop_len.min(timeline_frames).max(1));
                            }
                            warped_player = Some(player);
                        }
                    }
                }

                let (legacy_in, legacy_out) = edge_fades.for_slice(view.rate(), &pcm, slice);
                let raw_in = if mix.fade_in_ticks.0 > 0 {
                    let f_end =
                        view.frame_at(Tick(clip.start.0.saturating_add(mix.fade_in_ticks.0)));
                    u64::try_from(f_end.saturating_sub(slice.start)).unwrap_or(0)
                } else {
                    u64::from(legacy_in)
                };
                let raw_out = if mix.fade_out_ticks.0 > 0 {
                    let clip_end_frame = slice.start.saturating_add(timeline_frames as i64);
                    let end_tick = view.tick_at(clip_end_frame);
                    let start_tick = Tick(
                        end_tick
                            .0
                            .saturating_sub(mix.fade_out_ticks.0)
                            .max(clip.start.0),
                    );
                    u64::try_from(clip_end_frame.saturating_sub(view.frame_at(start_tick)))
                        .unwrap_or(0)
                } else {
                    u64::from(legacy_out)
                };
                let fade_in = raw_in.min(timeline_frames).min(u64::from(u32::MAX)) as u32;
                let fade_out = raw_out
                    .min(timeline_frames.saturating_sub(u64::from(fade_in)))
                    .min(u64::from(u32::MAX)) as u32;

                (
                    PlanClip {
                        pcm,
                        start: slice.start,
                        pcm_start: slice.pcm_start,
                        frames: timeline_frames,
                        fade_in,
                        fade_out,
                        gain,
                        fade_in_curve,
                        fade_out_curve,
                        reverse: mix.reverse,
                        loop_frames,
                        pitch_semitones: mix.pitch_semitones,
                    },
                    warped_player,
                )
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
        if clip.stretch_length.is_none() {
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
    warps: Vec<BusWarpClip>,
    end: i64,
}

fn build_warp_anchors(
    pins: &[purloom_core::WarpPin],
    clip: &Clip,
    asset_rate: u32,
    engine_rate: u32,
    source_frames: u64,
) -> Vec<WarpAnchor> {
    if pins.is_empty() || asset_rate == 0 {
        return Vec::new();
    }
    let asset_abs = clip.source_offset > 0
        && pins
            .iter()
            .all(|pin| pin.source_frame >= clip.source_offset as u64);
    let mut anchors: Vec<WarpAnchor> = Vec::with_capacity(pins.len());
    for pin in pins {
        let native_local = if asset_abs {
            pin.source_frame - clip.source_offset as u64
        } else {
            pin.source_frame
        };
        let frame = ((u128::from(native_local) * u128::from(engine_rate)
            + u128::from(asset_rate / 2))
            / u128::from(asset_rate)) as u64;
        if frame > source_frames {
            continue;
        }
        let anchor = WarpAnchor::from_ticks(frame, pin.song_tick.0 - clip.start.0);
        if let Some(prev) = anchors.last() {
            if anchor.source_frame <= prev.source_frame || anchor.beat <= prev.beat {
                continue;
            }
        }
        anchors.push(anchor);
    }
    anchors
}

struct CompSlice {
    clip_id: ClipId,
    orig_start: i64,
    orig_end: i64,
    f_start: i64,
    f_end: i64,
    audio_start: i64,
    audio_end: i64,
    fade_in: Option<(u32, f32)>,
    fade_out: Option<(u32, f32)>,
}

struct PlacedCandidate {
    subject: Subject,
    clip: PlanClip,
    warp: Option<WarpedAudioPlayer<ClipWarpSource>>,
}

fn comp_crossfade_frames(project: &Project, rate: u32) -> (u64, f32) {
    let settings = project.studio_flags().comp_settings.sanitized();
    let frames = if settings.auto_xfade && settings.crossfade_ms > 0.0 {
        (f64::from(rate) * f64::from(settings.crossfade_ms) / 1_000.0)
            .round()
            .max(0.0) as u64
    } else {
        0
    };
    (frames, settings.curve)
}

fn clamp_slice_fades(
    frames: u64,
    raw_in: u64,
    raw_out: u64,
    has_seam_in: bool,
    has_seam_out: bool,
) -> (u32, u32) {
    let max_u32 = u64::from(u32::MAX);
    let mut fade_in = raw_in.min(frames).min(max_u32) as u32;
    let mut fade_out = raw_out.min(frames).min(max_u32) as u32;
    if u64::from(fade_in) + u64::from(fade_out) > frames {
        match (has_seam_in, has_seam_out) {
            (true, false) => {
                fade_out = (frames - u64::from(fade_in)).min(max_u32) as u32;
            }
            (false, true) => {
                fade_in = (frames - u64::from(fade_out)).min(max_u32) as u32;
            }
            _ => {
                let half = (frames / 2).min(max_u32) as u32;
                fade_in = fade_in.min(half);
                fade_out = fade_out.min((frames - u64::from(fade_in)).min(max_u32) as u32);
            }
        }
    }
    (fade_in, fade_out)
}

fn merged_non_take_runs(
    project: &Project,
    track: TrackId,
    suppressed: &BTreeSet<ClipId>,
) -> Vec<Clip> {
    let mut runs: Vec<Clip> = Vec::new();
    let mut waiting: BTreeMap<(Option<ContainerId>, AssetId, i64, i64), Vec<usize>> =
        BTreeMap::new();
    for clip in project.clips_on_track(track) {
        if suppressed.contains(&clip.id) {
            continue;
        }
        if clip.stretch_length.is_some() {
            runs.push(*clip);
            continue;
        }
        let container = project.container_of_clip(clip.id);
        let wanted = (container, clip.asset, clip.source_offset, clip.start.0);
        let joined = waiting
            .get_mut(&wanted)
            .filter(|candidates| !candidates.is_empty())
            .map(|candidates| candidates.remove(0));
        let index = match joined {
            Some(index) => {
                let run = &mut runs[index];
                run.source_frames = run.source_frames.saturating_add(clip.source_frames);
                index
            }
            None => {
                runs.push(*clip);
                runs.len() - 1
            }
        };
        if let Some(end) = project.clip_end(clip.id) {
            let next = clip.source_offset.saturating_add(clip.source_frames);
            let candidates = waiting
                .entry((container, clip.asset, next, end.0))
                .or_default();
            let at = candidates.partition_point(|&other| other < index);
            candidates.insert(at, index);
        }
    }
    runs
}

fn apply_comp_seam_crossfades(slices: &mut [CompSlice], comp_xfade_frames: u64, comp_curve: f32) {
    if comp_xfade_frames == 0 || slices.len() < 2 {
        return;
    }
    let n = slices.len();
    let mut has_left_seam = vec![false; n];
    let mut has_right_seam = vec![false; n];
    for i in 0..(n - 1) {
        if slices[i].orig_end == slices[i + 1].orig_start {
            has_right_seam[i] = true;
            has_left_seam[i + 1] = true;
        }
    }
    let interior_budget: Vec<u64> = (0..n)
        .map(|idx| {
            let len = (slices[idx].orig_end - slices[idx].orig_start) as u64;
            if has_left_seam[idx] && has_right_seam[idx] {
                len / 2
            } else {
                len
            }
        })
        .collect();
    let half_right = comp_xfade_frames / 2;
    let half_left = comp_xfade_frames - half_right;
    for i in 0..(n - 1) {
        if !has_right_seam[i] {
            continue;
        }
        let right_handle = (slices[i].audio_end - slices[i].orig_end).max(0) as u64;
        let left_handle = (slices[i + 1].orig_start - slices[i + 1].audio_start).max(0) as u64;
        let ext_right = half_right.min(right_handle).min(interior_budget[i + 1]);
        let ext_left = half_left.min(left_handle).min(interior_budget[i]);
        let overlap = ext_left + ext_right;
        if overlap > 0 {
            slices[i].f_end = slices[i].orig_end + ext_right as i64;
            slices[i + 1].f_start = slices[i + 1].orig_start - ext_left as i64;
            let fade = overlap.min(u64::from(u32::MAX)) as u32;
            slices[i].fade_out = Some((fade, comp_curve));
            slices[i + 1].fade_in = Some((fade, comp_curve));
        } else {
            let fade = comp_xfade_frames
                .min(interior_budget[i])
                .min(interior_budget[i + 1])
                .min(u64::from(u32::MAX)) as u32;
            if fade > 0 {
                slices[i].fade_out = Some((fade, comp_curve));
                slices[i + 1].fade_in = Some((fade, comp_curve));
            }
        }
    }
}

fn place_track(
    project: &Project,
    track: &Track,
    view: &RateMap,
    sources: &mut Sources<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    edge_fades: ClipFades,
) -> Placed {
    let mut take_owned_clips: BTreeSet<ClipId> = BTreeSet::new();
    let mut raw_take_ranges: Vec<(Tick, Tick, ClipId)> = Vec::new();
    for lane in project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track.id)
    {
        if let Some(source_clip) = lane.source_clip {
            take_owned_clips.insert(source_clip);
        }
        for &(r_start, r_end, r_clip) in &lane.active_ranges {
            take_owned_clips.insert(r_clip);
            if r_end > r_start {
                raw_take_ranges.push((r_start, r_end, r_clip));
            }
        }
    }

    let mut layers = overlap::Layers::new();
    let mut placed = Placed {
        clips: Vec::new(),
        warps: Vec::new(),
        end: 0,
    };

    if take_owned_clips.is_empty() {
        for clip in &seam::merged_runs(project, track.id) {
            let subject = Subject::Clip(clip.id);
            if clip.stretch_length.is_some() && !layers.has_room(view.frame_at(clip.start)) {
                diagnostics.push(Diagnostic::new(
                    subject,
                    DiagnosticKind::OverlapDepthExceeded,
                ));
                continue;
            }
            let Some((audio, warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
            else {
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
            let clip_index = placed.clips.len() as u32;
            placed.clips.push(audio);
            if let Some(player) = warp_player {
                placed.warps.push(BusWarpClip {
                    clip_index,
                    player,
                    last_timeline: None,
                });
            }
        }
        return placed;
    }

    let mut candidates: Vec<PlacedCandidate> = Vec::new();
    for clip in &merged_non_take_runs(project, track.id, &take_owned_clips) {
        let subject = Subject::Clip(clip.id);
        let Some((audio, warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
        else {
            continue;
        };
        candidates.push(PlacedCandidate {
            subject,
            clip: audio,
            warp: warp_player,
        });
    }

    raw_take_ranges.sort_by_key(|&(start, end, clip_id)| (start, end, clip_id));
    let mut comp_ranges: Vec<(Tick, Tick, ClipId)> = Vec::with_capacity(raw_take_ranges.len());
    for (start, end, clip_id) in raw_take_ranges {
        if let Some(last) = comp_ranges.last_mut() {
            if last.1 == start && last.2 == clip_id {
                last.1 = end;
                continue;
            }
        }
        comp_ranges.push((start, end, clip_id));
    }

    let mut planned_takes: BTreeMap<ClipId, PlanClip> = BTreeMap::new();
    for &(_, _, clip_id) in &comp_ranges {
        if planned_takes.contains_key(&clip_id) {
            continue;
        }
        let Some(clip) = project
            .clips()
            .get(&clip_id)
            .filter(|clip| clip.track == track.id)
        else {
            continue;
        };
        if let Some((audio, _warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
        {
            planned_takes.insert(clip_id, audio);
        }
    }

    let mut slices: Vec<CompSlice> = Vec::with_capacity(comp_ranges.len());
    for &(r_start, r_end, r_clip) in &comp_ranges {
        let Some(audio) = planned_takes.get(&r_clip) else {
            continue;
        };
        let max_pcm_frames = audio.pcm.available_frames().saturating_sub(audio.pcm_start);
        let audio_end = audio
            .end()
            .min(
                audio
                    .start
                    .saturating_add(i64::try_from(max_pcm_frames).unwrap_or(i64::MAX)),
            )
            .min(MAX_PLAN_FRAMES);
        let f_start = view.frame_at(r_start).max(audio.start);
        let f_end = view.frame_at(r_end).min(audio_end);
        if f_end <= f_start {
            continue;
        }
        slices.push(CompSlice {
            clip_id: r_clip,
            orig_start: f_start,
            orig_end: f_end,
            f_start,
            f_end,
            audio_start: audio.start,
            audio_end,
            fade_in: None,
            fade_out: None,
        });
    }

    let (comp_xfade_frames, comp_curve) = comp_crossfade_frames(project, view.rate());
    apply_comp_seam_crossfades(&mut slices, comp_xfade_frames, comp_curve);

    for comp in slices {
        let Some(audio) = planned_takes.get(&comp.clip_id) else {
            continue;
        };
        let delta = (comp.f_start - audio.start) as u64;
        let frames = (comp.f_end - comp.f_start) as u64;
        let pcm_start = audio.pcm_start + delta;
        let slice = Placement {
            start: comp.f_start,
            pcm_start,
            frames,
        };
        let (edge_in, edge_out) = edge_fades.for_slice(view.rate(), &audio.pcm, slice);
        let (raw_in, fade_in_curve) = match comp.fade_in {
            Some((fade, curve)) => (u64::from(fade), curve),
            None => (u64::from(edge_in), audio.fade_in_curve),
        };
        let (raw_out, fade_out_curve) = match comp.fade_out {
            Some((fade, curve)) => (u64::from(fade), curve),
            None => (u64::from(edge_out), audio.fade_out_curve),
        };
        let (fade_in, fade_out) = clamp_slice_fades(
            frames,
            raw_in,
            raw_out,
            comp.fade_in.is_some(),
            comp.fade_out.is_some(),
        );
        let available = audio.pcm.available_frames();
        let loop_frames = audio
            .loop_frames
            .map(|l| l.min(frames).min(available.saturating_sub(pcm_start)))
            .filter(|&l| l > 0);
        let comp_clip = PlanClip {
            pcm: Arc::clone(&audio.pcm),
            start: comp.f_start,
            pcm_start,
            frames,
            fade_in,
            fade_out,
            gain: audio.gain,
            fade_in_curve,
            fade_out_curve,
            reverse: audio.reverse,
            loop_frames,
            pitch_semitones: audio.pitch_semitones,
        };
        candidates.push(PlacedCandidate {
            subject: Subject::Clip(comp.clip_id),
            clip: comp_clip,
            warp: None,
        });
    }

    candidates.sort_by_key(|candidate| candidate.clip.start);
    for candidate in candidates {
        let end = candidate.clip.end();
        if !layers.admit(candidate.clip.start, end) {
            diagnostics.push(Diagnostic::new(
                candidate.subject,
                DiagnosticKind::OverlapDepthExceeded,
            ));
            continue;
        }
        placed.end = placed.end.max(end);
        let clip_index = placed.clips.len() as u32;
        placed.clips.push(candidate.clip);
        if let Some(player) = candidate.warp {
            placed.warps.push(BusWarpClip {
                clip_index,
                player,
                last_timeline: None,
            });
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_audio_io::{encode_wav, AssetStore, Dither, OutputFormat};
    use purloom_core::{
        hash_file, AssetId, ClipId, Command, CompSettings, History, LaneId, Meter, MeterMap,
        Project, ProjectStudioFlags, Tempo, TempoMap, Tick, TrackId, PPQ,
    };
    use purloom_devices::ModuleRegistry;

    use super::{compile, prepare_assets, LaunchGrid};
    use crate::{render_offline, EngineConfig};

    struct TempMediaDir(PathBuf);

    impl TempMediaDir {
        fn new(label: &str) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-compile-comp-{label}-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempMediaDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TEST_RATE: u32 = 48_000;

    fn write_constant_asset(
        project: &mut Project,
        history: &mut History,
        dir: &TempMediaDir,
        name: &str,
        frames: usize,
        value: f32,
    ) -> AssetId {
        let samples = vec![value; frames * 2];
        let bytes =
            encode_wav(&samples, 2, TEST_RATE, OutputFormat::Float32, Dither::None).unwrap();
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
                    sample_rate: TEST_RATE,
                    frames: frames as i64,
                },
            )
            .unwrap();
        AssetId(changes.created[0])
    }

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

    #[test]
    fn unused_take_source_clips_never_bleed_over_active_comp() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 2_400; // 96 ticks @ 120 BPM (25 frames/tick)
        let dir = TempMediaDir::new("take-bleed");
        let mut project = Project::new();
        let mut history = History::new();

        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: "Vox".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let a1 = write_constant_asset(&mut project, &mut history, &dir, "t1.wav", FRAMES, 0.2);
        let a2 = write_constant_asset(&mut project, &mut history, &dir, "t2.wav", FRAMES, 0.4);
        let a3 = write_constant_asset(&mut project, &mut history, &dir, "t3.wav", FRAMES, 0.6);

        let mut add_take = |asset: AssetId, name: &str| -> (ClipId, LaneId) {
            let clip = ClipId(
                history
                    .do_changes(
                        &mut project,
                        Command::AddClip {
                            track,
                            asset,
                            start: Tick(0),
                            source_offset: 0,
                            source_frames: FRAMES as i64,
                        },
                    )
                    .unwrap()
                    .created[0],
            );
            let lane = LaneId(
                history
                    .do_changes(
                        &mut project,
                        Command::AddTakeLane {
                            track,
                            name: name.to_owned(),
                        },
                    )
                    .unwrap()
                    .created[0],
            );
            history
                .do_(
                    &mut project,
                    Command::SetTakeLaneSourceClip {
                        id: lane,
                        source_clip: Some(clip),
                    },
                )
                .unwrap();
            (clip, lane)
        };

        let (c1, l1) = add_take(a1, "Take 1");
        let (_c2, _l2) = add_take(a2, "Take 2");
        let (c3, l3) = add_take(a3, "Take 3");

        // Only Take 3 is active over [0, 96); Take 1 and Take 2 have empty active_ranges.
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l3,
                    active_ranges: vec![(Tick(0), Tick(96), c3)],
                },
            )
            .unwrap();

        let mut store = AssetStore::new(dir.0.clone(), 1 << 24);
        let reg = ModuleRegistry::builtin();
        prepare_assets(&project, &mut store, RATE).unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        assert_eq!(compiled.plan.buses()[0].clips.len(), 1);
        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        let mid = out[1_200 * 2];
        assert!(
            (mid - 0.6).abs() < 1e-4,
            "expected only active Take 3 (0.6) without unused take bleed, got {mid}"
        );

        // Partial comp: Take 1 owns [0, 48), Take 3 owns [48, 96), Take 2 remains completely inactive.
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l1,
                    active_ranges: vec![(Tick(0), Tick(48), c1)],
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l3,
                    active_ranges: vec![(Tick(48), Tick(96), c3)],
                },
            )
            .unwrap();

        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        assert_eq!(compiled.plan.buses()[0].clips.len(), 2);
        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        assert!(
            (out[400 * 2] - 0.2).abs() < 1e-4,
            "expected Take 1 (0.2) in first half, got {}",
            out[400 * 2]
        );
        assert!(
            (out[2_000 * 2] - 0.6).abs() < 1e-4,
            "expected Take 3 (0.6) in second half, got {}",
            out[2_000 * 2]
        );
    }

    #[test]
    fn live_comp_compilation_applies_project_comp_settings_crossfade() {
        const RATE: u32 = 48_000;
        const FRAMES: usize = 2_400; // 96 ticks @ 120 BPM
        let dir = TempMediaDir::new("comp-xfade");
        let mut project = Project::new();
        let mut history = History::new();

        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: "Vox".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let a1 = write_constant_asset(&mut project, &mut history, &dir, "a.wav", FRAMES, 1.0);
        let a2 = write_constant_asset(&mut project, &mut history, &dir, "b.wav", FRAMES, 1.0);
        let c1 = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset: a1,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: FRAMES as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        let c2 = ClipId(
            history
                .do_changes(
                    &mut project,
                    Command::AddClip {
                        track,
                        asset: a2,
                        start: Tick(0),
                        source_offset: 0,
                        source_frames: FRAMES as i64,
                    },
                )
                .unwrap()
                .created[0],
        );
        let l1 = LaneId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTakeLane {
                        track,
                        name: "Take 1".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let l2 = LaneId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTakeLane {
                        track,
                        name: "Take 2".to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::SetTakeLaneSourceClip {
                    id: l1,
                    source_clip: Some(c1),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetTakeLaneSourceClip {
                    id: l2,
                    source_clip: Some(c2),
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l1,
                    active_ranges: vec![(Tick(0), Tick(48), c1)],
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::SetCompRegion {
                    take_lane: l2,
                    active_ranges: vec![(Tick(48), Tick(96), c2)],
                },
            )
            .unwrap();

        // 10 ms at 48 kHz = 480 frames (+/-240 frames around seam at frame 1200), linear curve.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.0,
                    auto_xfade: true,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();

        let mut store = AssetStore::new(dir.0.clone(), 1 << 24);
        let reg = ModuleRegistry::builtin();
        prepare_assets(&project, &mut store, RATE).unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].start, 0);
        assert_eq!(clips[0].end(), 1_440);
        assert_eq!(clips[0].fade_out, 480);
        assert_eq!(clips[1].start, 960);
        assert_eq!(clips[1].end(), 2_400);
        assert_eq!(clips[1].fade_in, 480);

        let out = render_offline(EngineConfig::new(RATE), compiled.plan, FRAMES).unwrap();
        let seam_sample = out[1_200 * 2];
        assert!(
            (seam_sample - 1.0).abs() < 0.01,
            "linear overlapping crossfade at seam must stay near 1.0 instead of dipping to 0, got {seam_sample}"
        );

        // Equal-power curve (0.4 -> sqrt(t)) preserves curve metadata on seam clips.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.4,
                    auto_xfade: true,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert!((clips[0].fade_out_curve - 0.4).abs() < 1e-6);
        assert!((clips[1].fade_in_curve - 0.4).abs() < 1e-6);

        // Disabling auto_xfade restores non-overlapping abutting boundaries.
        project
            .set_studio_flags(ProjectStudioFlags {
                comp_settings: CompSettings {
                    crossfade_ms: 10.0,
                    curve: 0.0,
                    auto_xfade: false,
                    ..CompSettings::default()
                },
                ..ProjectStudioFlags::default()
            })
            .unwrap();
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let clips = &compiled.plan.buses()[0].clips;
        assert_eq!(clips[0].end(), 1_200);
        assert_eq!(clips[1].start, 1_200);
    }
}
