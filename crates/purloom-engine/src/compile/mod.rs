use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use purloom_audio_io::{
    channels_dropped, AssetFailure, AssetStore, Pcm, WarpAlgorithm, WarpAnchor, WarpConfig, WarpMap,
};
use purloom_core::{
    clamp_fade_curve, Asset, AssetId, Clip, ClipId, ClipPoolId, Device, DeviceId, EdgeFadeMode,
    EdgeFades, LauncherClip, Project, RateMap, Target, Tick, Track, TrackId, TrackKind,
    WarpStretchMode,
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

fn place_track(
    project: &Project,
    track: &Track,
    view: &RateMap,
    sources: &mut Sources<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    edge_fades: ClipFades,
) -> Placed {
    let take_ranges: Vec<(Tick, Tick, ClipId)> = project
        .take_lanes()
        .values()
        .filter(|lane| lane.track == track.id)
        .flat_map(|lane| lane.active_ranges.iter().copied())
        .collect();
    let mut layers = overlap::Layers::new();
    let mut placed = Placed {
        clips: Vec::new(),
        warps: Vec::new(),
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
        let Some((audio, warp_player)) = sources.plan_clip(view, clip, diagnostics, edge_fades)
        else {
            continue;
        };
        if take_ranges.iter().any(|&(_, _, id)| id == clip.id) {
            for &(r_start, r_end, r_clip) in &take_ranges {
                if r_clip != clip.id || r_end <= r_start {
                    continue;
                }
                let f_start = view.frame_at(r_start).max(audio.start);
                let f_end = view.frame_at(r_end).min(audio.end());
                if f_end <= f_start {
                    continue;
                }
                let delta = (f_start - audio.start) as u64;
                let frames = (f_end - f_start) as u64;
                let slice = Placement {
                    start: f_start,
                    pcm_start: audio.pcm_start + delta,
                    frames,
                };
                let (fade_in, fade_out) = edge_fades.for_slice(view.rate(), &audio.pcm, slice);
                let comp_clip = PlanClip {
                    pcm: Arc::clone(&audio.pcm),
                    start: f_start,
                    pcm_start: audio.pcm_start + delta,
                    frames,
                    fade_in,
                    fade_out,
                    gain: audio.gain,
                    fade_in_curve: audio.fade_in_curve,
                    fade_out_curve: audio.fade_out_curve,
                    reverse: audio.reverse,
                    loop_frames: audio.loop_frames.map(|l| l.min(frames)),
                    pitch_semitones: audio.pitch_semitones,
                };
                let end = comp_clip.end();
                if !layers.admit(comp_clip.start, end) {
                    diagnostics.push(Diagnostic::new(
                        subject,
                        DiagnosticKind::OverlapDepthExceeded,
                    ));
                    continue;
                }
                placed.end = placed.end.max(end);
                placed.clips.push(comp_clip);
            }
            continue;
        }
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
