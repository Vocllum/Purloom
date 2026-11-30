mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::collections::{BTreeMap, HashSet};
use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use purloom_app::studio::{
    AutoWeaveSurface, CueRouting, FreezeOptions, SendSpec, SendTap, Services, Studio, TrackKind,
};
use purloom_app::{AppAction, PlaybackState, ViewContext, Workbench};
use purloom_audio_io::{encode_wav, import_wav, Dither, OutputFormat};
use purloom_core::{
    AssetId, ClipId, ClipMixProps, ClipWarpSpec, Command, DeviceId, ExprBreakpoint, LanePoint,
    LauncherSlot, LoopRange, ModuleKind, NewNote, NoteExpression, NoteId, Project,
    SegmentCurve as CoreSegmentCurve, Shape, Target, Tempo, TempoMap, Tick, TrackId, TrackMix,
    WarpPin, WarpStretchMode, PPQ, SUITE_KIND,
};
use purloom_engine::factory_def;
use purloom_gfx::{rasterize, Image, Point, Rect, Scene};
use purloom_ui::theme::{
    AmbientBackdropMode, BackdropKind, Theme, ThemePreset, TEXT_10, TEXT_11, TEXT_12, TEXT_13,
};
use purloom_ui::views::{
    ArrangementAction, DeviceMode, LauncherDockMode, NavAction, PageCrumb, PreferencesTab,
    StripDensity,
};
use purloom_ui::{Event, Modifiers, TextSystem, Ui};
use studio_e2e_support::device::{factory as sim_playback_factory, Devices};

const PROOF_WIDTH: u32 = 1_440;
const PROOF_HEIGHT: u32 = 900;
const MIN_PNG_BYTES: usize = 10_240;
const BAR: i64 = PPQ * 4;
const SAMPLE_RATE: u32 = 48_000;
const CALLBACK_FRAMES: usize = 512;
const CALLBACK_SECONDS: f64 = CALLBACK_FRAMES as f64 / SAMPLE_RATE as f64;
const CALLBACK_NS: u64 = 10_666_667;

struct TempDir {
    root: PathBuf,
    project: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "purloom-r6-dia-proofs-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("Midnight_Tide");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&project).expect("create temp proof studio directory");
        Self { root, project }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn proof_output_dir() -> PathBuf {
    let dir = std::env::var_os("PURLOOM_R6_PROOF_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("target")
                .join("r6_dia_proofs")
        });
    fs::create_dir_all(&dir).expect("create R6 proof output directory");
    dir
}

/// Synthesizes an expressive stereo vocal/transient PCM buffer so waveforms have
/// clear syllabic peaks, vibrato harmonics, and stereo L/R movement rather than flat blocks.
fn synthesize_vocal_pcm(frames: usize, rate: u32, phrase_seed: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    let sr = rate as f32;
    let beats_per_sec = 2.0_f32; // 120 BPM
    for i in 0..frames {
        let t = i as f32 / sr;
        let beat_pos = t * beats_per_sec;
        let syllable = (beat_pos * 2.0 + phrase_seed).fract();
        let attack = (syllable * 18.0).min(1.0);
        let decay = (-(syllable - 0.08).max(0.0) * 3.6).exp();
        let phrase_gate = if ((beat_pos + phrase_seed * 0.5) as u32) % 4 == 3 && syllable > 0.55 {
            0.12
        } else {
            1.0
        };
        let env = attack * decay * phrase_gate;

        let vib = 1.0 + 0.012 * (TAU * 5.4 * t + phrase_seed).sin();
        let f0 = (220.0 + 55.0 * (TAU * 0.37 * t + phrase_seed).sin()) * vib;
        let harmonic = 0.58 * (TAU * f0 * t).sin()
            + 0.27 * (TAU * 2.0 * f0 * t + 0.4).sin()
            + 0.14 * (TAU * 3.0 * f0 * t + 1.1).sin()
            + 0.08 * (TAU * 5.0 * f0 * t).sin();
        // Crisp consonant transient at syllable onset.
        let transient = if syllable < 0.035 {
            let burst = ((i as f32 * 0.37 + phrase_seed * 17.0).sin()
                * (i as f32 * 1.13 + 3.0).cos())
                * (1.0 - syllable / 0.035);
            burst * 0.48
        } else {
            0.0
        };
        let pan_l = 0.88 + 0.12 * (TAU * 0.5 * t).sin();
        let pan_r = 0.88 - 0.12 * (TAU * 0.5 * t).sin();
        let sample = (harmonic * env * 0.78 + transient).clamp(-0.96, 0.96);
        out.push((sample * pan_l).clamp(-0.98, 0.98));
        out.push((sample * pan_r * 0.95).clamp(-0.98, 0.98));
    }
    out
}

fn import_synthesized_wav(
    studio: &mut Studio,
    folder: &Path,
    stem: &str,
    frames: usize,
    phrase_seed: f32,
) -> AssetId {
    let media_dir = folder.join("media");
    fs::create_dir_all(&media_dir).expect("create project media directory");
    let samples = synthesize_vocal_pcm(frames, SAMPLE_RATE, phrase_seed);
    let wav_bytes = encode_wav(&samples, 2, SAMPLE_RATE, OutputFormat::Pcm24, Dither::None)
        .expect("encode wav");
    let target = media_dir.join(format!("{stem}.wav"));
    fs::write(&target, wav_bytes).expect("write project media wav");
    let imported = import_wav(folder, &target).expect("import wav into project media");
    let applied = studio.commit(imported.add_asset());
    assert!(applied.changed, "add audio asset {stem}");
    AssetId(applied.changes.created[0])
}

fn add_factory_suite(studio: &mut Studio, track: TrackId, position: usize, kind: &str) -> DeviceId {
    let def = factory_def(kind, 1)
        .unwrap_or_else(|| panic!("factory template {kind}@1 must exist"))
        .unwrap_or_else(|err| panic!("factory template {kind}@1 failed to parse: {err}"));
    let applied = studio.commit(Command::AddSuiteDevice {
        track,
        position,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: BTreeMap::new(),
        inner: def.suite,
    });
    assert!(applied.changed, "add suite device {kind}");
    DeviceId(applied.changes.created[0])
}

struct RichStudioFixture {
    _temp: TempDir,
    wb: Workbench,
    devices: Devices,
    lead_row: usize,
    lead_synth_device: DeviceId,
    lead_note_clip: ClipId,
    vocal_track: TrackId,
    vocal_audio_clip: ClipId,
}

fn build_rich_studio_fixture(tag: &str, stage_ghost_proposal: bool) -> RichStudioFixture {
    let temp = TempDir::new(tag);

    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        temp.project.clone(),
        Services::headless(),
    );

    // Musical 120 BPM project with 4-bar loop region.
    let tempo_map = TempoMap::constant(Tempo::from_bpm(120).expect("valid 120 BPM"));
    assert!(studio.commit(Command::SetTempoMap { tempo_map }).changed);
    assert!(
        studio
            .commit(Command::SetLoopRange(Some(LoopRange {
                start: Tick(0),
                end: Tick(BAR * 4),
            })))
            .changed
    );

    // Track 1: Drums (Drum Machine + Compressor, linked clip pool, launcher scenes)
    let drums_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Drums".to_owned(),
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, drums_track, 0, "purloom.drum-machine");
    add_factory_suite(&mut studio, drums_track, 1, "purloom.compressor");
    let drums_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track: drums_track,
                start: Tick(0),
                length: Tick(BAR * 2),
            })
            .changes
            .created[0],
    );
    let mut drum_notes = Vec::new();
    for bar in 0..2 {
        let base = bar * BAR;
        for beat in 0..4 {
            let t = base + beat * PPQ;
            if beat == 0 || beat == 2 {
                drum_notes.push(NewNote {
                    start: Tick(t),
                    length: Tick(PPQ / 2),
                    key: 36,
                    velocity: 118,
                });
            }
            if beat == 1 || beat == 3 {
                drum_notes.push(NewNote {
                    start: Tick(t),
                    length: Tick(PPQ / 2),
                    key: 38,
                    velocity: 110,
                });
            }
            for eighth in 0..2 {
                drum_notes.push(NewNote {
                    start: Tick(t + eighth * (PPQ / 2)),
                    length: Tick(PPQ / 4),
                    key: 42,
                    velocity: if eighth == 0 { 94 } else { 72 },
                });
            }
        }
    }
    assert!(
        studio
            .commit(Command::AddNotes {
                clip: drums_clip,
                notes: drum_notes,
            })
            .changed
    );
    assert!(
        studio
            .duplicate_clip_linked(drums_clip, drums_track, Tick(BAR * 2))
            .changed
    );
    assert!(
        studio
            .commit(Command::SetTrackMix {
                id: drums_track,
                mix: TrackMix {
                    gain: 0.92,
                    pan: 0.0,
                    mute: false,
                    solo: false,
                },
            })
            .changed
    );

    // Track 2: Bass (FM Synth + Peak EQ + curved automation lane)
    let bass_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "FM Bass".to_owned(),
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, bass_track, 0, "purloom.fm-synth");
    add_factory_suite(&mut studio, bass_track, 1, "purloom.peak-eq");
    let bass_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track: bass_track,
                start: Tick(0),
                length: Tick(BAR * 4),
            })
            .changes
            .created[0],
    );
    let bass_pitches: [(i64, i64, u8, u8); 12] = [
        (0, PPQ * 3 / 2, 36, 112),
        (PPQ * 3 / 2, PPQ / 2, 36, 92),
        (PPQ * 2, PPQ, 43, 104),
        (PPQ * 3, PPQ, 39, 98),
        (BAR, PPQ * 3 / 2, 41, 110),
        (BAR + PPQ * 3 / 2, PPQ / 2, 41, 90),
        (BAR + PPQ * 2, PPQ * 2, 43, 102),
        (BAR * 2, PPQ * 2, 44, 108),
        (BAR * 2 + PPQ * 2, PPQ * 2, 43, 100),
        (BAR * 3, PPQ * 3 / 2, 39, 106),
        (BAR * 3 + PPQ * 3 / 2, PPQ, 38, 96),
        (BAR * 3 + PPQ * 5 / 2, PPQ * 3 / 2, 36, 114),
    ];
    assert!(
        studio
            .commit(Command::AddNotes {
                clip: bass_clip,
                notes: bass_pitches
                    .into_iter()
                    .map(|(start, length, key, velocity)| NewNote {
                        start: Tick(start),
                        length: Tick(length),
                        key,
                        velocity,
                    })
                    .collect(),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::AddLane {
                target: Target::Gain(bass_track),
                points: vec![
                    LanePoint {
                        tick: Tick(0),
                        value: 0.72,
                        shape: Shape::Linear,
                    },
                    LanePoint {
                        tick: Tick(BAR * 2),
                        value: 0.96,
                        shape: Shape::Linear,
                    },
                    LanePoint {
                        tick: Tick(BAR * 4),
                        value: 0.80,
                        shape: Shape::Linear,
                    },
                ],
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetSegmentCurve {
                target: Target::Gain(bass_track),
                tick: Tick(0),
                curve: Some(CoreSegmentCurve::SCurve { tension: 0.65 }),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetSegmentCurve {
                target: Target::Gain(bass_track),
                tick: Tick(BAR * 2),
                curve: Some(CoreSegmentCurve::Curve { tension: -0.45 }),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetTrackMix {
                id: bass_track,
                mix: TrackMix {
                    gain: 0.88,
                    pan: -0.08,
                    mute: false,
                    solo: false,
                },
            })
            .changed
    );

    // Track 3: Lead Synth (Mod Matrix Voice 9-node modular graph + Reverb + Delay + Compressor + MPE notes + AutoWeave Surface)
    let lead_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Lead Synth".to_owned(),
            })
            .changes
            .created[0],
    );
    let lead_synth_device =
        add_factory_suite(&mut studio, lead_track, 0, "purloom.mod-matrix-voice");
    add_factory_suite(&mut studio, lead_track, 1, "purloom.reverb");
    add_factory_suite(&mut studio, lead_track, 2, "purloom.delay");
    add_factory_suite(&mut studio, lead_track, 3, "purloom.compressor");

    let lead_surface = AutoWeaveSurface::synthesize(studio.project(), lead_synth_device, 4)
        .expect("synthesize AutoWeave surface for Lead Synth");
    assert!(
        studio
            .set_device_surface(lead_synth_device, Some(lead_surface))
            .changed
    );

    let lead_note_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track: lead_track,
                start: Tick(0),
                length: Tick(BAR * 4),
            })
            .changes
            .created[0],
    );
    // Rich multi-octave chord + melody progression in C minor across C4..G5
    let lead_notes: Vec<NewNote> = vec![
        // Bar 1: Cm9 voicing + rising melody
        (0, PPQ * 2, 60, 104),
        (0, PPQ * 2, 63, 96),
        (0, PPQ * 2, 67, 100),
        (0, PPQ * 2, 70, 92),
        (PPQ * 2, PPQ, 74, 114),
        (PPQ * 3, PPQ, 72, 108),
        // Bar 2: Fm7 + expressive pitch-glide lead
        (BAR, PPQ * 2, 53, 98),
        (BAR, PPQ * 2, 60, 94),
        (BAR, PPQ * 2, 65, 102),
        (BAR, PPQ * 2, 68, 96),
        (BAR + PPQ, PPQ * 2, 75, 118),
        (BAR + PPQ * 3, PPQ, 74, 106),
        // Bar 3: AbMaj7
        (BAR * 2, PPQ * 3, 56, 100),
        (BAR * 2, PPQ * 3, 63, 94),
        (BAR * 2, PPQ * 3, 67, 98),
        (BAR * 2, PPQ * 3, 72, 112),
        (BAR * 2 + PPQ * 3, PPQ, 77, 120),
        // Bar 4: G7alt turnaround
        (BAR * 3, PPQ * 2, 55, 102),
        (BAR * 3, PPQ * 2, 62, 95),
        (BAR * 3, PPQ * 2, 67, 104),
        (BAR * 3, PPQ * 2, 71, 98),
        (BAR * 3 + PPQ * 2, PPQ, 79, 122),
        (BAR * 3 + PPQ * 3, PPQ, 74, 110),
    ]
    .into_iter()
    .map(|(start, length, key, velocity)| NewNote {
        start: Tick(start),
        length: Tick(length),
        key,
        velocity,
    })
    .collect();
    let lead_notes_applied = studio.commit(Command::AddNotes {
        clip: lead_note_clip,
        notes: lead_notes,
    });
    assert!(lead_notes_applied.changed);

    // Attach rich per-note MPE expression (pitch bends, timbre envelopes, pressure swells).
    for (idx, &raw_id) in lead_notes_applied.changes.created.iter().enumerate() {
        let phase = idx as f32;
        let bend = match idx % 4 {
            0 => 180.0,
            1 => -240.0,
            2 => 350.0,
            _ => 90.0,
        };
        let expr = NoteExpression {
            release_velocity: (42 + (idx * 7) % 60) as u8,
            pitch_bend_cents: bend,
            timbre: (0.28 + 0.14 * (phase % 5.0)).clamp(0.1, 0.95),
            pressure: (0.45 + 0.11 * (phase % 4.0)).clamp(0.15, 0.96),
            gain_db: -2.0 + (idx % 3) as f32 * 1.2,
            pan: -0.35 + (idx % 5) as f32 * 0.17,
            chance: 0.95,
            pitch_envelope: vec![
                ExprBreakpoint {
                    offset_ticks: Tick(0),
                    value: 0.0,
                    curve: CoreSegmentCurve::Linear,
                },
                ExprBreakpoint {
                    offset_ticks: Tick(PPQ / 2),
                    value: bend,
                    curve: CoreSegmentCurve::SCurve { tension: 0.45 },
                },
                ExprBreakpoint {
                    offset_ticks: Tick(PPQ),
                    value: bend * 0.4,
                    curve: CoreSegmentCurve::Linear,
                },
            ],
            pressure_envelope: vec![
                ExprBreakpoint {
                    offset_ticks: Tick(0),
                    value: 0.25,
                    curve: CoreSegmentCurve::Linear,
                },
                ExprBreakpoint {
                    offset_ticks: Tick(PPQ / 2),
                    value: 0.88,
                    curve: CoreSegmentCurve::Curve { tension: 0.35 },
                },
                ExprBreakpoint {
                    offset_ticks: Tick(PPQ),
                    value: 0.55,
                    curve: CoreSegmentCurve::Linear,
                },
            ],
            timbre_envelope: vec![
                ExprBreakpoint {
                    offset_ticks: Tick(0),
                    value: 0.30,
                    curve: CoreSegmentCurve::Linear,
                },
                ExprBreakpoint {
                    offset_ticks: Tick(PPQ),
                    value: 0.82,
                    curve: CoreSegmentCurve::Linear,
                },
            ],
        };
        assert!(
            studio
                .set_note_expression(NoteId(raw_id), Some(expr))
                .changed
        );
    }
    assert!(
        studio
            .commit(Command::SetTrackMix {
                id: lead_track,
                mix: TrackMix {
                    gain: 0.85,
                    pan: 0.18,
                    mute: false,
                    solo: false,
                },
            })
            .changed
    );

    // Track 4: Vocal Audio (Real stereo waveform + Warp pins + Fades + 3 Take Lanes & Comping!)
    let vocal_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Vocal Audio".to_owned(),
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, vocal_track, 0, "purloom.compressor");
    add_factory_suite(&mut studio, vocal_track, 1, "purloom.peak-eq");

    // 2 bars @ 120 BPM = 4.0s = 192_000 frames placed cleanly on Bars 3..5 (non-overlapping with Take Lanes on Bars 1..3).
    let vocal_frames = SAMPLE_RATE as usize * 4;
    let vocal_asset =
        import_synthesized_wav(&mut studio, &temp.project, "Vocal_Lead", vocal_frames, 0.3);
    let vocal_audio_clip = ClipId(
        studio
            .commit(Command::AddClip {
                track: vocal_track,
                asset: vocal_asset,
                start: Tick(BAR * 2),
                source_offset: 0,
                source_frames: vocal_frames as i64,
            })
            .changes
            .created[0],
    );
    assert!(
        studio
            .commit(Command::SetClipMixProps {
                clip: vocal_audio_clip,
                props: Some(ClipMixProps {
                    fade_in_ticks: Tick(480),
                    fade_out_ticks: Tick(960),
                    fade_in_curve: 0.38,
                    fade_out_curve: -0.32,
                    gain_db: -1.5,
                    loop_enabled: true,
                    loop_length_ticks: Some(Tick(BAR * 2)),
                    reverse: false,
                    pitch_semitones: 0.0,
                }),
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetClipWarpSpec {
                clip: vocal_audio_clip,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Polyphonic,
                    pins: vec![
                        WarpPin {
                            source_frame: 0,
                            song_tick: Tick(BAR * 2),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 48_000,
                            song_tick: Tick(BAR * 2 + PPQ * 2),
                            locked: false,
                        },
                        WarpPin {
                            source_frame: 96_000,
                            song_tick: Tick(BAR * 3),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 144_000,
                            song_tick: Tick(BAR * 3 + PPQ * 2),
                            locked: false,
                        },
                    ],
                }),
            })
            .changed
    );

    // Real 3-pass vocal take lanes with active swipe-comp segments across Bars 1..3!
    let takes_frames = SAMPLE_RATE as usize * 12;
    let takes_asset =
        import_synthesized_wav(&mut studio, &temp.project, "Vocal_Takes", takes_frames, 1.9);
    let take_report = studio
        .split_recording_into_take_lanes(vocal_track, takes_asset, Tick(0), Tick(BAR * 2), BAR * 6)
        .expect("split vocal recording into 3 take lanes");
    assert_eq!(take_report.passes.len(), 3);
    studio
        .swipe_comp_range(vocal_track, 0, Tick(0), Tick(PPQ * 2))
        .expect("comp range on Take 1");
    studio
        .swipe_comp_range(vocal_track, 1, Tick(PPQ * 2), Tick(BAR))
        .expect("comp range on Take 2");
    studio
        .swipe_comp_range(vocal_track, 2, Tick(BAR), Tick(BAR * 2))
        .expect("comp range on Take 3");
    assert!(
        studio
            .commit(Command::SetTrackMix {
                id: vocal_track,
                mix: TrackMix {
                    gain: 0.95,
                    pan: -0.05,
                    mute: false,
                    solo: false,
                },
            })
            .changed
    );

    // Track 5: Pad Texture (Wavetable Synth + Chorus)
    let pad_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Pad Texture".to_owned(),
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, pad_track, 0, "purloom.wavetable-synth");
    add_factory_suite(&mut studio, pad_track, 1, "purloom.chorus");
    let pad_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track: pad_track,
                start: Tick(0),
                length: Tick(BAR * 4),
            })
            .changes
            .created[0],
    );
    assert!(
        studio
            .commit(Command::AddNotes {
                clip: pad_clip,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(BAR * 2),
                        key: 48,
                        velocity: 84,
                    },
                    NewNote {
                        start: Tick(0),
                        length: Tick(BAR * 2),
                        key: 55,
                        velocity: 80,
                    },
                    NewNote {
                        start: Tick(0),
                        length: Tick(BAR * 2),
                        key: 63,
                        velocity: 78,
                    },
                    NewNote {
                        start: Tick(BAR * 2),
                        length: Tick(BAR * 2),
                        key: 44,
                        velocity: 86,
                    },
                    NewNote {
                        start: Tick(BAR * 2),
                        length: Tick(BAR * 2),
                        key: 56,
                        velocity: 82,
                    },
                    NewNote {
                        start: Tick(BAR * 2),
                        length: Tick(BAR * 2),
                        key: 67,
                        velocity: 80,
                    },
                ],
            })
            .changed
    );
    assert!(
        studio
            .commit(Command::SetTrackMix {
                id: pad_track,
                mix: TrackMix {
                    gain: 0.78,
                    pan: 0.25,
                    mute: false,
                    solo: false,
                },
            })
            .changed
    );

    // Track 6: Frozen Keys (Basic Synth rendered & frozen into a real stem with FROZEN badge!)
    let frozen_track = TrackId(
        studio
            .commit(Command::AddTrack {
                name: "Frozen Keys".to_owned(),
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, frozen_track, 0, "purloom.basic-synth");
    let keys_clip = ClipId(
        studio
            .commit(Command::AddNoteClip {
                track: frozen_track,
                start: Tick(0),
                length: Tick(BAR * 2),
            })
            .changes
            .created[0],
    );
    assert!(
        studio
            .commit(Command::AddNotes {
                clip: keys_clip,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(PPQ * 2),
                        key: 60,
                        velocity: 92,
                    },
                    NewNote {
                        start: Tick(PPQ * 2),
                        length: Tick(PPQ * 2),
                        key: 67,
                        velocity: 88,
                    },
                    NewNote {
                        start: Tick(BAR),
                        length: Tick(PPQ * 2),
                        key: 63,
                        velocity: 90,
                    },
                    NewNote {
                        start: Tick(BAR + PPQ * 2),
                        length: Tick(PPQ * 2),
                        key: 70,
                        velocity: 94,
                    },
                ],
            })
            .changed
    );
    studio
        .freeze_track(
            frozen_track,
            FreezeOptions::default()
                .with_tail_seconds(0.25)
                .with_sample_rate(SAMPLE_RATE),
        )
        .expect("freeze Frozen Keys track");
    assert!(studio.is_track_frozen(frozen_track));

    // Track 7: Hall Return bus + sends from Drums, Lead Synth, Vocal Audio, Pad Texture
    let return_track = TrackId(
        studio
            .commit(Command::AddTrackWithKind {
                name: "Hall Return".to_owned(),
                kind: TrackKind::Return,
                parent_group: None,
            })
            .changes
            .created[0],
    );
    add_factory_suite(&mut studio, return_track, 0, "purloom.reverb");
    add_factory_suite(&mut studio, return_track, 1, "purloom.delay");
    for (src, level) in [
        (drums_track, 0.28_f32),
        (lead_track, 0.45_f32),
        (vocal_track, 0.52_f32),
        (pad_track, 0.60_f32),
    ] {
        assert!(
            studio
                .commit(Command::SetTrackSends {
                    id: src,
                    sends: vec![SendSpec {
                        target: return_track,
                        gain: level,
                        tap: SendTap::PostFader,
                        enabled: true,
                    }],
                })
                .changed
        );
    }

    // Configure Cue routing with Vocal Audio cued so Mixer Cue strip is live.
    let mut cue = CueRouting::default();
    cue.cued_tracks.insert(vocal_track);
    assert!(studio.commit(Command::SetCueRouting { cue }).changed);

    // Populate docked Scene=Column Launcher clips across Scenes 0..2.
    for (clip, track, scene) in [
        (drums_clip, drums_track, 0),
        (drums_clip, drums_track, 1),
        (drums_clip, drums_track, 2),
        (bass_clip, bass_track, 0),
        (bass_clip, bass_track, 1),
        (lead_note_clip, lead_track, 0),
        (lead_note_clip, lead_track, 2),
        (vocal_audio_clip, vocal_track, 0),
        (pad_clip, pad_track, 1),
        (pad_clip, pad_track, 2),
    ] {
        assert!(
            studio
                .commit(Command::CopyToLauncher {
                    clip,
                    slot: LauncherSlot { track, scene },
                })
                .changed
        );
    }

    // Persist to project.purloom and reopen via Studio::open_folder so every audio asset is verified
    // on disk (AssetStatus::Ok) and waveform pyramids decode cleanly.
    let project_file = temp.project.join("project.purloom");
    studio
        .project()
        .save_atomic(&project_file)
        .expect("save rich proof project.purloom");

    let devices = Devices::default();
    let mut services = Services::headless();
    services.playback = Some(sim_playback_factory(SAMPLE_RATE, &devices));
    let mut studio =
        Studio::open_folder(&temp.project, services).expect("reopen rich proof project");
    assert!(
        studio
            .statuses()
            .values()
            .all(|status| *status == purloom_core::AssetStatus::Ok),
        "all imported proof audio assets must be AssetStatus::Ok, got {:?}",
        studio.statuses()
    );
    assert!(
        studio.is_track_frozen(frozen_track),
        "frozen track state must persist across reopen"
    );

    if stage_ghost_proposal {
        let base_rev = studio.revision();
        let prop_id = studio
            .stage_proposal_at(
                base_rev,
                "Harmonic Lift",
                vec![
                    Command::RenameTrack {
                        id: lead_track,
                        name: "Lead Synth (Lifted)".to_owned(),
                    },
                    Command::AddNotes {
                        clip: lead_note_clip,
                        notes: vec![
                            NewNote {
                                start: Tick(0),
                                length: Tick(PPQ * 2),
                                key: 79,
                                velocity: 106,
                            },
                            NewNote {
                                start: Tick(BAR),
                                length: Tick(PPQ * 2),
                                key: 80,
                                velocity: 110,
                            },
                            NewNote {
                                start: Tick(BAR * 2),
                                length: Tick(PPQ * 3),
                                key: 79,
                                velocity: 108,
                            },
                            NewNote {
                                start: Tick(BAR * 3),
                                length: Tick(PPQ * 2),
                                key: 83,
                                velocity: 114,
                            },
                        ],
                    },
                ],
            )
            .expect("stage Loom Ghost Diff proposal");
        assert!(studio.pending_proposals().contains_key(&prop_id));
    }

    let lead_row = studio
        .project()
        .tracks()
        .iter()
        .position(|t| t.id == lead_track)
        .expect("Lead Synth row index");

    let mut wb = Workbench::from_studio(studio);
    wb.load_waveforms(|| {});
    wb.wait_waveforms();
    wb.set_play_start(BAR as f64);

    // Select Lead Synth track so Inspector + Device Rack showcase its rich chain.
    select_track_row(&mut wb, lead_row);

    RichStudioFixture {
        _temp: temp,
        wb,
        devices,
        lead_row,
        lead_synth_device,
        lead_note_clip,
        vocal_track,
        vocal_audio_clip,
    }
}

fn select_track_row(wb: &mut Workbench, row: usize) {
    let ctx = ViewContext {
        viewport: wb.view_state().viewport,
        width_px: 960.0,
        grid: wb.view_state().grid,
        mac: false,
    };
    let _ = wb.apply(
        ArrangementAction::ClickTrack {
            track: row,
            modifiers: Modifiers::default(),
        },
        ctx,
    );
}

fn draw_frame(wb: &mut Workbench, ui: &mut Ui, now: f64) -> Scene {
    ui.set_theme(wb.theme().clone());
    ui.begin_frame(PROOF_WIDTH, PROOF_HEIGHT, now, &[]);
    let area = Rect::new(0.0, 0.0, PROOF_WIDTH as f32, PROOF_HEIGHT as f32);
    wb.frame(ui, area, &[]);
    ui.end_frame()
}

fn click_point(wb: &mut Workbench, ui: &mut Ui, at: Point, now: &mut f64) -> Scene {
    let area = Rect::new(0.0, 0.0, PROOF_WIDTH as f32, PROOF_HEIGHT as f32);
    for ev in [
        Event::PointerMoved(at),
        Event::PointerPressed {
            at,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at },
    ] {
        *now += 0.016;
        ui.set_theme(wb.theme().clone());
        ui.begin_frame(PROOF_WIDTH, PROOF_HEIGHT, *now, std::slice::from_ref(&ev));
        wb.frame(ui, area, &[ev]);
        let _ = ui.end_frame();
    }
    *now += 0.016;
    draw_frame(wb, ui, *now)
}

fn pump_simulated_playback_for_meters(
    wb: &mut Workbench,
    devices: &Devices,
    ui: &mut Ui,
    now: &mut f64,
) {
    // Wait until simulated playback backend finishes initial compile and reaches Running/Ready.
    if let Some(device) = devices.last() {
        device.advance(60_000_000);
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(device) = devices.last() {
            device.advance(CALLBACK_NS);
            let _ = device.sim.render(CALLBACK_FRAMES);
        }
        *now += CALLBACK_SECONDS;
        wb.poll(*now);
        let _ = draw_frame(wb, ui, *now);
        if wb
            .studio()
            .audio()
            .is_some_and(|s| !s.compiling && s.rate.is_some() && s.state == PlaybackState::Running)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "simulated audio backend never became ready"
        );
        std::thread::yield_now();
    }

    // Start transport playback so real synth + audio tracks drive live track/master meters.
    let ctx = ViewContext {
        viewport: wb.view_state().viewport,
        width_px: 960.0,
        grid: wb.view_state().grid,
        mac: false,
    };
    let _ = wb.perform(AppAction::PlayStop, ctx);

    let play_deadline = Instant::now() + Duration::from_secs(15);
    let mut audio_t = *now;
    loop {
        if let Some(device) = devices.last() {
            device.advance(CALLBACK_NS);
            let _ = device.sim.render(CALLBACK_FRAMES);
        }
        audio_t += CALLBACK_SECONDS;
        *now = now.max(audio_t);
        wb.poll(*now);
        let _ = draw_frame(wb, ui, *now);
        if wb.studio().audio().is_some_and(|s| s.playing) {
            break;
        }
        assert!(
            Instant::now() < play_deadline,
            "simulated playback never entered playing state"
        );
        std::thread::yield_now();
    }

    // Pump enough audio blocks so peak meters populate cleanly on active tracks & Master.
    for _ in 0..16 {
        if let Some(device) = devices.last() {
            device.advance(CALLBACK_NS);
            let _ = device.sim.render(CALLBACK_FRAMES);
        }
        audio_t += CALLBACK_SECONDS;
        *now = now.max(audio_t);
        wb.poll(*now);
        let _ = draw_frame(wb, ui, *now);
    }
}

fn assert_zero_missing_glyphs(text: &mut TextSystem, extra_labels: &[&str]) {
    let base_labels = [
        "Arrangement",
        "Mixer",
        "Launcher",
        "Inspector",
        "Library",
        "Rack",
        "Graph",
        "Surface",
        "Clip",
        "Auto",
        "Devices",
        "Drums",
        "FM Bass",
        "Lead Synth",
        "Vocal Audio",
        "Pad Texture",
        "Frozen Keys",
        "Hall Return",
        "Master",
        "Cue",
        "Normal",
        "Compact",
        "Scene 1",
        "Scene 2",
        "Scene 3",
        "LINK 1/2",
        "FROZEN",
        "GHOST +4 -0",
        "Piano Roll",
        "Audio Clip Editor",
        "Polyphonic",
        "Vel.",
        "Pitch",
        "Timb.",
        "Pres.",
        "Gain",
        "Pan",
        "Chnc.",
        "Audition",
        "Accept",
        "Discard",
        "Auto-Weave",
        "Day",
        "Night",
        "Meadow",
        "Tide",
        "Theme & LCH",
        "Off",
        "Static",
        "Calm",
        "120.0 BPM",
        "4/4",
        "48 kHz",
        "\u{203A}",
        "\u{2026}",
    ];
    let styles = [
        TEXT_10,
        TEXT_11,
        TEXT_12,
        TEXT_13,
        TEXT_11.mono(),
        TEXT_12.medium(),
        TEXT_13.medium(),
    ];
    for &sample in base_labels.iter().chain(extra_labels.iter()) {
        for style in styles {
            let layout = text.layout(sample, style, None);
            assert_eq!(
                layout.missing_glyphs(),
                0,
                "missing glyph detected in {sample:?} ({style:?})"
            );
        }
    }
}

fn assert_valid_png_file(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path)
        .unwrap_or_else(|err| panic!("failed to read proof PNG {}: {err}", path.display()));
    assert!(
        bytes.len() > MIN_PNG_BYTES,
        "proof PNG {} is unexpectedly small ({} bytes <= {MIN_PNG_BYTES})",
        path.display(),
        bytes.len()
    );
    assert_eq!(
        &bytes[0..8],
        &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
        "invalid PNG magic header in {}",
        path.display()
    );
    assert_eq!(
        &bytes[12..16],
        b"IHDR",
        "missing IHDR chunk in {}",
        path.display()
    );
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    assert_eq!(
        (w, h),
        (PROOF_WIDTH, PROOF_HEIGHT),
        "unexpected PNG dimensions in {}",
        path.display()
    );
    let decoded = Image::decode_png(&bytes)
        .unwrap_or_else(|err| panic!("PNG decode failed for {}: {err}", path.display()));
    assert_eq!(
        (decoded.width(), decoded.height()),
        (PROOF_WIDTH, PROOF_HEIGHT)
    );
    bytes
}

fn assert_high_pixel_variance(image: &Image, label: &str) {
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    let mut count = 0_u64;
    let mut unique_colors: HashSet<[u8; 3]> = HashSet::new();
    // Stride 4px in x and y -> 360 * 225 = 81_000 representative samples across 1440x900.
    for y in (0..image.height()).step_by(4) {
        for x in (0..image.width()).step_by(4) {
            let [r, g, b, _a] = image.pixel(x, y).expect("in-bounds pixel");
            unique_colors.insert([r, g, b]);
            let luma = 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
            sum += luma;
            sum_sq += luma * luma;
            count += 1;
        }
    }
    let mean = sum / count as f64;
    let variance = (sum_sq / count as f64 - mean * mean).max(0.0);
    let stddev = variance.sqrt();
    assert!(
        stddev > 8.0,
        "{label}: luminance std-dev too low ({stddev:.2}) — frame looks blank or flat"
    );
    assert!(
        unique_colors.len() > 48,
        "{label}: too few unique colors ({}) — frame lacks rendered UI detail",
        unique_colors.len()
    );
}

fn capture_proof_scene(
    wb: &mut Workbench,
    ui: &mut Ui,
    out_dir: &Path,
    filename: &str,
    now: &mut f64,
    extra_labels: &[&str],
) -> Image {
    // Render one settle frame (allows viewport fit / layout convergence), then capture the proof frame.
    *now += 0.05;
    let _ = draw_frame(wb, ui, *now);
    *now += 0.05;
    let scene = draw_frame(wb, ui, *now);
    assert!(
        !scene.commands().is_empty(),
        "{filename}: scene emitted zero draw commands"
    );
    assert!(
        ui.text().stats().shaped > 0,
        "{filename}: expected bundled text shaping during frame"
    );
    assert_zero_missing_glyphs(ui.text(), extra_labels);

    let image =
        rasterize(&scene).unwrap_or_else(|err| panic!("{filename}: rasterization failed: {err}"));
    assert_eq!((image.width(), image.height()), (PROOF_WIDTH, PROOF_HEIGHT));
    assert_high_pixel_variance(&image, filename);

    let png = image
        .encode_png()
        .unwrap_or_else(|err| panic!("{filename}: PNG encoding failed: {err}"));
    let out_path = out_dir.join(filename);
    fs::write(&out_path, &png)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", out_path.display()));
    let _verified_bytes = assert_valid_png_file(&out_path);
    image
}

#[test]
fn all_four_dia_theme_presets_pass_wcag_aa_contrast_and_material_contracts() {
    for preset in ThemePreset::ALL {
        let theme = Theme::from_preset(preset);
        let report = theme.contrast_report();
        assert!(
            report.passes_aa,
            "ThemePreset::{preset:?} failed WCAG AA contrast (min_ratio={:.2}, checks={:?})",
            report.min_ratio, report.checks
        );
    }

    let tide = Theme::from_preset(ThemePreset::Tide);
    assert_eq!(tide.backdrop.kind, BackdropKind::OceanWaves);
    assert_eq!(tide.backdrop.mode, AmbientBackdropMode::Calm);
}

#[test]
fn render_all_10_dia_visual_proofs_1440x900() {
    let out_dir = proof_output_dir();
    let mut fixture = build_rich_studio_fixture("main-10-scenes", false);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.25;
    let mut images: Vec<(&'static str, Image)> = Vec::with_capacity(10);

    // Ensure Inspector is open and Browser starts closed for scenes 01..09.
    if !fixture.wb.footer_panel_toggles().left_open {
        assert!(fixture.wb.run_action_id("toggle_inspector"));
    }
    if fixture.wb.footer_panel_toggles().right_open {
        assert!(fixture.wb.run_action_id("toggle_browser"));
    }

    // ---------------------------------------------------------------------
    // 01. Day ("Crisp Architectural Paper") Arrange + Docked Launcher + Inspector + Device Rack
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Day);
    fixture.wb.open_page_arrange();
    fixture.wb.set_detail_full(false);
    fixture
        .wb
        .set_launcher_dock_mode(LauncherDockMode::Columns(3));
    select_track_row(&mut fixture.wb, fixture.lead_row);
    fixture.wb.open_detail_devices();
    fixture.wb.set_device_mode(DeviceMode::Panel);
    images.push((
        "01_day_arrange.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "01_day_arrange.png",
            &mut now,
            &["Crisp Architectural Paper", "Mod Matrix Voice"],
        ),
    ));

    // ---------------------------------------------------------------------
    // 02. Night ("Moonlit Obsidian Studio") Arrange + Docked Launcher + Inspector + Device Rack
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Night);
    images.push((
        "02_night_arrange.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "02_night_arrange.png",
            &mut now,
            &["Moonlit Obsidian Studio"],
        ),
    ));

    // ---------------------------------------------------------------------
    // 03. Tide ("Deep Coastal Sea-Glass Ocean") Arrange with AmbientBackdropMode::Calm Ocean Waves
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Tide);
    assert_eq!(fixture.wb.theme().backdrop.kind, BackdropKind::OceanWaves);
    assert_eq!(fixture.wb.theme().backdrop.mode, AmbientBackdropMode::Calm);
    now = 4.2; // Gentle sea-swell phase drift
    images.push((
        "03_tide_ocean_arrange.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "03_tide_ocean_arrange.png",
            &mut now,
            &["Ocean Waves", "Sea Glass"],
        ),
    ));

    // ---------------------------------------------------------------------
    // 04. Meadow ("Organic Botanical Studio") Arrange + Inspector + Device Rack
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Meadow);
    images.push((
        "04_meadow_arrange.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "04_meadow_arrange.png",
            &mut now,
            &["Organic Botanical"],
        ),
    ));

    // ---------------------------------------------------------------------
    // 05. Night Mixer console with 7 colored tracks (6 Audio/Inst + Return), inserts, sends, live stereo LED meters, Cue & Master strips
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Night);
    fixture.wb.open_page_mixer();
    fixture.wb.set_mixer_density(StripDensity::Normal);
    pump_simulated_playback_for_meters(&mut fixture.wb, &fixture.devices, &mut ui, &mut now);
    images.push((
        "05_night_mixer.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "05_night_mixer.png",
            &mut now,
            &["Hall Return", "Cue", "Master", "Mono", "Dim"],
        ),
    ));

    // Stop simulated playback cleanly before rendering static editing views.
    if fixture.wb.studio().audio().is_some_and(|s| s.playing) {
        assert!(fixture.wb.run_action_id("play_stop"));
        for _ in 0..8 {
            if let Some(device) = fixture.devices.last() {
                device.advance(CALLBACK_NS);
                let _ = device.sim.render(CALLBACK_FRAMES);
            }
            now += CALLBACK_SECONDS;
            fixture.wb.poll(now);
            let _ = draw_frame(&mut fixture.wb, &mut ui, now);
            if fixture.wb.studio().audio().is_some_and(|s| !s.playing) {
                break;
            }
        }
    }
    fixture.wb.set_play_start(BAR as f64);

    let full_viewport = Rect::new(0.0, 0.0, PROOF_WIDTH as f32, PROOF_HEIGHT as f32);

    // ---------------------------------------------------------------------
    // 06. Night Modular Device Graph with 9 connected modules, cubic Bezier cables & modulation badges
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Night);
    fixture.wb.open_page_arrange();
    select_track_row(&mut fixture.wb, fixture.lead_row);
    fixture.wb.open_detail_devices();
    fixture.wb.set_device_mode(DeviceMode::Graph);
    fixture.wb.apply_nav_action(
        NavAction::PagePush(PageCrumb::DeviceGraph {
            device: fixture.lead_synth_device.0,
            suite_path: Vec::new(),
        }),
        full_viewport,
    );
    images.push((
        "06_night_modular_graph.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "06_night_modular_graph.png",
            &mut now,
            &["Cutoff", "Resonance", "Mod Depth", "+35%"],
        ),
    ));
    fixture.wb.open_page_arrange();

    // ---------------------------------------------------------------------
    // 07. Loom Workflow Ghost Diff Proposal + Surface Designer / Auto-Weave controls
    // ---------------------------------------------------------------------
    {
        let mut ghost_fixture = build_rich_studio_fixture("loom-ghost-surface", true);
        assert_eq!(ghost_fixture.wb.studio().pending_proposals().len(), 1);
        ghost_fixture.wb.set_theme_preset(ThemePreset::Night);
        ghost_fixture.wb.open_page_arrange();
        ghost_fixture
            .wb
            .set_launcher_dock_mode(LauncherDockMode::Columns(3));
        select_track_row(&mut ghost_fixture.wb, ghost_fixture.lead_row);
        ghost_fixture.wb.open_detail_devices();
        ghost_fixture.wb.set_device_mode(DeviceMode::Layout);
        ghost_fixture.wb.set_detail_full(false);

        let mut ghost_now = 1.0;
        images.push((
            "07_loom_ghost_surface.png",
            capture_proof_scene(
                &mut ghost_fixture.wb,
                &mut ui,
                &out_dir,
                "07_loom_ghost_surface.png",
                &mut ghost_now,
                &["Ghost Diff: Harmonic Lift", "Auto-Weave", "Surface"],
            ),
        ));
    }

    // ---------------------------------------------------------------------
    // 08. Night Piano Roll with rich multi-octave chord/melody clip, ghost layers & MPE expression lane
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Night);
    fixture.wb.open_page_arrange();
    fixture.wb.open_detail_clip(fixture.lead_note_clip);
    fixture.wb.apply_nav_action(
        NavAction::PagePush(PageCrumb::NoteClip(fixture.lead_note_clip.0)),
        full_viewport,
    );
    // Render once so Piano Roll layout is computed, then cycle expression lane from Velocity -> Pitch Bend (MPE).
    now += 0.05;
    let _ = draw_frame(&mut fixture.wb, &mut ui, now);
    if let Some(label_rect) = fixture
        .wb
        .last_frame()
        .and_then(|f| f.notes.as_ref())
        .map(|n| n.layout.label)
    {
        if label_rect.width > 0.0 && label_rect.height > 0.0 {
            // Velocity -> ReleaseVelocity -> PitchBend (continuous MPE curve lane).
            let _ = click_point(&mut fixture.wb, &mut ui, label_rect.center(), &mut now);
            let _ = click_point(&mut fixture.wb, &mut ui, label_rect.center(), &mut now);
        }
    }
    images.push((
        "08_piano_roll_mpe.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "08_piano_roll_mpe.png",
            &mut now,
            &["Pitch Bend", "Scale", "Quantize", "Humanize", "Legato"],
        ),
    ));
    fixture.wb.open_page_arrange();

    // ---------------------------------------------------------------------
    // 09. Tide Audio Clip Editor with stereo waveform, warp markers, fades & take-lane comping
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Tide);
    fixture.wb.open_page_arrange();
    fixture.wb.set_launcher_dock_mode(LauncherDockMode::Hidden);
    let vocal_row = fixture
        .wb
        .project()
        .tracks()
        .iter()
        .position(|t| t.id == fixture.vocal_track)
        .expect("Vocal Audio track row");
    select_track_row(&mut fixture.wb, vocal_row);
    fixture.wb.open_detail_clip(fixture.vocal_audio_clip);
    fixture.wb.set_detail_full(false);
    images.push((
        "09_audio_warp_comping.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "09_audio_warp_comping.png",
            &mut now,
            &["Take 1", "Take 2", "Take 3", "Polyphonic", "Warp"],
        ),
    ));

    // ---------------------------------------------------------------------
    // 10. Day Browser Library open + Preferences -> Theme dialog showcasing 4 theme presets & ambient backdrop controls
    // ---------------------------------------------------------------------
    fixture.wb.set_theme_preset(ThemePreset::Day);
    fixture.wb.open_page_arrange();
    fixture
        .wb
        .set_launcher_dock_mode(LauncherDockMode::Columns(2));
    select_track_row(&mut fixture.wb, fixture.lead_row);
    fixture.wb.open_detail_devices();
    fixture.wb.set_device_mode(DeviceMode::Panel);
    if !fixture.wb.footer_panel_toggles().right_open {
        assert!(fixture.wb.run_action_id("toggle_browser"));
    }
    assert!(
        fixture.wb.footer_panel_toggles().right_open,
        "Browser Library must be open for 10_browser_preferences.png"
    );
    fixture.wb.open_preferences(PreferencesTab::Theme);
    images.push((
        "10_browser_preferences.png",
        capture_proof_scene(
            &mut fixture.wb,
            &mut ui,
            &out_dir,
            "10_browser_preferences.png",
            &mut now,
            &[
                "Theme & LCH",
                "Day",
                "Night",
                "Meadow",
                "Tide",
                "Library",
                "Preferences",
            ],
        ),
    ));
    fixture.wb.close_preferences();

    // Verify all 10 proof images are pairwise visually distinct.
    assert_eq!(images.len(), 10, "expected exactly 10 visual proof scenes");
    for i in 0..images.len() {
        for j in (i + 1)..images.len() {
            assert!(
                !images[i].1.pixels_equal(&images[j].1),
                "visual proof {} and {} rendered identical pixels",
                images[i].0,
                images[j].0
            );
        }
    }
}
