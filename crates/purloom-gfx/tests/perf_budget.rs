use std::time::Instant;

use purloom_gfx::{
    Color, Command, CpuSkiaBackend, FrameScene, LayerId, Point, Rect, RetainedLayer, Scene,
};

#[test]
#[ignore = "performance measurement for 1080p overlay-only refresh budget (run with --release -- --ignored --nocapture)"]
fn playhead_and_meters_at_1080p_stay_within_damage_and_frame_budget() {
    let (width, height) = (1920_u32, 1080_u32);
    let mut base = Scene::new(width, height, Color::rgb(232, 229, 222));
    base.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, 1920.0, 52.0),
        radius: 0.0,
        color: Color::rgb(249, 247, 242),
    });

    let mut frame = FrameScene::new(base);
    for track in 0..12 {
        let y = 80.0 + track as f32 * 76.0;
        let bounds = Rect::new(220.0, y, 1680.0, 72.0);
        let mut commands = vec![Command::Rect {
            rect: bounds,
            radius: 4.0,
            color: Color::rgb(252, 251, 248),
        }];
        for clip in 0..6 {
            let cx = 230.0 + clip as f32 * 260.0;
            commands.push(Command::Rect {
                rect: Rect::new(cx, y + 4.0, 220.0, 64.0),
                radius: 4.0,
                color: Color::rgb(68, 139, 203).with_alpha(0.30),
            });
            commands.push(Command::Line {
                from: Point::new(cx + 4.0, y + 36.0),
                to: Point::new(cx + 216.0, y + 36.0),
                width: 1.5,
                color: Color::rgb(68, 139, 203),
            });
        }
        frame.push_layer(RetainedLayer::from_commands(
            LayerId(track as u64 + 1),
            bounds,
            commands,
        ));
    }

    let mut backend = CpuSkiaBackend::new();
    backend.render(&frame).unwrap();

    let mut max_damage_ratio = 0.0_f64;
    let iterations: u32 = 60;
    let start = Instant::now();
    for step in 0..iterations {
        frame.overlay.clear();
        let x = 240.0 + step as f32 * 16.0;
        frame.overlay.push_playhead(Rect::new(x, 80.0, 2.0, 912.0));
        frame.overlay.push_meter_bar(
            Rect::new(1880.0, 100.0, 6.0, 40.0 + (step % 20) as f32),
            Color::rgb(79, 179, 138),
        );
        frame.overlay.push_meter_bar(
            Rect::new(1890.0, 100.0, 6.0, 35.0 + (step % 15) as f32),
            Color::rgb(79, 179, 138),
        );
        let damage = backend.render(&frame).unwrap();
        max_damage_ratio = max_damage_ratio.max(damage.coverage_ratio((width, height)));
    }
    let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(iterations);
    eprintln!(
        "1080p overlay-only: avg={avg_ms:.3} ms/frame, max_damage={:.3}%, stats={:?}",
        max_damage_ratio * 100.0,
        backend.stats()
    );
    assert!(
        max_damage_ratio <= 0.02,
        "damage exceeded 2%: {:.3}%",
        max_damage_ratio * 100.0
    );
    assert_eq!(backend.stats().base_rebuilds, 1);
    assert_eq!(backend.stats().overlay_only_frames, u64::from(iterations));
}
