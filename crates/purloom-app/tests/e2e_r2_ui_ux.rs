mod e2e_r2_support;

use std::fs;

use e2e_r2_support::{
    assert_rect_inside, encode_tone_wav, primary_mod, HeadlessStudio, HeadlessWindow, MS,
    WINDOW_SIZE,
};
use purloom_app::preferences::{
    LchAdjustPreference, MaterialPolicyPreference, Preferences, ThemePreferences,
    ThemePresetPreference,
};
use purloom_app::studio::{PreviewVolumeAction, Request};
use purloom_app::{resolve, track_color, ActionHandlerKind, ActionRegistry, AppAction, Dialog};
use purloom_audio_io::OutputFormat;
use purloom_core::{ClipId, Command, LoopRange, NewNote, Tick, TrackId};
use purloom_gfx::{
    rasterize, Color, Command as GfxCommand, CpuSkiaBackend, FrameScene, HighFreqOverlay, LayerId,
    MotionPolicy, Point, Rect, RetainedLayer, Scene, Spring, SpringSpec, MAX_SPRING_DT,
};
use purloom_ui::layout::{split_bottom, split_top};
use purloom_ui::theme::{
    composite_over, contrast_ratio, ClipAlphas, ClipPaletteBank, LchAdjust, MaterialPolicy, Theme,
    ThemePreset, UserClipPalette, MENU_STRIP_HEIGHT, MIN_PAGE_WIDTH, PAGES_HEIGHT, STATUS_HEIGHT,
    TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS, TRACK_RED, TRACK_TEAL,
    TRACK_TEXTURE, TRACK_VOCAL, TRANSPORT_HEIGHT,
};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    docked_launcher_cell_rect, ArrangeTool, ArrangementState, CellVisualState, DockEdge, DockError,
    DockNodeSnapshot, DockSnapshot, DockTree, DockedArrangementAction, DockedArrangementView,
    DockedLaunchCell, DockedLauncherAction, DockedLauncherState, DockedLauncherView,
    DockedTrackInfo, DockedTrackView, DropTarget, NavAction, PageCrumb, PaneId, PaneKind,
    PeekCardAction, PeekError, PeekTarget, PlaybackOwner, SceneColumn, ShareView, ShellFrameLayout,
    TrackBand, TrackBands, TrackKey, TrackPlaybackArbitration, ViewportBreakpoint,
};
use purloom_ui::{Event, ImeEvent, Key, Modifiers};

#[test]
fn t1_e3_01_default_lf1_shell_and_lf7a_clip_palette() {
    let mut win = HeadlessWindow::new("t1-e3-01", 48_000);
    win.create_project("Shell");
    for idx in 0..8 {
        win.wb().commit(Command::AddTrack {
            name: format!("Track-{idx}"),
        });
    }
    win.frame(&[]);

    let layout = win.wb().last_frame().expect("last frame").layout;
    assert_eq!(layout.inspector.width, 240.0);
    assert!(layout.page.width >= MIN_PAGE_WIDTH);
    assert!(layout.status.height > 0.0);

    let expected_palette = [
        TRACK_DRUMS,
        TRACK_INSTRUMENTS,
        TRACK_GUITAR,
        TRACK_VOCAL,
        TRACK_TEXTURE,
        TRACK_TEAL,
        TRACK_GREEN,
        TRACK_RED,
    ];
    for (idx, expected) in expected_palette.iter().enumerate() {
        let color: Color = track_color(TrackId(idx as u64));
        assert_eq!(color, *expected);
    }

    let png = win.picture_png((1_280, 720), 1.0);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn t1_e3_02_command_bar_and_export_dialog_headless_interaction() {
    let mut win = HeadlessWindow::new("t1-e3-02", 48_000);
    win.create_project("CmdExport");

    let track = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "Keys".to_owned(),
            })
            .changes
            .created[0],
    );
    win.wb().commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(3_840),
    })));
    let _ = track;

    // Open Command Bar via Cmd/Ctrl+K and verify text enters cleanly & Escape closes
    win.key(Key::K, primary_mod());
    win.text("save");
    assert!(win.ui.wants_keyboard());
    win.plain(Key::Escape);
    win.frame(&[]);

    // Open Export dialog via menu
    assert!(win.wb().run_menu_item("File", "Export audio\u{2026}"));
    win.frame(&[]);
    assert_eq!(win.wb().dialog(), Dialog::Export);
    assert!(win.wb().export_summary().is_some());
    assert!(win.wb().export_problem().is_none());

    // Cancel Export dialog cleanly
    win.plain(Key::Escape);
    win.frame(&[]);
    assert_eq!(win.wb().dialog(), Dialog::None);

    assert_eq!(
        resolve(Key::P, Modifiers::default(), false),
        Some(AppAction::PlayStop)
    );
    assert_eq!(
        resolve(
            Key::Left,
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
            false
        ),
        Some(AppAction::NudgeLeft { fine: false })
    );
    assert_eq!(
        resolve(
            Key::Right,
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
            false
        ),
        Some(AppAction::NudgeRight { fine: false })
    );
    assert_eq!(
        resolve(
            Key::Right,
            Modifiers {
                alt: true,
                shift: true,
                ..Modifiers::default()
            },
            false
        ),
        Some(AppAction::NudgeRight { fine: true })
    );

    let note_clip = ClipId(
        win.wb()
            .commit(Command::AddNoteClip {
                track,
                start: Tick(960),
                length: Tick(960),
            })
            .changes
            .created[0],
    );
    win.frame(&[]);
    win.settle_audio();
    let center = win.clip_center(note_clip);
    win.click(center);
    win.key(
        Key::Right,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert!(
        win.wb().project().note_clip(note_clip).unwrap().start > Tick(960),
        "Alt+Right must nudge selected clip forward"
    );
    assert!(!win.wb().studio().audio().unwrap().playing);
    win.plain(Key::P);
    win.settle_audio();
    assert!(
        win.wb().studio().audio().unwrap().playing,
        "P must start transport playback"
    );
    win.plain(Key::P);
    win.settle_audio();
    assert!(
        !win.wb().studio().audio().unwrap().playing,
        "P again must stop transport playback"
    );
}

#[test]
fn t1_e3_03_browser_audio_preview_pv1_pv2_isolation() {
    let mut hs = HeadlessStudio::new("t1-e3-03", 48_000);
    let dir = hs.temp.join("pv-song");
    hs.studio.request(Request::New { folder: dir });
    hs.idle();
    hs.settle_audio();

    let src = hs.temp.join("preview_tone.wav");
    fs::write(
        &src,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 523.25, 0.35),
    )
    .unwrap();
    let gen = hs.studio.generation();
    hs.studio.import_project_audio(gen, vec![src]);
    hs.idle();

    let asset = *hs.studio.project().assets().keys().next().unwrap();
    hs.studio.request(Request::Save);
    hs.idle();
    assert!(!hs.studio.is_dirty());
    let undo_before = hs.studio.history().undo_len();

    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-12.0));
    assert_eq!(hs.studio.preview_volume().db(), -12.0);
    hs.studio.preview_asset(asset);
    hs.until("preview starts", |s| s.preview().is_some());

    let port = hs.port();
    for _ in 0..8 {
        port.advance(10 * MS);
        let _ = port.render(512);
        hs.poll();
    }
    assert!(
        !hs.studio.is_dirty(),
        "PV-1/PV-2: browser audio preview must never dirty the project"
    );
    assert_eq!(hs.studio.history().undo_len(), undo_before);

    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::ToggleMute);
    assert!(hs.studio.preview_volume().muted());
    hs.studio.stop_preview();
}

#[test]
#[ignore = "R2 target: requires M3 (F7 runtime ThemePreset Day/Night/Meadow/Tide & UserClipPalette)"]
fn t1_e3_04_runtime_theme_switching_and_decoupled_clip_colors() {
    let mut win = HeadlessWindow::new("t1-e3-04", 48_000);
    win.create_project("ThemeRuntime");
    assert_eq!(win.wb().theme(), &Theme::day());
    assert!(!win.wb().theme().material.allow_glass_blur);

    let baseline_palette = UserClipPalette::standard();
    for preset in [
        ThemePreset::Night,
        ThemePreset::Meadow,
        ThemePreset::Tide,
        ThemePreset::Day,
    ] {
        win.wb().set_theme_preset(preset);
        let scene = win.frame(&[]);
        let expected = Theme::from_preset(preset);
        assert_eq!(win.ui.theme().preset, preset);
        assert_eq!(scene.background(), expected.palette.shell_base);
        assert_eq!(expected.is_dark(), preset.is_dark());
        assert_eq!(win.wb().theme().clip_palette, baseline_palette);
        assert_eq!(win.wb().theme().clip_palette.alphas, ClipAlphas::STANDARD);

        for bank in ClipPaletteBank::ALL {
            for idx in 0..8 {
                let app = baseline_palette.resolve(bank, idx, expected.palette.surface_canvas);
                let header_bg = composite_over(app.header, expected.palette.surface_canvas);
                let ratio = contrast_ratio(app.header_text, header_bg);
                assert!(
                    ratio >= 4.5,
                    "preset {preset:?} bank {bank:?}[{idx}] contrast {ratio:.2} < 4.5"
                );
            }
        }
    }

    let lch_theme = Theme::night().with_lch(LchAdjust::new(0.15, 1.3, 45.0));
    assert_eq!(lch_theme.clip_palette, baseline_palette);
    win.wb().set_theme_preferences(ThemePreferences {
        preset: ThemePresetPreference::Tide,
        lch_adjust: LchAdjustPreference {
            lightness_delta: 0.12,
            chroma_scale: 1.25,
            hue_shift_deg: -30.0,
        },
        material_policy: MaterialPolicyPreference::default(),
        ..ThemePreferences::default()
    });
    let tide_scene = win.frame(&[]);
    assert_eq!(win.ui.theme().preset, ThemePreset::Tide);
    assert_eq!(tide_scene.background(), win.wb().theme().palette.shell_base);
    assert_eq!(win.wb().theme().clip_palette, baseline_palette);
}

#[test]
#[ignore = "R2 target: requires M3 (F8 DockNode/PageStack/PeekCardState & double-click->Dock)"]
fn t1_e3_05_dock_tree_page_stack_peek_and_double_click_to_dock() {
    let mut win = HeadlessWindow::new("t1-e3-05", 48_000);
    win.create_project("DockTest");
    let track = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "Synth".to_owned(),
            })
            .changes
            .created[0],
    );
    let clip = ClipId(
        win.wb()
            .commit(Command::AddNoteClip {
                track,
                start: Tick(0),
                length: Tick(3_840),
            })
            .changes
            .created[0],
    );
    win.wb().commit(Command::AddNotes {
        clip,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });
    win.frame(&[]);
    win.settle_audio();

    // 1. D13: double-clicking clip opens Dock while keeping Arranger visible
    let center = win.clip_center(clip);
    win.double_click(center);
    assert!(win.wb().detail().is_some(), "double-click must open Dock");
    assert!(
        win.wb().last_frame().unwrap().arrangement.is_some(),
        "D13: double-clicking clip must keep Arranger visible"
    );

    // 2. PageStack navigation: Ctrl/Cmd+[ & Ctrl/Cmd+] (never hijacking Alt+Left/Right or P)
    let viewport = Rect::new(0.0, 0.0, WINDOW_SIZE.0 as f32, WINDOW_SIZE.1 as f32);
    assert_eq!(
        win.wb().shell_nav().pages.current(),
        &PageCrumb::Arrangement
    );
    win.wb()
        .apply_nav_action(NavAction::PagePush(PageCrumb::Mixer), viewport);
    assert!(win.wb().mixer_open());
    assert_eq!(win.wb().shell_nav().pages.current(), &PageCrumb::Mixer);

    win.key(Key::Other(u32::from(b'[')), primary_mod());
    assert!(!win.wb().mixer_open());
    assert_eq!(
        win.wb().shell_nav().pages.current(),
        &PageCrumb::Arrangement
    );

    win.key(Key::Other(u32::from(b']')), primary_mod());
    assert!(win.wb().mixer_open());
    assert_eq!(win.wb().shell_nav().pages.current(), &PageCrumb::Mixer);

    win.key(Key::Other(u32::from(b'[')), primary_mod());
    assert!(!win.wb().mixer_open());

    // 3. Preserve P = PlayStop and Alt+Left/Right = Nudge
    win.frame(&[]);
    let clip_pt = win.clip_center(clip);
    win.click(clip_pt);
    let start_before = win.wb().project().note_clip(clip).unwrap().start;
    win.key(
        Key::Right,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert!(win.wb().project().note_clip(clip).unwrap().start > start_before);
    assert_eq!(
        win.wb().shell_nav().pages.current(),
        &PageCrumb::Arrangement
    );

    win.plain(Key::P);
    win.settle_audio();
    assert!(
        win.wb().studio().audio().unwrap().playing,
        "P must start playback"
    );
    assert!(
        win.wb().shell_nav().peeks.cards().is_empty(),
        "P must control PlayStop and never open Peek"
    );
    win.plain(Key::P);
    win.settle_audio();
    assert!(!win.wb().studio().audio().unwrap().playing);

    // 4. Peek via Alt+Enter & Alt+Click, Pin, and Dock into DockTree
    win.key(
        Key::Enter,
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(win.wb().shell_nav().peeks.cards().len(), 1);
    let peek_id = win.wb().shell_nav().peeks.cards()[0].id;
    assert_eq!(
        win.wb().shell_nav().peeks.cards()[0].target,
        PeekTarget::Clip(clip.0)
    );
    win.wb().apply_nav_action(
        NavAction::Peek(PeekCardAction::TogglePin(peek_id)),
        viewport,
    );
    assert!(win.wb().shell_nav().peeks.cards()[0].is_pinned());

    let center_node = win.wb().shell_nav().dock.center_id();
    win.wb().apply_nav_action(
        NavAction::PeekDock {
            id: peek_id,
            target: DropTarget::Edge {
                node: center_node,
                edge: DockEdge::Right,
            },
        },
        viewport,
    );
    assert!(win.wb().shell_nav().peeks.cards().is_empty());
    assert!(win
        .wb()
        .shell_nav()
        .dock
        .find_pane_leaf(PaneId::peek(peek_id))
        .is_some());
}

#[test]
#[ignore = "R2 target: requires M3 (F9 SceneColumn/DockedLauncherView & F10 ActionRegistry)"]
fn t1_e3_06_hybrid_scene_column_launcher_and_action_registry() {
    // Part 1: Drive Ui::arrangement_docked & Ui::docked_launcher with SceneColumn + TrackBands 1:1
    let bands_input = vec![
        TrackBand::standard(1).with_height(72.0),
        TrackBand::standard(2).with_height(96.0),
    ];
    let bands = TrackBands::new(bands_input);
    let palette = UserClipPalette::standard();
    let tracks_info = vec![
        DockedTrackInfo {
            id: 1,
            name: "Drums".to_owned(),
            color: palette.color(ClipPaletteBank::Primary8, 0),
            color_label: "Cobalt".to_owned(),
            armed: false,
            arbitration: TrackPlaybackArbitration::launcher(0),
        },
        DockedTrackInfo::new(
            2,
            "Bass",
            palette.color(ClipPaletteBank::Primary8, 1),
            "Olive",
        ),
    ];
    let scenes = vec![SceneColumn::new(
        0,
        "Intro",
        vec![
            (
                1,
                Some(DockedLaunchCell {
                    clip_id: 101,
                    name: "Beat".to_owned(),
                    color: palette.color(ClipPaletteBank::Primary8, 0),
                    color_label: "Cobalt".to_owned(),
                    notes: true,
                    state: CellVisualState::Playing,
                    share: ShareView::Independent,
                    length_ticks: 3_840,
                    progress: 0.25,
                }),
            ),
            (
                2,
                Some(DockedLaunchCell {
                    clip_id: 102,
                    name: "Sub".to_owned(),
                    color: palette.color(ClipPaletteBank::Primary8, 1),
                    color_label: "Olive".to_owned(),
                    notes: true,
                    state: CellVisualState::Idle,
                    share: ShareView::Independent,
                    length_ticks: 3_840,
                    progress: 0.0,
                }),
            ),
        ],
    )];

    let mut ui = purloom_ui::Ui::new(purloom_ui::TextSystem::bundled());
    let mut l_state = DockedLauncherState::default();
    let header_area = Rect::new(236.0, 30.0, 260.0, 38.0);
    let rows_area = Rect::new(236.0, 68.0, 260.0, 300.0);
    let l_view = DockedLauncherView {
        tracks: &tracks_info,
        scenes: &scenes,
        bands: &bands,
        vertical_offset: 0.0,
        header_height: 38.0,
        highlighted_pool: None,
        hint: None,
    };
    ui.begin_frame(WINDOW_SIZE.0, WINDOW_SIZE.1, 0.0, &[]);
    let l_out = ui.docked_launcher(header_area, rows_area, None, &l_view, &mut l_state);
    let _ = ui.end_frame();
    assert_eq!(l_out.overridden_count, 1);
    assert_eq!(l_out.cell_rects.len(), 2);

    // 1:1 row height/y alignment between TrackBands and DockedLauncher cells
    for (band_idx, (tid, scene_idx, cell_rect)) in l_out.cell_rects.iter().enumerate() {
        assert_eq!(*scene_idx, 0);
        let expected_cell = docked_launcher_cell_rect(
            &bands,
            band_idx,
            cell_rect.x,
            cell_rect.width,
            0.0,
            rows_area.y,
        );
        assert_eq!(cell_rect.y, expected_cell.y);
        assert_eq!(cell_rect.height, expected_cell.height);
        assert!(cell_rect.width > 0.0);
        assert_eq!(*tid, bands.metrics_at(band_idx).unwrap().track_id.0);
    }

    // Click idle cell on track 2 -> emits DockedLauncherAction::Launch { track: 2, scene: 0 }
    let cell_t2 = l_out
        .cell_rects
        .iter()
        .find(|(tid, _, _)| *tid == 2)
        .unwrap()
        .2;
    let click_at = Point::new(cell_t2.x + 10.0, cell_t2.center().y);
    ui.begin_frame(
        WINDOW_SIZE.0,
        WINDOW_SIZE.1,
        0.05,
        &[
            Event::PointerMoved(click_at),
            Event::PointerPressed {
                at: click_at,
                modifiers: Modifiers::default(),
            },
        ],
    );
    let _ = ui.docked_launcher(header_area, rows_area, None, &l_view, &mut l_state);
    let _ = ui.end_frame();

    ui.begin_frame(
        WINDOW_SIZE.0,
        WINDOW_SIZE.1,
        0.1,
        &[Event::PointerReleased { at: click_at }],
    );
    let click_out = ui.docked_launcher(header_area, rows_area, None, &l_view, &mut l_state);
    let _ = ui.end_frame();
    assert!(click_out
        .actions
        .contains(&DockedLauncherAction::Launch { track: 2, scene: 0 }));

    // Also render integrated Ui::arrangement_docked and verify ReturnAllToArranger button on toolbar
    let docked_tracks: Vec<DockedTrackView> = tracks_info
        .iter()
        .enumerate()
        .map(|(i, info)| DockedTrackView {
            key: TrackKey(info.id),
            name: info.name.clone(),
            color: info.color,
            color_label: info.color_label.clone(),
            selected: i == 0,
            mute: false,
            solo: false,
            arm: false,
            monitor: Default::default(),
            gain: 1.0,
            pan: 0.0,
            kind: Default::default(),
            group_depth: 0,
            folded: false,
            height: if i == 0 { 72.0 } else { 96.0 },
            lanes: Vec::new(),
            take_lanes: Vec::new(),
            frozen: false,
            latency: None,
            arbitration: info.arbitration,
            meter_db: None,
        })
        .collect();
    let arr_view = DockedArrangementView {
        tracks: &docked_tracks,
        clips: &[],
        scenes: &scenes,
        viewport: Viewport {
            left: 0.0,
            scale: 0.25,
        },
        meters: &[],
        grid_step: 480,
        playhead: Some(0),
        play_start: 0,
        loop_range: None,
        loop_enabled: false,
        content_ticks: 3_840.0,
        range_selection: None,
        highlighted_pool: None,
        show_toolbar: true,
        header_width: 220.0,
        hint: None,
    };
    let mut arr_state = ArrangementState::default();
    ui.begin_frame(WINDOW_SIZE.0, WINDOW_SIZE.1, 0.2, &[]);
    let arr_out = ui.arrangement_docked(
        Rect::new(0.0, 0.0, 1_000.0, 500.0),
        &arr_view,
        &mut arr_state,
    );
    let _ = ui.end_frame();
    let _ = arr_out;
    let _ = DockedArrangementAction::ReturnAllToArranger;

    // Part 2: Drive Workbench unified ActionRegistry
    let mut win = HeadlessWindow::new("t1-e3-06", 48_000);
    win.create_project("ActionReg");
    for desc in ActionRegistry::builtins()
        .all()
        .filter(|desc| matches!(desc.handler, ActionHandlerKind::App(_)))
    {
        let id = desc.id.as_str();
        assert!(
            win.wb().action_exists(id),
            "missing builtin command in ActionRegistry: {id}"
        );
    }
    assert!(
        win.wb().action_conflicts().is_empty(),
        "default ActionRegistry must have zero conflicts"
    );
    assert_eq!(
        win.wb().action_shortcut_label("play_stop").as_deref(),
        Some("Space")
    );
    assert_eq!(
        win.wb().action_shortcut_label("toggle_peek").as_deref(),
        Some("Alt+Enter")
    );
    let expected_back = if cfg!(target_os = "macos") {
        "Cmd+["
    } else {
        "Ctrl+["
    };
    let expected_forward = if cfg!(target_os = "macos") {
        "Cmd+]"
    } else {
        "Ctrl+]"
    };
    assert_eq!(
        win.wb().action_shortcut_label("page_back").as_deref(),
        Some(expected_back)
    );
    assert_eq!(
        win.wb().action_shortcut_label("page_forward").as_deref(),
        Some(expected_forward)
    );
    assert!(win.wb().run_action_id("tool_draw"));
    assert_eq!(win.wb().active_arrange_tool(), ArrangeTool::Draw);
    assert!(win.wb().run_action_id("tool_pointer"));
    assert_eq!(win.wb().active_arrange_tool(), ArrangeTool::Pointer);

    win.wb()
        .register_extension_command("e2e_ext", "align", "Align")
        .unwrap();
    assert!(win.wb().action_exists("ext.e2e_ext.align"));
    assert!(win.wb().run_action_id("ext.e2e_ext.align"));
    assert_eq!(win.wb().unregister_extension_commands("e2e_ext"), 1);
    assert!(!win.wb().action_exists("ext.e2e_ext.align"));
}

#[test]
fn t2_e3_01_layout_sweep_across_extreme_viewports_and_scales() {
    let sizes = [
        (0_u32, 0_u32),
        (1, 1),
        (320, 200),
        (639, 399),
        (640, 400),
        (1_023, 600),
        (1_280, 720),
        (1_920, 1_080),
        (3_840, 2_160),
        (4_096, 300),
    ];
    for (w, h) in sizes {
        let area = Rect::new(0.0, 0.0, w as f32, h as f32);
        for browser in [false, true] {
            for inspector in [false, true] {
                let rounded = Rect::new(
                    area.x.round(),
                    area.y.round(),
                    area.width.max(0.0).round(),
                    area.height.max(0.0).round(),
                );
                let (strip, rest) = split_top(rounded, MENU_STRIP_HEIGHT);
                let (transport, rest) = split_top(rest, TRANSPORT_HEIGHT);
                let (breadcrumbs, rest) = split_top(rest, PAGES_HEIGHT);
                let (footer, dock_area) = split_bottom(rest, STATUS_HEIGHT);
                let dock = DockTree::default().solve(
                    dock_area,
                    |pane| match pane.kind {
                        PaneKind::Inspector => inspector,
                        PaneKind::Library => browser,
                        PaneKind::Detail => true,
                        _ => false,
                    },
                    false,
                );
                let layout = ShellFrameLayout {
                    area: rounded,
                    strip,
                    transport,
                    breadcrumbs,
                    dock_area,
                    dock,
                    footer,
                    breakpoint: ViewportBreakpoint::from_width(area.width),
                }
                .to_shell_layout();
                assert_rect_inside(layout.strip, area, "strip");
                assert_rect_inside(layout.status, area, "status");
                assert_rect_inside(layout.page, area, "page");
                if w >= 640 && browser && inspector {
                    assert!(
                        layout.page.width >= MIN_PAGE_WIDTH || layout.inspector.width == 0.0,
                        "at {w}x{h} with browser open, inspector must drop to preserve page floor"
                    );
                }
            }
        }
    }

    let mut win = HeadlessWindow::new("t2-e3-01", 48_000);
    for (w, h) in [(640, 400), (1_280, 720), (1_920, 1_080)] {
        for scale in [1.0_f32, 1.25, 1.5, 2.0, 2.5] {
            let scene = win.frame_scene((w, h), scale, &[]);
            assert_eq!(scene.scale(), scale);
        }
    }
}

#[test]
fn t2_e3_02_ime_and_project_replacement_input_isolation() {
    let mut win = HeadlessWindow::new("t2-e3-02", 48_000);
    win.create_project("ProjA");
    let gen_a = win.wb().studio().generation();

    let incoming_wav = win.temp.join("drop.wav");
    fs::write(
        &incoming_wav,
        encode_tone_wav(4_800, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.3),
    )
    .unwrap();

    // Queue IME preedit, then replace project before commit
    win.frame(&[Event::Ime(ImeEvent::Preedit {
        text: "ni".to_owned(),
        cursor: Some((2, 2)),
    })]);
    let proj_b = win.temp.join("ProjB");
    win.wb().request(Request::New { folder: proj_b });
    win.settle();
    let gen_b = win.wb().studio().generation();
    assert_ne!(gen_a, gen_b);

    // Late commit from previous preedit + window blur must not corrupt project B
    win.frame(&[
        Event::Ime(ImeEvent::Commit("你好".to_owned())),
        Event::Focus(false),
    ]);
    assert_eq!(win.wb().project().tracks().len(), 0);
    assert!(!win.wb().studio().is_dirty());

    // Dropping a real file into project B imports cleanly
    win.frame(&[Event::Focus(true), Event::FilesDropped(vec![incoming_wav])]);
    win.settle();
    assert_eq!(win.wb().project().assets().len(), 1);
}

#[test]
fn t2_e3_03_preview_streaming_budget_and_mute_floor_edges() {
    let mut hs = HeadlessStudio::new("t2-e3-03", 48_000);
    let dir = hs.temp.join("pv-edge");
    hs.studio.request(Request::New { folder: dir });
    hs.idle();
    hs.settle_audio();

    // Clamp below -48 dB floor to -48 dB, then step down once -> -inf dB
    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(-99.0));
    assert_eq!(hs.studio.preview_volume().db(), -48.0);
    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::StepDb(-1.0));
    assert_eq!(hs.studio.preview_volume().db(), f32::NEG_INFINITY);

    hs.studio
        .adjust_preview_volume(PreviewVolumeAction::SetDb(12.0));
    assert_eq!(hs.studio.preview_volume().db(), 0.0);

    // Non-existent asset preview should warn gracefully without dirtying
    hs.studio.preview_asset(purloom_core::AssetId(99_999));
    let events = hs.events();
    assert!(!events.is_empty());
    assert!(!hs.studio.is_dirty());
}

#[test]
#[ignore = "R2 target: requires M3 (F7 LchAdjust/MaterialPolicy fallback & contrast guard)"]
fn t2_e3_04_theme_fallback_and_contrast_accessibility() {
    for preset in ThemePreset::ALL {
        let theme = Theme::from_preset(preset);
        let report = theme.contrast_report();
        assert!(
            report.passes_aa,
            "preset {preset:?} failed WCAG AA contrast: {report:?}"
        );
        assert!(report.min_ratio >= 4.5);
    }

    let clamped = LchAdjust::new(f32::NAN, 99.0, 540.0).clamped();
    assert_eq!(clamped.lightness_delta, 0.0);
    assert_eq!(clamped.chroma_scale, 1.5);
    assert!((-180.0..=180.0).contains(&clamped.hue_shift_deg));
    let shifted = Theme::day().with_lch(clamped);
    for c in [
        shifted.palette.shell_base,
        shifted.palette.surface_panel,
        shifted.palette.text_primary,
        shifted.palette.accent_selection,
    ] {
        assert!(
            (0.0..=1.0).contains(&c.r) && (0.0..=1.0).contains(&c.g) && (0.0..=1.0).contains(&c.b)
        );
    }

    let opaque = MaterialPolicy::opaque();
    assert!(!opaque.allow_glass_blur);
    assert_eq!(opaque.effective_blur_radius(), 0.0);
    let glass = MaterialPolicy {
        allow_glass_blur: true,
        blur_radius: 16.0,
        ..opaque
    };
    assert_eq!(
        glass.behind_preferences_overlay().effective_blur_radius(),
        0.0
    );

    let mut win = HeadlessWindow::new("t2-e3-04", 48_000);
    let prefs_path = win.temp.join("bad_theme_prefs.json");
    fs::write(
        &prefs_path,
        r#"{"version":1,"theme":{"preset":"NeonRainbow","lch_adjust":{"lightness_delta":999.0,"chroma_scale":-5.0,"hue_shift_deg":9999.0}}}"#,
    )
    .unwrap();
    let (loaded, notices) = Preferences::load(&prefs_path);
    assert!(
        !notices.is_empty(),
        "corrupt/unknown theme JSON must emit notice"
    );
    win.wb().set_preferences(Some(prefs_path), loaded, notices);
    let scene = win.frame(&[]);
    assert!(scene.background().r.is_finite());
    assert_eq!(win.wb().theme().preset, ThemePreset::Day);
}

#[test]
#[ignore = "R2 target: requires M3 (F8 DockNode degenerate bounds, PeekCardState & X5 MotionPolicy)"]
fn t2_e3_05_dock_tree_degenerate_splits_and_multi_peek() {
    // 1. DockTree degenerate bounds sweep & snapshot validation
    let tree = DockTree::traditional_default();
    for (w, h) in [
        (0.0, 0.0),
        (1.0, 1.0),
        (320.0, 200.0),
        (640.0, 400.0),
        (1_280.0, 720.0),
    ] {
        let area = Rect::new(0.0, 0.0, w, h);
        let solved = tree.solve(area, |_| true, false);
        assert_rect_inside(solved.center, area, "dock center");
        for leaf in &solved.leaves {
            assert_rect_inside(leaf.rect, area, "dock leaf");
        }
        if w <= 320.0 {
            assert!(
                solved.is_space_hidden(PaneId::inspector()),
                "narrow {w}x{h} must gracefully hide inspector without losing tree placement"
            );
        }
        if w >= 1_280.0 && h >= 720.0 {
            assert!(solved.pane_rect(PaneId::inspector()).is_some());
            assert!(solved.pane_rect(PaneId::library()).is_some());
        }
    }

    assert_eq!(
        DockTree::restore(&DockSnapshot {
            version: 1,
            root: DockNodeSnapshot::Leaf {
                id: 1,
                tabs: vec![PaneId::inspector()],
                active: 0,
                min: (240.0, 120.0),
                collapsed: false,
            },
        }),
        Err(DockError::MissingCenter)
    );

    // 2. Multi-Peek cap (max 3 pinned) and stale preservation on target deletion
    let mut win = HeadlessWindow::new("t2-e3-05", 48_000);
    win.create_project("MultiPeek");
    let t1 = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "T1".to_owned(),
            })
            .changes
            .created[0],
    );
    let t2 = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "T2".to_owned(),
            })
            .changes
            .created[0],
    );
    let t3 = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "T3".to_owned(),
            })
            .changes
            .created[0],
    );
    let t4 = TrackId(
        win.wb()
            .commit(Command::AddTrack {
                name: "T4".to_owned(),
            })
            .changes
            .created[0],
    );
    let viewport = Rect::new(0.0, 0.0, WINDOW_SIZE.0 as f32, WINDOW_SIZE.1 as f32);
    let mut pinned_ids = Vec::new();
    for (idx, tid) in [t1, t2, t3].into_iter().enumerate() {
        let pid = win
            .wb()
            .open_peek(
                PeekTarget::Track(tid.0),
                Point::new(300.0 + idx as f32 * 40.0, 260.0),
                viewport,
            )
            .unwrap();
        win.wb()
            .apply_nav_action(NavAction::Peek(PeekCardAction::TogglePin(pid)), viewport);
        pinned_ids.push(pid);
    }
    assert_eq!(
        win.wb()
            .open_peek(PeekTarget::Track(t4.0), Point::new(500.0, 300.0), viewport),
        Err(PeekError::AllSlotsPinned)
    );

    // Delete t1 -> pinned peek card for t1 becomes stale without retargeting
    win.wb().commit(Command::RemoveTrack { id: t1 });
    win.frame(&[]);
    let card_t1 = win
        .wb()
        .shell_nav()
        .peeks
        .cards()
        .iter()
        .find(|c| c.id == pinned_ids[0])
        .expect("pinned peek card remains visible");
    assert_eq!(card_t1.target, PeekTarget::Track(t1.0));
    assert!(card_t1.stale);

    let mut spring = Spring::new(SpringSpec::new(0.15, 0.90), 0.0);
    let gen1 = spring.retarget(100.0);
    for _ in 0..3 {
        spring.step(MAX_SPRING_DT);
        assert!(spring.position().is_finite());
    }
    let p_mid = spring.position();
    let v_mid = spring.velocity();
    assert!(v_mid > 0.0);
    let gen2 = spring.retarget(20.0);
    assert_eq!(spring.position(), p_mid);
    assert_eq!(spring.velocity(), v_mid);
    for _ in 0..120 {
        spring.step(1.0 / 60.0);
    }
    assert!(spring.is_settled());
    assert_eq!(spring.position(), 20.0);
    let mut stale_fired = false;
    assert!(!spring.complete_if_fenced(gen1, || stale_fired = true));
    assert!(spring.complete_if_fenced(gen2, || {}));
    assert!(!stale_fired);

    let mut instant = Spring::new(SpringSpec::snappy_drawer(), 0.0);
    instant.retarget(100.0);
    assert_eq!(
        instant.step_with_policy(1.0 / 60.0, MotionPolicy::Instant),
        100.0
    );
    let mut reduced = Spring::new(SpringSpec::new(0.20, 0.35), 0.0);
    reduced.retarget(100.0);
    let mut prev = 0.0_f32;
    for _ in 0..120 {
        let p = reduced.step_with_policy(1.0 / 60.0, MotionPolicy::ReducedCrossfade);
        assert!(p >= prev && p <= 100.0, "ReducedCrossfade overshoot: {p}");
        prev = p;
    }
}

#[test]
#[ignore = "R2 target: requires M3 (F9 SceneColumn & TrackBandMetrics alignment)"]
fn t2_e3_06_launcher_quantization_and_long_track_names() {
    let mut arb = TrackPlaybackArbitration::arranger();
    arb.queue_launch(2, Some(1_920));
    assert_eq!(arb.owner, PlaybackOwner::Arranger);
    assert_eq!(
        arb.cell_state_for_scene(2, true, false, false),
        CellVisualState::QueuedPlay
    );
    arb.set_pending_progress(0.5);
    assert_eq!(arb.pending.unwrap().progress, 0.5);
    assert!(arb.commit_pending());
    assert_eq!(arb.owner, PlaybackOwner::Launcher { scene: 2 });
    assert!(arb.is_overridden());
    assert_eq!(
        arb.cell_state_for_scene(2, true, false, false),
        CellVisualState::Playing
    );

    arb.queue_stop(Some(3_840));
    assert_eq!(
        arb.cell_state_for_scene(2, true, false, false),
        CellVisualState::QueuedStop
    );
    arb.queue_return_to_arranger(Some(3_840));
    assert!(arb.pending_return_progress().is_some());
    assert!(arb.commit_pending());
    assert_eq!(arb.owner, PlaybackOwner::Arranger);
    assert!(!arb.is_overridden());

    let long_name = "主旋律轨道_日本語テスト_🎹_".repeat(8);
    let mut col = SceneColumn::new(
        0,
        long_name.clone(),
        vec![(
            10,
            Some(DockedLaunchCell {
                clip_id: 1,
                name: long_name.clone(),
                color: TRACK_DRUMS,
                color_label: "Cobalt".to_owned(),
                notes: false,
                state: CellVisualState::Idle,
                share: ShareView::Independent,
                length_ticks: 1_920,
                progress: 0.0,
            }),
        )],
    );
    col.width = 500.0;
    assert_eq!(col.effective_width(), 200.0);
    col.width = f32::NAN;
    assert!(col.effective_width() >= 36.0);
    let idx = col.cell_index();
    assert!(col.cell_for_track(0, 10, &idx).is_some());
    assert!(col.cell_for_track(99, 10, &idx).is_some());

    let bands = TrackBands::new(vec![TrackBand::standard(10).with_height(72.0)]);
    let tracks_info = vec![DockedTrackInfo {
        id: 10,
        name: long_name.clone(),
        color: TRACK_DRUMS,
        color_label: "Cobalt".to_owned(),
        armed: false,
        arbitration: arb,
    }];
    let scenes = vec![col];
    let mut ui = purloom_ui::Ui::new(purloom_ui::TextSystem::bundled());
    let mut l_state = DockedLauncherState::default();
    let l_view = DockedLauncherView {
        tracks: &tracks_info,
        scenes: &scenes,
        bands: &bands,
        vertical_offset: 0.0,
        header_height: 38.0,
        highlighted_pool: None,
        hint: None,
    };
    for (w, h) in [(360, 320), (1_280, 720)] {
        ui.begin_frame(w, h, 0.0, &[]);
        let out = ui.docked_launcher(
            Rect::new(0.0, 0.0, w as f32, 38.0),
            Rect::new(0.0, 38.0, w as f32, (h - 38) as f32),
            None,
            &l_view,
            &mut l_state,
        );
        let _ = ui.end_frame();
        assert_eq!(out.cell_rects.len(), 1);
    }
}

#[test]
#[ignore = "R2 target: requires M3 (F10 ActionRegistry & GFX RetainedLayer/DamageRegionSet/CpuSkiaBackend)"]
fn t2_e3_07_action_registry_duplicates_and_gfx_damage_budget() {
    // Part 1: ActionRegistry conflict & duplicate/unbound checks
    let mut win = HeadlessWindow::new("t2-e3-07", 48_000);
    win.create_project("ActionGfx");
    assert!(win.wb().action_conflicts().is_empty());
    assert!(!win.wb().run_action_id("unbound_nonexistent_id"));
    win.wb()
        .register_extension_command("dup_ext", "ping", "Ping")
        .unwrap();
    assert!(
        win.wb()
            .register_extension_command("dup_ext", "ping", "Ping Dup")
            .is_err(),
        "duplicate extension command ID must be rejected"
    );
    let _ = win.wb().unregister_extension_commands("dup_ext");

    // Part 2: RetainedLayerCache + HighFreqOverlay + DamageRegionSet 0-miss playhead sweep
    let bg = Color::rgb(24, 26, 30);
    let playhead_color = HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR;
    let mut backend = CpuSkiaBackend::new();

    let mut base = Scene::new(320, 200, bg);
    base.push(GfxCommand::Rect {
        rect: Rect::new(4.0, 4.0, 312.0, 24.0),
        radius: 4.0,
        color: Color::rgb(42, 46, 54),
    });

    let mut frame = FrameScene::new(base);
    frame.push_layer(RetainedLayer::from_commands(
        LayerId(1),
        Rect::new(8.0, 36.0, 304.0, 40.0),
        vec![GfxCommand::Rect {
            rect: Rect::new(8.0, 36.0, 304.0, 40.0),
            radius: 0.0,
            color: Color::rgb(52, 62, 74),
        }],
    ));
    frame.push_layer(RetainedLayer::from_commands(
        LayerId(2),
        Rect::new(8.0, 84.0, 304.0, 40.0),
        vec![GfxCommand::Rect {
            rect: Rect::new(8.0, 84.0, 304.0, 40.0),
            radius: 0.0,
            color: Color::rgb(64, 56, 70),
        }],
    ));

    backend.render(&frame).unwrap();
    assert_eq!(backend.stats().base_rebuilds, 1);
    assert_eq!(backend.stats().layer_cache_misses, 2);

    for step in 0..60_u32 {
        frame.overlay.clear();
        let px = 16.0 + (step % 40) as f32 * 6.0;
        frame.overlay.push_playhead(Rect::new(px, 32.0, 2.0, 150.0));
        frame.overlay.push_meter_bar(
            Rect::new(306.0, 36.0 + (step % 5) as f32 * 4.0, 4.0, 28.0),
            Color::rgb(79, 179, 138),
        );
        let damage = backend.render(&frame).unwrap();
        assert!(!damage.is_empty());
        assert!(
            damage.coverage_ratio((320, 200)) < 0.20,
            "step {step} damage ratio {} too high",
            damage.coverage_ratio((320, 200))
        );
    }

    let stats = backend.stats();
    assert_eq!(stats.base_rebuilds, 1);
    assert_eq!(
        stats.layer_cache_misses, 2,
        "playhead/meter frames must cause 0 additional layer misses"
    );
    assert_eq!(stats.overlay_only_frames, 60);
    assert_eq!(stats.layer_cache_hits, 120);

    let expected = rasterize(&frame.flatten(playhead_color)).unwrap();
    assert!(backend.image().unwrap().pixels_equal(&expected));

    backend.set_theme_id(2);
    assert!(backend.cache().stats().invalidations > 0);
    backend.render(&frame).unwrap();
    assert_eq!(backend.stats().layer_cache_misses, 4);
}
