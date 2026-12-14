//! The single serializable workspace model (replaces the five legacy nav models) and its
//! reducer. Every panel change goes through [`Workspace::update`].

use serde::{Deserialize, Serialize};

use crate::i18n::Locale;
use crate::material::{ControlCraft, ThemeCraft};
use crate::theme_pack::{LoadedBackdropImage, LoadedThemePack, ThemePack};
use crate::tokens::{Palette, ThemeId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewPreset {
    #[default]
    Arrange,
    Mix,
    Edit,
}

impl ViewPreset {
    pub const ALL: [ViewPreset; 3] = [Self::Arrange, Self::Mix, Self::Edit];

    const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LeftTab {
    #[default]
    Inspector,
    Track,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BottomTab {
    #[default]
    Devices,
    Clip,
    Mixer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RightTab {
    #[default]
    Browser,
    Project,
    Assistant,
}

/// What a floating Peek shows (stable project IDs, never indices).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeekTarget {
    Clip(u64),
    Device(u64),
    Track(u64),
    Crossfade(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PeekState {
    pub id: u64,
    pub target: PeekTarget,
    /// Source rect `[x, y, w, h]` the card grows from and returns to.
    pub anchor: [f32; 4],
    /// User drag offset from the auto placement.
    pub offset: [f32; 2],
    /// Pinned peeks survive Esc and click-outside.
    pub pinned: bool,
}

impl PeekState {
    pub fn new(id: u64, target: PeekTarget, anchor: [f32; 4]) -> Self {
        Self {
            id,
            target,
            anchor,
            offset: [0.0, 0.0],
            pinned: false,
        }
    }
}

pub const LEFT_WIDTH: (f32, f32, f32) = (220.0, 272.0, 420.0);
pub const RIGHT_WIDTH: (f32, f32, f32) = (240.0, 292.0, 440.0);
pub const BOTTOM_HEIGHT: (f32, f32, f32) = (160.0, 264.0, 640.0);
pub const MAX_PEEKS: usize = 3;

/// Panel configuration remembered per view preset.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelSnapshot {
    pub left_open: bool,
    pub left_width: f32,
    pub left_tab: LeftTab,
    pub bottom_open: bool,
    pub bottom_height: f32,
    pub bottom_tab: BottomTab,
    pub right_open: bool,
    pub right_width: f32,
    pub right_tab: RightTab,
}

impl PanelSnapshot {
    pub const fn preset_default(preset: ViewPreset) -> Self {
        let base = Self {
            left_open: true,
            left_width: LEFT_WIDTH.1,
            left_tab: LeftTab::Inspector,
            bottom_open: true,
            bottom_height: BOTTOM_HEIGHT.1,
            bottom_tab: BottomTab::Devices,
            right_open: true,
            right_width: RIGHT_WIDTH.1,
            right_tab: RightTab::Browser,
        };
        match preset {
            ViewPreset::Arrange => base,
            ViewPreset::Mix => Self {
                bottom_tab: BottomTab::Mixer,
                bottom_height: 440.0,
                ..base
            },
            ViewPreset::Edit => Self {
                bottom_open: false,
                bottom_tab: BottomTab::Clip,
                ..base
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AmbientMode {
    Off,
    Static,
    #[default]
    Calm,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub theme: ThemeId,
    /// Optional external JSON theme palette override (e.g. `anodized_aluminum.json`).
    #[serde(default)]
    pub custom_palette: Option<Palette>,
    /// Display name for the active custom theme override, if any.
    #[serde(default)]
    pub custom_theme_name: Option<String>,
    /// Optional declarative theme pack (backdrop, clip material, sheet material, craft).
    #[serde(default)]
    pub custom_theme_pack: Option<ThemePack>,
    /// Decoded custom backdrop bitmap for `custom_theme_pack`, if `BackdropSpec::Image`.
    #[serde(skip)]
    pub custom_backdrop_image: Option<LoadedBackdropImage>,
    /// Optional explicit control craft override decoupled from the active theme/material.
    #[serde(default)]
    pub craft_override: Option<ControlCraft>,
    pub view_preset: ViewPreset,
    pub left_open: bool,
    pub left_width: f32,
    pub left_tab: LeftTab,
    pub inspector_sections: [bool; 4],
    pub inspector_collapsed: bool,
    #[serde(skip)]
    pub inspector_scroll: [f32; 2],
    pub bottom_open: bool,
    pub bottom_height: f32,
    #[serde(default)]
    pub bottom_height_before_lanes_expand: Option<f32>,
    pub bottom_tab: BottomTab,
    pub right_open: bool,
    pub right_width: f32,
    pub right_tab: RightTab,
    pub peeks: Vec<PeekState>,
    pub layout_edit_mode: bool,
    pub locale: Locale,
    pub ambient_mode: AmbientMode,
    pub reduced_motion: bool,
    pub reduce_transparency: bool,
    /// Footer context line, e.g. `Ladder 24 › Cutoff 2.40 kHz [1.12 kHz]`. Not persisted.
    #[serde(skip)]
    pub hover_hint: Option<String>,
    pub preset_memory: [PanelSnapshot; 3],
    pub focus_restore: Option<PanelSnapshot>,
    #[serde(default = "default_pinned_actions")]
    pub pinned_actions: Vec<String>,
}

pub fn default_pinned_actions() -> Vec<String> {
    vec![
        "split".to_owned(),
        "duplicate".to_owned(),
        "reverse".to_owned(),
        "normalize".to_owned(),
        "octave_up".to_owned(),
        "quantize".to_owned(),
        "bounce".to_owned(),
        "consolidate".to_owned(),
    ]
}

impl Default for Workspace {
    fn default() -> Self {
        let mut ws = Self {
            theme: ThemeId::Day,
            custom_palette: None,
            custom_theme_name: None,
            custom_theme_pack: None,
            custom_backdrop_image: None,
            craft_override: None,
            view_preset: ViewPreset::Arrange,
            left_open: true,
            left_width: LEFT_WIDTH.1,
            left_tab: LeftTab::Inspector,
            inspector_sections: [true; 4],
            inspector_collapsed: false,
            inspector_scroll: [0.0; 2],
            bottom_open: true,
            bottom_height: BOTTOM_HEIGHT.1,
            bottom_height_before_lanes_expand: None,
            bottom_tab: BottomTab::Devices,
            right_open: true,
            right_width: RIGHT_WIDTH.1,
            right_tab: RightTab::Browser,
            peeks: Vec::new(),
            layout_edit_mode: false,
            locale: Locale::ZhCn,
            ambient_mode: AmbientMode::Calm,
            reduced_motion: false,
            reduce_transparency: false,
            hover_hint: None,
            preset_memory: ViewPreset::ALL.map(PanelSnapshot::preset_default),
            focus_restore: None,
            pinned_actions: default_pinned_actions(),
        };
        ws.apply(PanelSnapshot::preset_default(ViewPreset::Arrange));
        ws
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum WorkspaceMsg {
    SetTheme(ThemeId),
    SetCustomPalette(Option<(String, Palette)>),
    SetThemePack(Option<Box<LoadedThemePack>>),
    SetControlCraft(Option<ControlCraft>),
    CycleTheme,
    SetPreset(ViewPreset),
    ToggleLeft,
    /// Selecting the active tab of an open panel closes it (Figma bar/panel toggle).
    SetLeftTab(LeftTab),
    ResizeLeft(f32),
    ToggleBottom,
    SetBottomTab(BottomTab),
    ResizeBottom(f32),
    /// Toggles 2-lane device dock height (`412.0`), remembering and restoring the prior height.
    ToggleBottomLanesExpand,
    ToggleRight,
    SetRightTab(RightTab),
    ResizeRight(f32),
    OpenPeek(PeekState),
    ClosePeek(u64),
    PinPeek(u64, bool),
    MovePeek(u64, [f32; 2]),
    /// Dropping a Peek on the dock turns it into the matching dock tab.
    PromotePeek(u64),
    ToggleLayoutEdit,
    /// Hide every panel; again restores them.
    ToggleFocusMode,
    SetLocale(Locale),
    SetAmbientMode(AmbientMode),
    SetReducedMotion(bool),
    SetReduceTransparency(bool),
    SetHoverHint(Option<String>),
    TogglePinnedAction(String),
    SetPinnedActions(Vec<String>),
    Escape,
}

impl Workspace {
    pub fn snapshot(&self) -> PanelSnapshot {
        PanelSnapshot {
            left_open: self.left_open,
            left_width: self.left_width,
            left_tab: self.left_tab,
            bottom_open: self.bottom_open,
            bottom_height: self.bottom_height,
            bottom_tab: self.bottom_tab,
            right_open: self.right_open,
            right_width: self.right_width,
            right_tab: self.right_tab,
        }
    }

    fn apply(&mut self, s: PanelSnapshot) {
        self.left_open = s.left_open;
        self.left_width = s.left_width.clamp(LEFT_WIDTH.0, LEFT_WIDTH.2);
        self.left_tab = s.left_tab;
        self.bottom_open = s.bottom_open;
        self.bottom_height = s.bottom_height.clamp(BOTTOM_HEIGHT.0, BOTTOM_HEIGHT.2);
        self.bottom_tab = s.bottom_tab;
        self.right_open = s.right_open;
        self.right_width = s.right_width.clamp(RIGHT_WIDTH.0, RIGHT_WIDTH.2);
        self.right_tab = s.right_tab;
    }

    pub fn is_focus_mode(&self) -> bool {
        self.focus_restore.is_some()
    }

    /// Returns the active semantic palette (external JSON theme override if loaded, else built-in).
    pub fn active_palette(&self) -> Palette {
        self.custom_palette.unwrap_or(*self.theme.palette())
    }

    /// Active theme display name (custom theme name if loaded, else built-in theme name).
    pub fn active_theme_name(&self) -> &str {
        self.custom_theme_name
            .as_deref()
            .unwrap_or_else(|| self.theme.name())
    }

    /// Resolves the active [`ThemeCraft`] from any loaded `ThemePack`, legacy custom palette,
    /// built-in theme, `craft_override`, and `reduce_transparency`.
    pub fn active_craft(&self) -> ThemeCraft {
        let target_pal = self.active_palette();
        let base_craft = if let Some(pack) = &self.custom_theme_pack {
            pack.to_theme_craft(&target_pal)
        } else if self.custom_palette.is_some()
            && self
                .active_theme_name()
                .to_ascii_lowercase()
                .contains("alumin")
        {
            ThemeCraft::anodized_aluminum(target_pal.select.with_alpha(0.28))
        } else {
            ThemeCraft::for_theme(self.theme)
        };
        match self.craft_override {
            Some(override_craft) => base_craft.with_control_craft(override_craft),
            None => base_craft,
        }
        .with_reduce_transparency(self.reduce_transparency)
    }

    /// Applies `msg`; returns whether anything changed (skip relayout when `false`).
    pub fn update(&mut self, msg: WorkspaceMsg) -> bool {
        let before = self.clone();
        self.reduce(msg);
        if self.focus_restore.is_some() && (self.left_open || self.bottom_open || self.right_open) {
            // Opening any panel exits focus mode without restoring the others.
            self.focus_restore = None;
        }
        *self != before
    }

    fn reduce(&mut self, msg: WorkspaceMsg) {
        use WorkspaceMsg as M;
        match msg {
            M::SetTheme(t) => {
                self.theme = t;
                self.custom_palette = None;
                self.custom_theme_name = None;
                self.custom_theme_pack = None;
                self.custom_backdrop_image = None;
            }
            M::SetCustomPalette(custom) => match custom {
                Some((name, pal)) => {
                    if pal.is_dark() != self.theme.is_dark() {
                        self.theme = if pal.is_dark() {
                            ThemeId::Night
                        } else {
                            ThemeId::Day
                        };
                    }
                    self.custom_palette = Some(pal);
                    self.custom_theme_name = Some(name);
                    self.custom_theme_pack = None;
                    self.custom_backdrop_image = None;
                }
                None => {
                    self.custom_palette = None;
                    self.custom_theme_name = None;
                    self.custom_theme_pack = None;
                    self.custom_backdrop_image = None;
                }
            },
            M::SetThemePack(loaded) => match loaded {
                Some(loaded) => {
                    self.theme = loaded.effective_theme_id();
                    self.custom_palette = Some(loaded.palette);
                    self.custom_theme_name = Some(loaded.pack.name.clone());
                    self.custom_theme_pack = Some(loaded.pack);
                    self.custom_backdrop_image = loaded.backdrop_image;
                }
                None => {
                    self.custom_palette = None;
                    self.custom_theme_name = None;
                    self.custom_theme_pack = None;
                    self.custom_backdrop_image = None;
                }
            },
            M::SetControlCraft(craft) => self.craft_override = craft,
            M::CycleTheme => {
                self.custom_palette = None;
                self.custom_theme_name = None;
                self.custom_theme_pack = None;
                self.custom_backdrop_image = None;
                let i = ThemeId::ALL
                    .iter()
                    .position(|&t| t == self.theme)
                    .unwrap_or(0);
                self.theme = ThemeId::ALL[(i + 1) % ThemeId::ALL.len()];
            }
            M::SetPreset(p) if p != self.view_preset => {
                self.focus_restore = None;
                self.preset_memory[self.view_preset.index()] = self.snapshot();
                self.view_preset = p;
                self.apply(self.preset_memory[p.index()]);
            }
            M::SetPreset(_) => {}
            M::ToggleLeft => self.left_open = !self.left_open,
            M::SetLeftTab(tab) => {
                self.left_open = !(self.left_open && self.left_tab == tab);
                self.left_tab = tab;
            }
            M::ResizeLeft(w) => self.left_width = w.clamp(LEFT_WIDTH.0, LEFT_WIDTH.2),
            M::ToggleBottom => self.bottom_open = !self.bottom_open,
            M::SetBottomTab(tab) => {
                self.bottom_open = !(self.bottom_open && self.bottom_tab == tab);
                self.bottom_tab = tab;
            }
            M::ResizeBottom(h) => {
                let clamped = h.clamp(BOTTOM_HEIGHT.0, BOTTOM_HEIGHT.2);
                self.bottom_height = clamped;
                if clamped < 352.0 {
                    self.bottom_height_before_lanes_expand = None;
                }
            }
            M::ToggleBottomLanesExpand => {
                self.bottom_open = true;
                self.bottom_tab = BottomTab::Devices;
                if self.bottom_height >= 352.0 {
                    let restore = self
                        .bottom_height_before_lanes_expand
                        .take()
                        .unwrap_or(BOTTOM_HEIGHT.1);
                    self.bottom_height = restore.clamp(BOTTOM_HEIGHT.0, BOTTOM_HEIGHT.2);
                } else {
                    self.bottom_height_before_lanes_expand = Some(self.bottom_height);
                    self.bottom_height = 412.0;
                }
            }
            M::ToggleRight => self.right_open = !self.right_open,
            M::SetRightTab(tab) => {
                self.right_open = !(self.right_open && self.right_tab == tab);
                self.right_tab = tab;
            }
            M::ResizeRight(w) => self.right_width = w.clamp(RIGHT_WIDTH.0, RIGHT_WIDTH.2),
            M::OpenPeek(peek) => {
                self.peeks
                    .retain(|p| p.id != peek.id && p.target != peek.target);
                if self.peeks.len() >= MAX_PEEKS {
                    if let Some(i) = self.peeks.iter().position(|p| !p.pinned) {
                        self.peeks.remove(i);
                    } else {
                        return;
                    }
                }
                self.peeks.push(peek);
            }
            M::ClosePeek(id) => self.peeks.retain(|p| p.id != id),
            M::PinPeek(id, pinned) => {
                if let Some(p) = self.peeks.iter_mut().find(|p| p.id == id) {
                    p.pinned = pinned;
                }
            }
            M::MovePeek(id, offset) => {
                if let Some(p) = self.peeks.iter_mut().find(|p| p.id == id) {
                    p.offset = offset;
                }
            }
            M::PromotePeek(id) => {
                if let Some(i) = self.peeks.iter().position(|p| p.id == id) {
                    let peek = self.peeks.remove(i);
                    self.bottom_open = true;
                    self.bottom_tab = match peek.target {
                        PeekTarget::Device(_) | PeekTarget::Track(_) => BottomTab::Devices,
                        PeekTarget::Clip(_) | PeekTarget::Crossfade(_) => BottomTab::Clip,
                    };
                }
            }
            M::ToggleLayoutEdit => self.layout_edit_mode = !self.layout_edit_mode,
            M::ToggleFocusMode => match self.focus_restore.take() {
                Some(s) => self.apply(s),
                None => {
                    self.focus_restore = Some(self.snapshot());
                    self.left_open = false;
                    self.bottom_open = false;
                    self.right_open = false;
                }
            },
            M::SetLocale(l) => self.locale = l,
            M::SetAmbientMode(mode) => self.ambient_mode = mode,
            M::SetReducedMotion(v) => self.reduced_motion = v,
            M::SetReduceTransparency(v) => self.reduce_transparency = v,
            M::SetHoverHint(h) => self.hover_hint = h,
            M::TogglePinnedAction(action_id) => {
                if let Some(pos) = self.pinned_actions.iter().position(|id| id == &action_id) {
                    self.pinned_actions.remove(pos);
                } else if !action_id.trim().is_empty() && self.pinned_actions.len() < 12 {
                    self.pinned_actions.push(action_id);
                }
            }
            M::SetPinnedActions(actions) => {
                let mut dedup = Vec::with_capacity(actions.len().min(12));
                for a in actions {
                    if !a.trim().is_empty() && !dedup.contains(&a) && dedup.len() < 12 {
                        dedup.push(a);
                    }
                }
                self.pinned_actions = dedup;
            }
            M::Escape => {
                if let Some(i) = self.peeks.iter().rposition(|p| !p.pinned) {
                    self.peeks.remove(i);
                } else if self.layout_edit_mode {
                    self.layout_edit_mode = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_restore_their_own_panel_memory() {
        let mut ws = Workspace::default();
        assert_eq!(ws.locale, Locale::ZhCn);
        assert_eq!((ws.bottom_open, ws.bottom_tab), (true, BottomTab::Devices));
        assert!(ws.update(WorkspaceMsg::SetPreset(ViewPreset::Mix)));
        assert_eq!(ws.bottom_tab, BottomTab::Mixer);
        assert_eq!(ws.bottom_height, 440.0);
        ws.update(WorkspaceMsg::ResizeBottom(520.0));
        ws.update(WorkspaceMsg::SetPreset(ViewPreset::Edit));
        assert!(!ws.bottom_open);
        ws.update(WorkspaceMsg::SetPreset(ViewPreset::Mix));
        assert_eq!(
            ws.bottom_height, 520.0,
            "Mix remembers the user's dock height"
        );
        ws.update(WorkspaceMsg::SetPreset(ViewPreset::Arrange));
        assert_eq!(ws.bottom_tab, BottomTab::Devices);
        assert!(!ws.update(WorkspaceMsg::SetPreset(ViewPreset::Arrange)));
    }

    #[test]
    fn tab_toggle_resize_clamp_and_focus_mode() {
        let mut ws = Workspace::default();
        ws.update(WorkspaceMsg::SetLeftTab(LeftTab::Inspector));
        assert!(!ws.left_open, "clicking the active tab closes the panel");
        ws.update(WorkspaceMsg::SetLeftTab(LeftTab::Track));
        assert!(ws.left_open && ws.left_tab == LeftTab::Track);
        ws.update(WorkspaceMsg::ResizeRight(9999.0));
        assert_eq!(ws.right_width, RIGHT_WIDTH.2);
        ws.update(WorkspaceMsg::ToggleFocusMode);
        assert!(!ws.left_open && !ws.bottom_open && !ws.right_open && ws.is_focus_mode());
        ws.update(WorkspaceMsg::ToggleFocusMode);
        assert!(ws.left_open && ws.bottom_open && ws.right_open);
    }

    #[test]
    fn peeks_cap_pin_escape_and_promote() {
        let mut ws = Workspace::default();
        for i in 0..4 {
            ws.update(WorkspaceMsg::OpenPeek(PeekState::new(
                i,
                PeekTarget::Clip(i),
                [0.0; 4],
            )));
        }
        assert_eq!(ws.peeks.len(), MAX_PEEKS);
        assert_eq!(ws.peeks[0].id, 1, "oldest unpinned evicted");
        ws.update(WorkspaceMsg::PinPeek(3, true));
        ws.update(WorkspaceMsg::Escape);
        assert!(
            ws.peeks.iter().all(|p| p.id != 2),
            "Esc closes newest unpinned"
        );
        ws.update(WorkspaceMsg::PromotePeek(3));
        assert_eq!((ws.bottom_open, ws.bottom_tab), (true, BottomTab::Clip));
        ws.update(WorkspaceMsg::ToggleLayoutEdit);
        ws.update(WorkspaceMsg::Escape);
        ws.update(WorkspaceMsg::Escape);
        assert!(!ws.layout_edit_mode && ws.peeks.is_empty());
    }

    #[test]
    fn set_theme_pack_and_custom_palette_sync_dark_light_polarity() {
        use crate::theme_pack::{BackdropShaderKind, BackdropSpec, PaletteOverrides};

        let mut ws = Workspace::default();
        assert_eq!(ws.theme, ThemeId::Day);
        assert!(!ws.theme.is_dark());

        // 1. Loading a Night-based ThemePack from Day switches workspace.theme to Night.
        let night_pack = ThemePack {
            schema_version: 1,
            id: "dark_night".to_owned(),
            name: "Dark Night".to_owned(),
            base_preset: Some(ThemeId::Night),
            palette: PaletteOverrides::default(),
            control_craft: Some(ControlCraft::Glaze),
            craft_params: None,
            backdrop: Some(BackdropSpec::Shader {
                shader: BackdropShaderKind::NightMoonlit,
                params: Default::default(),
            }),
            clip_material: None,
            sheet_material: None,
        };
        let night_pal = night_pack.resolved_palette();
        let night_craft = night_pack.to_theme_craft(&night_pal);
        ws.update(WorkspaceMsg::SetThemePack(Some(Box::new(
            LoadedThemePack {
                pack: night_pack,
                palette: night_pal,
                craft: night_craft,
                backdrop_image: None,
            },
        ))));
        assert_eq!(ws.theme, ThemeId::Night);
        assert!(ws.theme.is_dark());
        assert_eq!(ws.active_theme_name(), "Dark Night");

        // 2. Loading a light ThemePack (e.g. frost_glass.json) from Night restores light polarity.
        let frost_json = include_str!("../../purloom-app/tests/fixtures/themes/frost_glass.json");
        let frost_pack = ThemePack::from_json_str(frost_json).expect("parse frost_glass.json");
        let frost_pal = frost_pack.resolved_palette();
        let frost_craft = frost_pack.to_theme_craft(&frost_pal);
        ws.update(WorkspaceMsg::SetThemePack(Some(Box::new(
            LoadedThemePack {
                pack: frost_pack,
                palette: frost_pal,
                craft: frost_craft,
                backdrop_image: None,
            },
        ))));
        assert_eq!(ws.theme, ThemeId::Day);
        assert!(!ws.theme.is_dark());
        assert_eq!(ws.active_theme_name(), "Frost Glass");

        // 3. Mismatched base_preset ("Day") with dark sheet override resolves to Night polarity.
        let override_dark_pack = ThemePack {
            schema_version: 1,
            id: "override_dark".to_owned(),
            name: "Override Dark".to_owned(),
            base_preset: Some(ThemeId::Day),
            palette: PaletteOverrides {
                sheet: Some(crate::tokens::NIGHT.sheet),
                ink: Some(crate::tokens::NIGHT.ink),
                ..PaletteOverrides::default()
            },
            control_craft: Some(ControlCraft::Glaze),
            craft_params: None,
            backdrop: Some(BackdropSpec::Solid),
            clip_material: None,
            sheet_material: None,
        };
        let od_pal = override_dark_pack.resolved_palette();
        let od_craft = override_dark_pack.to_theme_craft(&od_pal);
        ws.update(WorkspaceMsg::SetThemePack(Some(Box::new(
            LoadedThemePack {
                pack: override_dark_pack,
                palette: od_pal,
                craft: od_craft,
                backdrop_image: None,
            },
        ))));
        assert_eq!(ws.theme, ThemeId::Night);
        assert!(ws.theme.is_dark());

        // 4. Tide-based light ThemePack preserves ThemeId::Tide.
        let tide_pack = ThemePack {
            schema_version: 1,
            id: "custom_tide".to_owned(),
            name: "Custom Tide".to_owned(),
            base_preset: Some(ThemeId::Tide),
            palette: PaletteOverrides::default(),
            control_craft: None,
            craft_params: None,
            backdrop: None,
            clip_material: None,
            sheet_material: None,
        };
        let tide_pal = tide_pack.resolved_palette();
        let tide_craft = tide_pack.to_theme_craft(&tide_pal);
        ws.update(WorkspaceMsg::SetThemePack(Some(Box::new(
            LoadedThemePack {
                pack: tide_pack,
                palette: tide_pal,
                craft: tide_craft,
                backdrop_image: None,
            },
        ))));
        assert_eq!(ws.theme, ThemeId::Tide);
        assert!(!ws.theme.is_dark());

        // 5. Legacy SetCustomPalette syncs polarity too.
        ws.update(WorkspaceMsg::SetCustomPalette(Some((
            "Night Custom".to_owned(),
            crate::tokens::NIGHT,
        ))));
        assert_eq!(ws.theme, ThemeId::Night);
        ws.update(WorkspaceMsg::SetCustomPalette(Some((
            "Day Custom".to_owned(),
            crate::tokens::DAY,
        ))));
        assert_eq!(ws.theme, ThemeId::Day);
    }
}
