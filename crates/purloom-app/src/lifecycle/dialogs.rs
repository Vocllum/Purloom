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

pub trait V2FileDialogs: Send {
    fn pick_new_project_folder(&mut self) -> Option<PathBuf>;
    fn pick_open_project_folder(&mut self) -> Option<PathBuf>;
    fn pick_save_as_folder(&mut self) -> Option<PathBuf>;
    fn pick_import_audio_files(&mut self) -> Vec<PathBuf>;
    fn pick_import_midi_file(&mut self) -> Option<PathBuf>;
    fn pick_import_dawproject_file(&mut self) -> Option<PathBuf>;
    fn pick_export_wav_path(&mut self) -> Option<PathBuf>;
    fn pick_export_midi_path(&mut self) -> Option<PathBuf>;
    fn pick_export_dawproject_path(&mut self) -> Option<PathBuf>;
}

#[derive(Debug, Default)]
pub struct QueuedV2Dialogs {
    new_folders: VecDeque<Option<PathBuf>>,
    open_folders: VecDeque<Option<PathBuf>>,
    save_as_folders: VecDeque<Option<PathBuf>>,
    audio_files: VecDeque<Vec<PathBuf>>,
    import_midi: VecDeque<Option<PathBuf>>,
    import_dawproject: VecDeque<Option<PathBuf>>,
    export_wav: VecDeque<Option<PathBuf>>,
    export_midi: VecDeque<Option<PathBuf>>,
    export_dawproject: VecDeque<Option<PathBuf>>,
}

impl QueuedV2Dialogs {
    pub fn queue_new_folder(&mut self, answer: Option<PathBuf>) {
        self.new_folders.push_back(answer);
    }

    pub fn queue_open_folder(&mut self, answer: Option<PathBuf>) {
        self.open_folders.push_back(answer);
    }

    pub fn queue_save_as_folder(&mut self, answer: Option<PathBuf>) {
        self.save_as_folders.push_back(answer);
    }

    pub fn queue_audio_files(&mut self, answer: Vec<PathBuf>) {
        self.audio_files.push_back(answer);
    }

    pub fn queue_import_midi(&mut self, answer: Option<PathBuf>) {
        self.import_midi.push_back(answer);
    }

    pub fn queue_import_dawproject(&mut self, answer: Option<PathBuf>) {
        self.import_dawproject.push_back(answer);
    }

    pub fn queue_export_wav(&mut self, answer: Option<PathBuf>) {
        self.export_wav.push_back(answer);
    }

    pub fn queue_export_midi(&mut self, answer: Option<PathBuf>) {
        self.export_midi.push_back(answer);
    }

    pub fn queue_export_dawproject(&mut self, answer: Option<PathBuf>) {
        self.export_dawproject.push_back(answer);
    }
}

impl V2FileDialogs for QueuedV2Dialogs {
    fn pick_new_project_folder(&mut self) -> Option<PathBuf> {
        self.new_folders.pop_front().flatten()
    }

    fn pick_open_project_folder(&mut self) -> Option<PathBuf> {
        self.open_folders.pop_front().flatten()
    }

    fn pick_save_as_folder(&mut self) -> Option<PathBuf> {
        self.save_as_folders.pop_front().flatten()
    }

    fn pick_import_audio_files(&mut self) -> Vec<PathBuf> {
        self.audio_files.pop_front().unwrap_or_default()
    }

    fn pick_import_midi_file(&mut self) -> Option<PathBuf> {
        self.import_midi.pop_front().flatten()
    }

    fn pick_import_dawproject_file(&mut self) -> Option<PathBuf> {
        self.import_dawproject.pop_front().flatten()
    }

    fn pick_export_wav_path(&mut self) -> Option<PathBuf> {
        self.export_wav.pop_front().flatten()
    }

    fn pick_export_midi_path(&mut self) -> Option<PathBuf> {
        self.export_midi.pop_front().flatten()
    }

    fn pick_export_dawproject_path(&mut self) -> Option<PathBuf> {
        self.export_dawproject.pop_front().flatten()
    }
}

/// Native OS file/folder picker for interactive desktop use (`V2App` spawns this on a background
/// thread with `wake()` so the winit event loop and audio polling never block).
#[derive(Debug, Default)]
pub struct NativeV2Dialogs;

#[cfg(target_os = "windows")]
mod win_picker {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn run_powershell_sta(script: &str) -> Vec<PathBuf> {
        let Ok(out) = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-STA",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect()
    }

    pub fn pick_folder(description: &str) -> Option<PathBuf> {
        let escaped = description.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{escaped}'; \
             $d.UseDescriptionForTitle = $true; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.WriteLine($d.SelectedPath) }}"
        );
        run_powershell_sta(&script).into_iter().next()
    }

    pub fn pick_open_files(title: &str, filter: &str, multi: bool) -> Vec<PathBuf> {
        let title_esc = title.replace('\'', "''");
        let filter_esc = filter.replace('\'', "''");
        let multi_flag = if multi { "$true" } else { "$false" };
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{title_esc}'; \
             $d.Filter = '{filter_esc}'; \
             $d.Multiselect = {multi_flag}; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ \
               foreach ($f in $d.FileNames) {{ [Console]::Out.WriteLine($f) }} \
             }}"
        );
        run_powershell_sta(&script)
    }

    pub fn pick_save_file(title: &str, filter: &str, default_ext: &str) -> Option<PathBuf> {
        let title_esc = title.replace('\'', "''");
        let filter_esc = filter.replace('\'', "''");
        let ext_esc = default_ext.replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.SaveFileDialog; \
             $d.Title = '{title_esc}'; \
             $d.Filter = '{filter_esc}'; \
             $d.DefaultExt = '{ext_esc}'; \
             $d.AddExtension = $true; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ [Console]::Out.WriteLine($d.FileName) }}"
        );
        run_powershell_sta(&script).into_iter().next()
    }
}

impl V2FileDialogs for NativeV2Dialogs {
    fn pick_new_project_folder(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_folder("选择新建工程的空文件夹");
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_open_project_folder(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_folder("选择要打开的 Purloom Studio 工程文件夹");
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_save_as_folder(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_folder("选择另存为工程文件夹");
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_import_audio_files(&mut self) -> Vec<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_open_files(
            "导入音频文件",
            "WAV Audio (*.wav)|*.wav|All Files (*.*)|*.*",
            true,
        );
        #[cfg(not(target_os = "windows"))]
        Vec::new()
    }

    fn pick_import_midi_file(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_open_files(
            "导入 MIDI / UMP 文件",
            "MIDI Files (*.mid;*.midi;*.ump)|*.mid;*.midi;*.ump|All Files (*.*)|*.*",
            false,
        )
        .into_iter()
        .next();
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_import_dawproject_file(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_open_files(
            "导入 DAWproject 文件",
            "DAWproject (*.dawproject)|*.dawproject|All Files (*.*)|*.*",
            false,
        )
        .into_iter()
        .next();
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_export_wav_path(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_save_file(
            "导出 WAV 音频",
            "WAV Audio (*.wav)|*.wav|All Files (*.*)|*.*",
            "wav",
        );
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_export_midi_path(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_save_file(
            "导出 MIDI 文件",
            "Standard MIDI (*.mid)|*.mid|MIDI 2.0 UMP (*.ump)|*.ump|All Files (*.*)|*.*",
            "mid",
        );
        #[cfg(not(target_os = "windows"))]
        None
    }

    fn pick_export_dawproject_path(&mut self) -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        return win_picker::pick_save_file(
            "导出 DAWproject",
            "DAWproject (*.dawproject)|*.dawproject|All Files (*.*)|*.*",
            "dawproject",
        );
        #[cfg(not(target_os = "windows"))]
        None
    }
}
