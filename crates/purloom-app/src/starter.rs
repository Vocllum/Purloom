use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_audio_io::{atomic_write_bytes, encode_wav, import_wav, Dither, ImportedWav, OutputFormat};
use purloom_core::{
    AssetId, AssetStatus, ClipId, Command, LoopRange, Meter, MeterMap, ModuleKind, NewNote,
    Project, Tempo, TempoMap, Tick, TrackId, TrackMix, SUITE_KIND,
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

impl Studio {
    pub fn create_starter(folder: PathBuf, services: Services) -> Result<Self, SampleError> {
        let (project, statuses) = build_starter_project(&folder)?;
        Ok(Self::from_project(project, statuses, folder, services))
    }
}
