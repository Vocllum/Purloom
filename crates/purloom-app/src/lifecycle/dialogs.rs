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
    fn scripted_unsaved_choice(&self) -> Option<super::Choice> {
        None
    }
    fn pick_new_project_folder(&mut self) -> Option<PathBuf>;
    fn pick_open_project_folder(&mut self) -> Option<PathBuf>;
    fn pick_save_as_folder(&mut self) -> Option<PathBuf>;
    fn pick_plugin_folder(&mut self) -> Option<PathBuf> {
        None
    }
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
    plugin_folders: VecDeque<Option<PathBuf>>,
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

    pub fn queue_plugin_folder(&mut self, answer: Option<PathBuf>) {
        self.plugin_folders.push_back(answer);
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
    fn scripted_unsaved_choice(&self) -> Option<super::Choice> {
        Some(super::Choice::Discard)
    }
    fn pick_new_project_folder(&mut self) -> Option<PathBuf> {
        self.new_folders.pop_front().flatten()
    }

    fn pick_open_project_folder(&mut self) -> Option<PathBuf> {
        self.open_folders.pop_front().flatten()
    }

    fn pick_plugin_folder(&mut self) -> Option<PathBuf> {
        self.plugin_folders.pop_front().flatten()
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

    fn powershell_sta(script: &str) -> std::io::Result<std::process::Output> {
        Command::new("powershell.exe")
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
    }

    fn run_powershell_sta(script: &str) -> Vec<PathBuf> {
        let Ok(out) = powershell_sta(script) else {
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

    pub fn pick_plugin_folder() -> Result<Option<PathBuf>, String> {
        // Windows PowerShell otherwise encodes redirected output using the console code page.
        let out = powershell_sta(
            r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false, $true)
Add-Type -AssemblyName System.Windows.Forms
$d = New-Object System.Windows.Forms.FolderBrowserDialog
$d.Description = '选择 CLAP / VST3 插件文件夹'
$d.ShowNewFolderButton = $false
if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    [Console]::Out.Write($d.SelectedPath)
}
"#,
        )
        .map_err(|e| format!("无法启动插件文件夹选择器：{e}"))?;
        if !out.status.success() {
            return Err("无法打开插件文件夹选择器。".into());
        }
        super::decode_windows_plugin_folder(&out.stdout)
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

#[cfg(target_os = "linux")]
mod linux_picker {
    use super::PathBuf;
    use std::os::unix::ffi::OsStringExt;

    // GTK owns its event loop in a short-lived helper, never in the audio or winit thread.
    // File names are returned as NUL-delimited OS bytes (newlines are valid in Linux paths).
    const CHOOSE: &str = r#"import os, sys, gi
gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk, Gdk, Gio
Gtk.init()
if not Gdk.Display.get_default():
    sys.exit(2)
title, mode, *extensions = sys.argv[1:]
action = {"folder": Gtk.FileChooserAction.SELECT_FOLDER,
          "open": Gtk.FileChooserAction.OPEN,
          "many": Gtk.FileChooserAction.OPEN,
          "save": Gtk.FileChooserAction.SAVE}[mode]
accept = {"folder": "选择", "save": "导出"}.get(mode, "导入")
dialog = Gtk.FileChooserNative.new(title, None, action, accept, "取消")
dialog.set_current_folder(Gio.File.new_for_path(GLib.get_home_dir()))
if mode in ("folder", "save"):
    dialog.set_create_folders(True)
if mode == "many":
    dialog.set_select_multiple(True)
if extensions:
    allowed = Gtk.FileFilter()
    allowed.set_name(" / ".join("*." + ext for ext in extensions))
    for ext in extensions:
        allowed.add_suffix(ext)
    dialog.add_filter(allowed)
    dialog.set_filter(allowed)
if mode == "save":
    ext = extensions[0]
    dialog.set_current_name({"wav":"混音", "mid":"演奏", "dawproject":"编曲"}[ext] + "." + ext)
loop = GLib.MainLoop()
chosen = []
def response(dialog, result):
    global chosen
    try:
        if result != Gtk.ResponseType.ACCEPT:
            return
        chosen = None
        if mode == "many":
            model = dialog.get_files()
            files = [model.get_item(i) for i in range(model.get_n_items())]
        else:
            files = [dialog.get_file()]
        paths = [item.get_path() if item else None for item in files]
        if paths and all(paths):
            chosen = [os.fsencode(path) for path in paths]
    finally:
        loop.quit()
dialog.connect("response", response)
dialog.show()
loop.run()
dialog.destroy()
if chosen is None:
    sys.exit(3)
sys.stdout.buffer.write(b"\0".join(chosen))"#;

    pub(super) fn choose(
        title: &str,
        mode: &str,
        extensions: &[&str],
    ) -> Result<Vec<PathBuf>, String> {
        let output = std::process::Command::new("/usr/bin/python3")
            .args(["-I", "-c", CHOOSE, title, mode])
            .args(extensions)
            .output()
            .map_err(|e| format!("无法启动系统文件选择器：{e}"))?;
        if output.status.code() == Some(3) {
            return Err("请选择本地文件或文件夹".into());
        }
        if !output.status.success() {
            return Err("无法打开文件选择器，请检查桌面会话和 GTK 4 的 Python 绑定".into());
        }
        if output.stdout.is_empty() {
            return Ok(Vec::new());
        }
        let files: Vec<_> = output
            .stdout
            .split(|byte| *byte == 0)
            .map(|path| PathBuf::from(std::ffi::OsString::from_vec(path.to_vec())))
            .collect();
        if (mode != "many" && files.len() != 1)
            || files.iter().any(|path| {
                !path.is_absolute()
                    || match mode {
                        "folder" => !path.is_dir(),
                        "save" => !path.parent().is_some_and(|dir| dir.is_dir()),
                        _ => !path.is_file(),
                    }
            })
        {
            return Err("请选择有效的本地路径".into());
        }
        Ok(files)
    }

    pub(super) fn one(
        title: &str,
        mode: &str,
        extensions: &[&str],
    ) -> Result<Option<PathBuf>, String> {
        choose(title, mode, extensions).map(|mut paths| paths.pop())
    }
}

impl NativeV2Dialogs {
    fn project_folder(title: &str) -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_folder(title))
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one(title, "folder", &[])
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err(format!("此系统暂不支持：{title}"))
        }
    }

    pub(crate) fn plugin_folder() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            win_picker::pick_plugin_folder()
        }
        #[cfg(not(target_os = "windows"))]
        {
            Self::project_folder("选择 CLAP / VST3 插件文件夹（Ctrl+H 显示隐藏目录）")
        }
    }

    pub(crate) fn new_project_folder() -> Result<Option<PathBuf>, String> {
        Self::project_folder("选择新建工程的空文件夹")
    }

    pub(crate) fn open_project_folder() -> Result<Option<PathBuf>, String> {
        Self::project_folder("选择要打开的 Purloom Studio 工程文件夹")
    }

    pub(crate) fn save_as_folder() -> Result<Option<PathBuf>, String> {
        Self::project_folder("选择另存为工程文件夹")
    }

    pub(crate) fn import_audio_files() -> Result<Vec<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_open_files(
                "导入音频文件",
                "音频和中断的录音 (*.wav;*.partial)|*.wav;*.partial|All Files (*.*)|*.*",
                true,
            ))
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::choose(
                "导入音频或中断的录音（Ctrl+H 显示隐藏文件）",
                "many",
                &["wav", "partial"],
            )
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导入音频文件".into())
        }
    }

    pub(crate) fn import_midi_file() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_open_files(
                "导入 MIDI / UMP 文件",
                "MIDI Files (*.mid;*.midi;*.ump)|*.mid;*.midi;*.ump|All Files (*.*)|*.*",
                false,
            )
            .into_iter()
            .next())
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one("导入 MIDI / UMP 文件", "open", &["mid", "midi", "ump"])
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导入 MIDI / UMP 文件".into())
        }
    }

    pub(crate) fn import_dawproject_file() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_open_files(
                "导入 DAWproject 文件",
                "DAWproject (*.dawproject)|*.dawproject|All Files (*.*)|*.*",
                false,
            )
            .into_iter()
            .next())
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one("导入 DAWproject 文件", "open", &["dawproject"])
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导入 DAWproject 文件".into())
        }
    }

    pub(crate) fn export_wav_path() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_save_file(
                "导出 WAV 音频",
                "WAV Audio (*.wav)|*.wav|All Files (*.*)|*.*",
                "wav",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one("导出 WAV 音频（请使用新文件名）", "save", &["wav"])
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导出 WAV 音频".into())
        }
    }

    pub(crate) fn export_midi_path() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_save_file(
                "导出 MIDI 文件",
                "Standard MIDI (*.mid)|*.mid|MIDI 2.0 UMP (*.ump)|*.ump|All Files (*.*)|*.*",
                "mid",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one(
                "导出 MIDI 文件（请使用新文件名）",
                "save",
                &["mid", "midi", "ump"],
            )
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导出 MIDI 文件".into())
        }
    }

    pub(crate) fn export_dawproject_path() -> Result<Option<PathBuf>, String> {
        #[cfg(target_os = "windows")]
        {
            Ok(win_picker::pick_save_file(
                "导出 DAWproject",
                "DAWproject (*.dawproject)|*.dawproject|All Files (*.*)|*.*",
                "dawproject",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            linux_picker::one("导出 DAWproject（请使用新文件名）", "save", &["dawproject"])
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Err("此系统暂不支持导出 DAWproject".into())
        }
    }
}

impl V2FileDialogs for NativeV2Dialogs {
    fn pick_plugin_folder(&mut self) -> Option<PathBuf> {
        Self::plugin_folder().ok().flatten()
    }

    fn pick_new_project_folder(&mut self) -> Option<PathBuf> {
        Self::new_project_folder().ok().flatten()
    }

    fn pick_open_project_folder(&mut self) -> Option<PathBuf> {
        Self::open_project_folder().ok().flatten()
    }

    fn pick_save_as_folder(&mut self) -> Option<PathBuf> {
        Self::save_as_folder().ok().flatten()
    }

    fn pick_import_audio_files(&mut self) -> Vec<PathBuf> {
        Self::import_audio_files().unwrap_or_default()
    }

    fn pick_import_midi_file(&mut self) -> Option<PathBuf> {
        Self::import_midi_file().unwrap_or_default()
    }

    fn pick_import_dawproject_file(&mut self) -> Option<PathBuf> {
        Self::import_dawproject_file().unwrap_or_default()
    }

    fn pick_export_wav_path(&mut self) -> Option<PathBuf> {
        Self::export_wav_path().unwrap_or_default()
    }

    fn pick_export_midi_path(&mut self) -> Option<PathBuf> {
        Self::export_midi_path().unwrap_or_default()
    }

    fn pick_export_dawproject_path(&mut self) -> Option<PathBuf> {
        Self::export_dawproject_path().unwrap_or_default()
    }
}

#[cfg(any(target_os = "windows", test))]
fn decode_windows_plugin_folder(bytes: &[u8]) -> Result<Option<PathBuf>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let text = std::str::from_utf8(bytes)
        .ok()
        .filter(|path| !path.contains(['\0', '\r', '\n']))
        .ok_or("系统没有返回有效的插件文件夹路径。")?;
    Ok(Some(PathBuf::from(text)))
}

#[test]
fn plugin_folder_answers_are_separate_from_project_folders() {
    let mut dialogs = QueuedV2Dialogs::default();
    let plugins = PathBuf::from("CLAP 与 VST3");
    let song = PathBuf::from("Song");
    dialogs.queue_plugin_folder(None);
    dialogs.queue_open_folder(Some(song.clone()));
    dialogs.queue_plugin_folder(Some(plugins.clone()));
    let picker: &mut dyn V2FileDialogs = &mut dialogs;
    assert_eq!(picker.pick_plugin_folder(), None);
    assert_eq!(picker.pick_plugin_folder(), Some(plugins));
    assert_eq!(picker.pick_plugin_folder(), None);
    assert_eq!(picker.pick_open_project_folder(), Some(song));
}

#[test]
fn plugin_folder_picker_preserves_exact_unicode_or_rejects_broken_output() {
    let path = r"C:\音源库\CLAP 与 VST3";
    assert_eq!(
        decode_windows_plugin_folder(path.as_bytes()).unwrap(),
        Some(PathBuf::from(path))
    );
    assert_eq!(decode_windows_plugin_folder(b"").unwrap(), None);
    for bytes in [b"C:\\\xff".as_slice(), b"C:\\a\nD:\\b", b"C:\\a\0b"] {
        assert!(decode_windows_plugin_folder(bytes).is_err());
    }
}
