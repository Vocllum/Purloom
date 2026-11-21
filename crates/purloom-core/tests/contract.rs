use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::hash::Hash;

use purloom_core::*;

fn derives<T: Clone + Debug + Eq + Ord + Hash>() {}

fn copies<T: Copy>() {}

#[test]
fn every_entry_point_has_its_contract_signature() {
    let _: fn(&mut History, &mut Project, Command) -> Result<ChangeSet> = History::do_changes;
    let _: fn(&mut History, &mut Project) -> Result<Option<ChangeSet>> = History::undo_changes;
    let _: fn(&mut History, &mut Project) -> Result<Option<ChangeSet>> = History::redo_changes;
    let _: fn(usize, usize) -> History = History::with_byte_budget;
    let _: fn(&History) -> usize = History::approx_bytes;
    let _: fn(&ChangeSet) -> bool = ChangeSet::is_empty;
    let _: fn(&mut ChangeSet, ChangeSet) = ChangeSet::merge;
    let _: fn(&Project) -> u64 = required_reader;
    let _: fn(&mut History, &mut Project, Command) -> Result<()> = History::do_;
    let _: fn(&mut History, &mut Project) -> Result<bool> = History::undo;
    let _: fn(&mut History, &mut Project) -> Result<bool> = History::redo;
    let _: fn(usize) -> History = History::with_limit;
    let _: fn() -> History = History::new;
    let _: fn(&mut Project, Command) -> Result<Applied> = Project::apply;
    let _: fn(&Project) -> Result<()> = validate_project;
    let _: fn(&Project) -> String = save_to_string;
}

#[test]
fn the_new_ids_addresses_and_change_set_have_the_contract_shapes() {
    macro_rules! all {
        ($check:ident: $($ty:ty),*) => { $($check::<$ty>();)* };
    }
    all!(copies: WireId, PanelId, PresetId, LaneId, NoteId);
    all!(derives: WireId, PanelId, PresetId, LaneId, NoteId, Addr, Target);
    let _: [u64; 5] = [
        WireId(1).0,
        PanelId(2).0,
        PresetId(3).0,
        LaneId(4).0,
        NoteId(5).0,
    ];
    let _ = ChangeSet {
        params: Vec::<(Target, f64)>::new(),
        lanes: BTreeSet::<LaneId>::new(),
        notes: BTreeSet::<ClipId>::new(),
        tracks: BTreeSet::<TrackId>::new(),
        global: false,
        transport: false,
        presentation: false,
        created: Vec::<u64>::new(),
    };
}

type Instantiate = fn(&Suite, &mut dyn FnMut() -> Result<u64>, IdMode) -> Result<(Suite, IdMap)>;
type DeviceFields = (
    DeviceId,
    ModuleKind,
    u32,
    bool,
    BTreeMap<ParamKey, f64>,
    u32,
    Option<Box<Suite>>,
);
type SuiteFields = (
    String,
    Vec<Device>,
    BTreeMap<DeviceId, NodePosition>,
    Vec<Wire>,
    Vec<SuitePort>,
    Vec<Exposed>,
    Vec<Panel>,
    Vec<Preset>,
    Option<SuiteRef>,
);

#[test]
fn the_suite_entry_points_have_the_contract_signatures() {
    let _: fn(&Project, DeviceId) -> Option<TrackId> = Project::owner_track;
    let _: fn(&Project, &Addr) -> Option<Addr> = Project::resolve;
    let _: fn(&Project, DeviceId, PresetId) -> Result<Command> = Project::preset_commands;
    let _: fn(&Project, DeviceId) -> Option<&Device> = Project::device;
    let _: fn(&Project) -> Vec<Dangling> = Project::dangling;
    let _: Instantiate = Suite::instantiate;
    let _: &str = SUITE_KIND;
}

#[test]
#[rustfmt::skip]
fn the_suite_types_have_the_contract_fields() {
    let key = ParamKey::new("k").unwrap();
    let kind = ModuleKind::new(SUITE_KIND).unwrap();
    let Device { id, kind: device_kind, module_version, enabled, params, assets, def, inner } =
        Device { id: DeviceId(1), kind: kind.clone(), module_version: 1, enabled: true, params: BTreeMap::new(), assets: BTreeMap::new(), def: 0, inner: Some(Box::default()) };
    let _: BTreeMap<ParamKey, purloom_core::AssetId> = assets;
    let _: DeviceFields = (id, device_kind, module_version, enabled, params, def, inner);
    let Suite { name, nodes, node_positions, wires, ports, exposed, panels, presets, origin } = Suite::default();
    let _: SuiteFields = (name, nodes, node_positions, wires, ports, exposed, panels, presets, origin);
    let End { node, key: end_key } = End { node: None, key: key.clone() };
    let _: (Option<DeviceId>, ParamKey) = (node, end_key);
    let Wire { id, from, to, amount } = Wire { id: WireId(1), from: End { node: None, key: key.clone() }, to: End { node: Some(DeviceId(2)), key: key.clone() }, amount: 0.5 };
    let _: (WireId, End, End, f64) = (id, from, to, amount);
    let SuitePort { key: port_key, domain, dir, channels } = SuitePort { key: key.clone(), domain: PortDomain::Audio, dir: PortDir::In, channels: 2 };
    let _: (ParamKey, PortDomain, PortDir, u8) = (port_key, domain, dir, channels);
    let _ = ([PortDomain::Audio, PortDomain::Control, PortDomain::Event], [PortDir::In, PortDir::Out], [IdMode::Template, IdMode::Copy]);
    let Exposed { key: exposed_key, name, node, target } = Exposed { key: key.clone(), name: String::new(), node: DeviceId(1), target: key.clone() };
    let _: (ParamKey, String, DeviceId, ParamKey) = (exposed_key, name, node, target);
    let Binding { control, exposed } = Binding { control: String::new(), exposed: key.clone() };
    let _: (String, ParamKey) = (control, exposed);
    let Panel { id, name, schema, bindings, blob } = Panel { id: PanelId(1), name: String::new(), schema: 1, bindings: Vec::new(), blob: serde_json::Value::Null };
    let _: (PanelId, String, u32, Vec<Binding>, serde_json::Value) = (id, name, schema, bindings, blob);
    let Preset { id, name, values } = Preset { id: PresetId(1), name: String::new(), values: BTreeMap::new() };
    let _: (PresetId, String, BTreeMap<ParamKey, f64>) = (id, name, values);
    let SuiteRef { kind: origin_kind, version } = SuiteRef { kind, version: 1 };
    let _: (ModuleKind, u32) = (origin_kind, version);
    let (SuiteInit(inner), IdMap(map)) = (SuiteInit(Suite::default()), IdMap::default());
    let _: (Suite, BTreeMap<u64, u64>) = (inner, map);
}

#[test]
#[rustfmt::skip]
fn the_suite_commands_and_errors_have_the_contract_shapes() {
    let key = ParamKey::new("k").unwrap();
    let kind = ModuleKind::new(SUITE_KIND).unwrap();
    let end = End { node: None, key: key.clone() };
    let panel = Panel { id: PanelId(1), name: String::new(), schema: 1, bindings: Vec::new(), blob: serde_json::Value::Null };
    let _ = [
        Command::AddSuiteDevice { track: TrackId(1), position: 0, kind: kind.clone(), module_version: 1, params: BTreeMap::new(), inner: SuiteInit(Suite::default()) },
        Command::AddNode { owner: DeviceId(1), kind, module_version: 1, params: BTreeMap::new(), inner: None },
        Command::RemoveNode { id: DeviceId(1) },
        Command::Connect { owner: DeviceId(1), from: end.clone(), to: end, amount: 1.0 },
        Command::Disconnect { id: WireId(1) },
        Command::SetWireAmount { id: WireId(1), amount: 0.5 },
        Command::SetSuitePorts { owner: DeviceId(1), ports: Vec::new() },
        Command::SetExposed { owner: DeviceId(1), exposed: Vec::new() },
        Command::SetPresets { owner: DeviceId(1), presets: Vec::new() },
        Command::SetPanel { owner: DeviceId(1), panel },
        Command::RemovePanel { owner: DeviceId(1), id: PanelId(1) },
    ];
    let _ = [Error::MissingWire(WireId(1)), Error::MissingPanel(PanelId(1)), Error::MissingPreset(PresetId(1)), Error::LimitExceeded("limit")];
    let Dangling { owner, item } = Dangling { owner: DeviceId(1), item: DanglingItem::Exposed(key) };
    let _: (DeviceId, DanglingItem) = (owner, item);
}

#[test]
#[rustfmt::skip]
fn the_suite_data_commands_file_functions_and_types_have_the_contract_shapes() {
    let _: fn(&SuiteDef, &std::path::Path) -> Result<()> = save_suite;
    let _: fn(&std::path::Path) -> Result<SuiteDef> = load_suite;
    let _: fn(&str) -> Result<SuiteDef> = load_suite_from_str;
    let _: usize = MAX_SUITE_RENAMES;
    let _: u64 = MAX_SUITE_FILE_BYTES;
    let SuiteDef { kind, suite_version, name, suite, renames } =
        SuiteDef { kind: String::new(), suite_version: 1, name: String::new(), suite: SuiteInit(Suite::default()), renames: Vec::new() };
    let _: (String, u32, String, SuiteInit, Vec<Rename>) = (kind, suite_version, name, suite, renames);
    let Rename { from_version, def, from, to } = Rename { from_version: 1, def: 2, from: String::new(), to: String::new() };
    let _: (u32, u32, String, String) = (from_version, def, from, to);
    let kind = ModuleKind::new(SUITE_KIND).unwrap();
    let _ = [
        Command::DuplicateDevice { id: DeviceId(1), track: TrackId(1), position: 0, with_lanes: true },
        Command::ReplaceInstance { id: DeviceId(1), kind, module_version: 1, params: BTreeMap::new(), inner: Some(Box::new(Suite::default())) },
    ];
    let error = Error::IdNotFresh { id: 1, next_id: 2 };
    assert!(matches!(error, Error::IdNotFresh { id: 1, next_id: 2 }));
}

#[test]
#[rustfmt::skip]
fn the_note_entry_points_commands_and_errors_have_the_contract_shapes() {
    let _: fn(&Project) -> &BTreeMap<ClipId, NoteClip> = Project::note_clips;
    let _: fn(&Project, ClipId) -> Option<&NoteClip> = Project::note_clip;
    let _: fn(&Project, ClipId, Tick, Tick) -> &[Note] = Project::notes_in;
    let _: fn(&NoteClip) -> &[Note] = NoteClip::notes;
    let note = NewNote { start: Tick(0), length: Tick(1), key: 60, velocity: 100 };
    let _ = [
        Command::AddNoteClip { track: TrackId(1), start: Tick(0), length: Tick(1) },
        Command::MoveNoteClip { id: ClipId(1), start: Tick(0) },
        Command::ResizeNoteClip { id: ClipId(1), length: Tick(1) },
        Command::RemoveNoteClip { id: ClipId(1) },
        Command::AddNotes { clip: ClipId(1), notes: vec![note] },
        Command::RemoveNotes { clip: ClipId(1), ids: vec![NoteId(1)] },
        Command::SetNotes { clip: ClipId(1), notes: vec![note] },
    ];
    let _ = [Error::MissingNoteClip(ClipId(1)), Error::MissingNote(NoteId(1))];
    let _ = InvariantViolation::NoteOrder;
}

#[test]
fn the_lane_entry_points_types_commands_errors_and_limits_have_the_contract_shapes() {
    let _: fn(&Project) -> &BTreeMap<LaneId, Lane> = Project::lanes;
    let _: fn(&Project, LaneId) -> Option<&Lane> = Project::lane;
    let _: fn(&Project) -> Vec<DanglingLane> = Project::dangling_lanes;
    let _: fn(&Project, LaneId) -> Option<Target> = Project::lane_leaf;
    let _: fn(&Lane) -> &[LanePoint] = Lane::points;
    let _: fn(&Lane, Tick) -> Option<f64> = Lane::value_at;
    let point = LanePoint {
        tick: Tick(0),
        value: 0.5,
        shape: Shape::Linear,
    };
    let LanePoint { tick, value, shape } = point;
    let _: (Tick, f64, Shape, Shape) = (tick, value, shape, Shape::Hold);
    let DanglingLane { lane, target } = DanglingLane {
        lane: LaneId(1),
        target: Target::Gain(TrackId(1)),
    };
    let _: (LaneId, Target) = (lane, target);
    let mut project = Project::new();
    project
        .apply(Command::AddTrack { name: "t".into() })
        .unwrap();
    project
        .apply(Command::AddLane {
            target: Target::Gain(TrackId(1)),
            points: vec![point],
        })
        .unwrap();
    let lane = &project.lanes()[&LaneId(2)];
    let _: (LaneId, &Target, &[LanePoint]) = (lane.id, &lane.target, lane.points());
    assert_eq!(
        project.lanes_of_target(&Target::Gain(TrackId(1))).count(),
        1
    );
    let _ = [
        Command::AddLane {
            target: Target::Pan(TrackId(1)),
            points: vec![point],
        },
        Command::RemoveLane { id: LaneId(1) },
        Command::RetargetLane {
            id: LaneId(1),
            target: Target::Gain(TrackId(1)),
        },
        Command::EditLane {
            id: LaneId(1),
            remove: 0..1,
            insert: vec![point],
        },
    ];
    let _ = Error::MissingLane(LaneId(1));
    let _ = [
        InvariantViolation::LaneTick,
        InvariantViolation::LaneOrder,
        InvariantViolation::LaneShape,
    ];
    assert_eq!(
        (MAX_LANES, MAX_POINTS_PER_LANE, MAX_POINTS_PER_PROJECT),
        (16_384, 65_536, 4_000_000)
    );
    assert!(!ChangeSet {
        lanes: BTreeSet::from([LaneId(2)]),
        ..ChangeSet::default()
    }
    .is_empty());
}
