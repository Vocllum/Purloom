use purloom_gfx::{rasterize, Color, Command, Image, Point, RasterError, Rect, RibbonPoint, Scene};

const INK: Color = Color::rgb(20, 22, 26);
const INK_PIXEL: [u8; 4] = [20, 22, 26, 255];
const WHITE: Color = Color::rgb(255, 255, 255);
const WHITE_PIXEL: [u8; 4] = [255; 4];

fn scene(width: u32, height: u32, commands: Vec<Command>) -> Scene {
    let mut scene = Scene::new(width, height, INK);
    for command in commands {
        scene.push(command);
    }
    scene
}

fn ribbon_point(x: f32, y: f32, width: f32) -> RibbonPoint {
    RibbonPoint {
        at: Point::new(x, y),
        width,
    }
}

#[test]
fn the_background_fills_every_pixel() {
    let image = rasterize(&scene(8, 4, vec![])).unwrap();
    assert_eq!((image.width(), image.height()), (8, 4));
    for y in 0..4 {
        for x in 0..8 {
            assert_eq!(image.pixel(x, y), Some(INK_PIXEL));
        }
    }
    assert_eq!(image.pixel(8, 0), None);
    assert_eq!(image.pixel(0, 4), None);
}

#[test]
fn rectangles_cover_their_interior_and_blend_by_alpha() {
    let image = rasterize(&scene(
        10,
        10,
        vec![
            Command::Rect {
                rect: Rect::new(2.0, 2.0, 4.0, 4.0),
                radius: 0.0,
                color: WHITE,
            },
            Command::Rect {
                rect: Rect::new(6.0, 6.0, 4.0, 4.0),
                radius: 0.0,
                color: WHITE.with_alpha(0.5),
            },
        ],
    ))
    .unwrap();
    assert_eq!(image.pixel(2, 2), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(5, 5), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(6, 2), Some(INK_PIXEL));
    assert_eq!(image.pixel(1, 1), Some(INK_PIXEL));
    let [red, green, blue, alpha] = image.pixel(8, 8).unwrap();
    assert_eq!(alpha, 255);
    for (channel, expected) in [(red, 137_u8), (green, 138), (blue, 140)] {
        assert!(channel.abs_diff(expected) <= 2, "{channel} vs {expected}");
    }
}

#[test]
fn half_covered_pixels_are_partially_painted() {
    let image = rasterize(&scene(
        10,
        10,
        vec![Command::Rect {
            rect: Rect::new(2.5, 0.0, 5.0, 10.0),
            radius: 0.0,
            color: WHITE,
        }],
    ))
    .unwrap();
    let [edge, ..] = image.pixel(2, 5).unwrap();
    assert!((120..=155).contains(&edge), "{edge}");
    assert_eq!(image.pixel(4, 5), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(8, 5), Some(INK_PIXEL));
}

#[test]
fn rounded_corners_leave_the_corner_pixels_untouched() {
    let image = rasterize(&scene(
        20,
        20,
        vec![Command::Rect {
            rect: Rect::new(0.0, 0.0, 20.0, 20.0),
            radius: 8.0,
            color: WHITE,
        }],
    ))
    .unwrap();
    for (x, y) in [(0, 0), (19, 0), (0, 19), (19, 19)] {
        assert_eq!(image.pixel(x, y), Some(INK_PIXEL), "({x}, {y})");
    }
    assert_eq!(image.pixel(10, 0), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 10), Some(WHITE_PIXEL));
}

#[test]
fn circles_are_round() {
    let image = rasterize(&scene(
        40,
        40,
        vec![Command::Circle {
            center: Point::new(20.0, 20.0),
            radius: 10.0,
            color: WHITE,
        }],
    ))
    .unwrap();
    assert_eq!(image.pixel(20, 20), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(20, 11), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(26, 26), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(28, 28), Some(INK_PIXEL));
    assert_eq!(image.pixel(20, 8), Some(INK_PIXEL));
}

#[test]
fn lines_paint_along_their_length_only() {
    let image = rasterize(&scene(
        20,
        10,
        vec![Command::Line {
            from: Point::new(2.0, 5.0),
            to: Point::new(18.0, 5.0),
            width: 2.0,
            color: WHITE,
        }],
    ))
    .unwrap();
    assert_eq!(image.pixel(10, 4), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 5), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(10, 7), Some(INK_PIXEL));
    assert_eq!(image.pixel(10, 2), Some(INK_PIXEL));
    assert_ne!(image.pixel(18, 4), Some(INK_PIXEL));
    assert_eq!(image.pixel(19, 5), Some(INK_PIXEL));
}

#[test]
fn ribbons_widen_with_their_points() {
    let image = rasterize(&scene(
        100,
        40,
        vec![Command::Ribbon {
            points: vec![
                ribbon_point(10.0, 20.0, 2.0),
                ribbon_point(90.0, 20.0, 18.0),
            ],
            color: WHITE,
        }],
    ))
    .unwrap();
    assert_eq!(image.pixel(15, 20), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(15, 25), Some(INK_PIXEL));
    assert_eq!(image.pixel(70, 25), Some(WHITE_PIXEL));
    assert_eq!(image.pixel(70, 28), Some(INK_PIXEL));
    assert_eq!(image.pixel(50, 35), Some(INK_PIXEL));
}

#[test]
fn translucent_ribbons_blend_once_where_their_pieces_overlap() {
    let image = rasterize(&scene(
        60,
        40,
        vec![Command::Ribbon {
            points: vec![
                ribbon_point(10.0, 20.0, 12.0),
                ribbon_point(50.0, 20.0, 12.0),
                ribbon_point(10.0, 22.0, 12.0),
            ],
            color: WHITE.with_alpha(0.5),
        }],
    ))
    .unwrap();
    let folded = image.pixel(30, 20).unwrap();
    assert_eq!(image.pixel(30, 14), Some(folded));
    assert_eq!(image.pixel(50, 20), Some(folded));
    assert!(folded[0].abs_diff(137) <= 2, "{folded:?}");
}

#[test]
fn png_output_is_deterministic_and_has_the_scene_size() {
    let encode = || {
        rasterize(&scene(
            33,
            17,
            vec![Command::Circle {
                center: Point::new(16.0, 8.0),
                radius: 6.0,
                color: WHITE,
            }],
        ))
        .unwrap()
        .encode_png()
        .unwrap()
    };
    let png = encode();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 33);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 17);
    assert_eq!(png, encode());
}

#[test]
fn decoding_what_was_encoded_returns_the_same_opaque_pixels() {
    let rect = Command::Rect {
        rect: Rect::new(2.0, 1.0, 5.0, 3.0),
        radius: 0.0,
        color: Color::rgb(200, 40, 90),
    };
    let image = rasterize(&scene(20, 11, vec![rect])).unwrap();
    let decoded = Image::decode_png(&image.encode_png().unwrap()).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (20, 11));
    for (x, y) in (0..11).flat_map(|y| (0..20).map(move |x| (x, y))) {
        assert_eq!(decoded.pixel(x, y), image.pixel(x, y), "({x}, {y})");
    }
}

#[test]
fn empty_scenes_are_rejected() {
    assert!(matches!(
        rasterize(&Scene::new(0, 10, INK)),
        Err(RasterError::Size)
    ));
}

#[test]
fn colors_mix_linearly() {
    let middle = Color::rgb(0, 0, 0).mix(WHITE.with_alpha(0.0), 0.25);
    assert_eq!(
        middle,
        Color {
            r: 0.25,
            g: 0.25,
            b: 0.25,
            a: 0.75
        }
    );
}
