use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_audio_io::{
    atomic_write_bytes, encode_wav, import_wav, Dither, ImportedWav, OutputFormat,
};
use purloom_core::{
    AssetId, AssetStatus, ClipId, Command, ExprBreakpoint, LaneId, LanePoint, LauncherSlot,
    LoopRange, Meter, MeterMap, ModuleKind, NewNote, NoteExpression, Project, SegmentCurve,
    SendSpec, SendTap, Shape, Target, Tempo, TempoMap, Tick, TrackId, TrackKind, TrackMix,
    SUITE_KIND,
};
use purloom_engine::{drum_kit, factory_def};

use crate::lifecycle::{MEDIA_DIR, NEW_PROJECT_EDGE_FADES, PROJECT_FILE};
use crate::ref_synth;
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
    let def =
        factory_def(kind, 1).unwrap_or_else(|| panic!("missing built-in suite template {kind}"))?;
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

fn import_starter_assets(dir: &Path) -> Result<Vec<(ImportedWav, AssetId)>, SampleError> {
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
        add_note_clip(
            &mut project,
            drums,
            Tick(0),
            Tick(4 * BAR_TICKS),
            drum_notes,
        )?;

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
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 60,
                velocity: 96,
            },
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 64,
                velocity: 92,
            },
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 67,
                velocity: 92,
            },
            NewNote {
                start: Tick(BEAT_TICKS * 2),
                length: Tick(BEAT_TICKS * 2),
                key: 62,
                velocity: 96,
            },
            NewNote {
                start: Tick(BEAT_TICKS * 2),
                length: Tick(BEAT_TICKS * 2),
                key: 65,
                velocity: 92,
            },
            NewNote {
                start: Tick(BEAT_TICKS * 2),
                length: Tick(BEAT_TICKS * 2),
                key: 69,
                velocity: 92,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 64,
                velocity: 94,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 67,
                velocity: 90,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 71,
                velocity: 90,
            },
        ];
        add_note_clip(
            &mut project,
            keys,
            Tick(0),
            Tick(2 * BAR_TICKS),
            keys_clip_1,
        )?;

        let keys_clip_2 = vec![
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 57,
                velocity: 95,
            },
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 60,
                velocity: 90,
            },
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 64,
                velocity: 90,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 59,
                velocity: 95,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 62,
                velocity: 90,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BEAT_TICKS * 3),
                key: 67,
                velocity: 90,
            },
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
            NewNote {
                start: Tick(0),
                length: Tick(BEAT_TICKS * 2),
                key: 36,
                velocity: 108,
            },
            NewNote {
                start: Tick(BEAT_TICKS * 2),
                length: Tick(BEAT_TICKS * 2),
                key: 38,
                velocity: 104,
            },
            NewNote {
                start: Tick(BAR_TICKS),
                length: Tick(BAR_TICKS),
                key: 40,
                velocity: 106,
            },
            NewNote {
                start: Tick(2 * BAR_TICKS),
                length: Tick(BAR_TICKS),
                key: 33,
                velocity: 108,
            },
            NewNote {
                start: Tick(3 * BAR_TICKS),
                length: Tick(BAR_TICKS),
                key: 35,
                velocity: 104,
            },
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

fn note_16th(bar: i64, step: i64, len_steps: i64, key: u8, velocity: u8) -> NewNote {
    let sixteenth = BEAT_TICKS / 4;
    NewNote {
        start: Tick(bar * BAR_TICKS + step * sixteenth),
        length: Tick(len_steps.max(1) * sixteenth),
        key,
        velocity,
    }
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
    let bytes =
        encode_wav(samples, channels, STARTER_RATE, format, Dither::None).map_err(|source| {
            SampleError::Audio {
                path: target.clone(),
                source,
            }
        })?;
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

/// Builds a rich real `.purloom` reference project with natural-transient stereo WAV stems
/// (`Kick`, `Snare`, `Guitar`, `Vocal Chop` 3-take comping), Group tracks (`Drums`, `Instruments`),
/// cross-octave 8-bar MIDI with MPE expression, built-in suites, Return reverb + sends,
/// automation, and Launcher scenes.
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

    let kick_samples = ref_synth::synth_kick_groove(STARTER_RATE, 2);
    let snare_samples = ref_synth::synth_snare_groove(STARTER_RATE, 2);
    let guitar_samples = ref_synth::synth_guitar_riff(STARTER_RATE, 4);
    let vocal_1 = ref_synth::synth_vocal_take(STARTER_RATE, 192_000, 0);
    let vocal_2 = ref_synth::synth_vocal_take(STARTER_RATE, 192_000, 1);
    let vocal_3 = ref_synth::synth_vocal_take(STARTER_RATE, 192_000, 2);

    let kick_wav = write_stereo_asset(
        dir,
        &media_dir,
        "kick.wav",
        &kick_samples,
        1,
        OutputFormat::Pcm16,
    )?;
    let snare_wav = write_stereo_asset(
        dir,
        &media_dir,
        "snare.wav",
        &snare_samples,
        2,
        OutputFormat::Pcm16,
    )?;
    let guitar_wav = write_stereo_asset(
        dir,
        &media_dir,
        "guitar_riff.wav",
        &guitar_samples,
        2,
        OutputFormat::Pcm24,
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
        let guitar_id = reg(&guitar_wav)?;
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
                gain: 0.36,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, room_return, 0, "purloom.reverb")?;

        // Group 1: Drums
        let drums_group = add_typed_track(&mut project, "Drums", TrackKind::Group, None)?;
        project.apply(Command::SetTrackMix {
            id: drums_group,
            mix: TrackMix {
                gain: 0.85,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, drums_group, 0, "purloom.compressor")?;

        // Track 1: Kick (2-bar multi-hit groove across 8 bars)
        let kick_tr = add_typed_track(
            &mut project,
            "Kick",
            TrackKind::AudioOrInstrument,
            Some(drums_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: kick_tr,
            mix: TrackMix {
                gain: 0.48,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;
        let mut kick_clips = Vec::new();
        for pair in 0..4 {
            let c = project.add_clip(
                kick_tr,
                kick_id,
                Tick(pair * 2 * BAR_TICKS),
                0,
                kick_wav.frames,
            )?;
            kick_clips.push(c);
        }

        // Track 2: Snare (2-bar backbeat + ghost + fill groove across 8 bars)
        let snare_tr = add_typed_track(
            &mut project,
            "Snare",
            TrackKind::AudioOrInstrument,
            Some(drums_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: snare_tr,
            mix: TrackMix {
                gain: 0.42,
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
        for pair in 0..4 {
            let c = project.add_clip(
                snare_tr,
                snare_id,
                Tick(pair * 2 * BAR_TICKS),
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
                gain: 0.44,
                pan: 0.06,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, vocal_tr, 0, "purloom.peak-eq")?;
        let vc_main = project.add_clip(vocal_tr, v1_id, Tick(0), 0, v1_wav.frames)?;
        let vc_t2 = project.add_clip(vocal_tr, v2_id, Tick(2 * BAR_TICKS), 0, v2_wav.frames)?;
        let vc_t3 = project.add_clip(vocal_tr, v3_id, Tick(4 * BAR_TICKS), 0, v3_wav.frames)?;
        let _vc_outro = project.add_clip(vocal_tr, v2_id, Tick(6 * BAR_TICKS), 0, v2_wav.frames)?;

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
        project.apply(Command::SetTrackMix {
            id: inst_group,
            mix: TrackMix {
                gain: 0.85,
                pan: 0.0,
                mute: false,
                solo: false,
            },
        })?;

        // Track 4: Guitar (plucked/strummed stereo stem across 8 bars)
        let guitar_tr = add_typed_track(
            &mut project,
            "Guitar",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: guitar_tr,
            mix: TrackMix {
                gain: 0.42,
                pan: 0.18,
                mute: false,
                solo: false,
            },
        })?;
        project.apply(Command::SetTrackSends {
            id: guitar_tr,
            sends: vec![SendSpec {
                target: room_return,
                gain: 0.32,
                tap: SendTap::PostFader,
                enabled: true,
            }],
        })?;
        add_factory_suite(&mut project, guitar_tr, 0, "purloom.peak-eq")?;
        add_factory_suite(&mut project, guitar_tr, 1, "purloom.chorus")?;
        let guitar_clip_1 =
            project.add_clip(guitar_tr, guitar_id, Tick(0), 0, guitar_wav.frames)?;
        let _guitar_clip_2 = project.add_clip(
            guitar_tr,
            guitar_id,
            Tick(4 * BAR_TICKS),
            0,
            guitar_wav.frames,
        )?;

        // Track 5: Bass (syncopated 8th/16th bassline spanning octaves 1-3, MIDI 31..50)
        let bass_tr = add_typed_track(
            &mut project,
            "Bass",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: bass_tr,
            mix: TrackMix {
                gain: 0.44,
                pan: -0.05,
                mute: false,
                solo: false,
            },
        })?;
        add_factory_suite(&mut project, bass_tr, 0, "purloom.fm-synth")?;
        add_factory_suite(&mut project, bass_tr, 1, "purloom.compressor")?;
        let bass_notes_1 = vec![
            // Bar 0: Dm
            note_16th(0, 0, 3, 38, 110),
            note_16th(0, 3, 2, 38, 88),
            note_16th(0, 6, 2, 50, 102),
            note_16th(0, 8, 3, 45, 98),
            note_16th(0, 11, 2, 41, 90),
            note_16th(0, 14, 2, 36, 94),
            // Bar 1: Bbmaj7
            note_16th(1, 0, 3, 34, 108),
            note_16th(1, 3, 2, 46, 92),
            note_16th(1, 6, 2, 41, 96),
            note_16th(1, 8, 3, 34, 104),
            note_16th(1, 12, 2, 38, 92),
            note_16th(1, 14, 2, 45, 96),
            // Bar 2: Fmaj9
            note_16th(2, 0, 3, 41, 110),
            note_16th(2, 3, 2, 36, 90),
            note_16th(2, 6, 2, 48, 100),
            note_16th(2, 8, 3, 41, 102),
            note_16th(2, 12, 2, 45, 94),
            note_16th(2, 14, 2, 43, 88),
            // Bar 3: G -> C -> Am turnaround
            note_16th(3, 0, 3, 31, 108),
            note_16th(3, 3, 2, 43, 96),
            note_16th(3, 6, 2, 36, 100),
            note_16th(3, 8, 3, 36, 104),
            note_16th(3, 11, 2, 40, 92),
            note_16th(3, 13, 2, 43, 98),
            note_16th(3, 15, 1, 33, 86),
        ];
        let bass_notes_2 = vec![
            // Bar 4: Dm drive
            note_16th(0, 0, 3, 38, 112),
            note_16th(0, 3, 2, 50, 98),
            note_16th(0, 6, 2, 45, 94),
            note_16th(0, 8, 2, 38, 106),
            note_16th(0, 10, 2, 41, 96),
            note_16th(0, 12, 2, 45, 100),
            note_16th(0, 14, 2, 50, 104),
            // Bar 5: Bb octave groove
            note_16th(1, 0, 3, 34, 110),
            note_16th(1, 3, 2, 34, 88),
            note_16th(1, 6, 2, 46, 102),
            note_16th(1, 8, 3, 41, 98),
            note_16th(1, 11, 2, 34, 92),
            note_16th(1, 14, 2, 38, 96),
            // Bar 6: F -> G climb
            note_16th(2, 0, 3, 41, 110),
            note_16th(2, 3, 2, 48, 96),
            note_16th(2, 6, 2, 45, 94),
            note_16th(2, 8, 3, 31, 106),
            note_16th(2, 12, 2, 43, 98),
            note_16th(2, 14, 2, 45, 94),
            // Bar 7: C -> Dm cadence
            note_16th(3, 0, 3, 36, 110),
            note_16th(3, 3, 2, 48, 98),
            note_16th(3, 6, 2, 43, 94),
            note_16th(3, 8, 2, 33, 102),
            note_16th(3, 10, 2, 36, 96),
            note_16th(3, 12, 3, 38, 108),
            note_16th(3, 15, 1, 36, 84),
        ];
        let bass_clip = add_note_clip(
            &mut project,
            bass_tr,
            Tick(0),
            Tick(4 * BAR_TICKS),
            bass_notes_1,
        )?;
        let _ = add_note_clip(
            &mut project,
            bass_tr,
            Tick(4 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            bass_notes_2,
        )?;

        // Track 6: Keys (8 bars of varied voicings, inner-voice motion, pickups across octaves 3-5)
        let keys_tr = add_typed_track(
            &mut project,
            "Keys",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: keys_tr,
            mix: TrackMix {
                gain: 0.42,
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

        let keys_notes_1 = vec![
            // Bar 0: Dm9 warm hit + rhythmic inner voice + pickup
            note_16th(0, 0, 6, 50, 94),
            note_16th(0, 0, 6, 57, 88),
            note_16th(0, 0, 6, 64, 92),
            note_16th(0, 0, 6, 69, 90),
            note_16th(0, 6, 4, 65, 84),
            note_16th(0, 10, 4, 57, 86),
            note_16th(0, 10, 4, 62, 88),
            note_16th(0, 10, 4, 69, 92),
            note_16th(0, 14, 2, 72, 95),
            // Bar 1: Bbmaj7 syncopated stab + inner voice step
            note_16th(1, 0, 6, 58, 92),
            note_16th(1, 0, 6, 62, 86),
            note_16th(1, 0, 6, 69, 90),
            note_16th(1, 6, 4, 74, 94),
            note_16th(1, 10, 4, 58, 86),
            note_16th(1, 10, 4, 65, 90),
            note_16th(1, 10, 4, 72, 88),
            note_16th(1, 14, 2, 69, 84),
            // Bar 2: Fmaj9 wide spread + upper sparkle
            note_16th(2, 0, 8, 53, 96),
            note_16th(2, 0, 8, 60, 88),
            note_16th(2, 0, 8, 67, 92),
            note_16th(2, 4, 4, 76, 94),
            note_16th(2, 8, 4, 64, 88),
            note_16th(2, 8, 4, 72, 92),
            note_16th(2, 12, 2, 74, 90),
            note_16th(2, 14, 2, 72, 86),
            // Bar 3: C6 -> Am7 movement
            note_16th(3, 0, 6, 48, 94),
            note_16th(3, 0, 6, 55, 88),
            note_16th(3, 0, 6, 64, 92),
            note_16th(3, 0, 6, 69, 90),
            note_16th(3, 6, 4, 67, 88),
            note_16th(3, 10, 4, 57, 90),
            note_16th(3, 10, 4, 64, 92),
            note_16th(3, 10, 4, 72, 94),
            note_16th(3, 14, 2, 76, 96),
        ];
        let keys_clip_1 = add_note_clip(
            &mut project,
            keys_tr,
            Tick(0),
            Tick(4 * BAR_TICKS),
            keys_notes_1,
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
        let keys_notes_2 = vec![
            // Bar 4: Dm11 push
            note_16th(0, 0, 6, 50, 96),
            note_16th(0, 0, 6, 57, 90),
            note_16th(0, 0, 6, 65, 94),
            note_16th(0, 0, 6, 72, 92),
            note_16th(0, 6, 4, 74, 94),
            note_16th(0, 10, 4, 62, 88),
            note_16th(0, 10, 4, 69, 92),
            note_16th(0, 14, 2, 76, 98),
            // Bar 5: Bbmaj9 open voicing
            note_16th(1, 0, 6, 46, 92),
            note_16th(1, 0, 6, 58, 90),
            note_16th(1, 0, 6, 62, 88),
            note_16th(1, 0, 6, 72, 94),
            note_16th(1, 8, 4, 65, 90),
            note_16th(1, 8, 4, 69, 92),
            note_16th(1, 12, 4, 74, 96),
            // Bar 6: Fmaj7 -> Gm7
            note_16th(2, 0, 6, 53, 94),
            note_16th(2, 0, 6, 60, 88),
            note_16th(2, 0, 6, 69, 92),
            note_16th(2, 8, 4, 55, 90),
            note_16th(2, 8, 4, 62, 88),
            note_16th(2, 8, 4, 70, 94),
            note_16th(2, 12, 4, 74, 92),
            // Bar 7: C9sus4 -> Dm resolve
            note_16th(3, 0, 6, 48, 94),
            note_16th(3, 0, 6, 55, 88),
            note_16th(3, 0, 6, 65, 92),
            note_16th(3, 0, 6, 70, 90),
            note_16th(3, 6, 4, 64, 88),
            note_16th(3, 10, 6, 50, 94),
            note_16th(3, 10, 6, 62, 90),
            note_16th(3, 10, 6, 69, 96),
        ];
        let keys_clip_2 = add_note_clip(
            &mut project,
            keys_tr,
            Tick(4 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            keys_notes_2,
        )?;

        // Track 7: Lead (8-bar call-and-response melody spanning octaves 4-6, MIDI 64..86)
        let lead_tr = add_typed_track(
            &mut project,
            "Lead",
            TrackKind::AudioOrInstrument,
            Some(inst_group),
        )?;
        project.apply(Command::SetTrackMix {
            id: lead_tr,
            mix: TrackMix {
                gain: 0.40,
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
        let lead_notes_1 = vec![
            // Bar 0: Call phrase (octave 4 -> 5)
            note_16th(0, 0, 3, 69, 102),
            note_16th(0, 3, 3, 72, 96),
            note_16th(0, 6, 4, 74, 108),
            note_16th(0, 12, 2, 76, 98),
            note_16th(0, 14, 2, 79, 104),
            // Bar 1: Response + octave 6 lift
            note_16th(1, 0, 6, 81, 112),
            note_16th(1, 6, 2, 79, 94),
            note_16th(1, 8, 4, 77, 100),
            note_16th(1, 12, 4, 74, 92),
            // Bar 2: Syncopated motif
            note_16th(2, 2, 2, 72, 96),
            note_16th(2, 4, 3, 76, 104),
            note_16th(2, 7, 3, 79, 108),
            note_16th(2, 10, 4, 84, 114),
            note_16th(2, 14, 2, 81, 100),
            // Bar 3: Cadence breath
            note_16th(3, 0, 6, 79, 104),
            note_16th(3, 6, 2, 76, 92),
            note_16th(3, 8, 4, 74, 96),
            note_16th(3, 12, 2, 69, 88),
            note_16th(3, 14, 2, 64, 82),
        ];
        let lead_notes_2 = vec![
            // Bar 4: Octave-jump answer
            note_16th(0, 0, 3, 74, 106),
            note_16th(0, 3, 2, 77, 100),
            note_16th(0, 5, 3, 81, 110),
            note_16th(0, 8, 6, 86, 116),
            note_16th(0, 14, 2, 84, 102),
            // Bar 5: Cascade
            note_16th(1, 0, 4, 81, 108),
            note_16th(1, 4, 2, 79, 96),
            note_16th(1, 6, 4, 77, 102),
            note_16th(1, 10, 3, 74, 94),
            note_16th(1, 13, 3, 72, 90),
            // Bar 6: Rising tension
            note_16th(2, 0, 4, 69, 98),
            note_16th(2, 4, 4, 72, 102),
            note_16th(2, 8, 3, 76, 106),
            note_16th(2, 11, 3, 79, 110),
            note_16th(2, 14, 2, 84, 114),
            // Bar 7: Resolution
            note_16th(3, 0, 8, 86, 116),
            note_16th(3, 8, 4, 81, 102),
            note_16th(3, 12, 4, 74, 92),
        ];
        let lead_clip_1 = add_note_clip(
            &mut project,
            lead_tr,
            Tick(0),
            Tick(4 * BAR_TICKS),
            lead_notes_1,
        )?;
        let lead_clip_2 = add_note_clip(
            &mut project,
            lead_tr,
            Tick(4 * BAR_TICKS),
            Tick(4 * BAR_TICKS),
            lead_notes_2,
        )?;
        // Attach expressive pitch/pressure curve on the climax Lead note (D6 = 86).
        if let Some(peak_note_id) = project
            .note_clip(lead_clip_2)
            .and_then(|nc| nc.notes().iter().find(|n| n.key == 86).map(|n| n.id))
        {
            project.apply(Command::SetNoteExpression {
                note: peak_note_id,
                expression: Some(NoteExpression {
                    release_velocity: 70,
                    pitch_bend_cents: 8.0,
                    timbre: 0.78,
                    pressure: 0.82,
                    pan: -0.08,
                    gain_db: 0.5,
                    chance: 1.0,
                    pitch_envelope: vec![
                        ExprBreakpoint {
                            offset_ticks: Tick(0),
                            value: -20.0,
                            curve: SegmentCurve::Linear,
                        },
                        ExprBreakpoint {
                            offset_ticks: Tick(BEAT_TICKS / 2),
                            value: 0.0,
                            curve: SegmentCurve::Linear,
                        },
                    ],
                    pressure_envelope: vec![
                        ExprBreakpoint {
                            offset_ticks: Tick(0),
                            value: 0.45,
                            curve: SegmentCurve::Linear,
                        },
                        ExprBreakpoint {
                            offset_ticks: Tick(BEAT_TICKS),
                            value: 0.92,
                            curve: SegmentCurve::Linear,
                        },
                    ],
                    timbre_envelope: vec![],
                }),
            })?;
        }

        // Automation lane on Keys track gain
        project.apply(Command::AddLane {
            target: Target::Gain(keys_tr),
            points: vec![
                LanePoint {
                    tick: Tick(0),
                    value: 0.36,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(2 * BAR_TICKS),
                    value: 0.42,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(4 * BAR_TICKS),
                    value: 0.46,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(6 * BAR_TICKS),
                    value: 0.40,
                    shape: Shape::Linear,
                },
                LanePoint {
                    tick: Tick(8 * BAR_TICKS),
                    value: 0.43,
                    shape: Shape::Linear,
                },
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
                    slot: LauncherSlot {
                        track: kick_tr,
                        scene,
                    },
                })?;
            }
        }
        for (scene, clip_opt) in [
            (0_u32, snare_clips.first().copied()),
            (1, snare_clips.get(1).copied()),
            (2, snare_clips.get(2).copied()),
            (3, snare_clips.get(3).copied()),
        ] {
            if let Some(cid) = clip_opt {
                project.apply(Command::CopyToLauncher {
                    clip: cid,
                    slot: LauncherSlot {
                        track: snare_tr,
                        scene,
                    },
                })?;
            }
        }
        project.apply(Command::CopyToLauncher {
            clip: guitar_clip_1,
            slot: LauncherSlot {
                track: guitar_tr,
                scene: 0,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: bass_clip,
            slot: LauncherSlot {
                track: bass_tr,
                scene: 1,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: keys_clip_1,
            slot: LauncherSlot {
                track: keys_tr,
                scene: 0,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: keys_clip_2,
            slot: LauncherSlot {
                track: keys_tr,
                scene: 2,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: lead_clip_1,
            slot: LauncherSlot {
                track: lead_tr,
                scene: 1,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: lead_clip_2,
            slot: LauncherSlot {
                track: lead_tr,
                scene: 2,
            },
        })?;
        project.apply(Command::CopyToLauncher {
            clip: vc_main,
            slot: LauncherSlot {
                track: vocal_tr,
                scene: 1,
            },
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use purloom_features::{ClipKindVm, StudioViewModel};

    use super::*;
    use crate::v2_sync::{sync_from_studio, V2SyncState};

    struct TempRefDir(PathBuf);

    impl TempRefDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "purloom-starter-test-{label}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempRefDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reference_project_has_transient_stems_guitar_distinct_takes_and_cross_octave_midi() {
        let dir = TempRefDir::new("ref-waveforms");
        let mut studio = Studio::create_reference(dir.0.clone(), Services::null(Arc::new(|| {})))
            .expect("create_reference");
        studio.start_waveforms();
        studio.wait_waveforms();
        let _ = studio.poll(0.0);

        let mut sync = V2SyncState::default();
        let mut vm = StudioViewModel::empty(None);
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        for name in [
            "Kick",
            "Snare",
            "Guitar",
            "Vocal Chop",
            "Bass",
            "Keys",
            "Lead",
        ] {
            assert!(
                vm.tracks.iter().any(|t| t.name == name),
                "missing track {name} in reference project"
            );
        }

        // Every audio clip has non-flat dynamic peak envelope from real WAV decoding.
        for track_name in ["Kick", "Snare", "Guitar", "Vocal Chop"] {
            let tid = vm.tracks.iter().find(|t| t.name == track_name).unwrap().id;
            let clip = vm
                .clips
                .iter()
                .find(|c| c.track_id == tid && c.kind == ClipKindVm::Audio)
                .unwrap_or_else(|| panic!("missing audio clip on {track_name}"));
            assert!(!clip.peaks.is_empty(), "{track_name} peaks empty");
            let max_amp = clip
                .peaks
                .iter()
                .map(|&(lo, hi)| lo.abs().max(hi.abs()))
                .fold(0.0_f32, f32::max);
            let active_cols = clip
                .peaks
                .iter()
                .filter(|&&(lo, hi)| (hi - lo) > 0.08)
                .count();
            assert!(
                max_amp > 0.45 && active_cols >= clip.peaks.len() / 3,
                "{track_name} waveform too flat: max_amp={max_amp}, active={active_cols}/{}",
                clip.peaks.len()
            );
        }

        // Vocal Chop comping takes 1..3 have distinct waveform peaks.
        let vocal_tid = vm
            .tracks
            .iter()
            .find(|t| t.name == "Vocal Chop")
            .unwrap()
            .id;
        studio.select_v2_track(TrackId(vocal_tid));
        vm.selected_track_id = vocal_tid;
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);
        assert_eq!(vm.comp_takes.len(), 3);
        assert_ne!(vm.comp_takes[0].peaks, vm.comp_takes[1].peaks);
        assert_ne!(vm.comp_takes[1].peaks, vm.comp_takes[2].peaks);

        // Cross-octave MIDI spans on Bass, Keys, and full 8-bar Lead.
        let check_midi_span = |track_name: &str, min_expected_lo: u8, min_expected_hi: u8| {
            let tid = studio
                .project()
                .tracks()
                .iter()
                .find(|t| t.name == track_name)
                .unwrap()
                .id;
            let keys: Vec<u8> = studio
                .project()
                .note_clips()
                .values()
                .filter(|nc| nc.track == tid)
                .flat_map(|nc| nc.notes().iter().map(|n| n.key))
                .collect();
            let lo = *keys.iter().min().unwrap();
            let hi = *keys.iter().max().unwrap();
            assert!(
                lo <= min_expected_lo && hi >= min_expected_hi,
                "{track_name} MIDI span {lo}..={hi} narrower than expected <= {min_expected_lo}..>= {min_expected_hi}"
            );
        };
        check_midi_span("Bass", 34, 48);
        check_midi_span("Keys", 50, 74);
        check_midi_span("Lead", 66, 84);

        // Lead spans across both halves of the 8-bar timeline.
        let lead_tid = studio
            .project()
            .tracks()
            .iter()
            .find(|t| t.name == "Lead")
            .unwrap()
            .id;
        let lead_clips: Vec<_> = studio
            .project()
            .note_clips()
            .values()
            .filter(|nc| nc.track == lead_tid)
            .collect();
        assert_eq!(lead_clips.len(), 2);
        assert!(lead_clips.iter().all(|nc| nc.notes().len() >= 12));
    }

    #[test]
    fn reference_project_headroom_has_zero_clipping_in_bar2_window_and_full_export() {
        let dir = TempRefDir::new("v07-ref-headroom");
        let mut studio = Studio::create_reference(dir.0.clone(), Services::headless())
            .expect("create_reference");
        let rate = studio.project().preferred_sample_rate();

        // 1. Bar-2 0.5s cold-start snapshot window (identical to prime_real_project_metering).
        let mut store = purloom_audio_io::AssetStore::new(
            dir.0.clone(),
            purloom_audio_io::DEFAULT_BUDGET_BYTES,
        );
        let reg = purloom_devices::ModuleRegistry::builtin();
        purloom_engine::prepare_assets(studio.project(), &mut store, rate).unwrap();
        let compiled =
            purloom_engine::compile_with_project_fades(studio.project(), &store, &reg, rate)
                .unwrap();
        let start = studio
            .project()
            .tempo_map()
            .at_rate(rate)
            .unwrap()
            .frame_at(Tick(2 * BAR_TICKS));
        let frames = u64::from(rate / 2);
        let mut stereo = Vec::with_capacity(frames as usize * 2);
        purloom_engine::render_blocks::<std::convert::Infallible>(
            purloom_engine::EngineConfig::new(rate),
            compiled.plan,
            start,
            frames,
            512,
            |block| {
                stereo.extend_from_slice(block);
                Ok(())
            },
        )
        .unwrap();
        let win_peak = stereo.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        let win_clipped = stereo.iter().filter(|&&s| s.abs() > 1.0).count();
        studio.analyze_master_stereo_block(&stereo, rate);

        let mut sync = V2SyncState::default();
        let mut vm = StudioViewModel::empty(None);
        sync_from_studio(&mut studio, &mut vm, &mut sync, 0.0);

        assert!(
            (0.25..=0.95).contains(&win_peak) && win_clipped == 0,
            "bar-2 window must sit in [0.25, 0.95] with 0 clipped samples: peak={win_peak:.4}, clipped={win_clipped}, true_peak_db={:.2}",
            vm.true_peak_db
        );
        assert!(
            !vm.master_clip_l && !vm.master_clip_r && vm.true_peak_db < 0.0,
            "bar-2 window must not latch master clip: clip_l={}, clip_r={}, true_peak_db={:.2}",
            vm.master_clip_l,
            vm.master_clip_r,
            vm.true_peak_db
        );

        // 2. Full project export across all 8 bars + tail.
        let mut wav_bytes = Vec::new();
        let report = purloom_engine::export_project(
            studio.project(),
            &mut store,
            &reg,
            rate,
            &purloom_engine::ExportSettings {
                rate: purloom_engine::ExportRate::Current,
                format: OutputFormat::Float32,
                dither: None,
                range: purloom_engine::ExportRange::Arrangement,
                tail: purloom_engine::Tail::Auto,
            },
            &mut wav_bytes,
        )
        .unwrap();
        assert!(
            (0.25..=0.95).contains(&report.peak) && report.clipped == 0,
            "full reference export must sit in [0.25, 0.95] with 0 clipped samples: peak={:.4}, clipped={}",
            report.peak,
            report.clipped
        );
    }

    #[test]
    fn starter_project_headroom_has_zero_clipping_in_full_export() {
        let dir = TempRefDir::new("v07-starter-headroom");
        let (project, _) = build_starter_project(&dir.0).expect("build_starter_project");
        let rate = project.preferred_sample_rate();
        let mut store = purloom_audio_io::AssetStore::new(
            dir.0.clone(),
            purloom_audio_io::DEFAULT_BUDGET_BYTES,
        );
        let reg = purloom_devices::ModuleRegistry::builtin();
        let mut wav_bytes = Vec::new();
        let report = purloom_engine::export_project(
            &project,
            &mut store,
            &reg,
            rate,
            &purloom_engine::ExportSettings {
                rate: purloom_engine::ExportRate::Current,
                format: OutputFormat::Float32,
                dither: None,
                range: purloom_engine::ExportRange::Arrangement,
                tail: purloom_engine::Tail::Auto,
            },
            &mut wav_bytes,
        )
        .unwrap();
        assert!(
            (0.25..=0.95).contains(&report.peak) && report.clipped == 0,
            "full starter export must sit in [0.25, 0.95] with 0 clipped samples: peak={:.4}, clipped={}",
            report.peak,
            report.clipped
        );
    }
}
