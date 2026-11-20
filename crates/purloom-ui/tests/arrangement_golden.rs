use std::fs;
use std::path::{Path, PathBuf};

use purloom_gfx::{rasterize, Color, Image, Rect, Scene};
use purloom_ui::theme::{TRACK_GUITAR, TRACK_MASTER};
use purloom_ui::views::{ArrangementState, ArrangementView, ClipLook, ClipView, WaveLook};
use purloom_ui::{TextSystem, Ui};

mod arrangement_rig;
use arrangement_rig::{clip, view};

const MAX_CHANNEL_DIFFERENCE: u8 = 2;
const MAX_DIFFERING_PIXELS: f64 = 0.002;

fn render_arrangement(view: &ArrangementView, width: u32, height: u32, scale: f32) -> Image {
    let (wide, high) = (width as f32 / scale, height as f32 / scale);
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_scale(scale);
    ui.begin_frame(wide as u32, high as u32, 0.0, &[]);
    let area = Rect::new(0.0, 0.0, wide, high);
    ui.arrangement(area, view, &mut ArrangementState::default());
    rasterize(&ui.end_frame()).unwrap()
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

#[test]
fn there_are_at_most_six_png_references_of_at_most_100_kb() {
    let mut pngs = 0;
    for file in fs::read_dir(golden_dir()).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "png") {
            pngs += 1;
            assert!(fs::metadata(&path).unwrap().len() <= 100 * 1024, "{path:?}");
        }
    }
    assert!(pngs <= 6, "{pngs}");
}

fn differing(actual: &Image, expected: &Image) -> usize {
    let (width, height) = (actual.width(), actual.height());
    let pixel = |image: &Image, i: u32| image.pixel(i % width, i / width).unwrap();
    let far = |i: &u32| {
        let (a, b) = (pixel(actual, *i), pixel(expected, *i));
        a.iter()
            .zip(b)
            .any(|(p, q)| p.abs_diff(q) > MAX_CHANNEL_DIFFERENCE)
    };
    (0..width * height).filter(far).count()
}

#[test]
fn the_comparison_tolerates_two_levels_of_a_channel_and_no_more() {
    let flat = |red| rasterize(&Scene::new(10, 10, Color::rgb(red, 100, 100))).unwrap();
    assert_eq!(differing(&flat(100), &flat(102)), 0);
    assert_eq!(differing(&flat(100), &flat(103)), 100);
}

fn check(name: &str, image: &Image) {
    let path = golden_dir().join(format!("{name}.png"));
    if std::env::var("UPDATE_GOLDEN").is_ok_and(|value| value == "1") {
        assert!(cfg!(target_os = "linux"), "references are Linux pixels");
        return fs::write(&path, image.encode_png().unwrap()).unwrap();
    }
    let expected = Image::decode_png(&fs::read(&path).unwrap()).unwrap();
    let size = |image: &Image| (image.width(), image.height());
    assert_eq!(size(image), size(&expected), "{name}");
    if cfg!(target_os = "linux") {
        let wrong = differing(image, &expected);
        let allowed = (f64::from(image.width() * image.height()) * MAX_DIFFERING_PIXELS) as usize;
        if wrong > allowed {
            let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
            let actual = tmp.join(format!("golden-actual-{name}.png"));
            fs::write(&actual, image.encode_png().unwrap()).unwrap();
            panic!("{name}: {wrong} pixels differ (at most {allowed}); actual image in {actual:?}");
        }
    }
}

fn wave(first: i32, columns: i32, seed: i32) -> WaveLook {
    let level = |k: i32| {
        let phase = ((k + seed * 13) % 80) as f32 / 40.0;
        0.15 + 0.6 * if phase < 1.0 { phase } else { 2.0 - phase }
    };
    WaveLook::Columns {
        first,
        values: (0..columns).map(|k| Some((-level(k), level(k)))).collect(),
    }
}

fn with_wave(mut clip: ClipView, seed: i32) -> ClipView {
    let (first, last) = (clip.start / 20, clip.end / 20);
    clip.wave = wave(first as i32, (last - first) as i32, seed);
    clip
}

fn slow(tracks: usize) -> ArrangementView {
    let mut data = view(tracks, Vec::new());
    data.viewport.scale = 0.05;
    data
}

fn six_tracks() -> ArrangementView {
    let mut data = slow(6);
    data.grid_step = 960;
    let mut chosen = clip(2, 1, 3_600, 9_200);
    chosen.selected = true;
    data.clips = vec![
        clip(1, 0, 800, 6_800),
        chosen,
        clip(3, 2, 0, 4_400),
        ClipView {
            wave: WaveLook::Loading,
            ..clip(4, 3, 5_200, 10_400)
        },
        clip(5, 4, 1_200, 12_000),
        clip(6, 5, 6_000, 14_800),
    ];
    data.loop_range = Some((3_840, 11_520));
    data.playhead = Some(5_800);
    data.play_start = 1_920;
    data.tracks[1].selected = true;
    data.tracks[2].mute = true;
    data.tracks[3].gain = 2.0;
    data.tracks[4].pan = -0.5;
    data
}

fn compact() -> ArrangementView {
    let mut data = six_tracks();
    data.tracks.truncate(3);
    data.clips.truncate(3);
    data.clips[0] = with_wave(data.clips[0].clone(), 1);
    data
}

fn missing_asset() -> ArrangementView {
    let mut data = slow(2);
    data.tracks[1].color = TRACK_GUITAR;
    let lost = ClipView {
        look: ClipLook::Missing,
        wave: wave(80, 340, 5),
        ..clip(2, 1, 1_600, 8_400)
    };
    data.clips = vec![with_wave(clip(1, 0, 800, 6_000), 6), lost];
    data
}

fn overlap() -> ArrangementView {
    let mut data = slow(2);
    data.tracks[1].color = TRACK_MASTER;
    data.clips = vec![
        with_wave(clip(1, 0, 800, 6_800), 7),
        with_wave(clip(2, 0, 4_000, 11_200), 8),
        clip(3, 1, 1_600, 8_400),
        clip(4, 1, 6_000, 8_000),
    ];
    data
}

#[test]
fn the_six_snapshots_match_their_references() {
    let shots = [
        ("empty_project", slow(0), 640, 240, 1.0),
        ("six_tracks", six_tracks(), 520, 482, 1.0),
        ("small_window", compact(), 640, 400, 1.0),
        ("scale_two", compact(), 600, 440, 2.0),
        ("missing_asset", missing_asset(), 560, 240, 1.0),
        ("overlap", overlap(), 560, 240, 1.0),
    ];
    for (name, data, width, height, scale) in shots {
        check(name, &render_arrangement(&data, width, height, scale));
    }
}
