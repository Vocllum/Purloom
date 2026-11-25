mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod studio_exec_support;

use std::fs::{self, File};
use std::path::PathBuf;

use purloom_app::lifecycle::Choice;
use purloom_app::studio::{DeviceAssetImport, Request, Services, Studio, StudioEvent};
use purloom_app::{AppAction, Applied, ExportRequest, PyramidState};
use purloom_audio_io::{encode_wav, Dither, OutputFormat, WavReader};
use purloom_core::{
    Addr, AssetId, AssetStatus, ClipId, Command, DeviceId, ModuleKind, NewNote, ParamKey, Tick,
    TrackId, SUITE_KIND,
};
use purloom_engine::{factory_def, ExportRange, ExportRate};
use purloom_ui::views::ControlPhase;

use lifecycle_support::{names, Temp};
use studio_e2e_support::{gestures::ctx, Session};
use studio_exec_support::{notices, project_in, Rig};

const RATE: u32 = 48_000;
const NOTE_FRAME: usize = 12_000;
const HIT: [f32; 4] = [0.25, 0.5, -0.5, 0.125];

fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

fn edit(studio: &mut Studio, command: Command) -> Applied {
    let applied = studio.commit(command);
    assert!(applied.changed && applied.message.is_none(), "{applied:?}");
    applied
}

fn kit(studio: &mut Studio) -> (TrackId, DeviceId, DeviceId) {
    let track = TrackId(
        edit(
            studio,
            Command::AddTrack {
                name: "Drums".into(),
            },
        )
        .changes
        .created[0],
    );
    let def = factory_def("purloom.drum-kit", 1).unwrap().unwrap();
    let command = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    };
    let rack = DeviceId(edit(studio, command).changes.created[0]);
    let kit = studio
        .project()
        .device(rack)
        .unwrap()
        .inner
        .as_ref()
        .unwrap();
    let kick = kit.nodes[0].inner.as_ref().unwrap().nodes[0].id;
    (track, rack, kick)
}

fn select(studio: &mut Studio, device: DeviceId) -> DeviceAssetImport {
    studio
        .begin_device_asset_import(studio.generation(), device, key("sample"))
        .unwrap()
}

fn wav(path: PathBuf, samples: &[f32]) -> PathBuf {
    fs::write(
        &path,
        encode_wav(samples, 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    path
}

fn bound(studio: &Studio, device: DeviceId) -> Option<AssetId> {
    studio
        .project()
        .device(device)
        .unwrap()
        .assets
        .get(&key("sample"))
        .copied()
}

fn binding(studio: &mut Studio, device: DeviceId, asset: Option<AssetId>) {
    edit(
        studio,
        Command::SetDeviceAsset {
            id: device,
            slot: key("sample"),
            asset,
        },
    );
}

fn hit_at_note(samples: &[f32]) {
    let expected: Vec<_> = HIT.into_iter().flat_map(|sample| [sample; 2]).collect();
    assert_eq!(&samples[NOTE_FRAME * 2 - 2..NOTE_FRAME * 2], &[0.0; 2]);
    assert_eq!(
        &samples[NOTE_FRAME * 2..NOTE_FRAME * 2 + expected.len()],
        expected
    );
}

#[test]
fn an_external_wav_on_a_real_kit_pad_is_playable_exportable_and_persistent() {
    let mut song = Session::new("studio-pad-import", RATE);
    let folder = song.path("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    let (track, rack, pad) = kit(&mut song.studio);
    let clip = Command::AddNoteClip {
        track,
        start: Tick(480),
        length: Tick(96),
    };
    let clip = ClipId(edit(&mut song.studio, clip).changes.created[0]);
    let notes = vec![NewNote {
        key: 36,
        velocity: 127,
        start: Tick::ZERO,
        length: Tick(48),
    }];
    edit(&mut song.studio, Command::AddNotes { clip, notes });
    song.settle();

    let path = wav(song.path("kick.wav"), &HIT);
    let before = song.studio.history().undo_len();
    let selection = select(&mut song.studio, pad);
    assert_eq!(
        song.studio.import_device_asset(selection, path.clone()),
        Applied::default()
    );
    song.idle();
    let asset = bound(&song.studio, pad).unwrap();
    assert_eq!(song.studio.history().undo_len(), before + 1);
    assert_eq!(song.studio.project().tracks().len(), 1);
    assert!(song.studio.project().clips().is_empty());
    assert_eq!(song.studio.project().assets().len(), 1);
    assert_eq!(song.studio.statuses()[&asset], AssetStatus::Ok);
    assert!(matches!(
        song.studio.waveform_state(asset),
        Some(PyramidState::Ready(_))
    ));
    assert!(song.events().contains(&StudioEvent::ImportFinished {
        added: 1,
        skipped: 0
    }));

    assert!(song.studio.undo().changed);
    assert!(song.studio.project().assets().is_empty());
    assert_eq!(bound(&song.studio, pad), None);
    assert!(song.studio.redo().changed);
    assert_eq!(bound(&song.studio, pad), Some(asset));
    assert_eq!(song.studio.project().assets().len(), 1);

    let generation = song.studio.generation();
    assert_eq!(
        song.studio.import_project_audio(generation, vec![path]),
        Applied::default()
    );
    song.idle();
    assert_eq!(song.studio.history().undo_len(), before + 1);
    assert_eq!(
        song.studio
            .project()
            .assets()
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [asset]
    );
    assert!(song.events().contains(&StudioEvent::ImportFinished {
        added: 1,
        skipped: 0
    }));

    song.settle();
    assert_eq!(
        song.studio.perform(AppAction::PlayStop, ctx()),
        Applied::default()
    );
    let heard = song.device().render(NOTE_FRAME + 64);
    hit_at_note(&heard);
    song.studio.perform(AppAction::PlayStop, ctx());

    let output = song.path("render.wav");
    let request = ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Current,
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Arrangement,
    };
    assert_eq!(song.studio.start_export(request), Applied::default());
    song.until("the pad is exported", |studio| {
        studio.jobs().export.is_none()
    });
    assert!(song.events().iter().any(|event| matches!(event,
        StudioEvent::ExportFinished(summary) if summary.audible_errors == 0
    )));
    let mut reader = WavReader::new(File::open(output).unwrap()).unwrap();
    assert_eq!(reader.spec().channels, 2);
    let mut samples = Vec::new();
    let mut block = [0.0; 1024];
    loop {
        let frames = reader.read_frames(&mut block).unwrap();
        if frames == 0 {
            break;
        }
        samples.extend_from_slice(&block[..frames * 2]);
    }
    hit_at_note(&samples);

    let suite = song.path("kit.purloom-suite");
    assert_eq!(
        song.studio.save_suite(rack, suite.clone()),
        Applied::default()
    );
    song.until("standalone suite save settles", |studio| {
        studio.jobs().suite_files == 0
    });
    assert!(song.events().iter().any(|event| matches!(event,
        StudioEvent::SuiteSaveFinished { result: Err(text), .. } if text.contains("project asset bindings")
    )));
    assert!(!suite.exists());

    song.studio.request(Request::Save);
    song.idle();
    let reopened = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert_eq!(reopened.project(), song.studio.project());
    assert_eq!(bound(&reopened, pad), Some(asset));
    assert_eq!(reopened.statuses()[&asset], AssetStatus::Ok);
}

#[test]
fn project_audio_undo_reuse_and_name_collisions_use_live_asset_ids() {
    let temp = Temp::new("studio-project-audio");
    let mut rig = Rig::open(&project_in(&temp, "song"));
    let (_, _, pad) = kit(&mut rig.studio);
    let first = wav(temp.join("kick.wav"), &HIT);
    fs::create_dir(temp.join("other")).unwrap();
    let second = wav(temp.join("other/kick.wav"), &[-0.25]);
    let generation = rig.studio.generation();
    let first_id = AssetId(rig.studio.project().next_id());
    let before = rig.studio.history().undo_len();
    assert_eq!(
        rig.studio
            .import_project_audio(generation, vec![first.clone(), first.clone(), second]),
        Applied::default()
    );
    rig.idle();
    let project = rig.studio.project();
    assert_eq!(
        project
            .assets()
            .values()
            .map(|asset| asset.rel_path.as_str())
            .collect::<Vec<_>>(),
        ["media/kick.wav", "media/kick-2.wav"]
    );
    assert_eq!(project.tracks().len(), 1);
    assert!(project.clips().is_empty());
    assert_eq!(rig.studio.history().undo_len(), before + 1);
    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().assets().is_empty());
    assert!(rig.studio.redo().changed);

    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, first);
    rig.idle();
    assert_eq!(bound(&rig.studio, pad), Some(first_id));
    assert_eq!(rig.studio.project().assets().len(), 2);
    assert_eq!(rig.studio.history().undo_len(), before + 2);
    assert!(rig.studio.undo().changed);
    assert_eq!(bound(&rig.studio, pad), None);
    assert_eq!(rig.studio.project().assets().len(), 2);
}

#[test]
fn a_pad_import_waits_for_the_parameter_gesture_and_keeps_its_own_undo_step() {
    let temp = Temp::new("studio-pad-import-gesture");
    let mut rig = Rig::open(&project_in(&temp, "song"));
    let (_, _, pad) = kit(&mut rig.studio);
    let original = rig.studio.project().device(pad).unwrap().params.clone();
    let undo = rig.studio.history().undo_len();
    let gain = Addr {
        device: pad,
        key: key("gain"),
    };
    let (initial, value) = (0.5, 0.25);
    assert_eq!(rig.studio.device_param_value(&gain), Some(initial));
    let file = wav(temp.join("hit.wav"), &HIT);
    let choice = select(&mut rig.studio, pad);
    assert_eq!(
        rig.studio
            .edit_device_param(gain.clone(), ControlPhase::Begin, initial),
        Applied::default()
    );
    let preview = rig
        .studio
        .edit_device_param(gain.clone(), ControlPhase::Update, value);
    assert!(preview.changed, "{preview:?}");
    assert_eq!(
        rig.studio.import_device_asset(choice, file),
        Applied::default()
    );
    rig.delivered(1);
    assert_eq!(rig.studio.jobs().importing, 1);
    assert!(rig.studio.take_events().is_empty());
    assert!(rig.studio.project().assets().is_empty());
    assert_eq!(bound(&rig.studio, pad), None);

    assert_eq!(
        rig.studio
            .edit_device_param(gain.clone(), ControlPhase::End, value),
        Applied::default()
    );
    assert_eq!(rig.studio.history().undo_len(), undo + 1);
    rig.idle();
    let asset = bound(&rig.studio, pad).unwrap();
    assert_eq!(rig.studio.history().undo_len(), undo + 2);
    assert_eq!(
        rig.studio.take_events(),
        [StudioEvent::ImportFinished {
            added: 1,
            skipped: 0
        }]
    );

    assert!(rig.studio.undo().changed);
    assert!(rig.studio.project().assets().is_empty());
    assert_eq!(bound(&rig.studio, pad), None);
    assert_eq!(rig.studio.device_param_value(&gain), Some(value));
    assert!(rig.studio.undo().changed);
    assert_eq!(rig.studio.project().device(pad).unwrap().params, original);
    assert!(rig.studio.redo().changed);
    assert!(rig.studio.redo().changed);
    assert_eq!(bound(&rig.studio, pad), Some(asset));
    assert_eq!(rig.studio.device_param_value(&gain), Some(value));
}

fn unchanged_after_import(rig: &mut Rig, why: &str) {
    let before = rig.studio.project().snapshot();
    let edits = rig.studio.edits();
    let undo = rig.studio.history().undo_len();
    let redo = rig.studio.history().redo_len();
    rig.idle();
    let events = rig.studio.take_events();
    assert!(
        events.contains(&StudioEvent::ImportFinished {
            added: 0,
            skipped: 1
        }),
        "{events:?}"
    );
    assert!(
        notices(&events).iter().any(|text| text.contains(why)),
        "{events:?}"
    );
    assert_eq!(rig.studio.project(), &before);
    assert_eq!(rig.studio.edits(), edits);
    assert_eq!(
        (
            rig.studio.history().undo_len(),
            rig.studio.history().redo_len()
        ),
        (undo, redo)
    );
}

#[test]
fn invalid_wav_targets_and_a_failed_binding_leave_the_transaction_untouched() {
    let temp = Temp::new("studio-pad-import-errors");
    let mut rig = Rig::open(&project_in(&temp, "song"));
    let (track, rack, pad) = kit(&mut rig.studio);
    let generation = rig.studio.generation();
    for (id, slot) in [(pad, "gain"), (rack, "sample"), (DeviceId(999), "sample")] {
        assert!(rig
            .studio
            .begin_device_asset_import(generation, id, key(slot))
            .is_err());
    }
    assert_eq!(rig.studio.jobs().importing, 0);

    let bad = temp.join("bad.wav");
    fs::write(&bad, b"bad WAV").unwrap();
    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, bad);
    unchanged_after_import(&mut rig, "bad.wav");

    let good = wav(temp.join("hit.wav"), &HIT);
    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, good.clone());
    assert!(rig.studio.remove_tracks(&[track]).changed);
    unchanged_after_import(&mut rig, "missing device");

    assert!(rig.studio.undo().changed);
    let seed = wav(temp.join("seed.wav"), &[0.125]);
    rig.studio.import_project_audio(generation, vec![seed]);
    rig.idle();
    let asset = *rig.studio.project().assets().keys().next().unwrap();
    for index in 0..16 {
        edit(
            &mut rig.studio,
            Command::SetDeviceAsset {
                id: pad,
                slot: key(&format!("other-{index}")),
                asset: Some(asset),
            },
        );
    }
    rig.studio.take_events();
    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, good);
    unchanged_after_import(&mut rig, "device asset slots");
}

#[test]
fn the_latest_selection_wins_and_intervening_binding_changes_invalidate_callbacks() {
    let temp = Temp::new("studio-pad-import-order");
    let mut rig = Rig::open(&project_in(&temp, "song"));
    let (_, _, pad) = kit(&mut rig.studio);
    let first = wav(temp.join("old.wav"), &[0.125]);
    let second = wav(temp.join("new.wav"), &HIT);
    let delayed = select(&mut rig.studio, pad);
    let obsolete = select(&mut rig.studio, pad);
    assert_eq!(
        rig.studio.import_device_asset(obsolete, first.clone()),
        Applied::default()
    );
    let latest = select(&mut rig.studio, pad);
    assert_eq!(
        rig.studio.import_device_asset(latest, second),
        Applied::default()
    );
    assert!(rig
        .studio
        .import_device_asset(delayed, first.clone())
        .message
        .is_some());
    rig.idle();
    let asset = bound(&rig.studio, pad).unwrap();
    assert_eq!(
        rig.studio.project().assets()[&asset].rel_path,
        "media/new.wav"
    );
    assert_eq!(rig.studio.project().assets().len(), 1);
    assert_eq!(rig.studio.history().undo_len(), 3);
    let events = rig.studio.take_events();
    assert!(events.contains(&StudioEvent::ImportFinished {
        added: 0,
        skipped: 1
    }));
    assert!(events.contains(&StudioEvent::ImportFinished {
        added: 1,
        skipped: 0
    }));

    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, first);
    binding(&mut rig.studio, pad, None);
    assert!(rig.studio.undo().changed);
    assert_eq!(bound(&rig.studio, pad), Some(asset));
    unchanged_after_import(&mut rig, "slot changed");
}

#[test]
fn previous_generation_callbacks_and_results_cannot_bind_reused_device_ids() {
    let temp = Temp::new("studio-pad-import-generation");
    let first = project_in(&temp, "first");
    let mut rig = Rig::open(&first);
    let (_, rack, pad) = kit(&mut rig.studio);
    let generation = rig.studio.generation();
    let file = wav(temp.join("external.wav"), &HIT);
    let choice = select(&mut rig.studio, pad);
    rig.studio.import_device_asset(choice, file.clone());
    let kit_nodes = rig
        .studio
        .project()
        .device(rack)
        .unwrap()
        .inner
        .as_ref()
        .unwrap();
    let snare = kit_nodes.nodes[1].inner.as_ref().unwrap().nodes[0].id;
    let picker = select(&mut rig.studio, snare);

    rig.studio.request(Request::New {
        folder: temp.join("second"),
    });
    assert!(rig.studio.question().is_some());
    rig.studio.answer(Choice::Discard);
    assert_eq!(kit(&mut rig.studio).2, pad);
    assert_ne!(rig.studio.generation(), generation);
    let before = rig.studio.project().snapshot();
    let refused = rig.studio.import_device_asset(picker, file.clone());
    assert!(refused.message.unwrap().contains("project changed"));
    let refused = rig.studio.import_project_audio(generation, vec![file]);
    assert!(refused.message.unwrap().contains("project changed"));
    rig.delivered(1);
    assert_eq!(rig.studio.project(), &before);
    assert_eq!(rig.studio.history().undo_len(), 2);
    assert_eq!(bound(&rig.studio, pad), None);
    assert!(rig.studio.project().assets().is_empty());
    assert!(names(&rig.studio.folder().unwrap().join("media")).is_empty());
}
