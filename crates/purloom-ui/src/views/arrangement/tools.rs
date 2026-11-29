#![allow(dead_code)]

use purloom_gfx::Rect;

use crate::{Key, Modifiers, Ui, WidgetId};

/// Arrangement editing tool mode (segmented toolbar, keys `1`–`5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ArrangeTool {
    #[default]
    Pointer,
    Range,
    Draw,
    Slice,
    Erase,
}

impl ArrangeTool {
    pub const ALL: [Self; 5] = [
        Self::Pointer,
        Self::Range,
        Self::Draw,
        Self::Erase,
        Self::Slice,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pointer => "Pointer",
            Self::Range => "Range",
            Self::Draw => "Draw",
            Self::Slice => "Slice",
            Self::Erase => "Erase",
        }
    }

    pub const fn shortcut_digit(self) -> u8 {
        match self {
            Self::Pointer => 1,
            Self::Range => 2,
            Self::Draw => 3,
            Self::Erase => 4,
            Self::Slice => 5,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Pointer => 0,
            Self::Range => 1,
            Self::Draw => 2,
            Self::Erase => 3,
            Self::Slice => 4,
        }
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Pointer),
            1 => Some(Self::Range),
            2 => Some(Self::Draw),
            3 => Some(Self::Erase),
            4 => Some(Self::Slice),
            _ => None,
        }
    }

    pub const fn from_key(key: Key) -> Option<Self> {
        match key {
            Key::Digit1 => Some(Self::Pointer),
            Key::Digit2 => Some(Self::Range),
            Key::Digit3 => Some(Self::Draw),
            Key::Digit4 => Some(Self::Erase),
            Key::Digit5 => Some(Self::Slice),
            _ => None,
        }
    }

    pub const fn action_id(self) -> &'static str {
        match self {
            Self::Pointer => "arrangement.tool.pointer",
            Self::Range => "arrangement.tool.range",
            Self::Draw => "arrangement.tool.draw",
            Self::Slice => "arrangement.tool.slice",
            Self::Erase => "arrangement.tool.erase",
        }
    }
}

/// Platform-aware modifier drag chord for clip body drags (Blueprint §2.2).
///
/// - Windows/Linux: plain = `Move`, `Ctrl` = `Copy`, `Ctrl+Alt` = `Link`, `Alt` = `Slip`
/// - macOS: plain = `Move`, `Option` (`alt`) = `Copy`, `Option+Cmd` (`alt+meta`) = `Link`, `Cmd` (`meta`) = `Slip`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DragChordMode {
    #[default]
    Move,
    Copy,
    Link,
    Slip,
}

impl DragChordMode {
    pub const fn ghost_label(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Copy => "Copy",
            Self::Link => "Link",
            Self::Slip => "Slip",
        }
    }

    pub const fn is_copy_or_link(self) -> bool {
        matches!(self, Self::Copy | Self::Link)
    }
}

/// Resolves the active clip-body drag chord from held keyboard modifiers.
pub const fn resolve_body_drag_chord(mods: Modifiers, mac: bool) -> DragChordMode {
    if mac {
        if mods.alt && mods.meta {
            DragChordMode::Link
        } else if mods.alt {
            DragChordMode::Copy
        } else if mods.meta {
            DragChordMode::Slip
        } else {
            DragChordMode::Move
        }
    } else if mods.control && mods.alt {
        DragChordMode::Link
    } else if mods.control {
        DragChordMode::Copy
    } else if mods.alt {
        DragChordMode::Slip
    } else {
        DragChordMode::Move
    }
}

/// Disambiguates `Alt+Click` (Target-Captured `Peek`) from `Alt+Drag` (Slip content).
///
/// When `Alt` is held without `Ctrl`/`Shift`/`Meta` and the pointer releases BEFORE crossing
/// `DRAG_THRESHOLD_PX`, it triggers `Peek` instead of slip or regular selection.
pub const fn is_peek_click(mods: Modifiers, mac: bool, crossed_drag_threshold: bool) -> bool {
    if crossed_drag_threshold || mods.shift {
        return false;
    }
    if mac {
        mods.alt && !mods.meta && !mods.control
    } else {
        mods.alt && !mods.control && !mods.meta
    }
}

/// Draws the segmented Arrangement tool selector (`Pointer | Range | Draw | Erase | Slice`).
pub fn draw_tool_bar(
    ui: &mut Ui,
    id: WidgetId,
    rect: Rect,
    active: ArrangeTool,
) -> Option<ArrangeTool> {
    let labels = [
        ArrangeTool::Pointer.label(),
        ArrangeTool::Range.label(),
        ArrangeTool::Draw.label(),
        ArrangeTool::Erase.label(),
        ArrangeTool::Slice.label(),
    ];
    let picked = ui.segmented(id, rect, &labels, active.index())?;
    ArrangeTool::from_index(picked)
}
