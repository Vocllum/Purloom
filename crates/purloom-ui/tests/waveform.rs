use purloom_ui::timeline::Viewport;
use purloom_ui::waveform::{
    clip_columns, fold, level_for, ClipSpan, ClipWave, ColumnCache, PeakSource,
};

mod common;
use common::SplitMix64;

type Peaks = Option<(f32, f32)>;
type Frame<'a> = &'a dyn Fn(i64) -> i64;
type Row<'a> = (f64, f64, f64, &'a [(i64, i64)]);

struct Pyramid(usize, i64, Vec<Vec<(f32, f32)>>);

impl PeakSource for Pyramid {
    fn channels(&self) -> usize {
        self.0
    }
    fn frames(&self) -> i64 {
        self.1
    }
    fn levels(&self) -> usize {
        self.2.len()
    }
    fn bucket_frames(&self, level: usize) -> i64 {
        256 << level
    }
    fn buckets(&self, level: usize) -> usize {
        self.2[level].len() / self.0.max(1)
    }
    fn peak(&self, level: usize, bucket: usize, channel: usize) -> (f32, f32) {
        self.2[level][bucket * self.0 + channel]
    }
}

fn extremes(values: impl Iterator<Item = f32>) -> (f32, f32) {
    let start = (f32::INFINITY, f32::NEG_INFINITY);
    values.fold(start, |(low, high), v| (low.min(v), high.max(v)))
}

fn pyramid(samples: &[f32], channels: usize) -> Pyramid {
    let frames = samples.len() / channels;
    let (mut levels, mut bucket) = (Vec::new(), 256);
    loop {
        let mut peaks = Vec::new();
        for start in (0..frames).step_by(bucket) {
            for channel in 0..channels {
                let at = |f: usize| samples[f * channels + channel];
                peaks.push(extremes((start..(start + bucket).min(frames)).map(at)));
            }
        }
        levels.push(peaks);
        if bucket >= frames {
            return Pyramid(channels, frames as i64, levels);
        }
        bucket *= 2;
    }
}

fn signal(kind: usize, rate: u32, channels: usize, frames: usize) -> Vec<f32> {
    let mut noise = SplitMix64(kind as u64 + 7);
    let omega = std::f64::consts::TAU * 440.0 / f64::from(rate);
    (0..frames * channels)
        .map(|i| {
            let (frame, channel) = (i / channels, i % channels);
            match kind {
                0 => (frame as f32 / frames as f32 * 2.0 - 1.0) / (1 + channel) as f32,
                1 => (0.8 * (omega * frame as f64 + channel as f64).sin()) as f32,
                _ => (noise.word() >> 40) as f32 / (1u64 << 23) as f32 - 1.0,
            }
        })
        .collect()
}

fn level_by_spec(per_pixel: f64, levels: usize) -> usize {
    let buckets = (per_pixel as u64 / 256).max(1);
    buckets.ilog2().min(levels as u32 - 1) as usize
}

fn widened(samples: &[f32], channels: usize, levels: usize, from: i64, to: i64) -> Peaks {
    let frames = (samples.len() / channels) as i64;
    let size = 256 << level_by_spec((to - from) as f64, levels);
    let (low, high) = (from.max(0), to.min(frames));
    let (start, end) = (low - low % size, (high + size - 1) / size * size);
    let range = start as usize * channels..end.min(frames) as usize * channels;
    (low < high).then(|| extremes(samples[range].iter().copied()))
}

fn span([start, end, source_offset, source_frames]: [i64; 4]) -> ClipSpan {
    ClipSpan {
        start,
        end,
        source_offset,
        source_frames,
    }
}

fn view((left, scale): (f64, f64)) -> Viewport {
    Viewport { left, scale }
}

fn draw(source: &Pyramid, clip: [i64; 4], at: (f64, f64), width: f64, frame: Frame) -> ClipWave {
    let mut cache = ColumnCache::new(1 << 20);
    clip_columns(&mut cache, 1, source, span(clip), view(at), width, frame)
}

fn extent(wave: &ClipWave) -> (i32, usize) {
    (wave.first_column, wave.columns.len())
}

#[test]
fn folded_columns_match_brute_force_within_one_bucket() {
    let mut random = SplitMix64(0x5EED_0001);
    for (index, rate) in [44_100, 48_000, 96_000].into_iter().enumerate() {
        let (channels, frames) = [(1, 13_230), (2, 48_000), (1, 57_600)][index];
        for kind in 0..3 {
            let samples = signal(kind, rate, channels, frames);
            let source = pyramid(&samples, channels);
            for _ in 0..300 {
                let width = 1_i64 << random.below(17);
                let length = width + random.below(width as usize) as i64;
                let from = random.below(frames + 600) as i64 - 300;
                let wanted = widened(&samples, channels, source.levels(), from, from + length);
                let got = fold(&source, from, from + length);
                assert_eq!(got, wanted, "{kind} {from} {length}");
            }
        }
    }
}

#[test]
fn levels_follow_the_bucket_size_and_never_get_coarser_when_zooming_in() {
    let sized = |levels: usize| Pyramid(1, 1 << 40, vec![Vec::new(); levels]);
    let source = sized(20);
    for k in 0..20 {
        let bucket = (256_u64 << k) as f64;
        assert_eq!(level_for(&source, bucket), k);
        assert_eq!(level_for(&source, bucket * 2.0 - 0.5), k);
        assert_eq!(level_for(&source, bucket - 0.5), k.saturating_sub(1));
    }
    let low = [f64::NAN, -1.0, -0.0, f64::NEG_INFINITY, -1e300];
    assert_eq!(low.map(|n| level_for(&source, n)), [0; 5]);
    let high = [1e300, f64::INFINITY];
    assert_eq!(high.map(|n| level_for(&source, n)), [19; 2]);
    assert_eq!([0, 1, 3].map(|n| level_for(&sized(n), 1e9)), [0, 0, 2]);
    let (mut previous, mut per_pixel) = (0, 0.5);
    while per_pixel < 1e12 {
        let level = level_for(&source, per_pixel);
        assert!(level >= previous && level == level_by_spec(per_pixel, 20));
        (previous, per_pixel) = (level, per_pixel * 1.01);
    }
}

#[test]
fn channels_fold_into_one_envelope_and_odd_sources_are_tamed() {
    let mut samples = vec![0.0; 3 * 256];
    samples[..6].copy_from_slice(&[-0.2, -0.9, 0.0, 0.3, 0.1, 0.5]);
    assert_eq!(fold(&pyramid(&samples, 3), 0, 256), Some((-0.9, 0.5)));
    let (nan, inf) = (f32::NAN, f32::INFINITY);
    let tame = |peak| fold(&Pyramid(1, 256, vec![vec![peak]]), 0, 256);
    let (zero, wide) = (Some((0.0, 0.0)), Some((-1.0, 1.0)));
    let odd = [(nan, nan), (inf, -inf), (-5.0, 5.0)].map(tame);
    assert_eq!(odd, [zero, zero, wide]);
    let inverted = [(0.1, inf), (-inf, 0.2), (0.4, -0.4)].map(tame);
    let ordered = [Some((0.0, 0.1)), Some((0.0, 0.2)), Some((-0.4, 0.4))];
    assert_eq!(inverted, ordered);
    let short = Pyramid(1, 1_000, vec![vec![(0.25, 0.5); 2]]);
    assert_eq!(fold(&short, 0, 1_000), Some((0.25, 0.5)));
    assert_eq!(fold(&short, 600, 1_000), None);
    assert_eq!(fold(&Pyramid(1, 1_000, vec![vec![]]), 0, 1_000), None);
    assert_eq!(fold(&Pyramid(0, 100, vec![vec![(0.5, 0.5)]]), 0, 100), None);
}

const LO: i64 = i64::MIN;
const HI: i64 = i64::MAX;

fn sources() -> Vec<Pyramid> {
    let samples = signal(1, 48_000, 1, 1_000);
    vec![
        pyramid(&samples, 1),
        pyramid(&samples[..1], 1),
        pyramid(&[], 1),
        Pyramid(0, 100, vec![vec![]]),
        Pyramid(1, 1 << 40, vec![]),
    ]
}

#[test]
fn folding_is_total_and_an_empty_source_shows_nothing() {
    let ints = [LO, -1, 0, 1, 255, 256, HI, LO + 1, HI - 1];
    let mut cache = ColumnCache::new(16);
    for (index, source) in sources().iter().enumerate() {
        let live = source.frames() > 0 && source.channels() > 0 && source.levels() > 0;
        for (from, to) in ints.iter().flat_map(|&a| ints.iter().map(move |&b| (a, b))) {
            let got = fold(source, from, to);
            assert_eq!(cache.fold(index as u64, source, from, to), got);
            let inside = from.max(0) < to.min(source.frames());
            assert_eq!(got.is_some(), live && inside, "{index} [{from}, {to})");
            assert!(got.is_none_or(|(low, high)| -1.0 <= low && low <= high && high <= 1.0));
        }
        let wave = draw(source, [0, 4_000, 0, 4_000], (0.0, 1.0), 100.0, &|t| t);
        assert_eq!(wave.columns.iter().all(Option::is_none), !live, "{index}");
    }
}

#[test]
fn columns_cover_the_clip_only_and_edge_columns_are_clamped_to_it() {
    let samples = signal(1, 48_000, 2, 48_000);
    let source = pyramid(&samples, 2);
    let wanted = |from, to| widened(&samples, 2, source.levels(), from, to);
    let frame = |t: i64| 1_000 + (t - 10) * 256;
    let (clip, far) = ([10, 20, 1_000, 2_560], [1_000, 1_010, 0, 10]);
    let wave = draw(&source, clip, (0.0, 1.0), 100.0, &frame);
    assert_eq!(extent(&wave), (10, 10));
    for (index, column) in wave.columns.iter().enumerate() {
        let from = 1_000 + 256 * index as i64;
        assert_eq!(*column, wanted(from, from + 256));
    }
    for (left, clip, count) in [(15.0, clip, 5), (1e4, clip, 0), (0.0, far, 0)] {
        let wave = draw(&source, clip, (left, 1.0), 100.0, &frame);
        assert_eq!(extent(&wave), (0, count));
    }
    let frame = |t: i64| 1_000 + (t - 11) * 100;
    let wave = draw(&source, [11, 15, 1_000, 400], (0.0, 0.5), 100.0, &frame);
    assert_eq!(extent(&wave), (5, 3));
    let edges = [(1_000, 1_100), (1_100, 1_300), (1_300, 1_400)];
    assert_eq!(wave.columns, edges.map(|(from, to)| wanted(from, to)));
    let far = 1_i64 << 52;
    let at = (far as f64, 4.0);
    let wave = draw(&source, [far, far + 9, 0, 9], at, 8.0, &|t| t - far);
    assert_eq!(extent(&wave), (0, 8));
    assert!(wave.columns.iter().all(Option::is_some));
}

#[test]
fn a_column_is_the_ticks_its_pixels_touch_up_to_a_millionth_of_a_tick() {
    let samples = signal(0, 48_000, 1, 2_048);
    let source = pyramid(&samples, 1);
    let rows: [Row; 7] = [
        (0.5, 0.5, 4.0, &[(0, 3), (2, 5), (4, 7), (6, 8)]),
        (1.0 - 4e-7, 1.0, 2.0, &[(1, 2), (2, 3)]),
        (4e-7, 1.0, 2.0, &[(0, 1), (1, 2)]),
        (1.0 - 2e-6, 1.0, 2.0, &[(0, 2), (1, 3)]),
        (2e-6, 1.0, 2.0, &[(0, 2), (1, 3)]),
        (0.0, 1.0, 3.25, &[(0, 1), (1, 2), (2, 3), (3, 4)]),
        (0.0, 1.0, 0.25, &[(0, 1)]),
    ];
    let wanted = |&(a, b): &(i64, i64)| widened(&samples, 1, source.levels(), a * 256, b * 256);
    let frame = |t: i64| t * 256;
    for (left, scale, width, ticks) in rows {
        let wave = draw(&source, [0, 8, 0, 2_048], (left, scale), width, &frame);
        assert_eq!(extent(&wave), (0, ticks.len()));
        assert_eq!(wave.columns, ticks.iter().map(wanted).collect::<Vec<_>>());
    }
}

#[test]
fn a_clip_draws_only_its_trimmed_segment() {
    let quiet = |f: &i32| (4_096..12_288).contains(f);
    let samples: Vec<f32> = (0..16_384).map(|f| f32::from(!quiet(&f))).collect();
    let source = pyramid(&samples, 1);
    let (shifted, half) = (|t: i64| 4_096 + t - 101, (0.0, 0.5));
    let wave = draw(&source, [101, 8_293, 4_096, 8_192], half, 5_000.0, &shifted);
    assert_eq!(extent(&wave), (50, 4_097));
    assert!(wave.columns.iter().all(|c| *c == Some((0.0, 0.0))));
    let wave = draw(&source, [0, 16_384, 4_096, 8_192], half, 10_000.0, &|t| t);
    assert_eq!(extent(&wave), (0, 8_192));
    for (x, column) in wave.columns.iter().enumerate() {
        assert_eq!(column.is_some(), (2_048..6_144).contains(&x), "column {x}");
    }
}

#[test]
fn scrolling_one_pixel_computes_one_or_two_new_columns() {
    let source = pyramid(&signal(1, 48_000, 2, 48_000), 2);
    let (clip, frame) = (span([960, 2_880, 0, 48_000]), |t: i64| (t - 960) * 25);
    for scale in [0.25, 1.0 / 16.0, 1.0 / 64.0, 0.3, 0.6, 2_000.0 / 15_360.0] {
        let left = 960.0 + 2.0 / scale;
        for step in [1.0, -1.0] {
            let mut cache = ColumnCache::new(100_000);
            let mut columns = |asset: u64, left: f64| {
                let at = view((left, scale));
                let wave = clip_columns(&mut cache, asset, &source, clip, at, 20.0, &frame);
                (wave.columns, cache.computed())
            };
            let (first, warm) = columns(1, left);
            assert_eq!(warm, first.len() as u64);
            let (second, next) = columns(1, left + step / scale);
            assert!((1..=2).contains(&(next - warm)), "{scale} {step}");
            let (kept, moved) = (usize::from(step > 0.0), usize::from(step < 0.0));
            let shared = first.len() - 1;
            assert_eq!(second[moved..][..shared], first[kept..][..shared]);
            assert_eq!(columns(2, left).1 - next, first.len() as u64);
        }
    }
}

#[test]
fn the_cache_keeps_asset_level_and_interval_up_to_its_capacity_then_drops_everything() {
    let source = pyramid(&signal(1, 48_000, 1, 1_000), 1);
    let ask = |cache: &mut ColumnCache, asset: u64, at: i64| {
        cache.fold(asset, &source, at * 100, at * 100 + 100)
    };
    let mut cache = ColumnCache::new(3);
    let first = [0, 1, 2].map(|at| ask(&mut cache, 1, at));
    assert_eq!([0, 1, 2].map(|at| ask(&mut cache, 1, at)), first);
    let steps = [
        1, 0, 3, 1, 1, 3, 1, 2, 3, 2, 0, 4, 2, 0, 4, 1, 0, 5, 1, 1, 6,
    ];
    for step in steps.chunks(3) {
        ask(&mut cache, step[0], step[1] as i64);
        assert_eq!(cache.computed(), step[2]);
    }
    cache.forget(1);
    for (asset, computed) in [(2, 6), (1, 7)] {
        ask(&mut cache, asset, 0);
        assert_eq!(cache.computed(), computed);
    }
    assert_eq!([0, 1].map(|_| ask(&mut cache, 3, 50)), [None, None]);
    assert_eq!(cache.computed(), 8);
    cache.clear();
    assert_eq!(cache.computed(), 0);
    ask(&mut cache, 2, 0);
    assert_eq!(cache.computed(), 1);
    let mut none = ColumnCache::new(0);
    [0, 0].map(|at| ask(&mut none, 1, at));
    assert_eq!(none.computed(), 2);
    let full = pyramid(&signal(0, 48_000, 1, 8_192), 1);
    let flat = Pyramid(1, 8_192, vec![full.2[0].clone()]);
    let mut levels = ColumnCache::new(8);
    let [fine, coarse] = [&flat, &full].map(|source| levels.fold(1, source, 100, 4_196));
    assert_ne!(fine, coarse);
    assert_eq!(levels.computed(), 2);
}

#[test]
fn clip_columns_is_total_and_bounded() {
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    let views = [
        nan, 1.0, inf, 1.0, -1.0, 0.0, 0.0, nan, 1e300, 1e300, 0.0, 1e-300,
    ];
    let clips = [
        LO, HI, 0, 4_000, 10, 0, 0, 10, 0, 100, HI, HI, 0, 100, LO, HI, -5, 10, 3, -4,
    ];
    let frames: [Frame; 3] = [&|t| t, &|_| LO, &|t| t.saturating_mul(1 << 40)];
    for source in sources() {
        for at in views.chunks(2) {
            for width in [nan, -1.0, 0.5, 100.5] {
                for clip in clips.chunks(4) {
                    for frame in frames {
                        let (at, clip) = ((at[0], at[1]), clip.try_into().unwrap());
                        let wave = draw(&source, clip, at, width, frame);
                        assert!(wave.columns.len() as f64 <= width.max(0.0) + 1.0);
                        assert!(wave.first_column >= 0);
                        let mut peaks = wave.columns.iter().flatten();
                        assert!(peaks.all(|&(low, high)| -1.0 <= low && high <= 1.0));
                    }
                }
            }
        }
        for width in [1e300, inf, 1e6] {
            let wave = draw(&source, [LO, HI, 0, 4_000], (0.0, 1.0), width, &|t| t);
            assert_eq!(wave.columns.len(), 65_536);
        }
    }
}
