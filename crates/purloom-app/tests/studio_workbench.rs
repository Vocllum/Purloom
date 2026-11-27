mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::fs::File;
use std::path::PathBuf;

use purloom_app::studio::{Request, Services, Studio, StudioEvent};
use purloom_app::{stored_value, AppAction, Applied, ExportRequest, ExportSummary, PlaybackState};
use purloom_audio_io::{OutputFormat, WavReader};
use purloom_core::{
    save_atomic, Addr, ClipId, Command, DeviceId, EdgeFadeMode, EdgeFades, End, Error, Exposed,
    LanePoint, ModuleKind, NewNote, ParamKey, PortDir, PortDomain, Project, Shape, Suite,
    SuiteInit, SuitePort, Target, Tick, TrackId, Wire, WireId, SUITE_KIND,
};
use purloom_devices::{Dir, Domain, ScopeCap};
use purloom_engine::{factory_def, ExportRange, ExportRate, ModuleRegistry, MAX_FAN_IN};
use purloom_ui::views::ArrangementAction;
use purloom_ui::Modifiers;
use studio_e2e_support::gestures::{ctx, NONE};
use studio_e2e_support::{tone, Session};

const RATE: u32 = 48_000;
const NOTE_FRAME: usize = 12_000;
const HEARD_FRAMES: usize = 18_000;

fn new_song(name: &str) -> Session {
    let mut song = Session::new(name, RATE);
    let folder = song.path("song");
    assert_eq!(
        song.studio.request(Request::New { folder }),
        Applied::default()
    );
    assert!(song.studio.is_open());
    song
}

fn legacy_song(name: &str) -> Session {
    let mut song = new_song(name);
    edit(&mut song.studio, Command::SetEdgeFades(EdgeFades::LEGACY));
    song
}

fn edit(studio: &mut Studio, command: Command) -> Applied {
    let applied = studio.commit(command);
    assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    applied
}

fn track(studio: &mut Studio, name: &str) -> TrackId {
    let add = Command::AddTrack {
        name: name.to_owned(),
    };
    TrackId(edit(studio, add).changes.created[0])
}

fn synth(studio: &mut Studio, track: TrackId) -> DeviceId {
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    let insert = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    };
    DeviceId(edit(studio, insert).changes.created[0])
}

fn phrase(studio: &mut Studio, track: TrackId) -> ClipId {
    let clip = Command::AddNoteClip {
        track,
        start: Tick(240),
        length: Tick(960),
    };
    let id = ClipId(edit(studio, clip).changes.created[0]);
    let notes = vec![NewNote {
        key: 60,
        velocity: 84,
        start: Tick::ZERO,
        length: Tick(480),
    }];
    edit(studio, Command::AddNotes { clip: id, notes });
    let moved = edit(
        studio,
        Command::MoveNoteClip {
            id,
            start: Tick(480),
        },
    );
    assert_eq!(moved.changes.notes, [id].into());
    id
}

fn cutoff(studio: &Studio, device: DeviceId) -> Addr {
    let synth = studio.project().device(device).unwrap();
    let suite = synth.inner.as_deref().unwrap();
    let exposed = suite
        .exposed
        .iter()
        .find(|row| row.name == "Cutoff")
        .unwrap();
    Addr {
        device,
        key: exposed.key.clone(),
    }
}

fn read(studio: &Studio, addr: &Addr) -> Option<f64> {
    stored_value(studio.project(), &Target::Param(addr.clone()))
}

fn write(addr: &Addr, value: f64) -> Command {
    Command::SetDeviceParam {
        id: addr.device,
        key: addr.key.clone(),
        value,
    }
}

fn play(song: &mut Session) -> Vec<f32> {
    song.studio.set_play_start(0.0);
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    let samples = song.device().render(HEARD_FRAMES);
    song.poll();
    assert!(song.status().playing);
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    song.device().render(512);
    samples
}

fn exported(song: &mut Session, output: PathBuf) -> Vec<f32> {
    let (samples, summary) = export_with_summary(song, output);
    assert_eq!(summary.audible_errors, 0, "{summary:?}");
    samples
}

fn export_with_summary(song: &mut Session, output: PathBuf) -> (Vec<f32>, ExportSummary) {
    let request = ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Current,
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Arrangement,
    };
    song.events();
    assert_eq!(song.studio.start_export(request), Applied::default());
    song.until("the WAV is exported", |studio| {
        studio.jobs().export.is_none()
    });
    let events = song.events();
    let Some(StudioEvent::ExportFinished(summary)) = events.last().cloned() else {
        panic!("{events:?}");
    };
    assert_eq!(
        (summary.rate, summary.clipped, summary.sanitized),
        (RATE, 0, 0)
    );
    let mut reader = WavReader::new(File::open(output).unwrap()).unwrap();
    let (mut samples, mut block) = (Vec::new(), [0.0; 1024]);
    loop {
        let frames = reader.read_frames(&mut block).unwrap();
        if frames == 0 {
            break;
        }
        samples.extend_from_slice(&block[..frames * 2]);
    }
    assert_eq!(samples.len() as u64, summary.frames * 2);
    (samples, summary)
}

fn save(song: &mut Session) {
    song.events();
    assert_eq!(song.studio.request(Request::Save), Applied::default());
    song.until("the project is saved", |studio| !studio.jobs().saving);
    assert!(song.events().contains(&StudioEvent::Saved));
    assert!(!song.studio.is_dirty());
}

#[test]
fn a_new_song_is_two_milliseconds_on_demand_and_saved_that_way_with_no_history_step() {
    use std::fs;

    use purloom_app::lifecycle::project_file;
    use purloom_core::required_reader;

    let song = new_song("studio-new-fades");
    let project = song.studio.project();
    let wanted = EdgeFades {
        length_us: 2_000,
        mode: EdgeFadeMode::OnDemand,
    };
    assert_eq!(project.edge_fades(), wanted);
    assert_eq!(required_reader(project), 7);
    assert_eq!(song.studio.history().undo_len(), 0);
    assert!(!song.studio.is_dirty());
    let text = fs::read_to_string(project_file(&song.path("song"))).unwrap();
    assert!(
        text.contains("\"version\": 7,\n  \"min_reader\": 7,"),
        "{text}"
    );
    let fades = "\"edge_fades\": {\n    \"length_us\": 2000,\n    \"mode\": \"on_demand\"\n  }";
    assert!(text.contains(fades), "{text}");
}

#[test]
fn an_old_project_opens_as_legacy_saves_byte_for_byte_and_keeps_its_fades_out_of_the_file() {
    use std::fs;

    use purloom_app::lifecycle::project_file;
    use purloom_core::required_reader;

    let mut song = Session::new("studio-old-project", RATE);
    let folder = song.path("old");
    fs::create_dir(&folder).unwrap();
    let file = project_file(&folder);
    save_atomic(&Project::new(), &file).unwrap();
    let old = fs::read(&file).unwrap();
    assert!(!String::from_utf8_lossy(&old).contains("edge_fades"));
    let open = Request::Open {
        folder: folder.clone(),
    };
    assert_eq!(song.studio.request(open), Applied::default());
    song.until("the old project opens", |studio| !studio.jobs().opening);
    assert_eq!(song.studio.project().edge_fades(), EdgeFades::LEGACY);
    assert_eq!(required_reader(song.studio.project()), 1);

    save(&mut song);
    assert_eq!(fs::read(&file).unwrap(), old);

    track(&mut song.studio, "Added");
    save(&mut song);
    let text = fs::read_to_string(&file).unwrap();
    assert!(!text.contains("edge_fades"), "{text}");
    assert!(
        text.contains("\"version\": 1,\n  \"min_reader\": 1,"),
        "{text}"
    );
}

#[test]
fn a_saved_stretch_drives_the_arranger_launcher_and_official_wav_from_one_project() {
    use std::f64::consts::TAU;
    use std::fs;

    use purloom_app::LauncherSource;
    use purloom_audio_io::{encode_wav, Dither};
    use purloom_core::{required_reader, LauncherSlot, TrackMix, PPQ};

    let frames = RATE as usize;
    let inputs: Vec<_> = (0..frames)
        .flat_map(|n| {
            let time = n as f64 / f64::from(RATE);
            [
                (0.30 * (TAU * 270.0 * time).sin()) as f32,
                (0.18 * (TAU * 540.0 * time).cos()) as f32,
            ]
        })
        .collect();
    let mut song = legacy_song("studio-stretch");
    let file = song.path("stereo-take.wav");
    let original = encode_wav(&inputs, 2, RATE, OutputFormat::Float32, Dither::None).unwrap();
    fs::write(&file, &original).unwrap();
    assert_eq!(
        song.studio.request(Request::Import {
            files: vec![file.clone()]
        }),
        Applied::default()
    );
    song.idle();
    let take = *song.studio.project().clips().values().next().unwrap();
    let id = take.id;
    let start = Tick(8 * PPQ);
    let copied_start = Tick(12 * PPQ);
    let length = Tick(2 * PPQ);
    let slot = LauncherSlot {
        track: take.track,
        scene: 1,
    };
    edit(
        &mut song.studio,
        Command::TrimClip {
            id,
            start,
            source_offset: (frames / 4) as i64,
            source_frames: (frames / 2) as i64,
        },
    );
    assert_eq!(required_reader(song.studio.project()), 1);
    let graph_track = track(&mut song.studio, "Graph");
    let owner = synth(&mut song.studio, graph_track);
    edit(
        &mut song.studio,
        Command::SetTrackMix {
            id: graph_track,
            mix: TrackMix {
                mute: true,
                ..TrackMix::default()
            },
        },
    );
    let node = song
        .studio
        .project()
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .nodes[0]
        .id;
    let position = purloom_core::NodePosition::new(92.5, 48.0).unwrap();
    edit(
        &mut song.studio,
        Command::SetNodePosition {
            owner,
            node,
            position: Some(position),
        },
    );
    assert_eq!(required_reader(song.studio.project()), 5);
    song.undone_and_redone("stretch", |song| {
        song.studio.commit(Command::SetClipStretch {
            id,
            length: Some(length),
        })
    });
    assert_eq!(song.studio.project().clip_end(id), Some(Tick(10 * PPQ)));
    edit(&mut song.studio, Command::CopyToLauncher { clip: id, slot });
    let launched_id = song.studio.project().launcher_slots()[&slot].id();
    let new = edit(
        &mut song.studio,
        Command::CopyToArranger {
            slot,
            track: take.track,
            start: copied_start,
        },
    );
    let copied_id = ClipId(new.changes.created[0]);
    for copy in [launched_id, copied_id] {
        let clip = song.studio.project().audio_clip(copy).unwrap();
        assert_ne!(copy, id);
        assert_eq!(
            (
                clip.asset,
                clip.source_offset,
                clip.source_frames,
                clip.stretch_length
            ),
            (
                take.asset,
                (frames / 4) as i64,
                (frames / 2) as i64,
                Some(length)
            )
        );
    }
    assert_eq!(song.studio.project().launcher_length(slot), Some(length));
    assert_eq!(required_reader(song.studio.project()), 6);
    save(&mut song);
    let folder = song.studio.folder().unwrap();
    let mut reopened = Session::open(folder, "studio-stretch-reopened", RATE, None);
    assert_eq!(reopened.studio.project(), song.studio.project());
    let output = reopened.path("stretched.wav");
    let exported = exported(&mut reopened, output.clone());
    assert_eq!(exported.len(), 7 * frames * 2);
    let prepared = &exported[4 * frames * 2..5 * frames * 2];
    assert_eq!(prepared, &exported[6 * frames * 2..]);
    assert!(!playback_sim::silent(prepared));
    assert!(playback_sim::silent(&exported[..4 * frames * 2]));

    reopened.settle();
    let device = reopened.device();
    reopened.studio.set_play_start(0.0);
    assert_eq!(
        reopened.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    assert!(playback_sim::silent(&device.render(3_000)));
    assert_eq!(reopened.studio.launch_clip(slot), Applied::default());
    assert!(playback_sim::silent(&device.render(frames * 2 - 3_000)));
    assert_eq!(
        reopened.studio.launcher_state(take.track).queued,
        Some(LauncherSource::Clip(slot.scene))
    );
    let loops = device.render(frames * 2);
    assert_eq!(
        reopened.studio.launcher_state(take.track).source,
        LauncherSource::Clip(slot.scene)
    );
    assert_eq!(&loops[..frames * 2], prepared);
    assert_eq!(&loops[frames * 2..], prepared);

    let mut elapsed = frames * 2;
    let ahead = frames / 2 + 997;
    assert_eq!(device.render(ahead), prepared[..ahead * 2]);
    elapsed += ahead;
    let swaps = device.swaps();
    edit(
        &mut reopened.studio,
        Command::SetClipStretch {
            id: launched_id,
            length: Some(Tick(PPQ)),
        },
    );
    assert_eq!(
        reopened.studio.project().launcher_slots()[&slot].id(),
        launched_id
    );
    let waiting = 173;
    assert_eq!(
        device.render(waiting),
        prepared[ahead * 2..(ahead + waiting) * 2]
    );
    elapsed += waiting;
    device.advance(60 * studio_e2e_support::device::MS);
    reopened.until(
        "the stretched launcher edit is sent to the callback",
        |_| device.swaps() > swaps,
    );
    let short = frames / 2;
    let recompiled = device.render(short + 311);
    let wrap = short - elapsed % short;
    assert_eq!(&recompiled[wrap * 2..wrap * 2 + 2], &[0.0, 0.0]);
    for (i, sample) in recompiled.chunks_exact(2).enumerate() {
        let phase = (elapsed + i) % short;
        if (192..short - 192).contains(&phase) {
            let n = frames / 4 + phase;
            assert_eq!(sample, &inputs[n * 2..n * 2 + 2]);
        }
    }
    elapsed += recompiled.len() / 2;
    let swaps = device.swaps();
    assert!(reopened.studio.undo().changed);
    assert_eq!(
        reopened.studio.project().launcher_length(slot),
        Some(length)
    );
    device.advance(60 * studio_e2e_support::device::MS);
    reopened.until("the undo is sent to the callback", |_| {
        device.swaps() > swaps
    });
    let restored = device.render(frames + 433);
    for (i, sample) in restored.chunks_exact(2).enumerate() {
        let j = (elapsed + i) % frames * 2;
        assert_eq!(sample, &prepared[j..j + 2]);
    }
    elapsed += restored.len() / 2;
    assert_eq!(
        reopened.studio.launcher_state(take.track).source,
        LauncherSource::Clip(slot.scene)
    );
    assert_eq!(
        reopened.studio.return_to_arranger(take.track),
        Applied::default()
    );
    let pos = 2 * frames + elapsed;
    assert!((6 * frames..7 * frames).contains(&pos));
    assert_eq!(device.render(7 * frames - pos), exported[pos * 2..]);
    let rel = &reopened.studio.project().assets()[&take.asset].rel_path;
    assert_eq!(fs::read(folder.join(rel)).unwrap(), original);
    assert_eq!(fs::read(file).unwrap(), original);
    if let Some(evidence) = std::env::var_os("PURLOOM_STRETCH_EVIDENCE").map(PathBuf::from) {
        let media = evidence.join(rel);
        fs::create_dir_all(media.parent().unwrap()).unwrap();
        fs::copy(folder.join(rel), media).unwrap();
        fs::copy(
            purloom_app::lifecycle::project_file(folder),
            purloom_app::lifecycle::project_file(&evidence),
        )
        .unwrap();
        fs::copy(output, evidence.join("stretched.wav")).unwrap();
    }
}

fn assert_phrase(samples: &[f32]) {
    assert!(playback_sim::silent(&samples[..NOTE_FRAME * 2]));
    assert!(!playback_sim::silent(
        &samples[NOTE_FRAME * 2..HEARD_FRAMES * 2]
    ));
}

#[test]
fn the_factory_note_and_exposed_parameter_reach_playback_undo_reopen_and_export() {
    let mut song = new_song("studio-factory-synth");
    let track = track(&mut song.studio, "Synth");
    let device = synth(&mut song.studio, track);
    let clip = phrase(&mut song.studio, track);
    let addr = cutoff(&song.studio, device);
    let initial = read(&song.studio, &addr).unwrap();
    let project = song.studio.project();
    let leaf = project.resolve(&addr).unwrap();
    assert_ne!(addr.device, leaf.device);
    assert_eq!(read(&song.studio, &leaf), Some(initial));
    let node = project.device(leaf.device).unwrap();
    let registry = ModuleRegistry::builtin();
    let module = registry
        .module(node.kind.as_str(), node.module_version)
        .unwrap();
    assert!(module
        .description
        .params
        .get(leaf.key.as_str())
        .unwrap()
        .is_live());
    assert_eq!(project.note_clip(clip).unwrap().start, Tick(480));
    assert_eq!(project.notes_in(clip, Tick::ZERO, Tick(1)).len(), 1);
    song.settle();

    let path = song.path("initial.wav");
    let initial_wav = exported(&mut song, path);
    assert_phrase(&initial_wav);
    let writes = song.device().live.borrow().stats().bank_writes;
    let history = song.studio.history().undo_len();
    let applied = edit(&mut song.studio, write(&addr, 0.9));
    assert_eq!(applied.changes.params, [(Target::Param(leaf.clone()), 0.9)]);
    assert_eq!(song.studio.history().undo_len(), history + 1);
    assert_eq!(song.device().live.borrow().stats().bank_writes, writes + 1);
    assert_eq!(read(&song.studio, &addr), Some(0.9));
    assert_eq!(read(&song.studio, &leaf), Some(0.9));
    let instance = song.studio.project().device(device).unwrap();
    assert!(instance.params.is_empty());
    let origin = instance.inner.as_ref().unwrap().origin.as_ref().unwrap();
    assert_eq!(
        (origin.kind.as_str(), origin.version),
        ("purloom.basic-synth", 1)
    );
    assert_phrase(&play(&mut song));
    let path = song.path("changed.wav");
    let changed_wav = exported(&mut song, path);
    assert_phrase(&changed_wav);
    assert!(initial_wav != changed_wav);

    assert!(song.studio.undo().changed);
    assert_eq!(read(&song.studio, &addr), Some(initial));
    let path = song.path("undone.wav");
    assert!(exported(&mut song, path) == initial_wav);
    assert!(song.studio.redo().changed);
    save(&mut song);
    let folder = song.studio.folder().unwrap();
    let mut reopened = Session::open(folder, "studio-factory-reopened", RATE, None);
    assert_eq!(reopened.studio.project(), song.studio.project());
    assert_eq!(reopened.studio.history().undo_len(), 0);
    assert_eq!(read(&reopened.studio, &addr), Some(0.9));
    reopened.until_audio("the saved synth is ready", |status| {
        status.state == PlaybackState::Running && !status.compiling
    });
    let heard = play(&mut reopened);
    assert!(heard
        .iter()
        .map(|x| x.to_bits())
        .eq(changed_wav[..heard.len()].iter().map(|x| x.to_bits())));
    let path = reopened.path("reopened.wav");
    assert!(exported(&mut reopened, path) == changed_wav);
}

#[test]
fn graph_modules_patch_a_synth_and_keep_their_identity_through_history_and_reopen() {
    let mut song = new_song("studio-graph-modules");
    let track = track(&mut song.studio, "Synth");
    let owner = synth(&mut song.studio, track);
    phrase(&mut song.studio, track);
    let [lfo, math, gain] = [
        (" LFO ", "purloom.lfo"),
        ("math", "purloom.math"),
        ("purloom.gain", "purloom.gain"),
    ]
    .map(|(query, kind)| {
        let description = song
            .studio
            .graph_modules(query)
            .into_iter()
            .find(|description| (description.kind, description.version) == (kind, 1))
            .unwrap_or_else(|| panic!("{query} did not match {kind}@1"));
        assert_eq!(
            song.studio
                .graph_module(description.kind, description.version),
            Some(description)
        );
        description
    });
    assert!(song.studio.browser_entries("purloom.lfo").is_empty());
    assert_eq!(lfo.caps.scope, ScopeCap::Either);
    let modulation = lfo.port("out").unwrap();
    assert_eq!(
        (modulation.dir, modulation.domain),
        (Dir::Out, Domain::Control)
    );
    assert!(math.port("a").unwrap().fallback);
    let input = gain.port("in").unwrap();
    assert_eq!((input.domain, input.channels), (Domain::Audio, 2));
    assert!(gain.params.get("gain_db").is_some());
    assert_eq!(gain.port("gain_db").unwrap().domain, Domain::Control);

    let depth = song.studio.history().undo_len();
    let [lfo_id, math_id, gain_id] = [lfo, math, gain].map(|description| {
        let applied = song
            .studio
            .insert_module_node(owner, description.kind, description.version);
        assert!(applied.changed && applied.message.is_none(), "{applied:?}");
        let [created] = applied.changes.created.as_slice() else {
            panic!("expected one new node: {applied:?}");
        };
        let id = DeviceId(*created);
        let node = song.studio.project().device(id).unwrap();
        assert_eq!(
            (node.kind.as_str(), node.module_version),
            (description.kind, description.version)
        );
        assert!(node.inner.is_none() && node.params.is_empty());
        assert_eq!(song.studio.project().owner_track(id), Some(track));
        id
    });
    assert_eq!(song.studio.history().undo_len(), depth + 3);

    let output = song
        .studio
        .project()
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .wires
        .iter()
        .find(|wire| wire.to.node.is_none() && wire.to.key.as_str() == "audio_out")
        .unwrap()
        .clone();
    let pin = |node, key| End {
        node: Some(node),
        key: ParamKey::new(key).unwrap(),
    };
    let connect = |from, to, amount| Command::Connect {
        owner,
        from,
        to,
        amount,
    };
    edit(
        &mut song.studio,
        Command::Batch(vec![
            Command::Disconnect { id: output.id },
            connect(output.from, pin(gain_id, "in"), 1.0),
            connect(pin(gain_id, "out"), output.to, 1.0),
            connect(pin(lfo_id, "out"), pin(math_id, "a"), 1.0),
        ]),
    );
    let path = song.path("unmodulated.wav");
    let unmodulated = exported(&mut song, path);
    assert_phrase(&unmodulated);
    edit(
        &mut song.studio,
        connect(pin(math_id, "out"), pin(gain_id, "gain_db"), 0.01),
    );
    let patched = song.studio.project().snapshot();
    let path = song.path("patched.wav");
    let rendered = exported(&mut song, path);
    assert_phrase(&rendered);
    assert!(rendered != unmodulated);

    for _ in 0..3 {
        assert!(song.studio.undo().changed);
    }
    assert!(song.studio.project().device(gain_id).is_none());
    let before = song.studio.project().snapshot();
    let undo = song.studio.history().undo_len();
    let redo = song.studio.history().redo_len();
    let edits = song.studio.edits();
    for (target, kind, version, message) in [
        (
            owner,
            "purloom.missing",
            1,
            "unknown graph module purloom.missing@1",
        ),
        (owner, gain.kind, 0, "unknown graph module purloom.gain@0"),
        (gain_id, gain.kind, gain.version, "missing device"),
        (math_id, gain.kind, gain.version, "NotASuite"),
    ] {
        let refused = song.studio.insert_module_node(target, kind, version);
        assert!(
            !refused.changed && refused.changes.is_empty(),
            "{refused:?}"
        );
        assert!(
            refused.message.as_deref().unwrap().contains(message),
            "{refused:?}"
        );
        assert_eq!(song.studio.project(), &before);
        assert_eq!(song.studio.history().undo_len(), undo);
        assert_eq!(song.studio.history().redo_len(), redo);
        assert_eq!(song.studio.edits(), edits);
    }

    let restored = song.studio.redo();
    assert!(restored.changed);
    assert_eq!(restored.changes.created, [gain_id.0]);
    assert!(song.studio.redo().changed);
    assert!(song.studio.redo().changed);
    assert_eq!(song.studio.project(), &patched);
    save(&mut song);
    let mut reopened = Session::open(
        song.studio.folder().unwrap(),
        "studio-graph-reopened",
        RATE,
        None,
    );
    assert_eq!(reopened.studio.project(), &patched);
    assert_eq!(reopened.studio.history().undo_len(), 0);
    let path = reopened.path("patched-reopened.wav");
    assert!(exported(&mut reopened, path) == rendered);
}

fn pin(node: impl Into<Option<DeviceId>>, key: &str) -> End {
    End {
        node: node.into(),
        key: ParamKey::new(key).unwrap(),
    }
}

fn connect(owner: DeviceId, from: End, to: End) -> Command {
    Command::Connect {
        owner,
        from,
        to,
        amount: 1.0,
    }
}

fn add_suite(studio: &mut Studio, track: TrackId, inner: SuiteInit) -> DeviceId {
    DeviceId(
        edit(
            studio,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: Default::default(),
                inner,
            },
        )
        .changes
        .created[0],
    )
}

fn add_module(studio: &mut Studio, owner: DeviceId, kind: &str) -> DeviceId {
    let applied = studio.insert_module_node(owner, kind, 1);
    assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    DeviceId(applied.changes.created[0])
}

#[test]
fn connect_keeps_the_compiled_adapters_and_changes_live_audio_in_one_undo_step() {
    let mut song = new_song("studio-connect-live");
    let source = tone(&song.path("source.wav"), 24_000, RATE, 1);
    assert_eq!(
        song.studio.request(Request::Import {
            files: vec![source]
        }),
        Applied::default()
    );
    song.idle();
    let track = song.studio.project().tracks()[0].id;
    let factory = factory_def("purloom.gain-effect", 1)
        .unwrap()
        .unwrap()
        .suite
        .0;
    let mut ports = factory.ports;
    ports.push(SuitePort {
        key: ParamKey::new("notes").unwrap(),
        dir: PortDir::In,
        domain: PortDomain::Event,
        channels: 1,
    });
    let owner = add_suite(
        &mut song.studio,
        track,
        SuiteInit(Suite {
            name: "Level".to_owned(),
            ports,
            ..Suite::default()
        }),
    );
    let input = add_module(&mut song.studio, owner, "purloom.vca");
    let attenuator = add_module(&mut song.studio, owner, "purloom.vca");
    let math = add_module(&mut song.studio, owner, "purloom.math");
    let gain = Addr {
        device: owner,
        key: ParamKey::new("level").unwrap(),
    };
    edit(
        &mut song.studio,
        Command::SetExposed {
            owner,
            exposed: vec![Exposed {
                key: gain.key.clone(),
                name: "Level".to_owned(),
                node: attenuator,
                target: ParamKey::new("gain").unwrap(),
            }],
        },
    );
    let mut panel = factory.panels.into_iter().next().unwrap();
    panel.bindings[0].exposed = gain.key.clone();
    edit(&mut song.studio, Command::SetPanel { owner, panel });
    let leaf = song.studio.project().resolve(&gain).unwrap();
    let wire = |from, to| connect(owner, from, to);
    edit(
        &mut song.studio,
        Command::Batch(vec![
            wire(pin(None, "audio_in"), pin(input, "in")),
            wire(pin(input, "out"), pin(attenuator, "in")),
            wire(pin(attenuator, "out"), pin(None, "audio_out")),
            Command::Connect {
                owner,
                from: pin(input, "out"),
                to: pin(math, "a"),
                amount: 0.0,
            },
        ]),
    );
    song.settle();
    let baseline = play(&mut song);
    assert!(!playback_sim::silent(&baseline));

    let patch = wire(pin(math, "out"), pin(attenuator, "gain"));
    let depth = song.studio.history().undo_len();
    let id = song.studio.project().next_id();
    let applied = edit(&mut song.studio, patch.clone());
    assert_eq!(applied.changes.created, [id]);
    assert_eq!(applied.changes.tracks, [track].into());
    assert_eq!(song.studio.history().undo_len(), depth + 1);
    let wired = song.studio.project().snapshot();
    song.settle();
    assert!(playback_sim::silent(&play(&mut song)));

    assert!(song.studio.undo().changed);
    song.settle();
    save(&mut song);
    let before = song.studio.project().snapshot();
    let edits = song.studio.edits();
    let device = song.device();
    let updates = device.changes.get();
    let version = device.live.borrow().stats().plan_version;
    let undo_bytes = song.studio.history().approx_bytes();
    for (command, reason) in [
        (wire(pin(input, "gone"), pin(math, "b")), "unknown port"),
        (wire(pin(input, "out"), pin(math, "gone")), "unknown port"),
        (wire(pin(input, "in"), pin(math, "b")), "output to an input"),
        (wire(pin(None, "notes"), pin(math, "b")), "signal domains"),
        (
            wire(pin(None, "audio_in"), pin(math, "b")),
            "channel counts",
        ),
        (wire(pin(attenuator, "out"), pin(input, "in")), "cycle"),
        (wire(pin(attenuator, "out"), pin(attenuator, "in")), "cycle"),
        (
            Command::Batch(vec![patch, wire(pin(attenuator, "out"), pin(input, "in"))]),
            "cycle",
        ),
    ] {
        let applied = song.studio.commit(command);
        assert!(
            !applied.changed && applied.changes.is_empty(),
            "{applied:?}"
        );
        let message = applied.message.as_deref().unwrap();
        assert!(message.contains(reason), "{message}");
        assert_eq!(song.studio.editor().message(), Some(message));
        assert_eq!(song.studio.project(), &before);
        assert_eq!(song.studio.project().next_id(), before.next_id());
        assert_eq!(song.studio.project().resolve(&gain), Some(leaf.clone()));
        assert!(!song.studio.is_dirty());
        assert_eq!(song.studio.history().undo_len(), depth);
        assert_eq!(song.studio.history().redo_len(), 1);
        assert_eq!(song.studio.history().approx_bytes(), undo_bytes);
        assert_eq!(song.studio.edits(), edits);
        assert_eq!(device.changes.get(), updates);
    }
    song.settle();
    assert_eq!(device.live.borrow().stats().plan_version, version);
    assert_eq!(play(&mut song), baseline);
    let redone = song.studio.redo();
    assert!(redone.changed);
    assert_eq!(redone.changes.created, [id]);
    assert_eq!(song.studio.project(), &wired);
    assert_eq!(song.studio.project().resolve(&gain), Some(leaf));
    song.settle();
    assert!(playback_sim::silent(&play(&mut song)));
}

#[test]
fn connect_checks_routes_through_nested_ports() {
    let mut song = new_song("studio-connect-nested");
    let track = track(&mut song.studio, "Effects");
    let factory = factory_def("purloom.gain-effect", 1).unwrap().unwrap();
    let owner = add_suite(&mut song.studio, track, factory.suite.clone());
    let suite = |studio: &Studio, node| {
        studio
            .project()
            .device(node)
            .unwrap()
            .inner
            .clone()
            .unwrap()
    };
    let gain = suite(&song.studio, owner).nodes[0].id;
    let add_nested = |studio: &mut Studio, inner| {
        DeviceId(
            edit(
                studio,
                Command::AddNode {
                    owner,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: Default::default(),
                    inner: Some(inner),
                },
            )
            .changes
            .created[0],
        )
    };
    let nested = add_nested(&mut song.studio, factory.suite.clone());
    let wire = |from, to| connect(owner, from, to);
    edit(
        &mut song.studio,
        wire(pin(nested, "audio_out"), pin(gain, "in")),
    );
    for enabled in [true, false] {
        edit(
            &mut song.studio,
            Command::SetDeviceEnabled { id: owner, enabled },
        );
        let refused = song
            .studio
            .commit(wire(pin(gain, "out"), pin(nested, "audio_in")));
        assert!(!refused.changed && refused.message.unwrap().contains("cycle"));
    }
    edit(
        &mut song.studio,
        Command::SetDeviceEnabled {
            id: owner,
            enabled: true,
        },
    );

    let passthrough = SuiteInit(Suite {
        ports: factory.suite.0.ports.clone(),
        wires: vec![Wire {
            id: WireId(1),
            from: pin(None, "audio_in"),
            to: pin(None, "audio_out"),
            amount: 1.0,
        }],
        ..Suite::default()
    });
    let nested = add_nested(&mut song.studio, passthrough);
    let refused = song
        .studio
        .commit(wire(pin(nested, "audio_out"), pin(nested, "audio_in")));
    assert!(!refused.changed && refused.message.unwrap().contains("cycle"));

    let mut mistyped = factory.suite;
    mistyped.0.ports[0].domain = PortDomain::Control;
    mistyped.0.ports[0].channels = 1;
    let nested = add_nested(&mut song.studio, mistyped);
    let math = add_module(&mut song.studio, owner, "purloom.math");
    let before = song.studio.project().snapshot();
    let refused = song
        .studio
        .commit(wire(pin(math, "out"), pin(nested, "audio_in")));
    assert!(!refused.changed && refused.message.unwrap().contains("channel counts"));
    assert_eq!(song.studio.project(), &before);
}

#[test]
fn connect_refuses_the_first_wire_the_compiler_would_drop_at_the_input_limit() {
    let mut song = new_song("studio-connect-fan-in");
    let track = track(&mut song.studio, "Effects");
    let owner = add_suite(&mut song.studio, track, SuiteInit(Suite::default()));
    let source = add_module(&mut song.studio, owner, "purloom.math");
    let input = add_module(&mut song.studio, owner, "purloom.math");
    let wire = connect(owner, pin(source, "out"), pin(input, "a"));
    edit(
        &mut song.studio,
        Command::Batch(vec![wire.clone(); MAX_FAN_IN]),
    );
    let before = song.studio.project().snapshot();
    let depth = song.studio.history().undo_len();
    let applied = song.studio.commit(wire);
    assert!(!applied.changed && applied.changes.is_empty());
    assert!(applied.message.unwrap().contains("connection limit"));
    assert_eq!(song.studio.project(), &before);
    assert_eq!(song.studio.history().undo_len(), depth);
    edit(
        &mut song.studio,
        connect(owner, pin(source, "out"), pin(input, "b")),
    );
}

#[test]
fn connect_does_not_reject_old_faults_on_the_track_or_change_open_and_export() {
    let mut song = new_song("studio-connect-legacy");
    let track = track(&mut song.studio, "Synth");
    let owner = synth(&mut song.studio, track);
    phrase(&mut song.studio, track);
    let [first, second, spare, sink] =
        std::array::from_fn(|_| add_module(&mut song.studio, owner, "purloom.math"));
    let wire = |from, to| connect(owner, from, to);
    let mut old = song.studio.project().snapshot();
    for command in [
        wire(pin(first, "out"), pin(second, "a")),
        wire(pin(second, "out"), pin(first, "a")),
        wire(pin(spare, "removed_port"), pin(sink, "a")),
    ] {
        old.apply(command).unwrap();
    }
    for _ in 0..=MAX_FAN_IN {
        old.apply(wire(pin(spare, "out"), pin(sink, "a"))).unwrap();
    }
    let folder = song.studio.folder().unwrap();
    let file = folder.join("project.purloom");
    save_atomic(&old, &file).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    let mut reopened = Session::open(folder, "studio-connect-legacy-open", RATE, None);
    assert_eq!(reopened.studio.project(), &old);
    assert!(!reopened.studio.is_dirty());
    let path = reopened.path("legacy.wav");
    let (baseline, summary) = export_with_summary(&mut reopened, path);
    assert_phrase(&baseline);
    assert!(summary.notes.iter().any(|text| text.contains("cycle")));
    assert!(summary
        .notes
        .iter()
        .any(|text| text.contains("removed_port")));
    assert!(summary
        .notes
        .iter()
        .any(|text| text.contains("too many wires")));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);

    reopened.settle();
    let device = reopened.device();
    let plan_version = device.live.borrow().stats().plan_version;
    let edits = reopened.studio.edits();
    let history = reopened.studio.history();
    let before = (
        history.undo_len(),
        history.redo_len(),
        history.approx_bytes(),
    );
    let refused = reopened
        .studio
        .commit(wire(pin(second, "out"), pin(first, "b")));
    assert!(!refused.changed && refused.message.unwrap().contains("cycle"));
    assert_eq!(reopened.studio.project(), &old);
    assert_eq!(reopened.studio.edits(), edits);
    let history = reopened.studio.history();
    assert_eq!(
        (
            history.undo_len(),
            history.redo_len(),
            history.approx_bytes()
        ),
        before
    );
    reopened.settle();
    assert_eq!(device.live.borrow().stats().plan_version, plan_version);
    assert_phrase(&play(&mut reopened));
    edit(
        &mut reopened.studio,
        wire(pin(spare, "out"), pin(sink, "b")),
    );
    let path = reopened.path("edited-legacy.wav");
    let (rendered, after) = export_with_summary(&mut reopened, path);
    assert_eq!(rendered, baseline);
    assert_eq!(after.notes, summary.notes);
    assert_eq!(std::fs::read(file).unwrap(), bytes);
}

#[test]
fn preset_and_lane_targets_follow_the_copy_and_survive_reopening() {
    let mut song = new_song("studio-copy-synth");
    let first_track = track(&mut song.studio, "Original");
    let copy_track = track(&mut song.studio, "Copy");
    let original = synth(&mut song.studio, first_track);
    let addr = cutoff(&song.studio, original);
    let initial = read(&song.studio, &addr).unwrap();
    edit(&mut song.studio, write(&addr, 0.8));
    let points = vec![LanePoint {
        tick: Tick(480),
        value: 0.25,
        shape: Shape::Hold,
    }];
    let target = Target::Param(addr.clone());
    edit(&mut song.studio, Command::AddLane { target, points });
    let duplicate = Command::DuplicateDevice {
        id: original,
        track: copy_track,
        position: 0,
        with_lanes: true,
    };
    let copy = DeviceId(edit(&mut song.studio, duplicate).changes.created[0]);
    let copied_addr = cutoff(&song.studio, copy);
    let first_leaf = song.studio.project().resolve(&addr).unwrap();
    let copied_leaf = song.studio.project().resolve(&copied_addr).unwrap();
    assert_ne!(first_leaf.device, copied_leaf.device);
    let preset = |studio: &Studio, id| {
        studio
            .project()
            .device(id)
            .unwrap()
            .inner
            .as_deref()
            .unwrap()
            .presets[0]
            .id
    };
    let init = preset(&song.studio, copy);
    assert_ne!(init, preset(&song.studio, original));
    let load = song.studio.project().preset_commands(copy, init).unwrap();
    assert_eq!(read(&song.studio, &copied_addr), Some(0.8));
    edit(&mut song.studio, load);
    assert_eq!(read(&song.studio, &copied_addr), Some(initial));
    assert_eq!(read(&song.studio, &addr), Some(0.8));
    assert!(song.studio.undo().changed);
    assert_eq!(read(&song.studio, &copied_addr), Some(0.8));
    assert!(song.studio.redo().changed);
    save(&mut song);
    let reopened =
        Studio::open_folder(song.studio.folder().unwrap(), Services::headless()).unwrap();
    assert_eq!(reopened.project(), song.studio.project());
    assert_eq!(read(&reopened, &copied_addr), Some(initial));
    assert_eq!(read(&reopened, &addr), Some(0.8));
    let copied_target = Target::Param(copied_addr);
    let lane = reopened
        .project()
        .lanes_of_target(&copied_target)
        .next()
        .unwrap();
    assert_eq!(
        reopened.project().lane_leaf(lane.id),
        Some(Target::Param(copied_leaf))
    );
    assert_eq!(lane.value_at(Tick(480)), Some(0.25));
    assert_eq!(preset(&reopened, copy), init);
}

#[test]
fn deleting_mixed_and_note_only_tracks_removes_both_clip_kinds_in_one_undo_step() {
    let mut song = new_song("studio-remove-note-tracks");
    let files = ["mixed.wav", "kept.wav"]
        .into_iter()
        .enumerate()
        .map(|(n, name)| tone(&song.path(name), 4_800, RATE, n as u64))
        .collect();
    assert_eq!(
        song.studio.request(Request::Import { files }),
        Applied::default()
    );
    song.idle();
    let mixed = song.studio.project().tracks()[0].id;
    let kept = song.studio.project().tracks()[1].id;
    let notes_only = track(&mut song.studio, "Notes only");
    synth(&mut song.studio, mixed);
    let mixed_phrase = phrase(&mut song.studio, mixed);
    let other_phrase = phrase(&mut song.studio, notes_only);
    let before = song.studio.project().snapshot();
    let depth = song.studio.history().undo_len();
    let updates = song.device().changes.get();
    let raw = song.studio.commit(Command::RemoveTrack { id: notes_only });
    assert_eq!(raw.message, Some(Error::TrackInUse(notes_only).to_string()));
    let stale = song.studio.remove_tracks(&[mixed, TrackId(u64::MAX)]);
    assert!(!stale.changed && stale.message.is_some());
    assert_eq!(song.studio.project(), &before);
    assert_eq!(song.studio.history().undo_len(), depth);
    assert_eq!(song.device().changes.get(), updates);

    song.settle();
    assert!(!playback_sim::silent(&play(&mut song)[NOTE_FRAME * 2..]));
    for (track, modifiers) in [
        (0, NONE),
        (
            2,
            Modifiers {
                control: true,
                ..NONE
            },
        ),
    ] {
        song.act(ArrangementAction::ClickTrack { track, modifiers });
    }
    let removed = song.studio.perform(AppAction::DeleteSelection, ctx());
    assert!(removed.changed && removed.message.is_none(), "{removed:?}");
    assert_eq!(removed.changes.notes, [mixed_phrase, other_phrase].into());
    assert_eq!(removed.changes.tracks, [mixed].into());
    assert!(removed.changes.global);
    assert_eq!(song.studio.history().undo_len(), depth + 1);
    assert_eq!(song.device().changes.get(), updates + 1);
    let after = song.studio.project().snapshot();
    assert_eq!(after.tracks()[0].id, kept);
    assert_eq!(
        (
            after.tracks().len(),
            after.clips().len(),
            after.note_clips().len()
        ),
        (1, 1, 0)
    );
    assert_eq!(after.assets(), before.assets());
    song.settle();
    let played = play(&mut song);
    assert!(!playback_sim::silent(&played[..4_800 * 2]));
    assert!(playback_sim::silent(&played[4_800 * 2..]));
    let path = song.path("remaining.wav");
    let wav = exported(&mut song, path);
    assert_eq!(wav.len(), 4_800 * 2);
    assert_eq!(
        &played[480 * 2..wav.len() - 2],
        &wav[480 * 2..wav.len() - 2]
    );

    assert!(song.studio.undo().changed);
    assert_eq!(song.studio.project(), &before);
    song.settle();
    assert!(!playback_sim::silent(&play(&mut song)[NOTE_FRAME * 2..]));
    assert!(song.studio.redo().changed);
    assert_eq!(song.studio.project(), &after);
    assert!(song.studio.undo().changed);
    let direct = song.studio.remove_tracks(&[notes_only, mixed, notes_only]);
    assert_eq!(direct, removed);
    assert_eq!(song.studio.project(), &after);
    assert_eq!(song.studio.history().undo_len(), depth + 1);
}

#[test]
fn launcher_copies_drive_live_audio_and_notes_and_reopen_in_the_same_project() {
    use purloom_app::{LaunchTiming, LauncherAction, LauncherSource, PlaybackPort};
    use purloom_core::{required_reader, AssetStatus, LauncherClip, LauncherSlot, PPQ};
    use purloom_engine::TRANSPORT_QUEUE_CAPACITY;

    let mut song = legacy_song("studio-launcher");
    let file = tone(&song.path("unique-launch-source.wav"), 6_400, RATE, 7);
    assert_eq!(
        song.studio.request(Request::Import { files: vec![file] }),
        Applied::default()
    );
    song.idle();
    let audio = song.studio.project().tracks()[0].id;
    let source = *song.studio.project().clips().keys().next().unwrap();
    let asset = song.studio.project().clips()[&source].asset;
    let browser = song.studio.browser_entries("UNIQUE-LAUNCH");
    assert_eq!(browser.len(), 1);
    assert_eq!(browser[0].status, Some(AssetStatus::Ok));
    let added = song
        .studio
        .insert_browser_entry(&browser[0].id, audio, Tick(8 * PPQ));
    assert!(added.changed && added.message.is_none());
    edit(&mut song.studio, Command::RemoveClip { id: source });
    let source = ClipId(added.changes.created[0]);
    assert_eq!(song.studio.project().clips()[&source].asset, asset);

    for (query, key) in [("gain-effect", "gain_db"), ("peak-eq", "freq")] {
        let entries = song.studio.browser_entries(query);
        assert_eq!(entries.len(), 1);
        assert!(matches!(
            entries[0].id,
            purloom_app::studio::BrowserId::FactoryEffect { .. }
        ));
        let owner = if key == "gain_db" {
            audio
        } else {
            track(&mut song.studio, "Peak EQ")
        };
        let applied = song
            .studio
            .insert_browser_entry(&entries[0].id, owner, Tick::ZERO);
        assert!(applied.changed && applied.message.is_none(), "{applied:?}");
        let device = DeviceId(applied.changes.created[0]);
        let addr = Addr {
            device,
            key: purloom_core::ParamKey::new(key).unwrap(),
        };
        assert_ne!(song.studio.project().resolve(&addr).unwrap().device, device);
        assert!(song
            .studio
            .automation_targets(owner)
            .iter()
            .any(|row| row.target == Target::Param(addr.clone())));
    }

    let notes = track(&mut song.studio, "Launcher notes");
    let factory = song.studio.browser_entries("basic synth");
    assert_eq!(factory.len(), 1);
    let inserted = song
        .studio
        .insert_browser_entry(&factory[0].id, notes, Tick::ZERO);
    assert!(
        inserted.changed && inserted.message.is_none(),
        "{inserted:?}"
    );
    let id = DeviceId(inserted.changes.created[0]);
    let target = Target::Param(cutoff(&song.studio, id));
    assert!(song
        .studio
        .automation_targets(notes)
        .iter()
        .any(|row| row.target == target));
    let point = LanePoint {
        tick: Tick(0),
        value: 0.7,
        shape: Shape::Hold,
    };
    let lane = song.studio.set_automation_point(target.clone(), point);
    assert!(lane.changed, "{lane:?}");
    let leaf = song
        .studio
        .project()
        .resolve(match &target {
            Target::Param(addr) => addr,
            _ => unreachable!(),
        })
        .unwrap();
    let revised = LanePoint {
        value: 0.8,
        ..point
    };
    assert!(
        song.studio
            .set_automation_point(Target::Param(leaf), revised)
            .changed
    );
    assert_eq!(song.studio.project().lanes().len(), 1);
    assert_eq!(
        song.studio
            .project()
            .lanes()
            .values()
            .next()
            .unwrap()
            .points(),
        &[revised]
    );

    let phrase = phrase(&mut song.studio, notes);
    edit(
        &mut song.studio,
        Command::MoveNoteClip {
            id: phrase,
            start: Tick(16 * PPQ),
        },
    );
    let audio_slot = LauncherSlot {
        track: audio,
        scene: 3,
    };
    let note_slot = LauncherSlot {
        track: notes,
        scene: 3,
    };
    let copy = Command::Batch(vec![
        Command::CopyToLauncher {
            clip: source,
            slot: audio_slot,
        },
        Command::CopyToLauncher {
            clip: phrase,
            slot: note_slot,
        },
    ]);
    let history = song.studio.history().undo_len();
    edit(&mut song.studio, copy);
    let slots = song.studio.project().launcher_slots().clone();
    assert_ne!(slots[&audio_slot].id(), source);
    let LauncherClip::Notes(copied) = &slots[&note_slot] else {
        panic!("missing notes")
    };
    assert_ne!(
        copied.notes()[0].id,
        song.studio.project().note_clip(phrase).unwrap().notes()[0].id
    );
    assert_eq!(song.studio.history().undo_len(), history + 1);
    assert!(song.studio.undo().changed);
    assert!(song.studio.project().launcher_slots().is_empty());
    assert!(song.studio.redo().changed);
    assert_eq!(song.studio.project().launcher_slots(), &slots);

    for (slot, track) in [(audio_slot, audio), (note_slot, notes)] {
        let restored = edit(
            &mut song.studio,
            Command::CopyToArranger {
                slot,
                track,
                start: Tick(20 * PPQ),
            },
        );
        assert_ne!(restored.changes.created[0], slots[&slot].id().0);
        assert!(song.studio.undo().changed);
    }
    let view = song.studio.project().tempo_map().at_rate(RATE).unwrap();
    let bar = view.frame_at(Tick(4 * PPQ)) as usize;
    song.settle();
    let device = song.device();
    let silent = playback_sim::silent;
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    assert!(silent(&device.render(1_000)));
    assert_eq!(song.studio.launch_clip(audio_slot), Applied::default());
    assert!(silent(&device.render(500)));
    assert_eq!(
        song.studio.launcher_state(audio).queued,
        Some(LauncherSource::Clip(3))
    );
    assert!(silent(&device.render(bar - 1_500)));
    assert_eq!(
        song.studio.launcher_state(audio).source,
        LauncherSource::Arranger
    );
    assert!(!silent(&device.render(2_000)));
    assert_eq!(
        song.studio.launcher_state(audio).source,
        LauncherSource::Clip(3)
    );
    assert_eq!(
        song.studio.launcher_state(notes).source,
        LauncherSource::Arranger
    );

    assert_eq!(song.studio.stop_launcher(audio), Applied::default());
    assert!(!silent(&device.render(bar - 2_000)));
    assert!(silent(&device.render(800)));
    assert_eq!(
        song.studio.launcher_state(audio).source,
        LauncherSource::Stopped
    );
    assert_eq!(song.studio.return_to_arranger(audio), Applied::default());
    assert!(!silent(&device.render(1_000)));
    assert_eq!(
        song.studio.launcher_state(audio).source,
        LauncherSource::Arranger
    );

    assert_eq!(song.studio.launch_clip(note_slot), Applied::default());
    device.render(bar - 1_800);
    assert!(!silent(&device.render(4_000)));
    assert_eq!(
        song.studio.launcher_state(notes).source,
        LauncherSource::Clip(3)
    );
    let path = song.path("arranger-only.wav");
    let wav = exported(&mut song, path);
    assert!(silent(&wav[6 * bar..(3 * bar + 4_000) * 2]));
    assert_eq!(song.studio.history().undo_len(), history + 1);

    save(&mut song);
    let folder = song.studio.folder().unwrap();
    let mut reopened = Session::open(folder, "studio-launcher-reopened", RATE, None);
    assert_eq!(reopened.studio.project(), song.studio.project());
    assert_eq!(required_reader(reopened.studio.project()), 4);
    assert_eq!(
        reopened.studio.launcher_state(notes).source,
        LauncherSource::Arranger
    );
    reopened.settle();

    let device = reopened.device();
    let fill_transport = || {
        let mut live = device.live.borrow_mut();
        for tick in 0..TRANSPORT_QUEUE_CAPACITY {
            live.seek(Tick(tick as i64));
        }
    };
    fill_transport();
    assert!((0..256).any(|_| {
        device
            .live
            .borrow_mut()
            .launcher(
                LauncherAction::ReturnToArranger(audio),
                LaunchTiming::Immediate,
            )
            .is_err()
    }));
    assert!(reopened.studio.launch_scene(3).message.is_some());
    assert!(silent(&device.render(512)));
    reopened.poll();
    assert!(silent(&device.render(512)));
    reopened.poll();
    assert!(!reopened.status().playing);

    let cue = Tick(2 * PPQ);
    reopened.studio.set_play_start(cue.0 as f64);
    fill_transport();
    assert_eq!(reopened.studio.launch_scene(3), Applied::default());
    assert!(silent(&device.render(512)));
    assert_eq!(
        reopened.studio.launcher_state(audio).source,
        LauncherSource::Arranger
    );
    assert_eq!(
        reopened.studio.launcher_state(audio).queued,
        Some(LauncherSource::Clip(3))
    );
    reopened.poll();
    assert!(!reopened.status().playing);
    assert!(!silent(&device.render(4_000)));
    reopened.poll();
    assert!(reopened.status().playing);
    assert_eq!(
        reopened.status().position,
        view.tick_at(view.frame_at(cue) + 4_000)
    );
    assert_eq!(
        reopened.studio.launcher_state(audio).source,
        LauncherSource::Clip(3)
    );
    assert_eq!(
        reopened.studio.launcher_state(notes).source,
        LauncherSource::Clip(3)
    );
    assert!(reopened.studio.remove_tracks(&[audio, notes]).changed);
    assert!(reopened.studio.project().launcher_slots().is_empty());
    assert!(reopened.studio.undo().changed);
    assert_eq!(reopened.studio.project().launcher_slots(), &slots);
}

#[test]
fn launcher_notes_trigger_project_samples_after_reopening_and_export_the_arrangement() {
    use purloom_app::LauncherSource;
    use purloom_core::{required_reader, LauncherSlot, PPQ};
    use purloom_engine::drum_kit;

    let mut song = legacy_song("studio-sampled-launcher");
    let files = vec![
        tone(&song.path("sample.wav"), 1_024, RATE, 9),
        tone(&song.path("launcher.wav"), 2_048, RATE, 14),
    ];
    assert_eq!(
        song.studio.request(Request::Import { files }),
        Applied::default()
    );
    song.idle();
    let project = song.studio.project();
    let [sample_track, audio_track] = project.tracks() else {
        panic!("expected two imported tracks");
    };
    let sample = *project.clips_on_track(sample_track.id).next().unwrap();
    let audio = *project.clips_on_track(audio_track.id).next().unwrap();
    let bar = 4 * PPQ;
    let entry = Tick(bar + PPQ / 8);
    edit(
        &mut song.studio,
        Command::MoveClip {
            id: sample.id,
            track: sample.track,
            start: Tick(2 * bar),
        },
    );
    let notes = track(&mut song.studio, "Sampled notes");
    let kit = edit(
        &mut song.studio,
        Command::AddSuiteDevice {
            track: notes,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: 1,
            params: Default::default(),
            inner: drum_kit(sample.asset, sample.asset).unwrap(),
        },
    );
    let rack = DeviceId(kit.changes.created[0]);
    assert_eq!(required_reader(song.studio.project()), 3);
    let notes_clip = edit(
        &mut song.studio,
        Command::AddNoteClip {
            track: notes,
            start: entry,
            length: Tick(PPQ),
        },
    );
    let clip = ClipId(notes_clip.changes.created[0]);
    edit(
        &mut song.studio,
        Command::AddNotes {
            clip,
            notes: vec![NewNote {
                key: 36,
                velocity: 127,
                start: Tick::ZERO,
                length: Tick(PPQ / 8),
            }],
        },
    );
    let note_slot = LauncherSlot {
        track: notes,
        scene: 0,
    };
    let audio_slot = LauncherSlot {
        track: audio.track,
        scene: 1,
    };
    edit(
        &mut song.studio,
        Command::Batch(vec![
            Command::CopyToLauncher {
                clip,
                slot: note_slot,
            },
            Command::CopyToLauncher {
                clip: audio.id,
                slot: audio_slot,
            },
            Command::RemoveClip { id: audio.id },
        ]),
    );
    save(&mut song);
    let folder = song.studio.folder().unwrap();
    let text = std::fs::read_to_string(purloom_app::lifecycle::project_file(folder)).unwrap();
    assert!(text.contains("\"version\": 4,\n  \"min_reader\": 4,"));
    let mut reopened = Session::open(folder, "studio-sampled-launcher-reopened", RATE, None);
    assert_eq!(reopened.studio.project(), song.studio.project());
    let view = reopened.studio.project().tempo_map().at_rate(RATE).unwrap();
    let at_bar = view.frame_at(Tick(bar)) as usize;
    let at_note = view.frame_at(entry) as usize;
    reopened.settle();

    let device = reopened.device();
    let source = |song: &Session| song.studio.launcher_state(notes).source;
    assert_eq!(source(&reopened), LauncherSource::Arranger);
    assert_eq!(reopened.studio.launch_clip(note_slot), Applied::default());
    let launched = device.render(2_048);
    assert_eq!(source(&reopened), LauncherSource::Clip(0));

    let path = reopened.path("arrangement.wav");
    let wav = exported(&mut reopened, path);
    let expected = &wav[(at_note + 512) * 2..(at_note + 1_024) * 2];
    assert!(playback_sim::silent(&wav[..at_note * 2]));
    assert!(!playback_sim::silent(expected));
    assert_eq!(&launched[512 * 2..1_024 * 2], expected);

    assert_eq!(reopened.studio.stop_launcher(notes), Applied::default());
    device.render(at_bar - 2_048);
    assert!(playback_sim::silent(&device.render(512)));
    assert_eq!(source(&reopened), LauncherSource::Stopped);
    assert_eq!(
        reopened.studio.return_to_arranger(notes),
        Applied::default()
    );
    let until_note = at_note - at_bar - 512;
    let resumed = device.render(until_note + 1_024);
    assert_eq!(source(&reopened), LauncherSource::Arranger);
    assert_eq!(&resumed[(until_note + 512) * 2..], expected);

    assert_eq!(
        reopened.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    device.render(512);
    reopened.studio.set_play_start(0.0);
    assert_eq!(reopened.studio.launch_clip(audio_slot), Applied::default());
    assert!(!playback_sim::silent(&device.render(1_024)));
    assert_eq!(
        reopened.studio.launcher_state(audio.track).source,
        LauncherSource::Clip(1)
    );

    let path = reopened.path("kit.purloom-suite");
    assert_eq!(
        reopened.studio.save_suite(rack, path.clone()),
        Applied::default()
    );
    reopened.until("the suite save finishes", |studio| {
        studio.jobs().suite_files == 0
    });
    assert!(reopened.events().iter().any(|event| matches!(
        event,
        StudioEvent::SuiteSaveFinished { source, result: Err(error), .. }
            if *source == rack && error.contains("project asset bindings")
    )));
    assert!(!path.exists());
}
