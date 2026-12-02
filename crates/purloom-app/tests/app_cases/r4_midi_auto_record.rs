use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{
    rdp_thin, ArpPattern, AutoRecordConfig, AutoRecordSession, AutoWriteMode, ScaleKind, Services,
    Studio,
};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{
    eval_curve_progress, hash_file, validate_project, AssetId, ClipId, Command, LaneId, LanePoint,
    NewNote, Note, Project, SegmentCurve, Shape, Target, Tick, TrackId, PPQ,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r4-midi-auto-{label}-{}-{}",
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

fn open_studio_with_track(folder: PathBuf, name: &str) -> (Studio, TrackId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder,
        Services::headless(),
    );
    let applied = studio.commit(Command::AddTrack {
        name: name.to_owned(),
    });
    assert!(applied.changed);
    let track_id = TrackId(applied.changes.created[0]);
    (studio, track_id)
}

fn create_note_clip(
    studio: &mut Studio,
    track: TrackId,
    start: Tick,
    length: Tick,
    notes: Vec<NewNote>,
) -> ClipId {
    let clip_id = ClipId(studio.project().next_id());
    let applied = studio.commit(Command::Batch(vec![
        Command::AddNoteClip {
            track,
            start,
            length,
        },
        Command::AddNotes {
            clip: clip_id,
            notes,
        },
    ]));
    assert!(applied.changed);
    clip_id
}

fn clip_notes(studio: &Studio, clip: ClipId) -> Vec<Note> {
    studio
        .project()
        .note_clip(clip)
        .expect("note clip must exist")
        .notes()
        .to_vec()
}

fn lane_for(studio: &Studio, target: &Target) -> (LaneId, Vec<LanePoint>) {
    let lane = studio
        .project()
        .lanes()
        .values()
        .find(|lane| lane.target == *target)
        .expect("lane for target must exist");
    (lane.id, lane.points().to_vec())
}

#[test]
fn quantize_straight_swing_strength_selected_and_single_undo() {
    let temp = TempDir::new("quantize");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Keys");
    let grid = PPQ / 4; // 240 ticks (16th note)

    let clip = create_note_clip(
        &mut studio,
        track,
        Tick(0),
        Tick(PPQ * 2),
        vec![
            NewNote {
                start: Tick(18),
                length: Tick(120),
                key: 60,
                velocity: 100,
            },
            NewNote {
                start: Tick(250),
                length: Tick(120),
                key: 62,
                velocity: 95,
            },
            NewNote {
                start: Tick(468),
                length: Tick(120),
                key: 64,
                velocity: 90,
            },
            NewNote {
                start: Tick(735),
                length: Tick(120),
                key: 65,
                velocity: 85,
            },
        ],
    );
    let original = clip_notes(&studio, clip);

    // 1. Straight quantize at 100% strength -> [0, 240, 480, 720]
    let applied = studio.quantize_notes(clip, grid, 0.0, 1.0);
    assert!(applied.changed);
    let snapped: Vec<i64> = clip_notes(&studio, clip)
        .iter()
        .map(|n| n.start.0)
        .collect();
    assert_eq!(snapped, vec![0, 240, 480, 720]);

    // 1-step undo restores original notes bit-for-bit (including NoteIds)
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // 2. Swing quantize (swing = 0.5 -> odd steps shift by +0.25 * 240 = +60 -> 300, 780)
    let swung = studio.quantize_notes(clip, grid, 0.5, 1.0);
    assert!(swung.changed);
    let swung_starts: Vec<i64> = clip_notes(&studio, clip)
        .iter()
        .map(|n| n.start.0)
        .collect();
    assert_eq!(swung_starts, vec![0, 300, 480, 780]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // 3. Partial strength (0.5) on selected note only (index 0: 18 -> 9)
    let mut selected = BTreeSet::new();
    selected.insert(original[0].id);
    let partial = studio.quantize_notes_selected(clip, Some(&selected), grid, 0.0, 0.5);
    assert!(partial.changed);
    let after_partial = clip_notes(&studio, clip);
    assert_eq!(after_partial[0].start, Tick(9));
    assert_eq!(after_partial[1..], original[1..]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);
}

#[test]
fn humanize_is_seed_deterministic_bounded_and_single_undo() {
    let temp = TempDir::new("humanize");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Drums");
    let clip_len = Tick(PPQ * 2);

    let seed_notes = vec![
        NewNote {
            start: Tick(0),
            length: Tick(240),
            key: 36,
            velocity: 1,
        },
        NewNote {
            start: Tick(480),
            length: Tick(240),
            key: 38,
            velocity: 90,
        },
        NewNote {
            start: Tick(960),
            length: Tick(240),
            key: 42,
            velocity: 64,
        },
        NewNote {
            start: Tick(clip_len.0 - 20),
            length: Tick(20),
            key: 46,
            velocity: 127,
        },
    ];
    let clip = create_note_clip(&mut studio, track, Tick(0), clip_len, seed_notes);
    let original = clip_notes(&studio, clip);

    let first = studio.humanize_notes(clip, 0xCAFE_BABE_1234_5678, 35, 18);
    assert!(first.changed);
    let pass_one = clip_notes(&studio, clip);
    assert_ne!(pass_one, original);

    // Verify all humanized notes stay strictly inside clip & MIDI bounds.
    for note in &pass_one {
        assert!(note.start.0 >= 0 && note.start.0 < clip_len.0);
        assert!(note.length.0 >= 1);
        assert!(note.start.0 + note.length.0 <= clip_len.0);
        assert!((1..=127).contains(&note.velocity));
    }

    // 1-step undo restores original bit-for-bit.
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // Re-running with identical seed reproduces identical notes bit-for-bit.
    let second = studio.humanize_notes(clip, 0xCAFE_BABE_1234_5678, 35, 18);
    assert!(second.changed);
    assert_eq!(clip_notes(&studio, clip), pass_one);

    // Different seed produces distinct variation.
    assert!(studio.undo().changed);
    let third = studio.humanize_notes(clip, 0xDEAD_BEEF_9999_0001, 35, 18);
    assert!(third.changed);
    assert_ne!(clip_notes(&studio, clip), pass_one);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);
}

#[test]
fn scale_lock_and_transpose_accuracy_across_scales_and_single_undo() {
    let temp = TempDir::new("scale-lock");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Lead");

    // Chromatic octave C4 (60) through B4 (71).
    let chromatic: Vec<NewNote> = (0..12_u8)
        .map(|i| NewNote {
            start: Tick(i64::from(i) * 120),
            length: Tick(100),
            key: 60 + i,
            velocity: 100,
        })
        .collect();
    let clip = create_note_clip(&mut studio, track, Tick(0), Tick(PPQ * 4), chromatic);
    let original = clip_notes(&studio, clip);

    // C Major, 0 shift: sharps snap downward to diatonic neighbors.
    assert!(
        studio
            .scale_lock_and_transpose(clip, 0, ScaleKind::Major, 0)
            .changed
    );
    let c_major_keys: Vec<u8> = clip_notes(&studio, clip).iter().map(|n| n.key).collect();
    assert_eq!(
        c_major_keys,
        vec![60, 60, 62, 62, 64, 65, 65, 67, 67, 69, 69, 71]
    );
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // Test every ScaleKind with non-zero transpose (+5 semitones, root D = 2).
    let all_scales = [
        ScaleKind::Major,
        ScaleKind::NaturalMinor,
        ScaleKind::HarmonicMinor,
        ScaleKind::Dorian,
        ScaleKind::PentatonicMajor,
        ScaleKind::PentatonicMinor,
        ScaleKind::Blues,
        ScaleKind::Chromatic,
    ];
    for scale in all_scales {
        let applied = studio.scale_lock_and_transpose(clip, 2, scale, 5);
        assert!(applied.changed, "scale {scale:?} with +5 shift must change");
        for note in clip_notes(&studio, clip) {
            assert!(
                scale.contains_pitch_class(2, note.key),
                "note {} must belong to D {scale:?}",
                note.key
            );
        }
        assert!(studio.undo().changed);
        assert_eq!(clip_notes(&studio, clip), original);
    }
}

#[test]
fn legato_extends_and_trims_to_zero_overlap_preserving_chords_and_single_undo() {
    let temp = TempDir::new("legato");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Strings");

    let clip = create_note_clip(
        &mut studio,
        track,
        Tick(0),
        Tick(PPQ * 4),
        vec![
            // Chord at tick 0 (short)
            NewNote {
                start: Tick(0),
                length: Tick(120),
                key: 60,
                velocity: 90,
            },
            NewNote {
                start: Tick(0),
                length: Tick(150),
                key: 64,
                velocity: 90,
            },
            // Overlapping note at tick 960 (extends past 1440!)
            NewNote {
                start: Tick(960),
                length: Tick(800),
                key: 65,
                velocity: 95,
            },
            // Final note at tick 1440
            NewNote {
                start: Tick(1440),
                length: Tick(300),
                key: 67,
                velocity: 100,
            },
        ],
    );
    let original = clip_notes(&studio, clip);

    let gap = 20;
    assert!(studio.legato_notes(clip, gap).changed);
    let notes = clip_notes(&studio, clip);

    // Chord members both extend to 960 - 20 = 940.
    assert_eq!(notes[0].length, Tick(940));
    assert_eq!(notes[1].length, Tick(940));
    // Overlapping note trimmed to 1440 - 960 - 20 = 460.
    assert_eq!(notes[2].length, Tick(460));
    // Last note unchanged.
    assert_eq!(notes[3].length, Tick(300));

    // Verify strict zero-overlap between distinct onset groups.
    for pair in notes.windows(2) {
        if pair[0].start < pair[1].start {
            assert!(pair[0].start.0 + pair[0].length.0 <= pair[1].start.0);
        }
    }

    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);
}

#[test]
fn velocity_ramp_linear_and_curved_with_single_undo() {
    let temp = TempDir::new("vel-ramp");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Perc");

    let clip = create_note_clip(
        &mut studio,
        track,
        Tick(0),
        Tick(PPQ * 2),
        vec![
            NewNote {
                start: Tick(0),
                length: Tick(100),
                key: 60,
                velocity: 80,
            },
            NewNote {
                start: Tick(240),
                length: Tick(100),
                key: 60,
                velocity: 80,
            },
            NewNote {
                start: Tick(480),
                length: Tick(100),
                key: 60,
                velocity: 80,
            },
            NewNote {
                start: Tick(720),
                length: Tick(100),
                key: 60,
                velocity: 80,
            },
            NewNote {
                start: Tick(960),
                length: Tick(100),
                key: 60,
                velocity: 80,
            },
        ],
    );
    let original = clip_notes(&studio, clip);

    // Linear ramp 20 -> 120: [20, 45, 70, 95, 120]
    assert!(studio.velocity_ramp(clip, 20, 120, 0.0).changed);
    let linear_vels: Vec<u8> = clip_notes(&studio, clip)
        .iter()
        .map(|n| n.velocity)
        .collect();
    assert_eq!(linear_vels, vec![20, 45, 70, 95, 120]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // Curved ramp (tension = 0.6) matches purloom_core::eval_curve_progress
    assert!(studio.velocity_ramp(clip, 20, 120, 0.6).changed);
    let curved_vels: Vec<u8> = clip_notes(&studio, clip)
        .iter()
        .map(|n| n.velocity)
        .collect();
    let expected: Vec<u8> = [0.0, 0.25, 0.5, 0.75, 1.0]
        .iter()
        .map(|&t| {
            let u = eval_curve_progress(t, SegmentCurve::Curve { tension: 0.6 });
            (20.0 + 100.0 * u).round() as u8
        })
        .collect();
    assert_eq!(curved_vels, expected);
    assert!(
        curved_vels[2] > 70,
        "positive tension bends midpoint upward"
    );

    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);
}

#[test]
fn arpeggiator_patterns_octaves_and_single_undo() {
    let temp = TempDir::new("arp");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Synth");

    // Chord inserted in non-sorted pitch order: G4(67), C4(60), E4(64) for 1440 ticks.
    let clip = create_note_clip(
        &mut studio,
        track,
        Tick(0),
        Tick(PPQ * 4),
        vec![
            NewNote {
                start: Tick(0),
                length: Tick(1440),
                key: 67,
                velocity: 100,
            },
            NewNote {
                start: Tick(0),
                length: Tick(1440),
                key: 60,
                velocity: 105,
            },
            NewNote {
                start: Tick(0),
                length: Tick(1440),
                key: 64,
                velocity: 110,
            },
        ],
    );
    let original = clip_notes(&studio, clip);

    // Up, 2 octaves, step 240 -> 6 steps: [60, 64, 67, 72, 76, 79]
    assert!(
        studio
            .arpeggiate_notes(clip, 240, ArpPattern::Up, 2)
            .changed
    );
    let up_notes = clip_notes(&studio, clip);
    let up_keys: Vec<u8> = up_notes.iter().map(|n| n.key).collect();
    let up_starts: Vec<i64> = up_notes.iter().map(|n| n.start.0).collect();
    assert_eq!(up_keys, vec![60, 64, 67, 72, 76, 79]);
    assert_eq!(up_starts, vec![0, 240, 480, 720, 960, 1200]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // Down, 1 octave, step 240 -> [67, 64, 60, 67, 64, 60]
    assert!(
        studio
            .arpeggiate_notes(clip, 240, ArpPattern::Down, 1)
            .changed
    );
    let down_keys: Vec<u8> = clip_notes(&studio, clip).iter().map(|n| n.key).collect();
    assert_eq!(down_keys, vec![67, 64, 60, 67, 64, 60]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // UpDown, 1 octave, step 240 -> [60, 64, 67, 64, 60, 64]
    assert!(
        studio
            .arpeggiate_notes(clip, 240, ArpPattern::UpDown, 1)
            .changed
    );
    let updown_keys: Vec<u8> = clip_notes(&studio, clip).iter().map(|n| n.key).collect();
    assert_eq!(updown_keys, vec![60, 64, 67, 64, 60, 64]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);

    // ChordOrder preserves insertion order [67, 60, 64, 67, 60, 64]
    assert!(
        studio
            .arpeggiate_notes(clip, 240, ArpPattern::ChordOrder, 1)
            .changed
    );
    let chord_keys: Vec<u8> = clip_notes(&studio, clip).iter().map(|n| n.key).collect();
    assert_eq!(chord_keys, vec![67, 60, 64, 67, 60, 64]);
    assert!(studio.undo().changed);
    assert_eq!(clip_notes(&studio, clip), original);
}

#[test]
fn slice_transients_to_notes_detects_percussion_onsets_and_single_undo() {
    let temp = TempDir::new("transients");
    let (mut studio, audio_track) = open_studio_with_track(temp.0.clone(), "Break");
    let midi_track_applied = studio.commit(Command::AddTrack {
        name: "Sliced MIDI".to_owned(),
    });
    assert!(midi_track_applied.changed);
    let midi_track = TrackId(midi_track_applied.changes.created[0]);

    // 2.0 seconds at 48 kHz = 4 beats at default 120 BPM (0.5 s = 24,000 frames = 960 ticks).
    let sample_rate = 48_000_u32;
    let total_frames = sample_rate as usize * 2;
    let mut samples = vec![0.0_f32; total_frames];
    let hit_frames = [2_400_usize, 26_400, 50_400, 74_400]; // 0.05s, 0.55s, 1.05s, 1.55s
    let burst_len = 2_400_usize; // 50 ms decaying percussive hit
    for &onset in &hit_frames {
        for i in 0..burst_len {
            let t = i as f32 / sample_rate as f32;
            let env = (-t * 60.0).exp();
            let tone = (TAU * 180.0 * t).sin() + 0.6 * (TAU * 1_900.0 * t).sin();
            samples[onset + i] += (0.55 * env * tone).clamp(-0.95, 0.95);
        }
    }

    let audio_dir = temp.0.join("audio");
    fs::create_dir_all(&audio_dir).unwrap();
    let wav_path = audio_dir.join("perc.wav");
    let wav_bytes = encode_wav(
        &samples,
        1,
        sample_rate,
        OutputFormat::Float32,
        Dither::None,
    )
    .expect("encode_wav must succeed");
    fs::write(&wav_path, wav_bytes).unwrap();
    let content_hash = hash_file(&wav_path).expect("hash_file must succeed");

    let asset_id = AssetId(studio.project().next_id());
    let audio_clip_id = ClipId(asset_id.0 + 1);
    let setup = studio.commit(Command::Batch(vec![
        Command::AddAsset {
            rel_path: "audio/perc.wav".to_owned(),
            content_hash,
            channels: 1,
            sample_rate,
            frames: total_frames as i64,
        },
        Command::AddClip {
            track: audio_track,
            asset: asset_id,
            start: Tick(PPQ),
            source_offset: 0,
            source_frames: total_frames as i64,
        },
    ]));
    assert!(setup.changed);
    let before_slice = studio.project().snapshot();

    let sliced = studio.slice_transients_to_notes(audio_clip_id, midi_track, 36, 0.25);
    assert!(sliced.changed, "transient slicing must commit a MIDI clip");
    validate_project(studio.project()).expect("sliced project must remain valid");

    let created_clips: Vec<_> = studio.project().track_note_clips(midi_track).collect();
    assert_eq!(created_clips.len(), 1);
    let midi_clip = created_clips[0];
    assert_eq!(midi_clip.start, Tick(PPQ));
    let notes = midi_clip.notes();
    assert_eq!(
        notes.len(),
        4,
        "expected 4 percussion hits, got {:?}",
        notes
    );

    // At 120 BPM & 48 kHz: 1 frame = 960 / 24_000 = 0.04 ticks.
    let expected_ticks = [96_i64, 1056, 2016, 2976];
    for (idx, (note, &expected)) in notes.iter().zip(expected_ticks.iter()).enumerate() {
        let error = (note.start.0 - expected).abs();
        assert!(
            error <= 30,
            "transient {idx} at tick {} deviated from expected {expected} by {error}",
            note.start.0
        );
        assert_eq!(note.key, 36 + idx as u8);
        assert!(note.velocity >= 40);
        assert!(note.length.0 >= 1);
    }

    // 1-step undo removes the created MIDI clip and restores exact prior musical state
    // (project.next_id advances monotonically per D26 stable-ID invariant).
    assert!(studio.undo().changed);
    validate_project(studio.project()).expect("undone project must remain valid");
    assert_eq!(studio.project().note_clips(), before_slice.note_clips());
    assert_eq!(studio.project().clips(), before_slice.clips());
    assert_eq!(studio.project().tracks(), before_slice.tracks());
    assert_eq!(studio.project().assets(), before_slice.assets());
    assert_eq!(studio.project().lanes(), before_slice.lanes());
    assert!(studio.project().note_clips().is_empty());
}

#[test]
fn rdp_thin_reduces_dense_samples_while_preserving_peaks_within_epsilon() {
    // 1. 200 collinear linear samples collapse to exactly 2 keypoints.
    let linear: Vec<(Tick, f64)> = (0..200).map(|i| (Tick(i * 10), i as f64 / 199.0)).collect();
    let thinned_linear = rdp_thin(&linear, 0.005);
    assert_eq!(thinned_linear.len(), 2);
    assert_eq!(thinned_linear[0], linear[0]);
    assert_eq!(thinned_linear[1], linear[199]);

    // 2. 200 dense double-peak sine samples thin dramatically while every sample stays within epsilon.
    let epsilon = 0.01;
    let dense: Vec<(Tick, f64)> = (0..200)
        .map(|i| {
            let phase = (i as f64 / 199.0) * std::f64::consts::TAU * 1.5;
            let val = 0.5 + 0.45 * phase.sin();
            (Tick(i * 20), val)
        })
        .collect();
    let thinned = rdp_thin(&dense, epsilon);
    assert!(
        thinned.len() <= 30,
        "expected substantial thinning from 200 samples, got {}",
        thinned.len()
    );
    assert_eq!(thinned.first().unwrap().0, dense.first().unwrap().0);
    assert_eq!(thinned.last().unwrap().0, dense.last().unwrap().0);

    // Every original sample must lie within epsilon of the piecewise linear thinned curve.
    for &(tick, orig_val) in &dense {
        let right = thinned.partition_point(|&(t, _)| t < tick);
        let approx = if right == 0 {
            thinned[0].1
        } else if right >= thinned.len() {
            thinned[thinned.len() - 1].1
        } else if thinned[right].0 == tick {
            thinned[right].1
        } else {
            let (t0, v0) = thinned[right - 1];
            let (t1, v1) = thinned[right];
            let frac = (tick.0 - t0.0) as f64 / (t1.0 - t0.0) as f64;
            v0 + (v1 - v0) * frac
        };
        assert!(
            (orig_val - approx).abs() <= epsilon + 1.0e-12,
            "sample at {:?}: orig={orig_val} approx={approx} exceeded epsilon={epsilon}",
            tick
        );
    }
}

#[test]
fn auto_record_off_and_read_never_mutate_lane() {
    let temp = TempDir::new("auto-off-read");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Pad");
    let target = Target::Gain(track);

    let seed = studio.commit(Command::AddLane {
        target: target.clone(),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 0.4,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(PPQ * 4),
                value: 0.4,
                shape: Shape::Linear,
            },
        ],
    });
    assert!(seed.changed);
    let baseline = studio.project().snapshot();

    for mode in [AutoWriteMode::Off, AutoWriteMode::Read] {
        let mut session = studio.begin_auto_record(mode);
        session.arm_target(target.clone(), 0.9);
        session.start_transport(Tick(0));
        session.begin_touch(target.clone(), Tick(480), 0.9);
        session.record_sample(target.clone(), Tick(960), 0.1);
        assert!(!session.end_touch(&mut studio, &target, Tick(1440)).changed);
        session.stop_transport(Tick(1920));
        assert!(!studio.flush_auto_record(&mut session).changed);
        assert_eq!(*studio.project(), baseline);
    }
}

#[test]
fn auto_record_touch_rdp_returns_to_baseline_and_single_undo() {
    let temp = TempDir::new("auto-touch");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Lead");
    let target = Target::Gain(track);

    let seed = studio.commit(Command::AddLane {
        target: target.clone(),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 0.25,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(PPQ * 8),
                value: 0.25,
                shape: Shape::Linear,
            },
        ],
    });
    assert!(seed.changed);
    let (lane_id, original_points) = lane_for(&studio, &target);

    let config = AutoRecordConfig {
        rdp_epsilon: 0.01,
        touch_return_ticks: 240,
    };
    let mut session = AutoRecordSession::with_config(AutoWriteMode::Touch, config);
    session.start_transport(Tick(0));

    // Record 200 dense samples from tick 960 to 1955 with a sharp peak at 0.95 midway.
    session.begin_touch(target.clone(), Tick(960), 0.25);
    for i in 0..200_i64 {
        let t = Tick(960 + i * 5);
        let x = i as f64 / 199.0;
        let peak = if x <= 0.5 {
            0.25 + 1.4 * x
        } else {
            0.95 - 0.7 * (x - 0.5)
        };
        session.record_sample(target.clone(), t, peak as f32);
    }

    let end_tick = Tick(1955);
    let applied = session.end_touch(&mut studio, &target, end_tick);
    assert!(applied.changed);
    validate_project(studio.project()).expect("touch automation lane must be valid");

    let lane = studio.project().lane(lane_id).unwrap();
    // 200 dense samples should thin down to a tiny set of faithful keypoints (< 15 total).
    assert!(
        lane.points().len() < 15,
        "expected RDP thinning to reduce 200 dense samples, got {} points",
        lane.points().len()
    );
    // Pre-touch baseline untouched.
    assert!((lane.value_at(Tick(480)).unwrap() - 0.25).abs() < 1.0e-6);
    // Mid-gesture peak preserved within epsilon.
    let mid_val = lane.value_at(Tick(960 + 100 * 5)).unwrap();
    assert!(
        (mid_val - 0.95).abs() <= config.rdp_epsilon + 0.01,
        "peak was {mid_val}, expected near 0.95"
    );
    // Smooth return ramp reaches underlying baseline (0.25) at end_tick + 240 = 2195.
    let return_tick = Tick(end_tick.0 + config.touch_return_ticks);
    assert!(
        (lane.value_at(return_tick).unwrap() - 0.25).abs() < 1.0e-6,
        "Touch must return smoothly to baseline at return_tick"
    );
    let mid_return = lane.value_at(Tick(end_tick.0 + 120)).unwrap();
    assert!(
        mid_return > 0.25 && mid_return < 0.60,
        "mid-return ramp value {mid_return} should interpolate smoothly toward 0.25"
    );

    // 1-step undo restores prior lane bit-for-bit.
    assert!(studio.undo().changed);
    assert_eq!(
        studio.project().lane(lane_id).unwrap().points(),
        original_points
    );
}

#[test]
fn auto_record_latch_and_write_modes_clamp_dedup_and_single_undo() {
    let temp = TempDir::new("auto-latch-write");
    let (mut studio, track) = open_studio_with_track(temp.0.clone(), "Bass");
    let target = Target::Gain(track);

    let seed = studio.commit(Command::AddLane {
        target: target.clone(),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 0.2,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(1200),
                value: 0.9,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(2400),
                value: 0.2,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(3840),
                value: 0.2,
                shape: Shape::Linear,
            },
        ],
    });
    assert!(seed.changed);
    let (lane_id, original_points) = lane_for(&studio, &target);

    // --- LATCH MODE ---
    let mut latch = AutoRecordSession::new(AutoWriteMode::Latch);
    latch.start_transport(Tick(0));
    latch.begin_touch(target.clone(), Tick(960), 0.7);
    // Duplicate same-tick + non-finite + out-of-range clamping checks (Gain domain is [0.0, 4.0]).
    latch.record_sample(target.clone(), Tick(1200), f32::NAN);
    latch.record_sample(target.clone(), Tick(1200), f32::INFINITY);
    latch.record_sample(target.clone(), Tick(1200), 0.4);
    latch.record_sample(target.clone(), Tick(1200), 5.25); // overwrites 0.4, clamps to 4.0
    latch.record_sample(target.clone(), Tick(1440), -0.5); // clamps to 0.0
    latch.record_sample(target.clone(), Tick(1440), 0.8); // overwrites same tick -> 0.8
    assert!(!latch.end_touch(&mut studio, &target, Tick(1440)).changed);
    assert!(latch.is_latched(&target));

    latch.stop_transport(Tick(2880));
    let latch_applied = latch.flush_to_studio(&mut studio);
    assert!(latch_applied.changed);
    validate_project(studio.project()).expect("latch lane must pass validation");

    let lane = studio.project().lane(lane_id).unwrap();
    // Before first touch (t=0..959) remains on original ramp (at t=480, lerp(0.2, 0.9, 480/1200)=0.48).
    assert!((lane.value_at(Tick(480)).unwrap() - 0.48).abs() < 1.0e-3);
    // Same-tick overwritten & clamped peak at 1200 is 4.0.
    assert!((lane.value_at(Tick(1200)).unwrap() - 4.0).abs() < 1.0e-6);
    // Latched value 0.8 is held continuously through transport stop (2880).
    assert!((lane.value_at(Tick(2100)).unwrap() - 0.8).abs() < 1.0e-6);
    assert!((lane.value_at(Tick(2880)).unwrap() - 0.8).abs() < 1.0e-6);

    // 1-step undo restores exact prior lane.
    assert!(studio.undo().changed);
    assert_eq!(
        studio.project().lane(lane_id).unwrap().points(),
        original_points
    );

    // --- WRITE MODE ---
    let mut write = AutoRecordSession::new(AutoWriteMode::Write);
    write.arm_target(target.clone(), 0.35);
    write.start_transport(Tick(480));
    // Overwrites continuously across [480, 2640], wiping out the old (1200, 0.9) peak!
    write.record_sample(target.clone(), Tick(1600), 0.55);
    write.stop_transport(Tick(2640));
    let write_applied = write.flush_to_studio(&mut studio);
    assert!(write_applied.changed);
    validate_project(studio.project()).expect("write lane must pass validation");

    let lane = studio.project().lane(lane_id).unwrap();
    // At tick 1200, old 0.9 peak is gone; value lies on linear segment 0.35 (480) -> 0.55 (1600).
    let expected_1200 = 0.35 + (0.55 - 0.35) * ((1200.0 - 480.0) / (1600.0 - 480.0));
    assert!((lane.value_at(Tick(1200)).unwrap() - expected_1200).abs() < 0.01);
    assert!((lane.value_at(Tick(2640)).unwrap() - 0.55).abs() < 1.0e-6);

    // 1-step undo restores exact prior lane.
    assert!(studio.undo().changed);
    assert_eq!(
        studio.project().lane(lane_id).unwrap().points(),
        original_points
    );
}
