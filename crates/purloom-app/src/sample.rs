use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::iter;
use std::path::{Path, PathBuf};

use purloom_audio_io::{encode_wav, import_wav, Dither, ImportedWav, OutputFormat};
use purloom_core::{
    AssetId, Command, History, Meter, ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick,
    TrackId, TrackMix,
};

use synth::Sound;

mod synth;

pub const SAMPLE_PROJECT_USAGE: &str = "usage: purloom sample-project <dir>";

const PROJECT_FILE: &str = "project.purloom";
const MIX_FILE: &str = "mix.wav";
const MEDIA_DIR: &str = "media";
const PREFERRED_RATE: u32 = 48_000;
const BARS: i64 = 8;
const OPENING_BPM: u32 = 100;
const CHANGED_BPM: u32 = 120;
const TEMPO_CHANGES_AFTER_BARS: i64 = 4;
const LEAD_ENTERS_AFTER_BARS: i64 = 2;

struct AssetSpec {
    name: &'static str,
    sound: Sound,
    rate: u32,
    frames: usize,
    format: OutputFormat,
}

const KICK: usize = 0;
const BASS_A: usize = 1;
const BASS_C: usize = 2;
const LEAD_E: usize = 3;
const LEAD_G: usize = 4;
const LEAD_A: usize = 5;

const ASSETS: [AssetSpec; 6] = [
    AssetSpec {
        name: "kick.wav",
        sound: Sound::Kick,
        rate: 44_100,
        frames: 13_230,
        format: OutputFormat::Pcm16,
    },
    AssetSpec {
        name: "bass-a.wav",
        sound: Sound::Bass(synth::A2_HZ),
        rate: 48_000,
        frames: 48_000,
        format: OutputFormat::Pcm24,
    },
    AssetSpec {
        name: "bass-c.wav",
        sound: Sound::Bass(synth::C3_HZ),
        rate: 48_000,
        frames: 48_000,
        format: OutputFormat::Pcm24,
    },
    AssetSpec {
        name: "lead-e.wav",
        sound: Sound::Lead(synth::E5_HZ),
        rate: 96_000,
        frames: 57_600,
        format: OutputFormat::Pcm16,
    },
    AssetSpec {
        name: "lead-g.wav",
        sound: Sound::Lead(synth::G5_HZ),
        rate: 96_000,
        frames: 57_600,
        format: OutputFormat::Pcm16,
    },
    AssetSpec {
        name: "lead-a.wav",
        sound: Sound::Lead(synth::A5_HZ),
        rate: 96_000,
        frames: 57_600,
        format: OutputFormat::Pcm16,
    },
];

const BASS_NOTES: [usize; 4] = [BASS_A, BASS_A, BASS_C, BASS_A];
const LEAD_NOTES: [usize; 8] = [
    LEAD_E, LEAD_G, LEAD_A, LEAD_G, LEAD_E, LEAD_G, LEAD_A, LEAD_G,
];

struct DeviceSpec {
    kind: &'static str,
    params: &'static [(&'static str, f64)],
}

struct TrackSpec {
    name: &'static str,
    gain: f32,
    pan: f32,
    device: Option<DeviceSpec>,
}

const DRUMS: TrackSpec = TrackSpec {
    name: "Drums",
    gain: 1.0,
    pan: 0.0,
    device: None,
};

const BASS: TrackSpec = TrackSpec {
    name: "Bass",
    gain: 0.9,
    pan: -0.2,
    device: Some(DeviceSpec {
        kind: "purloom.gain",
        params: &[("gain_db", 0.8125)],
    }),
};

const LEAD: TrackSpec = TrackSpec {
    name: "Lead",
    gain: 0.7,
    pan: 0.4,
    device: Some(DeviceSpec {
        kind: "purloom.peq",
        params: &[("freq", 2.0 / 3.0), ("q", 0.35), ("gain_db", 0.5625)],
    }),
};

#[derive(Debug)]
pub enum SampleError {
    Exists(PathBuf),
    NotADirectory(PathBuf),
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    Audio {
        path: PathBuf,
        source: purloom_audio_io::Error,
    },
    Project {
        path: PathBuf,
        source: purloom_core::Error,
    },
}

impl SampleError {
    fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists(path) => write!(
                f,
                "{} already exists; nothing was written and nothing is overwritten",
                path.display()
            ),
            Self::NotADirectory(path) => write!(f, "{} is not a folder", path.display()),
            Self::Io {
                action,
                path,
                source,
            } => write!(f, "cannot {action} {}: {source}", path.display()),
            Self::Audio { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Project { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for SampleError {}

#[derive(Clone, Debug, PartialEq)]
pub struct SampleReport {
    pub project: PathBuf,
    pub assets: Vec<(PathBuf, u32, u16, u64)>,
    pub tracks: usize,
    pub clips: usize,
    pub length_frames_at_preferred_rate: u64,
}

impl fmt::Display for SampleReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.length_frames_at_preferred_rate as f64 / f64::from(PREFERRED_RATE);
        writeln!(f, "project: {}", self.project.display())?;
        writeln!(
            f,
            "tracks: {}, clips: {}, length: {seconds:.2} s at {PREFERRED_RATE} Hz",
            self.tracks, self.clips
        )?;
        for (path, rate, channels, frames) in &self.assets {
            let layout = match channels {
                1 => "mono".to_owned(),
                2 => "stereo".to_owned(),
                other => format!("{other} channels"),
            };
            writeln!(
                f,
                "audio: {} ({rate} Hz, {layout}, {frames} frames)",
                path.display()
            )?;
        }
        let mix = self.project.with_file_name(MIX_FILE);
        writeln!(
            f,
            "export it: purloom export {} {}",
            shell_word(&self.project),
            shell_word(&mix)
        )?;
        writeln!(f, "play it:   purloom play {}", shell_word(&self.project))
    }
}

fn shell_word(path: &Path) -> String {
    let text = path.display().to_string();
    let separator = if cfg!(windows) { '\\' } else { '/' };
    let plain = text.chars().all(|c| {
        c.is_alphanumeric()
            || c == separator
            || matches!(c, '/' | '.' | '_' | '-' | ':' | '+' | ',')
    });
    if plain {
        text
    } else if cfg!(windows) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// Writes the sample project and its audio into `dir`; touches no existing file and removes what it made if it fails.
pub fn write_sample_project(dir: &Path) -> Result<SampleReport, SampleError> {
    let project_path = dir.join(PROJECT_FILE);
    let media_dir = dir.join(MEDIA_DIR);
    if dir.exists() && !dir.is_dir() {
        return Err(SampleError::NotADirectory(dir.to_path_buf()));
    }
    let targets =
        iter::once(project_path.clone()).chain(ASSETS.iter().map(|spec| media_dir.join(spec.name)));
    for target in targets {
        if occupied(&target)? {
            return Err(SampleError::Exists(target));
        }
    }
    if let Some(existing) = case_folded_neighbour(&media_dir)? {
        return Err(SampleError::Exists(existing));
    }

    let mut created = Created::default();
    created.make_dirs(&media_dir)?;
    let mut imported = Vec::with_capacity(ASSETS.len());
    for spec in &ASSETS {
        let target = media_dir.join(spec.name);
        let audio = |source| SampleError::Audio {
            path: target.clone(),
            source,
        };
        let samples = spec.sound.render(spec.rate, spec.frames);
        let bytes = encode_wav(
            &samples,
            spec.sound.channels(),
            spec.rate,
            spec.format,
            Dither::None,
        )
        .map_err(audio)?;
        write_new(&media_dir, spec.name, &bytes)
            .map_err(|source| SampleError::io("write", &target, source))?;
        created.files.push(target.clone());
        imported.push(import_wav(dir, &target).map_err(audio)?);
    }

    let project_error = |source| SampleError::Project {
        path: project_path.clone(),
        source,
    };
    let project = build_project(&imported).map_err(project_error)?;
    let length = length_frames(&project).map_err(project_error)?;
    project.save_atomic(&project_path).map_err(project_error)?;
    let report = SampleReport {
        project: project_path.clone(),
        assets: ASSETS
            .iter()
            .zip(&imported)
            .map(|(spec, wav)| {
                (
                    media_dir.join(spec.name),
                    wav.sample_rate,
                    wav.channels,
                    wav.frames as u64,
                )
            })
            .collect(),
        tracks: project.tracks().len(),
        clips: project.clips().len(),
        length_frames_at_preferred_rate: length,
    };
    created.keep();
    Ok(report)
}

/// Runs `purloom sample-project`; returns the process exit code: 0 done, 1 failed, 2 usage.
pub fn sample_project_command(
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let [dir] = args else {
        let _ = writeln!(stderr, "expected exactly one <dir>\n{SAMPLE_PROJECT_USAGE}");
        return 2;
    };
    if dir.is_empty() {
        let _ = writeln!(stderr, "<dir> is empty\n{SAMPLE_PROJECT_USAGE}");
        return 2;
    }
    match write_sample_project(Path::new(dir)) {
        Ok(report) => match write!(stdout, "{report}") {
            Ok(()) => 0,
            Err(error) => {
                let _ = writeln!(stderr, "cannot print the report: {error}");
                1
            }
        },
        Err(error) => {
            let _ = writeln!(stderr, "sample project failed: {error}");
            1
        }
    }
}

fn case_folded_neighbour(media_dir: &Path) -> Result<Option<PathBuf>, SampleError> {
    let entries = match fs::read_dir(media_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(SampleError::io("inspect", media_dir, source)),
    };
    for entry in entries {
        let entry = entry.map_err(|source| SampleError::io("inspect", media_dir, source))?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if ASSETS.iter().any(|spec| spec.name.to_lowercase() == name) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

fn occupied(path: &Path) -> Result<bool, SampleError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(SampleError::io("inspect", path, source)),
    }
}

fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let partial = dir.join(format!(".{name}.{}.partial", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written
        .and_then(|()| fs::rename(&partial, dir.join(name)))
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })
}

#[derive(Default)]
struct Created {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Created {
    fn make_dirs(&mut self, dir: &Path) -> Result<(), SampleError> {
        let missing: Vec<&Path> = dir
            .ancestors()
            .take_while(|path| !path.as_os_str().is_empty() && !path.exists())
            .collect();
        for path in missing.into_iter().rev() {
            fs::create_dir(path).map_err(|source| SampleError::io("create", path, source))?;
            self.dirs.push(path.to_path_buf());
        }
        Ok(())
    }

    fn keep(mut self) {
        self.files.clear();
        self.dirs.clear();
    }
}

impl Drop for Created {
    fn drop(&mut self) {
        for file in self.files.drain(..).rev() {
            let _ = fs::remove_file(file);
        }
        for dir in self.dirs.drain(..).rev() {
            let _ = fs::remove_dir(dir);
        }
    }
}

struct Session {
    project: Project,
    history: History,
}

impl Session {
    fn apply(&mut self, command: Command) -> purloom_core::Result<()> {
        self.history.do_(&mut self.project, command)
    }

    fn add_asset(&mut self, wav: &ImportedWav) -> purloom_core::Result<(AssetId, i64)> {
        let id = AssetId(self.project.next_id());
        self.apply(wav.add_asset())?;
        Ok((id, wav.frames))
    }

    fn add_track(&mut self, spec: &TrackSpec) -> purloom_core::Result<TrackId> {
        let id = TrackId(self.project.next_id());
        self.apply(Command::AddTrack {
            name: spec.name.to_owned(),
        })?;
        self.apply(Command::SetTrackMix {
            id,
            mix: TrackMix {
                gain: spec.gain,
                pan: spec.pan,
                ..TrackMix::default()
            },
        })?;
        if let Some(device) = &spec.device {
            let params = device
                .params
                .iter()
                .map(|&(key, value)| Ok((ParamKey::new(key)?, value)))
                .collect::<purloom_core::Result<BTreeMap<_, _>>>()?;
            self.apply(Command::AddDevice {
                track: id,
                position: 0,
                kind: ModuleKind::new(device.kind)?,
                module_version: 1,
                enabled: true,
                params,
            })?;
        }
        Ok(id)
    }

    fn add_clip(
        &mut self,
        track: TrackId,
        (asset, frames): (AssetId, i64),
        start: Tick,
    ) -> purloom_core::Result<()> {
        self.apply(Command::AddClip {
            track,
            asset,
            start,
            source_offset: 0,
            source_frames: frames,
        })
    }
}

fn build_project(imported: &[ImportedWav]) -> purloom_core::Result<Project> {
    let meter = Meter::COMMON;
    let (beat, bar) = (meter.beat().0, meter.bar().0);
    let mut session = Session {
        project: Project::with_preferred_sample_rate(PREFERRED_RATE)?,
        history: History::new(),
    };
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(OPENING_BPM)?,
        &[(
            Tick(TEMPO_CHANGES_AFTER_BARS * bar),
            Tempo::from_bpm(CHANGED_BPM)?,
        )],
    )?;
    session.apply(Command::SetTempoMap { tempo_map })?;
    let assets = imported
        .iter()
        .map(|wav| session.add_asset(wav))
        .collect::<purloom_core::Result<Vec<_>>>()?;
    let drums = session.add_track(&DRUMS)?;
    let bass = session.add_track(&BASS)?;
    let lead = session.add_track(&LEAD)?;

    for index in 0..BARS * i64::from(meter.numerator()) {
        session.add_clip(drums, assets[KICK], Tick(index * beat))?;
    }
    for (index, note) in (0..BARS).zip(BASS_NOTES.iter().cycle()) {
        session.add_clip(bass, assets[*note], Tick(index * bar))?;
    }
    for index in LEAD_ENTERS_AFTER_BARS..BARS {
        for (position, note) in (0..).zip(LEAD_NOTES) {
            let start = index * bar + position * (beat / 2);
            session.add_clip(lead, assets[note], Tick(start))?;
        }
    }
    Ok(session.project)
}

fn length_frames(project: &Project) -> purloom_core::Result<u64> {
    let view = project
        .tempo_map()
        .at_rate(project.preferred_sample_rate())?;
    let end = project
        .clips()
        .keys()
        .filter_map(|id| project.clip_end(*id))
        .max()
        .unwrap_or(Tick::ZERO);
    Ok(view.frame_at(end) as u64)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::Created;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("purloom-sample-unit-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn dropping_the_guard_removes_its_files_and_only_the_folders_it_made() {
        let base = scratch("guard-drop");
        fs::create_dir(base.join("existing")).unwrap();
        {
            let mut created = Created::default();
            created.make_dirs(&base.join("existing/a/b")).unwrap();
            let file = base.join("existing/a/b/x.wav");
            fs::write(&file, b"x").unwrap();
            created.files.push(file);
        }
        assert!(base.join("existing").is_dir());
        assert!(!base.join("existing/a").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_kept_guard_leaves_files_and_folders_in_place() {
        let base = scratch("guard-keep");
        let mut created = Created::default();
        created.make_dirs(&base.join("a/b")).unwrap();
        let file = base.join("a/b/x.wav");
        fs::write(&file, b"x").unwrap();
        created.files.push(file.clone());
        created.keep();
        assert!(file.is_file());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_folder_that_gained_a_foreign_file_is_not_removed() {
        let base = scratch("guard-foreign");
        {
            let mut created = Created::default();
            created.make_dirs(&base.join("a/b")).unwrap();
            fs::write(base.join("a/b/foreign.txt"), b"not ours").unwrap();
        }
        assert!(base.join("a/b/foreign.txt").is_file());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn folders_that_already_exist_are_not_taken_over() {
        let base = scratch("guard-existing");
        fs::create_dir_all(base.join("a")).unwrap();
        {
            let mut created = Created::default();
            created.make_dirs(&base.join("a")).unwrap();
            assert!(created.dirs.is_empty());
            created.make_dirs(&base.join("a/b")).unwrap();
            assert_eq!(created.dirs, [base.join("a/b")]);
        }
        assert!(base.join("a").is_dir());
        assert!(!base.join("a/b").exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
