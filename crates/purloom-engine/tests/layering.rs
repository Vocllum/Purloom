use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const LAUNCHER_SOURCE: &str = "purloom-engine/src/launcher.rs";
const LAUNCHER_CORE_IMPORT: &str =
    "use purloom_core::{ClipId, LauncherSlot, Meter, MeterMap, RateMap, Tick, TrackId, PPQ};";
const LAUNCHER_CORE_TEST_IMPORT: &str = "use purloom_core::{Tempo, TempoMap};";
const WARP_PLAYER_SOURCE: &str = "purloom-engine/src/warp_player.rs";
const WARP_AUDIO_IO_ITEMS: [&str; 9] = [
    "Pcm",
    "WarpAlgorithm",
    "WarpAnchor",
    "WarpBoundary",
    "WarpConfig",
    "WarpError",
    "WarpMap",
    "WarpSource",
    "WarpStreamer",
];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn manifest(crate_name: &str) -> String {
    let path = workspace()
        .join("crates")
        .join(crate_name)
        .join("Cargo.toml");
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn dependency_header(header: &str) -> Option<Option<String>> {
    for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if header == kind || header.ends_with(&format!(".{kind}")) {
            return Some(None);
        }
        if let Some(index) = header.rfind(&format!("{kind}.")) {
            if index == 0 || header.as_bytes()[index - 1] == b'.' {
                let name = header[index + kind.len() + 1..].trim_matches(['"', '\'']);
                return Some(Some(name.to_owned()));
            }
        }
    }
    None
}

fn dependencies(manifest: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut inside_table = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_end_matches(']').trim();
            inside_table = false;
            match dependency_header(header) {
                Some(Some(name)) => {
                    found.insert(name);
                }
                Some(None) => inside_table = true,
                None => {}
            }
            continue;
        }
        if inside_table {
            let key = line.split('=').next().unwrap_or("");
            let name = key.split('.').next().unwrap_or("").trim().trim_matches('"');
            if !name.is_empty() {
                found.insert(name.to_owned());
            }
        }
    }
    found
}

fn workspace_edges(manifest: &str) -> BTreeSet<String> {
    dependencies(manifest)
        .into_iter()
        .filter(|name| name.starts_with("purloom-"))
        .collect()
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

fn check_layers(
    core: &str,
    dsp: &str,
    devices: &str,
    audio_io: &str,
    engine: &str,
) -> Result<(), String> {
    if !workspace_edges(core).is_empty() {
        return Err(format!("core depends on {:?}", workspace_edges(core)));
    }
    if !dependencies(dsp).is_empty() {
        return Err(format!("dsp depends on {:?}", dependencies(dsp)));
    }
    let device_dependencies = dependencies(devices);
    if device_dependencies != names(&["purloom-audio-io", "purloom-dsp"]) {
        return Err(format!("devices depends on {device_dependencies:?}"));
    }
    if workspace_edges(audio_io) != names(&["purloom-core"]) {
        return Err(format!(
            "audio-io depends on {:?}",
            workspace_edges(audio_io)
        ));
    }
    let engine_edges = workspace_edges(engine);
    if engine_edges
        != names(&[
            "purloom-audio-io",
            "purloom-core",
            "purloom-devices",
            "purloom-dsp",
            "purloom-plugin-host",
        ])
    {
        return Err(format!("engine depends on {engine_edges:?}"));
    }
    Ok(())
}

fn item_is_allowed_audio_io(name: &str, after_path: &str) -> bool {
    let allowed = |item: &str| {
        item == "Pcm" || (name == WARP_PLAYER_SOURCE && WARP_AUDIO_IO_ITEMS.contains(&item))
    };
    let after_path = after_path.trim_start();
    if let Some(group) = after_path.strip_prefix('{') {
        let inside = group.split('}').next().unwrap_or("");
        let items: Vec<&str> = inside
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .collect();
        return !items.is_empty() && items.iter().all(|item| allowed(item));
    }
    let ident = after_path
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .next()
        .unwrap_or("");
    !ident.is_empty() && allowed(ident)
}

fn identifiers(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|name| !name.is_empty())
}

fn check_source(name: &str, text: &str) -> Result<(), String> {
    if text.lines().any(|line| {
        line.contains("purloom_core")
            && (name != LAUNCHER_SOURCE
                || (line != LAUNCHER_CORE_IMPORT && line.trim() != LAUNCHER_CORE_TEST_IMPORT))
    }) {
        return Err(format!("{name} names purloom_core"));
    }
    if let Some(item) = identifiers(text).find(|word| matches!(*word, "fs" | "Path" | "PathBuf")) {
        return Err(format!("{name} names a filesystem API: {item}"));
    }
    let mut rest = text;
    while let Some(index) = rest.find("purloom_audio_io") {
        let after = &rest[index + "purloom_audio_io".len()..];
        if !after
            .trim_start()
            .strip_prefix("::")
            .is_some_and(|tail| item_is_allowed_audio_io(name, tail))
        {
            let context: String = rest[index..].chars().take(40).collect();
            return Err(format!(
                "{name} uses more of purloom_audio_io than Pcm: {context}"
            ));
        }
        rest = after;
    }
    Ok(())
}

#[test]
fn the_workspace_manifests_follow_the_dependency_direction() {
    let result = check_layers(
        &manifest("purloom-core"),
        &manifest("purloom-dsp"),
        &manifest("purloom-devices"),
        &manifest("purloom-audio-io"),
        &manifest("purloom-engine"),
    );
    assert_eq!(result, Ok(()));
}

#[test]
fn the_engine_reaches_audio_io_and_devices_and_nothing_above_them() {
    let edges = workspace_edges(&manifest("purloom-engine"));
    assert!(
        edges.contains("purloom-audio-io")
            && edges.contains("purloom-core")
            && edges.contains("purloom-devices")
            && edges.contains("purloom-dsp")
            && edges.contains("purloom-plugin-host"),
        "{edges:?}"
    );
    for forbidden in ["purloom-app", "purloom-ui", "purloom-gfx", "purloom-canvas"] {
        assert!(!edges.contains(forbidden), "{forbidden}");
    }
}

const CLEAN: [&str; 5] = [
    "[package]\nname = \"purloom-core\"\n[dependencies]\nblake3 = \"1\"\nserde = { version = \"1\" }\n",
    "[package]\nname = \"purloom-dsp\"\n[dependencies]\n",
    "[package]\nname = \"purloom-devices\"\n[dependencies]\npurloom-audio-io = { path = \"../purloom-audio-io\" }\npurloom-dsp = { path = \"../purloom-dsp\" }\n",
    "[package]\nname = \"purloom-audio-io\"\n[dependencies]\npurloom-core = { path = \"../purloom-core\" }\nrubato = \"=4.0.0\"\n",
    "[package]\nname = \"purloom-engine\"\n[dependencies]\npurloom-audio-io = { path = \"../x\" }\npurloom-core = { path = \"../c\" }\npurloom-devices.path = \"../y\"\npurloom-dsp = { path = \"../d\" }\npurloom-plugin-host = { path = \"../p\" }\nrtrb = \"0.3\"\n",
];

fn with(index: usize, extra: &str) -> [String; 5] {
    let mut manifests = CLEAN.map(str::to_owned);
    manifests[index].push_str(extra);
    manifests
}

fn verdict(manifests: &[String; 5]) -> Result<(), String> {
    check_layers(
        &manifests[0],
        &manifests[1],
        &manifests[2],
        &manifests[3],
        &manifests[4],
    )
}

#[test]
fn the_guard_accepts_the_intended_layers_and_notices_every_kind_of_violation() {
    assert_eq!(verdict(&CLEAN.map(str::to_owned)), Ok(()));
    let violations = [
        (0, "purloom-engine = { path = \"../e\" }\n"),
        (
            0,
            "\n[dev-dependencies]\npurloom-dsp = { path = \"../d\" }\n",
        ),
        (
            0,
            "\n[target.'cfg(windows)'.dependencies]\npurloom-ui.path = \"../u\"\n",
        ),
        (0, "\n[dependencies.purloom-gfx]\npath = \"../g\"\n"),
        (1, "serde = \"1\"\n"),
        (1, "\n[build-dependencies]\ncc = \"1\"\n"),
        (2, "purloom-core = { path = \"../c\" }\n"),
        (
            2,
            "audio_alias = { package = \"purloom-audio-io\", path = \"../purloom-audio-io\" }\n",
        ),
        (3, "purloom-devices = { path = \"../d\" }\n"),
        (4, "purloom-ui = { path = \"../u\" }\n"),
        (
            4,
            "\n[dev-dependencies]\npurloom-app = { path = \"../a\" }\n",
        ),
        (4, "\n[dependencies.purloom-canvas]\npath = \"../c\"\n"),
    ];
    for (index, extra) in violations {
        assert!(
            verdict(&with(index, extra)).is_err(),
            "manifest {index} plus {extra:?}"
        );
    }
    for dependency in ["purloom-dsp", "purloom-audio-io"] {
        let mut missing_edge = CLEAN.map(str::to_owned);
        missing_edge[2] = missing_edge[2].replace(
            &format!("{dependency} = {{ path = \"../{dependency}\" }}\n"),
            "",
        );
        assert!(verdict(&missing_edge).is_err(), "{dependency}");
    }
    let mut engine_without_dsp = CLEAN.map(str::to_owned);
    engine_without_dsp[4] =
        engine_without_dsp[4].replace("purloom-dsp = { path = \"../d\" }\n", "");
    assert!(verdict(&engine_without_dsp).is_err());
    let mut engine_without_plugin_host = CLEAN.map(str::to_owned);
    engine_without_plugin_host[4] =
        engine_without_plugin_host[4].replace("purloom-plugin-host = { path = \"../p\" }\n", "");
    assert!(verdict(&engine_without_plugin_host).is_err());
    let mut engine_without_core = CLEAN.map(str::to_owned);
    engine_without_core[4] =
        engine_without_core[4].replace("purloom-core = { path = \"../c\" }\n", "");
    assert!(verdict(&engine_without_core).is_err());
    let mut engine_without_devices = CLEAN.map(str::to_owned);
    engine_without_devices[4] =
        engine_without_devices[4].replace("purloom-devices.path = \"../y\"\n", "");
    assert!(verdict(&engine_without_devices).is_err());
}

fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(directory).unwrap_or_else(|error| panic!("{}: {error}", directory.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

const CONTROL_TREES: [&str; 2] = ["compile", "export"];

fn engine_control_items(root: &str) -> BTreeSet<&str> {
    let mut items = BTreeSet::from(CONTROL_TREES);
    for tree in CONTROL_TREES {
        let prefix = format!("pub use {tree}::");
        for rest in root.split(&prefix).skip(1) {
            let declaration = rest.split(';').next().unwrap_or_default();
            items.extend(identifiers(declaration));
        }
    }
    items
}

fn control_reference<'a>(text: &'a str, items: &BTreeSet<&str>) -> Option<&'a str> {
    text.match_indices("::").find_map(|(index, _)| {
        let base = identifiers(&text[..index]).next_back()?;
        if !matches!(base, "crate" | "super" | "self") {
            return None;
        }
        let path = text[index + 2..].trim_start();
        if path.starts_with('{') {
            let group = path.split(';').next().unwrap_or_default();
            return identifiers(group).find(|item| items.contains(item));
        }
        identifiers(path).next().filter(|item| items.contains(item))
    })
}

fn check_engine_runtime(
    name: &str,
    text: &str,
    control_items: &BTreeSet<&str>,
) -> Result<(), String> {
    check_source(name, text)?;
    if let Some(item) = control_reference(text, control_items) {
        return Err(format!("{name} reaches into a control tree: {item}"));
    }
    Ok(())
}

#[test]
fn only_the_control_trees_name_the_project_model_and_nothing_else_reaches_into_them() {
    let source = workspace().join("crates/purloom-engine/src");
    let root = fs::read_to_string(source.join("lib.rs")).unwrap();
    let control_items = engine_control_items(&root);
    let mut files = Vec::new();
    rust_files(&source, &mut files);
    let relative: BTreeSet<String> = files
        .iter()
        .map(|path| {
            path.strip_prefix(&source)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    for known in [
        "lib.rs",
        "plan.rs",
        "bus.rs",
        "mix.rs",
        "launcher.rs",
        "compile/mod.rs",
        "compile/upgrade.rs",
        "export/mod.rs",
    ] {
        assert!(
            relative.contains(known),
            "{known} not scanned: {relative:?}"
        );
    }
    let mut control_files_naming_core = 0;
    for name in relative {
        let text = fs::read_to_string(source.join(&name)).unwrap();
        let path = Path::new(&name);
        if CONTROL_TREES.iter().any(|tree| path.starts_with(tree)) {
            control_files_naming_core += usize::from(text.contains("purloom_core"));
        } else {
            let name = format!("purloom-engine/src/{name}");
            assert!(!text.trim().is_empty(), "{name} is empty");
            assert_eq!(check_engine_runtime(&name, &text, &control_items), Ok(()));
        }
        if path.starts_with("export") {
            assert_eq!(
                control_reference(&text, &BTreeSet::from(["compile"])),
                None,
                "{name} reaches into the compile tree instead of its public items"
            );
        }
    }
    assert!(control_files_naming_core > 0);
}

#[test]
fn devices_use_only_pcm_from_audio_io() {
    let source = workspace().join("crates/purloom-devices/src");
    let mut files = Vec::new();
    rust_files(&source, &mut files);
    for binding in ["module.rs", "modules/sampler.rs"] {
        let path = source.join(binding);
        assert!(files.contains(&path), "{binding} not scanned");
        assert!(fs::read_to_string(path)
            .unwrap()
            .contains("purloom_audio_io::Pcm"));
    }
    for path in files {
        let text = fs::read_to_string(&path).unwrap();
        let name = path.strip_prefix(&source).unwrap();
        assert_eq!(
            check_source(&format!("purloom-devices/src/{}", name.display()), &text),
            Ok(())
        );
    }
}

#[test]
fn the_scanner_reads_real_content_and_tells_allowed_from_forbidden_references() {
    let plan = fs::read_to_string(workspace().join("crates/purloom-engine/src/plan.rs")).unwrap();
    assert!(plan.contains("purloom_audio_io::Pcm"));
    assert_eq!(
        check_source(
            "ok",
            "use purloom_audio_io::Pcm;\nlet p: Arc<purloom_audio_io::Pcm>;"
        ),
        Ok(())
    );
    assert_eq!(check_source("ok", "use purloom_audio_io::{Pcm};"), Ok(()));
    assert_eq!(
        check_source("ok", "use purloom_audio_io::{ Pcm , Pcm };"),
        Ok(())
    );
    assert_eq!(check_source("ok", "fn nothing() {}"), Ok(()));
    for bad in [
        "use purloom_core::Project;",
        "let x: purloom_core::TrackId;",
        "use purloom_audio_io::AssetStore;",
        "use purloom_audio_io::{Pcm, WavWriter};",
        "use purloom_audio_io :: {Pcm, WavReader};",
        "use purloom_audio_io::{Pcm, import_wav as load};",
        "use purloom_audio_io::{};",
        "use purloom_audio_io::Pcmx;",
        "use purloom_audio_io::Pcm_;",
        "use purloom_audio_io;",
        "use purloom_audio_io as io;",
        "use purloom_audio_io::*;",
        "use purloom_audio_io::Pcm;\nuse purloom_audio_io::resample_to_rate;",
        "use std::{fs as disk, sync::Arc};",
        "std::path::Path::new(file).exists();",
    ] {
        assert!(check_source("bad", bad).is_err(), "{bad}");
    }
}

#[test]
fn the_launcher_core_exception_covers_only_the_time_and_identity_import() {
    let root = fs::read_to_string(workspace().join("crates/purloom-engine/src/lib.rs")).unwrap();
    let items = engine_control_items(&root);
    let allowed = format!("{LAUNCHER_CORE_IMPORT}\nfn query(rate: &RateMap, tick: Tick) -> i64 {{ rate.frame_at(tick) }}");
    assert_eq!(
        check_engine_runtime(LAUNCHER_SOURCE, &allowed, &items),
        Ok(())
    );
    for name in [
        "purloom-engine/src/processor.rs",
        "purloom-devices/src/launcher.rs",
    ] {
        assert!(check_source(name, &allowed).is_err(), "{name}");
    }
    for bad in [
        "use purloom_core::{ClipId, LauncherSlot, MeterMap, Project, RateMap, Tick, TrackId};",
        "use purloom_core::{Command as Edit, History};",
        "use purloom_core::{open_project, save_atomic};",
        "use purloom_core as core;",
        "let project: purloom_core::Project;",
        "use purloom_audio_io::{Pcm, AssetStore};",
        "use crate::compile::compile;",
        "use crate :: {compile_live as build, RenderPlan};",
        "super::prepare_assets(project, store);",
        "crate::export_project(project, &mut output);",
    ] {
        let source = format!("{allowed}\n{bad}");
        assert!(
            check_engine_runtime(LAUNCHER_SOURCE, &source, &items).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn the_dependency_parser_reads_every_table_form() {
    let text = "[package]\nname = \"x\"\n\n[dependencies]\n# comment\na = \"1\"\nb.workspace = true\n\"c\" = { path = \"p\" }\n\n[dev-dependencies]\nd = \"1\"\n\n[target.'cfg(windows)'.dependencies]\ne = \"1\"\n\n[dependencies.f]\nversion = \"1\"\n\n[build-dependencies.g]\npath = \"x\"\n\n[[bin]]\nname = \"h\"\n";
    let expected: BTreeSet<String> = ["a", "b", "c", "d", "e", "f", "g"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(dependencies(text), expected);
}

const HOST_SOURCES: [&str; 7] = [
    "clock.rs",
    "telemetry.rs",
    "bus_peaks.rs",
    "host.rs",
    "negotiate.rs",
    "transport.rs",
    "control.rs",
];

const HOST_FORBIDDEN: [&str; 6] = ["cpal", "midir", "Mutex", "RwLock", "mpsc", "unsafe"];

const PLATFORM_AUDIO_PREFIXES: [&str; 5] = ["cpal", "midir", "windows", "coreaudio", "alsa"];

fn forbidden_in_host_source(text: &str) -> Vec<&'static str> {
    HOST_FORBIDDEN
        .into_iter()
        .filter(|word| text.contains(word))
        .collect()
}

fn platform_audio_dependencies(manifest: &str) -> Vec<String> {
    dependencies(manifest)
        .into_iter()
        .filter(|name| {
            PLATFORM_AUDIO_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

#[test]
fn the_host_sources_name_no_platform_audio_crate_lock_channel_or_unsafe_code() {
    for file in HOST_SOURCES {
        let path = workspace().join("crates/purloom-engine/src").join(file);
        let text =
            fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(!text.trim().is_empty(), "{file} is empty");
        assert_eq!(
            forbidden_in_host_source(&text),
            Vec::<&str>::new(),
            "{file}"
        );
    }
    let host = fs::read_to_string(workspace().join("crates/purloom-engine/src/host.rs")).unwrap();
    assert!(host.contains("pub struct Pump") && host.contains("catch_unwind"));
    let telemetry =
        fs::read_to_string(workspace().join("crates/purloom-engine/src/telemetry.rs")).unwrap();
    assert!(telemetry.contains("AtomicI64") && telemetry.contains("fetch_max"));
    let negotiate =
        fs::read_to_string(workspace().join("crates/purloom-engine/src/negotiate.rs")).unwrap();
    assert!(negotiate.contains("pub fn negotiate") && negotiate.contains("pub struct DeviceCaps"));
}

#[test]
fn the_host_source_scanner_notices_every_forbidden_word() {
    assert_eq!(
        forbidden_in_host_source("fn render(&mut self) {}"),
        Vec::<&str>::new()
    );
    for word in HOST_FORBIDDEN {
        let text = format!("fn f() {{ let x = {word}; }}");
        assert_eq!(forbidden_in_host_source(&text), vec![word], "{word}");
    }
    assert_eq!(
        forbidden_in_host_source("use std::sync::Mutex; unsafe { }"),
        vec!["Mutex", "unsafe"]
    );
    assert_eq!(
        forbidden_in_host_source("use std::sync::mpsc::channel;"),
        vec!["mpsc"]
    );
}

const MIDI_SOURCES: [&str; 3] = ["midi.rs", "midi/retrospective.rs", "live.rs"];

#[test]
fn the_midi_sources_follow_the_rules_of_the_host_sources() {
    for file in MIDI_SOURCES {
        let path = workspace().join("crates/purloom-engine/src").join(file);
        let text =
            fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(!text.trim().is_empty(), "{file} is empty");
        assert_eq!(check_source(file, &text), Ok(()), "{file}");
        assert_eq!(
            forbidden_in_host_source(&text),
            Vec::<&str>::new(),
            "{file}"
        );
    }
    let source = |file: &str| {
        fs::read_to_string(workspace().join("crates/purloom-engine/src").join(file)).unwrap()
    };
    let midi = source("midi.rs");
    assert!(midi.contains("pub struct MidiSender"));
    assert!(midi.contains("producer: Producer<Ingress>"));
    assert!(midi.contains("Consumer<Ingress>"));
    assert!(midi.contains("message: QueuedMidi"));
    assert!(midi.contains("RingBuffer::new(MIDI_QUEUE_EVENTS)"));
    assert!(source("live.rs").contains("pub enum LiveEvent"));
}

const AUDIO_SOURCES: [&str; 18] = [
    "arm.rs",
    "arm/keys.rs",
    "graph/run.rs",
    "graph/params.rs",
    "graph/beats.rs",
    "graph/voices.rs",
    "processor.rs",
    "bus.rs",
    "bus_peaks.rs",
    "voice.rs",
    "live.rs",
    "plan.rs",
    "transport.rs",
    "launcher.rs",
    "midi.rs",
    "host.rs",
    "clock.rs",
    "telemetry.rs",
];

const ALLOCATING: [&str; 14] = [
    "Vec::new",
    "Vec::with_capacity",
    "Box::new",
    "Arc::new",
    "vec![",
    "format!",
    "println!",
    "String::from",
    ".to_vec(",
    ".to_string(",
    ".to_owned(",
    ".collect()",
    ".collect::<",
    ".lock(",
];

const CONSTRUCTION: [(&str, &str); 14] = [
    ("arm/keys.rs", "new"),
    ("graph/params.rs", "empty"),
    ("graph/params.rs", "new"),
    ("bus.rs", "build"),
    ("bus_peaks.rs", "new"),
    ("host.rs", "new"),
    ("launcher.rs", "new"),
    ("midi.rs", "new"),
    ("plan.rs", "empty"),
    ("plan.rs", "new"),
    ("plan.rs", "with_buses"),
    ("plan.rs", "with_graph"),
    ("processor.rs", "new"),
    ("voice.rs", "new"),
];

fn function_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line
        .strip_prefix("fn ")
        .or_else(|| line.split_once(" fn ").map(|(_, rest)| rest))?;
    rest.split(['(', '<']).next()
}

fn allocation_hits(text: &str) -> Vec<(usize, String, &'static str)> {
    let code = text.split("#[cfg(test)]").next().unwrap_or_default();
    let mut function = "";
    let mut hits = Vec::new();
    for (index, line) in code.lines().enumerate() {
        let line = line.split("//").next().unwrap_or_default();
        function = function_name(line).unwrap_or(function);
        for word in ALLOCATING {
            if line.contains(word) {
                hits.push((index + 1, function.to_owned(), word));
            }
        }
    }
    hits
}

fn allocations_outside_constructors(file: &str, text: &str) -> Vec<String> {
    allocation_hits(text)
        .into_iter()
        .filter(|(_, function, _)| !CONSTRUCTION.contains(&(file, function.as_str())))
        .map(|(line, function, word)| format!("{file}:{line} in fn {function}: {word}"))
        .collect()
}

#[test]
fn the_audio_thread_sources_allocate_only_while_a_host_is_being_built() {
    let mut allocating_constructors = BTreeSet::new();
    for file in AUDIO_SOURCES {
        let path = workspace().join("crates/purloom-engine/src").join(file);
        let text =
            fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert!(!text.trim().is_empty(), "{file} is empty");
        assert_eq!(
            forbidden_in_host_source(&text),
            Vec::<&str>::new(),
            "{file}"
        );
        assert_eq!(
            allocations_outside_constructors(file, &text),
            Vec::<String>::new()
        );
        allocating_constructors.extend(
            allocation_hits(&text)
                .into_iter()
                .map(|(_, function, _)| (file, function)),
        );
    }
    for (file, function) in CONSTRUCTION {
        assert!(
            allocating_constructors.contains(&(file, function.to_owned())),
            "{file}: fn {function} allocates nothing and needs no entry"
        );
    }
}

#[test]
fn the_allocation_scanner_flags_every_banned_call_outside_the_allowed_constructors() {
    for word in ALLOCATING {
        let call = |function: &str| format!("fn {function}() {{\n    let x = {word};\n}}\n");
        assert_eq!(
            allocations_outside_constructors("host.rs", &call("render")),
            vec![format!("host.rs:2 in fn render: {word}")]
        );
        assert!(allocations_outside_constructors("host.rs", &call("new")).is_empty());
        assert!(allocations_outside_constructors("arm/keys.rs", &call("new")).is_empty());
        assert_eq!(
            allocations_outside_constructors("arm.rs", &call("new")).len(),
            1
        );
        assert_eq!(
            allocations_outside_constructors("arm/keys.rs", &call("reset")).len(),
            1
        );
        assert_eq!(
            allocations_outside_constructors("telemetry.rs", &call("new")).len(),
            1
        );
    }
    let quiet = "fn render() {\n    // Vec::new() would allocate\n    out.fill(0.0);\n}\n/// vec![]\n#[cfg(test)]\nmod tests {\n    fn t() { let v = vec![1]; }\n}\n";
    assert!(allocations_outside_constructors("host.rs", quiet).is_empty());
}

#[test]
fn the_engine_manifest_names_no_platform_audio_crate() {
    let engine = manifest("purloom-engine");
    assert_eq!(platform_audio_dependencies(&engine), Vec::<String>::new());
    assert!(dependencies(&engine).contains("rtrb"));
}

#[test]
fn the_platform_audio_check_notices_every_table_form_and_leaves_other_crates_alone() {
    for bad in [
        "[dependencies]\ncpal = \"0.18\"\n",
        "[dependencies]\nmidir.version = \"0.11\"\n",
        "[target.'cfg(windows)'.dependencies]\nwindows = \"0.58\"\n",
        "[target.'cfg(windows)'.dependencies]\nwindows-sys = \"0.59\"\n",
        "[dependencies.coreaudio-rs]\nversion = \"0.13\"\n",
        "[build-dependencies]\nalsa-sys = \"0.3\"\n",
        "[dev-dependencies]\nalsa = \"0.9\"\n",
    ] {
        let manifest = format!("[package]\nname = \"x\"\n{bad}");
        assert_eq!(platform_audio_dependencies(&manifest).len(), 1, "{bad}");
    }
    let fine = "[package]\nname = \"x\"\n[dependencies]\nrtrb = \"0.3\"\npurloom-devices = { path = \"../d\" }\n";
    assert_eq!(platform_audio_dependencies(fine), Vec::<String>::new());
}

#[test]
fn the_transport_sources_hold_the_queue_the_scheduler_and_the_pair_constructor() {
    let source = |file: &str| {
        fs::read_to_string(workspace().join("crates/purloom-engine/src").join(file)).unwrap()
    };
    let transport = source("transport.rs");
    assert!(transport.contains("RingBuffer") && transport.contains("MAX_TRANSPORT_PER_CALLBACK"));
    let control = source("control.rs");
    assert!(control.contains("pub fn host_pair") && control.contains("collect_retired"));
    let telemetry = source("telemetry.rs");
    assert!(telemetry.contains("fetch_or") && telemetry.contains("swap(0"));
}

fn panic_values(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(index) = rest.find("panic") {
        let standalone = rest[..index].chars().next_back().is_none_or(|before| {
            !(before.is_ascii_alphanumeric() || before == '_' || before == '-')
        });
        let after = rest[index + "panic".len()..]
            .trim_start_matches(['"', '\''])
            .trim_start();
        if let (true, Some(value)) = (standalone, after.strip_prefix('=')) {
            let value = value.trim_start();
            let end = value.find([',', '}']).unwrap_or(value.len());
            found.push(value[..end].trim().trim_matches(['"', '\'']).to_owned());
        }
        rest = &rest[index + "panic".len()..];
    }
    found
}

fn profile_panic_strategies(manifest: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut inside_profile = false;
    for line in manifest.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            let header = line.trim_matches(['[', ']']).trim();
            inside_profile = header == "profile" || header.starts_with("profile.");
        } else if inside_profile || line.starts_with("profile") {
            found.extend(panic_values(line));
        }
    }
    found
}

fn keeps_unwinding(manifest: &str) -> bool {
    profile_panic_strategies(manifest)
        .iter()
        .all(|strategy| strategy == "unwind")
}

#[test]
fn no_cargo_profile_of_the_workspace_turns_panics_into_aborts() {
    let root = workspace();
    let mut files = vec![root.join("Cargo.toml"), root.join(".cargo/config.toml")];
    for entry in fs::read_dir(root.join("crates")).unwrap() {
        files.push(entry.unwrap().path().join("Cargo.toml"));
    }
    let mut scanned = 0;
    for path in files {
        if let Ok(text) = fs::read_to_string(&path) {
            scanned += 1;
            assert!(keeps_unwinding(&text), "{} sets panic", path.display());
        }
    }
    assert!(scanned >= 10, "{scanned} manifests scanned");
}

#[test]
fn the_panic_scanner_finds_every_spelling_of_the_key_and_ignores_the_rest() {
    let aborting = [
        "[profile.release]\npanic = \"abort\"\n",
        "[profile.dev]\nopt-level = 1\npanic='abort'\n",
        "[profile.release.package.\"*\"]\npanic = \"abort\"\n",
        "[profile]\nrelease = { lto = true, panic = \"abort\" }\n",
        "[profile]\nrelease.panic = \"abort\"\n",
        "profile.release.panic = \"abort\"\n[package]\nname = \"x\"\n",
        "[profile.release]\n\"panic\" = \"abort\"  # shrink the binary\n",
        "[profile.release]\npanic = \"immediate-abort\"\n",
    ];
    for text in aborting {
        assert!(!keeps_unwinding(text), "{text}");
    }
    let harmless = [
        "[profile.release]\npanic = \"unwind\"\n",
        "[profile.release]\n# panic = \"abort\"\nlto = true\n",
        "[package]\nname = \"panic\"\npanic = \"abort\"\n",
        "[dependencies]\npanic-probe = \"1\"\n[profile.dev]\ndebug = true\n",
        "[profile.dev]\nno-panic = true\n",
        "",
    ];
    for text in harmless {
        assert!(keeps_unwinding(text), "{text}");
    }
    assert_eq!(
        profile_panic_strategies(
            "[profile.dev]\npanic = \"unwind\"\n[profile.release]\npanic = \"abort\"\n"
        ),
        ["unwind", "abort"]
    );
}
