use crate::playback_sim;

use std::io::Cursor;

use playback_sim::{Scene, SimPlayback};
use purloom_app::{write_sample_project, PlaybackPort};
use purloom_audio_io::{AssetStore, OutputFormat, WavReader, DEFAULT_BUDGET_BYTES};
use purloom_core::{open_project, Project, Tick};
use purloom_engine::{export_project, ExportRange, ExportSettings, ModuleRegistry};

const BARS_END: i64 = 8 * 3_840;

fn bits(wav: &[f32]) -> Vec<u32> {
    wav.iter().map(|sample| sample.to_bits()).collect()
}

fn decoded(wav: Vec<u8>) -> Vec<u32> {
    let mut reader = WavReader::new(Cursor::new(wav)).unwrap();
    let (mut samples, mut chunk) = (Vec::new(), vec![0.0; 8_192]);
    loop {
        match reader.read_frames(&mut chunk).unwrap() {
            0 => return samples,
            frames => samples.extend(bits(&chunk[..frames * 2])),
        }
    }
}

fn exported(project: &Project, scene: &Scene, rate: u32) -> (Vec<u32>, usize) {
    let mut store = AssetStore::new(scene.dir.clone(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        range: ExportRange::Ticks(Tick(0)..Tick(BARS_END)),
        ..ExportSettings::default()
    };
    let (registry, mut bytes) = (ModuleRegistry::builtin(), Vec::new());
    let report = export_project(project, &mut store, &registry, rate, &settings, &mut bytes);
    let report = report.unwrap();
    assert_eq!((report.rate, report.clipped), (rate, 0));
    assert!(
        report.peak > 0.05 && report.peak < 1.0,
        "peak {}",
        report.peak
    );
    (decoded(bytes), report.frames as usize)
}

fn played(project: &Project, scene: &Scene, rate: u32, frames: usize) -> Vec<u32> {
    let mut pb = SimPlayback::with(rate, &Project::new(), scene, |_| {});
    pb.running();
    pb.commit(project);
    pb.settle();
    pb.live.play_from(Tick(0));
    let mut heard = Vec::new();
    while heard.len() < frames * 2 {
        heard.extend(bits(&pb.render(512)));
    }
    assert_eq!(pb.sim.telemetry().clipped(), 0);
    assert!(pb.notices.is_empty(), "{:?}", pb.notices);
    heard
}

#[test]
fn playback_equals_export_bit_for_bit_at_44100_48000_and_96000_hz() {
    let scene = Scene::new("equals-export");
    let sample = write_sample_project(&scene.dir).unwrap();
    let project = open_project(&sample.project).unwrap().project;
    for rate in [44_100, 48_000, 96_000] {
        let (export, frames) = exported(&project, &scene, rate);
        let heard = played(&project, &scene, rate, frames);
        let (ramp, last) = ((rate as usize + 50) / 100 * 2, frames * 2 - 2);
        assert!(
            heard[ramp..last] == export[ramp..last],
            "differs at {rate} Hz"
        );
        assert!(
            heard[ramp + 2..last + 2] != export[ramp..last],
            "blind to a shift"
        );
    }
}
