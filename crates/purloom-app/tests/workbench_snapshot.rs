mod workbench_common;

use std::fs;

use purloom_app::{open_workbench, render_workbench};
use purloom_app::{snapshot_command, write_ui_snapshot, SNAPSHOT_USAGE};
use purloom_gfx::{rasterize, Image, Rect};
use purloom_ui::{TextSystem, Ui};
use workbench_common::{palette, Scratch};

fn run(args: &[&str]) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = snapshot_command(&args, &mut out, &mut err);
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (code, text(out), text(err))
}

fn text(scratch: &Scratch) -> String {
    scratch.path().to_string_lossy().into_owned()
}

fn has_pixel(image: &Image, wanted: [u8; 4]) -> bool {
    let (width, height) = (image.width(), image.height());
    (0..height).any(|y| (0..width).any(|x| image.pixel(x, y) == Some(wanted)))
}

#[test]
fn the_command_line_writes_the_device_chain_alone_and_reports_every_failure() {
    let scratch = Scratch::new("usage");
    let dir = text(&scratch);
    let d = dir.as_str();
    let usage = format!("{SNAPSHOT_USAGE}\n");
    let bad = [
        vec![],
        vec![d, "x"],
        vec![d, "--project"],
        vec![d, "--projekt", "x"],
        vec![d, "--project", "x", "y"],
    ];
    for args in bad {
        let (code, out, err) = run(&args);
        assert_eq!((code, out.as_str()), (2, ""));
        assert_eq!(err, usage);
    }
    let missing = text(&Scratch::new("missing"));
    let (code, out, err) = run(&[d, "--project", &missing]);
    assert_eq!((code, out.as_str()), (1, ""));
    let line = format!("ui snapshot failed: cannot open {missing}: no such folder\n");
    assert_eq!(err, line);
    assert!(!scratch.path().exists());

    let (code, out, err) = run(&[d]);
    let picture = scratch.path().join("device-chain.png");
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, format!("picture: {}\n", picture.display()));
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    let reference = Scratch::new("reference");
    let expected = write_ui_snapshot(reference.path()).unwrap();
    assert_eq!(fs::read(picture).unwrap(), fs::read(expected).unwrap());
}

#[test]
fn a_project_adds_the_arrangement_picture_with_every_track_colour() {
    let sample = Scratch::sample("sample");
    let scratch = Scratch::new("arrangement");
    let (code, out, err) = run(&[&text(&scratch), "--project", &text(&sample)]);
    assert_eq!((code, err.as_str()), (0, ""));
    let chain = scratch.path().join("device-chain.png");
    let arrangement = scratch.path().join("arrangement.png");
    let (first, second) = (chain.display(), arrangement.display());
    assert_eq!(out, format!("picture: {first}\npicture: {second}\n"));

    let image = Image::decode_png(&fs::read(&arrangement).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (1_440, 800));
    let byte = |value: f32| (value * 255.0).round() as u8;
    for track in open_workbench(sample.path()).unwrap().project().tracks() {
        let color = palette()[(track.id.0 % 8) as usize];
        let wanted = [byte(color.r), byte(color.g), byte(color.b), 255];
        assert!(has_pixel(&image, wanted), "{}", track.name);
    }
}

#[test]
fn the_picture_repeats_follows_the_scale_and_shows_the_waveforms() {
    let sample = Scratch::sample("waves");
    let render = |scale| {
        let mut workbench = open_workbench(sample.path()).unwrap();
        workbench.load_waveforms(|| {});
        workbench.wait_waveforms();
        rasterize(&render_workbench(&mut workbench, 1_440, 800, scale)).unwrap()
    };
    let with = render(1.0).encode_png().unwrap();
    assert_eq!(with, render(1.0).encode_png().unwrap());
    let doubled = render(2.0);
    assert_eq!((doubled.width(), doubled.height()), (2_880, 1_600));
    let mut bare = open_workbench(sample.path()).unwrap();
    let without = rasterize(&render_workbench(&mut bare, 1_440, 800, 1.0)).unwrap();
    assert_ne!(with, without.encode_png().unwrap());
}

#[test]
fn the_picture_is_the_frame_the_window_draws_for_the_same_size() {
    let sample = Scratch::sample("frame");
    let mut shot = open_workbench(sample.path()).unwrap();
    shot.load_waveforms(|| {});
    shot.wait_waveforms();
    let mut framed = open_workbench(sample.path()).unwrap();
    framed.load_waveforms(|| {});
    framed.wait_waveforms();
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    framed.frame(&mut ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), &[]);
    let expected = rasterize(&ui.end_frame()).unwrap().encode_png().unwrap();
    let picture = rasterize(&render_workbench(&mut shot, 1_440, 800, 1.0)).unwrap();
    assert!(picture.encode_png().unwrap() == expected);
}

#[test]
fn rendering_and_drawing_survive_every_size_and_scale() {
    let sample = Scratch::sample("sizes");
    let mut workbench = open_workbench(sample.path()).unwrap();
    workbench.load_waveforms(|| {});
    workbench.wait_waveforms();
    let sizes = [0, 1, 13, 640];
    for (width, height) in sizes.into_iter().flat_map(|w| sizes.map(|h| (w, h))) {
        for scale in [0.0, f32::NAN, f32::INFINITY, 3.0] {
            let _ = render_workbench(&mut workbench, width, height, scale);
        }
    }
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    for edge in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0, 1.0e30] {
        workbench.draw(&mut ui, Rect::new(edge, edge, edge, edge), &[]);
    }
    let _ = ui.end_frame();
}
