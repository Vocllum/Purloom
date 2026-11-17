#![allow(dead_code)]

pub mod checks;
pub mod generate;
pub mod queries;
pub mod run;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::lifecycle::{create_project, project_file};
use purloom_audio_io::{import_wav, OutputFormat};
use purloom_core::{save_atomic, AssetId, Command, History, Tick, TrackId};

use crate::lifecycle_support::{wav, Temp};

pub struct Dice(pub u64);

impl Dice {
    pub fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % bound as u64) as usize
    }

    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    pub fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())].clone()
    }

    pub fn range(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as usize) as i64
    }
}

pub struct Pool {
    pub temp: Temp,
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub outputs: PathBuf,
    spare: usize,
}

fn seed_project(root: &Path, name: &str, clips: usize, lose_first_media: bool) -> PathBuf {
    let folder = root.join(name);
    let mut project = create_project(&folder).unwrap();
    let mut history = History::new();
    let mut lost = None;
    for number in 0..clips {
        let source = root.join("sources").join(format!("seed-{number}.wav"));
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(
            &source,
            wav(4_410, 1, 44_100, OutputFormat::Pcm16, number as u64 + 1),
        )
        .unwrap();
        let imported = import_wav(&folder, &source).unwrap();
        lost.get_or_insert_with(|| imported.rel_path.clone());
        let asset = AssetId(project.next_id());
        history.do_(&mut project, imported.add_asset()).unwrap();
        let track = TrackId(project.next_id());
        let name = format!("track {number}");
        history
            .do_(&mut project, Command::AddTrack { name })
            .unwrap();
        let start = Tick(960 * number as i64);
        let clip = Command::AddClip {
            track,
            asset,
            start,
            source_offset: 0,
            source_frames: imported.frames,
        };
        history.do_(&mut project, clip).unwrap();
    }
    save_atomic(&project, project_file(&folder)).unwrap();
    if let (true, Some(rel_path)) = (lose_first_media, lost) {
        fs::remove_file(folder.join(rel_path)).unwrap();
    }
    folder
}

fn sources(root: &Path) -> Vec<PathBuf> {
    let dir = root.join("drops");
    fs::create_dir_all(&dir).unwrap();
    let valid = [
        ("g8k.wav", 800, 1, 8_000, OutputFormat::Pcm16),
        ("g44.wav", 4_410, 1, 44_100, OutputFormat::Pcm16),
        ("g48.wav", 4_800, 1, 48_000, OutputFormat::Pcm24),
        ("g96.wav", 9_600, 1, 96_000, OutputFormat::Float32),
        ("g2ch.wav", 2_205, 2, 44_100, OutputFormat::Pcm16),
        ("zero.wav", 0, 1, 48_000, OutputFormat::Pcm16),
    ];
    let mut files = Vec::new();
    for (seed, (name, frames, channels, rate, format)) in valid.into_iter().enumerate() {
        let path = dir.join(name);
        fs::write(&path, wav(frames, channels, rate, format, seed as u64 + 50)).unwrap();
        files.push(path);
    }
    let whole = fs::read(&files[1]).unwrap();
    fs::write(dir.join("cut.wav"), &whole[..60]).unwrap();
    fs::write(dir.join("broken.wav"), b"RIFF not a wave file at all").unwrap();
    fs::write(dir.join("empty.wav"), b"").unwrap();
    fs::create_dir(dir.join("folder.wav")).unwrap();
    for name in [
        "cut.wav",
        "broken.wav",
        "empty.wav",
        "folder.wav",
        "missing.wav",
    ] {
        files.push(dir.join(name));
    }
    files
}

impl Pool {
    pub fn new(label: &str) -> Self {
        let temp = Temp::new(label);
        let root = temp.path().to_path_buf();
        let mut folders = vec![
            seed_project(&root, "seed a", 2, false),
            seed_project(&root, "seed-b", 1, true),
            seed_project(&root, "项目 unicode", 3, false),
        ];
        let file = root.join("a-file");
        fs::write(&file, b"not a folder").unwrap();
        let empty = root.join("empty-dir");
        fs::create_dir(&empty).unwrap();
        let broken = root.join("broken");
        fs::create_dir(&broken).unwrap();
        fs::write(project_file(&broken), b"{ this is not a project").unwrap();
        folders.extend([file, empty, broken, PathBuf::new()]);
        folders.push(root.join("nowhere").join("..").join("elsewhere"));
        folders.extend((0..4).map(|n| root.join(format!("fresh-{n}"))));
        let files = sources(&root);
        let outputs = root.join("out");
        fs::create_dir(&outputs).unwrap();
        Self {
            temp,
            folders,
            files,
            outputs,
            spare: 0,
        }
    }

    pub fn folder(&self, dice: &mut Dice) -> PathBuf {
        dice.pick(&self.folders)
    }

    pub fn named(&self, name: &str) -> PathBuf {
        let found = self.files.iter().find(|file| file.ends_with(name));
        found.expect("a file of the pool").clone()
    }

    pub fn fresh_folder(&mut self) -> PathBuf {
        self.spare += 1;
        self.temp.join(format!("spare-{}", self.spare))
    }

    pub fn drop_of(&self, dice: &mut Dice) -> Vec<PathBuf> {
        (0..dice.below(4)).map(|_| dice.pick(&self.files)).collect()
    }

    pub fn leftovers(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".partial") || name.ends_with(".tmp") {
                    found.push(path.clone());
                }
                if path.is_dir() {
                    walk(&path, found);
                }
            }
        }
        let mut found = Vec::new();
        walk(self.temp.path(), &mut found);
        found
    }
}
