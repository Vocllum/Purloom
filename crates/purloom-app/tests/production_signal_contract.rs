#[allow(unused_imports)]
mod e2e_r2_support;

use std::collections::BTreeMap;
use std::fs;

use e2e_r2_support::{read_wav_f32, HeadlessStudio};
use purloom_app::lifecycle::project_file;
use purloom_app::studio::{BounceTarget, FreezeOptions, Request, Services, Studio, StudioEvent};
use purloom_app::ExportRequest;
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat};
use purloom_core::{
    AssetId, Command, ModuleKind, ParamKey, SendSpec, SendTap, Tick, TrackId, TrackKind, TrackMix,
};
use purloom_engine::{ExportRange, ExportRate};

const RATE: u32 = 48_000;
const LEAD_IN: usize = 4_800;
const KEEP: usize = 24_000;
const TOTAL: usize = 33_600;
const START: Tick = Tick(960);

fn marker(frame: usize) -> [f32; 2] {
    match frame {
        0..2_400 | 30_000..TOTAL => [0.75, -0.75],
        6_000..10_800 => [0.25, 0.0],
        13_200..19_200 => [0.0, -0.375],
        20_400..26_400 => [-0.125, 0.0625],
        _ => [0.0; 2],
    }
}

fn render_master(song: &mut HeadlessStudio, file: &str, frames: usize) -> Vec<f32> {
    let output = song.temp.join(file);
    let project_revision = song.studio.revision();
    let result = song.studio.start_export(ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Pcm24,
        dither: Some(Dither::None),
        range: ExportRange::Arrangement,
    });
    assert!(result.message.is_none(), "{result:?}");
    song.until(file, |s| s.export_progress().is_none());
    let events = song.events();
    let summary = events
        .iter()
        .find_map(|event| match event {
            StudioEvent::ExportFinished(summary) if summary.path == output => Some(summary),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{file}: {events:?}"));
    assert_eq!(summary.audible_errors, 0);
    assert_eq!((summary.clipped, summary.sanitized), (0, 0));
    assert_eq!(song.studio.revision(), project_revision);

    let (spec, pcm) = read_wav_f32(&output);
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.format),
        (RATE, 2, SampleFormat::Int24)
    );
    assert_eq!(spec.frames, frames as u64);
    assert_eq!(summary.frames, spec.frames);
    assert_eq!(pcm.len(), frames * 2);
    pcm
}

fn check_master(song: &mut HeadlessStudio, file: &str, start: usize, right_gain: f32) {
    let pcm = render_master(song, file, start + KEEP);
    for (i, pair) in pcm.chunks_exact(2).enumerate() {
        let [left, right] = i
            .checked_sub(start)
            .map_or([0.0; 2], |j| marker(j + LEAD_IN));
        let expected = [0.5 * left, right_gain * right];
        for channel in 0..2 {
            assert!(
                (pair[channel] - expected[channel]).abs() <= 2.0 / 8_388_608.0,
                "{file}: frame {i}, channel {channel}: got {pair:?}, expected {expected:?}"
            );
        }
    }
}

fn import_stereo(song: &mut HeadlessStudio, signal: &[f32]) -> (AssetId, TrackId) {
    song.studio.request(Request::New {
        folder: song.temp.join("song"),
    });
    song.idle();
    assert!(song.studio.is_open());

    let source = song.temp.join("stereo.wav");
    fs::write(
        &source,
        encode_wav(signal, 2, RATE, OutputFormat::Pcm24, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = song
        .studio
        .import_project_audio(song.studio.generation(), vec![source]);
    assert!(imported.message.is_none(), "{imported:?}");
    song.idle();
    assert_eq!(song.studio.project().assets().len(), 1);
    let asset = *song.studio.project().assets().keys().next().unwrap();
    let track = TrackId(
        song.commit(Command::AddTrack {
            name: "原声".into(),
        })
        .changes
        .created[0],
    );
    (asset, track)
}

#[test]
fn native_song_preserves_trim_position_and_send_tap_in_the_delivered_pcm() {
    let mut song = HeadlessStudio::new("delivery-signal", RATE);
    let folder = song.temp.join("song");
    let source = song.temp.join("stereo.wav");
    let signal: Vec<_> = (0..TOTAL).flat_map(marker).collect();
    let (asset, track) = import_stereo(&mut song, &signal);
    let bus = TrackId(
        song.studio
            .add_track_with_kind("右侧返回".into(), TrackKind::Return, None)
            .changes
            .created[0],
    );
    let id = song
        .studio
        .create_audio_clip(track, asset, Tick(0), 0, TOTAL as i64)
        .unwrap();
    song.commit(Command::TrimClip {
        id,
        start: Tick(0),
        source_offset: LEAD_IN as i64,
        source_frames: KEEP as i64,
    });
    song.commit(Command::MoveClip {
        id,
        track,
        start: START,
    });
    for (id, pan) in [(track, 0.0), (bus, 1.0)] {
        song.commit(Command::SetTrackMix {
            id,
            mix: TrackMix {
                gain: 0.5,
                pan,
                ..Default::default()
            },
        });
    }
    let start = song
        .studio
        .project()
        .tempo_map()
        .at_rate(RATE)
        .unwrap()
        .frame_at(START) as usize;
    assert!(start > 0);
    check_master(&mut song, "dry.wav", start, 0.5);
    let send = SendSpec {
        target: bus,
        gain: 0.5,
        tap: SendTap::PreFader,
        enabled: true,
    };
    assert!(song.studio.set_track_sends(track, vec![send]).changed);
    song.studio.request(Request::Save);
    song.idle();
    assert!(!song.studio.is_dirty());
    assert!(project_file(&folder).is_file());

    fs::rename(source, song.temp.join("offline.wav")).unwrap();
    song.studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    let clip = &song.studio.project().clips()[&id];
    assert_eq!((clip.asset, clip.track, clip.start), (asset, track, START));
    assert_eq!(
        (clip.source_offset, clip.source_frames),
        (LEAD_IN as i64, KEEP as i64)
    );
    assert_eq!(song.studio.project().track(track).unwrap().sends, [send]);
    check_master(&mut song, "pre.wav", start, 0.5 + 0.5 * 0.5);
    assert!(!song.studio.is_dirty());

    assert!(
        song.studio
            .set_track_sends(
                track,
                vec![SendSpec {
                    tap: SendTap::PostFader,
                    ..send
                }]
            )
            .changed
    );
    check_master(&mut song, "post.wav", start, 0.5 + 0.5 * 0.5 * 0.5);
}

#[derive(Clone, Copy)]
enum PrintEdit {
    NewTrack,
    Replace,
    Consolidate,
}

fn check_audio_print(tag: &str, edit: PrintEdit) {
    let mut song = HeadlessStudio::new(tag, RATE);
    let signal: Vec<_> = (LEAD_IN..LEAD_IN + KEEP).flat_map(marker).collect();
    let (asset, track) = import_stereo(&mut song, &signal);
    let first = song
        .studio
        .create_audio_clip(track, asset, Tick(0), 0, 7_500)
        .unwrap();
    let second = song
        .studio
        .create_audio_clip(track, asset, Tick(300), 7_500, KEEP as i64 - 7_500)
        .unwrap();
    song.commit(Command::AddDevice {
        track,
        position: 0,
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(ParamKey::new("gain_db").unwrap(), 0.72)]),
    });
    let before = render_master(&mut song, "before.wav", KEEP);
    assert!(before[4_000] > 0.001 && before[4_000] < signal[4_000] * 0.8);
    let original = song.studio.project().snapshot();
    let undo = song.studio.history().undo_len();
    let actual = match edit {
        PrintEdit::NewTrack | PrintEdit::Replace => {
            let target = match edit {
                PrintEdit::NewTrack => BounceTarget::NewAudioTrack { name: None },
                _ => BounceTarget::ReplaceOnTrack,
            };
            let report = song
                .studio
                .bounce_range_in_place(
                    track,
                    Tick(0),
                    START,
                    target,
                    FreezeOptions::default().with_tail_seconds(0.0),
                )
                .unwrap();
            if matches!(edit, PrintEdit::NewTrack) {
                assert_ne!(report.target_track_id, track);
                for id in [first, second] {
                    assert_eq!(song.studio.project().clips()[&id], original.clips()[&id]);
                }
                read_wav_f32(&song.temp.join("song").join(report.rel_path)).1
            } else {
                assert_eq!(report.replaced_clips, 2);
                render_master(&mut song, "replaced.wav", KEEP)
            }
        }
        PrintEdit::Consolidate => {
            let result = song.studio.consolidate_clips(&[first, second], None);
            assert!(result.changed, "{result:?}");
            assert_eq!(song.studio.project().clips_on_track(track).count(), 1);
            render_master(&mut song, "consolidated.wav", KEEP)
        }
    };
    assert_eq!(song.studio.project().track(track), original.track(track));
    assert_eq!(
        song.studio.project().assets()[&asset],
        original.assets()[&asset]
    );
    assert_eq!(song.studio.history().undo_len(), undo + 1);
    assert!(song.studio.undo().changed);
    assert_eq!(song.studio.project().tracks(), original.tracks());
    assert_eq!(song.studio.project().clips(), original.clips());
    assert_eq!(song.studio.project().assets(), original.assets());
    assert_eq!(actual.len(), before.len());
    for (i, (&a, &b)) in actual.iter().zip(&before).enumerate() {
        assert!(
            (a - b).abs() <= 2.0 / 8_388_608.0,
            "{tag}: sample {i}: after edit {a}, expected one pass of gain {b}"
        );
    }
}

#[test]
fn audio_print_new_track_keeps_wet_output_and_both_originals() {
    check_audio_print("new-track", PrintEdit::NewTrack);
}

#[test]
fn audio_print_replace_keeps_live_gain_once() {
    check_audio_print("replace", PrintEdit::Replace);
}

#[test]
fn audio_print_consolidate_keeps_live_gain_once() {
    check_audio_print("consolidate", PrintEdit::Consolidate);
}
