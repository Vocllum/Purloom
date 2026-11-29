use std::rc::Rc;

use purloom_app::{
    open_content, open_workbench, render_device_chain, render_workbench, sample_chain,
    write_sample_project, xrgb, Content, ImeCall, ImeSync, KeyInput, Translator, WindowArgs,
};
use purloom_gfx::{
    rasterize, Color, Command, CpuSkiaBackend, FrameScene, HighFreqOverlay, LayerId, OverlayScene,
    Point, Rect, RetainedLayer, Scene,
};
use purloom_ui::{ImeRequest, Modifiers, TextSystem, Ui, WidgetId};
use winit::dpi::PhysicalPosition;
use winit::event::{
    DeviceId, ElementState, Modifiers as WinitModifiers, MouseButton, MouseScrollDelta, TouchPhase,
    WindowEvent,
};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::WindowId;

const DEVICE: DeviceId = DeviceId::dummy();

fn device_chain_args() -> WindowArgs {
    WindowArgs {
        folder: None,
        device_chain: true,
        frames: None,
        exit: false,
    }
}

fn blank_workbench_args() -> WindowArgs {
    WindowArgs {
        folder: None,
        device_chain: false,
        frames: None,
        exit: false,
    }
}

fn build_layered_frame(playhead_x: f32, meter_h: f32) -> FrameScene {
    let bg = Color::rgb(242, 238, 232);
    let mut base = Scene::with_scale(400, 200, 1.0, bg);
    base.push(Command::Rect {
        rect: Rect::new(12.0, 12.0, 376.0, 176.0),
        radius: 6.0,
        color: Color::rgb(250, 248, 244),
    });

    let layer_bounds = Rect::new(24.0, 24.0, 180.0, 140.0);
    let layer = RetainedLayer::from_commands(
        LayerId::keyed(1, 42),
        layer_bounds,
        vec![
            Command::Rect {
                rect: layer_bounds,
                radius: 0.0,
                color: Color::rgb(250, 248, 244),
            },
            Command::Rect {
                rect: Rect::new(30.0, 34.0, 160.0, 44.0),
                radius: 4.0,
                color: Color::rgb(120, 152, 184),
            },
            Command::Rect {
                rect: Rect::new(30.0, 90.0, 140.0, 44.0),
                radius: 4.0,
                color: Color::rgb(196, 132, 92),
            },
        ],
    );

    let mut frame = FrameScene::new(base);
    frame.push_layer(layer);
    frame
        .overlay
        .push_playhead(Rect::new(playhead_x, 20.0, 2.0, 160.0));
    frame.overlay.push_meter_bar(
        Rect::new(240.0, 160.0 - meter_h, 10.0, meter_h),
        Color::rgb(78, 178, 104),
    );
    frame
}

fn image_to_xrgb(image: &purloom_gfx::Image) -> Vec<u32> {
    let mut out = vec![0_u32; (image.width() * image.height()) as usize];
    image.write_xrgb(&mut out);
    out
}

#[test]
fn dirty_rect_blitting_updates_only_damaged_pixels_when_buffer_age_is_one() {
    let args = device_chain_args();
    let content = open_content(&args).unwrap();
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();
    let size = (400, 200);
    let mut surface_buf = vec![0x00FF_00FF_u32; (size.0 * size.1) as usize];

    // Frame 1: initial full present (buffer age 0).
    let frame1 = build_layered_frame(40.0, 40.0);
    let r1 = host
        .present_frame_scene(primary, &frame1, &mut surface_buf, size, 0)
        .unwrap();
    assert!(r1.rasterized);
    assert_eq!(r1.present_mode, "full");
    assert_eq!(r1.backend_stats.base_rebuilds, 1);
    assert_eq!(r1.presenter_stats.full_presents, 1);

    let expected1 = rasterize(&frame1.flatten(HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR)).unwrap();
    assert_eq!(surface_buf, image_to_xrgb(&expected1));

    // Seed sentinel far outside the playhead/meter dirty regions to prove write_xrgb_dirty does not
    // touch undamaged regions when buffer_age == 1.
    let sentinel_pos = (360_usize, 150_usize);
    let sentinel_idx = sentinel_pos.1 * size.0 as usize + sentinel_pos.0;
    let sentinel_val = 0x00DE_ADBE_u32;
    let original_pixel = surface_buf[sentinel_idx];
    assert_ne!(original_pixel, sentinel_val);
    surface_buf[sentinel_idx] = sentinel_val;

    // Frame 2: only playhead and meter bar move; base and retained layer are unchanged.
    let frame2 = build_layered_frame(96.0, 68.0);
    let r2 = host
        .present_frame_scene(primary, &frame2, &mut surface_buf, size, 1)
        .unwrap();
    assert!(r2.rasterized);
    assert_eq!(r2.present_mode, "partial");
    assert!(!r2.damage_rects.is_empty());
    assert_eq!(r2.backend_stats.base_rebuilds, 1);
    assert_eq!(r2.backend_stats.overlay_only_frames, 1);
    assert_eq!(r2.presenter_stats.partial_presents, 1);

    // Undamaged pixel was never touched by dirty-rect blitting.
    assert_eq!(surface_buf[sentinel_idx], sentinel_val);

    // Restoring sentinel makes the whole surface buffer match a full reference rasterization.
    surface_buf[sentinel_idx] = original_pixel;
    let expected2 = rasterize(&frame2.flatten(HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR)).unwrap();
    assert_eq!(surface_buf, image_to_xrgb(&expected2));
    assert!(host.window_image(primary).unwrap().pixels_equal(&expected2));

    surface_buf[sentinel_idx] = sentinel_val;
    let mut overlay = OverlayScene::new();
    overlay.push_playhead(
        Rect::new(140.0, 20.0, 2.0, 160.0),
        HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR,
    );
    overlay.push_meter_bar(
        Rect::new(240.0, 110.0, 10.0, 50.0),
        Color::rgb(78, 178, 104),
    );
    let r3 = host
        .present_overlay(primary, &overlay, &mut surface_buf, size, 1)
        .unwrap();
    assert!(r3.rasterized);
    assert_eq!(r3.present_mode, "partial");
    assert!(!r3.damage_rects.is_empty());
    assert_eq!(r3.backend_stats.base_rebuilds, 1);
    assert_eq!(r3.backend_stats.overlay_only_frames, 2);
    assert_eq!(surface_buf[sentinel_idx], sentinel_val);
}

#[test]
fn buffer_age_fallback_performs_full_copy_when_age_is_not_one_and_preserves_dpi_strip() {
    let args = device_chain_args();
    let content = open_content(&args).unwrap();
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();

    // Fractional 1.25 scale on 126x126 physical yields 100x100 logical => 125x125 image + 1px strip.
    let physical = (126_u32, 126_u32);
    let mut buf = vec![0x00AA_BBCC_u32; (physical.0 * physical.1) as usize];
    let first = host
        .redraw_window(primary, physical, 1.25, &mut buf, 0)
        .unwrap();
    assert!(first.rendered);
    assert!(first.rasterized);
    assert_eq!(first.present_mode, "full");
    let img = host.window_image(primary).unwrap();
    assert_eq!((img.width(), img.height()), (125, 125));
    let expected_fill = xrgb(Ui::new(TextSystem::bundled()).theme().palette.shell_base);
    // Verify the 1px right/bottom fractional-DPI strip is filled with the scene background.
    for (i, &pixel) in buf.iter().enumerate() {
        if i % 126 == 125 || i / 126 == 125 {
            assert_eq!(pixel, expected_fill, "strip pixel {i}");
        }
    }

    // Now simulate a double-buffered swapchain handing back an age-2 buffer with stale garbage.
    let mut stale_buf = vec![0x0011_2233_u32; (physical.0 * physical.1) as usize];
    let second = host
        .redraw_window(primary, physical, 1.25, &mut stale_buf, 2)
        .unwrap();
    // No content changed, so no redundant rasterization occurred, yet age != 1 triggered full copy!
    assert!(!second.rasterized);
    assert_eq!(second.present_mode, "full");
    assert_eq!(stale_buf, buf);

    // Same full-copy fallback for age == 0 after a small overlay-only update.
    let frame_a = build_layered_frame(30.0, 20.0);
    let mut big_a = vec![0_u32; 400 * 200];
    host.present_frame_scene(primary, &frame_a, &mut big_a, (400, 200), 0)
        .unwrap();

    let frame_b = build_layered_frame(50.0, 30.0);
    let mut stale_big = vec![0x0077_8899_u32; 400 * 200];
    let report_b = host
        .present_frame_scene(primary, &frame_b, &mut stale_big, (400, 200), 2)
        .unwrap();
    assert_eq!(report_b.present_mode, "full");
    let expected_b = rasterize(&frame_b.flatten(HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR)).unwrap();
    assert_eq!(stale_big, image_to_xrgb(&expected_b));

    // Explicit resize invalidation forces full copy even when buffer_age == 1.
    host.mark_window_resized(primary);
    let mut resized_buf = vec![0x0055_6677_u32; 400 * 200];
    let report_resized = host
        .present_frame_scene(primary, &frame_b, &mut resized_buf, (400, 200), 1)
        .unwrap();
    assert!(!report_resized.rasterized);
    assert_eq!(report_resized.present_mode, "full");
    assert_eq!(resized_buf, image_to_xrgb(&expected_b));
}

#[test]
fn identical_frame_skips_redundant_rasterization_and_writes_zero_pixels() {
    let args = device_chain_args();
    let content = open_content(&args).unwrap();
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();
    let physical = (640, 400);
    let mut buf = vec![0_u32; (physical.0 * physical.1) as usize];

    let r1 = host
        .redraw_window(primary, physical, 1.0, &mut buf, 0)
        .unwrap();
    assert!(r1.rendered);
    assert!(r1.rasterized);
    assert_eq!(r1.present_mode, "full");
    assert_eq!(r1.backend_stats.base_rebuilds, 1);
    assert_eq!(r1.presenter_stats.rasterized_frames, 1);
    assert_eq!(r1.presenter_stats.skipped_frames, 0);

    // Mark dirty without mutating any UI state; identical Scene hash must skip rasterization and
    // perform an empty present when buffer_age == 1.
    let sentinel_idx = 42;
    let sentinel = 0x00CA_FEBA_u32;
    buf[sentinel_idx] = sentinel;
    host.mark_window_dirty(primary);
    let r2 = host
        .redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    assert!(r2.rendered);
    assert!(!r2.rasterized);
    assert_eq!(r2.present_mode, "empty");
    assert!(r2.damage_rects.is_empty());
    assert_eq!(r2.backend_stats.base_rebuilds, 1);
    assert_eq!(r2.presenter_stats.rasterized_frames, 1);
    assert_eq!(r2.presenter_stats.skipped_frames, 1);
    assert_eq!(r2.presenter_stats.empty_presents, 1);
    assert_eq!(buf[sentinel_idx], sentinel);

    // Identical FrameScene and OverlayScene submissions also skip cleanly.
    let frame = build_layered_frame(72.0, 44.0);
    let mut fbuf = vec![0_u32; 400 * 200];
    let rf1 = host
        .present_frame_scene(primary, &frame, &mut fbuf, (400, 200), 0)
        .unwrap();
    assert!(rf1.rasterized);
    fbuf[10] = sentinel;
    let rf2 = host
        .present_frame_scene(primary, &frame, &mut fbuf, (400, 200), 1)
        .unwrap();
    assert!(!rf2.rasterized);
    assert_eq!(rf2.present_mode, "empty");
    assert_eq!(fbuf[10], sentinel);

    let mut overlay = OverlayScene::new();
    overlay.push_playhead(
        Rect::new(100.0, 20.0, 2.0, 160.0),
        HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR,
    );
    let ro1 = host
        .present_overlay(primary, &overlay, &mut fbuf, (400, 200), 1)
        .unwrap();
    assert!(ro1.rasterized);
    assert_eq!(ro1.present_mode, "partial");
    fbuf[10] = sentinel;
    let ro2 = host
        .present_overlay(primary, &overlay, &mut fbuf, (400, 200), 1)
        .unwrap();
    assert!(!ro2.rasterized);
    assert_eq!(ro2.present_mode, "empty");
    assert_eq!(fbuf[10], sentinel);
}

#[test]
fn unconditional_300ms_spin_after_input_is_removed() {
    let args = blank_workbench_args();
    let content = open_content(&args).unwrap();
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();
    let physical = (800, 500);
    let mut buf = vec![0_u32; (physical.0 * physical.1) as usize];

    // Initial frame settles immediately without spinning.
    assert!(host.window_wants_frame(primary));
    host.redraw_window(primary, physical, 1.0, &mut buf, 0)
        .unwrap();
    assert!(!host.window_wants_frame(primary));

    // Deliver pointer movement; window wants exactly one frame, then immediately rests (<1ms later)
    // instead of spinning continuously for 300ms.
    host.push_window_event(
        primary,
        &WindowEvent::CursorMoved {
            device_id: DEVICE,
            position: PhysicalPosition::new(120.0, 80.0),
        },
    );
    assert!(host.window_wants_frame(primary));
    host.redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    assert!(
        !host.window_wants_frame(primary),
        "shell must not force continuous repaints for 300ms after input"
    );
}

#[test]
fn multi_window_rc_refcell_host_isolates_windows_and_shares_single_thread_studio() {
    let args = blank_workbench_args();
    let content = open_content(&args).unwrap();
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();
    let secondary = WindowId::from(2_u64);

    // Shared Rc<RefCell<StudioHost>> handle on the UI thread.
    let shared_handle = Rc::clone(host.host());
    assert_eq!(host.host_strong_count(), 2);
    assert!(!shared_handle.borrow().title().is_empty());

    // Open a secondary window sharing the same StudioHost.
    assert!(host.open_secondary_window(secondary, Ui::new(TextSystem::bundled())));
    assert!(!host.open_secondary_window(secondary, Ui::new(TextSystem::bundled())));
    assert_eq!(host.window_count(), 2);

    // Render primary and secondary windows independently at distinct resolutions and scales.
    let mut buf_primary = vec![0_u32; 640 * 400];
    let mut buf_secondary = vec![0_u32; 480 * 300];
    host.set_window_scale(secondary, 1.5);
    let rp = host
        .redraw_window(primary, (640, 400), 1.0, &mut buf_primary, 0)
        .unwrap();
    let rs = host
        .redraw_window(secondary, (480, 300), 1.5, &mut buf_secondary, 0)
        .unwrap();
    assert!(rp.rasterized && rs.rasterized);
    assert_eq!(host.window_drawn(primary), 1);
    assert_eq!(host.window_drawn(secondary), 1);
    assert_eq!(
        (
            host.window_image(primary).unwrap().width(),
            host.window_image(primary).unwrap().height()
        ),
        (640, 400)
    );
    assert_eq!(
        (
            host.window_image(secondary).unwrap().width(),
            host.window_image(secondary).unwrap().height()
        ),
        (480, 300)
    );

    // Input sent to secondary window does not wake or pollute primary window.
    host.push_window_event(
        secondary,
        &WindowEvent::MouseInput {
            device_id: DEVICE,
            state: ElementState::Pressed,
            button: MouseButton::Back,
        },
    );
    assert!(!host.window_wants_frame(primary));
    assert!(host.window_wants_frame(secondary));
    let sec_ext = host.take_window_extended_events(secondary);
    assert_eq!(sec_ext.len(), 1);
    assert_eq!(sec_ext[0].nav_button_name(), Some("MouseBack"));
    assert!(host.take_window_extended_events(primary).is_empty());

    // Closing secondary window removes only that window without exiting the app.
    assert!(!host.close_window(secondary));
    assert_eq!(host.window_count(), 1);
    assert!(host.has_window(primary));
    assert!(!host.has_window(secondary));

    // Closing primary window requests app exit.
    assert!(host.close_window(primary));
}

#[test]
fn extended_input_translates_brackets_fkeys_mouse_nav_and_wheel_precision() {
    let key_input = |logical: WinitKey, unmodified: WinitKey, code: KeyCode| KeyInput {
        logical,
        unmodified,
        physical: PhysicalKey::Code(code),
        text: None,
        pressed: true,
        repeat: false,
    };

    // BracketLeft / BracketRight: direct, shifted (unmodified), and non-Latin physical fallback.
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("[".into()),
            WinitKey::Character("[".into()),
            KeyCode::BracketLeft
        )),
        Some("BracketLeft")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("{".into()),
            WinitKey::Character("[".into()),
            KeyCode::BracketLeft
        )),
        Some("BracketLeft")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("х".into()),
            WinitKey::Character("х".into()),
            KeyCode::BracketLeft
        )),
        Some("BracketLeft")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("]".into()),
            WinitKey::Character("]".into()),
            KeyCode::BracketRight
        )),
        Some("BracketRight")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("}".into()),
            WinitKey::Character("]".into()),
            KeyCode::BracketRight
        )),
        Some("BracketRight")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("ъ".into()),
            WinitKey::Character("ъ".into()),
            KeyCode::BracketRight
        )),
        Some("BracketRight")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Character("`".into()),
            WinitKey::Character("`".into()),
            KeyCode::Backquote
        )),
        Some("Backquote")
    );
    assert_eq!(
        Translator::translate_key_token(&key_input(
            WinitKey::Named(NamedKey::Insert),
            WinitKey::Named(NamedKey::Insert),
            KeyCode::Insert
        )),
        Some("Insert")
    );

    // F1..F12 named keys and physical fallbacks.
    let fkeys = [
        (NamedKey::F1, KeyCode::F1, "F1"),
        (NamedKey::F2, KeyCode::F2, "F2"),
        (NamedKey::F3, KeyCode::F3, "F3"),
        (NamedKey::F4, KeyCode::F4, "F4"),
        (NamedKey::F5, KeyCode::F5, "F5"),
        (NamedKey::F6, KeyCode::F6, "F6"),
        (NamedKey::F7, KeyCode::F7, "F7"),
        (NamedKey::F8, KeyCode::F8, "F8"),
        (NamedKey::F9, KeyCode::F9, "F9"),
        (NamedKey::F10, KeyCode::F10, "F10"),
        (NamedKey::F11, KeyCode::F11, "F11"),
        (NamedKey::F12, KeyCode::F12, "F12"),
    ];
    for (named, code, token) in fkeys {
        assert_eq!(
            Translator::translate_key_token(&key_input(
                WinitKey::Named(named),
                WinitKey::Named(named),
                code
            )),
            Some(token)
        );
        assert_eq!(
            Translator::translate_key_token(&key_input(
                WinitKey::Character("?".into()),
                WinitKey::Character("?".into()),
                code
            )),
            Some(token)
        );
    }

    // Mouse Back / Forward and Pixel vs Line wheel precision on Translator.
    let mut translator = Translator::new();
    translator.set_scale(2.0);
    translator.window_event(&WindowEvent::CursorMoved {
        device_id: DEVICE,
        position: PhysicalPosition::new(100.0, 60.0),
    });
    translator.window_event(&WindowEvent::ModifiersChanged(WinitModifiers::from(
        ModifiersState::CONTROL,
    )));
    translator.window_event(&WindowEvent::MouseInput {
        device_id: DEVICE,
        state: ElementState::Pressed,
        button: MouseButton::Back,
    });
    translator.window_event(&WindowEvent::MouseInput {
        device_id: DEVICE,
        state: ElementState::Released,
        button: MouseButton::Forward,
    });
    translator.window_event(&WindowEvent::MouseWheel {
        device_id: DEVICE,
        delta: MouseScrollDelta::LineDelta(1.0, -2.0),
        phase: TouchPhase::Moved,
    });
    translator.window_event(&WindowEvent::MouseWheel {
        device_id: DEVICE,
        delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(15.0, -7.0)),
        phase: TouchPhase::Moved,
    });
    translator.key(
        &key_input(
            WinitKey::Character("[".into()),
            WinitKey::Character("[".into()),
            KeyCode::BracketLeft,
        ),
        false,
    );
    // Synthetic key must not emit into extended queue either.
    translator.key(
        &key_input(
            WinitKey::Character("]".into()),
            WinitKey::Character("]".into()),
            KeyCode::BracketRight,
        ),
        true,
    );

    let extended = translator.take_extended();
    assert_eq!(extended.len(), 5);
    assert_eq!(extended[0].nav_button_name(), Some("MouseBack"));
    assert_eq!(extended[0].is_pressed(), Some(true));
    assert_eq!(extended[0].pointer(), Some(Point::new(50.0, 30.0)));
    assert_eq!(
        extended[0].modifiers(),
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    );

    assert_eq!(extended[1].nav_button_name(), Some("MouseForward"));
    assert_eq!(extended[1].is_pressed(), Some(false));

    assert_eq!(extended[2].wheel_is_pixel(), Some(false));
    assert_eq!(extended[2].wheel_lines(), Some((1.0, -2.0)));
    assert_eq!(extended[2].wheel_px(), Some((40.0, -80.0)));

    assert_eq!(extended[3].wheel_is_pixel(), Some(true));
    assert_eq!(extended[3].wheel_px(), Some((7.5, -3.5)));
    assert_eq!(extended[3].wheel_lines(), Some((7.5 / 40.0, -3.5 / 40.0)));

    assert_eq!(extended[4].key_token(), Some("BracketLeft"));
    assert_eq!(extended[4].is_pressed(), Some(true));
    assert_eq!(extended[4].is_repeat(), Some(false));

    // Also verify standard Event::Key emits ASCII b'[' / b']' / b'`' in Key::Other so
    // `page_stack::resolve_page_nav_event` and `preferences_modal` receive live bracket chords.
    let mut ui_events = Vec::new();
    translator.flush(&mut ui_events);
    assert!(ui_events.iter().any(|ev| matches!(
        ev,
        purloom_ui::Event::Key {
            key: purloom_ui::Key::Other(code),
            pressed: true,
            ..
        } if *code == u32::from(b'[')
    )));

    let mut bracket_check = Translator::new();
    bracket_check.key(
        &key_input(
            WinitKey::Character("]".into()),
            WinitKey::Character("]".into()),
            KeyCode::BracketRight,
        ),
        false,
    );
    bracket_check.key(
        &key_input(
            WinitKey::Character("`".into()),
            WinitKey::Character("`".into()),
            KeyCode::Backquote,
        ),
        false,
    );
    let mut bracket_events = Vec::new();
    bracket_check.flush(&mut bracket_events);
    assert_eq!(
        bracket_events,
        vec![
            purloom_ui::Event::Key {
                key: purloom_ui::Key::Other(u32::from(b']')),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            },
            purloom_ui::Event::Key {
                key: purloom_ui::Key::Other(u32::from(b'`')),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            },
        ]
    );

    // Verify ImeSync::is_allowed and reset for multi-window focus loss.
    let mut ime = ImeSync::default();
    assert!(!ime.is_allowed());
    assert_eq!(ime.reset(), None);
    let calls = ime.step(
        Some(ImeRequest {
            area: Rect::new(10.0, 20.0, 1.0, 16.0),
            field: WidgetId::new("search"),
        }),
        1.0,
    );
    assert_eq!(calls.len(), 2);
    assert!(ime.is_allowed());
    assert_eq!(ime.reset(), Some(ImeCall::Allow(false)));
    assert!(!ime.is_allowed());
    assert_eq!(ime.reset(), None);
}

#[test]
fn snapshot_png_output_is_deterministic_and_pixel_exact_with_cpu_skia_backend() {
    // 1. DeviceChain snapshot equivalence: rasterize(&Scene) == CpuSkiaBackend::render(&FrameScene).
    let mut view = sample_chain();
    let scene = render_device_chain(&mut view);
    let direct = rasterize(&scene).unwrap();
    let mut backend = CpuSkiaBackend::new();
    backend.render(&FrameScene::from(scene.clone())).unwrap();
    let composited = backend.image().unwrap();
    assert!(composited.pixels_equal(&direct));
    assert_eq!(
        composited.encode_png().unwrap(),
        direct.encode_png().unwrap()
    );

    // Also verify HeadlessShellHost produces identical XRGB pixels for the same DeviceChain scene.
    let args = device_chain_args();
    let content = Content::DeviceChain(Box::new(sample_chain()));
    let mut host = args.open_headless_host(content, Ui::new(TextSystem::bundled()));
    let primary = host.primary_window_id();
    let physical = (direct.width(), direct.height());
    let mut surface_buf = vec![0_u32; (physical.0 * physical.1) as usize];
    host.redraw_window(primary, physical, 1.0, &mut surface_buf, 0)
        .unwrap();
    assert_eq!(surface_buf, image_to_xrgb(&direct));

    // 2. Workbench snapshot determinism & CpuSkiaBackend equivalence (matches purloom-mcp snapshot_ui).
    let dir = std::env::temp_dir().join(format!(
        "purloom-window-gfx-snapshot-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    write_sample_project(&dir).unwrap();
    let mut wb1 = open_workbench(&dir).unwrap();
    wb1.load_waveforms(|| {});
    wb1.wait_waveforms();
    let mut wb2 = open_workbench(&dir).unwrap();
    wb2.load_waveforms(|| {});
    wb2.wait_waveforms();
    let wb_scene1 = render_workbench(&mut wb1, 640, 400, 1.0);
    let wb_scene2 = render_workbench(&mut wb2, 640, 400, 1.0);
    let wb_direct1 = rasterize(&wb_scene1).unwrap();
    let wb_direct2 = rasterize(&wb_scene2).unwrap();
    assert_eq!(
        wb_direct1.encode_png().unwrap(),
        wb_direct2.encode_png().unwrap()
    );

    let mut wb_backend = CpuSkiaBackend::new();
    wb_backend.render(&FrameScene::from(wb_scene1)).unwrap();
    let wb_composited = wb_backend.image().unwrap();
    assert!(wb_composited.pixels_equal(&wb_direct1));
    assert_eq!(
        wb_composited.encode_png().unwrap(),
        wb_direct1.encode_png().unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mouse_nav_buttons_and_bracket_chords_drive_workbench_page_stack_live() {
    let dir = std::env::temp_dir().join(format!(
        "purloom-window-gfx-pagestack-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    write_sample_project(&dir).unwrap();
    let mut wb = open_workbench(&dir).unwrap();
    wb.load_waveforms(|| {});
    wb.wait_waveforms();
    let args = blank_workbench_args();
    let mut host = args.open_headless_host(
        Content::Workbench(Box::new(wb)),
        Ui::new(TextSystem::bundled()),
    );
    let primary = host.primary_window_id();
    let physical = (800_u32, 500_u32);
    let mut buf = vec![0_u32; (physical.0 * physical.1) as usize];

    // Push Mixer onto PageStack so Back/Forward history is populated.
    {
        let mut h = host.host().borrow_mut();
        let Content::Workbench(wb) = h.content_mut() else {
            panic!("expected workbench");
        };
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Arrangement
        );
        wb.shell_nav_mut()
            .pages
            .push(purloom_ui::views::PageCrumb::Mixer);
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Mixer
        );
    }
    host.redraw_window(primary, physical, 1.0, &mut buf, 0)
        .unwrap();

    // 1. Hardware Mouse Back navigates back to Arrangement.
    host.push_window_event(
        primary,
        &WindowEvent::MouseInput {
            device_id: DEVICE,
            state: ElementState::Pressed,
            button: MouseButton::Back,
        },
    );
    host.redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    {
        let h = host.host().borrow();
        let Content::Workbench(wb) = h.content() else {
            panic!("expected workbench");
        };
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Arrangement
        );
    }

    // 2. Hardware Mouse Forward navigates forward to Mixer.
    host.push_window_event(
        primary,
        &WindowEvent::MouseInput {
            device_id: DEVICE,
            state: ElementState::Pressed,
            button: MouseButton::Forward,
        },
    );
    host.redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    {
        let h = host.host().borrow();
        let Content::Workbench(wb) = h.content() else {
            panic!("expected workbench");
        };
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Mixer
        );
    }

    // 3. Ctrl+[ (Cmd+[ on macOS) navigates back to Arrangement via live Key::Other(b'[').
    let primary_mod = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    host.push_window_event(
        primary,
        &WindowEvent::ModifiersChanged(WinitModifiers::from(primary_mod)),
    );
    host.push_key_input(
        primary,
        &KeyInput {
            logical: WinitKey::Character("[".into()),
            unmodified: WinitKey::Character("[".into()),
            physical: PhysicalKey::Code(KeyCode::BracketLeft),
            text: None,
            pressed: true,
            repeat: false,
        },
        false,
    );
    host.redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    {
        let h = host.host().borrow();
        let Content::Workbench(wb) = h.content() else {
            panic!("expected workbench");
        };
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Arrangement
        );
    }

    // 4. Ctrl+] (Cmd+] on macOS) navigates forward to Mixer via live Key::Other(b']').
    host.push_key_input(
        primary,
        &KeyInput {
            logical: WinitKey::Character("]".into()),
            unmodified: WinitKey::Character("]".into()),
            physical: PhysicalKey::Code(KeyCode::BracketRight),
            text: None,
            pressed: true,
            repeat: false,
        },
        false,
    );
    host.redraw_window(primary, physical, 1.0, &mut buf, 1)
        .unwrap();
    {
        let h = host.host().borrow();
        let Content::Workbench(wb) = h.content() else {
            panic!("expected workbench");
        };
        assert_eq!(
            wb.shell_nav().pages.current(),
            &purloom_ui::views::PageCrumb::Mixer
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
