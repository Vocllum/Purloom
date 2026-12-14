use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    BounceTarget, FreezeError, FreezeOptions, Services, Studio, FREEZE_SNAPSHOT_PANEL_NAME,
};
use purloom_audio_io::{AssetIntegrity, AssetStore, SampleFormat, WavReader, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    save_atomic, validate_project, AssetStatus, ClipId, Command, DeviceId, ModuleKind, NewNote,
    ParamKey, Project, Tick, TrackId, PPQ, SUITE_KIND,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_with_project_fades, factory_def, prepare_assets, render_blocks, EngineConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r4-freeze-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_instrument_studio(folder: PathBuf) -> (Studio, TrackId, DeviceId, DeviceId, ClipId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder,
        Services::headless(),
    );

    let track_applied = studio.commit(Command::AddTrack {
        name: "Lead Synth".to_owned(),
    });
    assert!(track_applied.changed);
    let track_id = TrackId(track_applied.changes.created[0]);

    let synth_def = factory_def("purloom.basic-synth", 1)
        .expect("basic-synth factory template must exist")
        .expect("basic-synth factory template must parse");
    let synth_applied = studio.commit(Command::AddSuiteDevice {
        track: track_id,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: synth_def.suite_version,
        params: BTreeMap::new(),
        inner: synth_def.suite,
    });
    assert!(synth_applied.changed);
    let synth_id = DeviceId(synth_applied.changes.created[0]);

    let mut gain_params = BTreeMap::new();
    gain_params.insert(ParamKey::new("gain_db").unwrap(), 0.72);
    let gain_applied = studio.commit(Command::AddDevice {
        track: track_id,
        position: 1,
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: gain_params,
    });
    assert!(gain_applied.changed);
    let gain_id = DeviceId(gain_applied.changes.created[0]);

    let clip_applied = studio.commit(Command::AddNoteClip {
        track: track_id,
        start: Tick(0),
        length: Tick(PPQ * 4),
    });
    assert!(clip_applied.changed);
    let clip_id = ClipId(clip_applied.changes.created[0]);

    let notes_applied = studio.commit(Command::AddNotes {
        clip: clip_id,
        notes: vec![
            NewNote {
                start: Tick(0),
                length: Tick(PPQ),
                key: 60,
                velocity: 108,
            },
            NewNote {
                start: Tick(PPQ),
                length: Tick(PPQ),
                key: 64,
                velocity: 100,
            },
            NewNote {
                start: Tick(PPQ * 2),
                length: Tick(PPQ),
                key: 67,
                velocity: 114,
            },
            NewNote {
                start: Tick(PPQ * 3),
                length: Tick(PPQ),
                key: 72,
                velocity: 96,
            },
        ],
    });
    assert!(notes_applied.changed);

    (studio, track_id, synth_id, gain_id, clip_id)
}

fn render_project_span(
    project: &Project,
    folder: &Path,
    rate: u32,
    start_frame: i64,
    frames: u64,
) -> Vec<f32> {
    let mut store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let registry = ModuleRegistry::builtin();
    prepare_assets(project, &mut store, rate).unwrap();
    let compiled = compile_with_project_fades(project, &store, &registry, rate).unwrap();
    let config = EngineConfig {
        voices: 1,
        ..EngineConfig::new(rate)
    };
    let mut out = Vec::with_capacity(frames as usize * 2);
    render_blocks(config, compiled.plan, start_frame, frames, 4_096, |block| {
        out.extend_from_slice(block);
        Ok::<(), std::convert::Infallible>(())
    })
    .unwrap();
    out
}

fn read_wav_f32(path: &Path) -> (u32, u16, SampleFormat, Vec<f32>) {
    let mut reader = WavReader::new(BufReader::new(File::open(path).unwrap())).unwrap();
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    let mut samples = Vec::new();
    let mut chunk = vec![0.0_f32; 4_096 * channels];
    loop {
        let frames = reader.read_frames(&mut chunk).unwrap();
        if frames == 0 {
            break;
        }
        samples.extend_from_slice(&chunk[..frames * channels]);
    }
    (spec.sample_rate, spec.channels, spec.format, samples)
}

fn rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = f64::from(s);
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| (x - y).abs())
        .fold(0.0_f32, f32::max)
}

#[test]
fn instrument_track_freeze_parity_persistence_unfreeze_and_single_undo() {
    let temp = TempDir::new("instrument-freeze");
    let (mut studio, track_id, synth_id, gain_id, _clip_id) =
        build_instrument_studio(temp.0.clone());

    let rate = studio.project().preferred_sample_rate();
    let view = studio.project().tempo_map().at_rate(rate).unwrap();
    let content_frames = view.frame_at(Tick(PPQ * 4)) as u64;
    let tail_seconds = 2.0;
    let expected_total_frames = content_frames + (tail_seconds * f64::from(rate)).round() as u64;

    let ref_samples =
        render_project_span(studio.project(), &temp.0, rate, 0, expected_total_frames);
    let ref_rms = rms(&ref_samples);
    assert!(ref_rms > 1e-3, "reference render must be non-silent");

    let report = studio
        .freeze_track(track_id, FreezeOptions::default())
        .expect("freeze_track should succeed");

    assert_eq!(report.track_id, track_id);
    assert!(
        report
            .rel_path
            .starts_with(&format!("media/freeze-track-{}-", track_id.0))
            && report.rel_path.ends_with(".wav"),
        "unexpected freeze WAV rel_path: {}",
        report.rel_path
    );
    assert_eq!(report.sample_rate, rate);
    assert_eq!(report.frames as u64, expected_total_frames);
    assert_eq!(report.bypassed_devices, 2);
    assert!(report.tail_ticks.0 > 0);
    assert!(report.peak > 1e-3);
    assert!(studio.is_track_frozen(track_id));
    validate_project(studio.project()).expect("frozen project must validate");

    let wav_path = temp.0.join(&report.rel_path);
    assert!(wav_path.is_file(), "frozen WAV must exist on disk");
    let (wav_rate, wav_channels, wav_format, wav_samples) = read_wav_f32(&wav_path);
    assert_eq!(wav_rate, rate);
    assert_eq!(wav_channels, 2);
    assert_eq!(wav_format, SampleFormat::Float32);
    assert_eq!(wav_samples.len(), ref_samples.len());

    let wav_rms = rms(&wav_samples);
    assert!(wav_rms > 1e-3, "frozen WAV must be non-silent");
    let wav_diff = max_abs_diff(&wav_samples, &ref_samples);
    assert!(
        wav_diff < 1e-5,
        "frozen WAV should match reference closely, got max_abs_diff={wav_diff}"
    );
    assert!(
        (wav_rms - ref_rms).abs() / ref_rms < 1e-5,
        "frozen WAV RMS parity failed: wav_rms={wav_rms} ref_rms={ref_rms}"
    );

    // Re-rendering the frozen project should also closely match the unfrozen reference.
    let frozen_mix = render_project_span(studio.project(), &temp.0, rate, 0, expected_total_frames);
    let frozen_mix_rms = rms(&frozen_mix);
    assert!(
        (frozen_mix_rms - ref_rms).abs() / ref_rms < 1e-2,
        "frozen track playback RMS parity failed: frozen={frozen_mix_rms} ref={ref_rms}"
    );

    // Original devices must be disabled, note clip removed, frozen audio clip added.
    assert!(!studio.project().device(synth_id).unwrap().enabled);
    assert!(!studio.project().device(gain_id).unwrap().enabled);
    assert_eq!(studio.project().track_note_clips(track_id).count(), 0);
    assert_eq!(studio.project().clips_on_track(track_id).count(), 1);
    assert_eq!(
        studio.statuses().get(&report.asset_id),
        Some(&AssetStatus::Ok)
    );

    let record_before_save = studio
        .frozen_track_record(track_id)
        .expect("frozen record must be present")
        .clone();
    assert_eq!(record_before_save.frozen_asset_id, report.asset_id);
    assert_eq!(record_before_save.frozen_clip_id, report.clip_id);
    assert_eq!(record_before_save.device_states.len(), 2);
    assert_eq!(record_before_save.original_note_clips.len(), 1);
    assert_eq!(record_before_save.original_note_clips[0].notes.len(), 4);

    // Single undo immediately reverses freeze in one step; single redo re-freezes.
    let undo_freeze = studio.undo();
    assert!(undo_freeze.changed);
    assert!(!studio.is_track_frozen(track_id));
    assert!(studio.frozen_track_record(track_id).is_none());
    assert!(studio.project().device(synth_id).unwrap().enabled);
    assert!(studio.project().device(gain_id).unwrap().enabled);
    assert_eq!(studio.project().track_note_clips(track_id).count(), 1);
    assert_eq!(studio.project().clips_on_track(track_id).count(), 0);

    let redo_freeze = studio.redo();
    assert!(redo_freeze.changed);
    assert!(studio.is_track_frozen(track_id));
    assert_eq!(
        studio.frozen_track_record(track_id),
        Some(&record_before_save)
    );

    // Persist to .purloom and reload cleanly via Studio::open_folder.
    let project_file = temp.0.join("project.purloom");
    save_atomic(studio.project(), &project_file).expect("save_atomic must succeed");

    let mut reloaded =
        Studio::open_folder(&temp.0, Services::headless()).expect("open_folder must succeed");
    assert!(reloaded.is_track_frozen(track_id));
    assert_eq!(
        reloaded.frozen_track_record(track_id),
        Some(&record_before_save)
    );
    assert_eq!(
        reloaded.statuses().get(&report.asset_id),
        Some(&AssetStatus::Ok)
    );

    let store = AssetStore::new(temp.0.clone(), DEFAULT_BUDGET_BYTES);
    let asset = reloaded.project().assets().get(&report.asset_id).unwrap();
    assert!(matches!(
        store.probe_asset(asset),
        AssetIntegrity::Ok { .. }
    ));

    // Unfreeze on the reloaded studio restores devices and notes cleanly.
    let unfreeze = reloaded
        .unfreeze_track(track_id)
        .expect("unfreeze_track should succeed");
    assert_eq!(unfreeze.track_id, track_id);
    assert_eq!(unfreeze.removed_clip_id, Some(report.clip_id));
    assert_eq!(unfreeze.removed_asset_id, Some(report.asset_id));
    assert_eq!(unfreeze.restored_devices, 2);
    assert_eq!(unfreeze.restored_note_clips.len(), 1);
    assert!(!reloaded.is_track_frozen(track_id));
    assert!(reloaded.frozen_track_record(track_id).is_none());
    assert!(reloaded.project().device(synth_id).unwrap().enabled);
    assert!(reloaded.project().device(gain_id).unwrap().enabled);
    assert!(reloaded
        .project()
        .track(track_id)
        .unwrap()
        .devices
        .iter()
        .all(|d| {
            d.inner.as_deref().is_none_or(|s| {
                s.panels
                    .iter()
                    .all(|p| p.name != FREEZE_SNAPSHOT_PANEL_NAME)
            })
        }));
    let restored_nc = reloaded
        .project()
        .track_note_clips(track_id)
        .next()
        .expect("restored note clip must exist");
    assert_eq!(restored_nc.notes().len(), 4);
    assert_eq!(reloaded.project().clips_on_track(track_id).count(), 0);
    validate_project(reloaded.project()).expect("unfrozen project must validate");

    let unfrozen_render =
        render_project_span(reloaded.project(), &temp.0, rate, 0, expected_total_frames);
    assert!(
        max_abs_diff(&unfrozen_render, &ref_samples) < 1e-5,
        "unfrozen track must render identically to original"
    );

    // Single undo after unfreeze toggles right back to frozen!
    let undo_unfreeze = reloaded.undo();
    assert!(undo_unfreeze.changed);
    assert!(reloaded.is_track_frozen(track_id));
    assert_eq!(
        reloaded.frozen_track_record(track_id),
        Some(&record_before_save)
    );
    assert!(!reloaded.project().device(synth_id).unwrap().enabled);
    assert!(!reloaded.project().device(gain_id).unwrap().enabled);
    assert_eq!(reloaded.project().clips_on_track(track_id).count(), 1);
    assert_eq!(reloaded.project().track_note_clips(track_id).count(), 0);

    // Single redo toggles back to unfrozen!
    let redo_unfreeze = reloaded.redo();
    assert!(redo_unfreeze.changed);
    assert!(!reloaded.is_track_frozen(track_id));
    assert!(reloaded.project().device(synth_id).unwrap().enabled);
    assert_eq!(reloaded.project().track_note_clips(track_id).count(), 1);
}

#[test]
fn bounce_range_in_place_new_track_and_replace_on_track_with_single_undo() {
    let temp = TempDir::new("bounce-range");
    let (mut studio, track_id, _synth_id, _gain_id, clip_id) =
        build_instrument_studio(temp.0.clone());

    let range_start = Tick(PPQ * 2);
    let range_end = Tick(PPQ * 4);
    let rate = studio.project().preferred_sample_rate();
    let view = studio.project().tempo_map().at_rate(rate).unwrap();
    let start_frame = view.frame_at(range_start);
    let range_frames = (view.frame_at(range_end) - start_frame) as u64;

    // Build exact reference of the [PPQ*2, PPQ*4) range isolated.
    let mut ref_proj = studio.project().snapshot();
    ref_proj
        .apply(Command::MoveNoteClip {
            id: clip_id,
            start: range_start,
        })
        .unwrap();
    ref_proj
        .apply(Command::ResizeNoteClip {
            id: clip_id,
            length: Tick(PPQ * 2),
        })
        .unwrap();
    ref_proj
        .apply(Command::SetNotes {
            clip: clip_id,
            notes: vec![
                NewNote {
                    start: Tick(0),
                    length: Tick(PPQ),
                    key: 67,
                    velocity: 114,
                },
                NewNote {
                    start: Tick(PPQ),
                    length: Tick(PPQ),
                    key: 72,
                    velocity: 96,
                },
            ],
        })
        .unwrap();
    let ref_range_samples =
        render_project_span(&ref_proj, &temp.0, rate, start_frame, range_frames);
    let ref_range_rms = rms(&ref_range_samples);
    assert!(ref_range_rms > 1e-3, "range reference must be non-silent");

    let snapshot_before_new = studio.project().snapshot();

    // Part A: BounceTarget::NewAudioTrack
    let new_track_report = studio
        .bounce_range_in_place(
            track_id,
            range_start,
            range_end,
            BounceTarget::NewAudioTrack {
                name: Some("Lead Slice".to_owned()),
            },
            FreezeOptions::default().with_tail_seconds(0.0),
        )
        .expect("bounce to NewAudioTrack should succeed");

    assert_eq!(new_track_report.source_track_id, track_id);
    assert_ne!(new_track_report.target_track_id, track_id);
    assert_eq!(new_track_report.replaced_clips, 0);
    assert_eq!(new_track_report.start_tick, range_start);
    assert_eq!(new_track_report.end_tick, range_end);
    assert_eq!(new_track_report.frames as u64, range_frames);
    assert_eq!(
        studio
            .project()
            .track(new_track_report.target_track_id)
            .unwrap()
            .name,
        "Lead Slice"
    );
    assert_eq!(
        studio
            .project()
            .clips_on_track(new_track_report.target_track_id)
            .count(),
        1
    );
    assert!(!studio.is_track_frozen(track_id));
    validate_project(studio.project()).expect("bounced new-track project must validate");

    let (_, _, fmt, bounced_new_samples) = read_wav_f32(&temp.0.join(&new_track_report.rel_path));
    assert_eq!(fmt, SampleFormat::Float32);
    assert_eq!(bounced_new_samples.len(), ref_range_samples.len());
    assert!(
        max_abs_diff(&bounced_new_samples, &ref_range_samples) < 1e-5,
        "NewAudioTrack bounce WAV must match exact range reference"
    );

    // Single undo cleanly reverts BounceTarget::NewAudioTrack.
    let undo_new = studio.undo();
    assert!(undo_new.changed);
    assert_eq!(
        studio.project().tracks().len(),
        snapshot_before_new.tracks().len()
    );
    assert_eq!(
        studio.project().clips().len(),
        snapshot_before_new.clips().len()
    );
    assert_eq!(
        studio.project().assets().len(),
        snapshot_before_new.assets().len()
    );
    assert!(studio
        .project()
        .track(new_track_report.target_track_id)
        .is_none());

    // Part B: BounceTarget::ReplaceOnTrack
    let replace_report = studio
        .bounce_range_in_place(
            track_id,
            range_start,
            range_end,
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default().with_tail_seconds(0.0),
        )
        .expect("bounce with ReplaceOnTrack should succeed");

    assert_eq!(replace_report.source_track_id, track_id);
    assert_eq!(replace_report.target_track_id, track_id);
    assert_eq!(replace_report.replaced_clips, 1);
    assert_eq!(replace_report.frames as u64, range_frames);
    assert!(!studio.is_track_frozen(track_id));
    validate_project(studio.project()).expect("ReplaceOnTrack project must validate");

    // Existing note clip was trimmed to [0, PPQ*2) with its first 2 notes preserved.
    let remaining_nc = studio
        .project()
        .track_note_clips(track_id)
        .next()
        .expect("left portion of note clip should survive");
    assert_eq!(remaining_nc.start, Tick(0));
    assert_eq!(remaining_nc.length, Tick(PPQ * 2));
    assert_eq!(remaining_nc.notes().len(), 2);

    // Bounced audio clip sits at [PPQ*2, PPQ*4) on the same track.
    let placed_audio = studio
        .project()
        .clips_on_track(track_id)
        .next()
        .expect("bounced audio clip must exist on track");
    assert_eq!(placed_audio.id, replace_report.clip_id);
    assert_eq!(placed_audio.start, range_start);
    assert_eq!(placed_audio.source_frames as u64, range_frames);

    let (_, _, _, bounced_replace_samples) = read_wav_f32(&temp.0.join(&replace_report.rel_path));
    assert!(
        max_abs_diff(&bounced_replace_samples, &ref_range_samples) < 1e-5,
        "ReplaceOnTrack bounce WAV must match exact range reference"
    );

    // Single undo cleanly reverts BounceTarget::ReplaceOnTrack.
    let undo_replace = studio.undo();
    assert!(undo_replace.changed);
    assert_eq!(studio.project().clips_on_track(track_id).count(), 0);
    let reverted_nc = studio
        .project()
        .track_note_clips(track_id)
        .next()
        .expect("original note clip must be restored");
    assert_eq!(reverted_nc.start, Tick(0));
    assert_eq!(reverted_nc.length, Tick(PPQ * 4));
    assert_eq!(reverted_nc.notes().len(), 4);
    validate_project(studio.project()).expect("reverted project must validate");
}

#[test]
fn freeze_and_bounce_error_handling() {
    let temp = TempDir::new("freeze-errors");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );

    // Missing track
    let missing = TrackId(9999);
    assert_eq!(
        studio.freeze_track(missing, FreezeOptions::default()),
        Err(FreezeError::MissingTrack(missing))
    );
    assert_eq!(
        studio.unfreeze_track(missing),
        Err(FreezeError::MissingTrack(missing))
    );

    // Empty track refusal (no clips)
    let empty_applied = studio.commit(Command::AddTrack {
        name: "Empty".to_owned(),
    });
    let empty_track = TrackId(empty_applied.changes.created[0]);
    assert_eq!(
        studio.freeze_track(empty_track, FreezeOptions::default()),
        Err(FreezeError::EmptyTrack(empty_track))
    );
    assert_eq!(
        studio.bounce_range_in_place(
            empty_track,
            Tick(0),
            Tick(PPQ * 2),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default(),
        ),
        Err(FreezeError::EmptyTrack(empty_track))
    );

    // Empty note clip (0 notes) still counts as empty track
    studio.commit(Command::AddNoteClip {
        track: empty_track,
        start: Tick(0),
        length: Tick(PPQ * 2),
    });
    assert_eq!(
        studio.freeze_track(empty_track, FreezeOptions::default()),
        Err(FreezeError::EmptyTrack(empty_track))
    );

    // Unfreeze non-frozen track
    assert_eq!(
        studio.unfreeze_track(empty_track),
        Err(FreezeError::NotFrozen(empty_track))
    );

    // Invalid ranges (start == end, start > end, negative start)
    assert_eq!(
        studio.bounce_range_in_place(
            empty_track,
            Tick(PPQ),
            Tick(PPQ),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default(),
        ),
        Err(FreezeError::InvalidRange {
            start: Tick(PPQ),
            end: Tick(PPQ),
        })
    );
    assert_eq!(
        studio.bounce_range_in_place(
            empty_track,
            Tick(PPQ * 2),
            Tick(PPQ),
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default(),
        ),
        Err(FreezeError::InvalidRange {
            start: Tick(PPQ * 2),
            end: Tick(PPQ),
        })
    );
    assert_eq!(
        studio.bounce_range_in_place(
            empty_track,
            Tick(-1),
            Tick(PPQ),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default(),
        ),
        Err(FreezeError::InvalidRange {
            start: Tick(-1),
            end: Tick(PPQ),
        })
    );

    // Double-freeze refusal & invalid options
    let (mut inst_studio, inst_track, _, _, _) = build_instrument_studio(temp.0.join("inst"));
    fs::create_dir_all(temp.0.join("inst")).unwrap();

    assert!(matches!(
        inst_studio.freeze_track(inst_track, FreezeOptions::default().with_tail_seconds(-1.0)),
        Err(FreezeError::InvalidOptions(_))
    ));
    assert!(matches!(
        inst_studio.freeze_track(inst_track, FreezeOptions::default().with_sample_rate(1_000)),
        Err(FreezeError::InvalidOptions(_))
    ));

    inst_studio
        .freeze_track(inst_track, FreezeOptions::default().with_tail_seconds(0.25))
        .expect("first freeze must succeed");
    assert_eq!(
        inst_studio.freeze_track(inst_track, FreezeOptions::default()),
        Err(FreezeError::AlreadyFrozen(inst_track))
    );
    assert_eq!(
        inst_studio.bounce_range_in_place(
            inst_track,
            Tick(0),
            Tick(PPQ * 2),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default(),
        ),
        Err(FreezeError::AlreadyFrozen(inst_track))
    );
}

#[test]
fn bounce_inside_a_sustained_note_matches_the_same_frames_of_the_full_take() {
    let temp = TempDir::new("bounce-sustain");
    let (mut studio, track, _, _, _) = build_instrument_studio(temp.0.clone());
    let rate = studio.project().preferred_sample_rate();
    let view = studio.project().tempo_map().at_rate(rate).unwrap();
    let start = Tick(PPQ / 3);
    let end = Tick(PPQ * 2 / 3);
    let lo = view.frame_at(start) as usize;
    let hi = view.frame_at(end) as usize;
    let full = render_project_span(studio.project(), &temp.0, rate, 0, hi as u64);
    let reference = &full[lo * 2..];
    assert!(rms(reference) > 1e-3);
    let report = studio
        .bounce_range_in_place(
            track,
            start,
            end,
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default().with_tail_seconds(0.0),
        )
        .unwrap();
    let (_, _, _, wav) = read_wav_f32(&temp.0.join(report.rel_path));
    assert_eq!(wav.len(), reference.len());
    assert!(
        max_abs_diff(&wav, reference) < 1e-5,
        "sustain differs by {}",
        max_abs_diff(&wav, reference)
    );
}

fn hosted_print(studio: &mut Studio, track: TrackId, spec: purloom_engine::WorkerPluginSpec) {
    let key = "test.print.fx";
    let descriptor =
        purloom_engine::make_mock_descriptor(71, key, purloom_engine::PluginFormat::Clap, 0);
    studio.set_plugin_worker_spec(key.to_owned(), spec);
    studio
        .insert_external_plugin(71, track, descriptor)
        .unwrap();
}

#[test]
fn bounce_hosted_new_track_bakes_the_wet_signal_and_keeps_the_source_undoable() {
    use purloom_engine::WorkerPluginSpec;
    for (spec, gain) in [
        (WorkerPluginSpec::Gain(0.25), 0.25),
        (WorkerPluginSpec::DelayLatency(4355), 1.0),
    ] {
        let temp = TempDir::new("bounce-printed");
        let (mut studio, track, _, _, _) = build_instrument_studio(temp.0.clone());
        let rate = studio.project().preferred_sample_rate();
        let view = studio.project().tempo_map().at_rate(rate).unwrap();
        let start = Tick(PPQ / 3);
        let end = Tick(PPQ * 2 / 3);
        let lo = view.frame_at(start) as usize;
        let hi = view.frame_at(end) as usize;
        let full = render_project_span(studio.project(), &temp.0, rate, 0, hi as u64);
        let reference = full[lo * 2..].iter().map(|x| x * gain).collect::<Vec<_>>();
        assert!(rms(&reference) > 1e-4);
        hosted_print(&mut studio, track, spec);
        let before = studio.project().tracks().len();
        let result = studio
            .bounce_range_in_place(
                track,
                start,
                end,
                BounceTarget::NewAudioTrack { name: None },
                FreezeOptions::default().with_tail_seconds(0.0),
            )
            .unwrap();
        let (_, _, _, wav) = read_wav_f32(&temp.0.join(&result.rel_path));
        assert_eq!(wav.len(), reference.len());
        assert!(
            max_abs_diff(&wav, &reference) < 1e-5,
            "bounced FX delta {}",
            max_abs_diff(&wav, &reference)
        );
        assert_eq!(studio.project().tracks().len(), before + 1);
        assert!(studio.undo().changed);
        assert_eq!(studio.project().tracks().len(), before);
        assert!(studio.redo().changed);
        assert_eq!(studio.project().tracks().len(), before + 1);
        assert!(studio.remove_external_plugin(71));
        validate_project(studio.project()).unwrap();
    }
}

#[test]
fn bounce_hosted_fault_does_not_create_a_dry_clip_or_leave_media() {
    let temp = TempDir::new("bounce-fault");
    let (mut studio, track, _, _, _) = build_instrument_studio(temp.0.clone());
    hosted_print(
        &mut studio,
        track,
        purloom_engine::WorkerPluginSpec::EmitNanOnBlock(1),
    );
    let before = studio.project().tracks().len();
    let r = studio.bounce_range_in_place(
        track,
        Tick(0),
        Tick(PPQ),
        BounceTarget::NewAudioTrack { name: None },
        FreezeOptions::default().with_tail_seconds(0.0),
    );
    assert!(
        matches!(r, Err(FreezeError::Render(_) | FreezeError::Io(_))),
        "{r:?}"
    );
    assert_eq!(studio.project().tracks().len(), before);
    let media = temp.0.join("media");
    assert!(!media.exists() || fs::read_dir(media).unwrap().next().is_none());
    assert!(studio.remove_external_plugin(71));
}

#[test]
fn freeze_hosted_without_a_restorable_bypass_preserves_the_live_project_and_points_to_bounce() {
    let temp = TempDir::new("freeze-hosted");
    let (mut studio, track, _, _, _) = build_instrument_studio(temp.0.clone());
    hosted_print(
        &mut studio,
        track,
        purloom_engine::WorkerPluginSpec::Gain(0.25),
    );
    let r = studio.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0));
    assert!(
        matches!(&r, Err(FreezeError::InvalidOptions(text)) if text.contains("并轨")),
        "{r:?}"
    );
    assert!(!studio.is_track_frozen(track));
    let media = temp.0.join("media");
    assert!(!media.exists() || fs::read_dir(media).unwrap().next().is_none());
    assert!(studio.remove_external_plugin(71));
}
