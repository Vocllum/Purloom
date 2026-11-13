use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_4, SQRT_2, TAU};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_app::{
    sample_project_command, write_sample_project, SampleError, SAMPLE_PROJECT_USAGE,
};
use purloom_audio_io::{
    AssetStore, OutputFormat, SampleFormat, WavReader, WavSpec, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{
    open_project, AssetStatus, Command, History, Meter, Project, Tempo, Tick, TrackId, TrackMix,
};
use purloom_engine::{
    compile, export_project, prepare_assets, ExportRate, ExportReport, ExportSettings,
    ModuleRegistry,
};

const PROJECT_FILE: &str = "project.purloom";

const MEDIA: [(&str, u32, u16, u64, SampleFormat); 6] = [
    ("kick.wav", 44_100, 1, 13_230, SampleFormat::Int16),
    ("bass-a.wav", 48_000, 2, 48_000, SampleFormat::Int24),
    ("bass-c.wav", 48_000, 2, 48_000, SampleFormat::Int24),
    ("lead-e.wav", 96_000, 1, 57_600, SampleFormat::Int16),
    ("lead-g.wav", 96_000, 1, 57_600, SampleFormat::Int16),
    ("lead-a.wav", 96_000, 1, 57_600, SampleFormat::Int16),
];

const A2: f64 = 110.0;
const C3: f64 = 130.8128;
const E5: f64 = 659.2551;
const G5: f64 = 783.9909;
const A5: f64 = 880.0;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "purloom-sample-{}-{name}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Tree = BTreeMap<String, Option<Vec<u8>>>;
type DeviceRow = (String, u32, bool, Vec<(String, f64)>);

fn snapshot(root: &Path) -> Tree {
    fn walk(root: &Path, dir: &Path, out: &mut Tree) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let kind = fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                let note = format!("symlink to {}", target.display());
                out.insert(key, Some(note.into_bytes()));
            } else if kind.is_dir() {
                out.insert(key, None);
                walk(root, &path, out);
            } else {
                out.insert(key, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Tree::new();
    walk(root, root, &mut out);
    out
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn read_wav(bytes: &[u8]) -> (WavSpec, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    let mut samples = vec![0.0; spec.frames as usize * channels];
    let mut filled = 0;
    while filled < samples.len() {
        let frames = reader.read_frames(&mut samples[filled..]).unwrap();
        assert_ne!(frames, 0, "the file ends early");
        filled += frames * channels;
    }
    (spec, samples)
}

fn load(dir: &Path) -> Project {
    open_project(&dir.join(PROJECT_FILE)).unwrap().project
}

fn written(name: &str) -> (Scratch, PathBuf) {
    let scratch = Scratch::new(name);
    let dir = scratch.path("sample");
    write_sample_project(&dir).unwrap();
    (scratch, dir)
}

fn power_at(samples: &[f32], rate: u32, hertz: f64) -> f64 {
    let coefficient = 2.0 * (TAU * hertz / f64::from(rate)).cos();
    let (mut first, mut second) = (0.0_f64, 0.0_f64);
    for &sample in samples {
        let next = f64::from(sample) + coefficient * first - second;
        second = first;
        first = next;
    }
    first * first + second * second - coefficient * first * second
}

fn rms(samples: &[f32]) -> f64 {
    let sum: f64 = samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
    (sum / samples.len() as f64).sqrt()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
}

fn sign_changes(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0) && pair[0] != 0.0)
        .count()
}

fn audio(dir: &Path, name: &str) -> (WavSpec, Vec<f32>) {
    read_wav(&fs::read(dir.join("media").join(name)).unwrap())
}

#[test]
fn the_sample_folder_holds_exactly_the_planned_files() {
    let (_scratch, dir) = written("files");
    let tree = snapshot(&dir);
    let names: Vec<&str> = tree.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "media",
            "media/bass-a.wav",
            "media/bass-c.wav",
            "media/kick.wav",
            "media/lead-a.wav",
            "media/lead-e.wav",
            "media/lead-g.wav",
            "project.purloom",
        ]
    );
    for (name, content) in &tree {
        assert!(
            content.as_ref().is_none_or(|bytes| !bytes.is_empty()),
            "{name}"
        );
    }
}

#[test]
fn every_audio_file_has_its_planned_rate_channels_length_and_depth() {
    let (_scratch, dir) = written("formats");
    for (name, rate, channels, frames, format) in MEDIA {
        let bytes = fs::read(dir.join("media").join(name)).unwrap();
        let spec = WavReader::new(&bytes[..]).unwrap().spec();
        assert_eq!(
            (spec.sample_rate, spec.channels, spec.frames, spec.format),
            (rate, channels, frames, format),
            "{name}"
        );
        let width = if format == SampleFormat::Int24 { 3 } else { 2 };
        assert_eq!(
            bytes.len() as u64,
            44 + frames * u64::from(channels) * width,
            "{name}"
        );
    }
}

#[test]
fn the_project_opens_with_every_asset_available_and_the_report_matches() {
    let scratch = Scratch::new("opens");
    let dir = scratch.path("sample");
    let report = write_sample_project(&dir).unwrap();

    let opened = open_project(&dir.join(PROJECT_FILE)).unwrap();
    assert_eq!(opened.asset_statuses.len(), 6);
    assert!(opened
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));
    let recorded: BTreeMap<String, (u32, u16, i64)> = opened
        .project
        .assets()
        .values()
        .map(|asset| {
            (
                asset.rel_path.clone(),
                (asset.sample_rate, asset.channels, asset.frames),
            )
        })
        .collect();
    let planned: BTreeMap<String, (u32, u16, i64)> = MEDIA
        .iter()
        .map(|&(name, rate, channels, frames, _)| {
            (format!("media/{name}"), (rate, channels, frames as i64))
        })
        .collect();
    assert_eq!(recorded, planned);
    for asset in opened.project.assets().values() {
        let (spec, _) = read_wav(&fs::read(dir.join(&asset.rel_path)).unwrap());
        assert_eq!(
            (spec.sample_rate, spec.channels, spec.frames as i64),
            (asset.sample_rate, asset.channels, asset.frames),
            "{}",
            asset.rel_path
        );
    }

    assert_eq!(report.project, dir.join(PROJECT_FILE));
    let expected_assets: Vec<(PathBuf, u32, u16, u64)> = MEDIA
        .iter()
        .map(|&(name, rate, channels, frames, _)| {
            (dir.join("media").join(name), rate, channels, frames)
        })
        .collect();
    assert_eq!(report.assets, expected_assets);
    assert_eq!((report.tracks, report.clips), (3, 88));
    assert_eq!(report.length_frames_at_preferred_rate, 861_600);
}

#[test]
fn the_project_file_names_no_absolute_path_and_survives_a_move() {
    let scratch = Scratch::new("relative");
    let dir = scratch.path("sample");
    write_sample_project(&dir).unwrap();
    let source = fs::read_to_string(dir.join(PROJECT_FILE)).unwrap();
    assert!(!source.contains(text(&scratch.0)));
    let project = load(&dir);
    for asset in project.assets().values() {
        let path = &asset.rel_path;
        assert!(path.starts_with("media/"), "{path}");
        assert!(!path.contains(':') && !path.contains('\\'), "{path}");
    }

    let moved = scratch.path("moved elsewhere");
    fs::rename(&dir, &moved).unwrap();
    let opened = open_project(&moved.join(PROJECT_FILE)).unwrap();
    assert!(opened
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));
}

#[test]
fn rate_tempo_tracks_mixes_and_devices_follow_the_plan() {
    let (_scratch, dir) = written("structure");
    let project = load(&dir);
    assert_eq!(project.preferred_sample_rate(), 48_000);
    assert_eq!(
        project.tempo_map().changes().collect::<Vec<_>>(),
        [
            (Tick(0), Tempo::from_bpm(100).unwrap()),
            (Tick(15_360), Tempo::from_bpm(120).unwrap()),
        ]
    );
    assert_eq!(project.meter_map().entries(), [(Tick(0), Meter::COMMON)]);

    let mix = |gain, pan| TrackMix {
        gain,
        pan,
        mute: false,
        solo: false,
    };
    let tracks: Vec<(&str, TrackMix)> = project
        .tracks()
        .iter()
        .map(|track| (track.name.as_str(), track.mix))
        .collect();
    assert_eq!(
        tracks,
        [
            ("Drums", mix(1.0, 0.0)),
            ("Bass", mix(0.9, -0.2)),
            ("Lead", mix(0.7, 0.4)),
        ]
    );

    let devices: Vec<Vec<DeviceRow>> = project
        .tracks()
        .iter()
        .map(|track| {
            track
                .devices
                .iter()
                .map(|device| {
                    (
                        device.kind.to_string(),
                        device.module_version,
                        device.enabled,
                        device
                            .params
                            .iter()
                            .map(|(key, value)| (key.to_string(), *value))
                            .collect(),
                    )
                })
                .collect()
        })
        .collect();
    assert_eq!(
        devices,
        [
            vec![],
            vec![(
                "purloom.gain".to_owned(),
                1,
                true,
                vec![("gain_db".to_owned(), 0.8125)]
            )],
            vec![(
                "purloom.peq".to_owned(),
                1,
                true,
                vec![
                    ("freq".to_owned(), 2.0 / 3.0),
                    ("gain_db".to_owned(), 0.5625),
                    ("q".to_owned(), 0.35),
                ]
            )],
        ]
    );
}

#[test]
fn the_devices_are_mild_in_their_own_units() {
    let (_scratch, dir) = written("mild");
    let project = load(&dir);
    let registry = ModuleRegistry::builtin();
    let actual = |track: usize, kind: &str| {
        let device = &project.tracks()[track].devices[0];
        registry.get(kind, 1).unwrap().actual_values(
            device
                .params
                .iter()
                .map(|(key, value)| (key.as_str(), *value)),
        )
    };

    let gain = actual(1, "purloom.gain");
    assert!(gain.unknown.is_empty());
    assert!((gain.values[0] + 3.0).abs() < 1e-4, "{:?}", gain.values);

    let peq = actual(2, "purloom.peq");
    assert!(peq.unknown.is_empty());
    let (frequency, q, gain_db) = (peq.values[0], peq.values[1], peq.values[2]);
    assert!((frequency - 2_000.0).abs() < 1.0, "{frequency}");
    assert!((0.7..0.9).contains(&q), "{q}");
    assert!((gain_db - 3.0).abs() < 1e-4, "{gain_db}");
}

fn clips_of(project: &Project, track: usize) -> Vec<(i64, String)> {
    project
        .clips_on_track(project.tracks()[track].id)
        .map(|clip| {
            let asset = &project.assets()[&clip.asset];
            assert_eq!(clip.source_offset, 0);
            assert_eq!(clip.source_frames, asset.frames);
            (clip.start.0, asset.rel_path.clone())
        })
        .collect()
}

#[test]
fn clips_sit_on_the_beat_grid_in_ticks() {
    let (_scratch, dir) = written("clips");
    let project = load(&dir);
    assert_eq!(project.tracks().len(), 3);
    assert_eq!(project.clips().len(), 88);

    let kick: Vec<(i64, String)> = (0..32)
        .map(|beat| (beat * 960, "media/kick.wav".to_owned()))
        .collect();
    assert_eq!(clips_of(&project, 0), kick);

    let bass: Vec<(i64, String)> = [
        (0, "a"),
        (3_840, "a"),
        (7_680, "c"),
        (11_520, "a"),
        (15_360, "a"),
        (19_200, "a"),
        (23_040, "c"),
        (26_880, "a"),
    ]
    .iter()
    .map(|&(start, note)| (start, format!("media/bass-{note}.wav")))
    .collect();
    assert_eq!(clips_of(&project, 1), bass);

    let pattern = ["e", "g", "a", "g", "e", "g", "a", "g"];
    let lead: Vec<(i64, String)> = (0..48)
        .map(|step: i64| {
            (
                7_680 + 480 * step,
                format!("media/lead-{}.wav", pattern[step as usize % 8]),
            )
        })
        .collect();
    assert_eq!(clips_of(&project, 2), lead);
}

#[test]
fn clip_ends_follow_the_tempo_change_in_bar_five() {
    let (_scratch, dir) = written("ends");
    let project = load(&dir);
    let end_of = |track: usize, start: i64| {
        let clip = project
            .clips_on_track(project.tracks()[track].id)
            .find(|clip| clip.start.0 == start)
            .unwrap();
        project.clip_end(clip.id).unwrap().0
    };
    assert_eq!(end_of(0, 0), 480);
    assert_eq!(end_of(0, 15_360), 15_936);
    assert_eq!(end_of(1, 0), 1_600);
    assert_eq!(end_of(1, 15_360), 17_280);
    assert_eq!(end_of(2, 7_680), 8_640);
    assert_eq!(end_of(2, 14_880), 15_936);
    assert_eq!(end_of(2, 30_240), 31_392);
}

#[test]
fn the_kick_is_a_falling_sweep_that_decays_to_silence() {
    let (_scratch, dir) = written("kick-shape");
    let (spec, samples) = audio(&dir, "kick.wav");
    let rate = spec.sample_rate as usize;
    assert_eq!((samples[0], samples[samples.len() - 1]), (0.0, 0.0));
    assert!((0.1..0.3).contains(&peak(&samples)));
    let early = sign_changes(&samples[..rate * 30 / 1000]) as f64 / 0.03;
    let late = sign_changes(&samples[rate * 150 / 1000..rate * 250 / 1000]) as f64 / 0.1;
    assert!(early > 2.0 * late, "{early} {late}");
    let (loud, quiet) = (
        rms(&samples[..rate / 20]),
        rms(&samples[rate * 250 / 1000..]),
    );
    assert!(loud > 10.0 * quiet, "{loud} {quiet}");
}

#[test]
fn each_bass_note_has_its_pitch_a_second_harmonic_and_two_different_channels() {
    let (_scratch, dir) = written("bass-pitch");
    for (name, root) in [("bass-a.wav", A2), ("bass-c.wav", C3)] {
        let (spec, samples) = audio(&dir, name);
        let rate = spec.sample_rate;
        let left: Vec<f32> = samples.iter().copied().step_by(2).collect();
        let right: Vec<f32> = samples.iter().copied().skip(1).step_by(2).collect();
        let window = &left[..left.len() / 2];
        let other = if root == A2 { C3 } else { A2 };
        let at = |hertz| power_at(window, rate, hertz);
        assert!(at(root) > 100.0 * at(other), "{name}");
        assert!(at(root) > 5.0 * at(2.0 * root), "{name}");
        assert!(at(2.0 * root) > 100.0 * at(2.0 * other), "{name}");
        assert!(left != right, "{name}");
        assert!((rms(&left) / rms(&right) - 1.0).abs() < 0.02, "{name}");
        assert!((0.2..0.4).contains(&peak(&samples)), "{name}");
        assert_eq!(&samples[..2], &[0.0, 0.0]);
        assert_eq!(&samples[samples.len() - 2..], &[0.0, 0.0]);
    }
}

#[test]
fn each_lead_pluck_has_its_pitch_a_short_attack_and_a_decay() {
    let (_scratch, dir) = written("lead-pitch");
    let pitches = [("lead-e.wav", E5), ("lead-g.wav", G5), ("lead-a.wav", A5)];
    for (name, own) in pitches {
        let (spec, samples) = audio(&dir, name);
        let rate = spec.sample_rate;
        let window = &samples[..samples.len() * 5 / 6];
        for (_, other) in pitches.iter().filter(|(_, pitch)| *pitch != own) {
            assert!(
                power_at(window, rate, own) > 1_000.0 * power_at(window, rate, *other),
                "{name}"
            );
        }
        let loudest = samples
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0;
        assert!(
            loudest > 0 && loudest < rate as usize / 100,
            "{name}: {loudest}"
        );
        assert!((0.1..0.3).contains(&peak(&samples)), "{name}");
        let rate = rate as usize;
        let (early, late) = (
            rms(&samples[..rate / 10]),
            rms(&samples[rate * 4 / 10..rate / 2]),
        );
        assert!(early > 10.0 * late, "{name}: {early} {late}");
        assert_eq!((samples[0], samples[samples.len() - 1]), (0.0, 0.0));
    }
}

fn render(project: &Project, dir: &Path, rate: u32) -> (ExportReport, Vec<f32>) {
    let mut store = AssetStore::new(dir.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        rate: ExportRate::Hz(rate),
        format: OutputFormat::Float32,
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let report = export_project(
        project,
        &mut store,
        &ModuleRegistry::builtin(),
        project.preferred_sample_rate(),
        &settings,
        &mut bytes,
    )
    .unwrap();
    let (spec, samples) = read_wav(&bytes);
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.format, spec.frames),
        (2, rate, SampleFormat::Float32, report.frames)
    );
    (report, samples)
}

#[test]
fn the_project_compiles_cleanly_and_exports_quietly_at_three_rates() {
    let (_scratch, dir) = written("rates");
    let project = load(&dir);
    let registry = ModuleRegistry::builtin();
    let mut lengths = BTreeMap::new();
    for rate in [44_100_u32, 48_000, 96_000] {
        let mut store = AssetStore::new(dir.clone(), DEFAULT_BUDGET_BYTES);
        prepare_assets(&project, &mut store, rate).unwrap();
        let compiled = compile(&project, &store, &registry, rate).unwrap();
        assert!(
            compiled.diagnostics.is_empty(),
            "{rate}: {:?}",
            compiled.diagnostics
        );

        let (report, _) = render(&project, &dir, rate);
        assert!(report.diagnostics.is_empty(), "{rate}");
        assert_eq!((report.clipped, report.sanitized), (0, 0), "{rate}");
        assert!(
            report.peak <= 0.5 && report.peak > 0.3,
            "{rate}: {}",
            report.peak
        );

        let exact_end = u64::from(rate) * 359 / 20;
        let tail = report.frames.saturating_sub(exact_end);
        assert!(
            (1..=u64::from(rate) / 200).contains(&tail),
            "{rate}: {} frames against {exact_end}",
            report.frames
        );
        lengths.insert(rate, report.frames);
    }
    let ratio = lengths[&96_000] as f64 / lengths[&44_100] as f64;
    assert!((ratio - 96_000.0 / 44_100.0).abs() < 5e-4, "{ratio}");
}

fn solo(project: &mut Project, keep: &str) {
    let muting: Vec<(TrackId, TrackMix)> = project
        .tracks()
        .iter()
        .filter(|track| track.name != keep)
        .map(|track| {
            let mix = TrackMix {
                mute: true,
                ..track.mix
            };
            (track.id, mix)
        })
        .collect();
    let mut history = History::new();
    for (id, mix) in muting {
        history
            .do_(project, Command::SetTrackMix { id, mix })
            .unwrap();
    }
}

fn channel(samples: &[f32], side: usize) -> Vec<f32> {
    samples.iter().copied().skip(side).step_by(2).collect()
}

#[test]
fn the_kicks_stay_in_the_middle_land_on_every_beat_and_speed_up_in_bar_five() {
    let (_scratch, dir) = written("onsets");
    let mut project = load(&dir);
    solo(&mut project, "Drums");
    let (_, samples) = render(&project, &dir, 48_000);
    let (left, right) = (channel(&samples, 0), channel(&samples, 1));
    assert!(left == right);

    let mut onsets = Vec::new();
    let mut quiet = 2_000;
    for (index, sample) in left.iter().enumerate() {
        if sample.abs() < 1e-4 {
            quiet += 1;
        } else {
            if quiet >= 2_000 {
                onsets.push(index as i64);
            }
            quiet = 0;
        }
    }
    let expected: Vec<i64> = (0..32)
        .map(|beat| {
            if beat < 16 {
                28_800 * beat
            } else {
                460_800 + 24_000 * (beat - 16)
            }
        })
        .collect();
    assert_eq!(onsets.len(), 32, "{onsets:?}");
    for (onset, start) in onsets.iter().zip(&expected) {
        assert!(
            (0..=16).contains(&(onset - start)),
            "{onset} against {start}"
        );
    }
}

#[test]
fn the_lead_enters_in_bar_three() {
    let (_scratch, dir) = written("lead-enters");
    let project = load(&dir);
    let (_, samples) = render(&project, &dir, 48_000);
    let left = channel(&samples, 0);
    let lead_power = |window: &[f32]| {
        [E5, G5, A5]
            .iter()
            .map(|hertz| power_at(window, 48_000, *hertz))
            .sum::<f64>()
    };
    let (bars_one_and_two, bars_three_and_four) = (&left[..230_400], &left[230_400..460_800]);
    let before = lead_power(bars_one_and_two);
    let after = lead_power(bars_three_and_four);
    assert!(after > 300.0 * before, "{before} {after}");
}

#[test]
fn the_bass_and_lead_pans_follow_the_pan_law() {
    let (_scratch, dir) = written("pans");
    let far = |distance: f64| SQRT_2 * ((1.0 - distance) * FRAC_PI_4).sin();
    for (keep, left_over_right) in [("Lead", far(0.4)), ("Bass", 1.0 / far(0.2))] {
        let mut project = load(&dir);
        solo(&mut project, keep);
        let (_, samples) = render(&project, &dir, 48_000);
        let ratio = rms(&channel(&samples, 0)) / rms(&channel(&samples, 1));
        assert!(
            (ratio / left_over_right - 1.0).abs() < 0.02,
            "{keep}: {ratio} against {left_over_right}"
        );
    }
}

#[test]
fn two_runs_into_two_folders_write_identical_files() {
    let scratch = Scratch::new("twice");
    let (first, second) = (scratch.path("first"), scratch.path("second"));
    write_sample_project(&first).unwrap();
    write_sample_project(&second).unwrap();
    let tree = snapshot(&first);
    assert_eq!(tree.len(), 8);
    assert!(tree == snapshot(&second));
}

#[test]
fn a_second_run_into_the_same_folder_fails_and_leaves_the_first_output_untouched() {
    let (_scratch, dir) = written("again");
    let before = snapshot(&dir);
    match write_sample_project(&dir) {
        Err(SampleError::Exists(path)) => assert_eq!(path, dir.join(PROJECT_FILE)),
        other => panic!("{other:?}"),
    }
    assert!(snapshot(&dir) == before);
}

#[test]
fn any_one_existing_target_stops_the_run_before_anything_is_written() {
    let targets = [
        PROJECT_FILE,
        "media/kick.wav",
        "media/bass-a.wav",
        "media/bass-c.wav",
        "media/lead-e.wav",
        "media/lead-g.wav",
        "media/lead-a.wav",
    ];
    for target in targets {
        let scratch = Scratch::new("occupied");
        let dir = scratch.path("sample");
        let occupied = dir.join(target);
        fs::create_dir_all(occupied.parent().unwrap()).unwrap();
        fs::write(&occupied, b"mine").unwrap();
        let before = snapshot(&dir);
        match write_sample_project(&dir) {
            Err(SampleError::Exists(path)) => assert_eq!(path, occupied, "{target}"),
            other => panic!("{target}: {other:?}"),
        }
        assert!(snapshot(&dir) == before, "{target}");
        assert_eq!(fs::read(&occupied).unwrap(), b"mine");
    }
}

#[test]
fn a_folder_in_the_way_counts_as_existing_and_unrelated_files_survive_a_run() {
    let scratch = Scratch::new("in-the-way");
    let dir = scratch.path("sample");
    fs::create_dir_all(dir.join("media").join("kick.wav")).unwrap();
    let before = snapshot(&dir);
    assert!(matches!(
        write_sample_project(&dir),
        Err(SampleError::Exists(_))
    ));
    assert!(snapshot(&dir) == before);

    let other = scratch.path("other");
    fs::create_dir_all(other.join("media")).unwrap();
    fs::write(other.join("notes.txt"), b"keep me").unwrap();
    fs::write(other.join("media").join("take.wav"), b"keep me too").unwrap();
    write_sample_project(&other).unwrap();
    assert_eq!(fs::read(other.join("notes.txt")).unwrap(), b"keep me");
    assert_eq!(
        fs::read(other.join("media").join("take.wav")).unwrap(),
        b"keep me too"
    );
    assert_eq!(snapshot(&other).len(), 10);
}

#[cfg(unix)]
#[test]
fn a_dangling_symbolic_link_counts_as_existing() {
    let scratch = Scratch::new("dangling");
    let dir = scratch.path("sample");
    fs::create_dir_all(dir.join("media")).unwrap();
    std::os::unix::fs::symlink("/nonexistent/purloom-target", dir.join("media/kick.wav")).unwrap();
    let before = snapshot(&dir);
    assert!(matches!(
        write_sample_project(&dir),
        Err(SampleError::Exists(_))
    ));
    assert!(snapshot(&dir) == before);
}

#[test]
fn a_failure_in_the_middle_removes_what_the_run_had_written() {
    let scratch = Scratch::new("midway");
    let dir = scratch.path("sample");
    let blocker = dir
        .join("media")
        .join(format!(".bass-a.wav.{}.partial", std::process::id()));
    fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    fs::write(&blocker, b"stale").unwrap();
    let before = snapshot(&dir);
    match write_sample_project(&dir) {
        Err(SampleError::Io { action, path, .. }) => {
            assert_eq!(action, "write");
            assert_eq!(path, dir.join("media").join("bass-a.wav"));
        }
        other => panic!("{other:?}"),
    }
    assert!(snapshot(&dir) == before);
    assert_eq!(fs::read(&blocker).unwrap(), b"stale");
}

#[test]
fn the_error_messages_name_the_file() {
    let scratch = Scratch::new("messages");
    let dir = scratch.path("sample");
    write_sample_project(&dir).unwrap();
    let message = write_sample_project(&dir).unwrap_err().to_string();
    assert!(message.contains(text(&dir.join(PROJECT_FILE))), "{message}");
    assert!(message.contains("already exists"), "{message}");

    let file = scratch.path("plain-file");
    fs::write(&file, b"x").unwrap();
    let message = write_sample_project(&file).unwrap_err().to_string();
    assert!(message.contains(text(&file)), "{message}");
    assert!(message.contains("not a folder"), "{message}");
}

fn run_library(args: &[&str]) -> (u8, String, String) {
    struct Sink(Vec<u8>);
    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (mut out, mut err) = (Sink(Vec::new()), Sink(Vec::new()));
    let code = sample_project_command(&args, &mut out, &mut err);
    (
        code,
        String::from_utf8(out.0).unwrap(),
        String::from_utf8(err.0).unwrap(),
    )
}

#[test]
fn the_command_function_reports_usage_failure_and_a_closed_output() {
    let scratch = Scratch::new("function");
    let dir = scratch.path("sample");
    for args in [vec![], vec!["a", "b"]] {
        let (code, stdout, stderr) = run_library(&args);
        assert_eq!(code, 2, "{args:?}");
        assert!(stdout.is_empty());
        assert!(stderr.contains(SAMPLE_PROJECT_USAGE), "{stderr}");
    }

    let (code, stdout, stderr) = run_library(&[text(&dir)]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(stdout.contains("tracks: 3, clips: 88, length: 17.95 s at 48000 Hz"));
    let (code, stdout, stderr) = run_library(&[text(&dir)]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(stderr.starts_with("sample project failed: "), "{stderr}");

    let (code, _, stderr) = run_library(&["sample\0folder"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("sample project failed"), "{stderr}");

    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("pipe closed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let again = scratch.path("again");
    let mut err = Vec::new();
    let args = vec![text(&again).to_owned()];
    assert_eq!(sample_project_command(&args, &mut Closed, &mut err), 1);
    assert!(String::from_utf8(err)
        .unwrap()
        .contains("cannot print the report: pipe closed"));
    assert!(again.join(PROJECT_FILE).is_file());
}

fn binary(args: &[&str]) -> Output {
    Process::new(env!("CARGO_BIN_EXE_purloom"))
        .args(args)
        .output()
        .unwrap()
}

fn quote() -> char {
    if cfg!(windows) {
        '"'
    } else {
        '\''
    }
}

fn words(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let (mut word, mut quoted, mut started) = (String::new(), false, false);
    for character in line.chars() {
        match character {
            quote if quote == self::quote() => {
                quoted = !quoted;
                started = true;
            }
            ' ' if !quoted => {
                if started {
                    found.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            other => {
                word.push(other);
                started = true;
            }
        }
    }
    if started {
        found.push(word);
    }
    found
}

fn printed_command(stdout: &str, prefix: &str) -> Vec<String> {
    let line = stdout
        .lines()
        .find_map(|line| line.strip_prefix(prefix))
        .unwrap_or_else(|| panic!("no {prefix:?} line in {stdout}"));
    words(line)
}

#[test]
fn the_binary_writes_the_project_and_prints_commands_that_work_as_printed() {
    let scratch = Scratch::new("binary");
    let dir = scratch.path("sample");
    let done = binary(&["sample-project", text(&dir)]);
    assert_eq!(done.status.code(), Some(0));
    assert!(done.stderr.is_empty());
    let stdout = String::from_utf8(done.stdout).unwrap();
    for expected in [
        "tracks: 3, clips: 88, length: 17.95 s at 48000 Hz",
        "kick.wav (44100 Hz, mono, 13230 frames)",
        "bass-a.wav (48000 Hz, stereo, 48000 frames)",
        "lead-a.wav (96000 Hz, mono, 57600 frames)",
    ] {
        assert!(stdout.contains(expected), "{expected}: {stdout}");
    }
    assert!(dir.join(PROJECT_FILE).is_file());

    let export = printed_command(&stdout, "export it: purloom ");
    assert_eq!(export[0], "export");
    assert_eq!(export[1], text(&dir.join(PROJECT_FILE)));
    assert_eq!(export[2], text(&dir.join("mix.wav")));
    let arguments: Vec<&str> = export.iter().map(String::as_str).collect();
    let exported = binary(&arguments);
    assert_eq!(exported.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&exported.stdout).contains("24-bit"));
    let (spec, _) = read_wav(&fs::read(dir.join("mix.wav")).unwrap());
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.format),
        (2, 48_000, SampleFormat::Int24)
    );
    assert!(spec.frames >= 861_600 && spec.frames <= 861_600 + 2_400);

    let play = printed_command(&stdout, "play it:   purloom ");
    assert_eq!(
        play,
        ["play".to_owned(), text(&dir.join(PROJECT_FILE)).to_owned()]
    );
}

#[test]
fn a_relative_folder_and_a_folder_with_a_space_work_and_are_quoted_when_needed() {
    let scratch = Scratch::new("relative-binary");
    let run = |folder: &str| {
        Process::new(env!("CARGO_BIN_EXE_purloom"))
            .current_dir(&scratch.0)
            .args(["sample-project", folder])
            .output()
            .unwrap()
    };
    let relative = run("out/sample");
    assert_eq!(relative.status.code(), Some(0));
    let stdout = String::from_utf8(relative.stdout).unwrap();
    let project = Path::new("out/sample").join(PROJECT_FILE);
    assert!(
        stdout.contains(&format!("project: {}", project.display())),
        "{stdout}"
    );
    assert!(scratch.path("out/sample/project.purloom").is_file());
    let export = printed_command(&stdout, "export it: purloom ");
    let exported = Process::new(env!("CARGO_BIN_EXE_purloom"))
        .current_dir(&scratch.0)
        .args(&export)
        .output()
        .unwrap();
    assert_eq!(exported.status.code(), Some(0));
    assert!(scratch.path("out/sample/mix.wav").is_file());

    let spaced = run("my sample");
    assert_eq!(spaced.status.code(), Some(0));
    let stdout = String::from_utf8(spaced.stdout).unwrap();
    let project = Path::new("my sample").join(PROJECT_FILE);
    assert!(
        stdout.contains(&format!(
            "purloom play {}{}{}",
            quote(),
            project.display(),
            quote()
        )),
        "{stdout}"
    );
    let play = printed_command(&stdout, "play it:   purloom ");
    assert_eq!(play, ["play".to_owned(), project.display().to_string()]);
}

#[test]
fn the_binary_uses_exit_code_two_for_usage_and_one_for_failures() {
    let scratch = Scratch::new("exit-codes");
    let dir = scratch.path("sample");
    let run = |args: &[&str]| {
        Process::new(env!("CARGO_BIN_EXE_purloom"))
            .current_dir(&scratch.0)
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        vec!["sample-project"],
        vec!["sample-project", "one", "two"],
        vec!["sample-project", ""],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(SAMPLE_PROJECT_USAGE), "{stderr}");
    }
    assert!(snapshot(&scratch.0).is_empty());
    let unknown = run(&["bounce"]);
    assert_eq!(unknown.status.code(), Some(2));
    let usage = String::from_utf8_lossy(&unknown.stderr);
    assert!(usage.contains("sample-project <dir>"), "{usage}");
    assert!(usage.contains("export <project> <out.wav>"), "{usage}");

    assert_eq!(run(&["sample-project", text(&dir)]).status.code(), Some(0));
    let before = snapshot(&dir);
    let again = run(&["sample-project", text(&dir)]);
    assert_eq!(again.status.code(), Some(1));
    assert!(again.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(stderr.contains("already exists"), "{stderr}");
    assert!(stderr.contains(PROJECT_FILE), "{stderr}");
    assert!(snapshot(&dir) == before);
}

#[test]
fn a_folder_that_is_a_file_or_sits_under_a_file_fails_and_creates_nothing() {
    let scratch = Scratch::new("file-in-the-way");
    let file = scratch.path("plain-file");
    fs::write(&file, b"precious").unwrap();
    let before = snapshot(&scratch.0);

    let out = binary(&["sample-project", text(&file)]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(text(&file)) && stderr.contains("not a folder"),
        "{stderr}"
    );

    let below = file.join("sub");
    let out = binary(&["sample-project", text(&below)]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("sample project failed"));

    assert!(snapshot(&scratch.0) == before);
    assert_eq!(fs::read(&file).unwrap(), b"precious");
}

#[cfg(unix)]
#[test]
fn a_folder_without_write_permission_fails_and_creates_nothing() {
    use std::os::unix::fs::PermissionsExt;

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let scratch = Scratch::new("read-only");
    let locked = scratch.path("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let _restore = Restore(locked.clone());
    if fs::File::create(locked.join("probe")).is_ok() {
        return;
    }

    let out = binary(&["sample-project", text(&locked)]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot create"), "{stderr}");
    assert!(snapshot(&locked).is_empty());
}

#[cfg(unix)]
#[test]
fn the_printed_commands_survive_a_real_shell_for_awkward_folder_names() {
    let scratch = Scratch::new("shell-quoting");
    for name in [
        "demo$HOME",
        "it's",
        "a `b` c",
        "say \"hi\"",
        "back\\slash",
        "semi;colon && more",
    ] {
        let created = Process::new(env!("CARGO_BIN_EXE_purloom"))
            .current_dir(&scratch.0)
            .args(["sample-project", name])
            .output()
            .unwrap();
        assert_eq!(created.status.code(), Some(0), "{name}");
        let stdout = String::from_utf8(created.stdout).unwrap();
        let line = stdout
            .lines()
            .find_map(|line| line.strip_prefix("play it:   purloom "))
            .unwrap_or_else(|| panic!("no play line for {name:?} in {stdout}"));
        let shown = Process::new("sh")
            .current_dir(&scratch.0)
            .args(["-c", &format!("printf '%s\\n' {line}")])
            .output()
            .unwrap();
        let echoed = String::from_utf8(shown.stdout).unwrap();
        let expected = format!("play\n{}\n", Path::new(name).join(PROJECT_FILE).display());
        assert_eq!(echoed, expected, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_case_folded_neighbour_of_an_asset_name_is_refused_before_anything_is_written() {
    let scratch = Scratch::new("case-folded");
    let dir = scratch.path("sample");
    let media = dir.join("media");
    fs::create_dir_all(&media).unwrap();
    let stray = media.join("KICK.wav");
    fs::write(&stray, b"not audio").unwrap();
    let outcome = write_sample_project(&dir);
    assert!(
        matches!(outcome, Err(SampleError::Exists(_))),
        "{outcome:?}"
    );
    let mut left: Vec<_> = fs::read_dir(&media)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, [std::ffi::OsString::from("KICK.wav")]);
    assert!(!dir.join(PROJECT_FILE).exists());
}
