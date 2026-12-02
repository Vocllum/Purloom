use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use purloom_gfx::{rasterize, Color, Command, Image, Mask, Point, Rect, Scene};

const BLACK: Color = Color::rgb(0, 0, 0);
const BLACK_PIXEL: [u8; 4] = [0, 0, 0, 255];
const WHITE: Color = Color::rgb(255, 255, 255);
const WHITE_PIXEL: [u8; 4] = [255; 4];

fn render(width: u32, height: u32, commands: Vec<Command>) -> Image {
    let mut scene = Scene::new(width, height, BLACK);
    for command in commands {
        scene.push(command);
    }
    rasterize(&scene).unwrap()
}

fn full(rect: Rect) -> Command {
    Command::Rect {
        rect,
        radius: 0.0,
        color: WHITE,
    }
}

fn red(image: &Image, x: u32, y: u32) -> u8 {
    image.pixel(x, y).unwrap()[0]
}

#[test]
fn rect_geometry_is_half_open_and_intersects_to_the_overlap() {
    let rect = Rect::new(2.0, 3.0, 4.0, 5.0);
    assert_eq!((rect.right(), rect.bottom()), (6.0, 8.0));
    assert_eq!(rect.center(), Point::new(4.0, 5.5));
    assert!(rect.contains(Point::new(2.0, 3.0)));
    assert!(rect.contains(Point::new(5.9, 7.9)));
    assert!(!rect.contains(Point::new(6.0, 5.0)));
    assert!(!rect.contains(Point::new(4.0, 8.0)));
    assert!(!rect.contains(Point::new(1.9, 5.0)));
    assert_eq!(
        rect.intersect(Rect::new(4.0, 0.0, 10.0, 4.0)),
        Rect::new(4.0, 3.0, 2.0, 1.0)
    );
    let apart = rect.intersect(Rect::new(10.0, 10.0, 2.0, 2.0));
    assert_eq!((apart.width, apart.height), (0.0, 0.0));
}

#[test]
fn masks_require_one_byte_per_pixel() {
    assert!(Mask::new(2, 2, vec![0; 4]).is_some());
    assert!(Mask::new(2, 2, vec![0; 3]).is_none());
    assert!(Mask::new(0, 2, vec![]).is_none());
    let mask = Mask::new(3, 1, vec![1, 2, 3]).unwrap();
    assert_eq!(
        (mask.width(), mask.height(), mask.coverage()),
        (3, 1, &[1, 2, 3][..])
    );
}

#[test]
fn outlines_draw_inside_the_rect_and_leave_the_interior() {
    let image = render(
        20,
        20,
        vec![Command::Outline {
            rect: Rect::new(4.0, 4.0, 12.0, 12.0),
            radius: 0.0,
            width: 2.0,
            color: WHITE,
        }],
    );
    assert_eq!(image.pixel(4, 10), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(5, 10), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(6, 10), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(15, 10), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(16, 10), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(3, 10), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(10, 4), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 10), Some(BLACK_PIXEL));
}

#[test]
fn outlines_wider_than_the_rect_fill_it() {
    let image = render(
        10,
        10,
        vec![Command::Outline {
            rect: Rect::new(2.0, 2.0, 4.0, 4.0),
            radius: 0.0,
            width: 8.0,
            color: WHITE,
        }],
    );
    assert_eq!(image.pixel(3, 3), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(4, 4), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(6, 6), Some(BLACK_PIXEL));
}

#[test]
fn arcs_turn_clockwise_on_screen_with_butt_caps() {
    let image = render(
        100,
        100,
        vec![Command::Arc {
            center: Point::new(50.0, 50.0),
            radius: 20.0,
            start: 0.0,
            sweep: FRAC_PI_2,
            width: 4.0,
            color: WHITE,
        }],
    );
    let diagonal = 50 + (20.0 * std::f32::consts::FRAC_1_SQRT_2) as u32;
    assert_eq!(image.pixel(diagonal, diagonal), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(70, 52), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(52, 70), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(70, 47), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(47, 70), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(30, 50), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(50, 30), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(diagonal, 100 - diagonal), Some(BLACK_PIXEL));
}

#[test]
fn negative_sweeps_turn_counterclockwise_and_full_turns_close() {
    let counter = render(
        100,
        100,
        vec![Command::Arc {
            center: Point::new(50.0, 50.0),
            radius: 20.0,
            start: 0.0,
            sweep: -FRAC_PI_2,
            width: 4.0,
            color: WHITE,
        }],
    );
    assert_eq!(counter.pixel(50, 30), Some(WHITE_PIXEL));
    assert_eq!(counter.pixel(50, 70), Some(BLACK_PIXEL));
    let ring = render(
        100,
        100,
        vec![Command::Arc {
            center: Point::new(50.0, 50.0),
            radius: 20.0,
            start: 0.0,
            sweep: 4.0 * PI,
            width: 4.0,
            color: WHITE,
        }],
    );
    for (x, y) in [(70, 50), (50, 70), (30, 50), (50, 30)] {
        assert_eq!(ring.pixel(x, y), Some(WHITE_PIXEL), "({x}, {y})");
    }
    assert_eq!(ring.pixel(50, 50), Some(BLACK_PIXEL));
}

#[test]
fn gradients_run_from_top_to_bottom() {
    let image = render(
        4,
        101,
        vec![Command::Gradient {
            rect: Rect::new(0.0, 0.0, 4.0, 101.0),
            radius: 0.0,
            top: WHITE,
            bottom: BLACK,
        }],
    );
    assert!(red(&image, 2, 0) >= 250);
    assert!(red(&image, 2, 100) <= 5);
    assert!((120..=135).contains(&red(&image, 2, 50)));
    assert!(red(&image, 2, 25) > red(&image, 2, 75));
}

#[test]
fn masks_tint_coverage_and_clip_at_the_image_edge() {
    let mask = Arc::new(Mask::new(2, 2, vec![255, 0, 128, 255]).unwrap());
    let image = render(
        6,
        6,
        vec![
            Command::Mask {
                x: 2,
                y: 3,
                mask: mask.clone(),
                color: WHITE,
            },
            Command::Mask {
                x: -1,
                y: -1,
                mask: mask.clone(),
                color: WHITE,
            },
            Command::Mask {
                x: 5,
                y: 5,
                mask,
                color: WHITE.with_alpha(0.5),
            },
        ],
    );
    assert_eq!(image.pixel(2, 3), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(3, 3), Some(BLACK_PIXEL));
    // Luminance-adaptive stem darkening lifts white (luma=1.0, gamma=0.92) 0.502^0.92 ~= 0.531 (~135).
    assert!((133..=137).contains(&red(&image, 2, 4)));
    assert_eq!(image.pixel(3, 4), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(0, 0), Some(WHITE_PIXEL));
    assert!((126..=130).contains(&red(&image, 5, 5)));
}

#[test]
fn clips_intersect_when_nested_and_end_when_popped() {
    let image = render(
        20,
        20,
        vec![
            Command::PushClip(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Command::PushClip(Rect::new(5.0, 5.0, 10.0, 10.0)),
            full(Rect::new(0.0, 0.0, 20.0, 10.0)),
            Command::PopClip,
            full(Rect::new(0.0, 0.0, 20.0, 3.0)),
            Command::PopClip,
            Command::PopClip,
            full(Rect::new(0.0, 18.0, 20.0, 2.0)),
        ],
    );
    assert_eq!(image.pixel(7, 7), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(3, 7), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(12, 7), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(3, 1), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(12, 1), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(15, 19), Some(WHITE_PIXEL));
}

#[test]
fn clips_apply_to_masks_and_disjoint_clips_hide_everything() {
    let mask = Arc::new(Mask::new(4, 1, vec![255; 4]).unwrap());
    let image = render(
        8,
        8,
        vec![
            Command::PushClip(Rect::new(0.0, 0.0, 2.0, 8.0)),
            Command::Mask {
                x: 0,
                y: 0,
                mask,
                color: WHITE,
            },
            Command::PushClip(Rect::new(4.0, 4.0, 2.0, 2.0)),
            full(Rect::new(0.0, 0.0, 8.0, 8.0)),
        ],
    );
    assert_eq!(image.pixel(1, 0), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(2, 0), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(1, 4), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(4, 4), Some(BLACK_PIXEL));
}

#[test]
fn scaled_scenes_multiply_logical_coordinates_but_not_masks() {
    let mut scene = Scene::with_scale(24, 24, 2.0, BLACK);
    assert_eq!(scene.scale(), 2.0);
    scene.push(full(Rect::new(2.0, 2.0, 4.0, 4.0)));
    scene.push(Command::Line {
        from: Point::new(1.0, 9.5),
        to: Point::new(11.0, 9.5),
        width: 1.0,
        color: WHITE,
    });
    scene.push(Command::Mask {
        x: 20,
        y: 2,
        mask: Arc::new(Mask::new(1, 1, vec![255]).unwrap()),
        color: WHITE,
    });
    scene.push(Command::PushClip(Rect::new(0.0, 10.5, 12.0, 1.0)));
    scene.push(full(Rect::new(0.0, 0.0, 12.0, 12.0)));
    let image = rasterize(&scene).unwrap();
    assert_eq!((image.width(), image.height()), (24, 24));
    assert_eq!(image.pixel(4, 4), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(11, 11), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(12, 12), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(3, 3), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(10, 18), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 19), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 17), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(20, 2), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(21, 3), Some(BLACK_PIXEL));
    assert_eq!(image.pixel(10, 21), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 23), Some(BLACK_PIXEL));
}

#[test]
fn invalid_scales_fall_back_to_one() {
    for scale in [0.0, -2.0, f32::NAN, f32::INFINITY] {
        assert_eq!(Scene::with_scale(4, 4, scale, BLACK).scale(), 1.0);
    }
    assert_eq!(Scene::new(4, 4, BLACK).scale(), 1.0);
}

#[test]
fn xrgb_words_match_pixels_row_by_row() {
    let image = render(
        3,
        2,
        vec![Command::Rect {
            rect: Rect::new(1.0, 1.0, 1.0, 1.0),
            radius: 0.0,
            color: Color::rgb(0x12, 0x34, 0x56),
        }],
    );
    let mut words = vec![0xFFFF_FFFF; 6];
    image.write_xrgb(&mut words);
    assert_eq!(words, vec![0, 0, 0, 0, 0x0012_3456, 0]);
}

#[test]
fn a_polygon_fills_its_interior_and_a_degenerate_one_draws_nothing() {
    let triangle = vec![
        Point::new(2.0, 2.0),
        Point::new(18.0, 2.0),
        Point::new(2.0, 18.0),
    ];
    let image = render(
        20,
        20,
        vec![Command::Polygon {
            points: triangle,
            color: WHITE,
        }],
    );
    assert_eq!(red(&image, 5, 5), 255);
    assert_eq!(red(&image, 16, 16), 0);
    assert_eq!(red(&image, 1, 1), 0);
    let degenerate = |points: Vec<Point>| {
        let command = Command::Polygon {
            points,
            color: WHITE,
        };
        render(8, 8, vec![command])
    };
    let line = vec![Point::new(1.0, 1.0), Point::new(6.0, 6.0)];
    let nan = vec![
        Point::new(1.0, 1.0),
        Point::new(f32::NAN, 6.0),
        Point::new(6.0, 1.0),
    ];
    for points in [Vec::new(), line, nan] {
        let image = degenerate(points);
        assert!((0..8).all(|y| (0..8).all(|x| image.pixel(x, y) == Some(BLACK_PIXEL))));
    }
}

#[test]
fn a_tile_repeats_its_mask_from_the_corner_of_the_rect_in_device_pixels() {
    let mask = Arc::new(Mask::new(2, 2, vec![255, 0, 0, 255]).unwrap());
    let tile = |scale: f32| {
        let mut scene = Scene::with_scale(24, 24, scale, BLACK);
        scene.push(Command::Tile {
            rect: Rect::new(2.0, 2.0, 8.0, 6.0),
            mask: mask.clone(),
            color: WHITE,
        });
        rasterize(&scene).unwrap()
    };
    let flat = tile(1.0);
    for (x, y, lit) in [
        (2, 2, true),
        (3, 2, false),
        (3, 3, true),
        (4, 2, true),
        (9, 7, true),
        (10, 2, false),
        (1, 2, false),
        (2, 8, false),
    ] {
        let expected = if lit { 255 } else { 0 };
        assert_eq!(red(&flat, x, y), expected, "{x} {y}");
    }
    let doubled = tile(2.0);
    for (x, y, lit) in [(4, 4, true), (5, 4, false), (6, 4, true), (5, 5, true)] {
        let expected = if lit { 255 } else { 0 };
        assert_eq!(red(&doubled, x, y), expected, "{x} {y}");
    }
    let mut empty = Scene::new(8, 8, BLACK);
    empty.push(Command::Tile {
        rect: Rect::new(2.0, 2.0, 0.0, 3.0),
        mask,
        color: WHITE,
    });
    assert_eq!(red(&rasterize(&empty).unwrap(), 2, 2), 0);
}
