use purloom_devices::{FeedbackDomain, FeedbackPair};

use super::build::{kahn, PERIOD};

#[derive(Clone, Debug)]
pub(super) struct CycleAnalysis {
    pub alive: Vec<bool>,
    pub uncut_cycle_ids: Vec<u64>,
    pub edge_temporal: Vec<Option<FeedbackDomain>>,
    pub node_scc: Vec<Option<u16>>,
    pub sample_sccs: Vec<Vec<usize>>,
    pub feedback_pairs: Vec<FeedbackPair>,
    pub feedback_scc_count: u16,
}

fn tarjan_scc(node_count: usize, adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct State<'a> {
        adj: &'a [Vec<usize>],
        index: usize,
        indices: Vec<usize>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        sccs: Vec<Vec<usize>>,
    }

    fn strongconnect(v: usize, state: &mut State<'_>) {
        state.indices[v] = state.index;
        state.lowlink[v] = state.index;
        state.index += 1;
        state.stack.push(v);
        state.on_stack[v] = true;

        for &w in &state.adj[v] {
            if state.indices[w] == usize::MAX {
                strongconnect(w, state);
                state.lowlink[v] = state.lowlink[v].min(state.lowlink[w]);
            } else if state.on_stack[w] {
                state.lowlink[v] = state.lowlink[v].min(state.indices[w]);
            }
        }

        if state.lowlink[v] == state.indices[v] {
            let mut scc = Vec::new();
            while let Some(w) = state.stack.pop() {
                state.on_stack[w] = false;
                scc.push(w);
                if w == v {
                    break;
                }
            }
            state.sccs.push(scc);
        }
    }

    let mut state = State {
        adj,
        index: 0,
        indices: vec![usize::MAX; node_count],
        lowlink: vec![0; node_count],
        on_stack: vec![false; node_count],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for v in 0..node_count {
        if state.indices[v] == usize::MAX {
            strongconnect(v, &mut state);
        }
    }
    state.sccs
}

fn is_cyclic_scc(scc: &[usize], adj: &[Vec<usize>]) -> bool {
    scc.len() > 1 || (scc.len() == 1 && adj[scc[0]].contains(&scc[0]))
}

pub(super) fn analyze_cycles(
    ids: &[u64],
    edge_links: &[Option<(usize, usize)>],
    is_cycle_cut: impl Fn(usize) -> bool,
    is_sample_cut: impl Fn(usize) -> bool,
    edge_forces_sample_cut: impl Fn(usize) -> bool,
) -> CycleAnalysis {
    let n = ids.len();
    let mut adj = vec![Vec::new(); n];
    for link in edge_links.iter().flatten() {
        let &(from, to) = link;
        if from < n && to < n && !adj[from].contains(&to) {
            adj[from].push(to);
        }
    }
    for list in &mut adj {
        list.sort_unstable_by_key(|&to| ids[to]);
    }

    let sccs = tarjan_scc(n, &adj);
    let mut scc_of = vec![usize::MAX; n];
    for (idx, scc) in sccs.iter().enumerate() {
        for &u in scc {
            scc_of[u] = idx;
        }
    }

    let mut uncut = vec![false; n];
    let mut scc_domain: Vec<Option<FeedbackDomain>> = vec![None; sccs.len()];
    let mut next_scc_id: u16 = 0;
    let mut valid_cyclic_sccs: u16 = 0;

    for (scc_idx, scc) in sccs.iter().enumerate() {
        if !is_cyclic_scc(scc, &adj) {
            continue;
        }
        let cuts: Vec<usize> = scc.iter().copied().filter(|&u| is_cycle_cut(u)).collect();
        if cuts.is_empty() {
            for &u in scc {
                uncut[u] = true;
            }
            continue;
        }

        // Check if C \ incoming(K_C) still contains any cyclic sub-SCC.
        let mut local_map = vec![usize::MAX; n];
        for (local_i, &global_i) in scc.iter().enumerate() {
            local_map[global_i] = local_i;
        }
        let mut sub_adj = vec![Vec::new(); scc.len()];
        for (local_u, &u) in scc.iter().enumerate() {
            for &v in &adj[u] {
                if local_map[v] != usize::MAX && !is_cycle_cut(v) {
                    sub_adj[local_u].push(local_map[v]);
                }
            }
        }
        let sub_sccs = tarjan_scc(scc.len(), &sub_adj);
        let mut has_uncut_sub = false;
        for sub in &sub_sccs {
            if is_cyclic_scc(sub, &sub_adj) {
                has_uncut_sub = true;
                for &local_u in sub {
                    uncut[scc[local_u]] = true;
                }
            }
        }

        // Determine if remaining valid cycle-cut SCC nodes require SampleCut vs BlockCut.
        let alive_cuts: Vec<usize> = cuts.into_iter().filter(|&k| !uncut[k]).collect();
        if alive_cuts.is_empty() {
            continue;
        }
        let mut forces_sample = alive_cuts.iter().any(|&k| is_sample_cut(k));
        for (edge_idx, link) in edge_links.iter().enumerate() {
            if let Some((from, to)) = *link {
                if scc_of[from] == scc_idx
                    && scc_of[to] == scc_idx
                    && !uncut[from]
                    && !uncut[to]
                    && edge_forces_sample_cut(edge_idx)
                {
                    forces_sample = true;
                    break;
                }
            }
        }
        let domain = if forces_sample {
            let id = next_scc_id;
            next_scc_id = next_scc_id.saturating_add(1);
            FeedbackDomain::SampleCut { scc_id: id }
        } else {
            FeedbackDomain::BlockCut {
                period_frames: PERIOD as u32,
            }
        };
        if !has_uncut_sub || scc.iter().any(|&u| !uncut[u] && is_cycle_cut(u)) {
            scc_domain[scc_idx] = Some(domain);
            valid_cyclic_sccs = valid_cyclic_sccs.saturating_add(1);
        }
    }

    let mut edge_temporal = vec![None; edge_links.len()];
    let mut non_temporal_links = Vec::with_capacity(edge_links.len());
    let mut feedback_pairs = Vec::new();
    for (edge_idx, link) in edge_links.iter().enumerate() {
        let Some((from, to)) = *link else {
            continue;
        };
        if scc_of[from] == scc_of[to]
            && !uncut[from]
            && !uncut[to]
            && is_cycle_cut(to)
            && scc_domain[scc_of[from]].is_some()
        {
            let domain = scc_domain[scc_of[from]].expect("checked is_some");
            edge_temporal[edge_idx] = Some(domain);
            feedback_pairs.push(FeedbackPair {
                write_id: from as u32,
                read_id: to as u32,
                domain,
            });
        } else {
            non_temporal_links.push((from, to));
        }
    }

    // Run Kahn + sink stripping over non_temporal_links to preserve identical Cycle diagnostics
    // and alive mask for all uncut cycles.
    let mut alive = vec![true; n];
    let order = kahn(ids, &alive, &non_temporal_links);
    let mut uncut_cycle_ids = Vec::new();
    if order.len() != n {
        let mut stuck: Vec<bool> = (0..n).map(|u| !order.contains(&u)).collect();
        loop {
            let sinks: Vec<usize> = (0..n)
                .filter(|&u| {
                    stuck[u]
                        && !non_temporal_links
                            .iter()
                            .any(|&(from, to)| from == u && stuck[to])
                })
                .collect();
            if sinks.is_empty() {
                break;
            }
            for u in sinks {
                stuck[u] = false;
            }
        }
        uncut_cycle_ids = (0..n).filter(|&u| stuck[u]).map(|u| ids[u]).collect();
        uncut_cycle_ids.sort_unstable();
        for (flag, &gone) in alive.iter_mut().zip(&stuck) {
            *flag = !gone;
        }
    }

    // Also clear temporal tags on any edge whose endpoints became !alive.
    for (edge_idx, link) in edge_links.iter().enumerate() {
        if let Some((from, to)) = *link {
            if !alive[from] || !alive[to] {
                edge_temporal[edge_idx] = None;
            }
        }
    }
    feedback_pairs.retain(|pair| {
        let from = pair.write_id as usize;
        let to = pair.read_id as usize;
        alive[from] && alive[to]
    });

    // Collect SampleCut SCC node lists in internal topological order.
    let mut node_scc = vec![None; n];
    let mut sample_sccs = Vec::new();
    for (scc_idx, domain) in scc_domain.iter().enumerate() {
        let Some(FeedbackDomain::SampleCut { scc_id }) = domain else {
            continue;
        };
        let members: Vec<usize> = sccs[scc_idx]
            .iter()
            .copied()
            .filter(|&u| alive[u])
            .collect();
        if members.is_empty() {
            continue;
        }
        let mut in_scc = vec![false; n];
        for &u in &members {
            in_scc[u] = true;
            node_scc[u] = Some(*scc_id);
        }
        let internal_links: Vec<(usize, usize)> = non_temporal_links
            .iter()
            .copied()
            .filter(|&(u, v)| in_scc[u] && in_scc[v])
            .collect();
        let internal_order = kahn(ids, &in_scc, &internal_links);
        let idx = usize::from(*scc_id);
        if sample_sccs.len() <= idx {
            sample_sccs.resize_with(idx + 1, Vec::new);
        }
        sample_sccs[idx] = internal_order;
    }

    CycleAnalysis {
        alive,
        uncut_cycle_ids,
        edge_temporal,
        node_scc,
        sample_sccs,
        feedback_pairs,
        feedback_scc_count: valid_cyclic_sccs,
    }
}
