use purloom_devices::routing::{
    GatherError, NodeId, OutputId, Route, RoutingBuilder, RoutingError, RoutingPlan, Scope, Target,
    MAX_FAN_IN, MAX_NODES, MAX_OUTPUTS, MAX_ROUTES, MAX_SLOTS,
};
use purloom_devices::Modulation;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn percent(&mut self, chance: usize) -> bool {
        self.below(100) < chance
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RefTarget {
    Node(usize, u8),
    Output(usize),
}

#[derive(Clone, Debug)]
struct RefRoute {
    source: usize,
    target: RefTarget,
    amount: f32,
    enabled: bool,
    name: String,
}

#[derive(Debug)]
enum Outcome {
    FanIn(RefTarget),
    Cycle,
    Order(Vec<usize>),
}

fn enabled_edges(routes: &[RefRoute]) -> Vec<(usize, usize)> {
    routes
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|r| match r.target {
            RefTarget::Node(target, _) => Some((r.source, target)),
            RefTarget::Output(_) => None,
        })
        .collect()
}

fn closure_has_cycle(count: usize, edges: &[(usize, usize)]) -> bool {
    let mut reach = vec![vec![false; count]; count];
    for (a, b) in edges {
        reach[*a][*b] = true;
    }
    for k in 0..count {
        for i in 0..count {
            if reach[i][k] {
                for j in 0..count {
                    if reach[k][j] {
                        reach[i][j] = true;
                    }
                }
            }
        }
    }
    (0..count).any(|i| reach[i][i])
}

fn smallest_first_kahn(count: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut placed = vec![false; count];
    let mut order = Vec::new();
    while order.len() < count {
        let next = (0..count)
            .find(|&n| !placed[n] && edges.iter().all(|(from, to)| *to != n || placed[*from]))
            .expect("graph passed the closure check, so a node is always available");
        placed[next] = true;
        order.push(next);
    }
    order
}

fn reference(count: usize, routes: &[RefRoute]) -> Outcome {
    let mut targets: Vec<RefTarget> = routes
        .iter()
        .filter(|r| r.enabled)
        .map(|r| r.target)
        .collect();
    targets.sort();
    for target in &targets {
        if targets.iter().filter(|t| *t == target).count() > MAX_FAN_IN {
            return Outcome::FanIn(*target);
        }
    }
    let edges = enabled_edges(routes);
    if closure_has_cycle(count, &edges) {
        return Outcome::Cycle;
    }
    Outcome::Order(smallest_first_kahn(count, &edges))
}

struct World {
    b: RoutingBuilder,
    pool_nodes: Vec<NodeId>,
    pool_outputs: Vec<OutputId>,
    own_nodes: Vec<NodeId>,
    own_outputs: Vec<OutputId>,
    node_scopes: Vec<Scope>,
    output_scopes: Vec<Scope>,
    routes: Vec<RefRoute>,
}

fn pool() -> (Vec<NodeId>, Vec<OutputId>) {
    let mut builder = RoutingBuilder::new();
    let nodes = (0..MAX_NODES)
        .map(|_| builder.add_node(Scope::Global).unwrap())
        .collect();
    let outputs = (0..MAX_OUTPUTS)
        .map(|_| builder.add_output(Scope::Global).unwrap())
        .collect();
    (nodes, outputs)
}

fn random_amount(rng: &mut Rng) -> f32 {
    match rng.below(20) {
        0 => 1.0,
        1 => -1.0,
        2 => 0.0,
        3 => f32::from_bits(1),
        4 => -0.999_999_9,
        _ => (rng.below(2001) as f32 - 1000.0) / 1000.0,
    }
}

fn hostile_amount(rng: &mut Rng) -> f32 {
    match rng.below(12) {
        0 => f32::NAN,
        1 => f32::INFINITY,
        2 => f32::NEG_INFINITY,
        3 => 1.000_000_1,
        4 => -1.000_000_1,
        5 => 2.0,
        6 => -7.5,
        7 => f32::MAX,
        8 => f32::MIN,
        9 => f32::from_bits(0x7fc0_0001),
        10 => f32::from_bits(1.0f32.to_bits() + 1),
        _ => f32::from_bits((-1.0f32).to_bits() + 1),
    }
}

impl World {
    fn new() -> World {
        let (pool_nodes, pool_outputs) = pool();
        World {
            b: RoutingBuilder::new(),
            pool_nodes,
            pool_outputs,
            own_nodes: Vec::new(),
            own_outputs: Vec::new(),
            node_scopes: Vec::new(),
            output_scopes: Vec::new(),
            routes: Vec::new(),
        }
    }

    fn node_id(&self, index: usize) -> NodeId {
        self.own_nodes
            .get(index)
            .copied()
            .unwrap_or(self.pool_nodes[index])
    }

    fn output_id(&self, index: usize) -> OutputId {
        self.own_outputs
            .get(index)
            .copied()
            .unwrap_or(self.pool_outputs[index])
    }

    fn real_target(&self, target: RefTarget) -> Target {
        match target {
            RefTarget::Node(node, slot) => Target::Node(self.node_id(node), slot),
            RefTarget::Output(output) => Target::Output(self.output_id(output)),
        }
    }

    fn add_node(&mut self, scope: Scope) {
        let result = self.b.add_node(scope);
        if self.node_scopes.len() >= MAX_NODES {
            assert_eq!(result, Err(RoutingError::TooManyNodes));
        } else {
            let id = result.unwrap();
            assert_eq!(id.index(), self.node_scopes.len());
            self.own_nodes.push(id);
            self.node_scopes.push(scope);
        }
    }

    fn add_output(&mut self, scope: Scope) {
        let result = self.b.add_output(scope);
        if self.output_scopes.len() >= MAX_OUTPUTS {
            assert_eq!(result, Err(RoutingError::TooManyOutputs));
        } else {
            let id = result.unwrap();
            assert_eq!(id.index(), self.output_scopes.len());
            self.own_outputs.push(id);
            self.output_scopes.push(scope);
        }
    }

    fn predict_add(
        &self,
        source: usize,
        target: RefTarget,
        amount: f32,
    ) -> Result<usize, RoutingError> {
        if self.routes.len() >= MAX_ROUTES {
            return Err(RoutingError::TooManyRoutes);
        }
        let nodes = self.node_scopes.len();
        if source >= nodes {
            return Err(RoutingError::UnknownNode);
        }
        let target_scope = match target {
            RefTarget::Node(node, _) => {
                if node >= nodes {
                    return Err(RoutingError::UnknownNode);
                }
                self.node_scopes[node]
            }
            RefTarget::Output(output) => {
                if output >= self.output_scopes.len() {
                    return Err(RoutingError::UnknownOutput);
                }
                self.output_scopes[output]
            }
        };
        if let RefTarget::Node(_, slot) = target {
            if usize::from(slot) >= MAX_SLOTS {
                return Err(RoutingError::InvalidSlot);
            }
        }
        if !amount.is_finite() || !(-1.0..=1.0).contains(&amount) {
            return Err(RoutingError::InvalidAmount);
        }
        if self.node_scopes[source] == Scope::Voice && target_scope == Scope::Global {
            return Err(RoutingError::ScopeMismatch {
                route: self.routes.len(),
            });
        }
        Ok(self.routes.len())
    }

    fn add_route(&mut self, source: usize, target: RefTarget, amount: f32, enabled: bool) {
        let expected = self.predict_add(source, target, amount);
        let mut route = Route::new(self.node_id(source), self.real_target(target), amount);
        route.enabled = enabled;
        let before = self.b.routes().len();
        let result = self.b.add_route(route);
        assert_eq!(result, expected, "{source} {target:?} {amount}");
        if expected.is_ok() {
            self.routes.push(RefRoute {
                source,
                target,
                amount,
                enabled,
                name: String::new(),
            });
        } else {
            assert_eq!(self.b.routes().len(), before);
        }
    }

    fn check_builder(&self) {
        let real = self.b.routes();
        assert_eq!(real.len(), self.routes.len());
        for (got, want) in real.iter().zip(&self.routes) {
            assert_eq!(got.source.index(), want.source);
            assert_eq!(got.target, self.real_target(want.target));
            assert_eq!(got.amount.to_bits(), want.amount.to_bits());
            assert_eq!(got.enabled, want.enabled);
            assert_eq!(got.name, want.name);
        }
        assert_eq!(self.b.node_count(), self.node_scopes.len());
        assert_eq!(self.b.output_count(), self.output_scopes.len());
        for index in 0..MAX_NODES {
            assert_eq!(
                self.b.scope_of_node(self.pool_nodes[index]),
                self.node_scopes.get(index).copied()
            );
        }
    }

    fn check_compile(&self, rng: &mut Rng, thorough: bool) {
        let count = self.node_scopes.len();
        let outcome = reference(count, &self.routes);
        let result = self.b.compile();
        assert_eq!(result, self.b.compile());
        match (&result, &outcome) {
            (Err(RoutingError::FanInExceeded { target }), Outcome::FanIn(expected)) => {
                assert_eq!(*target, self.real_target(*expected));
            }
            (Err(RoutingError::Cycle { path }), Outcome::Cycle) => self.check_cycle(path),
            (Ok(plan), Outcome::Order(order)) => self.check_plan(plan, order, rng, thorough),
            _ => panic!("compile gave {result:?}, reference expected {outcome:?}"),
        }
    }

    fn check_cycle(&self, path: &[NodeId]) {
        let nodes: Vec<usize> = path.iter().map(|n| n.index()).collect();
        let edges = enabled_edges(&self.routes);
        assert!(!nodes.is_empty());
        assert!(nodes.iter().all(|n| *n < self.node_scopes.len()));
        let mut sorted = nodes.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), nodes.len(), "{nodes:?} repeats a node");
        assert_eq!(nodes[0], sorted[0], "{nodes:?} must start at its minimum");
        for i in 0..nodes.len() {
            let pair = (nodes[i], nodes[(i + 1) % nodes.len()]);
            assert!(edges.contains(&pair), "{nodes:?} lacks edge {pair:?}");
        }
    }

    fn check_plan(&self, plan: &RoutingPlan, order: &[usize], rng: &mut Rng, thorough: bool) {
        let count = self.node_scopes.len();
        let enabled = self.routes.iter().filter(|r| r.enabled).count();
        assert_eq!(plan.node_count(), count);
        assert_eq!(plan.output_count(), self.output_scopes.len());
        assert_eq!(plan.route_count(), enabled);
        assert_eq!(plan.cost(), count + enabled);
        let got: Vec<usize> = plan.order().iter().map(|n| n.index()).collect();
        assert_eq!(&got, order);
        let edges = enabled_edges(&self.routes);
        let mut position = vec![usize::MAX; count];
        for (slot, node) in got.iter().enumerate() {
            assert_eq!(position[*node], usize::MAX);
            position[*node] = slot;
        }
        assert!(position.iter().all(|p| *p != usize::MAX));
        assert!(edges.iter().all(|(a, b)| position[*a] < position[*b]));
        let globals: Vec<usize> = got
            .iter()
            .copied()
            .filter(|n| self.node_scopes[*n] == Scope::Global)
            .collect();
        let voices: Vec<usize> = got
            .iter()
            .copied()
            .filter(|n| self.node_scopes[*n] == Scope::Voice)
            .collect();
        let real_globals: Vec<usize> = plan.global_order().iter().map(|n| n.index()).collect();
        let real_voices: Vec<usize> = plan.voice_order().iter().map(|n| n.index()).collect();
        assert_eq!(real_globals, globals);
        assert_eq!(real_voices, voices);
        for index in 0..MAX_NODES {
            assert_eq!(
                plan.scope_of_node(self.pool_nodes[index]),
                self.node_scopes.get(index).copied()
            );
        }
        let mut targets: Vec<RefTarget> = Vec::new();
        for node in 0..(count + 2).min(MAX_NODES) {
            for slot in 0..=17u8 {
                targets.push(RefTarget::Node(node, slot));
            }
            targets.push(RefTarget::Node(node, 255));
        }
        for output in 0..(self.output_scopes.len() + 2).min(MAX_OUTPUTS) {
            targets.push(RefTarget::Output(output));
        }
        if !thorough {
            targets.retain(|t| self.routes.iter().any(|r| r.target == *t) || rng.percent(10));
        }
        for target in targets {
            self.check_gather(plan, target, rng);
        }
    }

    fn check_gather(&self, plan: &RoutingPlan, target: RefTarget, rng: &mut Rng) {
        let count = self.node_scopes.len();
        let into: Vec<&RefRoute> = self
            .routes
            .iter()
            .filter(|r| r.enabled && r.target == target)
            .collect();
        let real = self.real_target(target);
        assert_eq!(plan.fan_in(real), into.len(), "{target:?}");
        let values: Vec<f32> = (0..count + 3)
            .map(|_| (rng.below(4001) as f32 - 2000.0) / 1000.0)
            .collect();
        let visible = match rng.below(4) {
            0 => 0,
            1 => count / 2,
            2 => count,
            _ => count + 3,
        };
        let outputs = &values[..visible];
        let capacity = match rng.below(4) {
            0 => 0,
            1 => into.len() / 2,
            2 => into.len(),
            _ => into.len() + 3,
        };
        let sentinel = Modulation {
            source: 77.0,
            amount: -77.0,
        };
        let mut out = vec![sentinel; capacity];
        let result = plan.gather(real, outputs, &mut out);
        if capacity < into.len() {
            assert_eq!(
                result,
                Err(GatherError {
                    required: into.len(),
                    provided: capacity
                }),
                "{target:?}"
            );
            for slot in &out {
                assert_eq!(slot.source.to_bits(), sentinel.source.to_bits());
                assert_eq!(slot.amount.to_bits(), sentinel.amount.to_bits());
            }
            return;
        }
        let written = result.unwrap();
        assert_eq!(written, into.len());
        for (i, slot) in out.iter().enumerate() {
            if i < written {
                let route = into[i];
                let value = outputs.get(route.source).copied().unwrap_or(0.0);
                assert_eq!(slot.source.to_bits(), value.to_bits());
                assert_eq!(slot.amount.to_bits(), route.amount.to_bits());
            } else {
                assert_eq!(slot.source.to_bits(), sentinel.source.to_bits());
                assert_eq!(slot.amount.to_bits(), sentinel.amount.to_bits());
            }
        }
    }

    fn random_target(&self, rng: &mut Rng, source_scope: Option<Scope>) -> RefTarget {
        let nodes = self.node_scopes.len().max(1);
        let outputs = self.output_scopes.len().max(1);
        for _ in 0..8 {
            let candidate = if rng.percent(75) {
                RefTarget::Node(rng.below(nodes), rng.below(4) as u8)
            } else {
                RefTarget::Output(rng.below(outputs))
            };
            let scope = match candidate {
                RefTarget::Node(n, _) => self.node_scopes.get(n),
                RefTarget::Output(o) => self.output_scopes.get(o),
            };
            let acceptable = !matches!(
                (source_scope, scope),
                (Some(Scope::Voice), Some(Scope::Global)) | (_, None)
            );
            if acceptable {
                return candidate;
            }
        }
        RefTarget::Node(0, 0)
    }

    fn rebuilt_from_enabled(&self) -> World {
        let mut fresh = World::new();
        for scope in &self.node_scopes {
            fresh.add_node(*scope);
        }
        for scope in &self.output_scopes {
            fresh.add_output(*scope);
        }
        for route in self.routes.iter().filter(|r| r.enabled) {
            fresh.add_route(route.source, route.target, route.amount, true);
        }
        fresh
    }
}

fn pure_graph(seed: u64) -> World {
    let mut rng = Rng(seed);
    let mut world = World::new();
    let nodes = 1 + rng.below(12);
    let voice_percent = [0, 20, 50, 100][rng.below(4)];
    for _ in 0..nodes {
        let scope = if rng.percent(voice_percent) {
            Scope::Voice
        } else {
            Scope::Global
        };
        world.add_node(scope);
    }
    for _ in 0..1 + rng.below(4) {
        let scope = if rng.percent(voice_percent) {
            Scope::Voice
        } else {
            Scope::Global
        };
        world.add_output(scope);
    }
    let mut permutation: Vec<usize> = (0..nodes).collect();
    for i in (1..nodes).rev() {
        permutation.swap(i, rng.below(i + 1));
    }
    let density = [5, 15, 30, 60][rng.below(4)];
    let back_edge_percent = [0, 0, 3, 10, 50][rng.below(5)];
    let routes = rng.below(1 + nodes * nodes * density / 100 + 4);
    for _ in 0..routes {
        let a = rng.below(nodes);
        let b = rng.below(nodes);
        let (low, high) = (a.min(b), a.max(b));
        let (source, target) = if rng.percent(back_edge_percent) {
            (permutation[high], permutation[low])
        } else {
            (permutation[low], permutation[high])
        };
        let source = if rng.percent(3) { target } else { source };
        let reference_target = if rng.percent(15) {
            world.random_target(&mut rng, world.node_scopes.get(source).copied())
        } else {
            RefTarget::Node(target, rng.below(4) as u8)
        };
        let amount = random_amount(&mut rng);
        let enabled = !rng.percent(25);
        world.add_route(source, reference_target, amount, enabled);
        if rng.percent(10) {
            world.add_route(source, reference_target, amount, enabled);
        }
    }
    world
}

#[test]
fn differential_random_graphs_match_the_brute_force_reference() {
    let mut cycles = 0;
    let mut orders = 0;
    let mut fan_ins = 0;
    let mut non_trivial_orders = 0;
    for seed in 0..6000u64 {
        let world = pure_graph(seed);
        let mut rng = Rng(seed ^ 0xABCD);
        world.check_builder();
        world.check_compile(&mut rng, seed % 4 == 0);
        match reference(world.node_scopes.len(), &world.routes) {
            Outcome::Cycle => cycles += 1,
            Outcome::FanIn(_) => fan_ins += 1,
            Outcome::Order(order) => {
                orders += 1;
                if order.windows(2).any(|w| w[0] > w[1]) {
                    non_trivial_orders += 1;
                }
            }
        }
    }
    assert!(cycles > 1500, "{cycles}");
    assert!(orders > 2000, "{orders}");
    assert!(non_trivial_orders > 1000, "{non_trivial_orders}");
    assert_eq!(fan_ins, 0);
}

#[test]
fn differential_cycle_detection_is_exact_on_dense_small_graphs() {
    let mut rng = Rng(0x5EED);
    let mut agree_cycle = 0;
    let mut agree_acyclic = 0;
    for _ in 0..4000 {
        let nodes = 2 + rng.below(6);
        let mut world = World::new();
        for _ in 0..nodes {
            world.add_node(Scope::Global);
        }
        world.add_output(Scope::Global);
        let edges = rng.below(nodes * 2 + 1);
        for _ in 0..edges {
            let (a, b) = (rng.below(nodes), rng.below(nodes));
            world.add_route(a, RefTarget::Node(b, 0), 0.5, !rng.percent(20));
        }
        let expected = closure_has_cycle(nodes, &enabled_edges(&world.routes));
        match world.b.compile() {
            Err(RoutingError::Cycle { path }) => {
                assert!(expected);
                world.check_cycle(&path);
                agree_cycle += 1;
            }
            Ok(_) => {
                assert!(!expected);
                agree_acyclic += 1;
            }
            Err(other) => panic!("{other:?}"),
        }
    }
    assert!(agree_cycle > 800 && agree_acyclic > 800);
}

#[test]
fn disabled_routes_and_names_are_irrelevant_to_the_plan() {
    let mut compared = 0;
    for seed in 0..3000u64 {
        let world = pure_graph(seed ^ 0x1234_5678);
        let fresh = world.rebuilt_from_enabled();
        let a = world.b.compile();
        let b = fresh.b.compile();
        match (&a, &b) {
            (Ok(x), Ok(y)) => {
                assert_eq!(x, y, "seed {seed}");
                compared += 1;
            }
            (
                Err(RoutingError::FanInExceeded { target: x }),
                Err(RoutingError::FanInExceeded { target: y }),
            ) => {
                assert_eq!(x, y);
            }
            (Err(RoutingError::Cycle { .. }), Err(RoutingError::Cycle { .. })) => {}
            _ => panic!("seed {seed}: {a:?} vs {b:?}"),
        }
        let mut renamed = world.rebuilt_from_enabled();
        for index in 0..renamed.routes.len() {
            renamed
                .b
                .set_route_name(index, format!("route-{seed}-{index}"))
                .unwrap();
        }
        assert_eq!(renamed.b.compile(), b);
    }
    assert!(compared > 1000);
}

#[test]
fn toggling_enabled_flags_round_trips_the_plan() {
    for seed in 0..1500u64 {
        let mut world = pure_graph(seed ^ 0xFEED);
        let mut rng = Rng(seed);
        let before = world.b.compile();
        let mut flipped = Vec::new();
        for index in 0..world.routes.len() {
            if rng.percent(50) {
                let target = !world.routes[index].enabled;
                world.b.set_route_enabled(index, target).unwrap();
                flipped.push((index, world.routes[index].enabled));
            }
        }
        for (index, original) in flipped.into_iter().rev() {
            world.b.set_route_enabled(index, original).unwrap();
        }
        assert_eq!(world.b.compile(), before, "seed {seed}");
    }
}

fn apply_random_operation(world: &mut World, rng: &mut Rng, hot: Option<RefTarget>, heat: usize) {
    match rng.below(100) {
        0..=7 => {
            let scope = if rng.percent(40) {
                Scope::Voice
            } else {
                Scope::Global
            };
            if world.node_scopes.len() < 12 || rng.percent(2) {
                world.add_node(scope);
            }
        }
        8..=11 => {
            let scope = if rng.percent(40) {
                Scope::Voice
            } else {
                Scope::Global
            };
            world.add_output(scope);
        }
        12..=57 => {
            let nodes = world.node_scopes.len();
            let hostile = rng.percent(20);
            let source = if hostile && rng.percent(20) {
                rng.below(MAX_NODES)
            } else {
                rng.below(nodes.max(1))
            };
            let target = if let Some(hot) = hot.filter(|_| rng.percent(heat)) {
                hot
            } else if hostile {
                match rng.below(5) {
                    0 => RefTarget::Node(rng.below(MAX_NODES), 0),
                    1 => RefTarget::Output(rng.below(MAX_OUTPUTS)),
                    2 => RefTarget::Node(rng.below(nodes.max(1)), [15, 16, 17, 255][rng.below(4)]),
                    _ => world.random_target(rng, None),
                }
            } else {
                world.random_target(rng, world.node_scopes.get(source).copied())
            };
            let amount = if hostile && rng.percent(40) {
                hostile_amount(rng)
            } else {
                random_amount(rng)
            };
            world.add_route(source, target, amount, !rng.percent(20));
        }
        58..=70 => {
            let index = random_route_index(world, rng);
            let enabled = rng.percent(60);
            let result = world.b.set_route_enabled(index, enabled);
            if index < world.routes.len() {
                result.unwrap();
                world.routes[index].enabled = enabled;
            } else {
                assert_eq!(result, Err(RoutingError::UnknownRoute));
            }
        }
        71..=78 => {
            let index = random_route_index(world, rng);
            let amount = if rng.percent(30) {
                hostile_amount(rng)
            } else {
                random_amount(rng)
            };
            let result = world.b.set_route_amount(index, amount);
            if index >= world.routes.len() {
                assert!(result.is_err());
            } else if amount.is_finite() && (-1.0..=1.0).contains(&amount) {
                result.unwrap();
                world.routes[index].amount = amount;
            } else {
                assert_eq!(result, Err(RoutingError::InvalidAmount));
            }
        }
        79..=84 => {
            let index = random_route_index(world, rng);
            let name = format!("n{}", rng.below(1000));
            let result = world.b.set_route_name(index, name.clone());
            if index < world.routes.len() {
                result.unwrap();
                world.routes[index].name = name;
            } else {
                assert_eq!(result, Err(RoutingError::UnknownRoute));
            }
        }
        _ => {
            let index = random_route_index(world, rng);
            let result = world.b.remove_route(index);
            if index < world.routes.len() {
                let removed = result.unwrap();
                let model = world.routes.remove(index);
                assert_eq!(removed.source.index(), model.source);
                assert_eq!(removed.target, world.real_target(model.target));
                assert_eq!(removed.amount.to_bits(), model.amount.to_bits());
                assert_eq!(removed.enabled, model.enabled);
                assert_eq!(removed.name, model.name);
            } else {
                assert_eq!(result.unwrap_err(), RoutingError::UnknownRoute);
            }
        }
    }
}

fn random_route_index(world: &World, rng: &mut Rng) -> usize {
    if world.routes.is_empty() || rng.percent(8) {
        world.routes.len() + rng.below(3)
    } else {
        rng.below(world.routes.len())
    }
}

#[test]
fn model_based_operation_sequences_match_the_reference_after_every_step() {
    let mut cycles = 0;
    let mut fan_ins = 0;
    let mut plans = 0;
    for seed in 0..70u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9) ^ 0x0F0F);
        let mut world = World::new();
        world.add_node(Scope::Global);
        world.add_node(Scope::Voice);
        world.add_output(Scope::Global);
        world.add_output(Scope::Voice);
        let heat = [0, 0, 30, 70][rng.below(4)];
        let hot = Some(RefTarget::Node(rng.below(3), rng.below(2) as u8));
        for step in 0..300 {
            apply_random_operation(&mut world, &mut rng, hot, heat);
            world.check_builder();
            world.check_compile(&mut rng, step % 8 == 0);
            match reference(world.node_scopes.len(), &world.routes) {
                Outcome::Cycle => cycles += 1,
                Outcome::FanIn(_) => fan_ins += 1,
                Outcome::Order(_) => plans += 1,
            }
        }
    }
    assert!(cycles > 2000, "{cycles}");
    assert!(fan_ins > 50, "{fan_ins}");
    assert!(plans > 500, "{plans}");
}

#[test]
fn removing_and_readding_routes_keeps_model_and_builder_in_sync() {
    let mut rng = Rng(99);
    let mut world = World::new();
    for i in 0..8 {
        world.add_node(if i % 3 == 0 {
            Scope::Voice
        } else {
            Scope::Global
        });
    }
    world.add_output(Scope::Global);
    world.add_output(Scope::Voice);
    for _ in 0..60 {
        let source = rng.below(8);
        let target = world.random_target(&mut rng, world.node_scopes.get(source).copied());
        world.add_route(source, target, random_amount(&mut rng), true);
    }
    for _ in 0..300 {
        let index = rng.below(world.routes.len());
        let removed = world.b.remove_route(index).unwrap();
        world.routes.remove(index);
        let position = rng.below(world.routes.len() + 1);
        let mut tail = world.b.routes()[position..].to_vec();
        for _ in position..world.routes.len() {
            world.b.remove_route(position).unwrap();
        }
        world.routes.truncate(position);
        let mut restore = vec![removed];
        restore.append(&mut tail);
        for route in restore {
            let source = route.source.index();
            let target = match route.target {
                Target::Node(n, slot) => RefTarget::Node(n.index(), slot),
                Target::Output(o) => RefTarget::Output(o.index()),
            };
            world.add_route(source, target, route.amount, route.enabled);
        }
        world.check_builder();
        world.check_compile(&mut rng, false);
    }
}

#[test]
fn heavy_fan_in_boundary_random_counts() {
    let mut rng = Rng(7);
    for _ in 0..400 {
        let mut world = World::new();
        for _ in 0..4 {
            world.add_node(Scope::Global);
        }
        world.add_output(Scope::Global);
        world.add_output(Scope::Global);
        let mut expected_over: Vec<RefTarget> = Vec::new();
        for target in [
            RefTarget::Node(2, 0),
            RefTarget::Node(2, 3),
            RefTarget::Node(3, 0),
            RefTarget::Output(0),
            RefTarget::Output(1),
        ] {
            let enabled = 30 + rng.below(6);
            let disabled = rng.below(5);
            for _ in 0..enabled {
                world.add_route(rng.below(2), target, 0.5, true);
            }
            for _ in 0..disabled {
                world.add_route(rng.below(2), target, 0.5, false);
            }
            if enabled > MAX_FAN_IN {
                expected_over.push(target);
            }
        }
        expected_over.sort();
        match world.b.compile() {
            Err(RoutingError::FanInExceeded { target }) => {
                assert_eq!(target, world.real_target(expected_over[0]));
            }
            Ok(plan) => {
                assert!(expected_over.is_empty());
                assert_eq!(
                    plan.route_count(),
                    world.routes.iter().filter(|r| r.enabled).count()
                );
            }
            other => panic!("{other:?}"),
        }
        world.check_compile(&mut rng, true);
    }
}
