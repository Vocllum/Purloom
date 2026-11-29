use purloom_core::{
    ClipId, Command, LauncherClip, LauncherSlot, LoopRange, Project, Tick, TrackId,
    CLIP_GAIN_MAX_DB as CORE_CLIP_GAIN_MAX_DB, CLIP_GAIN_MIN_DB as CORE_CLIP_GAIN_MIN_DB, MAX_TIME,
};
use purloom_gfx::{Color, Command as GfxCommand, Rect};
use purloom_ui::layout::{inset, split_left, split_top};
use purloom_ui::theme::{RADIUS_MARK, SPACE_2, TEXT_10, TEXT_12};
use purloom_ui::views::{
    docked_arrangement_layout, ArrangementAction, ArrangementLayout, ArrangementOutput,
    ArrangementView, DockedArrangementAction, DockedArrangementOutput, DockedArrangementView,
    DockedClipView, DockedLaunchCell, DockedLauncherAction, DockedLauncherView, DockedTrackInfo,
    DockedTrackView, DragChordMode, DragPhase, FadeView, LaneKind, LatencyBadgeView,
    LauncherAction, MonitorModeView, PeekTarget, PendingKind, PendingLaunchView, PlaybackOwner,
    RangeBarAction, RangeSelection, SceneColumn, ShareView, TakeLaneView, Tone, TrackBands,
    TrackKey, TrackKindView, TrackPlaybackArbitration, DEFAULT_TRACK_HEIGHT,
};
use purloom_ui::{Align, Modifiers, Ui};

use super::shell::{WorkbenchPaneHost, LAUNCHER_FULL_ROOT, SWITCHER_HEIGHT};
use crate::editor::AppAction;
use crate::studio::{
    ArbitrationOwner, ArbitrationPending, BounceTarget, FreezeOptions, GraphCompileSummary,
    MemberCommitAction, ShareMode, Studio, TrackArbitrationSnapshot,
};
use crate::workbench::names::{self, asset_name, track_color};
use crate::workbench::{launcher, notes, Workbench};

const MIN_SCENES: u32 = 6;
const TRACK_COLOR_LABELS: [&str; 8] = [
    "Blue", "Olive", "Amber", "Copper", "Violet", "Teal", "Green", "Rose",
];

pub(super) fn track_color_label(track: TrackId) -> &'static str {
    TRACK_COLOR_LABELS[(track.0 % TRACK_COLOR_LABELS.len() as u64) as usize]
}
pub(super) fn share_view_for_clip(studio: &Studio, clip: ClipId) -> (ShareView, Option<Color>) {
    match studio.clip_share_mode(clip) {
        ShareMode::Independent => (ShareView::Independent, None),
        ShareMode::Linked(pool_id) => {
            let members = studio.clip_pool_members(pool_id);
            let count = members.len().clamp(1, usize::from(u16::MAX)) as u16;
            let index = members
                .iter()
                .position(|&m| m == clip)
                .map_or(1, |pos| (pos + 1).min(usize::from(u16::MAX)) as u16);
            (
                ShareView::Linked {
                    pool: pool_id.0,
                    index,
                    count,
                },
                Some(track_color(TrackId(pool_id.0))),
            )
        }
    }
}

pub(super) fn arbitration_from_snapshot(
    snapshot: &TrackArbitrationSnapshot,
) -> TrackPlaybackArbitration {
    let owner = match snapshot.owner {
        ArbitrationOwner::Arranger => PlaybackOwner::Arranger,
        ArbitrationOwner::Launcher { scene } => PlaybackOwner::Launcher { scene },
        ArbitrationOwner::Stopped => PlaybackOwner::Stopped,
    };
    let pending = snapshot.pending.map(|pending| {
        let kind = match pending {
            ArbitrationPending::Launch { scene } => PendingKind::Launch { scene },
            ArbitrationPending::Stop => PendingKind::Stop,
            ArbitrationPending::ReturnToArranger => PendingKind::ReturnToArranger,
        };
        PendingLaunchView::new(kind, 0.35, None)
    });
    TrackPlaybackArbitration {
        owner,
        pending,
        overridden: snapshot.overridden,
    }
}

fn launcher_clip_name(project: &Project, clip: &LauncherClip) -> (String, bool, i64) {
    match clip {
        LauncherClip::Audio(audio) => {
            let name = project
                .assets()
                .get(&audio.asset)
                .map_or_else(|| "Audio".to_owned(), |asset| asset_name(&asset.rel_path));
            (name, false, 0)
        }
        LauncherClip::Notes(notes) => ("Notes".to_owned(), true, notes.length.0),
    }
}

pub(super) fn build_docked_tracks(
    workbench: &Workbench,
    arrangement: &ArrangementView,
    compile_summary: Option<&GraphCompileSummary>,
) -> Vec<DockedTrackView> {
    let project = workbench.studio.project();
    let armed = workbench.studio.armed_midi_track();
    let report = workbench.studio.launcher_arbitration_report();
    let sample_rate = compile_summary
        .map(|s| s.sample_rate.max(1))
        .unwrap_or_else(|| project.preferred_sample_rate().max(1));
    project
        .tracks()
        .iter()
        .enumerate()
        .map(|(row, track)| {
            let base = arrangement.tracks.get(row);
            let is_instrument = notes::has_instrument(project, track.id);
            let arbitration = report
                .track(track.id)
                .map(arbitration_from_snapshot)
                .unwrap_or_default();
            let height = workbench
                .nav
                .workspace
                .track_heights
                .get(&track.id)
                .copied()
                .unwrap_or(DEFAULT_TRACK_HEIGHT);
            let folded = workbench.nav.workspace.folded_groups.contains(&track.id);
            let color = track_color(track.id);
            let latency = compile_summary
                .and_then(|summary| summary.tracks.iter().find(|t| t.track == track.id))
                .and_then(|ts| {
                    let samples = ts.total_path_latency_frames.max(ts.declared_latency_frames);
                    (samples > 0 || ts.pdc_compensation_frames > 0).then(|| LatencyBadgeView {
                        samples,
                        ms: samples as f32 * 1000.0 / sample_rate as f32,
                        compensated: ts.pdc_compensation_frames > 0,
                        constrained: ts.error_count > 0,
                        worst_contributor: None,
                    })
                });
            let raw_take_lanes = workbench.studio.take_lanes(track.id);
            let auditioned_lane = workbench.studio.audition_take_lane(track.id);
            let mut lanes = Vec::with_capacity(raw_take_lanes.len());
            let mut take_lanes = Vec::with_capacity(raw_take_lanes.len());
            for (lane_index, lane) in raw_take_lanes.iter().enumerate() {
                lanes.push((LaneKind::Take(lane.id.0), 44.0));
                let (span_start, span_end) = workbench
                    .studio
                    .take_lane_span(track.id, lane_index)
                    .map(|(s, e)| (s.0, e.0))
                    .unwrap_or((0, 0));
                let active_ranges = lane
                    .active_ranges
                    .iter()
                    .map(|&(s, e, _)| (s.0, e.0))
                    .collect();
                take_lanes.push(TakeLaneView {
                    lane_index,
                    lane_id: lane.id.0,
                    name: lane.name.clone(),
                    start: span_start,
                    end: span_end,
                    auditioned: auditioned_lane == Some(lane_index),
                    active_ranges,
                    color,
                });
            }
            let frozen = workbench.studio.is_track_frozen(track.id);
            DockedTrackView {
                key: TrackKey(track.id.0),
                name: names::track_name(&track.name),
                color,
                color_label: track_color_label(track.id).to_owned(),
                selected: base.is_some_and(|t| t.selected),
                mute: track.mix.mute,
                solo: track.mix.solo,
                arm: armed == Some(track.id),
                monitor: MonitorModeView::Off,
                gain: track.mix.gain,
                pan: track.mix.pan,
                kind: if is_instrument {
                    TrackKindView::Instrument
                } else {
                    TrackKindView::Audio
                },
                group_depth: 0,
                folded,
                height,
                lanes,
                take_lanes,
                latency,
                arbitration,
                meter_db: workbench.feedback.tracks.levels(track.id),
                frozen,
            }
        })
        .collect()
}

pub(super) fn build_docked_clips(
    workbench: &Workbench,
    arrangement: &ArrangementView,
    tracks: &[DockedTrackView],
) -> Vec<DockedClipView> {
    arrangement
        .clips
        .iter()
        .filter_map(|clip| {
            let track = tracks.get(clip.track)?;
            let clip_id = ClipId(clip.id);
            let mix = workbench.studio.clip_mix_props(clip_id);
            let (share, pool_color) = share_view_for_clip(&workbench.studio, clip_id);
            let mut docked_clip =
                DockedClipView::from_clip_view(clip, track.key, track.color, &track.color_label);
            docked_clip.gain_db = mix.gain_db;
            docked_clip.fade_in = FadeView::new(mix.fade_in_ticks.0, mix.fade_in_curve);
            docked_clip.fade_out = FadeView::new(mix.fade_out_ticks.0, mix.fade_out_curve);
            docked_clip.loop_len = mix
                .loop_length_ticks
                .map(|t| t.0)
                .filter(|_| mix.loop_enabled);
            docked_clip.share = share;
            docked_clip.pool_color = pool_color;
            Some(docked_clip)
        })
        .collect()
}

pub(super) fn build_scene_columns(studio: &Studio, tracks: &[DockedTrackView]) -> Vec<SceneColumn> {
    let project = studio.project();
    let mut scenes: std::collections::BTreeSet<u32> = (0..MIN_SCENES).collect();
    for slot in project.launcher_slots().keys() {
        scenes.insert(slot.scene);
        if let Some(next) = slot.scene.checked_add(1) {
            scenes.insert(next);
        }
    }

    scenes
        .into_iter()
        .map(|scene| {
            let cells = tracks
                .iter()
                .map(|track| {
                    let slot = LauncherSlot {
                        track: TrackId(track.key.0),
                        scene,
                    };
                    let cell = project.launcher_slots().get(&slot).map(|clip| {
                        let (name, is_notes, length_ticks) = launcher_clip_name(project, clip);
                        let state = track
                            .arbitration
                            .cell_state_for_scene(scene, true, track.arm, false);
                        let (share, _) = share_view_for_clip(studio, clip.id());
                        DockedLaunchCell {
                            clip_id: clip.id().0,
                            name,
                            color: track.color,
                            color_label: track.color_label.clone(),
                            notes: is_notes,
                            state,
                            share,
                            length_ticks,
                            progress: if matches!(
                                state,
                                purloom_ui::views::CellVisualState::QueuedPlay
                                    | purloom_ui::views::CellVisualState::QueuedStop
                            ) {
                                0.35
                            } else {
                                0.0
                            },
                        }
                    });
                    (track.key.0, cell)
                })
                .collect();
            SceneColumn::new(scene, format!("Scene {}", u64::from(scene) + 1), cells)
        })
        .collect()
}

impl WorkbenchPaneHost<'_> {
    pub(super) fn draw_arrangement_page(&mut self, ui: &mut Ui, rect: Rect) {
        let arrange_rect = if self.pending_proposals.is_empty() {
            rect
        } else {
            let (bar, rest) = split_top(rect, 30.0);
            self.draw_proposal_bar(ui, bar);
            rest
        };
        let highlighted_pool = self.dock_clip.and_then(|cid| {
            self.clips
                .iter()
                .find(|c| c.id == cid.0)
                .and_then(|c| c.share.pool_id())
        });
        let docked_view = DockedArrangementView {
            tracks: self.tracks,
            clips: self.clips,
            scenes: self.scenes,
            viewport: self.arrangement_view.viewport,
            meters: &self.arrangement_view.meters,
            grid_step: self.arrangement_view.grid_step,
            playhead: self.arrangement_view.playhead,
            play_start: self.arrangement_view.play_start,
            loop_range: self
                .arrangement_view
                .loop_preview
                .or(self.arrangement_view.loop_range),
            loop_enabled: self.arrangement_view.loop_enabled,
            content_ticks: self.arrangement_view.content_ticks,
            range_selection: self.workspace.range_selection.clone(),
            highlighted_pool,
            show_toolbar: true,
            header_width: ui.theme().layout.track_header_width,
            hint: self.launcher_hint,
        };
        let out: DockedArrangementOutput =
            ui.arrangement_docked(arrange_rect, &docked_view, self.arrangement_state);
        if let Some(prop) = self.active_proposal() {
            let p = ui.theme().palette;
            let badge_label = format!(
                "GHOST +{} -{}",
                prop.diff.notes_added, prop.diff.notes_removed
            );
            for &(clip_id, clip_rect) in &out.clip_rects {
                if prop.diff.clips_touched.iter().any(|cid| cid.0 == clip_id) {
                    ui.scene().push(GfxCommand::Rect {
                        rect: clip_rect,
                        radius: RADIUS_MARK,
                        color: p.accent_modulation.with_alpha(0.18),
                    });
                    let tag_w = 78.0_f32.min(clip_rect.width);
                    if tag_w >= 28.0 && clip_rect.height >= 16.0 {
                        let tag = Rect::new(
                            clip_rect.right() - tag_w - 2.0,
                            clip_rect.y + 2.0,
                            tag_w,
                            14.0,
                        );
                        ui.scene().push(GfxCommand::Rect {
                            rect: tag,
                            radius: RADIUS_MARK,
                            color: p.accent_modulation,
                        });
                        ui.label(tag, &badge_label, TEXT_10, p.surface_canvas, Align::Center);
                    }
                }
            }
        }
        self.actions.docked_arrangement.extend(out.actions);
        let headers = out
            .header_rects
            .iter()
            .filter_map(|(key, hrect)| {
                let row = self.tracks.iter().position(|t| t.key == *key)?;
                Some((row, *hrect))
            })
            .collect();
        let layout = ArrangementLayout {
            corner: out.layout.corner,
            ruler: out.layout.ruler,
            loop_bar: out.layout.loop_bar,
            headers: out.layout.headers,
            rows: out.layout.rows,
            vbar: out.layout.vbar,
            hbar: out.layout.hbar,
        };
        self.actions.arrangement_output = Some(ArrangementOutput {
            actions: Vec::new(),
            clips: out.clip_rects,
            opened: Vec::new(),
            headers,
            overlaps: 0,
            layout,
        });
    }

    pub(super) fn draw_launcher_full_page(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.theme().palette;
        ui.scene().push(GfxCommand::Rect {
            rect,
            radius: 0.0,
            color: p.surface_canvas,
        });
        let raw_bands: Vec<_> = self
            .tracks
            .iter()
            .map(DockedTrackView::to_track_band)
            .collect();
        let bands = TrackBands::from_hierarchy(&raw_bands);
        let docked_tracks: Vec<DockedTrackInfo> = self
            .tracks
            .iter()
            .map(DockedTrackView::to_docked_track_info)
            .collect();
        let header_w = 180.0_f32.min((rect.width * 0.25).floor());
        let (track_col, grid_col) = split_left(rect, header_w);
        let (col_head, col_rows) = split_top(track_col, 38.0);
        let (grid_head, grid_rest) = split_top(grid_col, 38.0);
        let (grid_hbar, grid_rows) = purloom_ui::layout::split_bottom(grid_rest, 12.0);
        ui.scene().push(GfxCommand::Rect {
            rect: col_head,
            radius: 0.0,
            color: p.surface_panel,
        });
        ui.label(
            inset(col_head, SPACE_2, 0.0),
            "Tracks",
            TEXT_12.medium(),
            p.text_secondary,
            Align::Start,
        );
        ui.scene().push(GfxCommand::Rect {
            rect: col_rows,
            radius: 0.0,
            color: p.surface_panel,
        });
        let scroll_y = self.arrangement_state.scroll_rows().round();
        ui.push_clip(col_rows);
        for (idx, track) in self.tracks.iter().enumerate() {
            let band_r = bands.band_rect(idx, col_rows.x, col_rows.width, scroll_y, col_rows.y);
            if band_r.bottom() < col_rows.y || band_r.y > col_rows.bottom() {
                continue;
            }
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(band_r.x, band_r.y, 4.0, band_r.height),
                radius: 0.0,
                color: track.color,
            });
            ui.label(
                inset(
                    Rect::new(
                        band_r.x + 8.0,
                        band_r.y,
                        (band_r.width - 12.0).max(0.0),
                        band_r.height,
                    ),
                    0.0,
                    2.0,
                ),
                &track.name,
                TEXT_12,
                p.text_primary,
                Align::Start,
            );
            ui.scene().push(GfxCommand::Rect {
                rect: Rect::new(band_r.x, band_r.bottom() - 1.0, band_r.width, 1.0),
                radius: 0.0,
                color: p.border_subtle,
            });
        }
        ui.pop_clip();
        let launcher_view = DockedLauncherView {
            tracks: &docked_tracks,
            scenes: self.scenes,
            bands: &bands,
            vertical_offset: scroll_y,
            header_height: grid_head.height,
            highlighted_pool: None,
            hint: self.launcher_hint,
        };
        let out = ui.docked_launcher(
            grid_head,
            grid_rows,
            Some(grid_hbar),
            &launcher_view,
            self.arrangement_state.launcher_mut(),
        );
        let _ = LAUNCHER_FULL_ROOT;
        self.actions.docked_launcher.extend(out.actions);
    }
}

impl Workbench {
    pub(super) fn track_row_of(&self, track: TrackId) -> Option<usize> {
        self.studio
            .project()
            .tracks()
            .iter()
            .position(|candidate| candidate.id == track)
    }

    pub fn launch_launcher_clip(&mut self, track: TrackId, scene: u32) {
        self.dispatch_docked_launcher(vec![DockedLauncherAction::Launch {
            track: track.0,
            scene,
        }]);
    }

    pub fn stop_launcher_track(&mut self, track: TrackId) {
        self.dispatch_docked_launcher(vec![DockedLauncherAction::StopTrack(track.0)]);
    }

    pub fn return_all_to_arranger(&mut self) -> usize {
        let restored = self.studio.return_all_to_arranger();
        if restored > 0 {
            self.feedback.note(
                format!("Returned {restored} track(s) to Arranger"),
                Tone::Info,
                self.frame_state.now,
            );
        }
        self.frame_state.touched += 1;
        restored
    }

    pub(super) fn dispatch_docked_launcher(&mut self, actions: Vec<DockedLauncherAction>) {
        if actions.is_empty() {
            return;
        }
        let grid = launcher::Grid::build(&self.studio);
        for action in actions {
            self.frame_state.touched += 1;
            match action {
                DockedLauncherAction::Launch { track, scene } => {
                    let applied = launcher::act(
                        &mut self.studio,
                        &grid,
                        LauncherAction::Launch { track, scene },
                    );
                    self.after(applied);
                }
                DockedLauncherAction::LaunchScene(scene) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Scene(scene));
                    self.after(applied);
                }
                DockedLauncherAction::StopTrack(track) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Stop(track));
                    self.after(applied);
                }
                DockedLauncherAction::StopAll => {
                    let ids: Vec<u64> = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .map(|t| t.id.0)
                        .collect();
                    for id in ids {
                        let applied =
                            launcher::act(&mut self.studio, &grid, LauncherAction::Stop(id));
                        self.after(applied);
                    }
                }
                DockedLauncherAction::ReturnToArranger(track) => {
                    let applied =
                        launcher::act(&mut self.studio, &grid, LauncherAction::Arranger(track));
                    self.after(applied);
                }
                DockedLauncherAction::ReturnAllToArranger => {
                    let _ = self.return_all_to_arranger();
                }
                DockedLauncherAction::CellMenu { track, scene, at } => {
                    self.open_slot_menu(&grid, (track, scene), at);
                }
                _ => {}
            }
        }
    }

    pub(super) fn dispatch_docked_arrangement(
        &mut self,
        actions: Vec<DockedArrangementAction>,
        width: f64,
        viewport: Rect,
    ) {
        let mut launcher_actions = Vec::new();
        for action in actions {
            match action {
                DockedArrangementAction::Launcher(act) => launcher_actions.push(act),
                DockedArrangementAction::Zoom { anchor_px, factor } => {
                    self.arrange(ArrangementAction::Zoom { anchor_px, factor }, width);
                }
                DockedArrangementAction::ZoomToSelection | DockedArrangementAction::FitProject => {
                    self.run(AppAction::ZoomFit, width);
                }
                DockedArrangementAction::ScrollTimeline { left_ticks } => {
                    self.arrange(ArrangementAction::ScrollTimeline { left_ticks }, width);
                }
                DockedArrangementAction::ScrollRows { top_px } => {
                    self.view.state.set_scroll_rows(top_px);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ResizeTrackHeight { track, height } => {
                    self.nav
                        .workspace
                        .track_heights
                        .insert(TrackId(track.0), height);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ScaleAllTrackHeights { factor } => {
                    let ids: Vec<TrackId> = self
                        .studio
                        .project()
                        .tracks()
                        .iter()
                        .map(|t| t.id)
                        .collect();
                    for id in ids {
                        let cur = self
                            .nav
                            .workspace
                            .track_heights
                            .get(&id)
                            .copied()
                            .unwrap_or(DEFAULT_TRACK_HEIGHT);
                        self.nav
                            .workspace
                            .track_heights
                            .insert(id, purloom_ui::views::clamp_track_height(cur * factor));
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ResizeLauncherDock { width_px } => {
                    self.view.state.launcher_mut().dock_width = width_px;
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::SetLauncherDockMode(mode) => {
                    self.set_launcher_dock_mode(mode);
                }
                DockedArrangementAction::SetTool(tool) => {
                    self.set_arrange_tool(tool);
                }
                DockedArrangementAction::ClickTrack { track, modifiers } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::ClickTrack {
                                track: row,
                                modifiers,
                            },
                            width,
                        );
                    }
                }
                DockedArrangementAction::ToggleFoldGroup { track } => {
                    let id = TrackId(track.0);
                    if !self.nav.workspace.folded_groups.remove(&id) {
                        self.nav.workspace.folded_groups.insert(id);
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ToggleMute { track } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(ArrangementAction::ToggleMute { track: row }, width);
                    }
                }
                DockedArrangementAction::ToggleSolo { track, modifiers } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(
                            ArrangementAction::ToggleSolo {
                                track: row,
                                modifiers,
                            },
                            width,
                        );
                    }
                }
                DockedArrangementAction::ToggleArm { track } => {
                    let id = TrackId(track.0);
                    let next = (self.studio.armed_midi_track() != Some(id)).then_some(id);
                    let applied = self.studio.arm_midi(next);
                    self.frame_state.touched += 1;
                    self.after(applied);
                }
                DockedArrangementAction::ReturnTrackToArranger { track } => {
                    launcher_actions.push(DockedLauncherAction::ReturnToArranger(track.0));
                }
                DockedArrangementAction::ReturnAllToArranger => {
                    launcher_actions.push(DockedLauncherAction::ReturnAllToArranger);
                }
                DockedArrangementAction::ClickClip { clip, modifiers } => {
                    self.arrange(ArrangementAction::ClickClip { clip, modifiers }, width);
                }
                DockedArrangementAction::ClickEmpty {
                    track,
                    tick,
                    modifiers,
                } => {
                    self.arrange(
                        ArrangementAction::ClickEmpty {
                            track,
                            tick,
                            modifiers,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Marquee {
                    tick_from,
                    tick_to,
                    row_from,
                    row_to,
                    modifiers,
                } => {
                    self.arrange(
                        ArrangementAction::Marquee {
                            tick_from,
                            tick_to,
                            row_from,
                            row_to,
                            modifiers,
                        },
                        width,
                    );
                }
                DockedArrangementAction::OpenClip { clip }
                | DockedArrangementAction::StepInsideContainer { clip, .. } => {
                    self.open_detail_clip(ClipId(clip));
                }
                DockedArrangementAction::PeekClip { clip } => {
                    let _ = self.open_peek(PeekTarget::Clip(clip), viewport.center(), viewport);
                }
                DockedArrangementAction::MakeClipUnique { clip } => {
                    let clip_id = ClipId(clip);
                    match self.studio.clip_share_mode(clip_id) {
                        ShareMode::Linked(pool_id) => {
                            match self
                                .studio
                                .begin_pool_stage(pool_id)
                                .and_then(|mut session| {
                                    session.set_member_action(
                                        clip_id,
                                        MemberCommitAction::BranchUnique,
                                    )?;
                                    self.studio.commit_pool_stage(session)
                                }) {
                                Ok(report) => {
                                    self.frame_state.touched += 1;
                                    self.feedback.note(
                                        format!(
                                            "Branched clip #{clip} as unique (pool rev {})",
                                            report.new_revision
                                        ),
                                        Tone::Info,
                                        self.frame_state.now,
                                    );
                                }
                                Err(err) => {
                                    self.feedback.note(
                                        format!("Branch unique refused: {err}"),
                                        Tone::Warning,
                                        self.frame_state.now,
                                    );
                                }
                            }
                        }
                        ShareMode::Independent => {
                            self.feedback.note(
                                format!("Clip #{clip} is already independent."),
                                Tone::Info,
                                self.frame_state.now,
                            );
                        }
                    }
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ClipDrag {
                    clip,
                    mode,
                    phase,
                    delta_ticks,
                    target_track,
                    modifiers,
                } => {
                    if phase == purloom_ui::views::DragPhase::Cancel && self.frame_state.esc_pressed
                    {
                        self.frame_state.drag_cancelled_on_escape = true;
                    }
                    let clip_id = ClipId(clip);
                    let source_track = self
                        .studio
                        .project()
                        .clips()
                        .get(&clip_id)
                        .map(|c| c.track)
                        .or_else(|| self.studio.project().note_clip(clip_id).map(|c| c.track));
                    let from_row = source_track
                        .and_then(|id| self.track_row_of(id))
                        .unwrap_or(0) as i32;
                    let to_row = self.track_row_of(TrackId(target_track.0)).unwrap_or(0) as i32;
                    let mut effective_mods = modifiers;
                    if mode == DragChordMode::Copy {
                        effective_mods.alt = true;
                    }
                    self.arrange(
                        ArrangementAction::ClipDrag {
                            clip,
                            phase,
                            delta_ticks,
                            delta_rows: to_row - from_row,
                            modifiers: effective_mods,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Trim {
                    clip,
                    edge,
                    phase,
                    tick,
                    modifiers,
                } => {
                    if phase == purloom_ui::views::DragPhase::Cancel && self.frame_state.esc_pressed
                    {
                        self.frame_state.drag_cancelled_on_escape = true;
                    }
                    self.arrange(
                        ArrangementAction::Trim {
                            clip,
                            edge,
                            phase,
                            tick,
                            modifiers,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Fade {
                    clip,
                    edge,
                    ticks,
                    curve_edit,
                    curve_delta,
                    ..
                } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    match edge {
                        purloom_ui::views::ClipEdge::Start => {
                            if curve_edit {
                                props.fade_in_curve =
                                    (props.fade_in_curve + curve_delta).clamp(-1.0, 1.0);
                            } else {
                                props.fade_in_ticks = Tick(ticks.clamp(0, MAX_TIME));
                            }
                        }
                        purloom_ui::views::ClipEdge::End => {
                            if curve_edit {
                                props.fade_out_curve =
                                    (props.fade_out_curve + curve_delta).clamp(-1.0, 1.0);
                            } else {
                                props.fade_out_ticks = Tick(ticks.clamp(0, MAX_TIME));
                            }
                        }
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::LoopLen {
                    clip, loop_ticks, ..
                } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    if loop_ticks > 0 {
                        props.loop_enabled = true;
                        props.loop_length_ticks = Some(Tick(loop_ticks.min(MAX_TIME)));
                    } else {
                        props.loop_enabled = false;
                        props.loop_length_ticks = None;
                    }
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::ClipGain { clip, gain_db, .. } => {
                    let clip_id = ClipId(clip);
                    let mut props = self.studio.clip_mix_props(clip_id);
                    props.gain_db = gain_db.clamp(CORE_CLIP_GAIN_MIN_DB, CORE_CLIP_GAIN_MAX_DB);
                    let applied = self
                        .studio
                        .set_clip_mix_props(clip_id, Some(props.sanitized()));
                    self.after(applied);
                }
                DockedArrangementAction::SetRangeSelection(range) => {
                    self.nav.workspace.range_selection = Some(range);
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::ClearRangeSelection => {
                    self.nav.workspace.range_selection = None;
                    self.frame_state.touched += 1;
                }
                DockedArrangementAction::RangeAction { action, range } => {
                    self.apply_range_bar_action(action, &range, width);
                }
                DockedArrangementAction::SliceClip { clip, tick } => {
                    self.arrange(
                        ArrangementAction::ClickClip {
                            clip,
                            modifiers: Modifiers::default(),
                        },
                        width,
                    );
                    self.set_play_start(tick);
                    self.run(AppAction::SplitAtPlayStart, width);
                }
                DockedArrangementAction::EraseClip { clip } => {
                    self.arrange(
                        ArrangementAction::ClickClip {
                            clip,
                            modifiers: Modifiers::default(),
                        },
                        width,
                    );
                    self.run(AppAction::DeleteSelection, width);
                }
                DockedArrangementAction::DrawClip {
                    track,
                    start_tick,
                    phase,
                    ..
                } => {
                    if phase == DragPhase::End {
                        self.add_note_clip(
                            Some(TrackId(track.0)),
                            start_tick.round().clamp(0.0, MAX_TIME as f64) as i64,
                            width,
                        );
                    }
                }
                DockedArrangementAction::ContextMenu { target, at } => {
                    self.arrange(ArrangementAction::ContextMenu { target, at }, width);
                }
                DockedArrangementAction::RenameTrack { track } => {
                    if let Some(row) = self.track_row_of(TrackId(track.0)) {
                        self.arrange(ArrangementAction::RenameTrack { track: row }, width);
                    }
                }
                DockedArrangementAction::Loop {
                    grab,
                    phase,
                    from_tick,
                    to_tick,
                    modifiers,
                } => {
                    self.arrange(
                        ArrangementAction::Loop {
                            grab,
                            phase,
                            from_tick,
                            to_tick,
                            modifiers,
                        },
                        width,
                    );
                }
                DockedArrangementAction::Slip { .. } => {}
                DockedArrangementAction::ToggleFreezeTrack { track } => {
                    self.toggle_freeze_track(TrackId(track.0));
                }
                DockedArrangementAction::SwipeCompRange {
                    track,
                    lane_index,
                    start_tick,
                    end_tick,
                } => {
                    let s = Tick(start_tick.clamp(0, MAX_TIME));
                    let e = Tick(end_tick.clamp(s.0.saturating_add(1), MAX_TIME));
                    self.swipe_comp_range_on(TrackId(track.0), lane_index, s, e);
                }
                DockedArrangementAction::SetAuditionTakeLane { track, lane_index } => {
                    self.set_audition_take_lane_on(TrackId(track.0), lane_index);
                }
                DockedArrangementAction::FlattenComp { track } => {
                    self.flatten_comp_on(TrackId(track.0));
                }
            }
        }
        self.dispatch_docked_launcher(launcher_actions);
    }

    pub(in crate::workbench) fn toggle_freeze_track(&mut self, track_id: TrackId) {
        if self.studio.is_track_frozen(track_id) {
            match self.studio.unfreeze_track(track_id) {
                Ok(_) => {
                    self.feedback
                        .note("Unfroze track.", Tone::Info, self.frame_state.now);
                }
                Err(err) => {
                    self.feedback
                        .note(err.to_string(), Tone::Warning, self.frame_state.now);
                }
            }
        } else {
            match self.studio.freeze_track(track_id, FreezeOptions::default()) {
                Ok(_) => {
                    self.feedback.note(
                        "Froze track to audio stem.",
                        Tone::Info,
                        self.frame_state.now,
                    );
                }
                Err(err) => {
                    self.feedback
                        .note(err.to_string(), Tone::Warning, self.frame_state.now);
                }
            }
        }
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn bounce_range_in_place_on(
        &mut self,
        track_id: TrackId,
        start: Tick,
        end: Tick,
    ) {
        match self.studio.bounce_range_in_place(
            track_id,
            start,
            end,
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default(),
        ) {
            Ok(_) => {
                self.nav.workspace.range_selection = None;
                self.feedback.note(
                    "Bounced selected range in place.",
                    Tone::Info,
                    self.frame_state.now,
                );
            }
            Err(err) => {
                self.feedback
                    .note(err.to_string(), Tone::Warning, self.frame_state.now);
            }
        }
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn swipe_comp_range_on(
        &mut self,
        track_id: TrackId,
        lane_index: usize,
        start: Tick,
        end: Tick,
    ) {
        match self
            .studio
            .swipe_comp_range(track_id, lane_index, start, end)
        {
            Ok(_) => {
                self.feedback.note(
                    format!("Swiped take lane {} comp range.", lane_index + 1),
                    Tone::Info,
                    self.frame_state.now,
                );
            }
            Err(err) => {
                self.feedback
                    .note(err.to_string(), Tone::Warning, self.frame_state.now);
            }
        }
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn set_audition_take_lane_on(
        &mut self,
        track_id: TrackId,
        lane_index: Option<usize>,
    ) {
        self.studio.set_audition_take_lane(track_id, lane_index);
        self.frame_state.touched += 1;
    }

    pub(in crate::workbench) fn flatten_comp_on(&mut self, track_id: TrackId) {
        match self.studio.flatten_comp_to_clips(track_id, 240) {
            Ok(report) => {
                self.feedback.note(
                    format!("Flattened comp into {} clips.", report.clips.len()),
                    Tone::Info,
                    self.frame_state.now,
                );
            }
            Err(err) => {
                self.feedback
                    .note(err.to_string(), Tone::Warning, self.frame_state.now);
            }
        }
        self.frame_state.touched += 1;
    }

    pub(super) fn apply_range_bar_action(
        &mut self,
        action: RangeBarAction,
        range: &RangeSelection,
        width: f64,
    ) {
        match action {
            RangeBarAction::Loop => {
                let start = Tick(range.start_tick.clamp(0, MAX_TIME));
                let end = Tick(range.end_tick.clamp(start.0.saturating_add(1), MAX_TIME));
                let applied = self.commit(Command::SetLoopRange(Some(LoopRange { start, end })));
                self.after(applied);
            }
            RangeBarAction::Split => {
                self.set_play_start(range.start_tick as f64);
                self.run(AppAction::SplitAtPlayStart, width);
            }
            RangeBarAction::Delete | RangeBarAction::Cut => {
                self.run(AppAction::DeleteSelection, width);
                self.nav.workspace.range_selection = None;
            }
            RangeBarAction::Duplicate | RangeBarAction::DuplicateLinked => {
                self.run(AppAction::DuplicateSelection, width);
            }
            RangeBarAction::BounceInPlace => {
                let start = Tick(range.start_tick.clamp(0, MAX_TIME));
                let end = Tick(range.end_tick.clamp(start.0.saturating_add(1), MAX_TIME));
                if let Some(track) = self.current_track() {
                    self.bounce_range_in_place_on(track, start, end);
                } else {
                    self.feedback.note(
                        "Select a track before bouncing a range.",
                        Tone::Warning,
                        self.frame_state.now,
                    );
                }
            }
            _ => {
                self.feedback.note(
                    format!("Range action: {}", action.label()),
                    Tone::Info,
                    self.frame_state.now,
                );
                self.frame_state.touched += 1;
            }
        }
    }

    pub(in crate::workbench) fn arrange_rows_rect(&self, ui: &Ui, page: Rect) -> Rect {
        let mut body = Rect::new(
            page.x,
            page.y + SWITCHER_HEIGHT,
            page.width,
            (page.height - SWITCHER_HEIGHT).max(0.0),
        );
        if body.height > 90.0 {
            body = Rect::new(body.x, body.y + 30.0, body.width, body.height - 30.0);
        }
        docked_arrangement_layout(
            body,
            ui.theme().layout.track_header_width,
            self.view.state.launcher().mode,
            self.view.state.launcher().dock_width,
        )
        .rows
    }
}
