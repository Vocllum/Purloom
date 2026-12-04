//! Purloom Studio v2 UI core: Figma tokens and theme materials, CJK + serif text shaping,
//! Taffy layout and the musical canvas viewport, same-frame hit testing, spring motion,
//! the unified overlay z-stack and the single `Workspace` model.
//!
//! Frame contract for the shell:
//! 1. `Workspace` → `LayoutTree::compute` → rects.
//! 2. Widgets register `HitRegion`s into `HitStack` (after `begin_frame`).
//! 3. Queued `InputEvent`s → `InputState::handle(&hits)` → `UiEvent`s → `WorkspaceMsg`s.
//! 4. `SpringClock::tick(dt)`; paint `Command`s; request another frame while animating.

pub mod hit;
pub mod i18n;
pub mod input;
pub mod layout;
pub mod material;
pub mod motion;
pub mod overlay;
pub mod text;
pub mod theme_pack;
pub mod tokens;
pub mod workspace;

pub use hit::{
    CursorIcon, HitRegion, HitStack, Sense, WidgetId, SMALL_TARGET_MAX_PX, SMALL_TARGET_SLOP,
};
pub use i18n::{Locale, UiStr};
pub use input::{
    next_focus, InputEvent, InputState, Key, Modifiers, PointerButton, UiEvent, VelocityTracker,
};
pub use layout::{sty, CanvasViewport, LayoutError, LayoutTree, NodeKey, PPQ};
pub use material::{
    paper_grain_mask, AmbientClock, BrushedMetal, ClipBodyMaterial, ClipHeaderMaterial,
    ClipMaterialSpec, ControlCraft, ControlCraftParams, Elevation, Material, ShadowKind,
    ShadowLayer, SheetMaterialSpec, ThemeCraft, TransportMood,
};
pub use motion::{
    nearest_snap, project, rubber_band, rubber_band_clamp, springs, AnimKey, SpringClock,
};
pub use overlay::{
    place_popover, Dismiss, OverlayEntry, OverlayId, OverlayStack, Placement, Side, ZLayer,
};
pub use text::{ShapedGlyph, ShapedText, TextAlign, TextEngine, ELLIPSIS};
pub use theme_pack::{
    load_backdrop_image_file, resolve_safe_pack_image_path, BackdropFit, BackdropShaderKind,
    BackdropShaderParams, BackdropSpec, CuratedThemeKind, LoadedBackdropImage, LoadedThemePack,
    PaletteOverrides, ThemeManifest, ThemePack, ThemePackError, MAX_BACKDROP_IMAGE_BYTES,
    MAX_BACKDROP_IMAGE_DIM, MAX_BACKDROP_IMAGE_PIXELS, THEME_PACK_SCHEMA_VERSION,
};
pub use tokens::{
    adapt_custom_clip_color, clip_tint, radius, space, type_scale, wcag_contrast_ratio, ClayBudget,
    ClipHue, ClipTint, ColorRole, FontRole, Palette, ThemeId, TypeStyle,
};
pub use workspace::{
    AmbientMode, BottomTab, LeftTab, PanelSnapshot, PeekState, PeekTarget, RightTab, ViewPreset,
    Workspace, WorkspaceMsg,
};

pub use purloom_gfx as gfx;

#[cfg(test)]
mod tests;
