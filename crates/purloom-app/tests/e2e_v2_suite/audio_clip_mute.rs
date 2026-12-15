use crate::harness::{write_test_wav, SilentE2eApp, TempDir};
use std::fs::File;
use std::time::{Duration, Instant};

use purloom_app::{
    lifecycle::{create_project, project_file},
    ExportRequest,
};
use purloom_audio_io::{import_wav_into, Dither, OutputFormat, WavReader};
use purloom_core::{AssetId, ClipId, ClipMixProps, Command, Tempo, TempoMap, Tick, PPQ};
use purloom_engine::{ExportRange, ExportRate};
use purloom_features::{device_dock::ID_CLIP_DOCK_MUTE, V2Action};

const RATE: u32 = 48_000;
const FIRST_CLIP_SAMPLES: usize = RATE as usize;
const GAIN_DB: f32 = -7.0;
const FINE_PITCH: f32 = 0.37;
const LOOP_TICKS: Tick = Tick(PPQ / 2);

fn audio_pair(dir: &TempDir) -> (SilentE2eApp, ClipId, ClipId) {
    let folder = dir.child("song");
    let mut project = create_project(&folder).unwrap();
    project
        .apply(Command::SetTempoMap {
            tempo_map: TempoMap::new(Tempo::from_bpm(120).unwrap(), &[]).unwrap(),
        })
        .unwrap();
    project
        .apply(Command::AddTrack {
            name: "Mute probe".into(),
        })
        .unwrap();
    let track = project.tracks()[0].id;
    let [tested, adjacent] =
        [("tested.wav", 331.0, 0), ("adjacent.wav", 587.0, PPQ)].map(|(name, hz, start)| {
            let source = dir.child(name);
            write_test_wav(&source, hz, 0.5, 0.5);
            let wav = import_wav_into(&folder, &source, &project).unwrap();
            assert_eq!(wav.frames, i64::from(RATE) / 2);
            let asset = AssetId(project.next_id());
            project.apply(wav.add_asset()).unwrap();
            let clip = ClipId(project.next_id());
            project
                .apply(Command::AddClip {
                    track,
                    asset,
                    start: Tick(start),
                    source_offset: 0,
                    source_frames: wav.frames,
                })
                .unwrap();
            clip
        });
    project
        .apply(Command::SetClipMixProps {
            clip: tested,
            props: Some(ClipMixProps {
                gain_db: GAIN_DB,
                loop_enabled: true,
                loop_length_ticks: Some(LOOP_TICKS),
                pitch_semitones: FINE_PITCH,
                ..Default::default()
            }),
        })
        .unwrap();
    project.save_atomic(project_file(&folder)).unwrap();

    let mut app = SilentE2eApp::open_folder(&folder).unwrap();
    open_clip(&mut app, tested);
    (app, tested, adjacent)
}

fn open_clip(app: &mut SilentE2eApp, clip: ClipId) {
    app.dispatch(&[V2Action::OpenClipInDock(clip.0)]);
    app.tick_dt(0.15);
    assert_eq!(app.vm().selected_clip_id, clip.0);
}

fn clip_is_muted(app: &SilentE2eApp, clip: ClipId) -> bool {
    app.vm()
        .clips
        .iter()
        .find(|item| item.id == clip.0)
        .unwrap()
        .muted
}

fn assert_intact(app: &SilentE2eApp, tested: ClipId, adjacent: ClipId) {
    let project = app.studio().project();
    let a = &project.clips()[&tested];
    let b = &project.clips()[&adjacent];
    assert_eq!(
        (a.track, a.start, a.source_frames),
        (b.track, Tick(0), i64::from(RATE) / 2)
    );
    assert_eq!((b.start, b.source_frames), (Tick(PPQ), i64::from(RATE) / 2));
    assert_ne!(a.asset, b.asset);
    assert!(!project.track(a.track).unwrap().mix.mute);
    let mix = app.studio().clip_mix_props(tested);
    assert_eq!(mix.gain_db, GAIN_DB);
    assert!(mix.loop_enabled);
    assert_eq!(mix.loop_length_ticks, Some(LOOP_TICKS));
    assert_eq!(mix.pitch_semitones, FINE_PITCH);
}

fn render_wav(app: &mut SilentE2eApp, dir: &TempDir, name: &str) -> Vec<f32> {
    let output = dir.child(name);
    let studio = app.studio_mut();
    let started = studio.start_export(ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        range: ExportRange::Ticks(Tick(0)..Tick(2 * PPQ)),
    });
    assert!(started.message.is_none(), "{started:?}");
    let begin = Instant::now();
    while studio.export_progress().is_some() {
        assert!(
            begin.elapsed() < Duration::from_secs(8),
            "{name} export timed out"
        );
        studio.poll(begin.elapsed().as_secs_f64());
        std::thread::yield_now();
    }

    let mut wav = WavReader::new(File::open(&output).unwrap()).unwrap();
    assert_eq!((wav.spec().sample_rate, wav.spec().channels), (RATE, 2));
    let mut pcm = Vec::new();
    let mut block = [0.0; 2048];
    loop {
        let count = wav.read_frames(&mut block).unwrap();
        if count == 0 {
            break;
        }
        pcm.extend_from_slice(&block[..count * 2]);
    }
    assert_eq!(pcm.len(), 2 * FIRST_CLIP_SAMPLES);
    assert!(pcm.iter().all(|x| x.is_finite()));
    pcm
}

fn peak(pcm: &[f32]) -> f32 {
    pcm.iter().map(|x| x.abs()).fold(0.0, f32::max)
}

fn assert_same_pcm(expected: &[f32], actual: &[f32]) {
    assert_eq!(expected.len(), actual.len());
    let delta = expected
        .iter()
        .zip(actual)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(delta < 1e-6, "PCM changed; max difference {delta}");
}

fn assert_muted_pcm(original: &[f32], muted: &[f32]) {
    let (target, neighbor) = muted.split_at(FIRST_CLIP_SAMPLES);
    assert!(
        peak(target) < 1e-7,
        "the clicked clip still renders: peak {}",
        peak(target)
    );
    assert_same_pcm(&original[FIRST_CLIP_SAMPLES..], neighbor);
}

#[test]
fn audio_clip_dock_mute_preserves_its_neighbor_settings_and_saved_undoable_audio() {
    let dir = TempDir::new("audio-clip-mute");
    let (mut app, tested, adjacent) = audio_pair(&dir);
    assert_intact(&app, tested, adjacent);
    assert!(!clip_is_muted(&app, tested));
    let undo_before = app.studio().history().undo_len();
    let original = render_wav(&mut app, &dir, "original.wav");
    assert!(peak(&original[..FIRST_CLIP_SAMPLES / 2]) > 0.05);
    assert!(peak(&original[FIRST_CLIP_SAMPLES / 2..FIRST_CLIP_SAMPLES]) > 0.05);
    assert!(peak(&original[FIRST_CLIP_SAMPLES..]) > 0.05);

    app.click_widget(ID_CLIP_DOCK_MUTE);
    app.tick();
    let muted = render_wav(&mut app, &dir, "muted.wav");
    assert_muted_pcm(&original, &muted);
    assert!(clip_is_muted(&app, tested));
    assert!(!clip_is_muted(&app, adjacent));
    assert_intact(&app, tested, adjacent);
    assert_eq!(app.studio().history().undo_len(), undo_before + 1);

    open_clip(&mut app, adjacent);
    assert!(!clip_is_muted(&app, adjacent));
    open_clip(&mut app, tested);
    assert!(clip_is_muted(&app, tested));

    app.dispatch(&[V2Action::Undo]);
    assert!(!clip_is_muted(&app, tested));
    assert_same_pcm(&original, &render_wav(&mut app, &dir, "undo.wav"));
    app.dispatch(&[V2Action::Redo]);
    assert!(clip_is_muted(&app, tested));
    assert_muted_pcm(&original, &render_wav(&mut app, &dir, "redo.wav"));
    assert_intact(&app, tested, adjacent);

    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(Duration::from_secs(5), |app| {
        !app.vm().is_dirty && !app.studio().jobs().saving
    }));
    drop(app);
    let mut reopened = SilentE2eApp::open_folder(&dir.child("song")).unwrap();
    open_clip(&mut reopened, tested);
    assert!(clip_is_muted(&reopened, tested));
    assert!(!clip_is_muted(&reopened, adjacent));
    assert_intact(&reopened, tested, adjacent);
    assert_muted_pcm(&original, &render_wav(&mut reopened, &dir, "reopened.wav"));

    reopened.click_widget(ID_CLIP_DOCK_MUTE);
    reopened.tick();
    assert!(!clip_is_muted(&reopened, tested));
    assert_intact(&reopened, tested, adjacent);
    assert_same_pcm(&original, &render_wav(&mut reopened, &dir, "unmuted.wav"));
}
