use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    ClipPropertyPatch, CompSettings, FreezeOptions, KeySignatureSpec, NoteExprEnvelopeKind,
    NoteExprField, Services, Studio,
};
use purloom_app::PyramidState;
use purloom_audio_io::{
    atomic_write_stream_with, Dither, NoopWriteHook, OutputFormat, WavReader, WavWriter,
};
use purloom_core::{
    open_project, save_atomic, validate_project, AssetId, AssetStatus, ClipId, ClipMixProps,
    Command, ExprBreakpoint, NewNote, Project, Target, Tick, TrackId, TrackMix, PPQ,
};

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let path = base.join(format!(
            "m3-ops-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_sine_wav(path: &Path, sample_rate: u32, frames: usize, amp: f32) -> String {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = (i as f32) / (sample_rate as f32);
        let s = amp * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
        samples.push(s);
        samples.push(s);
    }
    atomic_write_stream_with(
        path,
        |out| {
            let mut writer = WavWriter::new(
                BufWriter::new(out),
                sample_rate,
                2,
                OutputFormat::Float32,
                Dither::None,
                frames as u64,
            )
            .map_err(|e| std::io::Error::other(e.to_string()))?;
            writer
                .write_frames(&samples)
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            writer
                .finish()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            Ok(())
        },
        &mut NoopWriteHook,
    )
    .unwrap()
}

#[test]
fn host_truth_flags_track_ui_clip_color_and_audio_summary_persist_and_undo() {
    let temp = TestDir::new("host-truth");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );

    let t1 = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Synth".to_owned(),
            })
            .changes
            .created[0],
    );
    let clip = studio
        .create_note_clip(t1, Tick(0), Tick(PPQ * 4))
        .expect("create_note_clip");

    assert!(!studio.metronome_enabled());
    assert!(studio.set_metronome_enabled(true).changed);
    assert!(studio.metronome_enabled());

    assert!(!studio.automation_write_enabled());
    assert!(studio.set_automation_write_enabled(true).changed);
    assert!(studio.automation_write_enabled());

    assert_eq!(studio.groove_pct(), 0);
    assert!(studio.set_groove_pct(65).changed);
    assert_eq!(studio.groove_pct(), 65);

    let key = KeySignatureSpec {
        root_pitch_class: 9,
        scale_code: 1,
    };
    assert!(studio.set_key_signature(Some(key)).changed);
    assert_eq!(studio.key_signature(), Some(key));

    assert!(
        studio
            .set_snap_and_grid_labels(Some("1/8T".to_owned()), Some("1/16".to_owned()))
            .changed
    );
    assert_eq!(studio.snap_and_grid_labels(), (Some("1/8T"), Some("1/16")));

    let comp = CompSettings {
        crossfade_ms: 24.0,
        curve: 0.4,
        zero_cross: false,
        auto_xfade: true,
        hide_unused: true,
    };
    assert!(studio.set_comp_settings(comp).changed);
    assert_eq!(studio.comp_settings(), comp);

    assert!(
        studio
            .set_track_hue(t1, Some(4), Some([12, 34, 56, 255]))
            .changed
    );
    assert!(studio.set_track_folded(t1, true).changed);
    assert!(studio.set_track_automation_open(t1, true).changed);
    let target = Target::Gain(t1);
    assert!(
        studio
            .set_track_automation_target(t1, Some(target.clone()))
            .changed
    );
    let meta = studio.track_ui_meta(t1);
    assert_eq!(meta.hue_index, Some(4));
    assert_eq!(meta.custom_color, Some([12, 34, 56, 255]));
    assert!(meta.folded);
    assert!(meta.automation_open);
    assert_eq!(meta.active_automation_target, Some(target));
    assert!(!studio.track_automation_targets(t1).is_empty());

    assert!(
        studio
            .set_clip_color(clip, Some([200, 100, 50, 255]))
            .changed
    );
    assert_eq!(studio.clip_color(clip), Some([200, 100, 50, 255]));

    // Undo clip color and verify restoration
    assert!(studio.undo().changed);
    assert_eq!(studio.clip_color(clip), None);
    assert!(studio.redo().changed);
    assert_eq!(studio.clip_color(clip), Some([200, 100, 50, 255]));

    // Round-trip save & reopen at v11
    let file = temp.0.join("project.purloom");
    save_atomic(studio.project(), &file).expect("save v11");
    let reopened = open_project(&file).expect("reopen v11").project;
    validate_project(&reopened).expect("valid v11 project");
    assert!(reopened.studio_flags().metronome_enabled);
    assert!(reopened.studio_flags().automation_write_enabled);
    assert_eq!(reopened.studio_flags().groove_pct, 65);
    assert_eq!(reopened.studio_flags().key_signature, Some(key));
    assert_eq!(reopened.studio_flags().comp_settings, comp);
    assert_eq!(reopened.clip_color(clip), Some([200, 100, 50, 255]));

    let summary = studio.audio_engine_summary();
    assert_eq!(summary.preferred_sample_rate, 48_000);
    assert_eq!(summary.dag_workers, studio.dag_workers());
}

#[test]
fn duplicate_and_split_note_clip_preserve_mix_props_color_and_note_expressions() {
    let temp = TestDir::new("dup-split-midi");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Keys".to_owned(),
            })
            .changes
            .created[0],
    );
    let clip = studio
        .create_note_clip(track, Tick(0), Tick(PPQ * 4))
        .unwrap();
    studio.commit(Command::AddNotes {
        clip,
        notes: vec![
            NewNote {
                start: Tick(0),
                length: Tick(PPQ),
                key: 60,
                velocity: 100,
            },
            NewNote {
                start: Tick(PPQ * 2),
                length: Tick(PPQ),
                key: 64,
                velocity: 110,
            },
        ],
    });
    let notes = studio.project().note_clip(clip).unwrap().notes().to_vec();
    studio.set_clip_mix_props(
        clip,
        Some(ClipMixProps {
            gain_db: -4.5,
            loop_enabled: true,
            loop_length_ticks: Some(Tick(PPQ * 4)),
            ..ClipMixProps::default()
        }),
    );
    studio.set_clip_color(clip, Some([90, 180, 240, 255]));
    studio.set_notes_expression_field(clip, &[notes[0].id], NoteExprField::PitchBendCents(150.0));
    studio.set_notes_expression_field(clip, &[notes[1].id], NoteExprField::Timbre(0.75));

    // Duplicate
    let dup_applied = studio.commit(Command::DuplicateNoteClip {
        id: clip,
        track,
        start: Tick(PPQ * 4),
    });
    assert!(dup_applied.changed);
    let dup_clip = ClipId(dup_applied.changes.created[0]);
    assert_eq!(studio.clip_mix_props(dup_clip).gain_db, -4.5);
    assert_eq!(studio.clip_color(dup_clip), Some([90, 180, 240, 255]));
    let dup_notes = studio.clip_note_expressions(dup_clip);
    assert_eq!(dup_notes.len(), 2);
    assert_eq!(dup_notes[0].1.pitch_bend_cents, 150.0);
    assert_eq!(dup_notes[1].1.timbre, 0.75);

    // Split original clip at PPQ * 2
    let split_applied = studio.commit(Command::SplitNoteClip {
        id: clip,
        at: Tick(PPQ * 2),
    });
    assert!(split_applied.changed);
    let right_clip = ClipId(split_applied.changes.created[0]);
    assert_eq!(studio.clip_mix_props(right_clip).gain_db, -4.5);
    assert_eq!(studio.clip_color(right_clip), Some([90, 180, 240, 255]));
    let right_exprs = studio.clip_note_expressions(right_clip);
    assert_eq!(right_exprs.len(), 1);
    assert_eq!(right_exprs[0].1.timbre, 0.75);

    // Undo split + undo duplicate cleanly restores
    assert!(studio.undo().changed);
    assert!(studio.project().note_clip(right_clip).is_none());
    assert!(studio.undo().changed);
    assert!(studio.project().note_clip(dup_clip).is_none());
}

#[test]
fn comping_source_clip_overshoot_clamp_trim_prune_and_commit_curve() {
    let temp = TestDir::new("comping");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vox".to_owned(),
            })
            .changes
            .created[0],
    );
    let bar_ticks = PPQ * 4;
    let bar_frames = 96_000;
    let asset = AssetId(
        studio
            .commit(Command::AddAsset {
                rel_path: "audio/takes.wav".to_owned(),
                content_hash: "a".repeat(64),
                channels: 2,
                sample_rate: 48_000,
                frames: bar_frames * 3,
            })
            .changes
            .created[0],
    );

    let report = studio
        .split_recording_into_take_lanes(track, asset, Tick(0), Tick(bar_ticks), bar_ticks * 3)
        .expect("split takes");
    assert_eq!(report.passes.len(), 3);
    for (idx, lane) in studio.take_lanes(track).iter().enumerate() {
        assert_eq!(lane.source_clip, Some(report.passes[idx].clip_id));
    }

    // Swipe [PPQ, bar_ticks + 500) on lane 0 -> clamps to [PPQ, bar_ticks)
    let swipe = studio
        .swipe_comp_range(track, 0, Tick(PPQ), Tick(bar_ticks + 500))
        .expect("minor overshoot should clamp");
    assert_eq!(swipe.start, Tick(PPQ));
    assert_eq!(swipe.end, Tick(bar_ticks));

    // Completely outside range still errors
    assert!(studio
        .swipe_comp_range(track, 0, Tick(bar_ticks + 100), Tick(bar_ticks + 500))
        .is_err());

    // Trim tail [PPQ*3, bar_ticks) off lane 0 so lane 2 [0, PPQ) and lane 0 [PPQ, PPQ*3) still abut at PPQ
    let lane0_id = report.passes[0].lane_id;
    assert!(
        studio
            .trim_comp_range(lane0_id, Tick(PPQ * 3), Tick(bar_ticks))
            .changed
    );
    let segs = studio.active_comp_segments(track);
    assert!(segs
        .iter()
        .all(|s| s.lane_id != lane0_id || s.end <= Tick(PPQ * 3)));

    // Prune unused lane 1 (was overwritten by lane 0's swipe)
    let lanes_before = studio.take_lanes(track).len();
    assert!(studio.prune_unused_take_lanes(track).changed);
    assert!(studio.take_lanes(track).len() < lanes_before);

    // Audition + commit with curve
    studio.set_audition_take_lane(track, Some(0));
    assert_eq!(studio.audition_take_lane(track), Some(0));
    let committed = studio.commit_comp_to_new_clip(track, 64, 0.5);
    assert!(committed.changed);
    assert!(studio.take_lanes(track).is_empty());
    let flat_clips: Vec<_> = studio.project().clips_on_track(track).collect();
    assert!(flat_clips.len() >= 2);
    assert!(flat_clips
        .iter()
        .any(|c| (studio.clip_mix_props(c.id).fade_in_curve - 0.5).abs() < 1e-4));
}

#[test]
fn waveform_pyramids_retain_ready_cache_and_compute_clip_lane_and_master_peaks() {
    let temp = TestDir::new("peaks");
    let wav_path = temp.0.join("media/tone.wav");
    let hash = write_sine_wav(&wav_path, 48_000, 96_000, 0.5);

    let mut statuses = BTreeMap::new();
    let mut project = Project::new();
    let track = project.add_track("Audio").unwrap();
    let asset = project
        .add_asset("media/tone.wav", hash, 2, 48_000, 96_000)
        .unwrap();
    statuses.insert(asset, AssetStatus::Ok);
    let clip = project.add_clip(track, asset, Tick(0), 0, 96_000).unwrap();

    let mut studio = Studio::from_project(project, statuses, temp.0.clone(), Services::headless());
    studio.start_waveforms();
    while studio.pending_waveforms() > 0 {
        studio.poll(0.1);
    }
    assert!(matches!(
        studio.waveform_state(asset),
        Some(PyramidState::Ready(_))
    ));

    // Calling start_waveforms again must retain Ready state immediately without going Loading
    studio.start_waveforms();
    assert_eq!(studio.pending_waveforms(), 0);
    assert!(matches!(
        studio.waveform_state(asset),
        Some(PyramidState::Ready(_))
    ));

    let cpeaks = studio.clip_peaks(clip, 32);
    assert_eq!(cpeaks.len(), 32);
    assert!(cpeaks.iter().any(|&(_, max)| max > 0.3));

    let mpeaks = studio.master_waveform_peaks(Tick(0), Tick(PPQ * 4), 32);
    assert_eq!(mpeaks.len(), 32);
    assert!(mpeaks.iter().any(|&(_, max)| max > 0.3));

    // Mute track -> master composite peaks drop to silence
    studio.commit(Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            mute: true,
            ..TrackMix::default()
        },
    });
    let muted_peaks = studio.master_waveform_peaks(Tick(0), Tick(PPQ * 4), 32);
    assert!(muted_peaks
        .iter()
        .all(|&(min, max)| min.abs() < 1e-6 && max.abs() < 1e-6));
}

#[test]
fn mpe_chords_key_detection_clip_inspector_quantize_consolidate_and_bounce() {
    let temp = TestDir::new("midi-arranger");
    let wav_path = temp.0.join("media/kick.wav");
    let hash = write_sine_wav(&wav_path, 48_000, 48_000, 0.4);

    let mut statuses = BTreeMap::new();
    let mut project = Project::new();
    let midi_track = project.add_track("Piano").unwrap();
    let audio_track = project.add_track("Audio").unwrap();
    let asset = project
        .add_asset("media/kick.wav", hash, 2, 48_000, 48_000)
        .unwrap();
    statuses.insert(asset, AssetStatus::Ok);

    let mut studio = Studio::from_project(project, statuses, temp.0.clone(), Services::headless());
    let mc1 = studio
        .create_note_clip(midi_track, Tick(0), Tick(PPQ * 4))
        .unwrap();
    studio.commit(Command::AddNotes {
        clip: mc1,
        notes: vec![
            // C major triad at 0..PPQ*2-20 (no overlap into beat 3)
            NewNote {
                start: Tick(15),
                length: Tick(PPQ * 2 - 20),
                key: 60,
                velocity: 90,
            },
            NewNote {
                start: Tick(15),
                length: Tick(PPQ * 2 - 20),
                key: 64,
                velocity: 90,
            },
            NewNote {
                start: Tick(15),
                length: Tick(PPQ * 2 - 20),
                key: 67,
                velocity: 90,
            },
            // A minor triad at PPQ*2..PPQ*4
            NewNote {
                start: Tick(PPQ * 2 + 12),
                length: Tick(PPQ * 2 - 20),
                key: 57,
                velocity: 95,
            },
            NewNote {
                start: Tick(PPQ * 2 + 12),
                length: Tick(PPQ * 2 - 20),
                key: 60,
                velocity: 95,
            },
            NewNote {
                start: Tick(PPQ * 2 + 12),
                length: Tick(PPQ * 2 - 20),
                key: 64,
                velocity: 95,
            },
        ],
    });

    let chords = studio.detect_clip_chords(mc1);
    assert!(chords.len() >= 2, "expected >= 2 chords, got {chords:?}");
    assert_eq!(chords[0].label, "C");
    assert_eq!(chords[1].label, "Am");
    let detected_key = studio.detect_clip_key_signature(mc1).expect("detected key");
    assert!(detected_key.root_pitch_class == 0 || detected_key.root_pitch_class == 9);

    // Batch MPE & envelope
    let note_ids: Vec<_> = studio
        .project()
        .note_clip(mc1)
        .unwrap()
        .notes()
        .iter()
        .map(|n| n.id)
        .collect();
    assert!(
        studio
            .set_notes_expression_field(mc1, &note_ids[..2], NoteExprField::Chance(0.5))
            .changed
    );
    assert!(
        studio
            .set_notes_expression_field(mc1, &note_ids[..1], NoteExprField::Velocity(120))
            .changed
    );
    assert!(
        studio
            .set_note_expression_envelope(
                note_ids[0],
                NoteExprEnvelopeKind::Pitch,
                vec![
                    ExprBreakpoint::new(Tick(0), 0.0),
                    ExprBreakpoint::new(Tick(PPQ), 200.0),
                ],
            )
            .changed
    );
    let exprs = studio.clip_note_expressions(mc1);
    assert_eq!(exprs[0].0.velocity, 120);
    assert_eq!(exprs[0].1.chance, 0.5);
    assert_eq!(exprs[0].1.pitch_envelope.len(), 2);

    // Quantize selection (honoring groove_pct when swing_pct is None, and explicit Some(0) override)
    studio.set_groove_pct(0);
    assert!(studio.quantize_selection(&[mc1], PPQ, None).changed);
    assert_eq!(
        studio.project().note_clip(mc1).unwrap().notes()[0].start,
        Tick(0)
    );

    let mc_swing = studio
        .create_note_clip(midi_track, Tick(PPQ * 8), Tick(PPQ * 4))
        .unwrap();
    studio.commit(Command::AddNotes {
        clip: mc_swing,
        notes: vec![NewNote {
            start: Tick(PPQ + 10),
            length: Tick(PPQ / 2),
            key: 60,
            velocity: 100,
        }],
    });
    studio.set_groove_pct(60);
    assert!(studio.quantize_selection(&[mc_swing], PPQ, Some(0)).changed);
    assert_eq!(
        studio.project().note_clip(mc_swing).unwrap().notes()[0].start,
        Tick(PPQ),
        "explicit Some(0) must override non-zero groove_pct"
    );
    assert!(studio.undo().changed);
    assert!(studio.quantize_selection(&[mc_swing], PPQ, None).changed);
    assert!(
        studio.project().note_clip(mc_swing).unwrap().notes()[0]
            .start
            .0
            > PPQ,
        "None must honor groove_pct=60 on odd grid step"
    );
    studio.commit(Command::RemoveNoteClip { id: mc_swing });
    studio.set_groove_pct(0);

    // Set clip properties (MIDI batch transpose)
    assert!(
        studio
            .set_clip_properties(
                &[mc1],
                ClipPropertyPatch {
                    pitch_semitones: Some(2.0),
                    color: Some(Some([10, 20, 30, 255])),
                    ..ClipPropertyPatch::default()
                },
            )
            .changed
    );
    assert_eq!(studio.project().note_clip(mc1).unwrap().notes()[0].key, 62);
    assert_eq!(studio.clip_color(mc1), Some([10, 20, 30, 255]));

    // Consolidate 2 MIDI clips preserving NoteExpression
    let mc2 = studio
        .create_note_clip(midi_track, Tick(PPQ * 4), Tick(PPQ * 2))
        .unwrap();
    studio.commit(Command::AddNotes {
        clip: mc2,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(PPQ),
            key: 67,
            velocity: 100,
        }],
    });
    assert!(studio.consolidate_clips(&[mc1, mc2], None).changed);
    assert!(studio.project().note_clip(mc1).is_none());
    assert!(studio.project().note_clip(mc2).is_none());
    let consolidated: Vec<_> = studio
        .project()
        .note_clips()
        .values()
        .filter(|nc| nc.track == midi_track)
        .collect();
    assert_eq!(consolidated.len(), 1);
    let cons_exprs = studio.clip_note_expressions(consolidated[0].id);
    assert_eq!(cons_exprs.len(), 7);
    assert!(cons_exprs.iter().any(|(_, e)| !e.pitch_envelope.is_empty()));

    // Audio consolidate + bounce_selection_or_track
    let ac1 = studio
        .create_audio_clip(audio_track, asset, Tick(0), 0, 24_000)
        .unwrap();
    let ac2 = studio
        .create_audio_clip(audio_track, asset, Tick(PPQ * 2), 0, 24_000)
        .unwrap();
    assert!(studio.consolidate_clips(&[ac1, ac2], Some(&temp.0)).changed);
    assert_eq!(studio.project().clips_on_track(audio_track).count(), 1);

    let bounced = studio.bounce_selection_or_track(audio_track, &[], Some(&temp.0));
    assert!(bounced.changed);
    assert_eq!(studio.project().tracks().len(), 3);

    // Mixed Audio + MIDI consolidate_clips: preserves NoteExpression, clip color, frozen guard, and undo/redo
    let mix_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Mixed".to_owned(),
            })
            .changes
            .created[0],
    );
    assert!(
        studio
            .insert_factory_device("purloom.basic-synth", mix_track, None)
            .changed
    );

    // 24,000 frames @ 48 kHz = 0.5 s = PPQ (960) ticks at 120 BPM
    let ac_mix = studio
        .create_audio_clip(mix_track, asset, Tick(0), 0, 24_000)
        .unwrap();
    assert!(
        studio
            .commit(Command::SetClipColor {
                clip: ac_mix,
                color: Some([12, 34, 56, 255]),
            })
            .changed
    );

    let nc_mix = studio
        .create_note_clip(mix_track, Tick(PPQ * 2), Tick(PPQ * 2))
        .unwrap();
    let mix_notes_added = studio.commit(Command::AddNotes {
        clip: nc_mix,
        notes: vec![
            NewNote {
                start: Tick(0),
                length: Tick(PPQ),
                key: 60,
                velocity: 115,
            },
            NewNote {
                start: Tick(PPQ),
                length: Tick(PPQ),
                key: 67,
                velocity: 115,
            },
        ],
    });
    assert!(mix_notes_added.changed);
    let muted_note_id = purloom_core::NoteId(mix_notes_added.changes.created[0]);
    assert!(
        studio
            .set_notes_expression_field(nc_mix, &[muted_note_id], NoteExprField::Chance(0.0))
            .changed
    );

    // Consolidate mixed Audio + MIDI clips
    assert!(
        studio
            .consolidate_clips(&[ac_mix, nc_mix], Some(&temp.0))
            .changed
    );
    let mix_audio_clips: Vec<_> = studio.project().clips_on_track(mix_track).collect();
    assert_eq!(mix_audio_clips.len(), 1);
    assert_eq!(studio.project().track_note_clips(mix_track).count(), 0);
    assert_eq!(
        studio.clip_color(mix_audio_clips[0].id),
        Some([12, 34, 56, 255])
    );
    validate_project(studio.project()).unwrap();

    // Verify rendered WAV: audio clip [0..24k) non-silent, suppressed chance=0 note [48k..72k) silent, active note [72k..96k) non-silent
    let cons_asset = studio
        .project()
        .assets()
        .get(&mix_audio_clips[0].asset)
        .expect("consolidated asset");
    let cons_wav_path = temp.0.join(&cons_asset.rel_path);
    assert!(cons_wav_path.is_file());
    let mut reader = WavReader::new(BufReader::new(File::open(&cons_wav_path).unwrap())).unwrap();
    let total_frames = reader.spec().frames as usize;
    assert_eq!(total_frames, 96_000);
    let mut rendered_samples = vec![0.0_f32; total_frames * 2];
    let mut read_frames = 0_usize;
    while read_frames < total_frames {
        let got = reader
            .read_frames(&mut rendered_samples[read_frames * 2..])
            .unwrap();
        if got == 0 {
            break;
        }
        read_frames += got;
    }
    assert_eq!(read_frames, total_frames);

    let peak_in_range = |start_f: usize, end_f: usize| -> f32 {
        rendered_samples[start_f * 2..end_f * 2]
            .iter()
            .fold(0.0_f32, |acc, &s| acc.max(s.abs()))
    };
    let audio_part_peak = peak_in_range(256, 23_744);
    let suppressed_midi_peak = peak_in_range(48_256, 71_744);
    let active_midi_peak = peak_in_range(72_256, 95_744);
    assert!(
        audio_part_peak > 0.05,
        "mixed consolidate audio clip part must be non-silent, got {audio_part_peak}"
    );
    assert!(
        suppressed_midi_peak < 1e-4,
        "mixed consolidate must preserve NoteExpression chance=0.0, got peak {suppressed_midi_peak}"
    );
    assert!(
        active_midi_peak > 0.005,
        "mixed consolidate active MIDI note must render non-silent, got {active_midi_peak}"
    );

    // 1x undo restores both audio and note clips + NoteExpression; 1x redo re-consolidates
    assert!(studio.undo().changed);
    assert_eq!(studio.project().clips_on_track(mix_track).count(), 1);
    assert_eq!(studio.project().track_note_clips(mix_track).count(), 1);
    assert!(studio.project().audio_clip(ac_mix).is_some());
    assert!(studio.project().note_clip(nc_mix).is_some());
    let restored_expr = studio.clip_note_expressions(nc_mix);
    assert!(restored_expr
        .iter()
        .any(|(n, e)| n.id == muted_note_id && e.chance == 0.0));
    validate_project(studio.project()).unwrap();

    assert!(studio.redo().changed);
    assert_eq!(studio.project().clips_on_track(mix_track).count(), 1);
    assert_eq!(studio.project().track_note_clips(mix_track).count(), 0);
    validate_project(studio.project()).unwrap();

    // Frozen track guard refuses consolidate_clips cleanly
    let freeze_report = studio
        .freeze_track(mix_track, FreezeOptions::default())
        .expect("freeze mix_track");
    assert!(studio.is_track_frozen(mix_track));
    let frozen_refused = studio.consolidate_clips(&[freeze_report.clip_id], Some(&temp.0));
    assert!(
        !frozen_refused.changed,
        "consolidate_clips must refuse when track is frozen"
    );
    assert!(frozen_refused.message.is_some());
}

mod metronome_live {
    use super::write_sine_wav;
    use crate::e2e_r2_support::{read_wav_f32, HeadlessStudio, SimPlaybackPort};
    use crate::studio_e2e_support::gestures::ctx;
    use purloom_app::studio::Request;
    use purloom_app::{AppAction, Applied, ExportRequest};
    use purloom_audio_io::{Dither, OutputFormat};
    use purloom_core::{Command, Tick, TrackId, PPQ};
    use purloom_engine::{ExportRange, ExportRate};

    const RATE: u32 = 48_000;
    const BEAT: usize = 24_000;

    fn silent_song(label: &str) -> HeadlessStudio {
        let mut hs = HeadlessStudio::new(label, RATE);
        hs.studio.request(Request::New {
            folder: hs.temp.join("song"),
        });
        hs.idle();
        let path = hs.temp.join("silence.wav");
        write_sine_wav(&path, RATE, 5 * BEAT, 0.0);
        hs.studio
            .import_project_audio(hs.studio.generation(), vec![path]);
        hs.idle();
        let asset = *hs.studio.project().assets().keys().next().unwrap();
        let track = TrackId(
            hs.commit(Command::AddTrack {
                name: "Silence".into(),
            })
            .changes
            .created[0],
        );
        hs.commit(Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: (5 * BEAT) as i64,
        });
        hs.settle_audio();
        assert_eq!(
            hs.studio
                .project()
                .tempo_map()
                .at_rate(RATE)
                .unwrap()
                .frame_at(Tick(PPQ)),
            BEAT as i64
        );
        assert!(!hs.studio.metronome_enabled());
        hs
    }

    fn play(hs: &mut HeadlessStudio) {
        hs.studio.set_play_start(0.0);
        assert_eq!(
            hs.studio.perform(AppAction::PlayStop, ctx()),
            Applied::default()
        );
    }

    fn pull(hs: &mut HeadlessStudio, frames: usize) -> Vec<f32> {
        let pcm = render(&hs.port(), frames);
        hs.poll();
        pcm
    }

    fn render(port: &SimPlaybackPort, frames: usize) -> Vec<f32> {
        let mut pcm = Vec::with_capacity(2 * frames);
        for at in (0..frames).step_by(511) {
            let n = (frames - at).min(511);
            pcm.extend(port.render(n));
            port.advance(n as u64 * 1_000_000_000 / u64::from(RATE));
        }
        assert!(pcm.iter().all(|x| x.is_finite()));
        pcm
    }

    fn click(pcm: &[f32], frame: usize) {
        let start = &pcm[2 * frame..2 * (frame + 64)];
        assert!(
            start.iter().any(|x| x.abs() > 0.001),
            "no live click at frame {frame}"
        );
    }

    fn silent(pcm: &[f32]) {
        assert!(
            !pcm.is_empty() && pcm.iter().all(|x| *x == 0.0),
            "unexpected monitor signal"
        );
    }

    #[test]
    fn switch_and_history_follow_the_running_grid_without_recompiling_or_seeking() {
        let mut hs = silent_song("click-history");
        play(&mut hs);
        silent(&pull(&mut hs, BEAT - 128));
        let port = hs.port();
        let before = port.live.borrow().stats();
        let head = port.out.telemetry();
        assert_eq!(head.position(), (BEAT - 128) as i64);
        assert!(hs.studio.set_metronome_enabled(true).changed);
        let start = pull(&mut hs, 192);
        silent(&start[..2 * 128]);
        click(&start, 128);

        assert!(hs.studio.set_metronome_enabled(false).changed);
        silent(&pull(&mut hs, 2 * BEAT - 192));
        assert_eq!(head.position(), (3 * BEAT - 128) as i64);
        assert!(hs.studio.undo().changed && hs.studio.metronome_enabled());
        let resumed = pull(&mut hs, 192);
        silent(&resumed[..2 * 128]);
        click(&resumed, 128);
        assert!(hs.studio.redo().changed && !hs.studio.metronome_enabled());
        silent(&pull(&mut hs, BEAT));
        assert!(head.is_playing());
        assert_eq!(head.position(), (4 * BEAT + 64) as i64);
        let after = port.live.borrow().stats();
        assert_eq!(after.requests, before.requests);
        assert_eq!(after.plan_version, before.plan_version);
        assert_eq!(after.restarts, before.restarts);
    }

    #[test]
    fn live_click_is_on_beat_but_not_in_stop_or_the_exported_master() {
        let mut hs = silent_song("click-master");
        assert!(hs.studio.set_metronome_enabled(true).changed);
        silent(&pull(&mut hs, 512));
        play(&mut hs);
        let pcm = pull(&mut hs, BEAT + 64);
        click(&pcm, 0);
        silent(&pcm[2 * 4096..2 * BEAT]);
        click(&pcm, BEAT);
        assert_eq!(
            hs.studio.perform(AppAction::StopOrHome, ctx()),
            Applied::default()
        );
        let stopped = pull(&mut hs, BEAT + 512);
        assert!(!hs.port().out.telemetry().is_playing());
        silent(&stopped[2 * 480..]); // 10 ms transport de-click.
        assert!(hs.studio.metronome_enabled());

        let output = hs.temp.join("master.wav");
        let request = ExportRequest {
            output: output.clone(),
            engine_rate: RATE,
            rate: ExportRate::Hz(RATE),
            format: OutputFormat::Float32,
            dither: Some(Dither::None),
            range: ExportRange::Ticks(Tick(0)..Tick(2 * PPQ)),
        };
        assert_eq!(hs.studio.start_export(request), Applied::default());
        hs.until("metronome-free master", |s| s.export_progress().is_none());
        let (spec, master) = read_wav_f32(&output);
        assert_eq!(spec.frames, (2 * BEAT) as u64);
        silent(&master);
    }

    #[test]
    fn a_live_click_never_leaks_into_a_new_song_and_returns_on_reopen() {
        let mut hs = silent_song("click-reopen");
        assert!(hs.studio.set_metronome_enabled(true).changed);
        hs.studio.request(Request::Save);
        hs.idle();
        assert!(!hs.studio.is_dirty());
        play(&mut hs);
        click(&pull(&mut hs, 64), 0);
        hs.studio.request(Request::New {
            folder: hs.temp.join("empty"),
        });
        hs.idle();
        hs.settle_audio();
        assert_eq!(hs.studio.folder(), Some(hs.temp.join("empty").as_path()));
        assert!(!hs.studio.metronome_enabled());
        play(&mut hs);
        silent(&pull(&mut hs, BEAT + 64));
        assert!(hs.port().out.telemetry().is_playing());

        hs.studio.request(Request::Open {
            folder: hs.temp.join("song"),
        });
        hs.idle();
        hs.settle_audio();
        assert!(hs.studio.metronome_enabled());
        play(&mut hs);
        click(&pull(&mut hs, 64), 0);
    }

    mod preferences {
        use super::*;
        use crate::e2e_r2_support::MS;
        use purloom_app::studio::{Services, Studio};
        use purloom_app::{v2_app::V2SettingsRuntime, QueuedV2Dialogs, V2Controller};
        use purloom_engine::ClickRoute;
        use purloom_features::V2Action;
        use std::path::Path;

        fn session(tag: &str) -> HeadlessStudio {
            let mut hs = silent_song(tag);
            assert!(hs.studio.set_metronome_enabled(true).changed);
            hs.studio.request(Request::Save);
            hs.idle();
            assert!(!hs.studio.is_dirty());
            play(&mut hs);
            hs
        }

        fn controls(studio: Studio, dir: &Path) -> V2Controller {
            let mut app =
                V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
            app.set_settings_runtime(V2SettingsRuntime::in_directory(dir));
            app
        }

        fn peak(pcm: &[f32]) -> f32 {
            click(pcm, 0);
            pcm[..512].iter().fold(0.0_f32, |p, x| p.max(x.abs()))
        }

        fn expect_db(regular: f32, pcm: &[f32], db: f32) {
            let measured = peak(pcm) / regular;
            let expected = 10.0_f32.powf((db + 6.0) / 20.0);
            assert!(
                (measured - expected).abs() < 1e-5,
                "{db} dB: ratio {measured}, expected {expected}"
            );
        }

        #[test]
        fn volume_and_mute_change_the_live_signal_without_editing_or_restarting() {
            let hs = session("click-live-prefs");
            let port = hs.port();
            let mut app = controls(hs.studio, hs.temp.path());
            let snapshot = app.studio().project().snapshot();
            let history = app.studio().history().undo_len();
            let before = port.live.borrow().stats();
            let clock = port.out.telemetry();

            click(&render(&port, BEAT), 0);
            let normal = peak(&render(&port, BEAT));
            app.dispatch_actions(&[V2Action::AdjustMetronomeVolumeDb(-9.0)]);
            expect_db(normal, &render(&port, BEAT), -9.0);
            app.dispatch_actions(&[V2Action::AdjustMetronomeVolumeDb(-3.0)]);
            expect_db(normal, &render(&port, 256), -3.0);
            app.dispatch_actions(&[V2Action::ToggleMetronomeMute]);
            silent(&render(&port, BEAT));

            app.poll_and_sync(hs.now + 2.1);
            assert!(clock.is_playing());
            assert_eq!(clock.position(), (4 * BEAT + 256) as i64);
            assert!(app.studio().metronome_enabled());
            assert_eq!(app.studio().project(), &snapshot);
            assert_eq!(app.studio().history().undo_len(), history);
            assert!(!app.studio().is_dirty());
            let after = port.live.borrow().stats();
            assert_eq!(after.requests, before.requests);
            assert_eq!(after.plan_version, before.plan_version);
            assert_eq!(after.restarts, before.restarts);
        }

        #[test]
        fn route_cycle_reaches_the_port_and_never_doubles_a_shared_stereo_pair() {
            let hs = session("click-stereo-routes");
            let port = hs.port();
            let mut app = controls(hs.studio, hs.temp.path());
            click(&render(&port, BEAT), 0);
            assert_eq!(port.click_mix.get().route, ClickRoute::Master);
            let normal = peak(&render(&port, BEAT));
            for (name, route) in [
                ("Cue Bus", ClickRoute::Cue),
                ("Master + Cue", ClickRoute::Both),
            ] {
                app.dispatch_actions(&[V2Action::CycleMetronomeRouting]);
                assert_eq!(port.click_mix.get().route, route);
                assert_eq!(
                    V2SettingsRuntime::in_directory(hs.temp.path())
                        .profile
                        .metronome_routing,
                    name
                );
                expect_db(normal, &render(&port, BEAT), -6.0);
            }
            app.dispatch_actions(&[V2Action::CycleMetronomeRouting]);
            assert_eq!(port.click_mix.get().route, ClickRoute::Master);
            assert!(!app.studio().is_dirty());
        }

        #[test]
        fn saved_mute_and_level_are_applied_on_load_and_survive_rebuilding_live_audio() {
            let mut hs = session("click-load-restart");
            let port = hs.port();
            let studio = std::mem::replace(&mut hs.studio, Studio::empty(Services::headless()));
            let mut app = controls(studio, hs.temp.path());
            app.dispatch_actions(&[
                V2Action::AdjustMetronomeVolumeDb(-12.0),
                V2Action::CycleMetronomeRouting,
                V2Action::ToggleMetronomeMute,
            ]);
            let saved = V2SettingsRuntime::in_directory(hs.temp.path());
            assert_eq!(saved.profile.metronome_volume_db, -12.0);
            assert_eq!(saved.profile.metronome_routing, "Cue Bus");
            assert!(saved.profile.metronome_muted);
            app.set_settings_runtime(V2SettingsRuntime::in_memory());
            click(&render(&port, BEAT), 0);
            let normal = peak(&render(&port, BEAT));
            app.set_settings_runtime(saved);
            silent(&render(&port, BEAT));
            app.dispatch_actions(&[V2Action::ToggleMetronomeMute]);
            assert_eq!(port.click_mix.get().route, ClickRoute::Cue);
            expect_db(normal, &render(&port, 256), -12.0);

            std::mem::swap(&mut hs.studio, app.studio_mut());
            drop(app);
            assert_eq!(
                hs.studio.perform(AppAction::StopOrHome, ctx()),
                Applied::default()
            );
            pull(&mut hs, 512);
            let restarts = port.live.borrow().stats().restarts;
            port.advance(1200 * MS);
            assert!(hs.studio.restart_audio().message.is_none());
            hs.settle_audio();
            assert_eq!(port.live.borrow().stats().restarts, restarts + 1);
            play(&mut hs);
            let pcm = pull(&mut hs, BEAT + 256);
            expect_db(normal, &pcm[2 * BEAT..], -12.0);
            assert!(!hs.studio.is_dirty());
        }
    }
}

#[test]
fn midi_consolidation_preserves_split_release_velocity_and_absent_expression() {
    use purloom_core::{save_to_string, NoteExpression};
    use purloom_devices::EventKind;
    use purloom_engine::compile_events;

    let temp = TestDir::new("merge-split-release");
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.0.clone(),
        Services::headless(),
    );
    let track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Keys".into(),
            })
            .changes
            .created[0],
    );
    let clip = studio
        .create_note_clip(track, Tick(120), Tick(960))
        .unwrap();
    assert!(
        studio
            .commit(Command::AddNotes {
                clip,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(960),
                        key: 60,
                        velocity: 88
                    },
                    NewNote {
                        start: Tick(720),
                        length: Tick(96),
                        key: 67,
                        velocity: 100
                    },
                ],
            })
            .changed
    );
    let note = studio.project().note_clip(clip).unwrap().notes()[0].id;
    assert!(
        studio
            .commit(Command::SetNoteExpression {
                note,
                expression: Some(NoteExpression {
                    pressure_envelope: vec![ExprBreakpoint::new(Tick(600), 0.625)],
                    ..Default::default()
                }),
            })
            .changed
    );
    let split = studio.commit(Command::SplitNoteClip {
        id: clip,
        at: Tick(480),
    });
    assert!(split.changed, "{:?}", split.message);
    let right = ClipId(split.changes.created[0]);
    assert_eq!(
        studio.project().note_expression(note),
        Some(&NoteExpression::default())
    );

    let project = studio.project();
    let clock = project.tempo_map().at_rate(48_000).unwrap();
    let heard = |project: &Project| {
        compile_events(project, &clock, track)
            .events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::NoteOff | EventKind::Pressure))
            .map(|e| (e.frame, e.key, e.kind, e.velocity))
            .collect::<Vec<_>>()
    };
    let expected = [
        (
            clock.frame_at(Tick(480)),
            60,
            EventKind::NoteOff,
            64.0 / 127.0,
        ),
        (clock.frame_at(Tick(720)), 60, EventKind::Pressure, 0.625),
        (clock.frame_at(Tick(936)), 67, EventKind::NoteOff, 0.0),
        (
            clock.frame_at(Tick(1080)),
            60,
            EventKind::NoteOff,
            64.0 / 127.0,
        ),
    ];
    assert_eq!(heard(project), expected);
    let before = project.snapshot();

    let merged = studio.consolidate_clips(&[clip, right], None);
    assert!(merged.changed, "{:?}", merged.message);
    assert_eq!(heard(studio.project()), expected);
    let merged_clip = ClipId(merged.changes.created[0]);
    let check_expressions = |project: &Project| {
        let notes = project.note_clip(merged_clip).unwrap().notes();
        assert_eq!(notes.len(), 3);
        assert_ne!(notes[0].id, note);
        assert_eq!(
            project.note_expression(notes[0].id),
            Some(&NoteExpression::default())
        );
        assert_eq!(
            project
                .note_expression(notes[1].id)
                .unwrap()
                .pressure_envelope,
            [ExprBreakpoint::new(Tick(240), 0.625)]
        );
        assert!(project.note_expression(notes[2].id).is_none());
    };
    check_expressions(studio.project());
    let saved = save_to_string(studio.project());
    assert!(studio.undo().changed);
    assert_eq!(studio.project().production(), before.production());
    assert_eq!(studio.project().note_clips(), before.note_clips());
    assert!(studio.redo().changed);
    assert_eq!(save_to_string(studio.project()), saved);
    let path = temp.0.join("merged.purloom");
    save_atomic(studio.project(), &path).unwrap();
    let reopened = open_project(&path).unwrap().project;
    check_expressions(&reopened);
    assert_eq!(heard(&reopened), expected);
}
