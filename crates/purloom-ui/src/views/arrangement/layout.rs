use purloom_gfx::Rect;

use crate::layout::{split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{ARRANGEMENT_BAR, LOOP_BAR_HEIGHT, RULER_HEIGHT, TRACK_HEADER_WIDTH};
use crate::views::launcher::{
    LauncherDockMode, DOCKED_SCENE_WIDTH, DOCKED_SPLITTER_WIDTH, DOCKED_STOP_WIDTH,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrangementLayout {
    pub headers: Rect,
    pub ruler: Rect,
    pub loop_bar: Rect,
    pub rows: Rect,
    pub hbar: Rect,
    pub vbar: Rect,
    pub corner: Rect,
}

pub fn arrangement_layout(rect: Rect) -> ArrangementLayout {
    let rect = tidy(rect);
    let (headers, body) = split_left(rect, TRACK_HEADER_WIDTH.min((rect.width / 3.0).floor()));
    let (top, below) = split_top(body, RULER_HEIGHT + LOOP_BAR_HEIGHT);
    let (ruler, loop_bar) = split_top(top, RULER_HEIGHT);
    let (bottom, middle) = split_bottom(below, ARRANGEMENT_BAR);
    let (vbar, rows) = split_right(middle, ARRANGEMENT_BAR);
    let (corner, hbar) = split_right(bottom, ARRANGEMENT_BAR);
    ArrangementLayout {
        headers,
        ruler,
        loop_bar,
        rows,
        hbar,
        vbar,
        corner,
    }
}

/// Bitwig-style co-planar Arrangement layout with an internal docked `Scene = Column` Launcher:
/// `[headers | launcher (scene cols + stop col) | splitter | timeline | vbar]`.
///
/// Guarantees 1:1 vertical alignment:
/// - `launcher_header.y == ruler.y` and `launcher_header.bottom() == loop_bar.bottom()`
/// - `launcher_rows.y == rows.y` and `launcher_rows.height == rows.height`
/// - `launcher_hbar.y == hbar.y` and `launcher_hbar.height == hbar.height`
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockedArrangementLayout {
    pub headers: Rect,
    pub launcher_header: Rect,
    pub launcher_rows: Rect,
    pub launcher_hbar: Rect,
    pub splitter: Rect,
    pub ruler: Rect,
    pub loop_bar: Rect,
    pub rows: Rect,
    pub hbar: Rect,
    pub vbar: Rect,
    pub corner: Rect,
}

#[allow(dead_code)]
impl DockedArrangementLayout {
    /// Projects into the legacy `ArrangementLayout` (headers + timeline portion).
    pub const fn as_legacy(&self) -> ArrangementLayout {
        ArrangementLayout {
            headers: self.headers,
            ruler: self.ruler,
            loop_bar: self.loop_bar,
            rows: self.rows,
            hbar: self.hbar,
            vbar: self.vbar,
            corner: self.corner,
        }
    }
}

/// Computes the co-planar docked Arrangement + `Scene = Column` Launcher geometry.
#[allow(dead_code)]
pub fn docked_arrangement_layout(
    rect: Rect,
    header_width: f32,
    launcher_mode: LauncherDockMode,
    requested_launcher_width: f32,
) -> DockedArrangementLayout {
    let rect = tidy(rect);
    let top_h = RULER_HEIGHT + LOOP_BAR_HEIGHT;

    let clean_header = if header_width.is_finite() && header_width > 0.0 {
        header_width
    } else {
        TRACK_HEADER_WIDTH
    };
    let (headers, after_headers) = split_left(rect, clean_header.min((rect.width / 3.0).floor()));

    // Reserve rightmost vertical scrollbar column shared by headers/launcher/timeline.
    let (vbar_col, workspace) = split_right(after_headers, ARRANGEMENT_BAR);
    let (_, vbar_below_top) = split_top(vbar_col, top_h);
    let (corner, vbar) = split_bottom(vbar_below_top, ARRANGEMENT_BAR);

    // Compute launcher width + splitter width cleanly without starving the timeline.
    let desired_launcher = match launcher_mode {
        LauncherDockMode::Hidden => 0.0,
        LauncherDockMode::Compact => DOCKED_SCENE_WIDTH + DOCKED_STOP_WIDTH,
        LauncherDockMode::Columns(cols) => {
            if requested_launcher_width.is_finite()
                && requested_launcher_width >= DOCKED_SCENE_WIDTH + DOCKED_STOP_WIDTH
            {
                requested_launcher_width
            } else {
                f32::from(cols.max(1)) * DOCKED_SCENE_WIDTH + DOCKED_STOP_WIDTH
            }
        }
        LauncherDockMode::FullPage => workspace.width,
    };

    let (launcher_w, splitter_w) = match launcher_mode {
        LauncherDockMode::Hidden => (0.0, 0.0),
        LauncherDockMode::FullPage => (workspace.width, 0.0),
        LauncherDockMode::Compact | LauncherDockMode::Columns(_) => {
            let max_launcher = (workspace.width - 120.0 - DOCKED_SPLITTER_WIDTH).max(0.0);
            let clamped = desired_launcher.clamp(0.0, max_launcher).floor();
            if clamped > 0.0 {
                (
                    clamped,
                    DOCKED_SPLITTER_WIDTH.min((workspace.width - clamped).max(0.0)),
                )
            } else {
                (0.0, 0.0)
            }
        }
    };

    let (launcher_col, after_launcher) = split_left(workspace, launcher_w);
    let (splitter, timeline_col) = split_left(after_launcher, splitter_w);

    let (launcher_header, launcher_below) = split_top(launcher_col, top_h);
    let (launcher_hbar, launcher_rows) = split_bottom(launcher_below, ARRANGEMENT_BAR);

    let (timeline_top, timeline_below) = split_top(timeline_col, top_h);
    let (ruler, loop_bar) = split_top(timeline_top, RULER_HEIGHT);
    let (hbar, rows) = split_bottom(timeline_below, ARRANGEMENT_BAR);

    DockedArrangementLayout {
        headers,
        launcher_header,
        launcher_rows,
        launcher_hbar,
        splitter,
        ruler,
        loop_bar,
        rows,
        hbar,
        vbar,
        corner,
    }
}
