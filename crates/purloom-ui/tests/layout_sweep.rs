use std::collections::BTreeSet;

use purloom_gfx::{rasterize, Command, Rect, Scene};
use purloom_ui::layout::{
    column, inset, row, split_bottom, split_left, split_right, split_top, Size,
};
use purloom_ui::views::ChainOutput;
use purloom_ui::{TextSystem, Ui};

mod common;
use common::SplitMix64;

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const BIG: f32 = f32::MAX;
const ORIGINS: [f32; 5] = [0.0, 10.5, -300.0, NAN, -INF];
const WILD: [f32; 16] = [
    0.0, -0.0, 0.5, 1.0, 143.0, 144.0, 4096.0, -1.0, -143.5, 1.0e13, BIG, -BIG, 1.0e-38, NAN, INF,
    -INF,
];
const AMOUNTS: [f32; 8] = [0.0, 1.0, 143.0, -1.0, BIG, NAN, INF, -INF];
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
const MAX_HEIGHT: u32 = 300;
const MAX_WIDTH: u32 = 4096;
const NEAR_WIDTHS: u32 = 64;
const EDGES: [u32; 48] = [
    0, 1, 2, 3, 5, 8, 11, 12, 13, 23, 24, 25, 31, 32, 33, 35, 36, 37, 59, 60, 61, 71, 72, 73, 111,
    112, 113, 131, 132, 133, 135, 136, 137, 143, 144, 145, 147, 148, 149, 160, 231, 232, 233, 300,
    379, 380, 381, 400,
];
const LISTS: [&[Size]; 4] = [
    &[Size::Fixed(232.0), Size::Fixed(160.0), Size::Fixed(160.0)],
    &[Size::Fill(1.0), Size::Fill(3.0)],
    &[Size::Fixed(36.0), Size::Fill(1.0), Size::Fixed(72.0)],
    &[],
];
const PAINT_LIMIT: u64 = 250_000;

trait Draws {
    fn sane(&mut self, limit: f32) -> f32;
    fn any(&mut self, limit: f32) -> f32;
    fn sizes(&mut self, sane_only: bool) -> Vec<Size>;
}

impl Draws for SplitMix64 {
    fn sane(&mut self, limit: f32) -> f32 {
        let value = (self.word() >> 40) as f32 / 16_777_216.0 * limit;
        if self.word() & 1 == 0 {
            value
        } else {
            (value * 8.0).round() / 8.0
        }
    }

    fn any(&mut self, limit: f32) -> f32 {
        match self.below(3) {
            0 => WILD[self.below(WILD.len())],
            _ => self.sane(limit),
        }
    }

    fn sizes(&mut self, sane_only: bool) -> Vec<Size> {
        (0..self.below(9))
            .map(|_| {
                let amount = if sane_only {
                    self.sane(120.0)
                } else {
                    self.any(120.0)
                };
                if self.below(2) == 0 {
                    Size::Fixed(amount)
                } else {
                    Size::Fill(amount)
                }
            })
            .collect()
    }
}

mod legacy {
    use purloom_gfx::Rect;
    use purloom_ui::layout::Size;

    pub fn inset(rect: Rect, horizontal: f32, vertical: f32) -> Rect {
        let width = (rect.width - 2.0 * horizontal).max(0.0);
        let height = (rect.height - 2.0 * vertical).max(0.0);
        Rect::new(
            rect.x + (rect.width - width) / 2.0,
            rect.y + (rect.height - height) / 2.0,
            width,
            height,
        )
    }

    pub fn split_left(rect: Rect, width: f32) -> (Rect, Rect) {
        let width = width.clamp(0.0, rect.width);
        (
            Rect::new(rect.x, rect.y, width, rect.height),
            Rect::new(rect.x + width, rect.y, rect.width - width, rect.height),
        )
    }

    pub fn split_right(rect: Rect, width: f32) -> (Rect, Rect) {
        let (rest, right) = split_left(rect, rect.width - width.clamp(0.0, rect.width));
        (right, rest)
    }

    pub fn split_top(rect: Rect, height: f32) -> (Rect, Rect) {
        let height = height.clamp(0.0, rect.height);
        (
            Rect::new(rect.x, rect.y, rect.width, height),
            Rect::new(rect.x, rect.y + height, rect.width, rect.height - height),
        )
    }

    pub fn split_bottom(rect: Rect, height: f32) -> (Rect, Rect) {
        let (rest, bottom) = split_top(rect, rect.height - height.clamp(0.0, rect.height));
        (bottom, rest)
    }

    pub fn row(rect: Rect, sizes: &[Size], gap: f32) -> Vec<Rect> {
        distribute(rect.x, rect.width, sizes, gap)
            .into_iter()
            .map(|(x, width)| Rect::new(x, rect.y, width, rect.height))
            .collect()
    }

    pub fn column(rect: Rect, sizes: &[Size], gap: f32) -> Vec<Rect> {
        distribute(rect.y, rect.height, sizes, gap)
            .into_iter()
            .map(|(y, height)| Rect::new(rect.x, y, rect.width, height))
            .collect()
    }

    fn distribute(start: f32, length: f32, sizes: &[Size], gap: f32) -> Vec<(f32, f32)> {
        let gaps = gap * sizes.len().saturating_sub(1) as f32;
        let (fixed, weights) = sizes
            .iter()
            .fold((0.0, 0.0), |(fixed, weights), size| match size {
                Size::Fixed(value) => (fixed + value.max(0.0), weights),
                Size::Fill(weight) => (fixed, weights + weight.max(0.0)),
            });
        let free = (length - gaps - fixed).max(0.0);
        let mut cursor = start;
        sizes
            .iter()
            .map(|size| {
                let extent = match *size {
                    Size::Fixed(value) => value.max(0.0),
                    Size::Fill(weight) if weights > 0.0 => free * weight.max(0.0) / weights,
                    Size::Fill(_) => 0.0,
                };
                let (from, to) = (cursor.round(), (cursor + extent).round());
                cursor += extent + gap;
                (from, to - from)
            })
            .collect()
    }
}

fn clean(value: f32, low: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(low, 1.0e12)
    }
}

fn limited(rect: Rect) -> Rect {
    let (x, y) = (clean(rect.x, -1.0e12), clean(rect.y, -1.0e12));
    Rect::new(x, y, clean(rect.width, 0.0), clean(rect.height, 0.0))
}

fn along(rect: Rect, horizontal: bool) -> [f32; 4] {
    if horizontal {
        [rect.x, rect.width, rect.y, rect.height]
    } else {
        [rect.y, rect.height, rect.x, rect.width]
    }
}

fn finite(rect: Rect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .iter()
        .all(|part| part.is_finite())
}

fn sound(rect: Rect) -> bool {
    finite(rect) && rect.width >= 0.0 && rect.height >= 0.0
}

fn tolerance(bounds: Rect) -> f32 {
    8.0 * f32::EPSILON * (bounds.x.abs() + bounds.y.abs() + bounds.width + bounds.height)
}

fn inside(inner: Rect, outer: Rect) -> bool {
    let slack = tolerance(outer);
    inner.x >= outer.x - slack
        && inner.y >= outer.y - slack
        && inner.right() <= outer.right() + slack
        && inner.bottom() <= outer.bottom() + slack
}

fn hostile_rects() -> impl Iterator<Item = Rect> {
    ORIGINS.into_iter().flat_map(|x| {
        ORIGINS.into_iter().flat_map(move |y| {
            WILD.into_iter()
                .flat_map(move |w| WILD.into_iter().map(move |h| Rect::new(x, y, w, h)))
        })
    })
}

fn check_splits(rect: Rect, amount: f32) {
    let bounds = limited(rect);
    let cases = [
        (split_left(rect, amount), true, true),
        (split_right(rect, amount), true, false),
        (split_top(rect, amount), false, true),
        (split_bottom(rect, amount), false, false),
    ];
    for ((piece, rest), horizontal, leading) in cases {
        let context = || format!("{rect:?} amount {amount} horizontal {horizontal}");
        let (first, second) = if leading {
            (piece, rest)
        } else {
            (rest, piece)
        };
        assert!(sound(first) && sound(second), "{}", context());
        assert!(
            inside(first, bounds) && inside(second, bounds),
            "{}",
            context()
        );
        let (a, b, whole) = (
            along(first, horizontal),
            along(second, horizontal),
            along(bounds, horizontal),
        );
        assert!(a[0] + a[1] == b[0], "{}: the parts must meet", context());
        assert!(
            a[2..] == whole[2..] && b[2..] == whole[2..],
            "{}",
            context()
        );
        let taken = along(piece, horizontal)[1];
        let wanted = amount.max(0.0).min(whole[1]);
        assert!((taken - wanted).abs() <= tolerance(bounds), "{}", context());
    }
}

fn check_inset(rect: Rect, horizontal: f32, vertical: f32) {
    let inner = inset(rect, horizontal, vertical);
    let shrinks = [horizontal, vertical]
        .iter()
        .all(|amount| amount.is_nan() || *amount >= 0.0);
    assert!(
        sound(inner) && (!shrinks || inside(inner, limited(rect))),
        "{rect:?} inset {horizontal} {vertical}: {inner:?}"
    );
}

fn check_cells(rect: Rect, sizes: &[Size], gap: f32) {
    let bounds = limited(rect);
    for horizontal in [true, false] {
        let cells = if horizontal {
            row(rect, sizes, gap)
        } else {
            column(rect, sizes, gap)
        };
        let context = || format!("{rect:?} {sizes:?} gap {gap} horizontal {horizontal}");
        assert_eq!(cells.len(), sizes.len(), "{}", context());
        let (whole, slack) = (along(bounds, horizontal), tolerance(bounds) + 0.5);
        let spans: Vec<[f32; 4]> = cells.iter().map(|c| along(*c, horizontal)).collect();
        for (cell, span) in cells.iter().zip(&spans) {
            assert!(
                sound(*cell) && span[2..] == whole[2..],
                "{}: {cell:?}",
                context()
            );
        }
        assert!(
            spans.first().is_none_or(|s| s[0] >= whole[0] - slack),
            "{}",
            context()
        );
        for pair in spans.windows(2) {
            let end = pair[0][0] + pair[0][1];
            assert!(end <= pair[1][0] + slack, "{}: {pair:?}", context());
        }
    }
}

#[test]
fn every_layout_function_is_total_for_hostile_numbers() {
    for rect in hostile_rects() {
        for amount in AMOUNTS {
            check_splits(rect, amount);
            for other in AMOUNTS {
                check_inset(rect, amount, other);
            }
        }
    }
}

#[test]
fn random_size_lists_give_sound_ordered_cells() {
    let mut rng = SplitMix64(0x00C0_FFEE);
    for _ in 0..4000 {
        let rect = Rect::new(
            rng.any(500.0),
            rng.any(500.0),
            rng.any(500.0),
            rng.any(500.0),
        );
        let (sizes, gap) = (rng.sizes(false), rng.any(10.0));
        check_cells(rect, &sizes, gap);
    }
}

fn bits(rect: Rect) -> [u32; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(f32::to_bits)
}

fn pair_bits((first, second): (Rect, Rect)) -> [[u32; 4]; 2] {
    [bits(first), bits(second)]
}

fn list_bits(rects: &[Rect]) -> Vec<[u32; 4]> {
    rects.iter().copied().map(bits).collect()
}

#[test]
fn sane_inputs_keep_their_old_results_bit_for_bit() {
    let mut rng = SplitMix64(7);
    for _ in 0..3000 {
        let (x, y) = (rng.sane(400.0) - 200.0, rng.sane(400.0) - 200.0);
        let rect = Rect::new(x, y, rng.sane(700.0), rng.sane(700.0));
        for amount in [rng.sane(800.0) - 50.0, 0.0, rect.width, rect.height, -0.5] {
            let other = rng.sane(500.0) - 100.0;
            let context = format!("{rect:?} amount {amount} other {other}");
            let splits = [
                (split_left(rect, amount), legacy::split_left(rect, amount)),
                (split_right(rect, amount), legacy::split_right(rect, amount)),
                (split_top(rect, amount), legacy::split_top(rect, amount)),
                (
                    split_bottom(rect, amount),
                    legacy::split_bottom(rect, amount),
                ),
            ];
            for (new, old) in splits {
                assert_eq!(pair_bits(new), pair_bits(old), "{context}");
            }
            assert_eq!(
                bits(inset(rect, amount, other)),
                bits(legacy::inset(rect, amount, other)),
                "{context}"
            );
        }
        let (sizes, gap) = (rng.sizes(true), rng.sane(10.0));
        let context = format!("{rect:?} {sizes:?} {gap}");
        assert_eq!(
            list_bits(&row(rect, &sizes, gap)),
            list_bits(&legacy::row(rect, &sizes, gap)),
            "{context}"
        );
        assert_eq!(
            list_bits(&column(rect, &sizes, gap)),
            list_bits(&legacy::column(rect, &sizes, gap)),
            "{context}"
        );
    }
}

fn window(width: u32, height: u32, scale: f32) -> Rect {
    Rect::new(0.0, 0.0, width as f32 * scale, height as f32 * scale)
}

fn check_window(outer: Rect) {
    let margin = Rect::new(outer.x, outer.y, outer.width - 144.0, outer.height - 144.0);
    for rect in [outer, margin] {
        let longest = rect.width.max(rect.height);
        for amount in [0.0, 36.0, rect.width, rect.height, longest + 1.0] {
            check_splits(rect, amount);
        }
        check_inset(rect, 12.0, 12.0);
        check_inset(rect, rect.width, rect.height);
        for sizes in LISTS {
            check_cells(rect, sizes, 8.0);
        }
    }
}

fn widths() -> Vec<u32> {
    let mut widths: BTreeSet<u32> = (0..=NEAR_WIDTHS).collect();
    widths.extend(EDGES);
    widths.extend([143, 144, 145, 4095, MAX_WIDTH]);
    for power in (7..=12).map(|exponent| 1u32 << exponent) {
        widths.extend(
            [power - 1, power, power + 1]
                .into_iter()
                .filter(|w| *w <= MAX_WIDTH),
        );
    }
    let mut rng = SplitMix64(0x5EED);
    widths.extend((0..24).map(|_| NEAR_WIDTHS + 1 + rng.below(4032) as u32));
    widths.into_iter().collect()
}

#[test]
fn layout_functions_are_total_for_every_height_a_spread_of_widths_and_every_scale() {
    let widths = widths();
    for height in 0..=MAX_HEIGHT {
        for &width in &widths {
            for scale in SCALES {
                check_window(window(width, height, scale));
            }
        }
    }
}

type Frame = (u32, u32, f32);

fn rotation(first_scale: usize) -> Vec<Frame> {
    let (near, far): (Vec<u32>, Vec<u32>) = widths()
        .into_iter()
        .partition(|width| *width <= NEAR_WIDTHS);
    let mut frames = Vec::new();
    for height in 0..=MAX_HEIGHT {
        for scale_index in first_scale..first_scale + 2 {
            let turn = height as usize + 17 * scale_index;
            let scale = SCALES[scale_index];
            frames.push((near[turn % near.len()], height, scale));
            frames.push((
                far[(7 * turn + 29 * scale_index) % far.len()],
                height,
                scale,
            ));
        }
    }
    frames
}

fn corners() -> Vec<Frame> {
    let (widths, heights) = ([0, 12, 148, 400], [0, 12, 144, 400]);
    let along_width = EDGES
        .iter()
        .flat_map(|&width| heights.iter().map(move |&height| (width, height)));
    let along_height = EDGES
        .iter()
        .flat_map(|&height| widths.iter().map(move |&width| (width, height)));
    let extremes = [0, 1, 143, 144, 4095, MAX_WIDTH]
        .into_iter()
        .flat_map(|width| {
            [0, 1, 143, 144, MAX_HEIGHT]
                .into_iter()
                .map(move |height| (width, height))
        });
    along_width
        .chain(along_height)
        .chain(extremes)
        .enumerate()
        .map(|(index, (width, height))| (width, height, SCALES[index % SCALES.len()]))
        .collect()
}

#[test]
fn the_rotation_visits_every_height_at_every_scale_and_every_width_of_the_spread() {
    let plan: Vec<Frame> = rotation(0).into_iter().chain(rotation(2)).collect();
    for scale in SCALES {
        let heights: BTreeSet<u32> = plan
            .iter()
            .filter(|frame| frame.2 == scale)
            .map(|frame| frame.1)
            .collect();
        assert_eq!(
            heights,
            (0..=MAX_HEIGHT).collect::<BTreeSet<u32>>(),
            "{scale}"
        );
    }
    let used: BTreeSet<u32> = plan.iter().map(|frame| frame.0).collect();
    let spread: BTreeSet<u32> = widths().into_iter().collect();
    assert_eq!(used, spread);
    for boundary in [0, 64, 143, 144, 4095, MAX_WIDTH, 128, 256, 512, 1024, 2048] {
        assert!(spread.contains(&boundary), "{boundary}");
    }
}

fn sound_output(output: &ChainOutput) -> bool {
    let controls = output.controls.iter().map(|(_, rect)| rect);
    controls
        .chain(&output.variations)
        .chain(&output.power_buttons)
        .chain(&output.modulators)
        .all(|rect| sound(*rect))
}

fn finite_scene(scene: &Scene) -> bool {
    scene.commands().iter().all(|command| match command {
        Command::Rect { rect, .. }
        | Command::Outline { rect, .. }
        | Command::Gradient { rect, .. }
        | Command::PushClip(rect) => finite(*rect),
        _ => true,
    })
}

fn sweep_view(frames: &[Frame], paint_every: usize) {
    let view = common::view(Some(0));
    let mut ui = Ui::new(TextSystem::bundled());
    for (index, &(width, height, scale)) in frames.iter().enumerate() {
        ui.set_scale(scale);
        ui.begin_frame(width, height, index as f64, &[]);
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let output = ui.device_chain(area, &view);
        let scene = ui.end_frame();
        assert!(
            sound_output(&output) && finite_scene(&scene) && scene.scale() == scale,
            "{width}x{height} at {scale}"
        );
        let pixels = u64::from(scene.width()) * u64::from(scene.height());
        if index % paint_every == 0 && pixels > 0 && pixels <= PAINT_LIMIT {
            assert!(
                rasterize(&scene).is_ok(),
                "{width}x{height} at {scale} must rasterize"
            );
        }
    }
}

#[test]
fn the_device_chain_survives_every_height_at_scales_1_and_1_25() {
    sweep_view(&rotation(0), 60);
}

#[test]
fn the_device_chain_survives_every_height_at_scales_1_5_and_2() {
    sweep_view(&rotation(2), 60);
}

#[test]
fn the_device_chain_survives_the_sizes_where_its_layout_changes() {
    sweep_view(&corners(), 8);
}

#[test]
#[ignore]
fn every_height_width_and_scale_is_total() {
    for height in 0..=MAX_HEIGHT {
        for width in 0..=MAX_WIDTH {
            for scale in SCALES {
                check_window(window(width, height, scale));
            }
        }
    }
    let grid: Vec<Frame> = (0..=400)
        .flat_map(|height| (0..=400).map(move |width| (width, height)))
        .enumerate()
        .map(|(index, (width, height))| (width, height, SCALES[index % SCALES.len()]))
        .collect();
    sweep_view(&grid, 211);
}
