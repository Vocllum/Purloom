use std::collections::BTreeMap;

use purloom_devices::{FeedbackDomain, FeedbackPair};

pub const MAX_PDC_FRAMES: u32 = 1 << 18;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BypassPolicy {
    #[default]
    LatencyPreservingBypass,
    ZeroLatencyBypass,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeCompileSummary {
    pub node_id: u64,
    pub intrinsic_latency_frames: u32,
    pub pdc_delay_frames: u32,
    pub feedback_domain: Option<FeedbackDomain>,
    pub audio_rate: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EdgeDelaySummary {
    pub from_id: u64,
    pub to_id: u64,
    pub delay_frames: u32,
    pub is_send: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BusCompileSummary {
    pub bus_id: u64,
    pub intrinsic_latency_frames: u32,
    pub pdc_compensation_frames: u32,
    pub total_path_latency_frames: u32,
    pub feedback_cut_frames: u32,
    pub send_delays: Vec<(u64, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphCompileSummary {
    pub total_latency_frames: u32,
    pub bypass_policy: BypassPolicy,
    pub has_audio_rate_subgraphs: bool,
    pub feedback_scc_count: u16,
    pub feedback_pairs: Vec<FeedbackPair>,
    pub buses: BTreeMap<u64, BusCompileSummary>,
    pub nodes: BTreeMap<u64, NodeCompileSummary>,
    pub edge_delays: Vec<EdgeDelaySummary>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendDelayEntry {
    pub target_bus_id: u64,
    pub delay_frames: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BusDelayEntry {
    pub bus_id: u64,
    pub intrinsic_latency_frames: u32,
    pub root_delay_frames: u32,
    pub edge_delay_frames: u32,
    pub send_delays: Vec<SendDelayEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DelayPlan {
    pub bypass_policy: BypassPolicy,
    pub total_latency_frames: u32,
    pub buses: BTreeMap<u64, BusDelayEntry>,
}

impl DelayPlan {
    pub fn has_delays(&self) -> bool {
        self.buses.values().any(|entry| {
            entry.root_delay_frames > 0
                || entry.edge_delay_frames > 0
                || entry.send_delays.iter().any(|send| send.delay_frames > 0)
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DagPdcEdge {
    pub from: usize,
    pub to: usize,
    pub extra_latency: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct DagPdcResult {
    pub total_latency: u32,
    pub active: Vec<bool>,
    pub downstream: Vec<u32>,
    pub root_align: Vec<u32>,
    pub edge_delays: Vec<u32>,
    pub exceeded: bool,
}

/// Pure backward max-path PDC solver over an acyclic graph with virtual sink at `vertex_count`.
/// Disconnected vertices (unable to reach `vertex_count`) are excluded from `total_latency`.
pub(crate) fn solve_dag_pdc(
    vertex_count: usize,
    intrinsic_latency: &[u32],
    edges: &[DagPdcEdge],
    can_be_root: &[bool],
) -> DagPdcResult {
    let sink = vertex_count;
    let mut rev_adj = vec![Vec::new(); vertex_count + 1];
    let mut out_edges = vec![Vec::new(); vertex_count];
    for (idx, edge) in edges.iter().enumerate() {
        if edge.from < vertex_count && edge.to <= sink {
            rev_adj[edge.to].push(edge.from);
            out_edges[edge.from].push(idx);
        }
    }

    // 1. Reverse BFS from sink to isolate output-connected vertices.
    let mut active = vec![false; vertex_count];
    let mut stack = Vec::new();
    for &prev in &rev_adj[sink] {
        if !active[prev] {
            active[prev] = true;
            stack.push(prev);
        }
    }
    while let Some(v) = stack.pop() {
        for &prev in &rev_adj[v] {
            if !active[prev] {
                active[prev] = true;
                stack.push(prev);
            }
        }
    }

    // 2. Topological order among active vertices.
    let mut indegree = vec![0usize; vertex_count];
    for edge in edges {
        if edge.from < vertex_count
            && edge.to < vertex_count
            && active[edge.from]
            && active[edge.to]
        {
            indegree[edge.to] += 1;
        }
    }
    let mut topo = Vec::with_capacity(vertex_count);
    let mut ready: Vec<usize> = (0..vertex_count)
        .filter(|&v| active[v] && indegree[v] == 0)
        .collect();
    let mut cursor = 0;
    while cursor < ready.len() {
        let v = ready[cursor];
        cursor += 1;
        topo.push(v);
        for &e_idx in &out_edges[v] {
            let to = edges[e_idx].to;
            if to < vertex_count && active[to] {
                indegree[to] -= 1;
                if indegree[to] == 0 {
                    ready.push(to);
                }
            }
        }
    }

    // 3. Backward max-path traversal.
    let mut downstream = vec![0u32; vertex_count];
    let mut max_branch = vec![0u32; vertex_count];
    let mut exceeded = false;
    for &v in topo.iter().rev() {
        let mut m = 0u32;
        for &e_idx in &out_edges[v] {
            let edge = &edges[e_idx];
            let child_d = if edge.to == sink {
                0
            } else if active[edge.to] {
                downstream[edge.to]
            } else {
                continue;
            };
            let branch = edge.extra_latency.saturating_add(child_d);
            m = m.max(branch);
        }
        max_branch[v] = m;
        let d = m.saturating_add(intrinsic_latency[v]);
        if d > MAX_PDC_FRAMES {
            exceeded = true;
        }
        downstream[v] = d;
    }

    // 4. Edge compensation deltas Delta(e) = M(v) - (w(e) + D[u]).
    let mut edge_delays = vec![0u32; edges.len()];
    let mut has_active_in = vec![false; vertex_count];
    for (idx, edge) in edges.iter().enumerate() {
        if edge.from >= vertex_count || !active[edge.from] {
            continue;
        }
        let child_d = if edge.to == sink {
            0
        } else if active[edge.to] {
            has_active_in[edge.to] = true;
            downstream[edge.to]
        } else {
            continue;
        };
        let branch = edge.extra_latency.saturating_add(child_d);
        let delta = max_branch[edge.from].saturating_sub(branch);
        let total_edge_delay = edge.extra_latency.saturating_add(delta);
        if total_edge_delay > MAX_PDC_FRAMES {
            exceeded = true;
        }
        edge_delays[idx] = total_edge_delay;
    }

    // 5. Root alignment align(r) = Q_max - D[r] for active roots only.
    let mut is_root = vec![false; vertex_count];
    let mut total_latency = 0u32;
    for v in 0..vertex_count {
        if active[v] && can_be_root[v] && !has_active_in[v] {
            is_root[v] = true;
            total_latency = total_latency.max(downstream[v]);
        }
    }
    if total_latency == 0 {
        for v in 0..vertex_count {
            if active[v] && !has_active_in[v] {
                total_latency = total_latency.max(downstream[v]);
            }
        }
    }
    let mut root_align = vec![0u32; vertex_count];
    for v in 0..vertex_count {
        if is_root[v] {
            let align = total_latency.saturating_sub(downstream[v]);
            if align > MAX_PDC_FRAMES {
                exceeded = true;
            }
            root_align[v] = align;
        }
    }

    DagPdcResult {
        total_latency,
        active,
        downstream,
        root_align,
        edge_delays,
        exceeded,
    }
}
