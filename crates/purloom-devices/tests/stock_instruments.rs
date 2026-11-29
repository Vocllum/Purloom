mod common;
mod modsupport;

use std::collections::HashMap;

use modsupport::{build, def, note, Case};
use purloom_devices::factory::TEMPLATES;
use purloom_devices::modulator::{Tick, CONTROL_FRAMES};
use purloom_devices::{
    check_descriptor_wire_keys, check_wire, check_wire_keys, Conversion, Dir, Domain, Event,
    EventBuf, EventKind, Frame, Io, ModuleDescription, ModuleRegistry, ModuleRuntime, Normalized,
    ParameterId, PortDesc, PortIn, PortOut, ScopeCap, Slope, Unit,
};

#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(src: &str) -> Result<Self, String> {
        let mut p = Parser {
            bytes: src.as_bytes(),
            pos: 0,
        };
        let value = p.value()?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(format!("trailing bytes at {}", p.pos));
        }
        Ok(value)
    }

    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        self.as_f64().map(|n| n as u64)
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    fn as_obj(&self) -> Option<&[(String, Json)]> {
        match self {
            Json::Obj(o) => Some(o.as_slice()),
            _ => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, expected: u8) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(format!(
                "expected {:?} at {}, got {:?}",
                expected as char, self.pos, other
            )),
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') if self.bytes[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(Json::Bool(true))
            }
            Some(b'f') if self.bytes[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(Json::Bool(false))
            }
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(Json::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.number().map(Json::Num),
            other => Err(format!("unexpected {:?} at {}", other, self.pos)),
        }
    }

    fn object(&mut self) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(entries));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.expect(b':')?;
            let val = self.value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                other => return Err(format!("object syntax at {}: {:?}", self.pos, other)),
            }
        }
        Ok(Json::Obj(entries))
    }

    fn array(&mut self) -> Result<Json, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                other => return Err(format!("array syntax at {}: {:?}", self.pos, other)),
            }
        }
        Ok(Json::Arr(items))
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while let Some(b) = self.peek() {
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                let esc = self
                    .peek()
                    .ok_or_else(|| "unterminated escape".to_owned())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    _ => return Err(format!("unsupported escape \\{}", esc as char)),
                }
            } else {
                out.push(b as char);
            }
        }
        Err("unterminated string".to_owned())
    }

    fn number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|e| e.to_string())?;
        s.parse::<f64>().map_err(|e| e.to_string())
    }
}

struct CompiledNode {
    id: u64,
    desc: ModuleDescription,
    runtime: Box<dyn ModuleRuntime>,
    base_params: Vec<f32>,
    out_audio: Vec<[Vec<f32>; 2]>,
    out_control: Vec<f32>,
    prev_control: Vec<f32>,
    out_events: Vec<EventBuf>,
}

#[derive(Clone)]
enum Endpoint {
    Root(String),
    Node(u64, String),
}

#[derive(Clone)]
struct CompiledWire {
    from: Endpoint,
    to: Endpoint,
    amount: f32,
}

struct CompiledSuite {
    nodes: Vec<CompiledNode>,
    wires: Vec<CompiledWire>,
    order: Vec<usize>,
    grid: i64,
}

fn parse_endpoint(val: &Json) -> Endpoint {
    let key = val.get("key").and_then(Json::as_str).unwrap().to_owned();
    match val.get("node").and_then(Json::as_u64) {
        Some(node) => Endpoint::Node(node, key),
        None => Endpoint::Root(key),
    }
}

fn root_port_desc(port_json: &Json) -> PortDesc {
    let key = port_json.get("key").and_then(Json::as_str).unwrap();
    let domain = match port_json.get("domain").and_then(Json::as_str).unwrap() {
        "audio" => Domain::Audio,
        "control" => Domain::Control,
        "event" => Domain::Event,
        other => panic!("unknown root port domain {other}"),
    };
    // Root input port is a source (Out) inside the suite; root output port is a sink (In).
    let dir = match port_json.get("dir").and_then(Json::as_str).unwrap() {
        "in" => Dir::Out,
        "out" => Dir::In,
        other => panic!("unknown root port dir {other}"),
    };
    let channels = port_json.get("channels").and_then(Json::as_u64).unwrap() as u8;
    PortDesc {
        id: ParameterId::new(key).unwrap(),
        name: key.into(),
        domain,
        dir,
        unit: Unit::Unitless,
        channels,
        fallback: false,
    }
}

fn compile_factory_suite(kind: &str, sample_rate: u32) -> CompiledSuite {
    let template = TEMPLATES
        .iter()
        .find(|t| t.kind == kind && t.version == 1)
        .unwrap_or_else(|| panic!("factory template {kind}@1 not found"));

    let root = Json::parse(template.json).unwrap_or_else(|e| panic!("{kind}: invalid JSON: {e}"));
    assert_eq!(
        root.get("format").and_then(Json::as_str),
        Some("purloom-suite")
    );
    assert_eq!(root.get("kind").and_then(Json::as_str), Some(kind));

    let suite = root.get("suite").expect("suite object");
    let registry = ModuleRegistry::builtin();

    let root_ports: HashMap<String, PortDesc> = suite
        .get("ports")
        .and_then(Json::as_arr)
        .expect("ports array")
        .iter()
        .map(|p| {
            let desc = root_port_desc(p);
            (desc.id.as_str().to_owned(), desc)
        })
        .collect();
    assert!(root_ports.contains_key("notes"));
    assert!(root_ports.contains_key("audio_out"));

    let mut nodes = Vec::new();
    let mut id_to_idx = HashMap::new();
    for node_json in suite.get("nodes").and_then(Json::as_arr).expect("nodes") {
        let id = node_json.get("id").and_then(Json::as_u64).expect("node id");
        assert_eq!(
            node_json.get("enabled").and_then(Json::as_bool),
            Some(true),
            "{kind}: node {id} should be enabled"
        );
        let mod_kind = node_json
            .get("kind")
            .and_then(Json::as_str)
            .expect("node kind");
        let mod_ver = node_json
            .get("module_version")
            .and_then(Json::as_u64)
            .expect("module_version") as u32;
        let mod_def = registry
            .module(mod_kind, mod_ver)
            .unwrap_or_else(|| panic!("{kind}: unregistered module {mod_kind}@{mod_ver}"));
        let stored_params = node_json
            .get("params")
            .and_then(Json::as_obj)
            .expect("node params");

        let mut actual = Vec::new();
        for pdef in mod_def.description.params.definitions() {
            let spec = pdef.spec();
            let norm = stored_params
                .iter()
                .find(|(k, _)| k == pdef.id().as_str())
                .and_then(|(_, v)| v.as_f64())
                .map(|v| {
                    Normalized::new(v as f32)
                        .unwrap_or_else(|_| panic!("{kind}: param {} out of [0,1]: {v}", pdef.id()))
                })
                .unwrap_or_else(|| spec.default_normalized());
            actual.push(spec.denormalize(norm));
        }

        // Reject unknown params in factory JSON.
        for (k, _) in stored_params {
            assert!(
                mod_def.description.params.get(k).is_some(),
                "{kind}: unknown param {k} on node {id} ({mod_kind})"
            );
        }

        let runtime = build(mod_def, sample_rate, &actual);
        let port_count = mod_def.description.ports.len();
        id_to_idx.insert(id, nodes.len());
        nodes.push(CompiledNode {
            id,
            desc: mod_def.description.clone(),
            runtime,
            base_params: actual,
            out_audio: vec![
                [
                    vec![0.0; CONTROL_FRAMES as usize],
                    vec![0.0; CONTROL_FRAMES as usize]
                ];
                port_count
            ],
            out_control: vec![0.0; port_count],
            prev_control: vec![0.0; port_count],
            out_events: (0..port_count).map(|_| EventBuf::new(64)).collect(),
        });
    }

    let mut wires = Vec::new();
    for wire_json in suite.get("wires").and_then(Json::as_arr).expect("wires") {
        let from = parse_endpoint(wire_json.get("from").expect("wire from"));
        let to = parse_endpoint(wire_json.get("to").expect("wire to"));
        let amount = wire_json
            .get("amount")
            .and_then(Json::as_f64)
            .unwrap_or(1.0) as f32;

        // Validate every wire against ModuleDescription & ModuleDescriptor contracts.
        match (&from, &to) {
            (Endpoint::Node(fid, fkey), Endpoint::Node(tid, tkey)) => {
                let fnode = &nodes[id_to_idx[fid]];
                let tnode = &nodes[id_to_idx[tid]];
                check_wire_keys(&fnode.desc, fkey, &tnode.desc, tkey).unwrap_or_else(|e| {
                    panic!(
                        "{kind}: invalid wire {}.{} -> {}.{}: {e:?}",
                        fnode.desc.kind, fkey, tnode.desc.kind, tkey
                    )
                });
                let fdesc = registry
                    .descriptor(fnode.desc.kind, fnode.desc.version)
                    .unwrap();
                let tdesc = registry
                    .descriptor(tnode.desc.kind, tnode.desc.version)
                    .unwrap();
                check_descriptor_wire_keys(&fdesc, fkey, &tdesc, tkey).unwrap_or_else(|e| {
                    panic!(
                        "{kind}: descriptor wire rejected {}.{} -> {}.{}: {e:?}",
                        fnode.desc.kind, fkey, tnode.desc.kind, tkey
                    )
                });
            }
            (Endpoint::Root(rkey), Endpoint::Node(tid, tkey)) => {
                let rport = root_ports
                    .get(rkey)
                    .unwrap_or_else(|| panic!("{kind}: missing root port {rkey}"));
                let tnode = &nodes[id_to_idx[tid]];
                let tport = tnode.desc.port(tkey).unwrap_or_else(|| {
                    panic!("{kind}: missing target port {}.{tkey}", tnode.desc.kind)
                });
                check_wire(rport, &tport).unwrap_or_else(|e| {
                    panic!(
                        "{kind}: invalid root wire {rkey} -> {}.{tkey}: {e:?}",
                        tnode.desc.kind
                    )
                });
            }
            (Endpoint::Node(fid, fkey), Endpoint::Root(rkey)) => {
                let fnode = &nodes[id_to_idx[fid]];
                let fport = fnode.desc.port(fkey).unwrap_or_else(|| {
                    panic!("{kind}: missing source port {}.{fkey}", fnode.desc.kind)
                });
                let rport = root_ports
                    .get(rkey)
                    .unwrap_or_else(|| panic!("{kind}: missing root port {rkey}"));
                check_wire(&fport, rport).unwrap_or_else(|e| {
                    panic!(
                        "{kind}: invalid output wire {}.{fkey} -> {rkey}: {e:?}",
                        fnode.desc.kind
                    )
                });
            }
            (Endpoint::Root(_), Endpoint::Root(_)) => panic!("{kind}: direct root-to-root wire"),
        }

        wires.push(CompiledWire { from, to, amount });
    }

    // Validate exposed parameters & Init preset values.
    let exposed = suite
        .get("exposed")
        .and_then(Json::as_arr)
        .expect("exposed");
    let mut exposed_keys = Vec::new();
    for exp in exposed {
        let key = exp.get("key").and_then(Json::as_str).expect("exposed key");
        let node_id = exp
            .get("node")
            .and_then(Json::as_u64)
            .expect("exposed node");
        let target = exp
            .get("target")
            .and_then(Json::as_str)
            .expect("exposed target");
        let node = &nodes[id_to_idx[&node_id]];
        assert!(
            node.desc.params.get(target).is_some(),
            "{kind}: exposed {key} targets missing param {target} on {}",
            node.desc.kind
        );
        exposed_keys.push(key.to_owned());
    }
    let presets = suite
        .get("presets")
        .and_then(Json::as_arr)
        .expect("presets");
    assert!(!presets.is_empty(), "{kind}: missing Init preset");
    for preset in presets {
        let values = preset
            .get("values")
            .and_then(Json::as_obj)
            .expect("preset values");
        for (k, v) in values {
            assert!(
                exposed_keys.contains(k),
                "{kind}: preset references non-exposed key {k}"
            );
            let n = v.as_f64().expect("preset number");
            assert!(
                (0.0..=1.0).contains(&n),
                "{kind}: preset {k}={n} out of [0, 1]"
            );
        }
    }

    // Topological sort of nodes for acyclic execution.
    let n = nodes.len();
    let mut indeg = vec![0usize; n];
    let mut adj = vec![Vec::<usize>::new(); n];
    for w in &wires {
        if let (Endpoint::Node(fid, _), Endpoint::Node(tid, _)) = (&w.from, &w.to) {
            let fi = id_to_idx[fid];
            let ti = id_to_idx[tid];
            adj[fi].push(ti);
            indeg[ti] += 1;
        }
    }
    let mut queue: Vec<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(u) = queue.pop() {
        order.push(u);
        for &v in &adj[u] {
            indeg[v] -= 1;
            if indeg[v] == 0 {
                queue.push(v);
            }
        }
    }
    assert_eq!(order.len(), n, "{kind}: unexpected cycle in suite graph");

    CompiledSuite {
        nodes,
        wires,
        order,
        grid: 0,
    }
}

impl CompiledSuite {
    fn render_block(&mut self, events: &[Event]) -> ([f32; 32], [f32; 32]) {
        let frames = CONTROL_FRAMES as usize;
        let id_to_idx: HashMap<u64, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect();

        for &idx in &self.order {
            let node_id = self.nodes[idx].id;
            let port_count = self.nodes[idx].desc.ports.len();
            let param_count = self.nodes[idx].base_params.len();

            let mut in_audio_l = vec![Vec::<f32>::new(); port_count];
            let mut in_audio_r = vec![Vec::<f32>::new(); port_count];
            let mut in_control = vec![Slope::default(); port_count];
            let mut in_events = vec![Vec::<Event>::new(); port_count];
            let mut param_slopes: Vec<Slope> = self.nodes[idx]
                .base_params
                .iter()
                .map(|&v| Slope { from: v, to: v })
                .collect();

            for wire in &self.wires {
                let Endpoint::Node(tid, ref tkey) = wire.to else {
                    continue;
                };
                if tid != node_id {
                    continue;
                }

                // Check if destination is an explicit port or an implicit parameter modulation target.
                if let Some(tport_idx) = self.nodes[idx]
                    .desc
                    .ports
                    .iter()
                    .position(|p| p.id.as_str() == tkey)
                {
                    let tport = &self.nodes[idx].desc.ports[tport_idx];
                    match &wire.from {
                        Endpoint::Root(rkey) if rkey == "notes" => {
                            in_events[tport_idx].extend_from_slice(events);
                        }
                        Endpoint::Node(fid, fkey) => {
                            let fidx = id_to_idx[fid];
                            let fport_idx = self.nodes[fidx]
                                .desc
                                .ports
                                .iter()
                                .position(|p| p.id.as_str() == fkey)
                                .unwrap();
                            let fport = &self.nodes[fidx].desc.ports[fport_idx];
                            let conv = check_wire(fport, tport).unwrap();
                            match (fport.domain, tport.domain, conv) {
                                (Domain::Audio, Domain::Audio, _) => {
                                    if in_audio_l[tport_idx].is_empty() {
                                        in_audio_l[tport_idx] = vec![0.0; frames];
                                        in_audio_r[tport_idx] = vec![0.0; frames];
                                    }
                                    for i in 0..frames {
                                        let fl = self.nodes[fidx].out_audio[fport_idx][0][i]
                                            * wire.amount;
                                        let fr = if fport.channels == 2 {
                                            self.nodes[fidx].out_audio[fport_idx][1][i]
                                                * wire.amount
                                        } else {
                                            fl
                                        };
                                        in_audio_l[tport_idx][i] += fl;
                                        in_audio_r[tport_idx][i] += fr;
                                    }
                                }
                                (Domain::Control, Domain::Audio, Conversion::Ramp) => {
                                    if in_audio_l[tport_idx].is_empty() {
                                        in_audio_l[tport_idx] = vec![0.0; frames];
                                        in_audio_r[tport_idx] = vec![0.0; frames];
                                    }
                                    let from_v = self.nodes[fidx].prev_control[fport_idx];
                                    let to_v = self.nodes[fidx].out_control[fport_idx];
                                    for i in 0..frames {
                                        let frac = (i + 1) as f32 / frames as f32;
                                        let v = (from_v + (to_v - from_v) * frac) * wire.amount;
                                        in_audio_l[tport_idx][i] += v;
                                        in_audio_r[tport_idx][i] += v;
                                    }
                                }
                                (Domain::Control, Domain::Control, _) => {
                                    let from_v =
                                        self.nodes[fidx].prev_control[fport_idx] * wire.amount;
                                    let to_v =
                                        self.nodes[fidx].out_control[fport_idx] * wire.amount;
                                    in_control[tport_idx].from += from_v;
                                    in_control[tport_idx].to += to_v;
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                } else if let Some(pidx) = self.nodes[idx]
                    .desc
                    .params
                    .definitions()
                    .iter()
                    .position(|p| p.id().as_str() == tkey)
                {
                    if let Endpoint::Node(fid, fkey) = &wire.from {
                        let fidx = id_to_idx[fid];
                        let fport_idx = self.nodes[fidx]
                            .desc
                            .ports
                            .iter()
                            .position(|p| p.id.as_str() == fkey)
                            .unwrap();
                        let spec = self.nodes[idx].desc.params.definitions()[pidx].spec();
                        let span = spec.max() - spec.min();
                        let delta_from =
                            self.nodes[fidx].prev_control[fport_idx] * wire.amount * span;
                        let delta_to = self.nodes[fidx].out_control[fport_idx] * wire.amount * span;
                        param_slopes[pidx].from =
                            (param_slopes[pidx].from + delta_from).clamp(spec.min(), spec.max());
                        param_slopes[pidx].to =
                            (param_slopes[pidx].to + delta_to).clamp(spec.min(), spec.max());
                    }
                }
            }

            let node = &mut self.nodes[idx];
            node.prev_control.copy_from_slice(&node.out_control);
            let ins: Vec<PortIn<'_>> = (0..port_count)
                .map(|p| PortIn {
                    audio: [&in_audio_l[p], &in_audio_r[p]],
                    control: in_control[p],
                    events: &in_events[p],
                })
                .collect();
            let mut outs: Vec<PortOut<'_>> = node
                .out_audio
                .iter_mut()
                .zip(&mut node.out_events)
                .map(|([l, r], ev)| {
                    l.fill(0.0);
                    r.fill(0.0);
                    ev.clear();
                    PortOut {
                        audio: [l, r],
                        control: 0.0,
                        events: ev,
                    }
                })
                .collect();
            let frame = Frame {
                frames: CONTROL_FRAMES,
                offset: 0,
                length: CONTROL_FRAMES,
                tick: Some(Tick::free(CONTROL_FRAMES)),
                grid: self.grid,
            };
            let mut io = Io::new(frame, &ins, &mut outs, &param_slopes[..param_count]);
            node.runtime.process(&mut io);
            for (p, dst) in node.out_control.iter_mut().enumerate() {
                *dst = io.control_written(p);
            }
        }

        let mut out_l = [0.0f32; 32];
        let mut out_r = [0.0f32; 32];
        for wire in &self.wires {
            if let (Endpoint::Node(fid, fkey), Endpoint::Root(rkey)) = (&wire.from, &wire.to) {
                if rkey == "audio_out" {
                    let fidx = id_to_idx[fid];
                    let fport_idx = self.nodes[fidx]
                        .desc
                        .ports
                        .iter()
                        .position(|p| p.id.as_str() == fkey)
                        .unwrap();
                    let channels = self.nodes[fidx].desc.ports[fport_idx].channels;
                    for i in 0..frames {
                        let l = self.nodes[fidx].out_audio[fport_idx][0][i] * wire.amount;
                        let r = if channels == 2 {
                            self.nodes[fidx].out_audio[fport_idx][1][i] * wire.amount
                        } else {
                            l
                        };
                        out_l[i] += l;
                        out_r[i] += r;
                    }
                }
            }
        }

        self.grid += i64::from(CONTROL_FRAMES);
        (out_l, out_r)
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

fn render_note_cycle(kind: &str, key: u8, velocity: f32) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let mut suite = compile_factory_suite(kind, 48_000);
    let mut held_l = Vec::new();
    let mut held_r = Vec::new();
    let mut tail_l = Vec::new();

    for block in 0..160 {
        let evs = if block == 0 {
            vec![note(0, EventKind::NoteOn, key, velocity)]
        } else {
            Vec::new()
        };
        let (l, r) = suite.render_block(&evs);
        held_l.extend_from_slice(&l);
        held_r.extend_from_slice(&r);
    }

    for block in 0..1_200 {
        let evs = if block == 0 {
            vec![note(suite.grid, EventKind::NoteOff, key, 0.0)]
        } else {
            Vec::new()
        };
        let (l, r) = suite.render_block(&evs);
        assert!(l.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
        assert!(r.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
        tail_l.extend_from_slice(&l);
    }

    (held_l, held_r, tail_l)
}

#[test]
fn factory_wavetable_synth_parses_compiles_and_responds_to_midi() {
    let (loud_l, loud_r, tail_l) = render_note_cycle("purloom.wavetable-synth", 60, 0.9);
    let (soft_l, _, _) = render_note_cycle("purloom.wavetable-synth", 60, 0.25);

    assert!(loud_l.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
    assert!(loud_r.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
    assert!(
        rms(&loud_l) > 0.05,
        "wavetable synth should emit audio on note-on"
    );
    assert!(
        rms(&loud_l) > rms(&soft_l) * 2.5,
        "wavetable synth must scale with velocity"
    );
    let stereo_diff: f32 = loud_l
        .iter()
        .zip(&loud_r)
        .map(|(l, r)| (l - r).abs())
        .sum::<f32>()
        / loud_l.len() as f32;
    assert!(
        stereo_diff > 0.01,
        "wavetable synth unison should preserve stereo width through stereo-voice-sum"
    );
    assert!(
        rms(&tail_l[tail_l.len() - 1024..]) < 1e-3,
        "wavetable synth must release to silence after note-off"
    );
}

#[test]
fn factory_fm_synth_parses_compiles_and_responds_to_midi() {
    let (loud_l, loud_r, tail_l) = render_note_cycle("purloom.fm-synth", 64, 0.95);
    let (soft_l, _, _) = render_note_cycle("purloom.fm-synth", 64, 0.25);

    assert!(loud_l.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
    assert!(loud_r.iter().all(|x| x.is_finite() && x.abs() <= 4.0));
    assert!(rms(&loud_l) > 0.05, "fm synth should emit audio on note-on");
    assert!(
        rms(&loud_l) > rms(&soft_l) * 2.5,
        "fm synth must respond to velocity"
    );
    assert!(
        rms(&tail_l[tail_l.len() - 1024..]) < 1e-3,
        "fm synth must decay to silence after note-off"
    );
}

#[test]
fn factory_drum_machine_parses_compiles_and_handles_pads_velocity_and_choke() {
    // Verify Kick (36), Snare (38), Closed Hat (42), Open Hat (46) all emit stereo audio.
    for key in [36u8, 38, 42, 46] {
        let mut suite = compile_factory_suite("purloom.drum-machine", 48_000);
        let mut l_all = Vec::new();
        let mut r_all = Vec::new();
        for block in 0..48 {
            let evs = if block == 0 {
                vec![note(0, EventKind::NoteOn, key, 0.9)]
            } else {
                Vec::new()
            };
            let (l, r) = suite.render_block(&evs);
            l_all.extend_from_slice(&l);
            r_all.extend_from_slice(&r);
        }
        assert!(l_all.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(r_all.iter().all(|x| x.is_finite() && x.abs() <= 2.0));
        assert!(rms(&l_all) + rms(&r_all) > 0.02, "drum key {key} silent");
    }

    // Velocity scaling on Kick.
    let mut soft_suite = compile_factory_suite("purloom.drum-machine", 48_000);
    let mut loud_suite = compile_factory_suite("purloom.drum-machine", 48_000);
    let (mut sl, mut ll) = (Vec::new(), Vec::new());
    for block in 0..32 {
        let (se, le) = if block == 0 {
            (
                vec![note(0, EventKind::NoteOn, 36, 0.2)],
                vec![note(0, EventKind::NoteOn, 36, 1.0)],
            )
        } else {
            (Vec::new(), Vec::new())
        };
        sl.extend_from_slice(&soft_suite.render_block(&se).0);
        ll.extend_from_slice(&loud_suite.render_block(&le).0);
    }
    assert!(rms(&ll) > rms(&sl) * 2.0);

    // Choke test through compiled suite: Open Hat (46) choked by Closed Hat (42) drops far below unchoked tail.
    let mut unchoked = compile_factory_suite("purloom.drum-machine", 48_000);
    let mut choked = compile_factory_suite("purloom.drum-machine", 48_000);
    let (mut unchoked_tail, mut choked_tail) = (Vec::new(), Vec::new());
    for block in 0..200 {
        let u_evs = if block == 0 {
            vec![note(0, EventKind::NoteOn, 46, 0.95)]
        } else {
            Vec::new()
        };
        let c_evs = if block == 0 {
            vec![note(0, EventKind::NoteOn, 46, 0.95)]
        } else if block == 16 {
            vec![note(choked.grid, EventKind::NoteOn, 42, 0.1)]
        } else {
            Vec::new()
        };
        let (ul, _) = unchoked.render_block(&u_evs);
        let (cl, _) = choked.render_block(&c_evs);
        if block >= 80 {
            unchoked_tail.extend_from_slice(&ul);
            choked_tail.extend_from_slice(&cl);
        }
    }
    assert!(
        rms(&unchoked_tail) > rms(&choked_tail) * 5.0,
        "Closed Hat must choke Open Hat tail in compiled drum-machine suite"
    );
}

#[test]
fn stock_instrument_modules_satisfy_device_contract() {
    let reg = ModuleRegistry::builtin();
    for (kind, scope) in [
        ("purloom.wavetable-osc", ScopeCap::Either),
        ("purloom.fm-voice", ScopeCap::Either),
        ("purloom.drum-pad-bank", ScopeCap::Global),
    ] {
        let d = &reg.module(kind, 1).unwrap().description;
        assert_eq!(d.caps.scope, scope);
        assert!(d.caps.state_bytes > 0);
        assert!(reg.descriptor(kind, 1).is_some());
    }

    Case::new(def("purloom.wavetable-osc"), 128, &|rig| {
        let gain = vec![0.8f32; 128];
        rig.feed_audio(1, 0, &gain);
    })
    .stateful()
    .check();

    Case::new(def("purloom.fm-voice"), 128, &|rig| {
        let mut gate = vec![1.0f32; 96];
        gate.resize(128, 0.0);
        let vel = vec![0.85f32; 128];
        rig.feed_audio(1, 0, &gate);
        rig.feed_audio(2, 0, &vel);
    })
    .stateful()
    .check();

    Case::new(def("purloom.drum-pad-bank"), 128, &|rig| {
        rig.push_event(0, note(0, EventKind::NoteOn, 36, 0.9));
        rig.push_event(0, note(24, EventKind::NoteOn, 46, 0.8));
        rig.push_event(0, note(80, EventKind::NoteOn, 42, 0.7));
    })
    .stateful()
    .check();
}
