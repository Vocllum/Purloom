use purloom_gfx::{Command, Rect};

use super::extensions::{ExtensionsAction, ExtensionsPanelState, ExtensionsSettingsView};
use crate::backdrop::draw_shell_backdrop;
use crate::icons::draw_icon;
use crate::layout::{inset, row, split_bottom, split_left, split_right, split_top, Size};
use crate::paint::tactile_pill;
use crate::theme::{
    AmbientBackdropMode, ClipPaletteBank, ControlCraft, ControlStyle, LchAdjust, MaterialPolicy,
    Theme, ThemeManifest, ThemePreset, CONTROL_COMPACT, CONTROL_PRIMARY, CONTROL_STANDARD,
    MODAL_TITLE_HEIGHT, PREFERENCES_HEIGHT, PREFERENCES_WIDTH, RADIUS_CONTROL, RADIUS_PILL,
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_10, TEXT_11, TEXT_12,
};
use crate::{
    ActionRef, Align, Backdrop, Badge, BadgeKind, ButtonKind, Icon, Material, Scroll, Slider,
    TextField, Ui, WidgetId,
};

const SIDEBAR_WIDTH: f32 = 196.0;
const SIDEBAR_COLLAPSE_WIDTH: f32 = 820.0;
const FOOTER_HEIGHT: f32 = 48.0;

const CLOSE_BTN: u64 = 1;
const DONE_BTN: u64 = 2;
const NAV_BASE: u64 = 10;
const NAV_SEGMENTED: u64 = 20;

const GEN_AUTOSAVE: u64 = 100;
const GEN_WELCOME: u64 = 101;
const GEN_EDIT_LAYOUT: u64 = 102;
const GEN_DEFAULT_FADES: u64 = 103;
const GEN_SCROLL: u64 = 104;

const AUD_RATE_BASE: u64 = 200;
const AUD_BUF_BASE: u64 = 210;
const AUD_PREVIEW_VOL: u64 = 220;
const AUD_PREVIEW_MUTE: u64 = 221;
const AUD_SCROLL: u64 = 222;
const AUD_DAG_WORKERS: u64 = 223;
const AUD_MIDI_BASE: u64 = 240;
const DAG_WORKER_CHOICES: [usize; 4] = [1, 2, 4, 8];

const KEY_SEARCH: u64 = 300;
const KEY_SCOPE: u64 = 301;
const KEY_RESET_ALL: u64 = 302;
const KEY_LIST: u64 = 303;
const KEY_ROW_BASE: u64 = 3000;

const THM_SUBTAB: u64 = 400;
const THM_PRESET_BASE: u64 = 410;
const THM_STYLE: u64 = 420;
const THM_LCH_L: u64 = 421;
const THM_LCH_C: u64 = 422;
const THM_LCH_H: u64 = 423;
const THM_LCH_RESET: u64 = 424;
const THM_RADIUS_SCALE: u64 = 425;
const THM_PAPER_GRAIN: u64 = 426;
const THM_GLASS_BLUR: u64 = 427;
const THM_CLIP_BANK: u64 = 428;
const THM_CLIP_SWATCH: u64 = 429;
const THM_SCROLL: u64 = 430;
const THM_AMBIENT_MODE: u64 = 431;
const THM_MANIFEST_BASE: u64 = 450;

const EXT_SECTION: u64 = 500;
const PLG_SCROLL: u64 = 600;
const PLG_DEFAULT_PATHS: u64 = 601;
const PLG_SCAN_NOW: u64 = 602;
const PLG_PATH_INPUT: u64 = 603;
const PLG_PATH_ADD: u64 = 604;
const PLG_PATH_RM_BASE: u64 = 6100;
const PLG_UNQUAR_BASE: u64 = 6500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreferencesTab {
    #[default]
    General,
    AudioMidi,
    Plugins,
    Shortcuts,
    Theme,
    Extensions,
}

impl PreferencesTab {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::AudioMidi,
        Self::Plugins,
        Self::Shortcuts,
        Self::Theme,
        Self::Extensions,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::AudioMidi => "Audio & MIDI",
            Self::Plugins => "Plugins",
            Self::Shortcuts => "Shortcuts",
            Self::Theme => "Theme & LCH",
            Self::Extensions => "Extensions",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::General => 0,
            Self::AudioMidi => 1,
            Self::Plugins => 2,
            Self::Shortcuts => 3,
            Self::Theme => 4,
            Self::Extensions => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeneralSettingsView<'a> {
    pub locale: &'a str,
    pub autosave_enabled: bool,
    pub autosave_interval_secs: u32,
    pub show_welcome_on_startup: bool,
    pub edit_layout_handles: bool,
    pub default_clip_fades: bool,
    pub default_fade_ms: f32,
    pub undo_history_limit: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MidiPortView<'a> {
    pub name: &'a str,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioMidiSettingsView<'a> {
    pub driver_name: &'a str,
    pub output_device: &'a str,
    pub input_device: &'a str,
    pub sample_rates: &'a [u32],
    pub selected_rate: usize,
    pub buffer_sizes: &'a [u32],
    pub selected_buffer: usize,
    pub reported_latency_ms: Option<f32>,
    pub preview_volume_db: f32,
    pub preview_muted: bool,
    pub dag_workers: usize,
    pub midi_inputs: &'a [MidiPortView<'a>],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRowView<'a> {
    pub action_id: ActionRef,
    pub label: &'a str,
    pub group: &'a str,
    pub scope: &'a str,
    pub binding: &'a str,
    pub customized: bool,
    pub conflict: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutsSettingsView<'a> {
    pub rows: &'a [ShortcutRowView<'a>],
    pub scopes: &'a [&'a str],
    pub selected_scope: usize,
    pub capturing_action: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeSubTab {
    #[default]
    Installed,
    Discover,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeSettingsView<'a> {
    pub active_theme: &'a Theme,
    pub manifests: &'a [ThemeManifest],
    pub discover_available: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedPluginView<'a> {
    pub name: &'a str,
    pub vendor: &'a str,
    pub version: &'a str,
    pub path: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuarantinedPluginView<'a> {
    pub path: &'a str,
    pub reason: &'a str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PluginsSettingsView<'a> {
    pub clap_search_paths: &'a [String],
    pub include_default_clap_paths: bool,
    pub verified_plugins: &'a [VerifiedPluginView<'a>],
    pub quarantined_plugins: &'a [QuarantinedPluginView<'a>],
    pub cache_hits_verified: usize,
    pub cache_hits_quarantined: usize,
    pub clap_status_label: &'a str,
    pub vst3_status_label: &'a str,
    pub scan_notice: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreferencesView<'a> {
    pub general: GeneralSettingsView<'a>,
    pub audio_midi: AudioMidiSettingsView<'a>,
    pub plugins: PluginsSettingsView<'a>,
    pub shortcuts: ShortcutsSettingsView<'a>,
    pub theme: ThemeSettingsView<'a>,
    pub extensions: ExtensionsSettingsView<'a>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreferencesState {
    pub tab: PreferencesTab,
    pub theme_sub_tab: ThemeSubTab,
    pub general_scroll: Scroll,
    pub audio_scroll: Scroll,
    pub plugins_scroll: Scroll,
    pub plugin_path_input: TextField,
    pub theme_scroll: Scroll,
    pub shortcut_search: TextField,
    pub shortcut_scroll: Scroll,
    pub extensions: ExtensionsPanelState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PreferencesAction {
    SelectTab(PreferencesTab),
    Close,
    SetAutosave(bool),
    SetWelcomeOnStartup(bool),
    SetEditLayoutHandles(bool),
    SetDefaultClipFades(bool),
    SelectSampleRate(usize),
    SelectBufferSize(usize),
    SetPreviewVolumeDb(f32),
    SetPreviewMuted(bool),
    SetDagWorkers(usize),
    ToggleMidiInput { index: usize, enabled: bool },
    ToggleDefaultClapPaths(bool),
    AddClapSearchPath(String),
    RemoveClapSearchPath(usize),
    ScanClapPlugins,
    UnquarantinePlugin(usize),
    SelectShortcutScope(usize),
    RebindShortcut(ActionRef),
    ResetShortcut(ActionRef),
    ResetAllShortcuts,
    SelectThemePreset(ThemePreset),
    SelectControlStyle(ControlStyle),
    SetAmbientBackdropMode(AmbientBackdropMode),
    SetLchAdjust(LchAdjust),
    ResetLch,
    SetMaterialPolicy(MaterialPolicy),
    SelectClipBank(ClipPaletteBank),
    ApplyThemeManifest(String),
    Extension(ExtensionsAction),
}

impl Ui {
    /// Non-blurred Settings & Extensions overlay (target 1320×840, clamped responsively down to 720×480).
    /// Uses `Backdrop::Clear` per D29 so theme & LCH changes preview live against the workspace behind it.
    pub fn preferences_dialog(
        &mut self,
        id: WidgetId,
        view: &PreferencesView,
        state: &mut PreferencesState,
    ) -> Option<PreferencesAction> {
        // D29: force non-blurred live preview behind Preferences overlay.
        let content = self.begin_modal_with_backdrop(
            id,
            "Preferences",
            (PREFERENCES_WIDTH, PREFERENCES_HEIGHT),
            Backdrop::Clear,
        );
        let theme_snapshot = self.theme().clone();
        let p = theme_snapshot.palette;
        let dark = theme_snapshot.is_dark();
        let _preview_policy = theme_snapshot.material.behind_preferences_overlay();
        let mut action = None;

        let head = Rect::new(
            content.x - SPACE_4,
            content.y - MODAL_TITLE_HEIGHT,
            content.width + 2.0 * SPACE_4,
            MODAL_TITLE_HEIGHT,
        );
        let close_rect = Rect::new(
            head.right() - SPACE_3 - CONTROL_COMPACT,
            head.y + (head.height - CONTROL_COMPACT) * 0.5,
            CONTROL_COMPACT,
            CONTROL_COMPACT,
        );
        if self
            .icon_button(id.child(CLOSE_BTN), close_rect, Icon::Close)
            .clicked
        {
            action = Some(PreferencesAction::Close);
        }

        let (footer, body_area) = split_bottom(content, FOOTER_HEIGHT);
        let (head_gap, main_area) = split_top(body_area, SPACE_2 + 1.0);
        let hairline = p.border_subtle.with_alpha(if dark { 0.45 } else { 0.65 });
        for y in [head_gap.bottom() - 1.0, footer.y] {
            self.scene().push(Command::Rect {
                rect: Rect::new(content.x - SPACE_4, y, content.width + 2.0 * SPACE_4, 1.0),
                radius: 0.0,
                color: hairline,
            });
        }

        let tab_body = if main_area.width >= SIDEBAR_COLLAPSE_WIDTH {
            let (nav_col, right) = split_left(main_area, SIDEBAR_WIDTH);
            self.scene().push(Command::Rect {
                rect: Rect::new(nav_col.right() - 1.0, nav_col.y, 1.0, nav_col.height),
                radius: 0.0,
                color: hairline,
            });
            let nav_inner = inset(nav_col, SPACE_2, SPACE_3);
            let r_pill = theme_snapshot.radius(8.0);
            for (index, tab) in PreferencesTab::ALL.iter().enumerate() {
                let row_rect = Rect::new(
                    nav_inner.x,
                    nav_inner.y + index as f32 * (CONTROL_PRIMARY + SPACE_1),
                    nav_inner.width,
                    CONTROL_PRIMARY,
                );
                let active = state.tab == *tab;
                let nav_id = id.child(NAV_BASE + index as u64);
                let hit = self.interact(nav_id, row_rect);
                if active {
                    tactile_pill(
                        self.scene(),
                        row_rect,
                        8.0,
                        true,
                        if hit.hovered { 1.0 } else { 0.0 },
                        &theme_snapshot,
                    );
                    self.scene().push(Command::Rect {
                        rect: Rect::new(
                            row_rect.x + 3.0,
                            row_rect.y + 7.0,
                            3.0,
                            (row_rect.height - 14.0).max(4.0),
                        ),
                        radius: 1.5,
                        color: p.accent_selection,
                    });
                } else if hit.hovered || hit.active {
                    self.scene().push(Command::Rect {
                        rect: row_rect,
                        radius: r_pill,
                        color: if hit.active {
                            p.surface_active
                        } else {
                            p.surface_hover
                        },
                    });
                }
                let ink = if active {
                    match theme_snapshot.craft {
                        ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                            p.text_on_primary
                        }
                        ControlCraft::SeaGlass => p.accent_primary,
                        ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => {
                            p.text_primary
                        }
                    }
                } else if hit.hovered {
                    p.text_primary
                } else {
                    p.text_secondary
                };
                self.label(
                    inset(row_rect, SPACE_3 + 2.0, 0.0),
                    tab.label(),
                    if active { TEXT_12.medium() } else { TEXT_12 },
                    ink,
                    Align::Start,
                );
                if hit.clicked && !active {
                    state.tab = *tab;
                    action = Some(PreferencesAction::SelectTab(*tab));
                }
            }
            inset(right, SPACE_4, SPACE_3)
        } else {
            let (top_nav, below) =
                split_top(inset(main_area, 0.0, SPACE_2), CONTROL_STANDARD + SPACE_2);
            let seg = Rect::new(top_nav.x, top_nav.y, top_nav.width, CONTROL_STANDARD);
            let labels = [
                PreferencesTab::General.label(),
                PreferencesTab::AudioMidi.label(),
                PreferencesTab::Plugins.label(),
                PreferencesTab::Shortcuts.label(),
                PreferencesTab::Theme.label(),
                PreferencesTab::Extensions.label(),
            ];
            if let Some(chosen) =
                self.segmented(id.child(NAV_SEGMENTED), seg, &labels, state.tab.index())
            {
                let next = PreferencesTab::ALL[chosen];
                state.tab = next;
                action = Some(PreferencesAction::SelectTab(next));
            }
            below
        };

        let tab_action = match state.tab {
            PreferencesTab::General => {
                self.prefs_general_tab(id, tab_body, &view.general, &mut state.general_scroll)
            }
            PreferencesTab::AudioMidi => {
                self.prefs_audio_tab(id, tab_body, &view.audio_midi, &mut state.audio_scroll)
            }
            PreferencesTab::Plugins => self.prefs_plugins_tab(id, tab_body, &view.plugins, state),
            PreferencesTab::Shortcuts => {
                self.prefs_shortcuts_tab(id, tab_body, &view.shortcuts, state)
            }
            PreferencesTab::Theme => self.prefs_theme_tab(id, tab_body, &view.theme, state),
            PreferencesTab::Extensions => self
                .extensions_manager(
                    id.child(EXT_SECTION),
                    tab_body,
                    &view.extensions,
                    &mut state.extensions,
                )
                .map(PreferencesAction::Extension),
        };
        action = action.or(tab_action);

        let foot = inset(footer, 0.0, SPACE_2);
        let (done_slot, note_slot) = split_right(foot, 108.0);
        self.label(
            note_slot,
            "Changes preview live behind this window (backdrop blur disabled per D29).",
            TEXT_11,
            p.text_muted,
            Align::Start,
        );
        let done_btn = Rect::new(
            done_slot.x,
            done_slot.y + (done_slot.height - CONTROL_PRIMARY).max(0.0) * 0.5,
            done_slot.width,
            CONTROL_PRIMARY.min(done_slot.height),
        );
        if self
            .action_button(
                id.child(DONE_BTN),
                done_btn,
                "Done",
                ButtonKind::Primary,
                true,
            )
            .clicked
        {
            action = Some(PreferencesAction::Close);
        }

        let dismissed = self.end_modal();
        if action.is_none() && dismissed {
            action = Some(PreferencesAction::Close);
        }
        action
    }

    fn prefs_scroll_viewport<R>(
        &mut self,
        id: WidgetId,
        area: Rect,
        content_height: f32,
        scroll: &mut Scroll,
        draw: impl FnOnce(&mut Ui, Rect, f32, f32) -> R,
    ) -> R {
        let area = crate::layout::tidy(area);
        let needs_scroll = content_height > area.height + 0.5;
        let (content_area, bar_rect) = if needs_scroll && area.width > 24.0 {
            let bar_w = 10.0_f32.min(area.width * 0.25);
            let (bar, rest) = split_right(area, bar_w);
            let view = Rect::new(rest.x, rest.y, (rest.width - SPACE_2).max(0.0), rest.height);
            (view, Some(bar))
        } else {
            (area, None)
        };
        let max_offset = (content_height - content_area.height).max(0.0);
        if needs_scroll {
            let wheel = self.wheel_over(content_area);
            if wheel != 0.0 {
                scroll.offset =
                    crate::wheel_offset(content_height, content_area.height, scroll.offset, wheel);
            }
            scroll.offset = scroll.offset.clamp(0.0, max_offset);
        } else {
            scroll.offset = 0.0;
        }
        let start_y = content_area.y - scroll.offset;
        let content_bottom = start_y + content_height;
        self.push_clip(content_area);
        let result = draw(self, content_area, start_y, content_bottom);
        self.pop_clip();
        if let Some(bar) = bar_rect {
            self.scrollbar(
                id,
                bar,
                crate::Axis::Vertical,
                content_height,
                content_area.height,
                scroll,
            );
        }
        result
    }

    fn prefs_general_tab(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &GeneralSettingsView,
        scroll: &mut Scroll,
    ) -> Option<PreferencesAction> {
        if area.width <= 0.0 || area.height <= 0.0 {
            return None;
        }
        let content_height = 2.0 * (18.0 + SPACE_2)
            + 5.0 * (CONTROL_STANDARD + SPACE_2)
            + (CONTROL_STANDARD + SPACE_3);
        self.prefs_scroll_viewport(
            id.child(GEN_SCROLL),
            area,
            content_height,
            scroll,
            |ui, view_area, start_y, _content_bottom| {
                let p = ui.theme().palette;
                let mut action = None;
                let mut y = start_y;
                let mut take = |h: f32, gap: f32| {
                    let r = Rect::new(view_area.x, y, view_area.width, h);
                    y += h + gap;
                    r
                };

                ui.label(
                    take(18.0, SPACE_2),
                    "WORKSPACE & SESSION",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                let locale_row = take(CONTROL_STANDARD, SPACE_2);
                let (lbl, val) = split_left(locale_row, 200.0_f32.min(locale_row.width * 0.5));
                ui.label(
                    lbl,
                    "Display language",
                    TEXT_12,
                    p.text_secondary,
                    Align::Start,
                );
                ui.label(
                    val,
                    view.locale,
                    TEXT_12.medium(),
                    p.text_primary,
                    Align::Start,
                );

                let autosave_label = format!(
                    "Enable background autosave (every {} s)",
                    view.autosave_interval_secs
                );
                if ui
                    .checkbox(
                        id.child(GEN_AUTOSAVE),
                        take(CONTROL_STANDARD, SPACE_2),
                        &autosave_label,
                        view.autosave_enabled,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::SetAutosave(!view.autosave_enabled));
                }

                if ui
                    .checkbox(
                        id.child(GEN_WELCOME),
                        take(CONTROL_STANDARD, SPACE_2),
                        "Show Welcome overlay on startup",
                        view.show_welcome_on_startup,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::SetWelcomeOnStartup(
                        !view.show_welcome_on_startup,
                    ));
                }

                if ui
                    .checkbox(
                        id.child(GEN_EDIT_LAYOUT),
                        take(CONTROL_STANDARD, SPACE_3),
                        "Show panel layout drag handles (Edit Layout mode)",
                        view.edit_layout_handles,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::SetEditLayoutHandles(
                        !view.edit_layout_handles,
                    ));
                }

                ui.label(
                    take(18.0, SPACE_2),
                    "EDITING DEFAULTS",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                let fade_label = format!(
                    "Create micro-fades at clip edges ({:.1} ms default)",
                    view.default_fade_ms
                );
                if ui
                    .checkbox(
                        id.child(GEN_DEFAULT_FADES),
                        take(CONTROL_STANDARD, SPACE_2),
                        &fade_label,
                        view.default_clip_fades,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::SetDefaultClipFades(
                        !view.default_clip_fades,
                    ));
                }

                let undo_row = take(CONTROL_STANDARD, SPACE_2);
                let (lbl, val) = split_left(undo_row, 200.0_f32.min(undo_row.width * 0.5));
                ui.label(
                    lbl,
                    "Undo history limit",
                    TEXT_12,
                    p.text_secondary,
                    Align::Start,
                );
                let limit_text = format!("{} transactions", view.undo_history_limit);
                ui.label(
                    val,
                    &limit_text,
                    TEXT_12.mono(),
                    p.text_primary,
                    Align::Start,
                );

                action
            },
        )
    }

    fn prefs_audio_tab(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &AudioMidiSettingsView,
        scroll: &mut Scroll,
    ) -> Option<PreferencesAction> {
        if area.width <= 0.0 || area.height <= 0.0 {
            return None;
        }
        let mut content_height = (18.0 + SPACE_2)
            + 3.0 * (24.0 + SPACE_1)
            + SPACE_2
            + (24.0 + SPACE_2)
            + (CONTROL_STANDARD + SPACE_2)
            + (CONTROL_STANDARD + SPACE_3)
            + (18.0 + SPACE_2);
        if !view.sample_rates.is_empty() {
            content_height += CONTROL_STANDARD + SPACE_2;
        }
        if !view.buffer_sizes.is_empty() {
            content_height += CONTROL_STANDARD + SPACE_2;
        }
        if view.midi_inputs.is_empty() {
            content_height += 24.0 + SPACE_1;
        } else {
            content_height += view.midi_inputs.len() as f32 * (CONTROL_COMPACT + SPACE_1);
        }

        self.prefs_scroll_viewport(
            id.child(AUD_SCROLL),
            area,
            content_height,
            scroll,
            |ui, view_area, start_y, _content_bottom| {
                let p = ui.theme().palette;
                let mut action = None;
                let mut y = start_y;
                let mut take = |h: f32, gap: f32| {
                    let r = Rect::new(view_area.x, y, view_area.width, h);
                    y += h + gap;
                    r
                };

                ui.label(
                    take(18.0, SPACE_2),
                    "AUDIO ENGINE",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                for (label, value) in [
                    ("Audio backend", view.driver_name),
                    ("Output device", view.output_device),
                    ("Input device", view.input_device),
                ] {
                    let r = take(24.0, SPACE_1);
                    let (l, v) = split_left(r, 180.0_f32.min(r.width * 0.45));
                    ui.label(l, label, TEXT_12, p.text_secondary, Align::Start);
                    ui.label(v, value, TEXT_12.medium(), p.text_primary, Align::Start);
                }
                let _ = take(0.0, SPACE_2);

                if !view.sample_rates.is_empty() {
                    let r = take(CONTROL_STANDARD, SPACE_2);
                    let (l, v) = split_left(r, 180.0_f32.min(r.width * 0.4));
                    ui.label(l, "Sample rate", TEXT_12, p.text_secondary, Align::Start);
                    let labels: Vec<String> = view
                        .sample_rates
                        .iter()
                        .map(|sr| format!("{:.1} kHz", *sr as f32 / 1000.0))
                        .collect();
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    if let Some(chosen) =
                        ui.segmented(id.child(AUD_RATE_BASE), v, &refs, view.selected_rate)
                    {
                        action = Some(PreferencesAction::SelectSampleRate(chosen));
                    }
                }

                if !view.buffer_sizes.is_empty() {
                    let r = take(CONTROL_STANDARD, SPACE_2);
                    let (l, v) = split_left(r, 180.0_f32.min(r.width * 0.4));
                    ui.label(l, "Buffer size", TEXT_12, p.text_secondary, Align::Start);
                    let labels: Vec<String> = view
                        .buffer_sizes
                        .iter()
                        .map(|b| format!("{b} smp"))
                        .collect();
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    if let Some(chosen) =
                        ui.segmented(id.child(AUD_BUF_BASE), v, &refs, view.selected_buffer)
                    {
                        action = Some(PreferencesAction::SelectBufferSize(chosen));
                    }
                }

                let lat_row = take(24.0, SPACE_2);
                let (l, v) = split_left(lat_row, 180.0_f32.min(lat_row.width * 0.45));
                ui.label(
                    l,
                    "Reported latency",
                    TEXT_12,
                    p.text_secondary,
                    Align::Start,
                );
                let lat_text = match view.reported_latency_ms {
                    Some(ms) if ms.is_finite() => format!("{ms:.2} ms"),
                    _ => "Not active".to_owned(),
                };
                ui.label(
                    v,
                    &lat_text,
                    TEXT_12.mono().tabular(),
                    p.text_primary,
                    Align::Start,
                );

                let pv_row = take(CONTROL_STANDARD, SPACE_3);
                let (l, rest) = split_left(pv_row, 180.0_f32.min(pv_row.width * 0.4));
                ui.label(
                    l,
                    "Cue / Preview bus",
                    TEXT_12,
                    p.text_secondary,
                    Align::Start,
                );
                let (mute_r, slider_area) = split_right(rest, 84.0_f32.min(rest.width * 0.35));
                let (readout_r, slider_r) = split_right(
                    Rect::new(
                        slider_area.x,
                        slider_area.y,
                        (slider_area.width - SPACE_2).max(0.0),
                        slider_area.height,
                    ),
                    72.0_f32.min(slider_area.width * 0.35),
                );
                let norm = ((view.preview_volume_db + 48.0) / 48.0).clamp(0.0, 1.0);
                let reply = ui.slider(
                    id.child(AUD_PREVIEW_VOL),
                    slider_r,
                    &Slider {
                        value: norm,
                        default: 1.0,
                        bipolar: false,
                        color: p.accent_info,
                    },
                );
                if let Some(u) = reply.changed {
                    action = Some(PreferencesAction::SetPreviewVolumeDb(-48.0 + u * 48.0));
                }
                let db_text = if view.preview_muted {
                    "Muted".to_owned()
                } else {
                    format!("{:.1} dB", view.preview_volume_db.clamp(-48.0, 0.0))
                };
                ui.label(
                    readout_r,
                    &db_text,
                    TEXT_11.mono().tabular(),
                    p.text_secondary,
                    Align::Center,
                );
                if ui
                    .toggle(
                        id.child(AUD_PREVIEW_MUTE),
                        mute_r,
                        "Mute",
                        view.preview_muted,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::SetPreviewMuted(!view.preview_muted));
                }

                let dag_row = take(CONTROL_STANDARD, SPACE_2);
                let (l, v) = split_left(dag_row, 180.0_f32.min(dag_row.width * 0.4));
                ui.label(l, "DAG workers", TEXT_12, p.text_secondary, Align::Start);
                let dag_labels = ["1", "2", "4", "8"];
                let selected_worker = DAG_WORKER_CHOICES
                    .iter()
                    .position(|&count| count == view.dag_workers)
                    .unwrap_or(0);
                if let Some(chosen) =
                    ui.segmented(id.child(AUD_DAG_WORKERS), v, &dag_labels, selected_worker)
                {
                    if let Some(&workers) = DAG_WORKER_CHOICES.get(chosen) {
                        action = Some(PreferencesAction::SetDagWorkers(workers));
                    }
                }

                ui.label(
                    take(18.0, SPACE_2),
                    "MIDI INPUTS",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                if view.midi_inputs.is_empty() {
                    ui.label(
                        take(24.0, SPACE_1),
                        "No MIDI input devices detected.",
                        TEXT_12,
                        p.text_muted,
                        Align::Start,
                    );
                } else {
                    for (index, port) in view.midi_inputs.iter().enumerate() {
                        let r = take(CONTROL_COMPACT, SPACE_1);
                        if ui
                            .checkbox(
                                id.child(AUD_MIDI_BASE + index as u64),
                                r,
                                port.name,
                                port.enabled,
                            )
                            .clicked
                        {
                            action = Some(PreferencesAction::ToggleMidiInput {
                                index,
                                enabled: !port.enabled,
                            });
                        }
                    }
                }

                action
            },
        )
    }

    fn prefs_shortcuts_tab(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ShortcutsSettingsView,
        state: &mut PreferencesState,
    ) -> Option<PreferencesAction> {
        let p = self.theme().palette;
        let mut action = None;

        let (top_bar, rest) = split_top(area, CONTROL_STANDARD + SPACE_2);
        let row_r = Rect::new(top_bar.x, top_bar.y, top_bar.width, CONTROL_STANDARD);
        let (reset_r, search_area) = split_right(row_r, 108.0_f32.min(row_r.width * 0.3));
        let search_r = Rect::new(
            search_area.x,
            search_area.y,
            (search_area.width - SPACE_2).max(0.0),
            search_area.height,
        );
        self.text_field(id.child(KEY_SEARCH), search_r, &mut state.shortcut_search);
        if self
            .action_button(
                id.child(KEY_RESET_ALL),
                reset_r,
                "Reset All",
                ButtonKind::Plain,
                true,
            )
            .clicked
        {
            action = Some(PreferencesAction::ResetAllShortcuts);
        }

        let rest = if !view.scopes.is_empty() {
            let (scope_r, below) = split_top(rest, CONTROL_STANDARD + SPACE_2);
            let seg = Rect::new(scope_r.x, scope_r.y, scope_r.width, CONTROL_STANDARD);
            if let Some(chosen) =
                self.segmented(id.child(KEY_SCOPE), seg, view.scopes, view.selected_scope)
            {
                action = Some(PreferencesAction::SelectShortcutScope(chosen));
            }
            below
        } else {
            rest
        };

        let list_area = if let Some(target) = view.capturing_action {
            let (banner, below) = split_top(rest, 28.0 + SPACE_2);
            let box_r = Rect::new(banner.x, banner.y, banner.width, 28.0);
            let r_ctrl = self.theme().radius(self.theme().radii.control);
            self.scene().push(Command::Rect {
                rect: box_r,
                radius: r_ctrl,
                color: p.accent_selection.with_alpha(0.18),
            });
            let msg =
                format!("Capturing key chord for \"{target}\" \u{2014} press Escape to cancel.");
            self.label(
                inset(box_r, SPACE_2, 0.0),
                &msg,
                TEXT_12.medium(),
                p.text_primary,
                Align::Start,
            );
            below
        } else {
            rest
        };

        let query = state
            .shortcut_search
            .edit
            .text()
            .trim()
            .to_ascii_lowercase();
        let filtered: Vec<&ShortcutRowView> = view
            .rows
            .iter()
            .filter(|row| {
                query.is_empty()
                    || row.label.to_ascii_lowercase().contains(&query)
                    || row.group.to_ascii_lowercase().contains(&query)
                    || row.action_id.as_str().to_ascii_lowercase().contains(&query)
                    || row.binding.to_ascii_lowercase().contains(&query)
            })
            .collect();

        if filtered.is_empty() {
            self.panel(list_area, Material::Base);
            self.label(
                list_area,
                "No shortcuts match the current filter.",
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
            return action;
        }

        self.panel(list_area, Material::Recessed);
        self.virtual_list(
            id.child(KEY_LIST),
            inset(list_area, SPACE_1, SPACE_1),
            32.0,
            filtered.len(),
            &mut state.shortcut_scroll,
            |ui, index, row_rect| {
                let item = filtered[index];
                let row_id = id.child(KEY_ROW_BASE + index as u64 * 4);
                let cells = row(
                    inset(row_rect, SPACE_2, 2.0),
                    &[
                        Size::Fill(2.0),
                        Size::Fixed(92.0),
                        Size::Fixed(128.0),
                        Size::Fixed(64.0),
                    ],
                    SPACE_2,
                );
                let title = format!("{} \u{00B7} {}", item.group, item.label);
                ui.label(cells[0], &title, TEXT_12, p.text_primary, Align::Start);
                if let Some(conflict) = item.conflict {
                    ui.badge(
                        None,
                        cells[1],
                        &Badge {
                            label: conflict,
                            kind: BadgeKind::Danger,
                        },
                    );
                } else {
                    ui.label(cells[1], item.scope, TEXT_11, p.text_muted, Align::Start);
                }
                let chord_label = if item.binding.is_empty() {
                    "Unbound"
                } else {
                    item.binding
                };
                if ui
                    .action_button(
                        row_id.child(1),
                        cells[2],
                        chord_label,
                        if item.customized {
                            ButtonKind::Selected
                        } else {
                            ButtonKind::Plain
                        },
                        true,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::RebindShortcut(item.action_id.clone()));
                }
                if ui
                    .action_button(
                        row_id.child(2),
                        cells[3],
                        "Reset",
                        ButtonKind::Plain,
                        item.customized,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::ResetShortcut(item.action_id.clone()));
                }
            },
        );

        action
    }

    fn prefs_theme_tab(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &ThemeSettingsView,
        state: &mut PreferencesState,
    ) -> Option<PreferencesAction> {
        if area.width <= 0.0 || area.height <= 0.0 {
            return None;
        }
        let p = self.theme().palette;
        let theme = view.active_theme;
        let mut top_y = area.y;

        let top = take_row(area, &mut top_y, CONTROL_STANDARD, SPACE_3);
        let (sub_r, right_r) = split_left(top, 188.0_f32.min(top.width * 0.5));
        let selected_sub = match state.theme_sub_tab {
            ThemeSubTab::Installed => 0,
            ThemeSubTab::Discover => 1,
        };
        if let Some(choice) = self.segmented(
            id.child(THM_SUBTAB),
            sub_r,
            &["Installed", "Discover"],
            selected_sub,
        ) {
            state.theme_sub_tab = if choice == 0 {
                ThemeSubTab::Installed
            } else {
                ThemeSubTab::Discover
            };
        }
        let report = theme.contrast_report();
        let contrast_text = format!(
            "Contrast {} \u{00B7} min {:.1}:1",
            if report.passes_aa {
                "AA PASS"
            } else {
                "AA WARN"
            },
            report.min_ratio
        );
        let (badge_r, _) = split_right(right_r, 184.0_f32.min(right_r.width));
        self.badge(
            None,
            badge_r,
            &Badge {
                label: &contrast_text,
                kind: if report.passes_aa {
                    BadgeKind::Run
                } else {
                    BadgeKind::Warning
                },
            },
        );

        let body_area = Rect::new(area.x, top_y, area.width, (area.bottom() - top_y).max(0.0));
        if body_area.width <= 0.0 || body_area.height <= 0.0 {
            return None;
        }

        if state.theme_sub_tab == ThemeSubTab::Discover {
            self.push_clip(body_area);
            self.panel(body_area, Material::Base);
            let msg = if view.discover_available {
                "Community declarative themes ready."
            } else {
                "Theme discovery is not yet available. Themes are declarative data-only manifests (zero code)."
            };
            self.label(
                inset(body_area, SPACE_3, SPACE_3),
                msg,
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
            self.pop_clip();
            return None;
        }

        // Exact scrollable content height for Installed Theme settings:
        // Presets (20 + 86) + ControlStyle & Craft (36) + AmbientBackdrop (32 + 28)
        // + LCH (28 + 30 + 30 + 38) + MaterialPolicy (108) + UserClipPalette (60) + Manifests.
        let manifests_height = if view.manifests.is_empty() {
            0.0
        } else {
            (16.0 + SPACE_1) + view.manifests.len() as f32 * (CONTROL_COMPACT + SPACE_1)
        };
        let content_height = 106.0 + 36.0 + 60.0 + 126.0 + 108.0 + 60.0 + manifests_height;
        let preview_time = self.frame_time();
        let preview_reduced_motion = self.reduced_motion();

        let scroll_action = self.prefs_scroll_viewport(
            id.child(THM_SCROLL),
            body_area,
            content_height,
            &mut state.theme_scroll,
            |ui, view_area, start_y, content_bottom| {
                let p = ui.theme().palette;
                let mut inner_action = None;
                let mut y = start_y;

                ui.label(
                    take_row(view_area, &mut y, 16.0, SPACE_1),
                    "PRESETS & STUDIO ATMOSPHERE",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                let preset_row = take_row(view_area, &mut y, 74.0, SPACE_3);
                let preset_cells = row(preset_row, &[Size::Fill(1.0); 4], SPACE_2);
                for (index, preset) in ThemePreset::ALL.iter().enumerate() {
                    let cell = preset_cells[index];
                    let active = theme.preset == *preset;
                    let hit = ui.interact(id.child(THM_PRESET_BASE + index as u64), cell);
                    if hit.clicked && !active {
                        inner_action = Some(PreferencesAction::SelectThemePreset(*preset));
                    }
                    let sample = Theme::from_preset(*preset);
                    let r = ui.theme().radius(ui.theme().radii.panel);
                    ui.scene().push(Command::Rect {
                        rect: cell,
                        radius: r,
                        color: sample.palette.surface_panel,
                    });
                    // Mini live preview strip of each theme's 3-axis ambient backdrop + floating island silhouette.
                    let preview_strip = Rect::new(cell.x + 1.0, cell.y + 1.0, (cell.width - 2.0).max(0.0), 26.0);
                    ui.push_rounded_clip(preview_strip, (r - 1.0).max(0.0));
                    draw_shell_backdrop(
                        ui.scene(),
                        preview_strip,
                        &sample,
                        preview_time,
                        preview_reduced_motion,
                        false,
                    );
                    let mini_island = Rect::new(
                        preview_strip.x + 8.0,
                        preview_strip.y + 6.0,
                        (preview_strip.width - 16.0).max(0.0),
                        14.0,
                    );
                    ui.scene().push(Command::Rect {
                        rect: mini_island,
                        radius: 4.0,
                        color: sample.palette.surface_panel.with_alpha(0.92),
                    });
                    ui.scene().push(Command::Rect {
                        rect: Rect::new(
                            mini_island.x + 4.0,
                            mini_island.y + 4.0,
                            (mini_island.width * 0.35).min(28.0),
                            6.0,
                        ),
                        radius: 2.0,
                        color: sample.palette.accent_selection,
                    });
                    ui.pop_clip();

                    ui.scene().push(Command::Outline {
                        rect: cell,
                        radius: r,
                        width: if active { 2.0 } else { 1.0 },
                        color: if active {
                            p.accent_selection
                        } else if hit.hovered {
                            p.border_strong
                        } else {
                            p.border_subtle
                        },
                    });
                    let meta_area = Rect::new(
                        cell.x + SPACE_2,
                        cell.y + 29.0,
                        (cell.width - 2.0 * SPACE_2).max(0.0),
                        (cell.height - 32.0).max(0.0),
                    );
                    let (name_r, lower_r) = split_top(meta_area, 16.0);
                    let (craft_r, dots_r) = split_top(lower_r, 14.0);
                    ui.label(
                        name_r,
                        preset.label(),
                        TEXT_12.medium(),
                        sample.palette.text_primary,
                        Align::Start,
                    );
                    ui.label(
                        craft_r,
                        sample.craft.label(),
                        TEXT_10,
                        sample.palette.text_muted,
                        Align::Start,
                    );
                    for (ci, color) in [
                        sample.palette.shell_base,
                        sample.palette.accent_selection,
                        sample.palette.accent_primary,
                        sample.palette.accent_run,
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        ui.scene().push(Command::Rect {
                            rect: Rect::new(
                                dots_r.x + ci as f32 * 16.0,
                                dots_r.y + 2.0,
                                12.0,
                                7.0_f32.min(dots_r.height),
                            ),
                            radius: RADIUS_CONTROL * 0.5,
                            color,
                        });
                    }
                }

                let style_row = take_row(view_area, &mut y, CONTROL_STANDARD, SPACE_2);
                let (lbl, rest) = split_left(style_row, 148.0_f32.min(style_row.width * 0.30));
                ui.label(lbl, "Control style", TEXT_12, p.text_secondary, Align::Start);
                let craft_w = 136.0_f32.min(rest.width * 0.35);
                let (craft_slot, seg_area) = split_right(rest, craft_w);
                let seg_r = Rect::new(
                    seg_area.x,
                    seg_area.y,
                    (seg_area.width - SPACE_2).max(0.0),
                    seg_area.height,
                );
                let style_labels = [
                    ControlStyle::Paper.label(),
                    ControlStyle::Moonlit.label(),
                    ControlStyle::Meadow.label(),
                    ControlStyle::Tide.label(),
                ];
                let style_idx = ControlStyle::ALL
                    .iter()
                    .position(|s| *s == theme.control_style)
                    .unwrap_or(0);
                if let Some(chosen) =
                    ui.segmented(id.child(THM_STYLE), seg_r, &style_labels, style_idx)
                {
                    inner_action = Some(PreferencesAction::SelectControlStyle(
                        ControlStyle::ALL[chosen],
                    ));
                }
                let craft_pill = Rect::new(
                    craft_slot.x,
                    (craft_slot.y + (craft_slot.height - 20.0) * 0.5).round(),
                    craft_slot.width,
                    20.0,
                );
                ui.scene().push(Command::Rect {
                    rect: craft_pill,
                    radius: RADIUS_PILL,
                    color: p.shell_inset,
                });
                ui.label(
                    inset(craft_pill, SPACE_2, 0.0),
                    theme.craft.label(),
                    TEXT_10.medium(),
                    p.text_secondary,
                    Align::Center,
                );

                let ambient_row = take_row(view_area, &mut y, CONTROL_STANDARD, SPACE_1);
                let (amb_lbl, amb_seg) =
                    split_left(ambient_row, 148.0_f32.min(ambient_row.width * 0.35));
                let wave_icon = Rect::new(
                    amb_lbl.x,
                    (amb_lbl.center().y - 6.0).round(),
                    12.0,
                    12.0,
                );
                draw_icon(ui.scene(), Icon::Waves, wave_icon, p.accent_selection);
                let (_, amb_text) = split_left(amb_lbl, 16.0);
                ui.label(
                    amb_text,
                    "Ambient backdrop",
                    TEXT_12,
                    p.text_secondary,
                    Align::Start,
                );
                let ambient_labels = [
                    AmbientBackdropMode::Off.label(),
                    AmbientBackdropMode::Static.label(),
                    AmbientBackdropMode::Calm.label(),
                ];
                let ambient_idx = AmbientBackdropMode::ALL
                    .iter()
                    .position(|m| *m == theme.backdrop.mode)
                    .unwrap_or(1);
                if let Some(chosen) = ui.segmented(
                    id.child(THM_AMBIENT_MODE),
                    amb_seg,
                    &ambient_labels,
                    ambient_idx,
                ) {
                    inner_action = Some(PreferencesAction::SetAmbientBackdropMode(
                        AmbientBackdropMode::ALL[chosen],
                    ));
                }
                ui.label(
                    take_row(view_area, &mut y, 16.0, SPACE_3),
                    "Outer shell gutters & Welcome only \u{00B7} never behind waveforms or MIDI \u{00B7} pauses on Reduced Motion.",
                    TEXT_10,
                    p.text_muted,
                    Align::Start,
                );

                let lch_head = take_row(view_area, &mut y, 24.0, SPACE_1);
                let (reset_r, lch_lbl) = split_right(lch_head, 92.0);
                ui.label(
                    lch_lbl,
                    "LCH CHROME TUNING (NEVER AFFECTS CLIP COLORS)",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                if ui
                    .action_button(
                        id.child(THM_LCH_RESET),
                        reset_r,
                        "Reset LCH",
                        ButtonKind::Plain,
                        !theme.lch.is_identity(),
                    )
                    .clicked
                {
                    inner_action = Some(PreferencesAction::ResetLch);
                }

                let lch = theme.lch.clamped();
                let l_norm = (lch.lightness_delta - LchAdjust::LIGHTNESS_MIN)
                    / (LchAdjust::LIGHTNESS_MAX - LchAdjust::LIGHTNESS_MIN);
                if let Some(u) = ui.lch_slider_row(
                    id.child(THM_LCH_L),
                    take_row(view_area, &mut y, 26.0, SPACE_1),
                    "Lightness dL",
                    l_norm,
                    0.5,
                    true,
                    &format!("{:+.2}", lch.lightness_delta),
                ) {
                    let next = LchAdjust::LIGHTNESS_MIN
                        + u * (LchAdjust::LIGHTNESS_MAX - LchAdjust::LIGHTNESS_MIN);
                    inner_action = Some(PreferencesAction::SetLchAdjust(LchAdjust {
                        lightness_delta: next,
                        ..lch
                    }));
                }
                let c_norm = lch.chroma_scale / LchAdjust::CHROMA_MAX;
                if let Some(u) = ui.lch_slider_row(
                    id.child(THM_LCH_C),
                    take_row(view_area, &mut y, 26.0, SPACE_1),
                    "Chroma dC",
                    c_norm,
                    1.0 / LchAdjust::CHROMA_MAX,
                    false,
                    &format!("{:.2}\u{00D7}", lch.chroma_scale),
                ) {
                    let next = u * LchAdjust::CHROMA_MAX;
                    inner_action = Some(PreferencesAction::SetLchAdjust(LchAdjust {
                        chroma_scale: next,
                        ..lch
                    }));
                }
                let h_norm = (lch.hue_shift_deg + 180.0) / 360.0;
                if let Some(u) = ui.lch_slider_row(
                    id.child(THM_LCH_H),
                    take_row(view_area, &mut y, 26.0, SPACE_3),
                    "Hue dH",
                    h_norm,
                    0.5,
                    true,
                    &format!("{:+.0}\u{00B0}", lch.hue_shift_deg),
                ) {
                    let next = u * 360.0 - 180.0;
                    inner_action = Some(PreferencesAction::SetLchAdjust(LchAdjust {
                        hue_shift_deg: next,
                        ..lch
                    }));
                }

                let mat = theme.material.clamped();
                if y + 108.0 <= content_bottom + 0.5 {
                    ui.label(
                        take_row(view_area, &mut y, 16.0, SPACE_1),
                        "MATERIAL & CORNERS (D29 / D33)",
                        TEXT_10.medium(),
                        p.text_muted,
                        Align::Start,
                    );
                    if let Some(u) = ui.lch_slider_row(
                        id.child(THM_RADIUS_SCALE),
                        take_row(view_area, &mut y, 24.0, SPACE_1),
                        "Corner radius",
                        mat.radius_scale / MaterialPolicy::MAX_RADIUS_SCALE,
                        0.5,
                        false,
                        &format!("{:.2}\u{00D7}", mat.radius_scale),
                    ) {
                        inner_action = Some(PreferencesAction::SetMaterialPolicy(MaterialPolicy {
                            radius_scale: u * MaterialPolicy::MAX_RADIUS_SCALE,
                            ..mat
                        }));
                    }
                    if let Some(u) = ui.lch_slider_row(
                        id.child(THM_PAPER_GRAIN),
                        take_row(view_area, &mut y, 24.0, SPACE_1),
                        "Paper grain",
                        mat.paper_grain,
                        0.0,
                        false,
                        &format!("{:.0}%", mat.paper_grain * 100.0),
                    ) {
                        inner_action = Some(PreferencesAction::SetMaterialPolicy(MaterialPolicy {
                            paper_grain: u,
                            ..mat
                        }));
                    }
                    if ui
                        .checkbox(
                            id.child(THM_GLASS_BLUR),
                            take_row(view_area, &mut y, 24.0, SPACE_2),
                            "Allow theme glass blur on popovers (opaque default; always off behind Settings)",
                            mat.allow_glass_blur,
                        )
                        .clicked
                    {
                        inner_action = Some(PreferencesAction::SetMaterialPolicy(MaterialPolicy {
                            allow_glass_blur: !mat.allow_glass_blur,
                            blur_radius: if !mat.allow_glass_blur { 12.0 } else { 0.0 },
                            ..mat
                        }));
                    }
                }

                if y + 60.0 <= content_bottom + 0.5 {
                    let bank_row = take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1);
                    let (lbl, bank_seg) =
                        split_left(bank_row, 220.0_f32.min(bank_row.width * 0.55));
                    ui.label(
                        lbl,
                        "User clip palette (isolated from theme)",
                        TEXT_11.medium(),
                        p.text_secondary,
                        Align::Start,
                    );
                    let bank_idx = match theme.clip_bank {
                        ClipPaletteBank::Primary8 => 0,
                        ClipPaletteBank::Soft8 => 1,
                    };
                    if let Some(chosen) = ui.segmented(
                        id.child(THM_CLIP_BANK),
                        bank_seg,
                        &[ClipPaletteBank::Primary8.label(), ClipPaletteBank::Soft8.label()],
                        bank_idx,
                    ) {
                        inner_action = Some(PreferencesAction::SelectClipBank(
                            ClipPaletteBank::ALL[chosen],
                        ));
                    }
                    let swatch_r = take_row(view_area, &mut y, 24.0, SPACE_2);
                    ui.swatch_picker(
                        id.child(THM_CLIP_SWATCH),
                        swatch_r,
                        &theme.clip_palette,
                        theme.clip_bank,
                        None,
                    );
                }

                if !view.manifests.is_empty() && y + 48.0 <= content_bottom + 0.5 {
                    ui.label(
                        take_row(view_area, &mut y, 16.0, SPACE_1),
                        "INSTALLED DECLARATIVE THEMES (DATA-ONLY · NO CODE)",
                        TEXT_10.medium(),
                        p.text_muted,
                        Align::Start,
                    );
                    for (index, manifest) in view.manifests.iter().enumerate() {
                        if y + CONTROL_COMPACT > content_bottom + 0.5 {
                            break;
                        }
                        let r = take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1);
                        let (btn_r, info_r) = split_right(r, 76.0);
                        let text = format!(
                            "{} ({}) \u{00B7} {} {}",
                            manifest.name,
                            manifest.version,
                            manifest.author,
                            if manifest.signed { "[Signed]" } else { "[Local]" }
                        );
                        ui.label(info_r, &text, TEXT_11, p.text_primary, Align::Start);
                        if ui
                            .action_button(
                                id.child(THM_MANIFEST_BASE + index as u64),
                                btn_r,
                                "Apply",
                                ButtonKind::Plain,
                                true,
                            )
                            .clicked
                        {
                            inner_action =
                                Some(PreferencesAction::ApplyThemeManifest(manifest.id.clone()));
                        }
                    }
                }

                inner_action
            },
        );

        scroll_action
    }

    fn prefs_plugins_tab(
        &mut self,
        id: WidgetId,
        area: Rect,
        view: &PluginsSettingsView,
        state: &mut PreferencesState,
    ) -> Option<PreferencesAction> {
        if area.width <= 0.0 || area.height <= 0.0 {
            return None;
        }
        let path_rows = view.clap_search_paths.len().max(1) as f32;
        let verified_rows = view.verified_plugins.len().max(1) as f32;
        let quar_rows = view.quarantined_plugins.len().max(1) as f32;
        let content_height = (18.0 + SPACE_2) * 4.0
            + (24.0 + SPACE_1) * 3.0
            + (CONTROL_STANDARD + SPACE_2) * 3.0
            + (CONTROL_COMPACT + SPACE_1) * (path_rows + verified_rows + quar_rows)
            + SPACE_3 * 3.0;
        self.prefs_scroll_viewport(
            id.child(PLG_SCROLL),
            area,
            content_height,
            &mut state.plugins_scroll,
            |ui, view_area, start_y, _bottom| {
                let p = ui.theme().palette;
                let mut action = None;
                let mut y = start_y;

                ui.label(
                    take_row(view_area, &mut y, 18.0, SPACE_2),
                    "PLUGIN FORMAT SUPPORT",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                let clap_row = take_row(view_area, &mut y, 24.0, SPACE_1);
                let (clap_lbl, clap_val) = split_left(clap_row, 140.0);
                ui.label(
                    clap_lbl,
                    "CLAP",
                    TEXT_12.medium(),
                    p.text_primary,
                    Align::Start,
                );
                ui.label(
                    clap_val,
                    view.clap_status_label,
                    TEXT_11,
                    p.state_run,
                    Align::Start,
                );

                let vst3_row = take_row(view_area, &mut y, 24.0, SPACE_2);
                let (vst3_lbl, vst3_val) = split_left(vst3_row, 140.0);
                ui.label(
                    vst3_lbl,
                    "VST3",
                    TEXT_12.medium(),
                    p.text_primary,
                    Align::Start,
                );
                ui.label(
                    vst3_val,
                    view.vst3_status_label,
                    TEXT_11,
                    p.state_warn,
                    Align::Start,
                );

                let scan_row = take_row(view_area, &mut y, CONTROL_STANDARD, SPACE_2);
                let (scan_btn, summary_r) = split_left(scan_row, 168.0);
                if ui
                    .action_button(
                        id.child(PLG_SCAN_NOW),
                        scan_btn,
                        "Scan CLAP Folders",
                        ButtonKind::Primary,
                        true,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::ScanClapPlugins);
                }
                let summary = view.scan_notice.map(str::to_owned).unwrap_or_else(|| {
                    format!(
                        "Verified: {} (cache {}) · Quarantined: {} (cache {})",
                        view.verified_plugins.len(),
                        view.cache_hits_verified,
                        view.quarantined_plugins.len(),
                        view.cache_hits_quarantined
                    )
                });
                ui.label(
                    inset(summary_r, SPACE_2, 0.0),
                    &summary,
                    TEXT_11,
                    p.text_secondary,
                    Align::Start,
                );

                if ui
                    .checkbox(
                        id.child(PLG_DEFAULT_PATHS),
                        take_row(view_area, &mut y, CONTROL_STANDARD, SPACE_2),
                        "Include platform default CLAP search directories",
                        view.include_default_clap_paths,
                    )
                    .clicked
                {
                    action = Some(PreferencesAction::ToggleDefaultClapPaths(
                        !view.include_default_clap_paths,
                    ));
                }

                ui.label(
                    take_row(view_area, &mut y, 18.0, SPACE_2),
                    "CUSTOM CLAP FOLDERS",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                let add_row = take_row(view_area, &mut y, CONTROL_STANDARD, SPACE_2);
                let (add_btn, input_r) = split_right(add_row, 112.0);
                let input_r = Rect::new(
                    input_r.x,
                    input_r.y,
                    (input_r.width - SPACE_1).max(0.0),
                    input_r.height,
                );
                let reply = ui.text_field(
                    id.child(PLG_PATH_INPUT),
                    input_r,
                    &mut state.plugin_path_input,
                );
                if state.plugin_path_input.edit.text().is_empty() && !reply.focused {
                    ui.label(
                        inset(input_r, SPACE_2, 0.0),
                        "Add CLAP folder path...",
                        TEXT_12,
                        p.text_muted,
                        Align::Start,
                    );
                }
                let add_clicked = ui
                    .action_button(
                        id.child(PLG_PATH_ADD),
                        add_btn,
                        "Add Folder",
                        ButtonKind::Plain,
                        !state.plugin_path_input.edit.text().trim().is_empty(),
                    )
                    .clicked;
                if (add_clicked || reply.submitted)
                    && !state.plugin_path_input.edit.text().trim().is_empty()
                {
                    let added = state.plugin_path_input.edit.text().trim().to_owned();
                    state.plugin_path_input.edit.set_text("");
                    action = Some(PreferencesAction::AddClapSearchPath(added));
                }
                if view.clap_search_paths.is_empty() {
                    ui.label(
                        take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1),
                        "No custom CLAP folders configured.",
                        TEXT_11,
                        p.text_muted,
                        Align::Start,
                    );
                } else {
                    for (idx, path) in view.clap_search_paths.iter().enumerate() {
                        let r = take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1);
                        let (rm_r, lbl_r) = split_right(r, 76.0);
                        ui.label(lbl_r, path, TEXT_11.mono(), p.text_primary, Align::Start);
                        if ui
                            .action_button(
                                id.child(PLG_PATH_RM_BASE + idx as u64),
                                rm_r,
                                "Remove",
                                ButtonKind::Plain,
                                true,
                            )
                            .clicked
                        {
                            action = Some(PreferencesAction::RemoveClapSearchPath(idx));
                        }
                    }
                }

                let _ = take_row(view_area, &mut y, 0.0, SPACE_2);
                ui.label(
                    take_row(view_area, &mut y, 18.0, SPACE_2),
                    "VERIFIED CLAP PLUGINS",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                if view.verified_plugins.is_empty() {
                    ui.label(
                        take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1),
                        "No verified CLAP plugins discovered yet.",
                        TEXT_11,
                        p.text_muted,
                        Align::Start,
                    );
                } else {
                    for plugin in view.verified_plugins {
                        let r = take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1);
                        let line = format!(
                            "{} ({}) · {} · {}",
                            plugin.name, plugin.version, plugin.vendor, plugin.path
                        );
                        ui.label(r, &line, TEXT_11, p.text_primary, Align::Start);
                    }
                }

                let _ = take_row(view_area, &mut y, 0.0, SPACE_2);
                ui.label(
                    take_row(view_area, &mut y, 18.0, SPACE_2),
                    "QUARANTINED PLUGINS",
                    TEXT_10.medium(),
                    p.text_muted,
                    Align::Start,
                );
                if view.quarantined_plugins.is_empty() {
                    ui.label(
                        take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1),
                        "No quarantined plugins.",
                        TEXT_11,
                        p.text_muted,
                        Align::Start,
                    );
                } else {
                    for (idx, q) in view.quarantined_plugins.iter().enumerate() {
                        let r = take_row(view_area, &mut y, CONTROL_COMPACT, SPACE_1);
                        let (unq_r, lbl_r) = split_right(r, 98.0);
                        let line = format!("{} — {}", q.path, q.reason);
                        ui.label(lbl_r, &line, TEXT_11, p.accent_record, Align::Start);
                        if ui
                            .action_button(
                                id.child(PLG_UNQUAR_BASE + idx as u64),
                                unq_r,
                                "Unquarantine",
                                ButtonKind::Plain,
                                true,
                            )
                            .clicked
                        {
                            action = Some(PreferencesAction::UnquarantinePlugin(idx));
                        }
                    }
                }

                action
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn lch_slider_row(
        &mut self,
        id: WidgetId,
        rect: Rect,
        label: &str,
        value: f32,
        default: f32,
        bipolar: bool,
        readout: &str,
    ) -> Option<f32> {
        let p = self.theme().palette;
        let (lbl, rest) = split_left(rect, 132.0_f32.min(rect.width * 0.35));
        let (val_r, slider_r) = split_right(rest, 68.0_f32.min(rest.width * 0.3));
        self.label(lbl, label, TEXT_12, p.text_secondary, Align::Start);
        let reply = self.slider(
            id,
            Rect::new(
                slider_r.x,
                slider_r.y,
                (slider_r.width - SPACE_2).max(0.0),
                slider_r.height,
            ),
            &Slider {
                value,
                default,
                bipolar,
                color: p.accent_selection,
            },
        );
        self.label(
            val_r,
            readout,
            TEXT_11.mono().tabular(),
            p.text_primary,
            Align::End,
        );
        reply.changed
    }
}

fn take_row(area: Rect, y: &mut f32, h: f32, gap: f32) -> Rect {
    let r = Rect::new(area.x, *y, area.width, h);
    *y += h + gap;
    r
}
