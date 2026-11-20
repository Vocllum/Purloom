use purloom_gfx::{rasterize, Color, Command, Image, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, BORDER_STRONG, GRID_BAR_LINE, GRID_LINE, LOOP_EDGE,
    LOOP_EDGE_OFF, LOOP_FILL, LOOP_FILL_OFF, MISSING_FILL, PLAY_START_MARK, SURFACE_ACTIVE,
    TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TWILL_RIB,
};
use purloom_ui::timeline::{ruler, RulerLevel};
use purloom_ui::views::{ArrangementOutput, ClipLook, ClipView, TrackView, WaveLook};
use purloom_ui::{Align, TextSystem, Ui};

mod arrangement_rig;
use arrangement_rig::*;

const FULL: Option<(f32, f32)> = Some((-1.0, 1.0));

fn clip_rect(output: &ArrangementOutput, id: u64) -> Rect {
    output.clips.iter().find(|c| c.0 == id).unwrap().1
}

fn name_strip(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, 16.0)
}

fn lit(scene: &Scene, area: Rect, color: Color) -> Vec<Rect> {
    let found = rects(scene, color).into_iter();
    found.filter(|rect| rect.intersect(area) == *rect).collect()
}

fn edges(rect: Rect, width: f32) -> [Rect; 4] {
    [
        Rect::new(rect.x, rect.y, rect.width, width),
        Rect::new(rect.x, rect.bottom() - width, rect.width, width),
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.right() - width, rect.y, width, rect.height),
    ]
}

fn waves(first: i32, values: Vec<Option<(f32, f32)>>) -> ClipView {
    ClipView {
        wave: WaveLook::Columns { first, values },
        ..clip(1, 0, 100, 400)
    }
}

fn picture() -> Harness {
    let mut data = view(2, Vec::new());
    data.viewport.scale = 0.05;
    Harness::new(data)
}

#[test]
fn a_clip_has_a_border_a_selected_clip_an_outline_and_a_missing_clip_its_own_look() {
    let wave = PALETTE[0].mix(TEXT_PRIMARY, 0.45);
    let columns = waves(50, vec![Some((-0.5, 0.5)); 900]).wave;
    let mut clips = vec![
        clip(1, 0, 50, 300),
        clip(2, 0, 350, 600),
        clip(3, 0, 650, 900),
    ];
    (clips[1].selected, clips[2].look) = (true, ClipLook::Missing);
    clips
        .iter_mut()
        .for_each(|clip| clip.wave = columns.clone());
    let (output, scene) = Harness::new(view(1, clips)).draw(&[]);
    let [normal, chosen, missing] = [1, 2, 3].map(|id| clip_rect(&output, id));
    assert_eq!(lit(&scene, normal, PALETTE[0]), edges(normal, 1.0));
    assert!(!lit(&scene, normal, wave).is_empty());
    assert_eq!(rects(&scene, ACCENT_SELECTION), edges(chosen, 2.0));
    assert!(lit(&scene, chosen, PALETTE[0]).is_empty());
    assert_eq!(rects(&scene, MISSING_FILL), vec![missing]);
    assert_eq!(lit(&scene, missing, TEXT_DISABLED), edges(missing, 1.0));
    assert!(lit(&scene, missing, wave).is_empty());
    let twin = ClipView {
        name: "Clip 3 (missing)".to_owned(),
        ..clip(3, 0, 650, 900)
    };
    let plain = Harness::new(view(1, vec![twin])).draw(&[]).1;
    let words = glyphs_in(&scene, name_strip(missing));
    assert!(!words.is_empty() && words == glyphs_in(&plain, name_strip(missing)));
}

#[test]
fn an_empty_project_shows_the_hint_and_nothing_else_in_the_rows() {
    let mut data = view(0, vec![clip(1, 0, 0, 100)]);
    (data.playhead, data.loop_range, data.grid_step) = (Some(50), Some((10, 90)), 240);
    let (output, scene) = Harness::new(data).draw(&[]);
    let rows = output.layout.rows;
    assert!(output.headers.is_empty() && output.clips.is_empty());
    let extra = scene.commands().iter().filter(|command| match command {
        Command::Rect { rect, .. } => {
            let shared = rect.intersect(rows);
            shared.width > 0.0 && shared.height > 0.0 && *rect != rows
        }
        Command::Line { .. } | Command::PushClip(_) => true,
        _ => false,
    });
    assert_eq!(extra.count(), 0);
    let tiles: Vec<&Command> = scene
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::Tile { .. }))
        .collect();
    assert!(
        matches!(tiles[..], [Command::Tile { rect, color, .. }] if *rect == rows && *color == TWILL_RIB)
    );
    let mut reference = Ui::new(TextSystem::bundled());
    reference.begin_frame(1280, 720, 0.0, &[]);
    let hint = "Drop audio files here or choose File > Import audio";
    reference.label(rows, hint, TEXT_13, TEXT_MUTED, Align::Center);
    let expected = glyphs_in(&reference.end_frame(), rows);
    assert!(!expected.is_empty() && glyphs_in(&scene, rows) == expected);
}

#[test]
fn waveform_columns_are_clipped_merged_and_sanitised_and_loading_is_a_pale_baseline() {
    let wave = PALETTE[0].mix(TEXT_PRIMARY, 0.45);
    let drawn = |left: f64, clip: ClipView| {
        let mut harness = Harness::new(view(1, vec![clip]));
        harness.view.viewport.left = left;
        rects(&harness.draw(&[]).1, wave)
    };
    let column =
        |x: f32, top: f32, width: f32, height: f32| Rect::new(ROWS_X + x, top, width, height);
    let inner = drawn(0.0, waves(50, vec![FULL; 600]));
    let cut = drawn(250.0, waves(-200, vec![FULL; 600]));
    assert_eq!(inner, [column(101.0, 57.0, 298.0, 49.0)]);
    assert_eq!(cut, [column(0.0, 57.0, 149.0, 49.0)]);
    let (a, b) = (Some((-0.5, 0.25)), Some((0.0, 0.0)));
    let found = drawn(0.0, waves(110, vec![a, a, b, b, b, a, None, a, FULL]));
    let merged = [
        column(110.0, 75.0, 2.0, 19.0),
        column(112.0, 82.0, 3.0, 1.0),
        column(115.0, 75.0, 1.0, 19.0),
        column(117.0, 75.0, 1.0, 19.0),
        column(118.0, 57.0, 1.0, 49.0),
    ];
    assert_eq!(found, merged);
    let long = drawn(0.0, waves(0, vec![Some((-0.1, 0.9)); 1_000_000]));
    assert_eq!(long.len(), 1);
    let wild = vec![
        Some((-1.0e30, 1.0e30)),
        Some((f32::NAN, f32::NAN)),
        Some((1.0, -1.0)),
    ];
    let tame = vec![FULL, Some((0.0, 0.0)), FULL];
    assert_eq!(drawn(0.0, waves(101, wild)), drawn(0.0, waves(101, tame)));
    let loading = ClipView {
        wave: WaveLook::Loading,
        ..clip(1, 0, 100, 400)
    };
    let scene = Harness::new(view(1, vec![loading])).draw(&[]).1;
    let pale = rects(&scene, wave.with_alpha(0.5));
    assert_eq!(pale, vec![column(101.0, 82.0, 298.0, 1.0)]);
    assert!(rects(&scene, wave).is_empty() && drawn(0.0, clip(1, 0, 100, 400)).is_empty());
}

fn header(change: impl Fn(&mut TrackView)) -> (Scene, Rect) {
    let mut data = view(1, Vec::new());
    change(&mut data.tracks[0]);
    let (output, scene) = Harness::new(data).draw(&[]);
    (scene, output.headers[0].1)
}

#[test]
fn a_track_header_shows_its_colour_name_selection_mute_solo_and_gain() {
    let (plain, row) = header(|_| {});
    let bar = Rect::new(row.x, row.y, 4.0, 71.0);
    assert!(rects(&plain, PALETTE[0]).contains(&bar));
    assert!(!rects(&plain, SURFACE_ACTIVE).contains(&row));
    assert!(rects(&header(|t| t.selected = true).0, SURFACE_ACTIVE).contains(&row));
    let name = Rect::new(row.x + 8.0, row.y, 100.0, 36.0);
    assert!(!glyphs_in(&plain, name).is_empty());
    assert!(glyphs_in(&header(|t| t.name.clear()).0, name).is_empty());
    let lamp = |change: fn(&mut TrackView)| {
        let scene = header(change).0;
        rects(&scene, ACCENT_SELECTION).first().map(|r| r.x)
    };
    let (mute, solo) = (lamp(|t| t.mute = true), lamp(|t| t.solo = true));
    assert!(rects(&plain, ACCENT_SELECTION).is_empty() && mute < solo && mute.is_some());
    let gain = |value: f32| {
        let fills = rects(&header(|t| t.gain = value).0, PALETTE[0]);
        let lower = fills.into_iter().filter(|fill| fill.y > row.y + 30.0);
        lower.min_by(|p, q| p.x.total_cmp(&q.x)).unwrap().width
    };
    let [none, one, two, four] = [0.0, 1.0, 2.0, 4.0].map(gain);
    assert!(
        none == 0.0
            && four > 20.0
            && (one * 4.0 - four).abs() < 0.01
            && (two * 2.0 - four).abs() < 0.01
    );
}

fn render(clips: Vec<ClipView>, lines: f32) -> (Image, Rect) {
    let mut harness = Harness::new(view(12, clips));
    harness.view.viewport.left = 150.0;
    let rows = harness.frame(&[]).layout.rows;
    (
        rasterize(&harness.draw(&[scroll(rows, lines)]).1).unwrap(),
        rows,
    )
}

fn differs(a: &Image, b: &Image, region: impl Fn(f32, f32) -> bool) -> bool {
    let at = |x, y| (a.pixel(x, y), b.pixel(x, y));
    (0..720).any(|y| (0..1280).any(|x| region(x as f32, y as f32) && at(x, y).0 != at(x, y).1))
}

#[test]
fn clips_names_waves_hatches_and_headers_never_paint_outside_the_rows() {
    let clips: Vec<ClipView> = (0..24_u64)
        .map(|id| ClipView {
            id,
            track: (id / 2) as usize,
            start: 100 + 200 * (id as i64 % 2),
            end: 4000 + 1000 * (id as i64 % 2),
            selected: id % 3 == 0,
            ..waves(-400, vec![FULL; 3000])
        })
        .collect();
    let (unscrolled, _) = render(Vec::new(), 0.0);
    for lines in [-0.75, -1.5] {
        let (with, rows) = render(clips.clone(), lines);
        let (without, _) = render(Vec::new(), lines);
        assert!(!differs(&with, &without, |x, y| !rows.contains(at(x, y))));
        assert!(differs(&with, &without, |x, y| rows.contains(at(x, y))));
        let beside = |x: f32, y: f32| x < rows.x && !rows.contains(at(rows.x, y));
        assert!(!differs(&without, &unscrolled, beside));
    }
}

#[test]
fn grid_lines_and_ruler_ticks_follow_the_marks_by_level_and_the_markers_sit_on_their_ticks() {
    let mut data = view(1, Vec::new());
    data.viewport.scale = 0.2;
    (data.playhead, data.play_start) = (Some(1000), 2000);
    let marks = ruler(data.viewport, 1048.0, &data.meters);
    let scene = Harness::new(data.clone()).draw(&[]).1;
    let column = |tick: i64| ROWS_X + data.viewport.tick_to_px(tick as f64).round();
    let line = |tick: i64| Rect::new(column(tick), 38.0, 1.0, 670.0);
    let tick = |tick: i64, height: f32| Rect::new(column(tick), 28.0 - height, 1.0, height);
    assert_eq!(rects(&scene, GRID_BAR_LINE), [line(0), line(3840)]);
    assert_eq!(
        rects(&scene, TEXT_DISABLED),
        [tick(0, 28.0), tick(3840, 28.0)]
    );
    let others = marks.iter().filter(|mark| mark.level != RulerLevel::Bar);
    let lines: Vec<Rect> = others.clone().map(|mark| line(mark.tick)).collect();
    assert_eq!(rects(&scene, GRID_LINE), lines);
    let height = |level| if level == RulerLevel::Beat { 14.0 } else { 9.0 };
    let strong: Vec<Rect> = others.map(|m| tick(m.tick, height(m.level))).collect();
    let found = rects(&scene, BORDER_STRONG)
        .into_iter()
        .filter(|rect| rect.y < 28.0);
    assert_eq!(found.collect::<Vec<_>>(), strong);
    assert!(strong.iter().any(|rect| rect.height == 9.0));
    for mark in marks
        .iter()
        .filter(|mark| mark.label.is_some() && mark.tick < 4000)
    {
        let label = Rect::new(column(mark.tick) + 3.0, 0.0, 14.0, 28.0);
        assert!(
            glyphs_in(&scene, label)
                .iter()
                .any(|g| g.3 == TEXT_SECONDARY),
            "{mark:?}"
        );
    }
    let head = Rect::new(ROWS_X + 200.0, 0.0, 1.0, 708.0);
    assert_eq!(rects(&scene, ACCENT_PLAYHEAD), vec![head]);
    let start = Rect::new(ROWS_X + 400.0, 28.0, 1.0, 680.0);
    assert_eq!(rects(&scene, PLAY_START_MARK), vec![start]);
    let glyph = Rect::new(ROWS_X + 392.0, 12.0, 16.0, 16.0);
    assert!(glyphs_in(&scene, glyph)
        .iter()
        .any(|g| g.3 == PLAY_START_MARK));
    (data.grid_step, data.viewport.left) = (61, 244.0);
    let scene = Harness::new(data).draw(&[]).1;
    let lines = [GRID_LINE, GRID_BAR_LINE].map(|color| rects(&scene, color));
    let mut xs: Vec<f32> = lines.iter().flatten().map(|rect| rect.x).collect();
    xs.sort_by(f32::total_cmp);
    assert!(xs[0] == ROWS_X && xs.windows(2).all(|pair| pair[1] - pair[0] >= 2.0));
}

#[test]
fn the_loop_bar_is_cut_to_the_timeline_and_a_marker_outside_the_timeline_is_not_drawn() {
    let mut harness = picture();
    let loop_bar = Rect::new(0.0, 28.0, 1280.0, 10.0);
    let strip = |from: f32, width: f32| Rect::new(ROWS_X + from, 28.0, width, 10.0);
    let (whole, both) = (
        vec![strip(50.0, 100.0)],
        vec![strip(50.0, 1.0), strip(149.0, 1.0)],
    );
    let cases = [
        ((1000, 3000), true, whole.clone(), both.clone()),
        ((3000, 1000), true, whole.clone(), both.clone()),
        ((1000, 3000), false, whole, both),
        (
            (-5000, 2000),
            false,
            vec![strip(0.0, 100.0)],
            vec![strip(99.0, 1.0)],
        ),
        ((1000, 1000), false, vec![], vec![]),
        (
            (1000, 1_000_000),
            false,
            vec![strip(50.0, 998.0)],
            vec![strip(50.0, 1.0)],
        ),
    ];
    for (range, enabled, fill, edge) in cases {
        (harness.view.loop_range, harness.view.loop_enabled) = (Some(range), enabled);
        let scene = harness.draw(&[]).1;
        let colors = if enabled {
            (LOOP_FILL, LOOP_EDGE)
        } else {
            (LOOP_FILL_OFF, LOOP_EDGE_OFF)
        };
        assert_eq!(rects(&scene, colors.0), fill, "{range:?}");
        assert_eq!(lit(&scene, loop_bar, colors.1), edge, "{range:?}");
    }
    (harness.view.playhead, harness.view.play_start) = (Some(1_000_000), -100);
    let scene = harness.draw(&[]).1;
    assert!(rects(&scene, ACCENT_PLAYHEAD).is_empty() && rects(&scene, PLAY_START_MARK).is_empty());
}
