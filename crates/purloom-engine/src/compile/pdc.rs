use std::collections::BTreeMap;

use purloom_core::{Project, TrackKind};

use super::flatten::BypassLatency;
use super::{Diagnostic, DiagnosticKind, Subject};
use crate::graph::GraphDiag;
pub(crate) use crate::pdc::{
    solve_dag_pdc, BusCompileSummary, BusDelayEntry, BypassPolicy, DagPdcEdge, DelayPlan,
    EdgeDelaySummary, GraphCompileSummary, SendDelayEntry,
};
use crate::pdc_delay::PdcDelay;
use crate::plan::PlanBus;

pub(crate) struct MixerPdcOutput {
    pub delay_plan: DelayPlan,
    pub root_delays: Vec<u32>,
    pub edge_delays: Vec<u32>,
    pub cue_delays: Vec<u32>,
    pub send_delays: Vec<Vec<(usize, u32)>>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_mixer_pdc(
    project: &Project,
    buses: &mut [PlanBus],
    bypass_latencies: &[BypassLatency],
    plugin_latencies: &BTreeMap<u64, u32>,
    policy: BypassPolicy,
    budget: &mut super::graph::Budget,
    summary: &mut GraphCompileSummary,
    diagnostics: &mut Vec<Diagnostic>,
) -> MixerPdcOutput {
    let n = buses.len();
    let id_to_idx: BTreeMap<u64, usize> = buses
        .iter()
        .enumerate()
        .map(|(i, bus)| (bus.id, i))
        .collect();
    let tracks = project.tracks();

    let mut intrinsic = vec![0u32; n];
    for i in 0..n {
        let bypassed_chain_lat = if policy == BypassPolicy::LatencyPreservingBypass {
            bypass_latencies
                .get(i)
                .map_or(0, |b| b.chain_latency_frames)
        } else {
            0
        };
        let plugin_lat = plugin_latencies.get(&buses[i].id).copied().unwrap_or(0);
        intrinsic[i] = buses[i]
            .native_insert_latency_frames
            .saturating_add(bypassed_chain_lat)
            .saturating_add(plugin_lat);
    }

    let master_idx = tracks.iter().position(|t| t.kind == TrackKind::Master);

    // Determine which Group/Return buses actually receive audio from an active source or own content.
    let mut has_incoming = vec![false; n];
    for track in tracks {
        if let Some(parent) = track
            .parent_group
            .and_then(|id| id_to_idx.get(&id.0).copied())
        {
            if track.kind == TrackKind::AudioOrInstrument || !track.clips_empty(project) {
                has_incoming[parent] = true;
            }
        }
        for send in track.sends.iter().filter(|s| s.enabled) {
            if let Some(&target_idx) = id_to_idx.get(&send.target.0) {
                has_incoming[target_idx] = true;
            }
        }
    }
    // Propagate incoming through nested groups.
    loop {
        let mut changed = false;
        for (i, track) in tracks.iter().enumerate() {
            let active_bus = track.kind == TrackKind::AudioOrInstrument
                || has_incoming[i]
                || !track.clips_empty(project);
            if active_bus {
                if let Some(parent) = track
                    .parent_group
                    .and_then(|id| id_to_idx.get(&id.0).copied())
                {
                    if !has_incoming[parent] {
                        has_incoming[parent] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    let mut bus_active_source = vec![false; n];
    for (i, track) in tracks.iter().enumerate() {
        bus_active_source[i] = match track.kind {
            TrackKind::AudioOrInstrument => true,
            TrackKind::Group | TrackKind::Return => has_incoming[i] || !track.clips_empty(project),
            TrackKind::Master => true,
        };
    }

    let sink = n;
    let mut edges = Vec::new();
    let mut main_edge_idx = vec![None; n];
    let mut send_edge_indices: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];

    for (i, track) in tracks.iter().enumerate() {
        if !bus_active_source[i] {
            continue;
        }
        let dest = if Some(i) == master_idx {
            sink
        } else if let Some(parent) = track
            .parent_group
            .and_then(|id| id_to_idx.get(&id.0).copied())
        {
            parent
        } else if let Some(m) = master_idx {
            m
        } else {
            sink
        };
        let idx = edges.len();
        edges.push(DagPdcEdge {
            from: i,
            to: dest,
            extra_latency: 0,
        });
        main_edge_idx[i] = Some(idx);

        for (s_i, send) in track.sends.iter().enumerate() {
            if !send.enabled {
                continue;
            }
            if let Some(&target_idx) = id_to_idx.get(&send.target.0) {
                if target_idx != i && bus_active_source[target_idx] {
                    let e_idx = edges.len();
                    edges.push(DagPdcEdge {
                        from: i,
                        to: target_idx,
                        extra_latency: 0,
                    });
                    send_edge_indices[i].push((s_i, e_idx));
                }
            }
        }
    }

    let solved = solve_dag_pdc(n, &intrinsic, &edges, &bus_active_source);

    let input_delay = |i: usize| {
        solved
            .total_latency
            .saturating_sub(solved.downstream[i])
            .saturating_sub(solved.root_align[i])
    };

    let mut pdc_bytes = 0u64;
    let mut budget_exceeded = solved.exceeded;
    let mut root_delays = vec![0u32; n];
    let mut edge_delays = vec![0u32; n];
    let mut send_delays: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n];

    for i in 0..n {
        if !solved.active[i] {
            continue;
        }
        let align = solved.root_align[i];
        if let Some(e_idx) = main_edge_idx[i] {
            // DSP: a local clip on a receiving bus must meet already delayed incoming audio.
            // A source-only bus spends its alignment on outgoing edges, not at this input.
            if !buses[i].clips.is_empty()
                || buses[i].launcher.has_audio()
                || buses[i].switches.has_muted()
            {
                let local = input_delay(i);
                root_delays[i] = local;
                pdc_bytes = pdc_bytes.saturating_add(PdcDelay::estimate_bytes(local));
            }
            let d = solved.edge_delays[e_idx].saturating_add(align);
            edge_delays[i] = d;
            pdc_bytes = pdc_bytes.saturating_add(PdcDelay::estimate_bytes(d));
        } else if align > 0 {
            root_delays[i] = align;
            pdc_bytes = pdc_bytes.saturating_add(PdcDelay::estimate_bytes(align));
        }

        for &(s_i, e_idx) in &send_edge_indices[i] {
            let d = solved.edge_delays[e_idx].saturating_add(align);
            send_delays[i].push((s_i, d));
            pdc_bytes = pdc_bytes.saturating_add(PdcDelay::estimate_bytes(d));
        }
    }

    if !budget_exceeded && pdc_bytes > 0 && budget.admit_bytes(pdc_bytes).is_err() {
        budget_exceeded = true;
    }

    if budget_exceeded {
        root_delays.fill(0);
        edge_delays.fill(0);
        for s in &mut send_delays {
            s.clear();
        }
        if let Some(first_track) = tracks.first() {
            diagnostics.push(Diagnostic::new(
                Subject::Track(first_track.id),
                DiagnosticKind::Graph(GraphDiag::TooLarge("latency")),
            ));
        }
    }

    let total_latency = if budget_exceeded {
        0
    } else {
        solved.total_latency
    };
    if total_latency > 0 {
        for (i, bus) in buses.iter_mut().enumerate() {
            if solved.active[i] {
                bus.upstream_latency_frames = input_delay(i);
            }
        }
    }
    let mut delay_plan_buses = BTreeMap::new();
    summary.total_latency_frames = total_latency;
    summary.bypass_policy = policy;

    for (i, bus) in buses.iter().enumerate() {
        let track = &tracks[i];
        let mut bus_send_entries = Vec::new();
        let mut summary_sends = Vec::new();
        for &(s_i, d) in &send_delays[i] {
            let target_id = track.sends[s_i].target.0;
            bus_send_entries.push(SendDelayEntry {
                target_bus_id: target_id,
                delay_frames: d,
            });
            summary_sends.push((target_id, d));
            if d > 0 {
                summary.edge_delays.push(EdgeDelaySummary {
                    from_id: bus.id,
                    to_id: target_id,
                    delay_frames: d,
                    is_send: true,
                });
            }
        }
        if edge_delays[i] > 0 {
            let to_id = track
                .parent_group
                .map(|g| g.0)
                .or_else(|| master_idx.map(|m| buses[m].id))
                .unwrap_or(u64::MAX);
            summary.edge_delays.push(EdgeDelaySummary {
                from_id: bus.id,
                to_id,
                delay_frames: edge_delays[i],
                is_send: false,
            });
        }
        delay_plan_buses.insert(
            bus.id,
            BusDelayEntry {
                bus_id: bus.id,
                intrinsic_latency_frames: intrinsic[i],
                root_delay_frames: root_delays[i],
                edge_delay_frames: edge_delays[i],
                send_delays: bus_send_entries,
            },
        );
        if let Some(bus_sum) = summary.buses.get_mut(&bus.id) {
            bus_sum.intrinsic_latency_frames = intrinsic[i];
            bus_sum.pdc_compensation_frames = root_delays[i].saturating_add(edge_delays[i]);
            bus_sum.total_path_latency_frames = if solved.active[i] && !budget_exceeded {
                solved.downstream[i]
            } else {
                0
            };
            bus_sum.send_delays = summary_sends;
        } else {
            summary.buses.insert(
                bus.id,
                BusCompileSummary {
                    bus_id: bus.id,
                    intrinsic_latency_frames: intrinsic[i],
                    pdc_compensation_frames: root_delays[i].saturating_add(edge_delays[i]),
                    total_path_latency_frames: if solved.active[i] && !budget_exceeded {
                        solved.downstream[i]
                    } else {
                        0
                    },
                    feedback_cut_frames: 0,
                    send_delays: summary_sends,
                },
            );
        }
    }

    let cue_delays = if total_latency == 0 || project.cue_routing().cued_tracks.is_empty() {
        Vec::new()
    } else {
        (0..n)
            .map(|i| {
                if !solved.active[i] {
                    return 0;
                }
                let downstream = solved.downstream[i].saturating_sub(intrinsic[i]);
                if main_edge_idx[i].is_some() {
                    downstream.saturating_add(solved.root_align[i])
                } else {
                    downstream
                }
            })
            .collect()
    };

    MixerPdcOutput {
        delay_plan: DelayPlan {
            bypass_policy: policy,
            total_latency_frames: total_latency,
            buses: delay_plan_buses,
        },
        root_delays,
        edge_delays,
        cue_delays,
        send_delays,
    }
}

trait TrackContentExt {
    fn clips_empty(&self, project: &Project) -> bool;
}

impl TrackContentExt for purloom_core::Track {
    fn clips_empty(&self, project: &Project) -> bool {
        let has_audio = project.clips_on_track(self.id).next().is_some();
        let has_notes = project.track_note_clips(self.id).next().is_some();
        let has_launcher = project.launcher_on_track(self.id).next().is_some();
        !(has_audio || has_notes || has_launcher)
    }
}
