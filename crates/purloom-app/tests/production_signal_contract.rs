mod e2e_r2_support;

use std::fs;

use e2e_r2_support::{read_wav_f32, HeadlessStudio};
use purloom_app::lifecycle::project_file;
use purloom_app::studio::{Request, Services, Studio, StudioEvent};
use purloom_app::ExportRequest;
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat};
use purloom_core::{Command, SendSpec, SendTap, Tick, TrackId, TrackKind, TrackMix};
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

fn check_master(song: &mut HeadlessStudio, file: &str, start: usize, right_gain: f32) {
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
    assert_eq!(spec.frames, (start + KEEP) as u64);
    assert_eq!(summary.frames, spec.frames);
    assert_eq!(pcm.len(), (start + KEEP) * 2);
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

#[test]
fn native_song_preserves_trim_position_and_send_tap_in_the_delivered_pcm() {
    let mut song = HeadlessStudio::new("delivery-signal", RATE);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    assert!(song.studio.is_open());

    let source = song.temp.join("stereo.wav");
    let signal: Vec<_> = (0..TOTAL).flat_map(marker).collect();
    fs::write(
        &source,
        encode_wav(&signal, 2, RATE, OutputFormat::Pcm24, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = song
        .studio
        .import_project_audio(song.studio.generation(), vec![source.clone()]);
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
