#![cfg(feature = "wgpu")]

use std::sync::Arc;

use purloom_gfx::{
    Backdrop, Bitmap, Color, Command, FrameScene, GpuContext, GpuRenderer, HighFreqOverlay, Mask,
    PathData, Point, Rect, Scene, StrokeStyle, WgpuPowerPreference,
};

fn try_context() -> Option<Arc<GpuContext>> {
    GpuContext::new(WgpuPowerPreference::HighPerformance)
        .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
        .ok()
        .map(Arc::new)
}

#[test]
fn gpu_renders_sdf_shadows_rounded_clips_atlas_paths_and_blur() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu test: no wgpu adapter available in environment");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut scene = Scene::with_scale(320, 200, 1.0, Color::rgb(0xE8, 0xE5, 0xDE));
    // Procedural backdrop (Tide ocean)
    scene.push(Command::BackdropShader {
        rect: Rect::new(0.0, 0.0, 320.0, 200.0),
        radius: 0.0,
        variant: 3,
        time_sec: 1.25,
        primary: Color::rgb(0xE6, 0xF1, 0xF2),
        secondary: Color::rgb(0xCE, 0xE2, 0xE6),
    });
    // E2 Sheet outer shadow + surface + 1px inner sheen
    let card = Rect::new(24.0, 20.0, 272.0, 160.0);
    scene.push(Command::Shadow {
        rect: card,
        radius: 12.0,
        blur: 16.0,
        spread: -4.0,
        offset: Point::new(0.0, 6.0),
        color: Color::rgba(0x1F, 0x43, 0x50, 0x38),
    });
    scene.push(Command::RoundedRect {
        rect: card,
        radii: [12.0, 12.0, 12.0, 12.0],
        fill: Color::rgb(0xF9, 0xF7, 0xF2),
        border_width: 1.0,
        border_color: Color::rgb(0xDE, 0xDA, 0xD2),
    });
    scene.push(Command::InnerShadow {
        rect: card,
        radius: 12.0,
        blur: 0.0,
        spread: 0.0,
        offset: Point::new(0.0, 1.0),
        color: Color::rgba(0xFF, 0xFF, 0xFF, 0xF2),
    });

    // Rounded clip containing an EQ curve, knob arc, and R8 coverage glyph mask
    scene.push(Command::PushRoundedClip {
        rect: card,
        radius: 12.0,
    });
    let mut eq = PathData::new();
    eq.move_to(Point::new(40.0, 130.0));
    eq.cubic_to(
        Point::new(100.0, 130.0),
        Point::new(150.0, 50.0),
        Point::new(220.0, 150.0),
    );
    scene.push(Command::Path {
        path: Arc::new(eq),
        fill: None,
        stroke: Some(StrokeStyle::new(2.0, Color::rgb(0xA4, 0x4D, 0x37))),
    });
    scene.push(Command::Arc {
        center: Point::new(250.0, 72.0),
        radius: 18.0,
        start: 2.35,
        sweep: 3.6,
        width: 3.0,
        color: Color::rgb(0x2C, 0x6A, 0x82),
    });
    let glyph = Arc::new(Mask::new(12, 12, vec![220u8; 144]).expect("valid mask"));
    scene.push(Command::Mask {
        x: 42,
        y: 36,
        mask: glyph,
        color: Color::rgb(0x1D, 0x20, 0x26),
    });
    let bmp =
        Arc::new(Bitmap::new(4, 4, [0x40, 0x80, 0xC0, 0xFF].repeat(16)).expect("valid bitmap"));
    scene.push(Command::Image {
        rect: Rect::new(70.0, 36.0, 16.0, 16.0),
        image: bmp,
        filter: purloom_gfx::ImageFilter::Bilinear,
    });

    // Dual Kawase Backdrop Blur glass chip inside card
    let glass = Rect::new(110.0, 68.0, 110.0, 64.0);
    scene.push(Command::PushRoundedClip {
        rect: glass,
        radius: 10.0,
    });
    scene.push(Command::PushLayer {
        bounds: glass,
        opacity: 1.0,
        backdrop: Some(Backdrop::Blur { radius: 10.0 }),
    });
    scene.push(Command::Rect {
        rect: glass,
        radius: 10.0,
        color: Color::rgba(0xFC, 0xFB, 0xF8, 0xB8),
    });
    scene.push(Command::PopLayer);
    scene.push(Command::PopClip);
    scene.push(Command::PopClip);

    let mut frame = FrameScene::new(scene);
    let mut overlay = HighFreqOverlay::new();
    overlay.push_playhead(Rect::new(160.0, 20.0, 2.0, 160.0));
    overlay.push_meter_bar(
        Rect::new(280.0, 60.0, 6.0, 80.0),
        Color::rgb(0x55, 0x7A, 0x3A),
    );
    frame.overlay = overlay;

    let (img1, t1) = renderer
        .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("gpu headless render 1");
    assert_eq!((img1.width(), img1.height()), (320, 200));
    assert!(!t1.static_cache_hit);
    assert!(t1.blur_passes >= 3);
    assert!(t1.sdf_instances >= 5);
    assert!(t1.atlas_instances >= 2);
    assert!(t1.path_vertices >= 6);

    // Check glyph pixel is dark ink and playhead pixel is gold
    let glyph_px = img1.pixel(48, 42).expect("glyph pixel");
    assert!(glyph_px[0] < 90 && glyph_px[1] < 90 && glyph_px[2] < 100);
    let playhead_px = img1.pixel(161, 30).expect("playhead pixel");
    assert!(playhead_px[0] > 120 && playhead_px[2] < 80);

    // Second frame with identical static scene & moved playhead MUST hit static GPU cache!
    frame.overlay.clear();
    frame
        .overlay
        .push_playhead(Rect::new(200.0, 20.0, 2.0, 160.0));
    let (img2, t2) = renderer
        .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("gpu headless render 2");
    assert!(
        t2.static_cache_hit,
        "static scene should stay cached on GPU"
    );
    assert_eq!(
        t2.atlas_uploads, 0,
        "atlas should not re-upload cached masks"
    );
    let moved_px = img2.pixel(201, 30).expect("moved playhead pixel");
    assert!(moved_px[0] > 120 && moved_px[2] < 80);
}
