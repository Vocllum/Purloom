use purloom_devices::factory::TEMPLATES;
use purloom_devices::ModuleRegistry;

fn field(node: &str, key: &str) -> String {
    let marker = format!("\"{key}\":");
    let (_, rest) = node
        .split_once(&marker)
        .unwrap_or_else(|| panic!("no {key} in {node}"));
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].trim_matches('"').to_owned()
}

fn nodes_of(json: &str) -> Vec<(String, u32)> {
    let compact: String = json.chars().filter(|c| !c.is_whitespace()).collect();
    let Some((_, array)) = compact.split_once("\"nodes\":[") else {
        return Vec::new();
    };
    let (mut nodes, mut depth, mut start) = (Vec::new(), 0_i32, 0);
    for (at, c) in array.char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    start = at;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let node = &array[start..=at];
                    let version = field(node, "module_version");
                    let version = version.parse().expect("module_version is a number");
                    nodes.push((field(node, "kind"), version));
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    nodes
}

#[test]
fn every_template_names_itself_once_and_only_registered_modules() {
    let registry = ModuleRegistry::builtin();
    for (index, template) in TEMPLATES.iter().enumerate() {
        let (kind, version) = (template.kind, template.version);
        let header = format!("\"kind\":\"{kind}\",\"suite_version\":{version},");
        assert!(template.json.contains(&header), "{kind}@{version}");
        let file = "\"format\":\"purloom-suite\",\"version\":1,\"min_reader\":1,";
        assert!(template.json.contains(file), "{kind}@{version} file header");
        for other in &TEMPLATES[index + 1..] {
            assert!((other.kind, other.version) != (kind, version));
        }
        let nodes = nodes_of(template.json);
        assert!(!nodes.is_empty(), "{kind}@{version} has no nodes");
        for (module, module_version) in nodes {
            let known = registry.module(&module, module_version);
            assert!(
                known.is_some() || (module == "purloom.suite" && module_version == 1),
                "{kind}@{version}: {module}@{module_version}"
            );
        }
    }
}

#[test]
fn the_basic_synth_is_in_the_table_with_nine_registered_nodes() {
    let synth = TEMPLATES
        .iter()
        .find(|template| (template.kind, template.version) == ("purloom.basic-synth", 1))
        .unwrap();
    assert_eq!(nodes_of(synth.json).len(), 9);
}

#[test]
fn expanded_factory_presets_preserve_original_prefix_and_avoid_search_collisions() {
    assert_eq!(TEMPLATES.len(), 14);
    assert_eq!(
        TEMPLATES[..4].iter().map(|t| t.kind).collect::<Vec<_>>(),
        [
            "purloom.basic-synth",
            "purloom.gain-effect",
            "purloom.peak-eq",
            "purloom.drum-kit",
        ]
    );
    let added: Vec<_> = TEMPLATES[4..11].iter().map(|t| t.kind).collect();
    assert_eq!(
        added,
        [
            "purloom.mod-matrix-voice",
            "purloom.feedback-echo",
            "purloom.audio-rate-fm",
            "purloom.reverb",
            "purloom.delay",
            "purloom.compressor",
            "purloom.chorus",
        ]
    );
    for template in &TEMPLATES[4..11] {
        let lower = template.json.to_ascii_lowercase();
        for forbidden in [
            "\"name\":\"gain",
            "\"name\":\"peak",
            "\"name\":\"basic",
            "synth",
            "drum",
        ] {
            assert!(
                !lower.contains(forbidden),
                "{} should not contain {forbidden}",
                template.kind
            );
        }
    }
    let stock_instruments: Vec<_> = TEMPLATES[11..].iter().map(|t| t.kind).collect();
    assert_eq!(
        stock_instruments,
        [
            "purloom.wavetable-synth",
            "purloom.fm-synth",
            "purloom.drum-machine",
        ]
    );
}

#[test]
fn the_node_scan_reads_every_node_whatever_the_order_of_its_keys_and_the_spacing() {
    let json = r#"{"kind":"purloom.suite-file","suite_version":1,"suite":{"nodes":[
        {"id":1,"kind":"purloom.note","module_version":1,"params":{"voices":0.5},"def":1},
        {"def":2, "module_version": 2, "params":{}, "kind": "purloom.osc", "id":2},
        { "kind" : "purloom.vca" , "module_version" : 3 }
    ],"wires":[{"id":9,"from":{"key":"a"},"to":{"key":"b"},"amount":1.0}]}}"#;
    let found: Vec<(String, u32)> = nodes_of(json)
        .into_iter()
        .map(|(kind, version)| (kind.to_owned(), version))
        .collect();
    let wanted = [("purloom.note", 1), ("purloom.osc", 2), ("purloom.vca", 3)];
    assert_eq!(
        found,
        wanted.map(|(kind, version)| (kind.to_owned(), version))
    );
}
