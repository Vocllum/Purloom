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

#[path = "frozen_print_edges.rs"]
mod frozen_print_edges;
#[path = "loop_print.rs"]
mod loop_print;
#[path = "note_take_print.rs"]
mod note_take_print;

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
    let (mut studio, track_id, _synth_id, gain_id, clip_id) =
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
    let mut dry_ref = ref_proj.snapshot();
    dry_ref
        .apply(Command::RemoveDevice { id: gain_id })
        .unwrap();
    let dry = render_project_span(&dry_ref, &temp.0, rate, start_frame, range_frames);
    assert!(max_abs_diff(&dry, &ref_range_samples) > 1e-3);
    assert_eq!(bounced_replace_samples.len(), dry.len());
    assert!(
        max_abs_diff(&bounced_replace_samples, &dry) < 1e-5,
        "ReplaceOnTrack WAV must match the exact pre-FX instrument range"
    );

    let mut replay = studio.project().snapshot();
    replay
        .apply(Command::RemoveNoteClip {
            id: remaining_nc.id,
        })
        .unwrap();
    replay
        .apply(Command::SetEdgeFades(purloom_core::EdgeFades {
            length_us: 0,
            mode: purloom_core::EdgeFadeMode::OnDemand,
        }))
        .unwrap();
    let wet = render_project_span(&replay, &temp.0, rate, start_frame, range_frames);
    assert_eq!(wet.len(), ref_range_samples.len());
    assert!(
        max_abs_diff(&wet, &ref_range_samples) < 1e-5,
        "ReplaceOnTrack playback must match the exact wet range with its original effects"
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

pub(super) fn hosted_print(
    studio: &mut Studio,
    track: TrackId,
    spec: purloom_engine::WorkerPluginSpec,
) {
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

fn add_print_reference(studio: &mut Studio, track: TrackId, folder: &Path) -> ClipId {
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    let rate = studio.project().preferred_sample_rate();
    let path = folder.join("source.wav");
    let samples = vec![0.125; 4_096];
    fs::write(
        &path,
        encode_wav(&samples, 1, rate, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imported = import_wav_into(folder, &path, studio.project()).unwrap();
    assert!(studio.commit(imported.add_asset()).changed);
    let asset = *studio.project().assets().keys().next().unwrap();
    studio
        .create_audio_clip(track, asset, Tick(0), 0, samples.len() as i64)
        .unwrap()
}

#[test]
fn mute_audio_clip_distant_tail_does_not_lengthen_a_print_or_create_an_empty_freeze() {
    let temp = TempDir::new("muted-tail");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vocal".into(),
            })
            .changes
            .created[0],
    );
    let first = add_print_reference(&mut studio, track, &temp.0);
    let first_end = studio.project().clip_end(first).unwrap();
    let asset = studio.project().clips()[&first].asset;
    let tail = studio
        .create_audio_clip(track, asset, Tick(PPQ * 32), 0, 4096)
        .unwrap();
    let mix = purloom_core::ClipMixProps {
        muted: true,
        ..Default::default()
    };
    assert!(studio.set_clip_mix_props(tail, Some(mix)).changed);
    let report = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    assert_eq!(report.start_tick, Tick::ZERO);
    assert_eq!(report.content_end_tick, first_end);
    assert_eq!(
        studio
            .frozen_track_record(track)
            .unwrap()
            .original_audio_clips
            .len(),
        2
    );
    studio.unfreeze_track(track).unwrap();
    let early = studio
        .project()
        .clips_on_track(track)
        .find(|clip| clip.start == Tick::ZERO)
        .unwrap()
        .id;
    assert!(studio.set_clip_mix_props(early, Some(mix)).changed);
    let before = print_media(&temp.0);
    let project = studio.project().snapshot();
    let empty = studio.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0));
    assert!(matches!(empty, Err(FreezeError::EmptyTrack(id)) if id == track));
    assert!(print_media(&temp.0) == before);
    assert_eq!(studio.project(), &project);
}

#[test]
fn mute_audio_clip_survives_freeze_reopen_and_thaw_without_affecting_its_neighbor() {
    let temp = TempDir::new("mute-freeze");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vocal".into(),
            })
            .changes
            .created[0],
    );
    let first = add_print_reference(&mut studio, track, &temp.0);
    let asset = studio.project().clips()[&first].asset;
    let rate = studio.project().preferred_sample_rate();
    let beat = studio
        .project()
        .tempo_map()
        .at_rate(rate)
        .unwrap()
        .frame_at(Tick(PPQ));
    studio
        .create_audio_clip(track, asset, Tick(PPQ), 0, 4096)
        .unwrap();
    let mix = purloom_core::ClipMixProps {
        muted: true,
        gain_db: -4.5,
        reverse: true,
        ..Default::default()
    };
    assert!(studio.set_clip_mix_props(first, Some(mix)).changed);
    let render =
        |s: &Studio| render_project_span(s.project(), &temp.0, rate, 0, beat as u64 + 4096);
    let check = |y: &[f32]| {
        assert!(rms(&y[256..8064]) < 1e-7);
        assert!(rms(&y[2 * beat as usize + 256..2 * beat as usize + 8064]) > 0.05);
    };
    let dry = render(&studio);
    check(&dry);
    studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let record = studio.frozen_track_record(track).unwrap().clone();
    assert_eq!(
        record
            .original_audio_clips
            .iter()
            .find(|clip| clip.original_clip_id == first)
            .unwrap()
            .mix_props,
        Some(mix)
    );
    check(&render(&studio));
    let file = temp.0.join("project.purloom");
    save_atomic(studio.project(), &file).unwrap();
    let mut restored = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert_eq!(restored.frozen_track_record(track), Some(&record));
    let suite = restored
        .project()
        .device(record.snapshot_device_id)
        .unwrap()
        .inner
        .as_deref()
        .unwrap();
    assert!(suite
        .panels
        .iter()
        .all(|panel| panel.name != FREEZE_SNAPSHOT_PANEL_NAME));
    restored.unfreeze_track(track).unwrap();
    let first_copy = restored
        .project()
        .clips_on_track(track)
        .find(|c| c.start == Tick(0))
        .unwrap()
        .id;
    assert_eq!(restored.project().clips_on_track(track).count(), 2);
    assert_eq!(restored.clip_mix_props(first_copy), mix);
    assert_eq!(render(&restored), dry);
    assert!(restored.undo().changed);
    assert!(restored.is_track_frozen(track));
    assert!(restored.redo().changed);
    assert_eq!(render(&restored), dry);
    let unmuted = purloom_core::ClipMixProps {
        muted: false,
        ..mix
    };
    assert!(
        restored
            .set_clip_mix_props(first_copy, Some(unmuted))
            .changed
    );
    let audible = render(&restored);
    assert!(rms(&audible[256..8064]) > 0.025);
    assert_eq!(audible[2 * beat as usize..], dry[2 * beat as usize..]);
}

fn print_media(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let media = folder.join("media");
    if !media.exists() {
        return BTreeMap::new();
    }
    fs::read_dir(media)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect()
}

#[test]
fn same_track_print_refuses_to_replace_notes_without_an_instrument() {
    let temp = TempDir::new("unvoiced-notes");
    let (mut studio, track, synth, gain, notes) = build_instrument_studio(temp.0.clone());
    assert!(studio.commit(Command::RemoveDevice { id: synth }).changed);
    assert!(studio.commit(Command::RemoveDevice { id: gain }).changed);
    let revision = studio.revision();
    let undo = studio.history().undo_len();
    let before = studio.project().snapshot();
    let result = studio.bounce_range_in_place(
        track,
        Tick(0),
        Tick(4 * PPQ),
        BounceTarget::ReplaceOnTrack,
        FreezeOptions::default().with_tail_seconds(0.0),
    );
    assert!(
        matches!(&result, Err(FreezeError::InvalidOptions(text)) if text.contains("MIDI")),
        "no instrument, note clip retained={}: {result:?}",
        studio.project().note_clip(notes).is_some()
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.revision(), revision);
    assert_eq!(studio.history().undo_len(), undo);
    assert!(print_media(&temp.0).is_empty());

    let other = studio
        .create_note_clip(track, Tick(PPQ * 4), Tick(PPQ))
        .unwrap();
    assert!(studio.consolidate_clips(&[notes, other], None).changed);
    assert_eq!(
        studio
            .project()
            .track_note_clips(track)
            .next()
            .unwrap()
            .notes()
            .len(),
        4
    );
}

#[test]
fn same_track_print_preserves_mixed_selection_if_the_note_path_is_broken() {
    for case in [
        "gain only",
        "bypassed",
        "event filter",
        "empty sampler",
        "broken in",
        "broken out",
    ] {
        let temp = TempDir::new("mixed-no-source");
        let (mut studio, track, synth, _, notes) = build_instrument_studio(temp.0.clone());
        match case {
            "bypassed" => assert!(
                studio
                    .commit(Command::SetDeviceEnabled {
                        id: synth,
                        enabled: false,
                    })
                    .changed
            ),
            "broken in" | "broken out" => {
                let suite = studio
                    .project()
                    .device(synth)
                    .unwrap()
                    .inner
                    .as_deref()
                    .unwrap();
                let id = suite
                    .wires
                    .iter()
                    .find(|wire| {
                        if case == "broken in" {
                            wire.from.node.is_none()
                        } else {
                            wire.to.node.is_none()
                        }
                    })
                    .unwrap()
                    .id;
                assert!(studio.commit(Command::Disconnect { id }).changed);
            }
            _ => {
                assert!(studio.commit(Command::RemoveDevice { id: synth }).changed);
                if matches!(case, "event filter" | "empty sampler") {
                    assert!(
                        studio
                            .commit(Command::AddDevice {
                                track,
                                position: 0,
                                kind: ModuleKind::new(if case == "event filter" {
                                    "purloom.keyfilter"
                                } else {
                                    purloom_devices::SAMPLER_KIND
                                })
                                .unwrap(),
                                module_version: 1,
                                enabled: true,
                                params: BTreeMap::new(),
                            })
                            .changed
                    );
                }
            }
        }
        let audio = add_print_reference(&mut studio, track, &temp.0);
        let before = studio.project().snapshot();
        let revision = studio.revision();
        let undo = studio.history().undo_len();
        let media = print_media(&temp.0);
        let rate = before.preferred_sample_rate();
        let reference = render_project_span(&before, &temp.0, rate, 0, 8_192);
        assert!(rms(&reference[..4_096 * 2]) > 1e-4, "{case}");
        assert!(rms(&reference[4_096 * 2..]) < 1e-7, "{case}");
        let edit = studio.consolidate_clips(&[notes, audio], None);
        assert!(
            !edit.changed
                && edit
                    .message
                    .as_deref()
                    .is_some_and(|text| text.contains("MIDI")),
            "{case}: note clip retained={}: {edit:?}",
            studio.project().note_clip(notes).is_some()
        );
        assert_eq!(studio.project(), &before);
        assert_eq!(studio.revision(), revision);
        assert_eq!(studio.history().undo_len(), undo);
        assert!(print_media(&temp.0) == media);

        assert!(studio.consolidate_clips(&[audio], None).changed);
        assert_eq!(studio.project().note_clips(), before.note_clips());
    }
}

#[test]
fn same_track_print_allows_an_intentionally_silent_instrument() {
    use purloom_app::studio::NoteExprField;
    let temp = TempDir::new("notes-intentionally-silent");
    let (mut studio, track, _, _, clip) = build_instrument_studio(temp.0.clone());
    let ids = studio
        .project()
        .note_clip(clip)
        .unwrap()
        .notes()
        .iter()
        .map(|n| n.id)
        .collect::<Vec<_>>();
    assert!(
        studio
            .set_notes_expression_field(clip, &ids, NoteExprField::Chance(0.0))
            .changed
    );
    let report = studio
        .bounce_range_in_place(
            track,
            Tick(0),
            Tick(4 * PPQ),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default().with_tail_seconds(0.0),
        )
        .unwrap();
    assert_eq!(report.replaced_clips, 1);
    assert_eq!(report.peak, 0.0);
    assert!(studio.undo().changed);
    assert_eq!(studio.clip_note_expressions(clip).len(), 4);
    assert!(studio
        .clip_note_expressions(clip)
        .iter()
        .all(|(_, expr)| expr.chance == 0.0));
}

#[test]
fn same_track_print_accepts_a_live_nested_kit_but_not_a_missing_sample() {
    let temp = TempDir::new("two-pad-kit");
    let mut studio = Studio::create_starter(temp.0.clone(), Services::headless()).unwrap();
    let before = studio.project().snapshot();
    let drums = before.tracks().iter().find(|t| t.name == "Drums").unwrap();
    let target = drums.id;
    let options = FreezeOptions::default().with_tail_seconds(0.0);
    let result = studio
        .bounce_range_in_place(
            target,
            Tick(0),
            Tick(2 * PPQ),
            BounceTarget::ReplaceOnTrack,
            options,
        )
        .unwrap();
    let (_, _, _, pcm) = read_wav_f32(&temp.0.join(&result.rel_path));
    let beat = before
        .tempo_map()
        .at_rate(result.sample_rate)
        .unwrap()
        .frame_at(Tick(PPQ)) as usize;
    assert!(rms(&pcm[..2 * beat]) > 1e-3);
    assert!(rms(&pcm[2 * beat..]) > 1e-3);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().note_clips(), before.note_clips());

    let kit = drums.devices[0].inner.as_ref().unwrap();
    let first_pad = kit.nodes[0].inner.as_ref().unwrap();
    let sample = first_pad
        .nodes
        .iter()
        .find_map(|node| node.assets.values().next())
        .unwrap();
    fs::rename(
        temp.0.join(&before.assets()[sample].rel_path),
        temp.0.join("unplugged.wav"),
    )
    .unwrap();
    let media = print_media(&temp.0);
    let original = studio.project().snapshot();
    let redo = studio.history().redo_len();
    let refused = studio.bounce_range_in_place(
        target,
        Tick(0),
        Tick(2 * PPQ),
        BounceTarget::ReplaceOnTrack,
        options,
    );
    assert!(
        matches!(refused, Err(FreezeError::Render(_))),
        "{refused:?}"
    );
    assert_eq!(studio.project(), &original);
    assert_eq!(studio.history().redo_len(), redo);
    assert!(print_media(&temp.0) == media);
}

enum DisconnectedInput {
    Missing,
    MutedMissing,
    MutedChanged,
}

fn with_missing_wav(check: impl FnOnce(&mut Studio, TrackId, [ClipId; 2])) {
    with_disconnected_input(DisconnectedInput::Missing, check);
}

fn with_disconnected_input(
    source: DisconnectedInput,
    check: impl FnOnce(&mut Studio, TrackId, [ClipId; 2]),
) {
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};

    let temp = TempDir::new("partial-audio");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Two takes".into(),
            })
            .changes
            .created[0],
    );
    let first = add_print_reference(&mut studio, track, &temp.0);
    let rate = studio.project().preferred_sample_rate();
    let src = temp.0.join("second.wav");
    fs::write(
        &src,
        encode_wav(&[0.25; 4096], 1, rate, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let import = import_wav_into(&temp.0, &src, studio.project()).unwrap();
    let add = studio.commit(import.add_asset());
    assert!(add.changed);
    let asset = purloom_core::AssetId(add.changes.created[0]);
    let second = studio
        .create_audio_clip(track, asset, Tick(PPQ), 0, 4096)
        .unwrap();
    let project = studio.project().snapshot();
    let later = project
        .tempo_map()
        .at_rate(rate)
        .unwrap()
        .frame_at(Tick(PPQ));
    assert!(rms(&render_project_span(&project, &temp.0, rate, later, 4096)) > 0.1);
    let source_path = temp.0.join(&project.assets()[&asset].rel_path);
    fs::rename(&source_path, temp.0.join("disconnected.wav")).unwrap();
    if matches!(source, DisconnectedInput::MutedChanged) {
        fs::write(
            &source_path,
            encode_wav(&[-0.25; 4096], 1, rate, OutputFormat::Float32, Dither::None).unwrap(),
        )
        .unwrap();
    }
    if !matches!(source, DisconnectedInput::Missing) {
        let mix = purloom_core::ClipMixProps {
            muted: true,
            ..Default::default()
        };
        assert!(studio.set_clip_mix_props(second, Some(mix)).changed);
    }
    let project = studio.project().snapshot();
    assert!(rms(&render_project_span(&project, &temp.0, rate, 0, 4096)) > 0.01);
    assert!(rms(&render_project_span(&project, &temp.0, rate, later, 4096)) < 1e-7);
    let before = print_media(&temp.0);
    let revision = studio.revision();
    let undo = studio.history().undo_len();
    let redo = studio.history().redo_len();
    check(&mut studio, track, [first, second]);
    assert_eq!(studio.project(), &project);
    assert_eq!(studio.revision(), revision);
    assert_eq!(studio.history().undo_len(), undo);
    assert_eq!(studio.history().redo_len(), redo);
    assert!(!studio.is_track_frozen(track));
    assert!(print_media(&temp.0) == before);
}

#[test]
fn missing_wav_blocks_partial_audio_replacement() {
    with_missing_wav(|studio, track, _| {
        let result = studio.bounce_range_in_place(
            track,
            Tick(0),
            Tick(2 * PPQ),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default().with_tail_seconds(0.0),
        );
        assert!(
            matches!(&result, Err(FreezeError::Render(msg)) if msg.contains("素材")),
            "{result:?}"
        );
    });
}

#[test]
fn missing_wav_blocks_partial_audio_consolidation() {
    with_missing_wav(|studio, _, clips| {
        let edit = studio.consolidate_clips(&clips, None);
        assert!(
            !edit.changed && edit.message.as_deref().is_some_and(|s| s.contains("素材")),
            "{edit:?}"
        );
    });
}

#[test]
fn missing_wav_blocks_partial_whole_track_bounce() {
    with_missing_wav(|studio, track, _| {
        let edit = studio.bounce_selection_or_track(track, &[], None);
        assert!(
            !edit.changed && edit.message.as_deref().is_some_and(|s| s.contains("素材")),
            "{edit:?}"
        );
    });
}

#[test]
fn mute_audio_clip_offline_original_cannot_trap_a_track_in_freeze() {
    for loss in [
        DisconnectedInput::MutedMissing,
        DisconnectedInput::MutedChanged,
    ] {
        with_disconnected_input(loss, |studio, track, _| {
            let result =
                studio.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0));
            assert!(
                matches!(&result, Err(FreezeError::Render(msg)) if msg.contains("素材")),
                "{result:?}"
            );
        });
    }
}

#[test]
fn mute_audio_clip_offline_original_cannot_be_discarded_by_a_replacement() {
    with_disconnected_input(DisconnectedInput::MutedMissing, |studio, track, _| {
        let result = studio.bounce_range_in_place(
            track,
            Tick(0),
            Tick(2 * PPQ),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default().with_tail_seconds(0.0),
        );
        assert!(
            matches!(&result, Err(FreezeError::Render(msg)) if msg.contains("素材")),
            "{result:?}"
        );
    });
}

#[test]
fn mute_audio_clip_changed_original_cannot_be_discarded_by_consolidation() {
    with_disconnected_input(DisconnectedInput::MutedChanged, |studio, _, clips| {
        let edit = studio.consolidate_clips(&clips, None);
        assert!(
            !edit.changed && edit.message.as_deref().is_some_and(|s| s.contains("素材")),
            "{edit:?}"
        );
    });
}

#[test]
fn missing_wav_blocks_partial_freeze() {
    with_missing_wav(|studio, track, _| {
        let result = studio.freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0));
        assert!(
            matches!(&result, Err(FreezeError::Render(msg)) if msg.contains("素材")),
            "{result:?}"
        );
    });
}

fn check_instrument_print(mixed: bool, automated: bool) {
    use purloom_core::{Addr, EdgeFadeMode, EdgeFades, LanePoint, Shape, Target};
    let temp = TempDir::new("print-synth-before-effects");
    let (mut studio, track, synth, gain, notes) = build_instrument_studio(temp.0.clone());
    let _ = studio.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        mode: EdgeFadeMode::OnDemand,
    }));
    let audio = mixed.then(|| add_print_reference(&mut studio, track, &temp.0));
    let mut dry_reference = studio.project().snapshot();
    dry_reference
        .apply(Command::RemoveDevice { id: gain })
        .unwrap();
    if automated {
        let ramp = |device, key: &str, lo, hi| Command::AddLane {
            target: Target::Param(Addr {
                device,
                key: ParamKey::new(key).unwrap(),
            }),
            points: vec![
                LanePoint {
                    tick: Tick(0),
                    value: lo,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(PPQ * 4),
                    value: hi,
                    shape: Shape::Linear,
                },
            ],
        };
        let filter = ramp(synth, "cutoff", 0.25, 0.92);
        dry_reference.apply(filter.clone()).unwrap();
        assert!(studio.commit(filter).changed);
        assert!(studio.commit(ramp(gain, "gain_db", 0.7, 0.81)).changed);
    }
    let before = studio.project().snapshot();
    let rate = before.preferred_sample_rate();
    let frames = before
        .tempo_map()
        .at_rate(rate)
        .unwrap()
        .frame_at(Tick(PPQ * 4)) as u64;
    let render = |p: &Project| render_project_span(p, &temp.0, rate, 0, frames);
    let once = render(&before);
    let dry = render(&dry_reference);
    assert!(rms(&once) > 1e-4 && max_abs_diff(&once, &dry) > 1e-3);
    let undo = studio.history().undo_len();
    let asset = if let Some(audio) = audio {
        let edit = studio.consolidate_clips(&[notes, audio], None);
        assert!(edit.changed, "{edit:?}");
        studio.project().clips_on_track(track).next().unwrap().asset
    } else {
        studio
            .bounce_range_in_place(
                track,
                Tick(0),
                Tick(PPQ * 4),
                BounceTarget::ReplaceOnTrack,
                FreezeOptions::default().with_tail_seconds(0.0),
            )
            .unwrap()
            .asset_id
    };
    assert_eq!(studio.project().track(track), before.track(track));
    assert_eq!(studio.project().lanes(), before.lanes());
    assert!(studio.project().note_clip(notes).is_none());
    assert_eq!(studio.history().undo_len(), undo + 1);
    let printed = read_wav_f32(&temp.0.join(&studio.project().assets()[&asset].rel_path)).3;
    let actual = render(studio.project());
    assert_eq!(printed.len(), dry.len());
    assert_eq!(actual.len(), once.len());
    let raw_err = max_abs_diff(&printed, &dry);
    let replay_err = max_abs_diff(&actual, &once);
    assert!(raw_err < 1e-5 && replay_err < 1e-5,
            "mixed={mixed}, automated={automated}: dry file delta {raw_err}, one-pass FX delta {replay_err}");
    assert!(studio.undo().changed);
    assert_eq!(before.note_clips(), studio.project().note_clips());
    assert_eq!(before.clips(), studio.project().clips());
    assert_eq!(before.lanes(), studio.project().lanes());
    assert!(studio.redo().changed);
    save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
    let reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert_eq!(reopened.statuses().get(&asset), Some(&AssetStatus::Ok));
    let replay = render(reopened.project());
    assert_eq!(replay.len(), once.len());
    assert!(max_abs_diff(&replay, &once) < 1e-5);
}

#[test]
fn same_track_fx_notes_print_keeps_the_live_gain_once() {
    check_instrument_print(false, false);
}

#[test]
fn same_track_fx_mixed_print_keeps_the_live_gain_once() {
    check_instrument_print(true, false);
}

#[test]
fn same_track_fx_print_bakes_only_source_automation() {
    check_instrument_print(true, true);
}

#[test]
fn same_track_fx_does_not_move_a_source_across_an_effect() {
    let temp = TempDir::new("split-chain");
    let (mut studio, track, _, gain, notes) = build_instrument_studio(temp.0.clone());
    assert!(
        studio
            .commit(Command::MoveDevice {
                id: gain,
                track,
                position: 0
            })
            .changed
    );
    let audio = add_print_reference(&mut studio, track, &temp.0);
    let before = studio.project().snapshot();
    let undo = studio.history().undo_len();
    let media = print_media(&temp.0);
    let result = studio.bounce_range_in_place(
        track,
        Tick(0),
        Tick(PPQ * 4),
        BounceTarget::ReplaceOnTrack,
        FreezeOptions::default().with_tail_seconds(0.0),
    );
    assert!(
        matches!(&result, Err(FreezeError::InvalidOptions(text)) if text.contains("新音轨")),
        "{result:?}"
    );
    let edit = studio.consolidate_clips(&[notes, audio], None);
    assert!(
        !edit.changed
            && edit
                .message
                .as_deref()
                .is_some_and(|msg| msg.contains("新音轨")),
        "{edit:?}"
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.history().undo_len(), undo);
    assert!(print_media(&temp.0) == media);
}

#[derive(Clone, Copy)]
enum OriginalLoss {
    AssetRemoved,
    MovedAway,
    DifferentPcm,
}

fn check_unfreeze_needs_original(loss: OriginalLoss) {
    let temp = TempDir::new("restore-original");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vocal".into(),
            })
            .changes
            .created[0],
    );
    let clip = add_print_reference(&mut studio, track, &temp.0);
    let asset = studio.project().clips()[&clip].asset;
    let path = temp.0.join(&studio.project().assets()[&asset].rel_path);
    let original = fs::read(&path).unwrap();
    let rate = studio.project().preferred_sample_rate();
    let render = |project: &Project| render_project_span(project, &temp.0, rate, 0, 4096);
    let dry = render(studio.project());
    assert!(rms(&dry) > 0.05);

    let print = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let record = studio.frozen_track_record(track).unwrap().clone();
    assert_eq!(record.original_audio_clips[0].asset, asset);
    let moved = temp.0.join("moved-original.wav");
    match loss {
        OriginalLoss::AssetRemoved => {
            assert!(studio.commit(Command::RemoveAsset { id: asset }).changed);
            assert!(!studio.project().assets().contains_key(&asset));
        }
        OriginalLoss::MovedAway => fs::rename(&path, &moved).unwrap(),
        OriginalLoss::DifferentPcm => {
            let mut changed = original.clone();
            let last = changed.len() - 4;
            changed[last..].copy_from_slice(&(-0.75_f32).to_le_bytes());
            fs::write(&path, &changed).unwrap();
            let (hz, channels, format, samples) = read_wav_f32(&path);
            assert_eq!((hz, channels, format), (rate, 1, SampleFormat::Float32));
            assert_eq!(samples.len(), 4096);
            assert_eq!(samples.last(), Some(&-0.75));
        }
    }
    let project = studio.project().snapshot();
    let undo = studio.history().undo_len();
    let redo = studio.history().redo_len();
    let revision = studio.revision();
    let media = print_media(&temp.0);
    let frozen = render(&project);
    assert!(rms(&frozen) > 0.05);
    let result = studio.unfreeze_track(track);
    assert!(
        result.is_err(),
        "unfreeze removed the playable print: {result:?}"
    );
    assert_eq!(studio.project(), &project);
    assert_eq!(studio.revision(), revision);
    assert_eq!(studio.history().undo_len(), undo);
    assert_eq!(studio.history().redo_len(), redo);
    assert_eq!(studio.frozen_track_record(track), Some(&record));
    assert!(print_media(&temp.0) == media);
    assert_eq!(render(studio.project()), frozen);

    match loss {
        OriginalLoss::AssetRemoved => assert!(studio.undo().changed),
        OriginalLoss::MovedAway => fs::rename(moved, &path).unwrap(),
        OriginalLoss::DifferentPcm => fs::write(&path, original).unwrap(),
    }
    assert_eq!(studio.frozen_track_record(track), Some(&record));
    let report = studio.unfreeze_track(track).unwrap();
    assert_eq!(report.removed_clip_id, Some(print.clip_id));
    assert_eq!(report.restored_audio_clips.len(), 1);
    assert_eq!(
        studio.project().clips()[&report.restored_audio_clips[0]].asset,
        asset
    );
    assert!(!studio.is_track_frozen(track));
    assert_eq!(render(studio.project()), dry);
    assert!(studio.undo().changed);
    assert_eq!(studio.frozen_track_record(track), Some(&record));
    assert_eq!(render(studio.project()), frozen);
}

#[test]
fn unfreeze_requires_original_asset_record() {
    check_unfreeze_needs_original(OriginalLoss::AssetRemoved);
}

#[test]
fn unfreeze_requires_original_wav_at_its_path() {
    check_unfreeze_needs_original(OriginalLoss::MovedAway);
}

#[test]
fn unfreeze_requires_original_content_not_just_the_wav_header() {
    check_unfreeze_needs_original(OriginalLoss::DifferentPcm);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KitPath {
    Enabled,
    BypassedKit,
    BypassedPad,
}

fn check_kit_unfreeze(path: KitPath) {
    let temp = TempDir::new("frozen-drum-kit");
    let mut studio = Studio::create_starter(temp.0.clone(), Services::headless()).unwrap();
    let drums = studio
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Drums")
        .unwrap();
    let target = drums.id;
    let kit = &drums.devices[0];
    let pad = &kit.inner.as_ref().unwrap().nodes[1];
    let sample = *pad
        .inner
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|leaf| leaf.assets.values().next())
        .unwrap();
    if path != KitPath::Enabled {
        let id = if path == KitPath::BypassedKit {
            kit.id
        } else {
            pad.id
        };
        assert!(
            studio
                .commit(Command::SetDeviceEnabled { id, enabled: false })
                .changed
        );
        if path == KitPath::BypassedKit {
            assert!(
                studio
                    .insert_factory_device("purloom.basic-synth", target, None)
                    .changed
            );
        }
    }
    let source = studio.project().snapshot();
    let snare = temp.0.join(&source.assets()[&sample].rel_path);
    let moved = temp.0.join("snare-outside-the-kit.wav");
    let render = |project: &Project| {
        render_project_span(project, &temp.0, project.preferred_sample_rate(), 0, 48_000)
    };
    let reference = render(&source);
    let print = studio
        .freeze_track(target, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let record = studio.frozen_track_record(target).unwrap().clone();
    assert!(record.original_audio_clips.is_empty());
    assert!(!record.original_note_clips.is_empty());
    assert!(print.peak > 1e-3);
    fs::rename(&snare, &moved).unwrap();
    if path == KitPath::Enabled {
        let media = print_media(&temp.0);
        let before = studio.project().snapshot();
        let undo = studio.history().undo_len();
        let redo = studio.history().redo_len();
        let revision = studio.revision();
        let result = studio.unfreeze_track(target);
        assert!(
            result.is_err(),
            "part of the MIDI kit disappeared: {result:?}"
        );
        assert_eq!(studio.project(), &before);
        assert_eq!(studio.revision(), revision);
        assert_eq!(studio.history().undo_len(), undo);
        assert_eq!(studio.history().redo_len(), redo);
        assert_eq!(studio.frozen_track_record(target), Some(&record));
        assert!(print_media(&temp.0) == media);
        fs::rename(&moved, &snare).unwrap();
    }
    let thaw = studio.unfreeze_track(target).unwrap();
    assert_eq!(
        thaw.restored_note_clips.len(),
        record.original_note_clips.len()
    );
    assert_eq!(studio.project().track(target), source.track(target));
    let actual = render(studio.project());
    assert_eq!(actual.len(), reference.len());
    assert!(max_abs_diff(&actual, &reference) < 1e-5);
}

#[test]
fn unfreeze_requires_original_samples_inside_a_nested_midi_kit() {
    check_kit_unfreeze(KitPath::Enabled);
}

#[test]
fn unfreeze_requires_original_samples_only_for_previously_enabled_paths() {
    check_kit_unfreeze(KitPath::BypassedKit);
    check_kit_unfreeze(KitPath::BypassedPad);
}

#[test]
fn unfreeze_requires_original_synth_after_it_was_removed_while_frozen() {
    let temp = TempDir::new("synth-removed");
    let (mut studio, track, synth, _, _) = build_instrument_studio(temp.0.clone());
    let rate = studio.project().preferred_sample_rate();
    let render = |project: &Project| render_project_span(project, &temp.0, rate, 0, 48_000);
    let reference = render(studio.project());
    assert!(rms(&reference) > 1e-3);
    studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let record = studio.frozen_track_record(track).unwrap().clone();
    assert!(studio.commit(Command::RemoveDevice { id: synth }).changed);
    let before = studio.project().snapshot();
    let media = print_media(&temp.0);
    let undo = studio.history().undo_len();
    let result = studio.unfreeze_track(track);
    assert!(
        result.is_err(),
        "lost synth, unfreeze={result:?}, rms={}",
        rms(&render(studio.project()))
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.frozen_track_record(track), Some(&record));
    assert_eq!(studio.history().undo_len(), undo);
    assert!(print_media(&temp.0) == media);
    assert!(studio.undo().changed);
    studio.unfreeze_track(track).unwrap();
    assert!(studio.project().device(synth).unwrap().enabled);
    let actual = render(studio.project());
    assert_eq!(actual.len(), reference.len());
    assert!(max_abs_diff(&actual, &reference) < 1e-5);
}

fn add_neighbor(studio: &mut Studio) -> TrackId {
    let added = studio.commit(Command::AddTrack {
        name: "Neighbor".into(),
    });
    assert!(added.changed);
    TrackId(added.changes.created[0])
}

#[test]
fn unfreeze_cross_track_preserves_a_moved_print_until_returned() {
    let dir = TempDir::new("moved-print");
    let (mut studio, source, synth, _, _) = build_instrument_studio(dir.0.clone());
    let neighbor = add_neighbor(&mut studio);
    let print = studio
        .freeze_track(source, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let move_print = |track| Command::MoveClip {
        id: print.clip_id,
        track,
        start: print.start_tick,
    };
    assert!(studio.commit(move_print(neighbor)).changed);
    save_atomic(studio.project(), &dir.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut studio = Studio::open_folder(&dir.0, Services::headless()).unwrap();
    let before = studio.project().snapshot();
    assert_eq!(before.clips()[&print.clip_id].track, neighbor);
    let bytes = fs::read(dir.0.join(&print.rel_path)).unwrap();
    let revision = studio.revision();
    let result = studio.unfreeze_track(source);
    assert!(
        result.is_err(),
        "unfreeze deleted the neighbor's clip: {result:?}"
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.revision(), revision);
    assert_eq!(
        (studio.history().undo_len(), studio.history().redo_len()),
        (0, 0)
    );
    assert!(studio.is_track_frozen(source));
    assert!(fs::read(dir.0.join(&print.rel_path)).unwrap() == bytes);

    assert!(studio.commit(move_print(source)).changed);
    let thaw = studio.unfreeze_track(source).unwrap();
    assert_eq!(thaw.removed_clip_id, Some(print.clip_id));
    assert_eq!(thaw.restored_note_clips.len(), 1);
    assert!(studio.project().device(synth).unwrap().enabled);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().clips()[&print.clip_id].track, source);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().clips()[&print.clip_id].track, neighbor);
    assert!(studio.is_track_frozen(source));
}

#[test]
fn unfreeze_cross_track_never_resets_a_repurposed_bypassed_effect() {
    let dir = TempDir::new("moved-bypass");
    let (mut studio, source, synth, gain, _) = build_instrument_studio(dir.0.clone());
    let neighbor = add_neighbor(&mut studio);
    assert!(
        studio
            .commit(Command::SetDeviceEnabled {
                id: gain,
                enabled: false
            })
            .changed
    );
    studio
        .freeze_track(source, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    assert!(
        studio
            .commit(Command::MoveDevice {
                id: gain,
                track: neighbor,
                position: 0
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetDeviceEnabled {
                id: gain,
                enabled: true
            })
            .changed
    );
    save_atomic(studio.project(), &dir.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut studio = Studio::open_folder(&dir.0, Services::headless()).unwrap();
    let before = studio.project().snapshot();
    assert_eq!(before.owner_track(gain), Some(neighbor));
    assert!(before.device(gain).unwrap().enabled);
    let thaw = studio.unfreeze_track(source).unwrap();
    assert_eq!(studio.project().track(neighbor), before.track(neighbor));
    assert_eq!(thaw.restored_devices, 1);
    assert!(studio.project().device(synth).unwrap().enabled);
    assert!(studio.undo().changed);
    assert!(studio.is_track_frozen(source));
    assert_eq!(studio.project().track(neighbor), before.track(neighbor));
    assert!(studio.redo().changed);
    assert_eq!(studio.project().track(neighbor), before.track(neighbor));
}

#[test]
fn unfreeze_same_track_keeps_user_edits_but_accepts_recolor_and_explicit_removal() {
    let dir = TempDir::new("edited-print");
    let (mut studio, track, synth, _, _) = build_instrument_studio(dir.0.clone());
    let print = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let id = print.clip_id;
    let media = fs::read(dir.0.join(&print.rel_path)).unwrap();
    for command in [
        Command::MoveClip {
            id,
            track,
            start: Tick(PPQ),
        },
        Command::TrimClip {
            id,
            start: print.start_tick,
            source_offset: 0,
            source_frames: print.frames / 2,
        },
        Command::SetClipMixProps {
            clip: id,
            props: Some(purloom_core::ClipMixProps {
                gain_db: -6.0,
                ..Default::default()
            }),
        },
    ] {
        assert!(studio.commit(command).changed);
        let before = studio.project().snapshot();
        let undo = studio.history().undo_len();
        let revision = studio.revision();
        let result = studio.unfreeze_track(track);
        assert!(
            result.is_err(),
            "unfreeze discarded changes to the frozen clip: {result:?}"
        );
        assert_eq!(studio.project(), &before);
        assert_eq!(studio.history().undo_len(), undo);
        assert_eq!(studio.revision(), revision);
        assert!(studio.is_track_frozen(track));
        assert!(fs::read(dir.0.join(&print.rel_path)).unwrap() == media);
        assert!(studio.undo().changed);
    }

    assert!(
        studio
            .commit(Command::SetClipColor {
                clip: id,
                color: Some([20, 100, 90, 255])
            })
            .changed
    );
    assert_eq!(
        studio.unfreeze_track(track).unwrap().removed_clip_id,
        Some(id)
    );
    assert!(studio.undo().changed);
    assert!(studio.is_track_frozen(track));
    assert!(studio.commit(Command::RemoveClip { id }).changed);
    let thaw = studio.unfreeze_track(track).unwrap();
    assert_eq!(thaw.removed_clip_id, None);
    assert_eq!(thaw.restored_note_clips.len(), 1);
    assert!(studio.project().device(synth).unwrap().enabled);
}

fn kit_with_an_empty_kick(folder: &Path) -> (Studio, TrackId) {
    let mut studio = Studio::create_starter(folder.to_owned(), Services::headless()).unwrap();
    let drums = studio
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Drums")
        .unwrap();
    let track = drums.id;
    let kit = drums.devices[0].inner.as_ref().unwrap();
    let kick = kit.nodes[0]
        .inner
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.kind.as_str() == purloom_devices::SAMPLER_KIND)
        .unwrap()
        .id;
    assert!(
        studio
            .commit(Command::SetDeviceAsset {
                id: kick,
                slot: ParamKey::new(purloom_devices::SAMPLE_SLOT).unwrap(),
                asset: None,
            })
            .changed
    );
    (studio, track)
}

fn refuse_empty_kick_on_beat(beat: i64) {
    let temp = TempDir::new("empty-kick");
    let (mut studio, track) = kit_with_an_empty_kick(&temp.0);
    let before = studio.project().snapshot();
    let undo = studio.history().undo_len();
    let media = print_media(&temp.0);
    let result = studio.bounce_range_in_place(
        track,
        Tick(beat * PPQ),
        Tick((beat + 1) * PPQ),
        BounceTarget::ReplaceOnTrack,
        FreezeOptions::default().with_tail_seconds(0.0),
    );
    assert!(
        matches!(&result, Err(FreezeError::InvalidOptions(text)) if text.contains("采样")),
        "empty kick was printed on beat {}: {result:?}",
        beat + 1
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.history().undo_len(), undo);
    assert!(print_media(&temp.0) == media);
}

#[test]
fn same_track_pad_empty_kick_cannot_turn_key_36_into_silence() {
    refuse_empty_kick_on_beat(0);
}

#[test]
fn same_track_pad_audible_snare_does_not_hide_a_missing_kick() {
    refuse_empty_kick_on_beat(1);
}

#[test]
fn same_track_pad_only_the_snare_is_triggered_in_the_printed_range() {
    use purloom_app::studio::NoteExprField;
    for chance_zero in [false, true] {
        let temp = TempDir::new("snare-only");
        let (mut studio, track) = kit_with_an_empty_kick(&temp.0);
        let clip = studio.project().track_note_clips(track).next().unwrap();
        let id = clip.id;
        let kick = clip
            .notes()
            .iter()
            .find(|n| n.start == Tick(PPQ) && n.key == 36)
            .unwrap()
            .id;
        let edit = if chance_zero {
            studio.set_notes_expression_field(id, &[kick], NoteExprField::Chance(0.0))
        } else {
            studio.commit(Command::RemoveNotes {
                clip: id,
                ids: vec![kick],
            })
        };
        assert!(edit.changed);
        let before = studio.project().snapshot();
        let report = studio
            .bounce_range_in_place(
                track,
                Tick(PPQ),
                Tick(2 * PPQ),
                BounceTarget::ReplaceOnTrack,
                FreezeOptions::default().with_tail_seconds(0.0),
            )
            .unwrap();
        let (_, _, _, pcm) = read_wav_f32(&temp.0.join(report.rel_path));
        assert!(rms(&pcm) > 1e-3, "snare should still sound");
        assert!(studio.undo().changed);
        assert_eq!(studio.project().note_clips(), before.note_clips());
    }
}

fn check_shared_print_order(source_first: bool) {
    let dir = TempDir::new("shared-freeze");
    let (mut studio, source, _, _, _) = build_instrument_studio(dir.0.clone());
    let freeze = || FreezeOptions::default().with_tail_seconds(0.0);
    let print = studio.freeze_track(source, freeze()).unwrap();
    let neighbor = add_neighbor(&mut studio);
    let frames = print.frames / 4;
    studio
        .create_audio_clip(neighbor, print.asset_id, Tick(0), frames, frames)
        .unwrap();
    let hear_neighbor = |studio: &Studio| {
        let mut project = studio.project().snapshot();
        project
            .apply(Command::SetTrackMix {
                id: source,
                mix: purloom_core::TrackMix {
                    mute: true,
                    ..Default::default()
                },
            })
            .unwrap();
        render_project_span(&project, &dir.0, print.sample_rate, 0, frames as u64)
    };
    let expected = hear_neighbor(&studio);
    assert!(rms(&expected) > 1e-3);
    let other = studio.freeze_track(neighbor, freeze()).unwrap();
    assert_ne!(other.asset_id, print.asset_id);
    assert!(!studio
        .project()
        .clips_on_track(neighbor)
        .any(|c| c.asset == print.asset_id));
    assert_eq!(
        studio
            .frozen_track_record(neighbor)
            .unwrap()
            .original_audio_clips[0]
            .asset,
        print.asset_id
    );

    let (first, second) = if source_first {
        (source, neighbor)
    } else {
        (neighbor, source)
    };
    let first_thaw = studio.unfreeze_track(first).unwrap();
    assert_eq!(
        first_thaw.removed_asset_id,
        if source_first {
            None
        } else {
            Some(other.asset_id)
        }
    );
    save_atomic(studio.project(), &dir.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut studio = Studio::open_folder(&dir.0, Services::headless()).unwrap();
    assert_eq!(
        studio.statuses().get(&print.asset_id),
        Some(&AssetStatus::Ok)
    );
    let second_thaw = studio.unfreeze_track(second).unwrap();
    assert_eq!(
        second_thaw.removed_asset_id,
        if source_first {
            Some(other.asset_id)
        } else {
            None
        }
    );
    let restored = if source_first {
        second_thaw
    } else {
        first_thaw
    };
    assert_eq!(restored.restored_audio_clips.len(), 1);
    let clip = &studio.project().clips()[&restored.restored_audio_clips[0]];
    assert_eq!(
        (
            clip.track,
            clip.asset,
            clip.source_offset,
            clip.source_frames
        ),
        (neighbor, print.asset_id, frames, frames)
    );
    assert!(!studio.project().assets().contains_key(&other.asset_id));
    let actual = hear_neighbor(&studio);
    assert_eq!(actual.len(), expected.len());
    assert!(max_abs_diff(&expected, &actual) < 1e-5);
}

#[test]
fn unfreeze_cross_track_keeps_a_print_referenced_only_by_a_frozen_neighbor() {
    check_shared_print_order(true);
}

#[test]
fn unfreeze_cross_track_keeps_a_print_after_the_neighbor_thaws_first() {
    check_shared_print_order(false);
}
