use std::path::PathBuf;

use purloom_gfx::Color;
use purloom_ui::theme::{
    AmbientBackdropMode, BackdropSpec, ClipPaletteBank, ControlStyle, LchAdjust, MaterialPolicy,
    Theme, ThemeOverrides, ThemePreset,
};
use purloom_ui::views::{
    DockNodeSnapshot as UiDockNodeSnapshot, DockSnapshot as UiDockSnapshot, DockTree, PaneId,
    PaneKind, PeekId, SplitSize, Tone,
};
use purloom_ui::{Axis, ToastKind, Ui};

use super::Workbench;
use crate::preferences::{
    AmbientBackdropModePreference, ControlStylePreference, DockAxisPreference, DockLayoutSnapshot,
    DockNodeSnapshot, DockSplitSizePreference, LchAdjustPreference, MaterialPolicyPreference,
    Preferences, PreviewVolumePreference, ThemePreferences, ThemePresetPreference,
};
use crate::studio::PreviewVolumeAction;

const INTERFACE_NOTICE: &str = "Some interface settings were not understood. Using defaults.";
const VOLUME_SAVE_DELAY: f64 = 0.5;

pub(super) struct PreferenceState {
    path: Option<PathBuf>,
    preferences: Preferences,
    active_theme: Theme,
    clip_bank: ClipPaletteBank,
    notices: Vec<String>,
    edited: bool,
    unsaved: bool,
    volume_changed: Option<f64>,
    failure: Option<String>,
    #[cfg(test)]
    saves: usize,
}

impl Default for PreferenceState {
    fn default() -> Self {
        Self {
            path: None,
            preferences: Preferences::default(),
            active_theme: Theme::day(),
            clip_bank: ClipPaletteBank::Primary8,
            notices: Vec::new(),
            edited: false,
            unsaved: false,
            volume_changed: None,
            failure: None,
            #[cfg(test)]
            saves: 0,
        }
    }
}

pub(super) fn preset_to_ui(preset: ThemePresetPreference) -> ThemePreset {
    match preset {
        ThemePresetPreference::Day => ThemePreset::Day,
        ThemePresetPreference::Night => ThemePreset::Night,
        ThemePresetPreference::Meadow => ThemePreset::Meadow,
        ThemePresetPreference::Tide => ThemePreset::Tide,
    }
}

pub(super) fn preset_from_ui(preset: ThemePreset) -> ThemePresetPreference {
    match preset {
        ThemePreset::Day => ThemePresetPreference::Day,
        ThemePreset::Night => ThemePresetPreference::Night,
        ThemePreset::Meadow => ThemePresetPreference::Meadow,
        ThemePreset::Tide => ThemePresetPreference::Tide,
    }
}

pub(super) fn control_style_to_ui(style: ControlStylePreference) -> ControlStyle {
    match style {
        ControlStylePreference::Paper => ControlStyle::Paper,
        ControlStylePreference::Moonlit => ControlStyle::Moonlit,
        ControlStylePreference::Meadow => ControlStyle::Meadow,
        ControlStylePreference::Tide => ControlStyle::Tide,
    }
}

pub(super) fn control_style_from_ui(style: ControlStyle) -> ControlStylePreference {
    match style {
        ControlStyle::Paper => ControlStylePreference::Paper,
        ControlStyle::Moonlit => ControlStylePreference::Moonlit,
        ControlStyle::Meadow => ControlStylePreference::Meadow,
        ControlStyle::Tide => ControlStylePreference::Tide,
    }
}

pub(super) fn ambient_mode_to_ui(
    mode: AmbientBackdropModePreference,
    preset: ThemePreset,
) -> AmbientBackdropMode {
    match mode {
        AmbientBackdropModePreference::Auto => BackdropSpec::for_preset(preset).mode,
        AmbientBackdropModePreference::Off => AmbientBackdropMode::Off,
        AmbientBackdropModePreference::Static => AmbientBackdropMode::Static,
        AmbientBackdropModePreference::Calm => AmbientBackdropMode::Calm,
    }
}

pub(super) fn ambient_mode_from_ui(mode: AmbientBackdropMode) -> AmbientBackdropModePreference {
    match mode {
        AmbientBackdropMode::Off => AmbientBackdropModePreference::Off,
        AmbientBackdropMode::Static => AmbientBackdropModePreference::Static,
        AmbientBackdropMode::Calm => AmbientBackdropModePreference::Calm,
    }
}

fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color::rgb(r, g, b).with_alpha(f32::from(a) / 255.0))
        }
        _ => None,
    }
}

fn overrides_from_preferences(prefs: &ThemePreferences) -> Option<ThemeOverrides> {
    if prefs.token_overrides.is_empty() {
        return None;
    }
    let mut overrides = ThemeOverrides::default();
    let mut any = false;
    for (key, value) in &prefs.token_overrides {
        let Some(color) = parse_hex_color(value) else {
            continue;
        };
        let slot = match key.as_str() {
            "control/fill" | "control_fill" => Some(&mut overrides.control_fill),
            "control/fill_hover" | "control_fill_hover" => Some(&mut overrides.control_fill_hover),
            "control/fill_on" | "control_fill_on" => Some(&mut overrides.control_fill_on),
            "control/ink" | "control_ink" => Some(&mut overrides.control_ink),
            "control/border" | "control_border" => Some(&mut overrides.control_border),
            "footer/bg" | "footer_bg" => Some(&mut overrides.footer_bg),
            "footer/text" | "footer_text" => Some(&mut overrides.footer_text),
            "footer/hint" | "footer_hint" => Some(&mut overrides.footer_hint),
            "footer/divider" | "footer_divider" => Some(&mut overrides.footer_divider),
            "meter/low" | "meter_low" => Some(&mut overrides.meter_low),
            "meter/mid" | "meter_mid" => Some(&mut overrides.meter_mid),
            "meter/high" | "meter_high" => Some(&mut overrides.meter_high),
            "meter/clip" | "meter_clip" => Some(&mut overrides.meter_clip),
            _ => None,
        };
        if let Some(target) = slot {
            *target = Some(color);
            any = true;
        }
    }
    any.then_some(overrides)
}

/// Converts persisted `ThemePreferences` into a runtime `Theme`.
///
/// Default preferences (`Day`, `Paper`, identity LCH, opaque material, radius_scale 1.0,
/// no overrides) return `Theme::day()` directly to preserve bit-for-bit golden stability.
pub(super) fn theme_from_preferences(
    prefs: &ThemePreferences,
    clip_bank: ClipPaletteBank,
) -> Theme {
    let default_theme = ThemePreferences::default();
    if prefs == &default_theme && clip_bank == ClipPaletteBank::Primary8 {
        return Theme::day();
    }
    let preset = preset_to_ui(prefs.preset);
    let mut theme =
        Theme::from_preset(preset).with_control_style(control_style_to_ui(prefs.control_style));
    let ambient = ambient_mode_to_ui(prefs.ambient_backdrop, preset);
    if theme.backdrop.mode != ambient {
        theme = theme.with_ambient_mode(ambient);
    }
    let lch = LchAdjust {
        lightness_delta: prefs.lch_adjust.lightness_delta,
        chroma_scale: prefs.lch_adjust.chroma_scale,
        hue_shift_deg: prefs.lch_adjust.hue_shift_deg,
    };
    if !lch.is_identity() {
        theme = theme.with_lch(lch);
    }
    let material = MaterialPolicy {
        allow_glass_blur: prefs.material_policy.allow_glass_blur,
        blur_radius: prefs.material_policy.blur_radius,
        paper_grain: prefs.material_policy.paper_grain,
        radius_scale: prefs.radius_scale,
    };
    if material != MaterialPolicy::opaque() {
        theme = theme.with_material(material);
    }
    if let Some(overrides) = overrides_from_preferences(prefs) {
        theme = theme.with_overrides(&overrides);
    }
    if clip_bank != ClipPaletteBank::Primary8 {
        theme = theme.with_clip_bank(clip_bank);
    }
    theme
}

fn pane_to_token(pane: PaneId) -> String {
    let base = match pane.kind {
        PaneKind::Inspector => "inspector".to_owned(),
        PaneKind::Library => "library".to_owned(),
        PaneKind::Assistant => "assistant".to_owned(),
        PaneKind::Detail => "detail".to_owned(),
        PaneKind::LauncherDetached => "launcher_detached".to_owned(),
        PaneKind::MixerDock => "mixer_dock".to_owned(),
        PaneKind::Peek(id) => format!("peek:{}", id.0),
        PaneKind::Extension(id) => format!("ext:{id}"),
    };
    if pane.instance == 0 {
        base
    } else {
        format!("{base}#{}", pane.instance)
    }
}

fn pane_from_token(token: &str) -> Option<PaneId> {
    let (base, instance) = match token.split_once('#') {
        Some((head, tail)) => (head, tail.parse::<u16>().ok()?),
        None => (token, 0),
    };
    let kind = match base {
        "inspector" => PaneKind::Inspector,
        "library" | "browser" => PaneKind::Library,
        "assistant" => PaneKind::Assistant,
        "detail" => PaneKind::Detail,
        "launcher_detached" | "launcher" => PaneKind::LauncherDetached,
        "mixer_dock" | "mixer" => PaneKind::MixerDock,
        other => {
            if let Some(id) = other.strip_prefix("peek:") {
                PaneKind::Peek(PeekId(id.parse::<u64>().ok()?))
            } else if let Some(id) = other.strip_prefix("ext:") {
                PaneKind::Extension(id.parse::<u32>().ok()?)
            } else {
                return None;
            }
        }
    };
    Some(PaneId::with_instance(kind, instance))
}

fn dock_node_to_pref(node: &UiDockNodeSnapshot) -> DockNodeSnapshot {
    match node {
        UiDockNodeSnapshot::Center { id } => DockNodeSnapshot::Center { id: *id },
        UiDockNodeSnapshot::Leaf {
            id,
            tabs,
            active,
            min,
            collapsed,
        } => DockNodeSnapshot::Leaf {
            id: *id,
            tabs: tabs.iter().copied().map(pane_to_token).collect(),
            active: *active,
            min_width: min.0,
            min_height: min.1,
            collapsed: *collapsed,
        },
        UiDockNodeSnapshot::Split {
            id,
            axis,
            size,
            first,
            second,
            ..
        } => DockNodeSnapshot::Split {
            id: *id,
            axis: match axis {
                Axis::Horizontal => DockAxisPreference::Horizontal,
                Axis::Vertical => DockAxisPreference::Vertical,
            },
            size: match *size {
                SplitSize::FixedFirst(px) => DockSplitSizePreference::FixedFirst(px),
                SplitSize::FixedSecond(px) => DockSplitSizePreference::FixedSecond(px),
                SplitSize::Ratio(ratio) => DockSplitSizePreference::Ratio(ratio),
            },
            first: Box::new(dock_node_to_pref(first)),
            second: Box::new(dock_node_to_pref(second)),
        },
    }
}

fn dock_node_from_pref(node: &DockNodeSnapshot) -> Option<UiDockNodeSnapshot> {
    match node {
        DockNodeSnapshot::Center { id } => Some(UiDockNodeSnapshot::Center { id: *id }),
        DockNodeSnapshot::Leaf {
            id,
            tabs,
            active,
            min_width,
            min_height,
            collapsed,
        } => {
            let parsed_tabs: Vec<PaneId> = tabs.iter().filter_map(|t| pane_from_token(t)).collect();
            if parsed_tabs.is_empty() {
                return None;
            }
            Some(UiDockNodeSnapshot::Leaf {
                id: *id,
                active: (*active).min(parsed_tabs.len() - 1),
                tabs: parsed_tabs,
                min: (*min_width, *min_height),
                collapsed: *collapsed,
            })
        }
        DockNodeSnapshot::Split {
            id,
            axis,
            size,
            first,
            second,
        } => Some(UiDockNodeSnapshot::Split {
            id: *id,
            axis: match axis {
                DockAxisPreference::Horizontal => Axis::Horizontal,
                DockAxisPreference::Vertical => Axis::Vertical,
            },
            size: match *size {
                DockSplitSizePreference::FixedFirst(px) => SplitSize::FixedFirst(px),
                DockSplitSizePreference::FixedSecond(px) => SplitSize::FixedSecond(px),
                DockSplitSizePreference::Ratio(ratio) => SplitSize::Ratio(ratio),
            },
            min_ratio: 0.15,
            max_ratio: 0.85,
            first: Box::new(dock_node_from_pref(first)?),
            second: Box::new(dock_node_from_pref(second)?),
        }),
    }
}

pub(super) fn dock_tree_to_snapshot(tree: &DockTree) -> DockLayoutSnapshot {
    let snap = tree.snapshot();
    DockLayoutSnapshot {
        version: snap.version,
        root: Some(dock_node_to_pref(&snap.root)),
    }
}

pub(super) fn dock_tree_from_snapshot(snapshot: &DockLayoutSnapshot) -> Option<DockTree> {
    let root = dock_node_from_pref(snapshot.root.as_ref()?)?;
    DockTree::restore(&UiDockSnapshot {
        version: snapshot.version,
        root,
    })
    .ok()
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
        self.studio.set_dag_workers(loaded.dag_workers());
        if loaded.notes_tools_hidden().is_err() || loaded.top_bar_pins().is_err() {
            notices.push(INTERFACE_NOTICE.to_owned());
        }
        let active_theme = theme_from_preferences(&loaded.theme, ClipPaletteBank::Primary8);
        self.nav.shell_nav.edit_layout = loaded.dock.edit_layout;
        if let Some(tree) = loaded
            .dock
            .layout
            .as_ref()
            .and_then(dock_tree_from_snapshot)
        {
            self.nav.shell_nav.dock = tree;
            self.sync_flags_from_dock();
        }
        self.prefs = PreferenceState {
            path,
            preferences: loaded,
            active_theme,
            clip_bank: ClipPaletteBank::Primary8,
            notices,
            ..PreferenceState::default()
        };
        self.frame_state.touched += 1;
    }

    pub fn theme(&self) -> &Theme {
        &self.prefs.active_theme
    }

    pub fn theme_preferences(&self) -> &ThemePreferences {
        &self.prefs.preferences.theme
    }

    pub fn preferences_snapshot(&self) -> &Preferences {
        &self.prefs.preferences
    }

    pub fn set_theme_preset(&mut self, preset: ThemePreset) {
        let style = control_style_from_ui(preset.default_control_style());
        let preset_pref = preset_from_ui(preset);
        self.edit_preferences(|preferences| {
            preferences.theme.preset = preset_pref;
            preferences.theme.control_style = style;
        });
        self.frame_state.touched += 1;
    }

    pub fn set_theme_preferences(&mut self, theme: ThemePreferences) {
        self.edit_preferences(|preferences| {
            preferences.set_theme(theme);
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn set_theme_control_style(&mut self, style: ControlStyle) {
        let pref = control_style_from_ui(style);
        self.edit_preferences(|preferences| {
            preferences.theme.control_style = pref;
        });
        self.frame_state.touched += 1;
    }

    pub fn set_theme_ambient_backdrop(&mut self, mode: AmbientBackdropMode) {
        let pref = ambient_mode_from_ui(mode);
        self.edit_preferences(|preferences| {
            preferences.theme.ambient_backdrop = pref;
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn set_theme_lch(&mut self, lch: LchAdjust) {
        let clamped = lch.clamped();
        self.edit_preferences(|preferences| {
            preferences.theme.lch_adjust = LchAdjustPreference {
                lightness_delta: clamped.lightness_delta,
                chroma_scale: clamped.chroma_scale,
                hue_shift_deg: clamped.hue_shift_deg,
            };
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn set_theme_material(&mut self, material: MaterialPolicy) {
        let clamped = material.clamped();
        self.edit_preferences(|preferences| {
            preferences.theme.radius_scale = clamped.radius_scale;
            preferences.theme.material_policy = MaterialPolicyPreference {
                allow_glass_blur: clamped.allow_glass_blur,
                blur_radius: clamped.blur_radius,
                paper_grain: clamped.paper_grain,
            };
        });
        self.frame_state.touched += 1;
    }

    pub(super) fn set_clip_bank(&mut self, bank: ClipPaletteBank) {
        if self.prefs.clip_bank != bank {
            self.prefs.clip_bank = bank;
            self.prefs.active_theme =
                theme_from_preferences(&self.prefs.preferences.theme, self.prefs.clip_bank);
            self.frame_state.touched += 1;
        }
    }

    pub(crate) fn sync_ui_theme(&self, ui: &mut Ui) {
        ui.set_theme(self.prefs.active_theme.clone());
    }

    pub(super) fn preferences(&self) -> &Preferences {
        &self.prefs.preferences
    }

    pub(super) fn edit_preferences(&mut self, edit: impl FnOnce(&mut Preferences)) {
        let before = self.prefs.preferences.clone();
        edit(&mut self.prefs.preferences);
        if self.prefs.preferences != before {
            if self.prefs.preferences.theme != before.theme {
                self.prefs.active_theme =
                    theme_from_preferences(&self.prefs.preferences.theme, self.prefs.clip_bank);
            }
            self.prefs.edited = true;
            self.prefs.unsaved = true;
        }
    }

    pub(super) fn persist_dock_preferences(&mut self) {
        let edit_layout = self.nav.shell_nav.edit_layout;
        let snapshot = dock_tree_to_snapshot(&self.nav.shell_nav.dock);
        self.edit_preferences(|preferences| {
            preferences.dock.edit_layout = edit_layout;
            preferences.dock.layout = Some(snapshot);
        });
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
            self.prefs.volume_changed = Some(self.frame_state.now);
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
        self.feedback
            .toast(&text, ToastKind::Error, self.frame_state.now);
        self.feedback
            .note(text, Tone::Warning, self.frame_state.now);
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

    #[cfg(unix)]
    const SAVE_FAILED: &str = "Preferences not saved. Make the shortcuts folder writable.";
    const INTERFACE: &str = "Some interface settings were not understood. Using defaults.";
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

    #[test]
    fn ambient_backdrop_auto_follows_preset_and_explicit_override_persists() {
        let scratch = Scratch::new("ambient-backdrop");
        let path = scratch.preferences();
        let mut rig = Rig::new(Some(path.clone()), Preferences::default(), Vec::new());

        assert_eq!(
            rig.workbench.theme().backdrop.mode,
            AmbientBackdropMode::Static
        );

        rig.workbench.set_theme_preset(ThemePreset::Tide);
        assert_eq!(
            rig.workbench.theme().backdrop.mode,
            AmbientBackdropMode::Calm
        );

        rig.workbench
            .set_theme_ambient_backdrop(AmbientBackdropMode::Off);
        assert_eq!(
            rig.workbench.theme().backdrop.mode,
            AmbientBackdropMode::Off
        );
        rig.frame(1.0);

        let (reloaded, notices) = Preferences::load(&path);
        assert!(notices.is_empty());
        assert_eq!(
            reloaded.theme.ambient_backdrop,
            AmbientBackdropModePreference::Off
        );
        let theme = theme_from_preferences(&reloaded.theme, ClipPaletteBank::Primary8);
        assert_eq!(theme.preset, ThemePreset::Tide);
        assert_eq!(theme.backdrop.mode, AmbientBackdropMode::Off);
    }
}
