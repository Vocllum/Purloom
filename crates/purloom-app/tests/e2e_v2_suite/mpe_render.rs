use crate::harness::{SilentE2eApp, TempDir};
use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

use purloom_app::{
    lifecycle::create_project,
    studio::{Studio, StudioEvent},
    ExportRequest,
};
use purloom_audio_io::{Dither, OutputFormat, WavReader};
use purloom_core::{Command, NoteId, Tempo, TempoMap, Tick, TrackId, PPQ};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{footer, piano_roll, ExprLaneKind, TrackKindVm, V2Action};
use purloom_gfx::Point;
use purloom_ui_core::{Modifiers, Sense};

const RATE: u32 = 48_000;
const LEN: i64 = 4 * PPQ;
const CENTS: f32 = 700.0;

fn wav_window(studio: &mut Studio, path: &Path) -> Vec<f32> {
    let result = studio.start_export(ExportRequest {
        output: path.to_owned(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        range: ExportRange::Ticks(Tick(0)..Tick(LEN)),
    });
    assert!(result.message.is_none(), "{result:?}");
    let start = Instant::now();
    while studio.export_progress().is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "WAV export did not finish"
        );
        studio.poll(start.elapsed().as_secs_f64());
        std::thread::yield_now();
    }
    let events = studio.take_events();
    let report = events
        .iter()
        .find_map(|event| match event {
            StudioEvent::ExportFinished(report) if report.path == path => Some(report),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no completed WAV: {events:?}"));
    assert_eq!((report.audible_errors, report.sanitized), (0, 0));
    let mut wav = WavReader::new(File::open(path).unwrap()).unwrap();
    assert_eq!((wav.spec().sample_rate, wav.spec().channels), (RATE, 2));
    let mut mono = Vec::new();
    let mut block = [0.0; 2048];
    loop {
        let frames = wav.read_frames(&mut block).unwrap();
        if frames == 0 {
            break;
        }
        mono.extend(block[..frames * 2].chunks_exact(2).map(|pair| pair[0]));
    }
    mono[RATE as usize * 3 / 5..RATE as usize * 11 / 10].to_vec()
}

fn power(samples: &[f32], hz: f64) -> f64 {
    let n = samples.len() as f64;
    let (re, im) = samples
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (i, &sample)| {
            let i = i as f64;
            let phase = std::f64::consts::TAU * i;
            let v = f64::from(sample) * (0.5 - 0.5 * (phase / n).cos());
            let (sin, cos) = (phase * hz / f64::from(RATE)).sin_cos();
            (re + v * cos, im + v * sin)
        });
    16.0 * (re * re + im * im) / (n * n)
}

fn chord(folder: &Path) -> (SilentE2eApp, NoteId, NoteId) {
    create_project(folder).unwrap();
    let mut app = SilentE2eApp::open_folder(folder).unwrap();
    assert!(app
        .studio_mut()
        .commit(Command::SetTempoMap {
            tempo_map: TempoMap::new(Tempo::from_bpm(120).unwrap(), &[]).unwrap(),
        })
        .message
        .is_none());
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("MPE probe".into()),
    }]);
    let track = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "MPE probe")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::AddDevice {
        track_id: track,
        kind: "purloom.basic-synth".into(),
    }]);
    assert_eq!(
        app.studio()
            .project()
            .track(TrackId(track))
            .unwrap()
            .devices
            .len(),
        1
    );
    let clip = app
        .studio_mut()
        .commit(Command::AddNoteClip {
            track: TrackId(track),
            start: Tick(0),
            length: Tick(LEN),
        })
        .changes
        .created[0];
    app.dispatch(&[
        V2Action::SelectTrack(track),
        V2Action::SelectClip(clip),
        V2Action::AddNote {
            clip_id: clip,
            start_tick: 0,
            length_ticks: LEN,
            key: 69,
            velocity: 85,
        },
        V2Action::AddNote {
            clip_id: clip,
            start_tick: PPQ / 2,
            length_ticks: LEN - PPQ / 2,
            key: 59,
            velocity: 85,
        },
    ]);
    app.click_widget(footer::ID_VIEW_EDIT);
    let lane = piano_roll::EXPR_LANES
        .iter()
        .position(|x| *x == ExprLaneKind::Pitch)
        .unwrap();
    app.click_widget(piano_roll::ID_PR_EXPR_BASE.child(lane as u64));
    app.tick();
    assert_eq!(app.vm().expr_lane, ExprLaneKind::Pitch);
    let id = |app: &SilentE2eApp, pitch| {
        NoteId(
            app.vm()
                .midi_notes
                .iter()
                .find(|n| n.pitch == pitch)
                .unwrap()
                .id,
        )
    };
    let (voice, other) = (id(&app, 69), id(&app, 59));
    (app, voice, other)
}

fn bend(app: &mut SilentE2eApp, voice: NoteId) {
    let stem = piano_roll::ID_PR_EXPR_STEM_BASE.child(voice.0);
    let from = app.require_hit(stem).center();
    assert_eq!(app.hit_stack().hit(from, Sense::DRAG).unwrap().id, stem);
    let plot = app.require_hit(piano_roll::ID_PR_EXPR_PLOT);
    let to = Point::new(
        from.x,
        piano_roll::expr_norm_to_y(plot, 0.5 + CENTS / (2.0 * piano_roll::EXPR_PITCH_MAX_CENTS)),
    );
    let out = app.drag_from_to(from, to, Modifiers::default());
    assert!(out.frame.actions.iter().any(|act| matches!(
        act,
        V2Action::SetNoteExpression { note_id, lane: ExprLaneKind::Pitch, .. } if *note_id == voice.0
    )));
}

#[test]
fn piano_roll_pitch_bend_changes_only_its_voice_in_export_after_save_and_undo() {
    let dir = TempDir::new("mpe_pitch_wav");
    let folder = dir.child("song");
    let (mut app, voice, other) = chord(&folder);
    let original = app.studio().note_expression(voice);
    let neighbor = app.studio().note_expression(other);
    let dry = wav_window(app.studio_mut(), &dir.child("unbent.wav"));

    bend(&mut app, voice);
    let edited = app.studio().note_expression(voice);
    assert_eq!(edited.pitch_envelope.len(), 2);
    assert!(
        edited
            .pitch_envelope
            .iter()
            .all(|p| (p.value - CENTS).abs() < 0.1),
        "{edited:?}"
    );
    assert_eq!(app.studio().note_expression(other), neighbor);

    let bent = wav_window(app.studio_mut(), &dir.child("bent.wav"));
    let moved_hz = 440.0 * 2.0_f64.powf(f64::from(CENTS) / 1200.0);
    let neighbor_hz = 440.0 * 2.0_f64.powf(-10.0 / 12.0);
    let (dry_note, dry_neighbor) = (power(&dry, 440.0), power(&dry, neighbor_hz));
    let (bent_note, bent_neighbor) = (power(&bent, moved_hz), power(&bent, neighbor_hz));
    assert!(
        dry_note > 1e-5 && dry_neighbor > 1e-5,
        "{dry_note:.6} {dry_neighbor:.6}"
    );
    assert!(
        power(&dry, moved_hz) < dry_note / 100.0
            && bent_note > dry_note / 10.0
            && power(&bent, 440.0) < bent_note / 100.0,
        "440 Hz did not move to {moved_hz:.2} Hz"
    );
    assert!(
        (bent_neighbor / dry_neighbor - 1.0).abs() < 0.1,
        "neighbor changed: {dry_neighbor:.6} → {bent_neighbor:.6}"
    );

    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(Duration::from_secs(5), |a| !a.vm().is_dirty
        && !a.studio().jobs().saving));
    let mut reopened = SilentE2eApp::open_folder(&folder).unwrap();
    assert_eq!(reopened.studio().note_expression(voice), edited);
    assert_eq!(reopened.studio().note_expression(other), neighbor);
    let reopened_wav = wav_window(reopened.studio_mut(), &dir.child("reopened.wav"));
    assert!(reopened_wav
        .iter()
        .zip(&bent)
        .all(|(a, b)| (a - b).abs() < 1e-5));

    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().note_expression(voice), original);
    assert_eq!(app.studio().note_expression(other), neighbor);
    let undone = wav_window(app.studio_mut(), &dir.child("undone.wav"));
    assert!(undone.iter().zip(&dry).all(|(a, b)| (a - b).abs() < 1e-5));
}
