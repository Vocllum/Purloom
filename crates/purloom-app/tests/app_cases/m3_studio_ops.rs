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
