mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::fs::File;
use std::path::PathBuf;

use purloom_app::studio::{Request, Services, Studio, StudioEvent};
use purloom_app::{stored_value, AppAction, Applied, ExportRequest, PlaybackState};
use purloom_audio_io::{OutputFormat, WavReader};
use purloom_core::{
    Addr, ClipId, Command, DeviceId, End, Error, LanePoint, ModuleKind, NewNote, ParamKey, Shape,
    Target, Tick, TrackId, SUITE_KIND,
};
use purloom_devices::{Dir, Domain, ScopeCap};
use purloom_engine::{factory_def, ExportRate, ModuleRegistry};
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
    let request = ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Current,
        format: OutputFormat::Float32,
        dither: None,
    };
    song.events();
    assert_eq!(song.studio.start_export(request), Applied::default());
    song.until("the WAV is exported", |studio| {
        studio.jobs().export.is_none()
    });
    let events = song.events();
    let Some(StudioEvent::ExportFinished(summary)) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(
        (summary.rate, summary.clipped, summary.sanitized),
        (RATE, 0, 0)
    );
    assert_eq!(summary.audible_errors, 0, "{summary:?}");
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
    samples
}

fn save(song: &mut Session) {
    song.events();
    assert_eq!(song.studio.request(Request::Save), Applied::default());
    song.until("the project is saved", |studio| !studio.jobs().saving);
    assert!(song.events().contains(&StudioEvent::Saved));
    assert!(!song.studio.is_dirty());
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

    let mut song = new_song("studio-launcher");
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

    let mut song = new_song("studio-sampled-launcher");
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
