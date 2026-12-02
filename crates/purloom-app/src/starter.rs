use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_audio_io::{atomic_write_bytes, encode_wav, import_wav, Dither, ImportedWav, OutputFormat};
use purloom_core::{
    AssetId, AssetStatus, ClipId, Command, ExprBreakpoint, LaneId, LanePoint, LauncherSlot,
    LoopRange, Meter, MeterMap, ModuleKind, NewNote, NoteExpression, Project, SegmentCurve,
    SendSpec, SendTap, Shape, Target, Tempo, TempoMap, Tick, TrackId, TrackKind, TrackMix,
    SUITE_KIND,
};
use purloom_engine::{drum_kit, factory_def};

use crate::lifecycle::{MEDIA_DIR, NEW_PROJECT_EDGE_FADES, PROJECT_FILE};
use crate::sample::synth::{self, Sound};
use crate::sample::SampleError;
use crate::studio::{Services, Studio};

const STARTER_RATE: u32 = 48_000;
const STARTER_BPM: u32 = 120;
const BAR_TICKS: i64 = 3_840;
const BEAT_TICKS: i64 = 960;

struct StarterAsset {
    name: &'static str,
    sound: Sound,
    frames: usize,
    format: OutputFormat,
}

const STARTER_ASSETS: [StarterAsset; 3] = [
    StarterAsset {
        name: "kick.wav",
        sound: Sound::Kick,
        frames: 14_400,
        format: OutputFormat::Pcm16,
    },
    StarterAsset {
        name: "snare.wav",
        sound: Sound::Lead(synth::E5_HZ),
        frames: 12_000,
        format: OutputFormat::Pcm16,
    },
    StarterAsset {
        name: "bass-loop.wav",
        sound: Sound::Bass(synth::A2_HZ),
        frames: 48_000,
        format: OutputFormat::Pcm24,
    },
];

fn add_factory_suite(
    project: &mut Project,
    track: TrackId,
    position: usize,
    kind: &str,
) -> purloom_core::Result<()> {
    let def = factory_def(kind, 1)
        .unwrap_or_else(|| panic!("missing built-in suite template {kind}"))?;
    project.apply(Command::AddSuiteDevice {
        track,
        position,
        kind: ModuleKind::new(SUITE_KIND)?,
        module_version: def.suite_version,
        params: BTreeMap::new(),
        inner: def.suite,
    })?;
    Ok(())
}

fn add_note_clip(
    project: &mut Project,
    track: TrackId,
    start: Tick,
    length: Tick,
    notes: Vec<NewNote>,
) -> purloom_core::Result<ClipId> {
    let clip_id = ClipId(project.next_id());
    project.apply(Command::AddNoteClip {
        track,
        start,
        length,
    })?;
    if !notes.is_empty() {
        project.apply(Command::AddNotes {
            clip: clip_id,
            notes,
        })?;
    }
    Ok(clip_id)
}

fn import_starter_assets(
    dir: &Path,
) -> Result<Vec<(ImportedWav, AssetId)>, SampleError> {
    if dir.exists() && !dir.is_dir() {
        return Err(SampleError::NotADirectory(dir.to_path_buf()));
    }
    let media_dir = dir.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir).map_err(|source| SampleError::Io {
        action: "create",
        path: media_dir.clone(),
        source,
    })?;

    let mut out = Vec::with_capacity(STARTER_ASSETS.len());
    for spec in &STARTER_ASSETS {
        let target = media_dir.join(spec.name);
        let samples = spec.sound.render(STARTER_RATE, spec.frames);
        let bytes = encode_wav(
            &samples,
            spec.sound.channels(),
            STARTER_RATE,
            spec.format,
            Dither::None,
        )
        .map_err(|source| SampleError::Audio {
            path: target.clone(),
            source,
        })?;
        atomic_write_bytes(&target, &bytes).map_err(|source| SampleError::Io {
            action: "write",
            path: target.clone(),
            source,
        })?;
        let wav = import_wav(dir, &target).map_err(|source| SampleError::Audio {
            path: target,
            source,
        })?;
        out.push((wav, AssetId(0)));
    }
    Ok(out)
}

/// Builds a real editable starter project in `dir`, writing synthesized WAV assets to `media/`
/// and saving `project.purloom` atomically.
pub fn build_starter_project(
    dir: &Path,
) -> Result<(Project, BTreeMap<AssetId, AssetStatus>), SampleError> {
    let project_path = dir.join(PROJECT_FILE);
    let mut imported = import_starter_assets(dir)?;

    let mut build = || -> purloom_core::Result<(Project, BTreeMap<AssetId, AssetStatus>)> {
        let mut project = Project::with_preferred_sample_rate(STARTER_RATE)?;
        project.apply(Command::SetTempoMap {
            tempo_map: TempoMap::new(Tempo::from_bpm(STARTER_BPM)?, &[])?,
        })?;
        project.apply(Command::SetMeterMap {
            meter_map: MeterMap::new(&[(Tick::ZERO, Meter::COMMON)])?,
        })?;
        project.apply(Command::SetEdgeFades(NEW_PROJECT_EDGE_FADES))?;
        project.apply(Command::SetLoopRange(Some(LoopRange {
            start: Tick(0),
            end: Tick(4 * BAR_TICKS),
        })))?;

        let mut statuses = BTreeMap::new();
        for (wav, asset_id) in &mut imported {
            let id = project.add_asset(
                &wav.rel_path,
                wav.content_hash.clone(),
                wav.channels,
                wav.sample_rate,
                wav.frames,
            )?;
            *asset_id = id;
            statuses.insert(id, AssetStatus::Ok);
        }
        let kick_id = imported[0].1;
        let snare_id = imported[1].1;
        let bass_wav_id = imported[2].1;
        let kick_frames = imported[0].0.frames;
        let bass_frames = imported[2].0.frames;

        // Track 1: Drums (purloom.drum-kit + purloom.peak-eq)
        let drums = project.add_track("Drums")?;
        project.apply(Command::SetTrackMix {
            id: drums,
            mix: TrackMix {
                gain: 1.0,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        let kit = drum_kit(kick_id, snare_id)?;
        let kit_def = factory_def("purloom.drum-kit", 1).expect("registered drum kit")?;
        project.apply(Command::AddSuiteDevice {
            track: drums,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND)?,
            module_version: kit_def.suite_version,
            params: BTreeMap::new(),
            inner: kit,
        })?;
        add_factory_suite(&mut project, drums, 1, "purloom.peak-eq")?;

        let mut drum_notes = Vec::new();
        for bar in 0..4 {
            let base = bar * BAR_TICKS;
            for beat in 0..4 {
                drum_notes.push(NewNote {
                    start: Tick(base + beat * BEAT_TICKS),
                    length: Tick(BEAT_TICKS / 2),
                    key: 36,
                    velocity: 112,
                });
                if beat == 1 || beat == 3 {
                    drum_notes.push(NewNote {
                        start: Tick(base + beat * BEAT_TICKS),
                        length: Tick(BEAT_TICKS / 2),
                        key: 38,
                        velocity: 100,
                    });
                }
            }
        }
        add_note_clip(&mut project, drums, Tick(0), Tick(4 * BAR_TICKS), drum_notes)?;

        // Track 2: Keys (purloom.basic-synth + peak-eq + feedback-echo + reverb)
        let keys = project.add_track("Keys")?;
        project.apply(Command::SetTrackMix {
            id: keys,
            mix: TrackMix {
                gain: 0.85,
                pan: 0.1,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, keys, 0, "purloom.basic-synth")?;
        add_factory_suite(&mut project, keys, 1, "purloom.peak-eq")?;
        add_factory_suite(&mut project, keys, 2, "purloom.feedback-echo")?;
        add_factory_suite(&mut project, keys, 3, "purloom.reverb")?;

        let keys_clip_1 = vec![
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 60, velocity: 96 },
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 64, velocity: 92 },
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 67, velocity: 92 },
            NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 62, velocity: 96 },
            NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 65, velocity: 92 },
            NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 69, velocity: 92 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 64, velocity: 94 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 67, velocity: 90 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 71, velocity: 90 },
        ];
        add_note_clip(&mut project, keys, Tick(0), Tick(2 * BAR_TICKS), keys_clip_1)?;

        let keys_clip_2 = vec![
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 57, velocity: 95 },
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 60, velocity: 90 },
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 64, velocity: 90 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 59, velocity: 95 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 62, velocity: 90 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 3), key: 67, velocity: 90 },
        ];
        add_note_clip(
            &mut project,
            keys,
            Tick(2 * BAR_TICKS),
            Tick(2 * BAR_TICKS),
            keys_clip_2,
        )?;

        // Track 3: Bass (purloom.basic-synth + purloom.compressor)
        let bass = project.add_track("Bass")?;
        project.apply(Command::SetTrackMix {
            id: bass,
            mix: TrackMix {
                gain: 0.9,
                pan: -0.15,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, bass, 0, "purloom.basic-synth")?;
        add_factory_suite(&mut project, bass, 1, "purloom.compressor")?;

        let bass_notes = vec![
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 36, velocity: 108 },
            NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 38, velocity: 104 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 40, velocity: 106 },
            NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 33, velocity: 108 },
            NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 35, velocity: 104 },
        ];
        add_note_clip(&mut project, bass, Tick(0), Tick(4 * BAR_TICKS), bass_notes)?;

        // Track 4: Kick Audio (real WAV audio clips)
        let audio = project.add_track("Kick Audio")?;
        project.apply(Command::SetTrackMix {
            id: audio,
            mix: TrackMix {
                gain: 0.8,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        project.add_clip(audio, kick_id, Tick(0), 0, kick_frames)?;
        project.add_clip(audio, bass_wav_id, Tick(BAR_TICKS), 0, bass_frames)?;
        project.add_clip(audio, kick_id, Tick(2 * BAR_TICKS), 0, kick_frames)?;
        project.add_clip(audio, bass_wav_id, Tick(3 * BAR_TICKS), 0, bass_frames)?;

        project.save_atomic(&project_path)?;
        Ok((project, statuses))
    };

    build().map_err(|source| SampleError::Project {
        path: project_path,
        source,
    })
}

fn synth_stereo_vocal_take(rate: u32, frames: usize, base_hz: f32, detune: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    let r = rate as f32;
    for i in 0..frames {
        let t = i as f32 / r;
        let beat_phase = (t * 2.0).fract();
        let env = (beat_phase * 22.0).min(1.0) * (-beat_phase * 2.8).exp();
        let vib = (t * 5.2 * std::f32::consts::TAU).sin() * 0.008;
        let f1 = base_hz * (1.0 + vib);
        let f2 = base_hz * (1.5 + detune) * (1.0 - vib * 0.5);
        let s_l = ((t * f1 * std::f32::consts::TAU).sin() * 0.45
            + (t * f2 * std::f32::consts::TAU).sin() * 0.25)
            * env
            * 0.55;
        let s_r = ((t * (f1 * 1.003) * std::f32::consts::TAU).sin() * 0.42
            + (t * (f2 * 0.997) * std::f32::consts::TAU).sin() * 0.28)
            * env
            * 0.55;
        out.push(s_l);
        out.push(s_r);
    }
    out
}

fn write_stereo_asset(
    dir: &Path,
    media_dir: &Path,
    name: &str,
    samples: &[f32],
    channels: u16,
    format: OutputFormat,
) -> Result<ImportedWav, SampleError> {
    let target = media_dir.join(name);
    let bytes = encode_wav(samples, channels, STARTER_RATE, format, Dither::None).map_err(
        |source| SampleError::Audio {
            path: target.clone(),
            source,
        },
    )?;
    atomic_write_bytes(&target, &bytes).map_err(|source| SampleError::Io {
        action: "write",
        path: target.clone(),
        source,
    })?;
    import_wav(dir, &target).map_err(|source| SampleError::Audio {
        path: target,
        source,
    })
}

/// Builds a rich 8-track real `.purloom` reference project with stereo WAV stems, Group tracks
/// (`Drums`, `Instruments`), a `Vocal Chop` comping track with 3 real take lanes, MIDI chords
/// with MPE expression, built-in suites, Return reverb + sends, automation, and Launcher scenes.
pub fn build_reference_project(
    dir: &Path,
) -> Result<(Project, BTreeMap<AssetId, AssetStatus>), SampleError> {
    if dir.exists() && !dir.is_dir() {
        return Err(SampleError::NotADirectory(dir.to_path_buf()));
    }
    let project_path = dir.join(PROJECT_FILE);
    let media_dir = dir.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir).map_err(|source| SampleError::Io {
        action: "create",
        path: media_dir.clone(),
        source,
    })?;

    let kick_samples = Sound::Kick.render(STARTER_RATE, 24_000);
    let snare_samples = Sound::Lead(synth::E5_HZ).render(STARTER_RATE, 18_000);
    let vocal_1 = synth_stereo_vocal_take(STARTER_RATE, 192_000, 293.66, 0.0);
    let vocal_2 = synth_stereo_vocal_take(STARTER_RATE, 192_000, 329.63, 0.012);
    let vocal_3 = synth_stereo_vocal_take(STARTER_RATE, 192_000, 349.23, -0.01);

    let kick_wav = write_stereo_asset(
        dir,
        &media_dir,
        "kick.wav",
        &kick_samples,
        Sound::Kick.channels(),
        OutputFormat::Pcm16,
    )?;
    let snare_wav = write_stereo_asset(
        dir,
        &media_dir,
        "snare.wav",
        &snare_samples,
        Sound::Lead(synth::E5_HZ).channels(),
        OutputFormat::Pcm16,
    )?;
    let v1_wav = write_stereo_asset(
        dir,
        &media_dir,
        "vocal_take_1.wav",
        &vocal_1,
        2,
        OutputFormat::Pcm24,
    )?;
    let v2_wav = write_stereo_asset(
        dir,
        &media_dir,
        "vocal_take_2.wav",
        &vocal_2,
        2,
        OutputFormat::Pcm24,
    )?;
    let v3_wav = write_stereo_asset(
        dir,
        &media_dir,
        "vocal_take_3.wav",
        &vocal_3,
        2,
        OutputFormat::Pcm24,
    )?;

    let build = || -> purloom_core::Result<(Project, BTreeMap<AssetId, AssetStatus>)> {
        let mut project = Project::with_preferred_sample_rate(STARTER_RATE)?;
        project.apply(Command::SetTempoMap {
            tempo_map: TempoMap::new(Tempo::from_bpm(STARTER_BPM)?, &[])?,
        })?;
        project.apply(Command::SetMeterMap {
            meter_map: MeterMap::new(&[(Tick::ZERO, Meter::COMMON)])?,
        })?;
        project.apply(Command::SetEdgeFades(NEW_PROJECT_EDGE_FADES))?;
        project.apply(Command::SetLoopRange(Some(LoopRange {
            start: Tick(0),
            end: Tick(8 * BAR_TICKS),
        })))?;

        let mut statuses = BTreeMap::new();
        let mut reg = |wav: &ImportedWav| -> purloom_core::Result<AssetId> {
            let id = project.add_asset(
                &wav.rel_path,
                wav.content_hash.clone(),
                wav.channels,
                wav.sample_rate,
                wav.frames,
            )?;
            statuses.insert(id, AssetStatus::Ok);
            Ok(id)
        };
        let kick_id = reg(&kick_wav)?;
        let snare_id = reg(&snare_wav)?;
        let v1_id = reg(&v1_wav)?;
        let v2_id = reg(&v2_wav)?;
        let v3_id = reg(&v3_wav)?;

        let add_typed_track = |project: &mut Project,
                               name: &str,
                               kind: TrackKind,
                               parent_group: Option<TrackId>|
         -> purloom_core::Result<TrackId> {
            let id = TrackId(project.next_id());
            project.apply(Command::AddTrackWithKind {
                name: name.to_owned(),
                kind,
                parent_group,
            })?;
            Ok(id)
        };

        // Return track: Room Return (Reverb)
        let room_return = add_typed_track(&mut project, "Room Return", TrackKind::Return, None)?;
        project.apply(Command::SetTrackMix {
            id: room_return,
            mix: TrackMix {
                gain: 0.72,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, room_return, 0, "purloom.reverb")?;

        // Group 1: Drums
        let drums_group = add_typed_track(&mut project, "Drums", TrackKind::Group, None)?;
        add_factory_suite(&mut project, drums_group, 0, "purloom.compressor")?;

        // Track 1: Kick (audio)
        let kick_tr = add_typed_track(
            &mut project,
            "Kick",
            TrackKind::AudioOrInstrument,
            Some(drums_group),
        )?;
        let mut kick_clips = Vec::new();
        for bar in 0..8 {
            let c = project.add_clip(kick_tr, kick_id, Tick(bar * BAR_TICKS), 0, kick_wav.frames)?;
            kick_clips.push(c);
        }

        // Track 2: Snare (audio + send to Room Return)
        let snare_tr = add_typed_track(
            &mut project,
            "Snare",
            TrackKind::AudioOrInstrument,
            Some(drums_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: snare_tr,
            mix: TrackMix {
                gain: 0.86,
                pan: -0.08,
                mute: false,
                solo: false,
            },
        })?;
        project.apply(Command::SetTrackSends {
            id: snare_tr,
            sends: vec![SendSpec {
                target: room_return,
                gain: 0.35,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        })?;
        let mut snare_clips = Vec::new();
        for bar in 0..8 {
            let c = project.add_clip(
                snare_tr,
                snare_id,
                Tick(bar * BAR_TICKS + BEAT_TICKS),
                0,
                snare_wav.frames,
            )?;
            snare_clips.push(c);
        }

        // Track 3: Vocal Chop (audio + 3 real TakeLanes & CompRegions)
        let vocal_tr = add_typed_track(
            &mut project,
            "Vocal Chop",
            TrackKind::AudioOrInstrument,
            Some(drums_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: vocal_tr,
            mix: TrackMix {
                gain: 0.88,
                pan: 0.06,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, vocal_tr, 0, "purloom.peak-eq")?;
        let vc_main = project.add_clip(vocal_tr, v1_id, Tick(0), 0, v1_wav.frames)?;
        let vc_t2 = project.add_clip(vocal_tr, v2_id, Tick(2 * BAR_TICKS), 0, v2_wav.frames)?;
        let vc_t3 = project.add_clip(vocal_tr, v3_id, Tick(4 * BAR_TICKS), 0, v3_wav.frames)?;

        let take1 = LaneId(project.next_id());
        project.apply(Command::AddTakeLane {
            track: vocal_tr,
            name: "Take 1".to_owned(),
        })?;
        project.apply(Command::SetTakeLaneSourceClip {
            id: take1,
            source_clip: Some(vc_main),
        })?;
        let take2 = LaneId(project.next_id());
        project.apply(Command::AddTakeLane {
            track: vocal_tr,
            name: "Take 2".to_owned(),
        })?;
        project.apply(Command::SetTakeLaneSourceClip {
            id: take2,
            source_clip: Some(vc_t2),
        })?;
        let take3 = LaneId(project.next_id());
        project.apply(Command::AddTakeLane {
            track: vocal_tr,
            name: "Take 3".to_owned(),
        })?;
        project.apply(Command::SetTakeLaneSourceClip {
            id: take3,
            source_clip: Some(vc_t3),
        })?;
        project.apply(Command::SetCompRegion {
            take_lane: take1,
            active_ranges: vec![(Tick(0), Tick(2 * BAR_TICKS), vc_main)],
        })?;
        project.apply(Command::SetCompRegion {
            take_lane: take2,
            active_ranges: vec![(Tick(2 * BAR_TICKS), Tick(4 * BAR_TICKS), vc_t2)],
        })?;
        project.apply(Command::SetCompRegion {
            take_lane: take3,
            active_ranges: vec![(Tick(4 * BAR_TICKS), Tick(6 * BAR_TICKS), vc_t3)],
        })?;

        // Group 2: Instruments
        let inst_group = add_typed_track(&mut project, "Instruments", TrackKind::Group, None)?;

        // Track 4: Bass (MIDI + fm-synth + compressor)
        let bass_tr = add_typed_track(
            &mut project,
            "Bass",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: bass_tr,
            mix: TrackMix {
                gain: 0.90,
                pan: -0.05,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, bass_tr, 0, "purloom.fm-synth")?;
        add_factory_suite(&mut project, bass_tr, 1, "purloom.compressor")?;
        let bass_notes = vec![
            NewNote { start: Tick(0), length: Tick(BEAT_TICKS * 2), key: 38, velocity: 108 },
            NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 41, velocity: 102 },
            NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 34, velocity: 106 },
            NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 41, velocity: 104 },
            NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 36, velocity: 108 },
        ];
        let bass_clip = add_note_clip(&mut project, bass_tr, Tick(0), Tick(4 * BAR_TICKS), bass_notes)?;
        let _ = add_note_clip(
            &mut project,
            bass_tr,
            Tick(4 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            vec![
                NewNote { start: Tick(0), length: Tick(BAR_TICKS), key: 38, velocity: 110 },
                NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 34, velocity: 104 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 41, velocity: 108 },
                NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 36, velocity: 102 },
            ],
        )?;

        // Track 5: Keys (MIDI chords + MPE + wavetable-synth + peak-eq + chorus + send)
        let keys_tr = add_typed_track(
            &mut project,
            "Keys",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: keys_tr,
            mix: TrackMix {
                gain: 0.84,
                pan: 0.14,
                mute: false,
                solo: false,
            },
        })?;
        project.apply(Command::SetTrackSends {
            id: keys_tr,
            sends: vec![SendSpec {
                target: room_return,
                gain: 0.42,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        })?;
        add_factory_suite(&mut project, keys_tr, 0, "purloom.wavetable-synth")?;
        add_factory_suite(&mut project, keys_tr, 1, "purloom.peak-eq")?;
        add_factory_suite(&mut project, keys_tr, 2, "purloom.chorus")?;

        let keys_clip_1 = add_note_clip(
            &mut project,
            keys_tr,
            Tick(0),
            Tick(4 * BAR_TICKS),
            vec![
                NewNote { start: Tick(0), length: Tick(BAR_TICKS), key: 50, velocity: 92 },
                NewNote { start: Tick(0), length: Tick(BAR_TICKS), key: 57, velocity: 88 },
                NewNote { start: Tick(0), length: Tick(BAR_TICKS), key: 64, velocity: 94 },
                NewNote { start: Tick(0), length: Tick(BAR_TICKS), key: 69, velocity: 90 },
                NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 58, velocity: 92 },
                NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 62, velocity: 88 },
                NewNote { start: Tick(BAR_TICKS), length: Tick(BAR_TICKS), key: 65, velocity: 90 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 53, velocity: 94 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 60, velocity: 88 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 67, velocity: 92 },
                NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 55, velocity: 90 },
                NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 60, velocity: 88 },
                NewNote { start: Tick(3 * BAR_TICKS), length: Tick(BAR_TICKS), key: 64, velocity: 92 },
            ],
        )?;
        // Attach real per-note MPE expression on the first 2 Keys notes
        let mpe_note_ids: Vec<_> = project
            .note_clip(keys_clip_1)
            .map(|nc| nc.notes().iter().take(2).map(|n| n.id).collect())
            .unwrap_or_default();
        for nid in mpe_note_ids {
            project.apply(Command::SetNoteExpression {
                note: nid,
                expression: Some(NoteExpression {
                    release_velocity: 64,
                    pitch_bend_cents: 15.0,
                    timbre: 0.68,
                    pressure: 0.72,
                    pan: 0.1,
                    gain_db: 0.0,
                    chance: 1.0,
                    pitch_envelope: vec![
                        ExprBreakpoint {
                            offset_ticks: Tick(0),
                            value: 0.0,
                            curve: SegmentCurve::Linear,
                        },
                        ExprBreakpoint {
                            offset_ticks: Tick(BEAT_TICKS * 2),
                            value: 18.0,
                            curve: SegmentCurve::Linear,
                        },
                    ],
                    pressure_envelope: vec![
                        ExprBreakpoint {
                            offset_ticks: Tick(0),
                            value: 0.35,
                            curve: SegmentCurve::Linear,
                        },
                        ExprBreakpoint {
                            offset_ticks: Tick(BEAT_TICKS * 2),
                            value: 0.85,
                            curve: SegmentCurve::Linear,
                        },
                    ],
                    timbre_envelope: vec![],
                }),
            })?;
        }
        let keys_clip_2 = add_note_clip(
            &mut project,
            keys_tr,
            Tick(4 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            vec![
                NewNote { start: Tick(0), length: Tick(2 * BAR_TICKS), key: 50, velocity: 96 },
                NewNote { start: Tick(0), length: Tick(2 * BAR_TICKS), key: 57, velocity: 92 },
                NewNote { start: Tick(0), length: Tick(2 * BAR_TICKS), key: 64, velocity: 94 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(2 * BAR_TICKS), key: 55, velocity: 92 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(2 * BAR_TICKS), key: 62, velocity: 90 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(2 * BAR_TICKS), key: 69, velocity: 94 },
            ],
        )?;

        // Track 6: Lead (MIDI + mod-matrix-voice + feedback-echo + compressor + send)
        let lead_tr = add_typed_track(
            &mut project,
            "Lead",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: lead_tr,
            mix: TrackMix {
                gain: 0.82,
                pan: -0.12,
                mute: false,
                solo: false,
            },
        })?;
        project.apply(Command::SetTrackSends {
            id: lead_tr,
            sends: vec![SendSpec {
                target: room_return,
                gain: 0.50,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        })?;
        add_factory_suite(&mut project, lead_tr, 0, "purloom.mod-matrix-voice")?;
        add_factory_suite(&mut project, lead_tr, 1, "purloom.feedback-echo")?;
        add_factory_suite(&mut project, lead_tr, 2, "purloom.compressor")?;
        let lead_clip = add_note_clip(
            &mut project,
            lead_tr,
            Tick(2 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            vec![
                NewNote { start: Tick(0), length: Tick(BEAT_TICKS), key: 74, velocity: 102 },
                NewNote { start: Tick(BEAT_TICKS), length: Tick(BEAT_TICKS), key: 76, velocity: 98 },
                NewNote { start: Tick(BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 79, velocity: 108 },
                NewNote { start: Tick(BAR_TICKS), length: Tick(BEAT_TICKS * 2), key: 77, velocity: 100 },
                NewNote { start: Tick(BAR_TICKS + BEAT_TICKS * 2), length: Tick(BEAT_TICKS * 2), key: 74, velocity: 96 },
                NewNote { start: Tick(2 * BAR_TICKS), length: Tick(BAR_TICKS), key: 72, velocity: 104 },
            ],
        )?;

        // Automation lane on Keys track gain
        project.apply(Command::AddLane {
            target: Target::Gain(keys_tr),
            points: vec![
                LanePoint { tick: Tick(0), value: 0.72, shape: Shape::Linear },
                LanePoint { tick: Tick(2 * BAR_TICKS), value: 0.84, shape: Shape::Linear },
                LanePoint { tick: Tick(4 * BAR_TICKS), value: 0.94, shape: Shape::Linear },
                LanePoint { tick: Tick(6 * BAR_TICKS), value: 0.80, shape: Shape::Linear },
                LanePoint { tick: Tick(8 * BAR_TICKS), value: 0.86, shape: Shape::Linear },
            ],
        })?;

        // Populate Launcher scene slots (Intro / Verse / Chorus / Drop across scenes 0..4)
        for (scene, clip_opt) in [
            (0_u32, kick_clips.first().copied()),
            (1, kick_clips.get(1).copied()),
            (2, kick_clips.get(2).copied()),
            (3, kick_clips.get(3).copied()),
        ] {
            if let Some(cid) = clip_opt {
                project.apply(Command::CopyToLauncher {
                    clip: cid,
                    slot: LauncherSlot { track: kick_tr, scene },
                })?;
            }
        }
        for (scene, clip_opt) in [
            (1_u32, snare_clips.first().copied()),
            (2, snare_clips.get(1).copied()),
            (3, snare_clips.get(2).copied()),
        ] {
            if let Some(cid) = clip_opt {
                project.apply(Command::CopyToLauncher {
                    clip: cid,
                    slot: LauncherSlot { track: snare_tr, scene },
                })?;
            }
        }
        project.apply(Command::CopyToLauncher {
            clip: bass_clip,
            slot: LauncherSlot { track: bass_tr, scene: 1 },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: keys_clip_1,
            slot: LauncherSlot { track: keys_tr, scene: 0 },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: keys_clip_2,
            slot: LauncherSlot { track: keys_tr, scene: 2 },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: lead_clip,
            slot: LauncherSlot { track: lead_tr, scene: 2 },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: vc_main,
            slot: LauncherSlot { track: vocal_tr, scene: 1 },
        })?;

        project.save_atomic(&project_path)?;
        Ok((project, statuses))
    };

    build().map_err(|source| SampleError::Project {
        path: project_path,
        source,
    })
}

pub fn write_reference_project(dir: &Path) -> Result<PathBuf, SampleError> {
    let _ = build_reference_project(dir)?;
    Ok(dir.join(PROJECT_FILE))
}

impl Studio {
    pub fn create_starter(folder: PathBuf, services: Services) -> Result<Self, SampleError> {
        let (project, statuses) = build_starter_project(&folder)?;
        Ok(Self::from_project(project, statuses, folder, services))
    }

    pub fn create_reference(folder: PathBuf, services: Services) -> Result<Self, SampleError> {
        let (project, statuses) = build_reference_project(&folder)?;
        Ok(Self::from_project(project, statuses, folder, services))
    }
}
