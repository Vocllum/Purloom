use std::collections::{BTreeMap, BTreeSet};

use purloom_audio_io::AssetStore;
use purloom_core::{DeviceId, LauncherClip, Project, RateMap, Target, Track, TrackId, TrackKind};
use purloom_devices::ModuleRegistry;

use super::comping::{prepare_track, TrackPreparation};
use super::diagnostics;
use super::events::{self, MAX_TABLE_EVENTS};
use super::flatten::{compile_sidechain_plan, BypassLatency, SidechainTap};
use super::graph::{self, Budget};
use super::lanes;
use super::pdc::{self, BusCompileSummary, BypassPolicy, GraphCompileSummary};
use super::prepare::prepare;
use super::sources::{clip_muted, OfflineLoopEnd, OfflineTakeEnd, Sources};
use super::{
    check_rate, routed_audible, solo_safe, ClipFades, CompileError, Compiled, Diagnostic,
    DiagnosticKind, Subject, TrackBuild,
};
use crate::bus::BusState;
use crate::cue::CuePlan;
use crate::graph::{GraphDiag, LaneTable, LiveHandle};
use crate::launcher::{AudioOrigin, CompiledSlot, Content, LaunchGrid, Launcher, SlotAudio};
use crate::mix::{audible, bus_target};
use crate::pdc_delay::PdcDelay;
use crate::plan::{
    BusLanes, BusMixRoute, CompiledSend, CompiledSidechainSend, EventTable, MixDest, MixPlan,
    MixSendTap, PlanBus, MAX_PLAN_FRAMES, MIX_BLOCK_FRAMES,
};
use crate::RenderPlan;

const MAX_TAIL_SECONDS: u64 = 10;

fn reserve_click_delay(frames: u32, budget: &mut Budget) -> Option<PdcDelay> {
    if frames == 0 || frames > crate::MAX_PDC_FRAMES {
        return None;
    }
    budget.admit_bytes(PdcDelay::estimate_bytes(frames)).ok()?;
    Some(PdcDelay::new(frames))
}

fn cue_delay_bytes(frames: u32) -> u64 {
    PdcDelay::estimate_bytes(frames) + std::mem::size_of::<PdcDelay>() as u64
}

fn reserve_cue_delays(plan: &mut RenderPlan, delays: &[u32], budget: &mut Budget) {
    let (Some(cue), Some(mix)) = (plan.cue_plan.as_mut(), plan.mix_plan.as_deref_mut()) else {
        return;
    };
    let taps = delays
        .iter()
        .copied()
        .enumerate()
        .filter(|&(i, frames)| frames > 0 && cue.cued_flags[i]);
    let bytes = taps.clone().try_fold(0u64, |bytes, (_, frames)| {
        if frames > crate::MAX_PDC_FRAMES {
            return None;
        }
        bytes.checked_add(cue_delay_bytes(frames))
    });
    if bytes.is_none_or(|cost| budget.admit_bytes(cost).is_err()) {
        cue.delay_budget_exceeded = true;
        return;
    }
    for (i, frames) in taps {
        mix.routes[i].cue_delay = Some(Box::new(PdcDelay::new(frames)));
    }
}

// Walk audio outputs in reverse order. Parallel sends share the same clock; only
// the longest serial tail that reaches the output can extend the arrangement.
fn routed_tail(mix: &MixPlan, buses: &[PlanBus], timing: &[(i64, u64)], content_end: i64) -> u64 {
    let mut to_output = vec![None; buses.len()];
    for &index in mix.topo_order.iter().rev() {
        let i = index as usize;
        let route = &mix.routes[i];
        let bus = &buses[i];
        let pre = !route.track_muted && (route.solo_safe || !mix.any_solo || route.soloed);
        let post = match &bus.lanes {
            Some(lanes) => {
                route.lane_gate(lanes)
                    && lanes.tables[0]
                        .as_ref()
                        .filter(|table| !table.points.is_empty())
                        .map_or_else(
                            || lanes.base[0] > 0.0,
                            |table| table.points.iter().any(|p| p.value > 0.0),
                        )
            }
            None if route.solo_safe => route.solo_safe_target != [0.0; 2],
            None => bus.target != [0.0; 2],
        };
        let mut downstream = if post {
            match route.dest {
                MixDest::Output => Some(0),
                MixDest::Bus(dst) => to_output[dst as usize],
            }
        } else {
            None
        };
        for send in route.sends.iter() {
            let open = match send.tap {
                MixSendTap::PreFader => pre,
                MixSendTap::PostFader => post,
            };
            if open && send.enabled && send.gain.target() > 0.0 {
                downstream = downstream.max(to_output[send.target_bus as usize]);
            }
        }
        to_output[i] = downstream.map(|tail: u64| tail.saturating_add(timing[i].1));
    }
    to_output
        .into_iter()
        .zip(timing)
        .filter_map(|(tail, &(end, _))| {
            if end <= 0 {
                return None;
            }
            Some(tail?.saturating_add(end as u64))
        })
        .max()
        .unwrap_or(0)
        .saturating_sub(content_end as u64)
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
        Timeline::Arrangement(None, None),
        bypass_policy,
        &BTreeMap::new(),
        &BTreeSet::new(),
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
        Timeline::Arrangement(None, None),
        bypass_policy,
        plugin_latencies,
        &BTreeSet::new(),
    )
}

pub(crate) fn compile_with_insert_layout(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    context: (Option<OfflineLoopEnd>, Option<OfflineTakeEnd<'_>>),
    plugin_latencies: &BTreeMap<u64, u32>,
    note_inputs: &BTreeSet<u64>,
) -> Result<Compiled, CompileError> {
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
        Timeline::Arrangement(context.0, context.1),
        BypassPolicy::LatencyPreservingBypass,
        plugin_latencies,
        note_inputs,
    )
}

pub fn compile_live(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Result<Compiled, CompileError> {
    compile_live_with_plugin_latencies(project, store, registry, rate, &BTreeMap::new())
}

/// Compiles a live render plan (including launcher slots and prepared assets) while
/// incorporating external hosted plugin latencies per bus into the mixer DAG PDC solver.
pub fn compile_live_with_plugin_latencies(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    plugin_latencies: &BTreeMap<u64, u32>,
) -> Result<Compiled, CompileError> {
    compile_live_with_insert_layout(
        project,
        store,
        registry,
        rate,
        plugin_latencies,
        &BTreeSet::new(),
    )
}

/// Include note tables for hosted instruments even on buses with no built-in graph.
pub fn compile_live_with_insert_layout(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    plugin_latencies: &BTreeMap<u64, u32>,
    note_inputs: &BTreeSet<u64>,
) -> Result<Compiled, CompileError> {
    prepare(project, store, rate, true)?;
    compile_limited(
        project,
        store,
        registry,
        rate,
        ClipFades::Project(project.edge_fades()),
        MAX_TABLE_EVENTS,
        Timeline::Live,
        BypassPolicy::LatencyPreservingBypass,
        plugin_latencies,
        note_inputs,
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
        Timeline::Arrangement(None, None),
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
        &BTreeSet::new(),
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
        Timeline::Arrangement(None, None),
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
        &BTreeSet::new(),
    )
}

enum Timeline<'a> {
    Arrangement(Option<OfflineLoopEnd>, Option<OfflineTakeEnd<'a>>),
    Live,
}

#[allow(clippy::too_many_arguments)]
fn compile_limited(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
    edge_fades: ClipFades,
    event_limit: usize,
    timeline: Timeline<'_>,
    bypass_policy: BypassPolicy,
    plugin_latencies: &BTreeMap<u64, u32>,
    note_inputs: &BTreeSet<u64>,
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
    let launcher = matches!(&timeline, Timeline::Live);
    if let Timeline::Arrangement(end, context) = timeline {
        pass.sources.loop_end = end;
        pass.sources.take_context = context;
    } else {
        pass.sources.stretches.prefixes = Some(BTreeMap::new());
    }
    let mut staged = Vec::new();
    let mut staged_slots = Vec::new();
    let mut slot_diagnostics = Vec::new();
    if super::prepare::needs_stretch_priority(&pass.sources, launcher) {
        staged.extend(project.tracks().iter().map(|track| pass.inputs(track)));
        if launcher {
            staged_slots.extend(
                project
                    .tracks()
                    .iter()
                    .map(|track| pass.build_launcher(track.id, &mut slot_diagnostics)),
            );
        }
    }
    let mut inputs = staged.into_iter();
    let mut diagnostics = Vec::new();
    let mut buses = Vec::with_capacity(project.tracks().len());
    let mut bypass_latencies = Vec::with_capacity(project.tracks().len());
    let (mut live, mut costs) = (BTreeMap::new(), BTreeMap::new());
    let mut budget = Budget::new();
    let (mut content_end, mut tail) = (0_i64, 0_u64);
    let has_hierarchy = project.tracks().iter().any(|t| {
        t.kind != TrackKind::AudioOrInstrument || t.parent_group.is_some() || !t.sends.is_empty()
    });
    let mut timing = has_hierarchy.then(|| Vec::with_capacity(buses.capacity()));
    let mut project_summary = GraphCompileSummary {
        bypass_policy,
        ..GraphCompileSummary::default()
    };
    for track in project.tracks() {
        let built = pass.build(
            track,
            &mut budget,
            note_inputs.contains(&track.id.0),
            inputs.next(),
        );
        if let Some(timing) = timing.as_mut() {
            timing.push((built.end, built.tail));
        }
        if routed_audible(track, pass.any_solo) {
            content_end = content_end.max(built.end);
        }
        if built.heard {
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
    if let Some(end) = pass.sources.loop_end.take() {
        diagnostics.extend(
            end.clips
                .into_iter()
                .map(|id| Diagnostic::new(Subject::Clip(id), DiagnosticKind::ClipOutOfRange)),
        );
    }
    if launcher {
        let mut slots = staged_slots.into_iter();
        diagnostics.extend(slot_diagnostics);
        for (track, bus) in project.tracks().iter().zip(&mut buses) {
            bus.launcher = slots
                .next()
                .unwrap_or_else(|| pass.build_launcher(track.id, &mut diagnostics));
        }
    }

    let mixer_pdc = pdc::solve_mixer_pdc(
        project,
        &mut buses,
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
        delay_budget_exceeded: false,
    });

    let has_sidechains = project.tracks().iter().any(|t| {
        project
            .track_io_route(t.id)
            .and_then(|io| io.sidechain_source)
            .is_some()
    });
    let needs_mix_plan = has_hierarchy
        || has_sidechains
        || mixer_pdc.delay_plan.has_delays()
        || !cue_routing.cued_tracks.is_empty();
    // Prebuild flat routes so the audio thread can fade out the last PDC tap without allocating.
    let mix_plan = if !buses.is_empty() {
        let mut sc_diags = Vec::new();
        let sc_plan = if has_sidechains {
            compile_sidechain_plan(project, registry, bypass_policy, &mut sc_diags).ok()
        } else {
            None
        };
        let mut sc_receives = vec![false; buses.len()];
        let mut sc_sends_by_src: Vec<Vec<CompiledSidechainSend>> =
            (0..buses.len()).map(|_| Vec::new()).collect();
        if let Some(plan) = &sc_plan {
            for r in &plan.sidechain_routes {
                if let (Some(&src_idx), Some(&dst_idx)) = (
                    id_to_idx.get(&r.source_track.0),
                    id_to_idx.get(&r.target_track.0),
                ) {
                    if src_idx != dst_idx {
                        sc_receives[dst_idx as usize] = true;
                        sc_sends_by_src[src_idx as usize].push(CompiledSidechainSend {
                            target_bus: dst_idx,
                            tap: match r.tap {
                                SidechainTap::PreFader => MixSendTap::PreFader,
                                SidechainTap::PostFader => MixSendTap::PostFader,
                            },
                            delay: (r.sidechain_pdc_delay_frames > 0)
                                .then(|| PdcDelay::new(r.sidechain_pdc_delay_frames)),
                        });
                    }
                }
            }
        }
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
                        gain: purloom_dsp::Ramp::new(send.gain),
                        tap: match send.tap {
                            purloom_core::SendTap::PreFader => crate::plan::MixSendTap::PreFader,
                            purloom_core::SendTap::PostFader => crate::plan::MixSendTap::PostFader,
                        },
                        enabled: send.enabled,
                        delay: (delay_frames > 0).then(|| PdcDelay::new(delay_frames)),
                    });
                }
            }
            let solo_safe = solo_safe(track.kind);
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
                cue_delay: None,
                root_delay: (mixer_pdc.root_delays[i] > 0)
                    .then(|| PdcDelay::new(mixer_pdc.root_delays[i])),
                edge_delay: (mixer_pdc.edge_delays[i] > 0)
                    .then(|| PdcDelay::new(mixer_pdc.edge_delays[i])),
                sends: compiled_sends.into_boxed_slice(),
                send_order: send_order.into_boxed_slice(),
                sidechain_sends: std::mem::take(&mut sc_sends_by_src[i]).into_boxed_slice(),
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
        let sc_left: Box<[Box<[f32]>]> = sc_receives
            .iter()
            .map(|&recv| {
                if recv {
                    vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice()
                } else {
                    Box::new([])
                }
            })
            .collect();
        let sc_right: Box<[Box<[f32]>]> = sc_receives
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
            for sc in route.sidechain_sends.iter() {
                let target = sc.target_bus as usize;
                if target != i && target < buses.len() {
                    dag_edges.push((i, target));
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
            sc_left,
            sc_right,
            post_left: vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
            post_right: vec![0.0; MIX_BLOCK_FRAMES].into_boxed_slice(),
            cue_left: vec![0.0; cue_buf_len].into_boxed_slice(),
            cue_right: vec![0.0; cue_buf_len].into_boxed_slice(),
            any_solo: pass.any_solo,
        }))
    } else {
        None
    };

    if let (Some(mix), Some(timing)) = (&mix_plan, timing) {
        tail = tail.max(routed_tail(mix, &buses, &timing, content_end));
    }

    let mut plan = RenderPlan::empty()
        .with_buses(rate, buses)
        .expect("the rate was checked and every track gives one bus with its own id")
        .with_beats(graph::beat_map(project, &pass.view));
    plan.delay_plan = mixer_pdc.delay_plan;
    plan.summary = project_summary.clone();
    plan.cue_plan = cue_plan;
    if needs_mix_plan {
        plan.mix_plan = mix_plan;
    } else {
        plan.flat_routes = mix_plan;
    }
    if launcher {
        plan.click_delay = reserve_click_delay(plan.delay_plan.total_latency_frames, &mut budget);
    }
    reserve_cue_delays(&mut plan, &mixer_pdc.cue_delays, &mut budget);
    if launcher {
        let edges = pass.edge_fades.for_launcher();
        let mut deferred = Vec::new();
        for (bus_index, (track, bus)) in project.tracks().iter().zip(&mut plan.buses).enumerate() {
            for (index, clip) in super::launcher_warp::finish_track(
                &mut pass.sources,
                &mut budget,
                edges,
                &pass.view,
                track.id,
                &mut bus.launcher,
                &mut diagnostics,
            ) {
                deferred.push((bus_index, index, clip));
            }
        }
        for (bus, index, clip) in deferred {
            super::launcher_warp::finish_tail(
                &mut pass.sources,
                &mut budget,
                edges,
                &pass.view,
                clip,
                &mut plan.buses[bus].launcher.slots_mut()[index],
                &mut diagnostics,
            );
        }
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
    Ok(pass.build(track, budget, false, None))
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
            sources: Sources::new(project, store, rate),
        })
    }

    fn inputs(&mut self, track: &Track) -> (TrackPreparation, Vec<Diagnostic>) {
        let mut diagnostics = Vec::new();
        let inputs = prepare_track(
            track,
            &self.view,
            &mut self.sources,
            &mut diagnostics,
            self.edge_fades,
        );
        (inputs, diagnostics)
    }

    fn build(
        &mut self,
        track: &Track,
        budget: &mut Budget,
        hosted_notes: bool,
        prepared: Option<(TrackPreparation, Vec<Diagnostic>)>,
    ) -> TrackBuild {
        let (inputs, mut diagnostics) = prepared.unwrap_or_else(|| self.inputs(track));
        let placed = inputs.place(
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
        let tail = effects
            .graph
            .as_ref()
            .map_or(effects.chain_tail, |(plan, _)| plan.compiled_tail_frames());
        let owners = self.dangling.get(&track.id).into_iter().flatten();
        diagnostics.extend(
            owners.map(|&owner| {
                Diagnostic::new(Subject::Device(owner), DiagnosticKind::DanglingTarget)
            }),
        );
        let (events, cut) = if effects.graph.is_some() || hosted_notes {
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
            hosted_notes && effects.graph.is_none(),
        )
        .expect("every clip of the bus was checked against its audio and the timeline");
        let (mut bus, live) = match effects.graph {
            Some((plan, handle)) => (bus.with_graph(plan, handle.clone()), Some(handle)),
            None => (bus, None),
        };
        if hosted_notes {
            bus.hosted_notes = Some(crate::hosted_notes::HostedNotes::new(&events));
        }
        bus.switches = super::origins::prepare(self.project, track.id, placed.identities);
        bus.compressor_taps = effects.compressor_taps;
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
            tail,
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
                let muted =
                    matches!(clip, LauncherClip::Audio(clip) if clip_muted(self.project, clip.id));
                let audio_origin = match clip {
                    LauncherClip::Audio(clip) => {
                        self.project
                            .assets()
                            .get(&clip.asset)
                            .map(|asset| AudioOrigin {
                                digest: *purloom_audio_io::ContentDigest::from_bytes(
                                    asset.content_hash.as_bytes(),
                                )
                                .as_bytes(),
                                first: clip.source_offset,
                                frames: clip.source_frames,
                                stretch: clip.stretch_length.map(|len| len.0),
                            })
                    }
                    LauncherClip::Notes(_) => None,
                };
                let (length, content) = match clip {
                    LauncherClip::Audio(clip) if muted => (
                        self.sources.muted_slot_frames(&self.view, clip),
                        Content::Silent,
                    ),
                    LauncherClip::Audio(clip) => {
                        if let Some((length, kind)) =
                            super::launcher_warp::rejection(self.project, &self.view, clip)
                        {
                            diagnostics.push(Diagnostic::new(Subject::Clip(clip.id), kind));
                            (length, Content::Silent)
                        } else {
                            let audio =
                                self.sources
                                    .plan_audio(&self.view, clip, diagnostics, edge_fades);
                            audio.map_or((1, Content::Silent), |(audio, _)| {
                                (
                                    audio.frames as i64,
                                    Content::Audio(Box::new(SlotAudio {
                                        clip: audio,
                                        tail: None,
                                    })),
                                )
                            })
                        }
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
                    muted,
                    audio_origin,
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

#[cfg(test)]
mod click_budget {
    use super::{reserve_click_delay, Budget, LaunchGrid, PdcDelay, RenderPlan};
    use crate::{
        host_pair, DeviceFormat, EngineConfig, ManualClock, PumpConfig, MAX_PDC_FRAMES,
        MAX_PLAN_BYTES,
    };
    use purloom_core::{MeterMap, TempoMap};
    use std::sync::Arc;

    #[test]
    fn invalid_taps_never_reach_size_rounding_or_allocation() {
        let mut budget = Budget::new();
        for frames in [0, MAX_PDC_FRAMES + 1, u32::MAX] {
            assert!(reserve_click_delay(frames, &mut budget).is_none());
            assert_eq!(budget, Budget::new());
        }
    }

    #[test]
    fn one_byte_short_disables_only_the_click_without_resetting_the_plan_latency() {
        const RATE: u32 = 48_000;
        const Q: u32 = 256;
        let bytes = PdcDelay::estimate_bytes(Q);
        for available in [0, bytes - 1, bytes] {
            let mut budget = Budget::remaining(MAX_PLAN_BYTES - available);
            let mut plan = RenderPlan::empty();
            plan.launcher_grid = Some(LaunchGrid {
                rate: TempoMap::default().at_rate(RATE).unwrap(),
                meter: MeterMap::default(),
            });
            plan.delay_plan.total_latency_frames = Q;
            plan.click_delay =
                reserve_click_delay(plan.delay_plan.total_latency_frames, &mut budget);
            let admitted = available == bytes;
            assert_eq!(plan.monitor_click_available(), admitted);
            assert_eq!(plan.delay_plan().total_latency_frames, Q);
            let left = if admitted { 0 } else { available };
            assert_eq!(budget, Budget::remaining(MAX_PLAN_BYTES - left));
            let (mut control, mut pump) = host_pair(
                EngineConfig::new(RATE),
                PumpConfig {
                    declick: false,
                    ..PumpConfig::new(DeviceFormat::F32, 2)
                },
                plan,
                Arc::new(ManualClock::new(0)),
            )
            .unwrap();
            control.set_metronome_enabled(true);
            control.play().unwrap();
            let mut pcm = [0.0_f32; 2 * (Q as usize + 128)];
            pump.render(&mut pcm);
            let first = pcm.chunks_exact(2).position(|pair| pair != [0.0, 0.0]);
            assert_eq!(first, admitted.then_some(Q as usize));
        }
    }

    #[test]
    fn cue_budget_admits_all_selected_delays_or_none_for_prepared_and_live_plans() {
        use super::{
            compile_live_with_plugin_latencies, compile_with_plugin_latencies, cue_delay_bytes,
            reserve_cue_delays, AssetStore, BTreeMap, BypassPolicy, ModuleRegistry, Project,
        };
        use purloom_core::{Command, CueRouting, History};
        const Q: u32 = 256;
        let mut project = Project::new();
        let mut history = History::new();
        for name in ["dry A", "dry B", "delayed", "not cued"] {
            history
                .do_(&mut project, Command::AddTrack { name: name.into() })
                .unwrap();
        }
        let ids: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
        let latencies = BTreeMap::from([(ids[2].0, Q)]);
        let mut store = AssetStore::new(Default::default(), 1024);
        let registry = ModuleRegistry::builtin();
        let live = |project: &Project, store: &mut AssetStore| {
            compile_live_with_plugin_latencies(project, store, &registry, 48_000, &latencies)
                .unwrap()
                .plan
        };
        assert!(live(&project, &mut store).monitor_cue_available());
        history
            .do_(
                &mut project,
                Command::SetCueRouting {
                    cue: CueRouting {
                        cued_tracks: ids[..3].iter().copied().collect(),
                        ..CueRouting::default()
                    },
                },
            )
            .unwrap();
        let extract = |plan: &mut RenderPlan| {
            plan.mix_plan
                .as_mut()
                .unwrap()
                .routes
                .iter_mut()
                .map(|r| r.cue_delay.take().map(|tap| tap.delay_frames()))
                .collect::<Vec<_>>()
        };
        let mut offline = compile_with_plugin_latencies(
            &project,
            &store,
            &registry,
            48_000,
            BypassPolicy::LatencyPreservingBypass,
            &latencies,
        )
        .unwrap()
        .plan;
        assert!(offline.monitor_cue_available());
        assert_eq!(extract(&mut offline), [Some(Q), Some(Q), None, None]);

        let bytes = cue_delay_bytes(Q) * 2;
        for available in [bytes - 1, bytes] {
            let mut plan = live(&project, &mut store);
            let selected = [Some(Q), Some(Q), None, None];
            assert_eq!(extract(&mut plan), selected);
            let mut budget = Budget::remaining(MAX_PLAN_BYTES - available);
            let left = if available == bytes { 0 } else { available };
            reserve_cue_delays(&mut plan, &[Q, Q, 0, Q], &mut budget);
            let admitted = available == bytes;
            assert_eq!(plan.monitor_cue_available(), admitted);
            assert_eq!(plan.cue_plan.as_ref().unwrap().has_cued_tracks(), admitted);
            assert!(plan.monitor_click_available());
            assert_eq!(plan.delay_plan(), offline.delay_plan());
            assert_eq!(budget, Budget::remaining(MAX_PLAN_BYTES - left));
            assert_eq!(
                extract(&mut plan),
                if admitted { selected } else { [None; 4] }
            );
        }
    }
}
