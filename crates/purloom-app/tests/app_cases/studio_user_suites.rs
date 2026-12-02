use crate::lifecycle_support;
use crate::playback_sim;
use crate::studio_e2e_support;

use std::fs;
use std::path::Path;

use purloom_app::studio::{Request, Studio, StudioEvent, SuiteInsertTarget};
use purloom_app::{stored_value, AppAction, Applied};
use purloom_core::{
    load_suite, validate_project, Addr, Binding, ClipId, Command, DeviceId, End, Exposed, IdMode,
    ModuleKind, NewNote, NodePosition, ParamKey, PortDir, PortDomain, Suite, SuiteInit, SuitePort,
    Target, Tick, TrackId, TrackMix, SUITE_KIND,
};
use purloom_engine::factory_def;
use studio_e2e_support::{gestures::ctx, Session};

const RATE: u32 = 48_000;

fn edit(studio: &mut Studio, command: Command) -> Applied {
    let applied = studio.commit(command);
    assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    applied
}

fn track(studio: &mut Studio) -> TrackId {
    TrackId(
        edit(
            studio,
            Command::AddTrack {
                name: "Keys".to_owned(),
            },
        )
        .changes
        .created[0],
    )
}

fn suite_device(studio: &mut Studio, track: TrackId, inner: SuiteInit) -> DeviceId {
    let add = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner,
    };
    DeviceId(edit(studio, add).changes.created[0])
}

fn note(studio: &mut Studio, track: TrackId) {
    let add = Command::AddNoteClip {
        track,
        start: Tick::ZERO,
        length: Tick(960),
    };
    let clip = ClipId(edit(studio, add).changes.created[0]);
    let notes = vec![NewNote {
        key: 60,
        velocity: 90,
        start: Tick::ZERO,
        length: Tick(480),
    }];
    edit(studio, Command::AddNotes { clip, notes });
}

fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

fn port(name: &str, domain: PortDomain, dir: PortDir, channels: u8) -> SuitePort {
    SuitePort {
        key: key(name),
        domain,
        dir,
        channels,
    }
}

fn connect(
    studio: &mut Studio,
    owner: DeviceId,
    from: (Option<DeviceId>, &str),
    to: (Option<DeviceId>, &str),
) {
    let end = |(node, name)| End {
        node,
        key: key(name),
    };
    edit(
        studio,
        Command::Connect {
            owner,
            from: end(from),
            to: end(to),
            amount: 1.0,
        },
    );
}

fn expose(name: &str, node: DeviceId, target: &str) -> Exposed {
    Exposed {
        key: key(name),
        name: name.to_owned(),
        node,
        target: key(target),
    }
}

fn inner(studio: &Studio, device: DeviceId) -> &Suite {
    studio
        .project()
        .device(device)
        .unwrap()
        .inner
        .as_deref()
        .unwrap()
}

fn set_param(studio: &mut Studio, id: DeviceId, name: &str, value: f64) {
    edit(
        studio,
        Command::SetDeviceParam {
            id,
            key: key(name),
            value,
        },
    );
}

fn value(studio: &Studio, device: DeviceId, name: &str) -> f64 {
    let addr = Addr {
        device,
        key: key(name),
    };
    stored_value(studio.project(), &Target::Param(addr)).unwrap()
}

fn edited_synth(studio: &mut Studio, track: TrackId) -> DeviceId {
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    let synth = suite_device(studio, track, def.suite);
    let original = inner(studio, synth);
    assert!(original.origin.is_some());
    let output = original.wires.last().unwrap();
    let (wire, sum) = (output.id, output.from.node);
    let mut exposed = original.exposed.clone();
    let mut panel = original.panels[0].clone();
    let mut presets = original.presets.clone();
    let ports = vec![
        port("audio_in", PortDomain::Audio, PortDir::In, 1),
        port("audio_out", PortDomain::Audio, PortDir::Out, 1),
    ];
    let amp = Suite {
        name: "Output gain".to_owned(),
        ports,
        ..Suite::default()
    };
    let add = Command::AddNode {
        owner: synth,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: Some(SuiteInit(amp)),
    };
    let amp = DeviceId(edit(studio, add).changes.created[0]);
    let add = Command::AddNode {
        owner: amp,
        kind: ModuleKind::new("purloom.vca").unwrap(),
        module_version: 1,
        params: [(key("gain"), 0.7)].into(),
        inner: None,
    };
    let vca = DeviceId(edit(studio, add).changes.created[0]);
    edit(
        studio,
        Command::SetExposed {
            owner: amp,
            exposed: vec![expose("level", vca, "gain")],
        },
    );
    connect(studio, amp, (None, "audio_in"), (Some(vca), "in"));
    connect(studio, amp, (Some(vca), "out"), (None, "audio_out"));
    edit(studio, Command::Disconnect { id: wire });
    connect(studio, synth, (sum, "out"), (Some(amp), "audio_in"));
    connect(studio, synth, (Some(amp), "audio_out"), (None, "audio_out"));
    exposed.push(expose("level", amp, "level"));
    edit(
        studio,
        Command::SetExposed {
            owner: synth,
            exposed,
        },
    );
    panel
        .blob
        .as_object_mut()
        .unwrap()
        .insert("layout".to_owned(), "stack".into());
    panel.bindings.push(Binding {
        control: "level".to_owned(),
        exposed: key("level"),
    });
    edit(
        studio,
        Command::SetPanel {
            owner: synth,
            panel,
        },
    );
    presets[0].values.insert(key("level"), 0.4);
    edit(
        studio,
        Command::SetPresets {
            owner: synth,
            presets,
        },
    );
    set_param(studio, synth, "cutoff", 0.83);
    synth
}

fn new_song(name: &str) -> Session {
    let mut song = Session::new(name, RATE);
    let folder = song.path("project");
    assert_eq!(
        song.studio.request(Request::New { folder }),
        Applied::default()
    );
    assert!(song.studio.is_open());
    song
}

fn render(song: &mut Session) -> Vec<f32> {
    song.settle();
    song.studio.set_play_start(0.0);
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    let rendered = song.device().render(12_000);
    assert!(rendered.iter().all(|sample| sample.is_finite()));
    assert!(rendered.iter().any(|sample| sample.abs() > 0.01));
    song.poll();
    assert!(song.status().playing);
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    song.device().render(512);
    rendered
}

fn portable(suite: &Suite) -> Suite {
    let mut next = 0;
    suite
        .instantiate(
            &mut || {
                next += 1;
                Ok(next)
            },
            IdMode::Copy,
        )
        .unwrap()
        .0
}

fn insert(song: &mut Session, target: SuiteInsertTarget, path: &Path) -> DeviceId {
    let generation = song.studio.generation();
    let first_id = song.studio.project().next_id();
    let undo = song.studio.history().undo_len();
    let updates = song.device().changes.get();
    song.events();
    assert_eq!(
        song.studio.insert_suite(target, path.to_owned()),
        Applied::default()
    );
    assert_eq!(song.studio.jobs().suite_files, 1);
    song.until("suite insertion completes", |studio| {
        studio.jobs().suite_files == 0
    });
    assert_eq!(song.studio.history().undo_len(), undo + 1);
    assert_eq!(song.device().changes.get(), updates + 1);
    let id = DeviceId(first_id);
    assert!(song.events().contains(&StudioEvent::SuiteInsertFinished {
        generation,
        path: path.to_owned(),
        target,
        result: Ok(id),
    }));
    let inserted = song.studio.project().snapshot();
    assert!(song.studio.undo().changed);
    assert!(song.studio.project().device(id).is_none());
    let redo = song.studio.redo();
    assert!(redo.changed);
    assert_eq!(redo.changes.created[0], first_id);
    assert_eq!(song.studio.project(), &inserted);
    id
}

#[test]
fn edited_synth_round_trips_into_two_independent_playable_instances() {
    let mut source = new_song("save-edited-synth");
    let original_track = track(&mut source.studio);
    let original = edited_synth(&mut source.studio, original_track);
    note(&mut source.studio, original_track);
    let expected_audio = render(&mut source);
    let node = inner(&source.studio, original).nodes[0].id;
    let position = NodePosition::new(330.5, -96.0).unwrap();
    assert!(
        source
            .studio
            .set_node_position(original, node, Some(position))
            .changed
    );
    let path = source.path("edited.purloom-suite");
    let generation = source.studio.generation();
    let undo = source.studio.history().undo_len();
    let updates = source.device().changes.get();
    let before = source.studio.project().snapshot();
    assert_eq!(
        source.studio.save_suite(original, path.clone()),
        Applied::default()
    );
    assert_eq!(source.studio.project(), &before);
    assert_eq!(source.studio.history().undo_len(), undo);
    set_param(&mut source.studio, original, "cutoff", 0.25);
    source.until("suite file is saved", |studio| {
        studio.jobs().suite_files == 0
    });
    assert!(source.events().contains(&StudioEvent::SuiteSaveFinished {
        generation,
        path: path.clone(),
        source: original,
        result: Ok(()),
    }));
    assert_eq!(source.studio.history().undo_len(), undo + 1);
    assert_eq!(source.device().changes.get(), updates + 1);
    assert!(source.studio.is_dirty());
    assert!(inner(&source.studio, original).origin.is_some());
    let saved = load_suite(&path).unwrap();
    assert_eq!(saved, before.capture_suite(original).unwrap());
    assert_eq!(saved.kind, SUITE_KIND);
    assert!(saved.suite.0.origin.is_none());
    assert_eq!(saved.suite.0.panels[0].blob["layout"], "stack");
    assert_eq!(saved.suite.0.presets[0].values[&key("level")], 0.4);
    let file_bytes = fs::read(&path).unwrap();

    let mut reuse = new_song("reuse-edited-synth");
    let top_track = track(&mut reuse.studio);
    let nested_track = track(&mut reuse.studio);
    let wrapper = suite_device(
        &mut reuse.studio,
        nested_track,
        SuiteInit(Suite {
            name: "Instrument".to_owned(),
            ports: saved.suite.0.ports.clone(),
            ..Suite::default()
        }),
    );
    let top = insert(
        &mut reuse,
        SuiteInsertTarget::Track {
            track: top_track,
            position: 0,
        },
        &path,
    );
    note(&mut reuse.studio, top_track);
    assert_eq!(render(&mut reuse), expected_audio);
    let nested = insert(
        &mut reuse,
        SuiteInsertTarget::Suite { owner: wrapper },
        &path,
    );
    for (device, track) in [(top, top_track), (nested, nested_track)] {
        assert_eq!(reuse.studio.project().owner_track(device), Some(track));
        assert_eq!(
            portable(inner(&reuse.studio, device)),
            portable(&saved.suite.0)
        );
        assert_eq!(value(&reuse.studio, device, "cutoff"), 0.83);
        assert_eq!(value(&reuse.studio, device, "level"), 0.7);
        let child = inner(&reuse.studio, device).nodes[0].id;
        assert_eq!(
            reuse.studio.project().node_position(device, child).unwrap(),
            Some(position)
        );
    }
    connect(
        &mut reuse.studio,
        wrapper,
        (None, "notes"),
        (Some(nested), "notes"),
    );
    connect(
        &mut reuse.studio,
        wrapper,
        (Some(nested), "audio_out"),
        (None, "audio_out"),
    );
    edit(
        &mut reuse.studio,
        Command::SetExposed {
            owner: wrapper,
            exposed: vec![expose("level", nested, "level")],
        },
    );
    note(&mut reuse.studio, nested_track);
    let mix = TrackMix {
        mute: true,
        ..TrackMix::default()
    };
    edit(
        &mut reuse.studio,
        Command::SetTrackMix { id: top_track, mix },
    );
    assert_eq!(render(&mut reuse), expected_audio);
    let binding = &inner(&reuse.studio, nested).panels[0].bindings[3];
    assert_eq!(
        (binding.control.as_str(), &binding.exposed),
        ("level", &key("level"))
    );
    let preset = inner(&reuse.studio, nested).presets[0].id;
    let preset_command = reuse
        .studio
        .project()
        .preset_commands(nested, preset)
        .unwrap();
    edit(&mut reuse.studio, preset_command);
    assert_eq!(value(&reuse.studio, top, "level"), 0.7);
    assert_eq!(value(&reuse.studio, nested, "level"), 0.4);
    assert!(reuse.studio.undo().changed);
    set_param(&mut reuse.studio, wrapper, "level", 0.3);
    assert_eq!(value(&reuse.studio, top, "level"), 0.7);
    assert_eq!(value(&reuse.studio, nested, "level"), 0.3);
    assert!(reuse.studio.undo().changed);
    assert_eq!(value(&reuse.studio, wrapper, "level"), 0.7);
    assert!(reuse.studio.redo().changed);
    assert_eq!(value(&reuse.studio, wrapper, "level"), 0.3);
    assert!(validate_project(reuse.studio.project()).is_ok());
    assert_eq!(fs::read(path).unwrap(), file_bytes);
    let nested_path = reuse.path("edited-nested.purloom-suite");
    let generation = reuse.studio.generation();
    assert_eq!(
        reuse.studio.save_suite(nested, nested_path.clone()),
        Applied::default()
    );
    reuse.until("nested suite file is saved", |studio| {
        studio.jobs().suite_files == 0
    });
    assert!(reuse.events().contains(&StudioEvent::SuiteSaveFinished {
        generation,
        path: nested_path.clone(),
        source: nested,
        result: Ok(()),
    }));
    let nested_file = load_suite(&nested_path).unwrap();
    assert_eq!(
        nested_file,
        reuse.studio.project().capture_suite(nested).unwrap()
    );
    assert_eq!(reuse.studio.request(Request::Save), Applied::default());
    reuse.until("reused graph is saved in the project", |studio| {
        !studio.jobs().saving
    });
    assert!(reuse.events().contains(&StudioEvent::Saved));
    let reopened = Studio::open_folder(
        reuse.studio.folder().unwrap(),
        purloom_app::studio::Services::headless(),
    )
    .unwrap();
    assert_eq!(reopened.project(), reuse.studio.project());
    assert_eq!(value(&reopened, wrapper, "level"), 0.3);
    let child = inner(&reopened, nested).nodes[0].id;
    assert_eq!(
        reopened.project().node_position(nested, child).unwrap(),
        Some(position)
    );
}
