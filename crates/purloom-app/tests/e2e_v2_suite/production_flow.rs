use std::fs::{self, File};
use std::path::Path;
use std::time::Duration;

use purloom_app::QueuedV2Dialogs;
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat, WavReader};
use purloom_core::{ClipId, DeviceId, Tick, PPQ};
use purloom_features::{device_dock, ControlPhase, V2Action};

use crate::harness::{SilentE2eApp, TempDir};

const RATE: u32 = 48_000;
const HALF: usize = RATE as usize / 4;
const MOVED_FRAME: usize = RATE as usize / 2;
const END_FRAME: usize = MOVED_FRAME + HALF;
const WAV_TOLERANCE: f32 = 4.0 / 8_388_608.0;

fn marker(frame: usize) -> [f32; 2] {
    match frame {
        1_200..3_600 => [0.25, -0.125],
        6_000..9_600 => [-0.125, 0.1875],
        14_400..17_400 => [0.0625, 0.375],
        19_200..22_800 => [-0.1875, -0.25],
        _ => [0.0; 2],
    }
}

fn export(app: &mut SilentE2eApp, path: &Path) -> Vec<f32> {
    assert!(!path.exists());
    let revision = app.studio().revision();
    app.dispatch(&[V2Action::ExportWavAtRate {
        path: Some(path.to_path_buf()),
        sample_rate: RATE,
    }]);
    assert!(
        app.pump_until(Duration::from_secs(8), |a| {
            path.is_file() && a.studio().export_progress().is_none()
        }),
        "{}: {:?} / {:?}",
        path.display(),
        app.app().last_error(),
        app.app().notices()
    );
    assert_eq!(app.studio().revision(), revision);

    let mut wav = WavReader::new(File::open(path).unwrap()).unwrap();
    let spec = wav.spec();
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.format, spec.frames),
        (RATE, 2, SampleFormat::Int24, END_FRAME as u64)
    );
    let mut pcm = Vec::with_capacity(2 * END_FRAME);
    let mut buf = [0.0; 2048];
    loop {
        let n = wav.read_frames(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        pcm.extend_from_slice(&buf[..2 * n]);
    }
    assert_eq!(pcm.len(), 2 * END_FRAME);
    pcm
}

fn assert_arrangement(pcm: &[f32], lead_muted: bool, gain: f32) {
    assert_eq!(pcm.len(), 2 * END_FRAME);
    for (frame, actual) in pcm.chunks_exact(2).enumerate() {
        let expected = if frame < HALF && !lead_muted {
            marker(frame)
        } else if frame >= MOVED_FRAME {
            marker(frame - MOVED_FRAME + HALF)
        } else {
            [0.0; 2]
        };
        for ch in 0..2 {
            assert!(
                (actual[ch] - gain * expected[ch]).abs() <= WAV_TOLERANCE,
                "frame {frame}, channel {ch}: got {}, expected {}",
                actual[ch],
                gain * expected[ch]
            );
        }
    }
}

#[test]
fn production_flow_import_edit_mute_undo_reopen_and_deliver_native_pcm() {
    let tmp = TempDir::new("v2-production-flow");
    let song = tmp.child("song");
    let source = tmp.child("marker-input.wav");
    let signal: Vec<_> = (0..2 * HALF).flat_map(marker).collect();
    fs::write(
        &source,
        encode_wav(&signal, 2, RATE, OutputFormat::Pcm24, Dither::None).unwrap(),
    )
    .unwrap();
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_new_folder(Some(song.clone()));
    dialogs.queue_audio_files(vec![source.clone()]);
    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    app.dispatch(&[V2Action::NewProject { folder: None }]);
    assert!(
        app.pump_until(Duration::from_secs(5), |a| a.studio().folder()
            == Some(song.as_path()))
    );
    assert!(app.studio().project().tracks().is_empty());
    assert!(app.studio().project().assets().is_empty());

    app.dispatch(&[
        V2Action::SetPlayheadTick(0.0),
        V2Action::ImportAudio { files: Vec::new() },
    ]);
    assert!(
        app.pump_until(Duration::from_secs(5), |a| a
            .studio()
            .project()
            .clips()
            .len()
            == 1),
        "V2 import did not place the WAV: {:?}",
        app.app().notices()
    );
    let imported = *app.studio().project().clips().values().next().unwrap();
    assert_eq!(
        (
            imported.start,
            imported.source_offset,
            imported.source_frames
        ),
        (Tick(0), 0, (2 * HALF) as i64)
    );
    let track = imported.track;
    app.dispatch(&[
        V2Action::SelectClip(imported.id.0),
        V2Action::SetPlayheadTick(PPQ as f64 / 2.0),
        V2Action::SplitSelectedClip,
    ]);
    let clips = app.studio().project().clips();
    assert_eq!(clips.len(), 2);
    let lead = clips.values().find(|c| c.start == Tick(0)).unwrap().id;
    let later = clips
        .values()
        .find(|c| c.start == Tick(PPQ / 2))
        .unwrap()
        .id;
    app.dispatch(&[
        V2Action::MoveClip {
            clip_id: later.0,
            start_tick: PPQ as f64,
            phase: ControlPhase::End,
        },
        V2Action::SelectTrack(track.0),
        V2Action::AddDevice {
            track_id: track.0,
            kind: "purloom.gain-effect".into(),
        },
    ]);
    let device = app.vm().devices.first().expect("native gain device");
    let gain = device.id;
    let control = device
        .params
        .iter()
        .find(|p| p.key == "gain_db")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: gain,
        param_id: control,
        param_key: "gain_db".into(),
        value: (120.0 - 6.020_6) / 144.0,
        phase: ControlPhase::End,
    }]);

    app.dispatch(&[V2Action::OpenClipInDock(lead.0)]);
    app.tick_dt(0.15);
    app.click_widget(device_dock::ID_CLIP_DOCK_MUTE);
    let is_muted = |a: &SilentE2eApp, id: ClipId| a.studio().clip_mix_props(id).muted;
    assert!(is_muted(&app, lead));
    assert!(!is_muted(&app, later));
    app.dispatch(&[V2Action::Undo]);
    assert!(!is_muted(&app, lead));
    assert_arrangement(&export(&mut app, &tmp.child("undo-wet.wav")), false, 0.5);
    app.dispatch(&[V2Action::Redo]);
    assert!(is_muted(&app, lead));

    app.dispatch(&[V2Action::Save]);
    assert!(
        app.pump_until(Duration::from_secs(5), |a| !a.vm().is_dirty
            && !a.studio().jobs().saving),
        "V2 save did not complete: {:?}",
        app.app().notices()
    );
    drop(app);
    fs::rename(source, tmp.child("withdrawn-input.wav")).unwrap();

    let mut app = SilentE2eApp::open_folder(&song).unwrap();
    assert!(is_muted(&app, lead));
    assert!(!is_muted(&app, later));
    let later_clip = &app.studio().project().clips()[&later];
    assert_eq!(
        (
            later_clip.track,
            later_clip.asset,
            later_clip.start,
            later_clip.source_offset,
            later_clip.source_frames
        ),
        (track, imported.asset, Tick(PPQ), HALF as i64, HALF as i64)
    );
    assert!(
        app.studio()
            .project()
            .device(DeviceId(gain))
            .unwrap()
            .enabled
    );
    assert_arrangement(&export(&mut app, &tmp.child("reopened-wet.wav")), true, 0.5);

    app.dispatch(&[V2Action::OpenClipInDock(lead.0)]);
    app.tick_dt(0.15);
    app.click_widget(device_dock::ID_TAB_DEVICES);
    app.tick_dt(0.15);
    app.click_widget(device_dock::ID_DEV_BYPASS_BASE.child(gain));
    assert!(
        !app.studio()
            .project()
            .device(DeviceId(gain))
            .unwrap()
            .enabled
    );
    assert_arrangement(
        &export(&mut app, &tmp.child("reopened-bypassed.wav")),
        true,
        1.0,
    );
}
