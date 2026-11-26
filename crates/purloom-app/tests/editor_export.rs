mod editor_common;
mod keys_common;
mod workbench_common;

use std::fs;
use std::path::Path;

use editor_common::{Rig, NONE};
use keys_common::Keys;
use purloom_app::AppAction as A;
use purloom_audio_io::DEFAULT_BUDGET_BYTES;
use purloom_audio_io::{encode_wav, import_wav, AssetStore, Dither, OutputFormat, WavReader};
use purloom_core::{AssetId, Command, EdgeFadeMode, EdgeFades, History, Project, Tick};
use purloom_engine::{
    export_project, export_project_with_edge_fade, ExportSettings, ModuleRegistry, EDGE_FADE_MS,
};
use workbench_common::Scratch;

const START: i64 = 960;

fn asset(dir: &Path, project: &mut Project, rate: u32, frames: usize) -> AssetId {
    let samples: Vec<f32> = (0..frames * 2)
        .map(|i| (((i * 37 + 11) % 200) as f32 - 100.0) / 400.0)
        .collect();
    fs::create_dir_all(dir.join("sources")).unwrap();
    let source = dir.join("sources/a.wav");
    let bytes = encode_wav(&samples, 2, rate, OutputFormat::Float32, Dither::None);
    fs::write(&source, bytes.unwrap()).unwrap();
    let imported = import_wav(dir, &source).unwrap();
    let id = AssetId(project.next_id());
    History::new().do_(project, imported.add_asset()).unwrap();
    id
}

fn render(dir: &Path, project: &Project, fade_ms: Option<f64>) -> Vec<f32> {
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        ..ExportSettings::default()
    };
    let (mut store, mut bytes) = (
        AssetStore::new(dir.to_path_buf(), DEFAULT_BUDGET_BYTES),
        Vec::new(),
    );
    let rate = project.preferred_sample_rate();
    let registry = ModuleRegistry::builtin();
    match fade_ms {
        Some(ms) => export_project_with_edge_fade(
            project, &mut store, &registry, rate, &settings, ms, &mut bytes,
        ),
        None => export_project(project, &mut store, &registry, rate, &settings, &mut bytes),
    }
    .unwrap();
    let mut reader = WavReader::new(&bytes[..]).unwrap();
    let (mut audio, mut chunk) = (Vec::new(), vec![0.0; 8_192]);
    loop {
        let read = reader.read_frames(&mut chunk).unwrap();
        if read == 0 {
            return audio;
        }
        audio.extend_from_slice(&chunk[..read * 2]);
    }
}

fn differing_frames_after_a_split(
    engine: u32,
    rate: u32,
    offset: i64,
    cut: i64,
    fade: Option<f64>,
) -> (Vec<usize>, usize) {
    let scratch = Scratch::new("split-export");
    let mut project = Project::with_preferred_sample_rate(engine).unwrap();
    if fade.is_none() {
        project
            .apply(Command::SetEdgeFades(EdgeFades {
                length_us: 2_000,
                mode: EdgeFadeMode::OnDemand,
            }))
            .unwrap();
    }
    let frames = rate as usize * 2;
    let asset = asset(scratch.path(), &mut project, rate, frames);
    let track = project.add_track("T0").unwrap();
    let clip = project
        .add_clip(track, asset, Tick(START), offset, i64::from(rate))
        .unwrap();
    let mut rig = Rig::new(project);
    let before = render(scratch.path(), &rig.project, fade);
    rig.click(clip, NONE);
    rig.editor.set_play_start(cut as f64);
    assert!(rig.perform(A::SplitAtPlayStart).changed);
    let after = render(scratch.path(), &rig.project, fade);
    assert!(before.len() >= 2 * engine as usize && before.iter().any(|s| *s != 0.0));
    assert_eq!(before.len(), after.len());
    let same = |frame: usize| {
        (0..2).all(|ch| before[frame * 2 + ch].to_bits() == after[frame * 2 + ch].to_bits())
    };
    let map = rig.project.tempo_map().at_rate(engine).unwrap();
    let at = usize::try_from(map.frame_at(Tick(cut)) - map.frame_at(Tick(START))).unwrap();
    (
        (0..before.len() / 2)
            .filter(|frame| !same(*frame))
            .collect(),
        at,
    )
}

#[test]
fn a_split_exports_the_same_audio_and_across_rates_differs_at_most_one_frame_at_the_cut() {
    let cuts = [1_920, 1_921, 1_937, 2_001, 2_500, 2_879];
    for fade in [0.0, EDGE_FADE_MS] {
        for (engine, rate, offset) in [
            (48_000, 48_000, 0),
            (44_100, 44_100, 0),
            (48_000, 44_100, 0),
            (48_000, 48_000, 20_000),
        ] {
            for cut in cuts {
                let (found, at) =
                    differing_frames_after_a_split(engine, rate, offset, cut, Some(fade));
                let note = format!(
                    "fade {fade} {engine}/{rate} offset {offset} cut {cut}: {found:?} at {at}"
                );
                let allowed = if engine == rate { 0 } else { 1 };
                assert!(
                    found.len() <= allowed && found.iter().all(|frame| frame.abs_diff(at) <= 1),
                    "{note}"
                );
            }
        }
    }
}

#[test]
fn an_arrangement_split_with_two_millisecond_on_demand_fades_exports_the_same_samples() {
    for (rate, offset) in [(48_000, 0), (44_100, 0), (48_000, 20_000)] {
        for cut in [1_920, 1_921, 1_937, 2_001, 2_500, 2_879] {
            let (found, at) = differing_frames_after_a_split(rate, rate, offset, cut, None);
            assert!(
                found.is_empty(),
                "{rate} offset {offset} cut {cut}: {found:?} at {at}"
            );
        }
    }
}
