use purloom_gfx::{Color, Command, Point, Rect};

use super::*;
use crate::theme::{
    Theme, CLIP_INSET, GROUP_INDENT_PX, MIN_HIT_SLOP, TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR,
    TRACK_VOCAL,
};
use crate::timeline::{MeterEntry, Viewport};
use crate::views::launcher::{
    CellVisualState, DockedLaunchCell, LauncherDockMode, SceneColumn, TrackPlaybackArbitration,
    DOCKED_CELL_INSET_Y,
};
use crate::{Event, Key, Modifiers, TextSystem, Ui};

fn mods(shift: bool, control: bool, alt: bool, meta: bool) -> Modifiers {
    Modifiers {
        shift,
        control,
        alt,
        meta,
    }
}

fn default_meter() -> Vec<MeterEntry> {
    vec![MeterEntry {
        start: 0,
        beats_per_bar: 4,
        beat_ticks: 960,
    }]
}

fn sample_docked_track(id: u64, name: &str, color: Color, height: f32) -> DockedTrackView {
    DockedTrackView {
        key: TrackKey(id),
        name: name.to_owned(),
        color,
        color_label: "Cobalt".to_owned(),
        selected: false,
        mute: false,
        solo: false,
        arm: false,
        monitor: MonitorModeView::Off,
        gain: 1.0,
        pan: 0.0,
        kind: TrackKindView::Audio,
        group_depth: 0,
        folded: false,
        height,
        lanes: Vec::new(),
        take_lanes: Vec::new(),
        latency: None,
        arbitration: TrackPlaybackArbitration::arranger(),
        meter_db: None,
        frozen: false,
    }
}

fn sample_docked_clip(id: u64, track: u64, start: i64, end: i64, color: Color) -> DockedClipView {
    DockedClipView {
        id,
        track: TrackKey(track),
        lane: None,
        start,
        end,
        name: format!("Clip {id}"),
        color,
        color_label: "Cobalt".to_owned(),
        selected: false,
        look: ClipLook::Normal,
        wave: WaveLook::Absent,
        dimmed: false,
        muted: false,
        share: ShareView::Independent,
        pool_color: None,
        container: None,
        fade_in: FadeView::default(),
        fade_out: FadeView::default(),
        gain_db: 0.0,
        loop_len: None,
        source_window: None,
    }
}

#[test]
fn track_bands_variable_heights_group_fold_indent_and_sub_lanes() {
    let theme = Theme::day();
    let all = vec![
        TrackBand::group(1, 0, false).with_height(48.0),
        TrackBand::standard(2)
            .with_depth(1)
            .with_height(80.0)
            .with_lanes(vec![
                (LaneKind::Automation(10), 40.0),
                (LaneKind::Take(11), 32.0),
            ]),
        TrackBand::standard(3).with_depth(1).with_height(60.0),
        TrackBand::group(4, 0, true).with_height(52.0),
        TrackBand::standard(5).with_depth(1).with_height(72.0), // hidden
        TrackBand::group(6, 1, false).with_height(72.0),        // hidden nested group
        TrackBand::standard(7).with_depth(2).with_height(72.0), // hidden nested child
        TrackBand::standard(8).with_depth(0).with_height(90.0), // visible after folded group
    ];

    let mut bands = TrackBands::from_hierarchy(&all);
    // Tracks 5, 6, 7 are hidden under folded group 4 -> 5 visible bands (1, 2, 3, 4, 8).
    assert_eq!(bands.len(), 5);
    assert_eq!(bands.metrics()[0].track_id, TrackKey(1));
    assert_eq!(bands.metrics()[1].track_id, TrackKey(2));
    assert_eq!(bands.metrics()[1].group_depth, 1);
    assert_eq!(bands.metrics()[1].sub_lane_count, 2);
    assert_eq!(bands.metrics()[1].indent_px(&theme), GROUP_INDENT_PX);
    assert_eq!(bands.metrics()[3].track_id, TrackKey(4));
    assert!(bands.metrics()[3].folded);
    assert_eq!(bands.metrics()[4].track_id, TrackKey(8));
    assert_eq!(bands.source_index(4), Some(7));

    // Prefix sums: 48 + (80 + 40 + 32) + 60 + 52 + 90 = 402
    assert_eq!(bands.total(), 402.0);
    assert_eq!(bands.row_at(0.0), Some((0, None)));
    assert_eq!(bands.row_at(47.5), Some((0, None)));
    assert_eq!(bands.row_at(48.0), Some((1, None)));
    assert_eq!(bands.row_at(127.5), Some((1, None)));
    assert_eq!(bands.row_at(128.0), Some((1, Some(0)))); // Automation lane
    assert_eq!(bands.row_at(168.0), Some((1, Some(1)))); // Take lane
    assert_eq!(bands.row_at(200.0), Some((2, None)));
    assert_eq!(bands.row_at(402.0), None);

    // Group span for unfolded group 1 covers bands 0, 1, 2 (height 48 + 152 + 60 = 260).
    let span = bands.group_span_rect(0, 0.0, 4.0, 0.0, 38.0).unwrap();
    assert_eq!(span, Rect::new(0.0, 38.0, 4.0, 260.0));
    // Group span for folded group 4 covers only itself (52px).
    let folded_span = bands.group_span_rect(3, 0.0, 4.0, 0.0, 38.0).unwrap();
    assert_eq!(folded_span, Rect::new(0.0, 38.0 + 260.0, 4.0, 52.0));

    // Per-track height resize updates prefix sums & clamps [28, 320].
    assert!(bands.set_band_height(TrackKey(3), 500.0));
    assert_eq!(bands.band_height(2), MAX_TRACK_HEIGHT);
    assert!(bands.set_band_height(TrackKey(3), 10.0));
    assert_eq!(bands.band_height(2), MIN_TRACK_HEIGHT);
}

#[test]
fn docked_arrangement_aligns_headers_launcher_and_timeline_1_to_1_across_scroll() {
    let mut t1 = sample_docked_track(10, "Group Drums", TRACK_DRUMS, 44.0);
    t1.kind = TrackKindView::Group;
    let mut t2 = sample_docked_track(11, "Kick", TRACK_GUITAR, 88.0);
    t2.group_depth = 1;
    t2.lanes = vec![(LaneKind::Automation(1), 36.0), (LaneKind::Take(2), 42.0)];
    let mut t3 = sample_docked_track(12, "Snare", TRACK_VOCAL, 112.0);
    t3.group_depth = 1;
    t3.arbitration = TrackPlaybackArbitration::launcher(0);
    let mut t4 = sample_docked_track(13, "Folded Bus", TRACK_GREEN, 54.0);
    t4.kind = TrackKindView::Group;
    t4.folded = true;
    let mut t5 = sample_docked_track(14, "Hidden Child", TRACK_GREEN, 72.0);
    t5.group_depth = 1;
    let t6 = sample_docked_track(15, "Bass", TRACK_DRUMS, 68.0);

    let tracks = vec![t1, t2, t3, t4, t5, t6];
    let clips = vec![
        sample_docked_clip(101, 11, 0, 960, TRACK_GUITAR),
        sample_docked_clip(102, 12, 480, 1920, TRACK_VOCAL),
        sample_docked_clip(103, 15, 0, 1920, TRACK_DRUMS),
    ];
    let scenes = vec![
        SceneColumn::new(
            0,
            "Intro",
            vec![(
                12,
                Some(DockedLaunchCell {
                    clip_id: 900,
                    name: "Snare Loop".into(),
                    color: TRACK_VOCAL,
                    color_label: "Terracotta".into(),
                    notes: false,
                    state: CellVisualState::Playing,
                    share: ShareView::Independent,
                    length_ticks: 1920,
                    progress: 0.5,
                }),
            )],
        ),
        SceneColumn::new(1, "Drop", vec![]),
    ];

    let meters = default_meter();
    let view = DockedArrangementView {
        tracks: &tracks,
        clips: &clips,
        scenes: &scenes,
        viewport: Viewport {
            left: 0.0,
            scale: 0.25,
        },
        meters: &meters,
        grid_step: 960,
        playhead: Some(600),
        play_start: 0,
        loop_range: None,
        loop_enabled: false,
        content_ticks: 40_000.0,
        range_selection: None,
        highlighted_pool: None,
        show_toolbar: true,
        header_width: 236.0,
        hint: None,
    };

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    state.launcher_mut().mode = LauncherDockMode::Columns(2);
    state.set_scroll_rows(26.0);

    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);
    ui.begin_frame(1280, 720, 1.0, &[]);
    let out = ui.arrangement_docked(area, &view, &mut state);
    let _scene = ui.end_frame();

    // 1. Co-planar vertical bounds between docked launcher and timeline are identical.
    assert_eq!(out.layout.launcher_rows.y, out.layout.rows.y);
    assert_eq!(out.layout.launcher_rows.height, out.layout.rows.height);
    assert_eq!(out.layout.launcher_header.y, out.layout.ruler.y);
    assert_eq!(
        out.layout.launcher_header.bottom(),
        out.layout.loop_bar.bottom()
    );

    // 2. Hidden child track 14 is absent; 5 visible bands align 1:1 across headers, launcher, clips!
    assert_eq!(out.bands.len(), 5);
    assert!(out.header_rects.iter().all(|(k, _)| *k != TrackKey(14)));

    for &(key, h_rect) in &out.header_rects {
        let cell = out
            .launcher_output
            .cell_rects
            .iter()
            .find(|(tid, sc, _)| *tid == key.0 && *sc == 0)
            .expect("matching launcher cell");
        assert_eq!(cell.2.y, (h_rect.y + DOCKED_CELL_INSET_Y).round());
        assert_eq!(
            cell.2.height,
            (h_rect.height - 2.0 * DOCKED_CELL_INSET_Y).round()
        );
    }

    // Clip 102 on Track 12 matches Track 12 header Y + CLIP_INSET identically.
    let t12_hdr = out
        .header_rects
        .iter()
        .find(|(k, _)| *k == TrackKey(12))
        .unwrap()
        .1;
    let c102 = out.clip_rects.iter().find(|(id, _)| *id == 102).unwrap().1;
    assert_eq!(c102.y, t12_hdr.y + CLIP_INSET);
    assert_eq!(c102.height, t12_hdr.height - 2.0 * CLIP_INSET);

    // 3. Arbitration visuals: Track 12 is overridden -> has header `↵ Arranger` pill + 35% scrim.
    assert_eq!(out.overridden_count, 1);
    assert_eq!(out.override_scrim_rects.len(), 1);
    assert_eq!(out.override_scrim_rects[0].0, TrackKey(12));
    assert_eq!(out.back_to_arranger_rects.len(), 1);
    assert_eq!(out.back_to_arranger_rects[0].0, TrackKey(12));
}

#[test]
fn multi_zone_clip_hit_testing_and_drag_chords() {
    let clip_rect = Rect::new(200.0, 100.0, 160.0, 66.0);
    let geom = ClipZoneGeometry {
        rect: clip_rect,
        visible: clip_rect,
        fade_in_px: 0.0,
        fade_out_px: 0.0,
        gain_db: 0.0,
        has_loop: true,
        show_handles: true,
    };
    let plain = mods(false, false, false, false);
    let alt = mods(false, false, true, false);

    // Top-left & top-right 8x8 fade handles.
    assert_eq!(
        pick_clip_zone(&geom, Point::new(203.0, 103.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::FadeIn)
    );
    assert_eq!(
        pick_clip_zone(&geom, Point::new(356.0, 103.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::FadeOut)
    );
    // Left trim edge (including outer -3px slop).
    assert_eq!(
        pick_clip_zone(&geom, Point::new(197.0, 140.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::TrimStart)
    );
    assert_eq!(
        pick_clip_zone(&geom, Point::new(202.0, 140.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::TrimStart)
    );
    // Right edge upper half = LoopLen (when looped); lower half = TrimEnd.
    assert_eq!(
        pick_clip_zone(&geom, Point::new(358.0, 120.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::LoopLen)
    );
    assert_eq!(
        pick_clip_zone(&geom, Point::new(358.0, 150.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::TrimEnd)
    );
    // Header strip vs Body.
    assert_eq!(
        pick_clip_zone(&geom, Point::new(280.0, 108.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::Header)
    );
    assert_eq!(
        pick_clip_zone(&geom, Point::new(280.0, 145.0), ArrangeTool::Pointer, plain),
        Some(ClipZone::Body)
    );
    // Gain strip: Alt held on the gain line.
    let gy = gain_line_y(clip_rect, 0.0);
    assert_eq!(
        pick_clip_zone(&geom, Point::new(280.0, gy), ArrangeTool::Pointer, alt),
        Some(ClipZone::Gain)
    );
    assert!((y_to_gain_db(clip_rect, gy) - 0.0).abs() < 0.01);
    assert!((y_to_gain_db(clip_rect, gain_line_y(clip_rect, -12.0)) - (-12.0)).abs() < 0.01);

    // Range tool yields None over clips so cross-track sweeps never snag clip handles.
    assert_eq!(
        pick_clip_zone(&geom, Point::new(280.0, 145.0), ArrangeTool::Range, plain),
        None
    );

    // Narrow clip (< 12px) exposes Body only.
    let narrow_rect = Rect::new(200.0, 100.0, 10.0, 66.0);
    let narrow = ClipZoneGeometry::simple(narrow_rect, narrow_rect);
    assert_eq!(
        pick_clip_zone(
            &narrow,
            Point::new(201.0, 130.0),
            ArrangeTool::Pointer,
            plain
        ),
        Some(ClipZone::Body)
    );

    // Platform drag chords (Windows/Linux vs macOS).
    assert_eq!(resolve_body_drag_chord(plain, false), DragChordMode::Move);
    assert_eq!(
        resolve_body_drag_chord(mods(false, true, false, false), false),
        DragChordMode::Copy
    );
    assert_eq!(
        resolve_body_drag_chord(mods(false, true, true, false), false),
        DragChordMode::Link
    );
    assert_eq!(resolve_body_drag_chord(alt, false), DragChordMode::Slip);

    assert_eq!(resolve_body_drag_chord(alt, true), DragChordMode::Copy);
    assert_eq!(
        resolve_body_drag_chord(mods(false, false, true, true), true),
        DragChordMode::Link
    );
    assert_eq!(
        resolve_body_drag_chord(mods(false, false, false, true), true),
        DragChordMode::Slip
    );

    // Alt+click vs Alt+drag Peek disambiguation.
    assert!(is_peek_click(alt, false, false));
    assert!(!is_peek_click(alt, false, true));
    assert!(!is_peek_click(mods(true, false, true, false), false, false));
}

#[test]
fn docked_gestures_distinguish_alt_peek_vs_alt_slip_copy_link_and_container_step_in() {
    let tracks = vec![
        sample_docked_track(1, "Audio", TRACK_DRUMS, 72.0),
        sample_docked_track(2, "Drums", TRACK_GUITAR, 72.0),
    ];
    let mut container_clip = sample_docked_clip(20, 2, 100, 500, TRACK_GUITAR);
    container_clip.container = Some(ContainerLook {
        container_id: 777,
        child_count: 3,
        color: TRACK_GUITAR,
        children: vec![
            ContainerChildPreview {
                start_frac: 0.0,
                end_frac: 0.5,
                lane: 0,
                color: TRACK_DRUMS,
            },
            ContainerChildPreview {
                start_frac: 0.25,
                end_frac: 1.0,
                lane: 1,
                color: TRACK_VOCAL,
            },
        ],
        overview: WaveLook::Absent,
    });
    let mut linked_clip = sample_docked_clip(10, 1, 100, 500, TRACK_DRUMS);
    linked_clip.selected = true;
    linked_clip.share = ShareView::Linked {
        pool: 55,
        index: 1,
        count: 3,
    };
    let clips = vec![linked_clip, container_clip];
    let meters = default_meter();
    let view = DockedArrangementView {
        tracks: &tracks,
        clips: &clips,
        scenes: &[],
        viewport: Viewport {
            left: 0.0,
            scale: 1.0,
        },
        meters: &meters,
        grid_step: 0,
        playhead: None,
        play_start: 0,
        loop_range: None,
        loop_enabled: false,
        content_ticks: 10_000.0,
        range_selection: None,
        highlighted_pool: Some(55),
        show_toolbar: false,
        header_width: 220.0,
        hint: None,
    };

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    state.launcher_mut().mode = LauncherDockMode::Hidden;
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);

    // Frame 1: build hit rects.
    ui.begin_frame(1280, 720, 0.0, &[]);
    let out0 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    let c10 = out0.clip_rects.iter().find(|(id, _)| *id == 10).unwrap().1;
    let c20 = out0.clip_rects.iter().find(|(id, _)| *id == 20).unwrap().1;
    let unique_banner = out0
        .make_unique_rect
        .expect("Make unique banner shown for linked selection");

    // Alt-click (< 4px travel) -> PeekClip (NOT Slip!).
    let p_body = Point::new(c10.center().x, c10.y + 44.0);
    let alt = mods(false, false, true, false);
    ui.begin_frame(
        1280,
        720,
        0.5,
        &[
            Event::PointerPressed {
                at: p_body,
                modifiers: alt,
            },
            Event::PointerReleased { at: p_body },
        ],
    );
    let out_peek = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out_peek
        .actions
        .contains(&DockedArrangementAction::PeekClip { clip: 10 }));
    assert!(!out_peek
        .actions
        .iter()
        .any(|a| matches!(a, DockedArrangementAction::Slip { .. })));

    // Slip drag (>= 4px travel): Alt-drag on Win/Linux, Cmd-drag on macOS -> Slip (Begin + End, NOT Peek!).
    let slip_mods = if cfg!(target_os = "macos") {
        mods(false, false, false, true)
    } else {
        alt
    };
    let p_drag = Point::new(p_body.x + 24.0, p_body.y);
    ui.begin_frame(
        1280,
        720,
        1.0,
        &[
            Event::PointerPressed {
                at: p_body,
                modifiers: slip_mods,
            },
            Event::PointerMoved(p_drag),
            Event::PointerReleased { at: p_drag },
        ],
    );
    let out_slip = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out_slip.actions.iter().any(|a| matches!(
        a,
        DockedArrangementAction::Slip {
            clip: 10,
            phase: DragPhase::Begin,
            ..
        }
    )));
    assert!(out_slip.actions.iter().any(|a| matches!(
        a,
        DockedArrangementAction::Slip {
            clip: 10,
            phase: DragPhase::End,
            ..
        }
    )));

    // Ctrl+Alt-drag -> ClipDrag with Link chord (Windows/Linux).
    let link_mods = if cfg!(target_os = "macos") {
        mods(false, false, true, true)
    } else {
        mods(false, true, true, false)
    };
    ui.begin_frame(
        1280,
        720,
        1.5,
        &[
            Event::PointerPressed {
                at: p_body,
                modifiers: link_mods,
            },
            Event::PointerMoved(p_drag),
            Event::PointerReleased { at: p_drag },
        ],
    );
    let out_link = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out_link.actions.iter().any(|a| matches!(
        a,
        DockedArrangementAction::ClipDrag {
            clip: 10,
            mode: DragChordMode::Link,
            phase: DragPhase::End,
            ..
        }
    )));

    // Double-click ContainerClip -> StepInsideContainer { container_id: 777, clip: 20 }.
    let p_cont = Point::new(c20.center().x, c20.y + 40.0);
    ui.begin_frame(
        1280,
        720,
        2.0,
        &[
            Event::PointerPressed {
                at: p_cont,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: p_cont },
        ],
    );
    ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    ui.begin_frame(
        1280,
        720,
        2.15,
        &[
            Event::PointerPressed {
                at: p_cont,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: p_cont },
        ],
    );
    let out_step = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out_step
        .actions
        .contains(&DockedArrangementAction::StepInsideContainer {
            container_id: 777,
            clip: 20,
        }));

    // Click "Make unique" button inside banner -> MakeClipUnique { clip: 10 }.
    let btn_pt = Point::new(unique_banner.right() - 40.0, unique_banner.center().y);
    ui.begin_frame(
        1280,
        720,
        3.0,
        &[
            Event::PointerPressed {
                at: btn_pt,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: btn_pt },
        ],
    );
    let out_unique = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out_unique
        .actions
        .contains(&DockedArrangementAction::MakeClipUnique { clip: 10 }));
}

#[test]
fn range_selection_and_contextual_action_bar_geometry_and_dispatch() {
    let bands = TrackBands::new(vec![
        TrackBand::standard(1).with_height(60.0),
        TrackBand::standard(2).with_height(90.0),
        TrackBand::standard(3).with_height(50.0),
    ]);
    let viewport = Viewport {
        left: 0.0,
        scale: 0.5,
    };
    let rows = Rect::new(220.0, 38.0, 1000.0, 600.0);

    // Normalizes reversed ticks & deduplicates tracks.
    let sel = RangeSelection::new(800, 200, vec![TrackKey(2), TrackKey(1), TrackKey(2)]);
    assert_eq!(sel.start_tick, 200);
    assert_eq!(sel.end_tick, 800);
    assert_eq!(sel.tracks, vec![TrackKey(2), TrackKey(1)]);
    assert_eq!(sel.span_ticks(), 600);

    let r_rect = sel.bounds_rect(&bands, viewport, rows, 0.0).unwrap();
    assert_eq!(r_rect, Rect::new(320.0, 38.0, 300.0, 150.0));

    // When range starts at top edge of container, floating bar flips 8px BELOW range!
    let bar_below = action_bar_rect(r_rect, rows, &RangeBarAction::PRIMARY);
    assert!(bar_below.y >= r_rect.bottom() + 7.5);
    assert!(bar_below.height >= MIN_HIT_SLOP);
    assert!(bar_below.x >= rows.x && bar_below.right() <= rows.right());

    // When range has room above, bar anchors 8px ABOVE range!
    let lower_range = Rect::new(500.0, 220.0, 200.0, 90.0);
    let bar_above = action_bar_rect(lower_range, rows, &RangeBarAction::PRIMARY);
    assert_eq!(bar_above.bottom(), lower_range.y - 8.0);

    // End-to-end click on Cut button in floating bar inside Ui::arrangement_docked.
    let tracks = vec![
        sample_docked_track(1, "T1", TRACK_DRUMS, 60.0),
        sample_docked_track(2, "T2", TRACK_GUITAR, 90.0),
    ];
    let meters = default_meter();
    let view = DockedArrangementView {
        tracks: &tracks,
        clips: &[],
        scenes: &[],
        viewport,
        meters: &meters,
        grid_step: 960,
        playhead: None,
        play_start: 0,
        loop_range: None,
        loop_enabled: false,
        content_ticks: 20_000.0,
        range_selection: Some(sel.clone()),
        highlighted_pool: None,
        show_toolbar: false,
        header_width: 220.0,
        hint: None,
    };

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    state.launcher_mut().mode = LauncherDockMode::Hidden;
    let area = Rect::new(0.0, 0.0, 1280.0, 720.0);

    ui.begin_frame(1280, 720, 0.0, &[]);
    let out1 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    let bar = out1.range_bar_rect.expect("range action bar rendered");

    // Click first button ("Cut").
    let cut_pt = Point::new(bar.x + 22.0, bar.center().y);
    ui.begin_frame(
        1280,
        720,
        0.5,
        &[
            Event::PointerPressed {
                at: cut_pt,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at: cut_pt },
        ],
    );
    let out2 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(out2
        .actions
        .contains(&DockedArrangementAction::RangeAction {
            action: RangeBarAction::Cut,
            range: sel,
        }));
}

#[test]
fn link_badges_container_frames_and_fade_curves() {
    let independent = ClipLinkBadge::independent();
    assert_eq!(independent.badge_text(), None);
    assert_eq!(ClipLinkBadge::copy_label(), "COPY");

    let unique = ClipLinkBadge::unique();
    assert_eq!(unique.badge_text().as_deref(), Some("UNIQUE"));

    let linked = ClipLinkBadge::linked(99, 2, 4, Some(TRACK_DRUMS)).with_alias_highlight(true);
    assert_eq!(linked.badge_text().as_deref(), Some("LINK 2/4"));
    assert_eq!(
        linked.make_unique_banner().as_deref(),
        Some("Editing 4 linked clips \u{00B7} Make unique")
    );

    // Fade curve monotonicity & curvature direction.
    let linear = FadeView::new(480, 0.0);
    let fast = FadeView::new(480, -0.8);
    let slow = FadeView::new(480, 0.8);
    assert!((linear.eval(0.5) - 0.5).abs() < 1.0e-5);
    assert!(fast.eval(0.5) > 0.5);
    assert!(slow.eval(0.5) < 0.5);
    assert_eq!(linear.eval(0.0), 0.0);
    assert_eq!(linear.eval(1.0), 1.0);

    // Verify alias highlight emits dashed line commands & ContainerClip emits double border.
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(640, 320, 0.0, &[]);
    let clip_rect = Rect::new(40.0, 40.0, 200.0, 64.0);
    let used_w = draw_link_decorations(&mut ui, clip_rect, clip_rect, &linked, TRACK_DRUMS);
    assert!(used_w > 20.0);
    let container = ContainerLook {
        container_id: 5,
        child_count: 2,
        color: TRACK_GUITAR,
        children: vec![ContainerChildPreview {
            start_frac: 0.1,
            end_frac: 0.8,
            lane: 0,
            color: TRACK_GREEN,
        }],
        overview: WaveLook::Absent,
    };
    draw_container_frame(&mut ui, clip_rect, clip_rect, &container, false);
    let scene = ui.end_frame();
    assert!(scene
        .commands()
        .iter()
        .any(|cmd| matches!(cmd, Command::Line { .. })));
}

#[test]
fn cursor_anchored_zoom_and_inertial_nav_motion_invariants() {
    let vp = Viewport {
        left: 1000.0,
        scale: 0.25,
    };
    let anchor_px = 320.0;
    let tick_before = vp.px_to_tick(anchor_px);
    let zoomed = cursor_anchored_zoom(vp, anchor_px, 1.5, 100_000.0, 1000.0);
    let tick_after = zoomed.px_to_tick(anchor_px);
    assert!((tick_before - tick_after).abs() < 1.0e-6);

    // Fit project and zoom-to-selection helpers.
    let fit = fit_project(20_000.0, 1000.0);
    assert_eq!(fit.left, 0.0);
    assert!((fit.scale - 0.05).abs() < 1.0e-6);
    let sel_vp = zoom_to_selection(2000, 6000, 40_000.0, 1000.0, 0.1);
    assert!(sel_vp.left < 2000.0);
    assert!(sel_vp.visible_end(1000.0) > 6000.0);

    // Wheel gesture classification (Ctrl/Cmd zoom, Alt track-height zoom, Shift pan, plain scroll).
    assert!(matches!(
        classify_wheel_nav(0.0, 1.0, mods(false, true, false, false), false, WheelSource::Line),
        WheelNavIntent::ZoomAtCursor { log_factor } if log_factor > 0.0
    ));
    assert!(matches!(
        classify_wheel_nav(
            0.0,
            1.0,
            mods(false, false, true, false),
            false,
            WheelSource::Line
        ),
        WheelNavIntent::TrackHeightZoom {
            all_tracks: false,
            ..
        }
    ));
    assert!(matches!(
        classify_wheel_nav(
            0.0,
            1.0,
            mods(true, false, true, false),
            false,
            WheelSource::Line
        ),
        WheelNavIntent::TrackHeightZoom {
            all_tracks: true,
            ..
        }
    ));
    assert!(matches!(
        classify_wheel_nav(0.0, -1.0, mods(true, false, false, false), false, WheelSource::Line),
        WheelNavIntent::PanHorizontal { dx_px } if dx_px > 0.0
    ));

    // NavMotion: Line wheel never injects coasting velocity; Pixel wheel decays exponentially.
    let mut motion = NavMotion::new(MotionPolicy::Spring);
    motion.follow_playhead = true;
    motion.impulse_pan(40.0, 0.0, 1.0 / 60.0, WheelSource::Line);
    assert!(!motion.is_active());
    assert!(!motion.should_follow_playhead());
    motion.on_transport_start();
    assert!(motion.should_follow_playhead());

    motion.impulse_pan(20.0, 0.0, 1.0 / 60.0, WheelSource::Pixel);
    assert!(motion.is_active());
    let first_vel = motion.vel_x;
    let step = motion.step(1.0 / 60.0);
    assert!(step.dx_px > 0.0);
    assert!(motion.vel_x < first_vel);

    // Eventually decays cleanly to rest below INERTIA_STOP_SPEED_PX.
    for _ in 0..400 {
        motion.step(1.0 / 60.0);
    }
    assert!(!motion.is_active());
    assert_eq!(motion.vel_x, 0.0);

    // MotionPolicy::Instant immediately suppresses all inertia.
    let mut instant = NavMotion::new(MotionPolicy::Instant);
    instant.impulse_pan(40.0, 40.0, 1.0 / 60.0, WheelSource::Pixel);
    assert!(!instant.is_active());
    assert!(instant.step(1.0 / 60.0).is_zero());

    // Tool shortcut keys 1..=5 match ActionRegistry (`4` = Erase, `5` = Slice).
    assert_eq!(
        ArrangeTool::from_key(Key::Digit1),
        Some(ArrangeTool::Pointer)
    );
    assert_eq!(ArrangeTool::from_key(Key::Digit2), Some(ArrangeTool::Range));
    assert_eq!(ArrangeTool::from_key(Key::Digit3), Some(ArrangeTool::Draw));
    assert_eq!(ArrangeTool::from_key(Key::Digit4), Some(ArrangeTool::Erase));
    assert_eq!(ArrangeTool::from_key(Key::Digit5), Some(ArrangeTool::Slice));
    assert_eq!(ArrangeTool::Erase.shortcut_digit(), 4);
    assert_eq!(ArrangeTool::Slice.shortcut_digit(), 5);
}

#[test]
fn docked_cross_frame_double_click_opens_clip_and_container() {
    let tracks = vec![sample_docked_track(1, "Drums", TRACK_DRUMS, 72.0)];
    let normal_clip = sample_docked_clip(10, 1, 0, 1920, TRACK_DRUMS);
    let mut container_clip = sample_docked_clip(20, 1, 2400, 4320, TRACK_GUITAR);
    container_clip.container = Some(ContainerLook {
        container_id: 777,
        child_count: 2,
        color: TRACK_GUITAR,
        children: Vec::new(),
        overview: WaveLook::Absent,
    });
    let clips = vec![normal_clip, container_clip];
    let meters = default_meter();
    let view = DockedArrangementView {
        tracks: &tracks,
        clips: &clips,
        scenes: &[],
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 20_000.0,
        meters: &meters,
        grid_step: 240,
        loop_range: None,
        loop_enabled: false,
        play_start: 0,
        playhead: None,
        range_selection: None,
        highlighted_pool: None,
        hint: None,
        show_toolbar: false,
        header_width: 220.0,
    };

    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    state.launcher_mut().mode = LauncherDockMode::Hidden;
    let area = Rect::new(0.0, 0.0, 1280.0, 400.0);

    // Frame 0: prime clip hit rects.
    ui.begin_frame(1280, 400, 0.0, &[]);
    let out0 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    let c10_pt = out0
        .clip_rects
        .iter()
        .find(|(id, _)| *id == 10)
        .expect("clip 10")
        .1
        .center();
    let c20_pt = out0
        .clip_rects
        .iter()
        .find(|(id, _)| *id == 20)
        .expect("clip 20")
        .1
        .center();

    // Realistic 2-frame double-click on normal clip 10 (Press on N, Release on N+1).
    let two_frame_click = |ui: &mut Ui, state: &mut ArrangementState, pt: Point, t: f64| {
        ui.begin_frame(
            1280,
            400,
            t,
            &[
                Event::PointerMoved(pt),
                Event::PointerPressed {
                    at: pt,
                    modifiers: Modifiers::default(),
                },
            ],
        );
        let p = ui.arrangement_docked(area, &view, state);
        ui.end_frame();
        ui.begin_frame(1280, 400, t + 0.02, &[Event::PointerReleased { at: pt }]);
        let r = ui.arrangement_docked(area, &view, state);
        ui.end_frame();
        (p, r)
    };

    let _ = two_frame_click(&mut ui, &mut state, c10_pt, 0.10);
    let (press2, rel2) = two_frame_click(&mut ui, &mut state, c10_pt, 0.22);
    assert!(
        press2
            .actions
            .contains(&DockedArrangementAction::OpenClip { clip: 10 })
            || rel2
                .actions
                .contains(&DockedArrangementAction::OpenClip { clip: 10 }),
        "expected OpenClip on 2-frame double-click, got press={:?} rel={:?}",
        press2.actions,
        rel2.actions
    );

    // Realistic 2-frame double-click on container clip 20 -> StepInsideContainer.
    let _ = two_frame_click(&mut ui, &mut state, c20_pt, 0.80);
    let (_, cont_rel2) = two_frame_click(&mut ui, &mut state, c20_pt, 0.92);
    assert!(
        cont_rel2
            .actions
            .contains(&DockedArrangementAction::StepInsideContainer {
                container_id: 777,
                clip: 20,
            }),
        "expected StepInsideContainer on 2-frame double-click, got {:?}",
        cont_rel2.actions
    );
}

#[test]
fn docked_shortcuts_respect_keyboard_focus_and_shift_modifiers() {
    let tracks = vec![sample_docked_track(1, "Drums", TRACK_DRUMS, 72.0)];
    let meters = default_meter();
    let view = DockedArrangementView {
        tracks: &tracks,
        clips: &[],
        scenes: &[],
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 20_000.0,
        meters: &meters,
        grid_step: 240,
        loop_range: None,
        loop_enabled: false,
        play_start: 0,
        playhead: None,
        range_selection: None,
        highlighted_pool: None,
        hint: None,
        show_toolbar: false,
        header_width: 220.0,
    };
    let mut ui = Ui::new(TextSystem::bundled());
    let mut state = ArrangementState::default();
    state.launcher_mut().mode = LauncherDockMode::Hidden;
    let area = Rect::new(0.0, 0.0, 1000.0, 360.0);

    // When a text field holds keyboard focus, 1..5 / Z / + / - MUST NOT fire.
    let field = crate::WidgetId::new("rename-track-field");
    ui.focus(field);
    ui.begin_frame(
        1000,
        360,
        0.1,
        &[
            Event::Key {
                key: Key::Digit4,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            },
            Event::Key {
                key: Key::Z,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            },
            Event::Key {
                key: Key::Plus,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            },
        ],
    );
    let blocked = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(
        blocked.actions.is_empty(),
        "focused widget must block shortcuts: {:?}",
        blocked.actions
    );
    assert_eq!(state.tool(), ArrangeTool::Pointer);

    // Shift+4 / Shift++ / Shift+- must not fire tool or zoom shortcuts.
    ui.blur();
    let shift = mods(true, false, false, false);
    ui.begin_frame(
        1000,
        360,
        0.2,
        &[
            Event::Key {
                key: Key::Digit4,
                pressed: true,
                repeat: false,
                modifiers: shift,
            },
            Event::Key {
                key: Key::Plus,
                pressed: true,
                repeat: false,
                modifiers: shift,
            },
            Event::Key {
                key: Key::Minus,
                pressed: true,
                repeat: false,
                modifiers: shift,
            },
        ],
    );
    let shift_out = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert!(
        shift_out.actions.is_empty(),
        "Shift+digit/+/- must not fire: {:?}",
        shift_out.actions
    );

    // Plain 4 selects Erase, plain 5 selects Slice (aligned with ActionRegistry).
    ui.begin_frame(
        1000,
        360,
        0.3,
        &[Event::Key {
            key: Key::Digit4,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        }],
    );
    let out4 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert_eq!(state.tool(), ArrangeTool::Erase);
    assert!(out4
        .actions
        .contains(&DockedArrangementAction::SetTool(ArrangeTool::Erase)));

    ui.begin_frame(
        1000,
        360,
        0.4,
        &[Event::Key {
            key: Key::Digit5,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        }],
    );
    let out5 = ui.arrangement_docked(area, &view, &mut state);
    ui.end_frame();
    assert_eq!(state.tool(), ArrangeTool::Slice);
    assert!(out5
        .actions
        .contains(&DockedArrangementAction::SetTool(ArrangeTool::Slice)));
}

#[test]
fn legacy_arrangement_uses_night_palette_and_badges_have_zero_missing_glyphs() {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_theme(Theme::from_preset(crate::theme::ThemePreset::Night));
    let night = ui.theme().palette;
    let view = ArrangementView {
        tracks: vec![TrackView {
            id: 1,
            name: "Drums".into(),
            color: TRACK_DRUMS,
            selected: false,
            mute: false,
            solo: false,
            gain: 1.0,
            pan: 0.0,
        }],
        clips: vec![ClipView {
            id: 1,
            track: 0,
            start: 0,
            end: 3840,
            name: "Loop".into(),
            selected: true,
            look: ClipLook::Normal,
            wave: WaveLook::Loading,
            dimmed: false,
        }],
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 10_000.0,
        meters: default_meter(),
        grid_step: 240,
        loop_range: Some((0, 3840)),
        loop_enabled: true,
        play_start: 0,
        playhead: Some(960),
        ghosts: Vec::new(),
        guide: Some(480),
        loop_preview: None,
    };
    let mut state = ArrangementState::default();
    ui.begin_frame(900, 300, 0.25, &[]);
    ui.arrangement(Rect::new(0.0, 0.0, 900.0, 300.0), &view, &mut state);
    let scene = ui.end_frame();
    assert!(scene.commands().iter().any(|cmd| matches!(
        cmd,
        Command::Rect { color, .. } if *color == night.surface_canvas
    )));
    assert!(!scene.commands().iter().any(|cmd| matches!(
        cmd,
        Command::Rect { color, .. } if *color == crate::theme::SURFACE_CANVAS
    )));

    // Verify all arrangement badge strings have 0 missing glyphs in bundled Geist.
    let mut text = TextSystem::bundled();
    let linked = ClipLinkBadge::linked(1, 2, 4, None);
    let lat = LatencyBadgeView {
        samples: 256,
        ms: 5.3,
        compensated: true,
        constrained: false,
        worst_contributor: None,
    };
    let samples = [
        linked.badge_text().unwrap(),
        linked.compact_badge_text().unwrap(),
        linked.make_unique_banner().unwrap(),
        lat.label(),
        "\u{21B5} Arranger".to_owned(),
        "\u{21B5} Restore arrangement (2)".to_owned(),
        "\u{2192} Launch".to_owned(),
        "\u{25B6}".to_owned(),
        "\u{25BC}".to_owned(),
    ];
    for s in samples {
        for style in [crate::theme::TEXT_10, crate::theme::TEXT_10.mono()] {
            let layout = text.layout(&s, style, None);
            assert_eq!(
                layout.missing_glyphs(),
                0,
                "missing glyph in arrangement label {s:?} under {style:?}"
            );
        }
    }
}
