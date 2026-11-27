use std::path::PathBuf;

use purloom_ui::views::Tone;
use purloom_ui::ToastKind;

use super::Workbench;
use crate::preferences::{Preferences, PreviewVolumePreference};
use crate::studio::PreviewVolumeAction;

const INTERFACE_NOTICE: &str =
    "Some interface settings were not understood. Using defaults for them.";
const VOLUME_SAVE_DELAY: f64 = 0.5;

#[derive(Default)]
pub(super) struct PreferenceState {
    path: Option<PathBuf>,
    preferences: Preferences,
    notices: Vec<String>,
    edited: bool,
    unsaved: bool,
    volume_changed: Option<f64>,
    failure: Option<String>,
    #[cfg(test)]
    saves: usize,
}

impl Workbench {
    pub fn set_preferences(
        &mut self,
        path: Option<PathBuf>,
        loaded: Preferences,
        mut notices: Vec<String>,
    ) {
        let volume = match loaded.preview_volume {
            PreviewVolumePreference::Db(db) => db,
            PreviewVolumePreference::Off => f32::NEG_INFINITY,
        };
        self.studio
            .adjust_preview_volume(PreviewVolumeAction::SetDb(volume));
        if loaded.notes_tools_hidden().is_err() || loaded.top_bar_pins().is_err() {
            notices.push(INTERFACE_NOTICE.to_owned());
        }
        self.prefs = PreferenceState {
            path,
            preferences: loaded,
            notices,
            ..PreferenceState::default()
        };
    }

    #[allow(dead_code)]
    pub(super) fn preferences(&self) -> &Preferences {
        &self.prefs.preferences
    }

    #[allow(dead_code)]
    pub(super) fn edit_preferences(&mut self, edit: impl FnOnce(&mut Preferences)) {
        let before = self.prefs.preferences.clone();
        edit(&mut self.prefs.preferences);
        if self.prefs.preferences != before {
            self.prefs.edited = true;
            self.prefs.unsaved = true;
        }
    }

    pub(super) fn show_preference_notices(&mut self) {
        for text in std::mem::take(&mut self.prefs.notices) {
            self.warn(text);
        }
    }

    pub(super) fn sync_preferences(&mut self) {
        self.track_preview_volume();
        if self.prefs.edited {
            self.save_preferences();
        }
    }

    pub(super) fn save_due_preferences(&mut self, now: f64) {
        let volume_due = self
            .prefs
            .volume_changed
            .is_some_and(|changed| now - changed >= VOLUME_SAVE_DELAY);
        if volume_due || self.prefs.edited {
            self.save_preferences();
        }
    }

    pub(super) fn preference_deadline(&self) -> Option<f64> {
        self.prefs
            .volume_changed
            .map(|changed| changed + VOLUME_SAVE_DELAY)
    }

    pub(super) fn flush_preferences(&mut self) {
        self.track_preview_volume();
        if self.prefs.unsaved {
            self.save_preferences();
        }
    }

    fn track_preview_volume(&mut self) {
        let db = self.studio.preview_volume().db();
        let volume = if db == f32::NEG_INFINITY {
            PreviewVolumePreference::Off
        } else {
            PreviewVolumePreference::Db(db)
        };
        if volume == self.prefs.preferences.preview_volume {
            return;
        }
        self.prefs.preferences.preview_volume = volume;
        if self.prefs.path.is_some() {
            self.prefs.volume_changed = Some(self.now);
            self.prefs.unsaved = true;
        }
    }

    fn save_preferences(&mut self) {
        self.prefs.edited = false;
        self.prefs.volume_changed = None;
        let Some(path) = self.prefs.path.as_deref() else {
            self.prefs.unsaved = false;
            return;
        };
        #[cfg(test)]
        {
            self.prefs.saves += 1;
        }
        match self.prefs.preferences.save(path) {
            Ok(()) => {
                self.prefs.unsaved = false;
                self.prefs.failure = None;
            }
            Err(text) => {
                if self.prefs.failure.as_ref() != Some(&text) {
                    self.warn(text.clone());
                    self.prefs.failure = Some(text);
                }
            }
        }
    }

    fn warn(&mut self, text: String) {
        self.feedback.toast(&text, ToastKind::Error, self.now);
        self.feedback.note(text, Tone::Warning, self.now);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use purloom_gfx::Rect;
    use purloom_ui::views::Tone;
    use purloom_ui::{TextSystem, Ui};

    use super::*;
    use crate::studio::Services;

    const SAVE_FAILED: &str = "Could not save preferences. Check that the folder with your shortcuts file can be written to.";
    const INTERFACE: &str = "Some interface settings were not understood. Using defaults for them.";
    const VOLUME: &str = "Preview volume setting is invalid. Using the default.";

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("purloom-prefs-unit-{}-{number}-{tag}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        fn directory(&self) -> PathBuf {
            self.0.join("config")
        }

        fn preferences(&self) -> PathBuf {
            self.directory().join("preferences.json")
        }

        fn write(&self, source: &str) -> PathBuf {
            fs::create_dir_all(self.directory()).unwrap();
            fs::write(self.preferences(), source).unwrap();
            self.preferences()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Rig {
        workbench: Workbench,
        ui: Ui,
    }

    impl Rig {
        fn new(path: Option<PathBuf>, loaded: Preferences, notices: Vec<String>) -> Self {
            let mut workbench = Workbench::blank(Services::headless());
            workbench.set_preferences(path, loaded, notices);
            Self {
                workbench,
                ui: Ui::new(TextSystem::bundled()),
            }
        }

        fn loaded(path: &Path) -> Self {
            let (loaded, notices) = Preferences::load(path);
            Self::new(Some(path.to_owned()), loaded, notices)
        }

        fn frame(&mut self, now: f64) {
            self.ui.begin_frame(1_280, 720, now, &[]);
            let area = Rect::new(0.0, 0.0, 1_280.0, 720.0);
            self.workbench.frame(&mut self.ui, area, &[]);
            let _ = self.ui.end_frame();
        }

        fn pins(&mut self, list: &[&str]) {
            let list = ids(list);
            self.workbench
                .edit_preferences(|preferences| preferences.set_top_bar_pins(Some(&list)));
        }

        fn saves(&self) -> usize {
            self.workbench.prefs.saves
        }

        fn toasts(&self) -> usize {
            self.workbench.toast_count()
        }

        fn note(&self, now: f64) -> Option<(String, Tone)> {
            let note = self.workbench.feedback.current_note(now);
            note.map(|(text, tone)| (text.to_owned(), tone))
        }
    }

    #[test]
    fn two_edits_in_one_frame_write_once_when_the_frame_ends() {
        let scratch = Scratch::new("coalesce");
        let path = scratch.preferences();
        let mut rig = Rig::new(Some(path.clone()), Preferences::default(), Vec::new());
        rig.frame(1.0);
        assert!(!scratch.directory().exists());

        rig.pins(&["undo"]);
        rig.workbench.edit_preferences(|preferences| {
            preferences.set_notes_tools_hidden(&ids(&["notes_tool_draw"]));
        });
        assert_eq!(rig.saves(), 0);
        assert!(!scratch.directory().exists());
        rig.frame(2.0);
        assert_eq!(rig.saves(), 1);
        let (saved, notices) = Preferences::load(&path);
        assert!(notices.is_empty());
        assert_eq!(saved.top_bar_pins(), Ok(Some(ids(&["undo"]))));
        assert_eq!(saved.notes_tools_hidden(), Ok(ids(&["notes_tool_draw"])));
        rig.frame(3.0);
        assert_eq!(rig.saves(), 1);
    }

    #[test]
    fn an_edit_that_changes_nothing_writes_nothing() {
        let scratch = Scratch::new("no-change");
        let mut rig = Rig::new(
            Some(scratch.preferences()),
            Preferences::default(),
            Vec::new(),
        );
        rig.workbench
            .edit_preferences(|preferences| preferences.set_top_bar_pins(None));
        rig.workbench
            .edit_preferences(|preferences| preferences.set_notes_tools_hidden(&[]));
        rig.frame(1.0);
        assert_eq!(rig.saves(), 0);
        assert!(!scratch.directory().exists());

        rig.pins(&["undo"]);
        rig.frame(2.0);
        rig.pins(&["undo"]);
        rig.frame(3.0);
        assert_eq!(rig.saves(), 1);
    }

    #[test]
    fn without_a_path_edits_stay_in_memory() {
        let mut rig = Rig::new(None, Preferences::default(), Vec::new());
        rig.pins(&["undo", "redo"]);
        rig.frame(1.0);
        rig.frame(2.0);
        assert_eq!(rig.saves(), 0);
        assert_eq!(
            rig.workbench.preferences().top_bar_pins(),
            Ok(Some(ids(&["undo", "redo"])))
        );
    }

    #[test]
    fn an_edit_writes_the_whole_loaded_document_with_its_unknown_members() {
        let scratch = Scratch::new("whole");
        let path = scratch.write(
            r#"{"version":1,"theme":{"accent": "a"},"preview_volume":{"db":-10.0,"off":false,"meter":[true]},"ui_locations":{"future":{"k": 1.50},"top_bar":{"pinned":["undo"],"layout":{"gap": 1.50}},"piano_toolbar":{"hidden":[],"order":[3, 2,1]}}}"#,
        );
        let mut rig = Rig::loaded(&path);
        rig.pins(&["redo", "undo"]);
        rig.frame(1.0);
        let saved = fs::read_to_string(&path).unwrap();
        for kept in [
            r#""theme":{"accent": "a"}"#,
            r#""meter":[true]"#,
            r#""future":{"k": 1.50}"#,
            r#""db":-10.0"#,
            r#""layout":{"gap": 1.50}"#,
            r#""order":[3, 2,1]"#,
            r#""pinned":["redo","undo"]"#,
        ] {
            assert!(saved.contains(kept), "{kept} in {saved}");
        }
    }

    #[test]
    fn startup_notices_show_on_the_first_frame_and_only_once() {
        let notice = "Preferences are invalid. Using defaults.";
        let mut rig = Rig::new(None, Preferences::default(), vec![notice.to_owned()]);
        assert_eq!(rig.toasts(), 0);
        rig.frame(1.0);
        assert_eq!(rig.toasts(), 1);
        assert_eq!(rig.note(1.0), Some((notice.to_owned(), Tone::Warning)));
        rig.frame(1.1);
        rig.frame(1.2);
        assert_eq!(rig.toasts(), 1);
    }

    #[test]
    fn one_notice_covers_every_interface_setting_that_was_not_understood() {
        let scratch = Scratch::new("interface");
        for (source, toasts) in [
            (r#"{"version":1,"ui_locations":{"top_bar":5}}"#, 1),
            (
                r#"{"version":1,"ui_locations":{"piano_toolbar":{"hidden":[1]}}}"#,
                1,
            ),
            (
                r#"{"version":1,"ui_locations":{"top_bar":[],"piano_toolbar":"x"}}"#,
                1,
            ),
            (
                r#"{"version":1,"ui_locations":{"top_bar":{"pinned":[]},"piano_toolbar":{"hidden":[]}}}"#,
                0,
            ),
        ] {
            let path = scratch.write(source);
            let mut rig = Rig::loaded(&path);
            rig.frame(1.0);
            assert_eq!(rig.toasts(), toasts, "{source}");
            assert_eq!(
                rig.note(1.0).map(|(text, _)| text),
                (toasts > 0).then(|| INTERFACE.to_owned()),
                "{source}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }

        let path = scratch
            .write(r#"{"version":1,"preview_volume":{"db":-99.0},"ui_locations":{"top_bar":5}}"#);
        let mut rig = Rig::loaded(&path);
        rig.frame(1.0);
        assert_eq!(rig.toasts(), 2);
        assert_eq!(rig.note(1.0), Some((INTERFACE.to_owned(), Tone::Warning)));
        assert_ne!(VOLUME, INTERFACE);
    }

    #[cfg(unix)]
    struct ReadOnly {
        directory: PathBuf,
        before: fs::Permissions,
    }

    #[cfg(unix)]
    impl ReadOnly {
        fn lock(directory: &Path) -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;

            let before = fs::metadata(directory).unwrap().permissions();
            fs::set_permissions(directory, fs::Permissions::from_mode(0o555)).unwrap();
            let guard = Self {
                directory: directory.to_owned(),
                before,
            };
            fs::File::create(directory.join("probe"))
                .is_err()
                .then_some(guard)
        }
    }

    #[cfg(unix)]
    impl Drop for ReadOnly {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.directory, self.before.clone());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_warns_once_per_streak_and_waits_for_the_next_edit() {
        let scratch = Scratch::new("failure");
        fs::create_dir_all(scratch.directory()).unwrap();
        let path = scratch.preferences();
        let mut rig = Rig::new(Some(path.clone()), Preferences::default(), Vec::new());
        rig.frame(1.0);
        let Some(locked) = ReadOnly::lock(&scratch.directory()) else {
            return;
        };
        rig.pins(&["a"]);
        rig.frame(2.0);
        assert_eq!(rig.saves(), 1);
        assert_eq!(rig.note(2.0), Some((SAVE_FAILED.to_owned(), Tone::Warning)));
        assert_eq!(rig.toasts(), 1);
        rig.frame(3.0);
        rig.frame(4.0);
        assert_eq!(rig.saves(), 1);

        rig.frame(60.0);
        assert_eq!(rig.toasts(), 0);
        assert_eq!(rig.note(60.0), None);
        rig.pins(&["a", "b"]);
        rig.frame(61.0);
        assert_eq!(rig.saves(), 2);
        assert_eq!(rig.toasts(), 0);
        assert_eq!(rig.note(61.0), None);

        drop(locked);
        rig.pins(&["a", "b", "c"]);
        rig.frame(62.0);
        assert_eq!(rig.saves(), 3);
        assert_eq!(rig.toasts(), 0);
        assert_eq!(rig.note(62.0), None);
        assert_eq!(
            Preferences::load(&path).0.top_bar_pins(),
            Ok(Some(ids(&["a", "b", "c"])))
        );

        let locked = ReadOnly::lock(&scratch.directory()).unwrap();
        rig.pins(&["z"]);
        rig.frame(63.0);
        assert_eq!(rig.toasts(), 1);
        assert_eq!(
            rig.note(63.0),
            Some((SAVE_FAILED.to_owned(), Tone::Warning))
        );
        drop(locked);
    }
}
