use std::collections::VecDeque;
use std::path::PathBuf;

pub trait FileDialogs {
    fn pick_new_folder(&mut self) -> Option<PathBuf>;
    fn pick_open_folder(&mut self) -> Option<PathBuf>;
    fn pick_audio_files(&mut self) -> Vec<PathBuf>;
}

#[derive(Debug, Default)]
pub struct ScriptedDialogs {
    new_folders: VecDeque<Option<PathBuf>>,
    open_folders: VecDeque<Option<PathBuf>>,
    audio_files: VecDeque<Vec<PathBuf>>,
}

impl ScriptedDialogs {
    pub fn queue_new_folder(&mut self, answer: Option<PathBuf>) {
        self.new_folders.push_back(answer);
    }

    pub fn queue_open_folder(&mut self, answer: Option<PathBuf>) {
        self.open_folders.push_back(answer);
    }

    pub fn queue_audio_files(&mut self, answer: Vec<PathBuf>) {
        self.audio_files.push_back(answer);
    }
}

impl FileDialogs for ScriptedDialogs {
    fn pick_new_folder(&mut self) -> Option<PathBuf> {
        self.new_folders.pop_front().flatten()
    }

    fn pick_open_folder(&mut self) -> Option<PathBuf> {
        self.open_folders.pop_front().flatten()
    }

    fn pick_audio_files(&mut self) -> Vec<PathBuf> {
        self.audio_files.pop_front().unwrap_or_default()
    }
}
