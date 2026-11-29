use std::fmt;

use crate::Modulation;

pub const MAX_NODES: usize = 64;
pub const MAX_OUTPUTS: usize = 256;
pub const MAX_ROUTES: usize = 512;
pub const MAX_FAN_IN: usize = 32;
pub const MAX_SLOTS: usize = 16;

const _: () = assert!(MAX_NODES <= u64::BITS as usize);
const _: () = assert!(MAX_OUTPUTS <= u16::MAX as usize + 1);
const _: () = assert!(MAX_SLOTS <= u8::MAX as usize + 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Global,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u16);

impl NodeId {
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutputId(u16);

impl OutputId {
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Node(NodeId, u8),
    Output(OutputId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub source: NodeId,
    pub target: Target,
    pub amount: f32,
    pub enabled: bool,
    pub name: String,
}

impl Route {
    pub fn new(source: NodeId, target: Target, amount: f32) -> Route {
        Route {
            source,
            target,
            amount,
            enabled: true,
            name: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoutingError {
    TooManyNodes,
    TooManyOutputs,
    TooManyRoutes,
    UnknownNode,
    UnknownOutput,
    InvalidSlot,
    InvalidAmount,
    ScopeMismatch { route: usize },
    FanInExceeded { target: Target },
    Cycle { path: Vec<NodeId> },
    UnknownRoute,
}

impl fmt::Display for RoutingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyNodes => write!(f, "a routing plan holds at most {MAX_NODES} nodes"),
            Self::TooManyOutputs => write!(f, "a routing plan holds at most {MAX_OUTPUTS} outputs"),
            Self::TooManyRoutes => write!(f, "a routing plan holds at most {MAX_ROUTES} routes"),
            Self::UnknownNode => f.write_str("a route names a node this builder did not issue"),
            Self::UnknownOutput => {
                f.write_str("a route names an output this builder did not issue")
            }
            Self::InvalidSlot => write!(f, "a node slot must be below {MAX_SLOTS}"),
            Self::InvalidAmount => f.write_str("a route amount must be finite and within -1..=1"),
            Self::ScopeMismatch { route } => write!(
                f,
                "route {route} would send a voice source to a global target"
            ),
            Self::FanInExceeded { target } => write!(
                f,
                "{target:?} receives more than {MAX_FAN_IN} enabled routes"
            ),
            Self::Cycle { path } => {
                f.write_str("enabled routes form a cycle through nodes ")?;
                for node in path {
                    write!(f, "{} -> ", node.index())?;
                }
                match path.first() {
                    Some(first) => write!(f, "{}", first.index()),
                    None => Ok(()),
                }
            }
            Self::UnknownRoute => f.write_str("no route exists at this index"),
        }
    }
}

impl std::error::Error for RoutingError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GatherError {
    pub required: usize,
    pub provided: usize,
}

impl fmt::Display for GatherError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a gather needs room for {} modulations but the buffer holds {}",
            self.required, self.provided
        )
    }
}

impl std::error::Error for GatherError {}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoutingBuilder {
    nodes: Vec<Scope>,
    cycle_cut: Vec<bool>,
    outputs: Vec<Scope>,
    routes: Vec<Route>,
}

impl RoutingBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_node(&mut self, scope: Scope) -> Result<NodeId, RoutingError> {
        if self.nodes.len() >= MAX_NODES {
            return Err(RoutingError::TooManyNodes);
        }
        let id = NodeId(self.nodes.len() as u16);
        self.nodes.push(scope);
        self.cycle_cut.push(false);
        Ok(id)
    }

    pub fn add_cycle_cut_node(&mut self, scope: Scope) -> Result<NodeId, RoutingError> {
        if self.nodes.len() >= MAX_NODES {
            return Err(RoutingError::TooManyNodes);
        }
        let id = NodeId(self.nodes.len() as u16);
        self.nodes.push(scope);
        self.cycle_cut.push(true);
        Ok(id)
    }

    pub fn is_cycle_cut_node(&self, node: NodeId) -> bool {
        self.cycle_cut.get(node.index()).copied().unwrap_or(false)
    }

    pub fn add_output(&mut self, scope: Scope) -> Result<OutputId, RoutingError> {
        if self.outputs.len() >= MAX_OUTPUTS {
            return Err(RoutingError::TooManyOutputs);
        }
        let id = OutputId(self.outputs.len() as u16);
        self.outputs.push(scope);
        Ok(id)
    }

    pub fn add_route(&mut self, route: Route) -> Result<usize, RoutingError> {
        self.validate(&route)?;
        self.routes.push(route);
        Ok(self.routes.len() - 1)
    }

    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    pub fn scope_of_node(&self, node: NodeId) -> Option<Scope> {
        self.nodes.get(node.index()).copied()
    }

    pub fn set_route_enabled(&mut self, index: usize, enabled: bool) -> Result<(), RoutingError> {
        self.route_mut(index)?.enabled = enabled;
        Ok(())
    }

    pub fn set_route_amount(&mut self, index: usize, amount: f32) -> Result<(), RoutingError> {
        let route = self.route_mut(index)?;
        if !valid_amount(amount) {
            return Err(RoutingError::InvalidAmount);
        }
        route.amount = amount;
        Ok(())
    }

    pub fn set_route_name(
        &mut self,
        index: usize,
        name: impl Into<String>,
    ) -> Result<(), RoutingError> {
        self.route_mut(index)?.name = name.into();
        Ok(())
    }

    pub fn remove_route(&mut self, index: usize) -> Result<Route, RoutingError> {
        if index >= self.routes.len() {
            return Err(RoutingError::UnknownRoute);
        }
        Ok(self.routes.remove(index))
    }

    pub fn compile(&self) -> Result<RoutingPlan, RoutingError> {
        let node_count = self.nodes.len();
        let enabled: Vec<&Route> = self.routes.iter().filter(|route| route.enabled).collect();

        let mut counts = vec![0usize; node_count * MAX_SLOTS + self.outputs.len()];
        for route in &enabled {
            counts[dense_index(route.target, node_count)] += 1;
        }
        if let Some(index) = counts.iter().position(|&count| count > MAX_FAN_IN) {
            return Err(RoutingError::FanInExceeded {
                target: target_at(index, node_count),
            });
        }

        let mut successors = vec![0u64; node_count];
        let mut predecessors = vec![0u64; node_count];
        let mut temporal_edge_count = 0usize;
        for route in &enabled {
            if let Target::Node(target, _) = route.target {
                if self.cycle_cut[target.index()] {
                    temporal_edge_count += 1;
                } else {
                    successors[route.source.index()] |= 1u64 << target.index();
                    predecessors[target.index()] |= 1u64 << route.source.index();
                }
            }
        }
        if let Some(path) = find_cycle(&successors) {
            return Err(RoutingError::Cycle { path });
        }

        let order = topological_order(&predecessors);
        let in_scope = |scope: Scope| -> Vec<NodeId> {
            order
                .iter()
                .copied()
                .filter(|node| self.nodes[node.index()] == scope)
                .collect()
        };
        let global_order = in_scope(Scope::Global);
        let voice_order = in_scope(Scope::Voice);

        let mut starts = Vec::with_capacity(counts.len() + 1);
        starts.push(0);
        for count in &counts {
            starts.push(starts[starts.len() - 1] + count);
        }
        let mut cursor = starts.clone();
        let mut entries = vec![
            Entry {
                source: NodeId(0),
                amount: 0.0,
            };
            enabled.len()
        ];
        for route in &enabled {
            let slot = &mut cursor[dense_index(route.target, node_count)];
            entries[*slot] = Entry {
                source: route.source,
                amount: route.amount,
            };
            *slot += 1;
        }

        Ok(RoutingPlan {
            scopes: self.nodes.clone(),
            cycle_cut: self.cycle_cut.clone(),
            temporal_edge_count,
            output_count: self.outputs.len(),
            order,
            global_order,
            voice_order,
            starts,
            entries,
        })
    }

    fn route_mut(&mut self, index: usize) -> Result<&mut Route, RoutingError> {
        self.routes.get_mut(index).ok_or(RoutingError::UnknownRoute)
    }

    fn validate(&self, route: &Route) -> Result<(), RoutingError> {
        if self.routes.len() >= MAX_ROUTES {
            return Err(RoutingError::TooManyRoutes);
        }
        let knows = |node: NodeId| node.index() < self.nodes.len();
        let target_node_unknown = matches!(route.target, Target::Node(node, _) if !knows(node));
        if !knows(route.source) || target_node_unknown {
            return Err(RoutingError::UnknownNode);
        }
        if matches!(route.target, Target::Output(output) if output.index() >= self.outputs.len()) {
            return Err(RoutingError::UnknownOutput);
        }
        if matches!(route.target, Target::Node(_, slot) if usize::from(slot) >= MAX_SLOTS) {
            return Err(RoutingError::InvalidSlot);
        }
        if !valid_amount(route.amount) {
            return Err(RoutingError::InvalidAmount);
        }
        let target_scope = match route.target {
            Target::Node(node, _) => self.nodes[node.index()],
            Target::Output(output) => self.outputs[output.index()],
        };
        if self.nodes[route.source.index()] == Scope::Voice && target_scope == Scope::Global {
            return Err(RoutingError::ScopeMismatch {
                route: self.routes.len(),
            });
        }
        Ok(())
    }
}

fn valid_amount(amount: f32) -> bool {
    (-1.0..=1.0).contains(&amount)
}

fn dense_index(target: Target, node_count: usize) -> usize {
    match target {
        Target::Node(node, slot) => node.index() * MAX_SLOTS + usize::from(slot),
        Target::Output(output) => node_count * MAX_SLOTS + output.index(),
    }
}

fn target_at(index: usize, node_count: usize) -> Target {
    let slots = node_count * MAX_SLOTS;
    if index < slots {
        Target::Node(
            NodeId((index / MAX_SLOTS) as u16),
            (index % MAX_SLOTS) as u8,
        )
    } else {
        Target::Output(OutputId((index - slots) as u16))
    }
}

fn has_bit(bits: u64, index: usize) -> bool {
    (bits >> index) & 1 == 1
}

fn find_cycle(successors: &[u64]) -> Option<Vec<NodeId>> {
    let count = successors.len();
    let mut reach = successors.to_vec();
    // Warshall's transitive closure over bitset rows.
    for via in 0..count {
        let row = reach[via];
        for bits in reach.iter_mut() {
            if has_bit(*bits, via) {
                *bits |= row;
            }
        }
    }
    let start = (0..count).find(|&node| has_bit(reach[node], node))?;

    let mut parent = [0usize; MAX_NODES];
    let mut seen = 1u64 << start;
    let mut queue = vec![start];
    let mut head = 0;
    while head < queue.len() {
        let node = queue[head];
        head += 1;
        if has_bit(successors[node], start) {
            let mut path = vec![NodeId(node as u16)];
            let mut at = node;
            while at != start {
                at = parent[at];
                path.push(NodeId(at as u16));
            }
            path.reverse();
            return Some(path);
        }
        let mut next = successors[node] & !seen;
        while next != 0 {
            let successor = next.trailing_zeros() as usize;
            next &= next - 1;
            seen |= 1u64 << successor;
            parent[successor] = node;
            queue.push(successor);
        }
    }
    None
}

fn topological_order(predecessors: &[u64]) -> Vec<NodeId> {
    // Kahn's algorithm, always taking the smallest available node index.
    let mut placed = 0u64;
    let mut order = Vec::with_capacity(predecessors.len());
    while let Some(node) = (0..predecessors.len())
        .find(|&node| !has_bit(placed, node) && predecessors[node] & !placed == 0)
    {
        placed |= 1u64 << node;
        order.push(NodeId(node as u16));
    }
    order
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    source: NodeId,
    amount: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutingPlan {
    scopes: Vec<Scope>,
    cycle_cut: Vec<bool>,
    temporal_edge_count: usize,
    output_count: usize,
    order: Vec<NodeId>,
    global_order: Vec<NodeId>,
    voice_order: Vec<NodeId>,
    starts: Vec<usize>,
    entries: Vec<Entry>,
}

impl RoutingPlan {
    pub fn node_count(&self) -> usize {
        self.scopes.len()
    }

    pub fn is_cycle_cut(&self, node: NodeId) -> bool {
        self.cycle_cut.get(node.index()).copied().unwrap_or(false)
    }

    pub fn temporal_edge_count(&self) -> usize {
        self.temporal_edge_count
    }

    pub fn output_count(&self) -> usize {
        self.output_count
    }

    pub fn route_count(&self) -> usize {
        self.entries.len()
    }

    pub fn cost(&self) -> usize {
        self.node_count() + self.route_count()
    }

    pub fn order(&self) -> &[NodeId] {
        &self.order
    }

    pub fn global_order(&self) -> &[NodeId] {
        &self.global_order
    }

    pub fn voice_order(&self) -> &[NodeId] {
        &self.voice_order
    }

    pub fn scope_of_node(&self, node: NodeId) -> Option<Scope> {
        self.scopes.get(node.index()).copied()
    }

    pub fn fan_in(&self, target: Target) -> usize {
        self.span(target).map_or(0, |span| span.len())
    }

    /// Needs `out.len() >= fan_in(target)`, else writes nothing; missing node outputs read as 0.0 and values pass through unclamped.
    pub fn gather(
        &self,
        target: Target,
        node_outputs: &[f32],
        out: &mut [Modulation],
    ) -> Result<usize, GatherError> {
        // Real-time: no allocation or locks; work is bounded by MAX_FAN_IN.
        let Some(span) = self.span(target) else {
            return Ok(0);
        };
        let entries = &self.entries[span];
        if out.len() < entries.len() {
            return Err(GatherError {
                required: entries.len(),
                provided: out.len(),
            });
        }
        for (slot, entry) in out.iter_mut().zip(entries) {
            *slot = Modulation {
                source: node_outputs
                    .get(entry.source.index())
                    .copied()
                    .unwrap_or(0.0),
                amount: entry.amount,
            };
        }
        Ok(entries.len())
    }

    fn span(&self, target: Target) -> Option<std::ops::Range<usize>> {
        let in_range = match target {
            Target::Node(node, slot) => {
                node.index() < self.scopes.len() && usize::from(slot) < MAX_SLOTS
            }
            Target::Output(output) => output.index() < self.output_count,
        };
        if !in_range {
            return None;
        }
        let index = dense_index(target, self.scopes.len());
        Some(self.starts[index]..self.starts[index + 1])
    }
}
