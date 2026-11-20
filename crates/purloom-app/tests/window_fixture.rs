mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use lifecycle_support::Temp;
use purloom_core::{open_project, NewNote, Tick};
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{note, path_in, primary, Window, SIZE};

const BAR: i64 = 3_840;

const POINTS: &[&str] = &[
    "clip-audio",
    "clip-notes",
    "page-arrange",
    "page-mixer",
    "page-launcher",
    "header-synth",
    "header-drums",
    "mixer-mute-0",
    "mixer-fader-0",
    "mixer-arm-synth",
    "mixer-devices-drums",
    "launcher-cell-0-0",
    "launcher-scene-0",
    "launcher-cell-synth-1",
    "tab-clip",
    "tab-devices",
    "tab-automation",
    "dock-expand",
    "mode-panel",
    "mode-graph",
    "mode-layout",
    "knob-0-auto",
    "layout-tile-0",
    "layout-cell-1-1",
    "graph-sampler",
    "sampler-project",
];

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn mark(map: &mut String, name: &str, at: Point) {
    writeln!(map, "{name} {} {}", at.x.round(), at.y.round()).unwrap();
}

fn kick(start: i64) -> NewNote {
    NewNote {
        start: Tick(start),
        length: Tick(240),
        key: 36,
        velocity: 127,
    }
}

fn build(target: &Path) -> String {
    let mut window = Window::new("smoke-fixture");
    window.create_project("Smoke");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    let phrase = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let notes = window.add_phrase(synth, 0, 2 * BAR, phrase);
    let drums = window.add_track("Drums");
    window.add_drum_kit(drums);
    let beat = vec![kick(0), kick(960), kick(1_920), kick(2_880)];
    window.add_phrase(drums, 0, BAR, beat);
    window.frame(&[]);
    let first = window.clip_ids()[0];
    let rows = window.wb().project().tracks().len();
    let (synth_row, drums_row) = (rows - 2, rows - 1);

    let mut map = String::new();
    mark(&mut map, "clip-audio", window.clip_center(first));
    mark(&mut map, "clip-notes", window.clip_center(notes));
    mark(&mut map, "page-arrange", window.page_point(0));
    mark(&mut map, "page-mixer", window.page_point(1));
    mark(&mut map, "page-launcher", window.page_point(2));
    mark(
        &mut map,
        "header-synth",
        window.track_header_point(synth_row),
    );
    mark(
        &mut map,
        "header-drums",
        window.track_header_point(drums_row),
    );

    window.click_page(1);
    mark(&mut map, "mixer-mute-0", window.strip_point(0, "mute"));
    mark(&mut map, "mixer-fader-0", window.strip_point(0, "fader"));
    mark(
        &mut map,
        "mixer-arm-synth",
        window.strip_point(synth_row, "arm"),
    );
    window.click_page(2);
    mark(&mut map, "launcher-cell-0-0", window.launcher_cell(0, 0));
    mark(
        &mut map,
        "launcher-scene-0",
        window.launcher_scene_button(0),
    );
    mark(
        &mut map,
        "launcher-cell-synth-1",
        window.launcher_cell(synth_row, 1),
    );
    window.click_page(0);

    window.select_track_row(synth_row);
    mark(&mut map, "tab-clip", window.detail_tab_point("Clip"));
    mark(&mut map, "tab-devices", window.detail_tab_point("Devices"));
    mark(
        &mut map,
        "tab-automation",
        window.detail_tab_point("Automation"),
    );
    window.click_detail_tab("Devices");
    window.frame(&[]);
    mark(&mut map, "dock-expand", window.dock_expand_point());
    mark(&mut map, "mode-panel", window.device_mode_point("panel"));
    mark(&mut map, "mode-graph", window.device_mode_point("graph"));
    mark(&mut map, "mode-layout", window.device_mode_point("layout"));
    mark(&mut map, "knob-0-auto", window.knob_center(0));
    window.set_device_mode("layout");
    let rect = window.graph_rect();
    let view = window.wb().layout_view().expect("the layout view");
    let geometry = purloom_ui::views::layout_geometry(rect, &view);
    let centre = |cell: purloom_gfx::Rect| Point::new(cell.center().x, cell.center().y);
    mark(&mut map, "layout-tile-0", centre(geometry.cell(0, 0)));
    mark(&mut map, "layout-cell-1-1", centre(geometry.cell(1, 1)));
    window.set_device_mode("panel");

    window.click_page(1);
    let to_devices = window.strip_point(drums_row, "devices");
    mark(&mut map, "mixer-devices-drums", to_devices);
    window.click(to_devices);
    window.set_device_mode("graph");
    window.frame(&[]);
    let pad = window.graph_header("Kick");
    mark(&mut map, "graph-sampler", pad);
    window.click(pad);
    window.frame(&[]);
    mark(
        &mut map,
        "sampler-project",
        window.sample_button(0, "project"),
    );
    window.set_device_mode("panel");

    window.key(Key::S, primary());
    window.settle();
    copy_tree(&path_in(&window, "Smoke"), &target.join("Smoke"));
    fs::write(target.join("click-map.txt"), &map).unwrap();
    map
}

#[test]
#[ignore = "builds the native window smoke project: set PLUTO_SMOKE_DIR to an empty folder"]
fn build_the_smoke_project_and_its_click_map() {
    let target = PathBuf::from(std::env::var("PLUTO_SMOKE_DIR").expect("PLUTO_SMOKE_DIR"));
    build(&target);
}

#[test]
fn the_smoke_project_reopens_with_its_factory_kit_and_every_scripted_point_is_inside_the_window() {
    let out = Temp::new("smoke-out");
    let map = build(out.path());
    for name in POINTS {
        let line = map
            .lines()
            .find(|line| line.split(' ').next() == Some(name))
            .unwrap_or_else(|| panic!("no click point {name}"));
        let at: Vec<f32> = line
            .split(' ')
            .skip(1)
            .map(|part| part.parse().unwrap())
            .collect();
        assert!(
            (0.0..SIZE.0 as f32).contains(&at[0]) && (0.0..SIZE.1 as f32).contains(&at[1]),
            "{line}"
        );
    }
    assert_eq!(map.lines().count(), POINTS.len(), "{map}");
    let saved = open_project(&out.join("Smoke/project.purloom"))
        .expect("the saved project opens")
        .project;
    let drums = saved
        .tracks()
        .iter()
        .find(|track| track.name == "Drums")
        .expect("the Drums track");
    let kit = drums.devices.first().expect("the factory kit");
    let pads: Vec<_> = kit
        .inner
        .as_deref()
        .expect("a suite")
        .nodes
        .iter()
        .filter_map(|pad| pad.inner.as_deref())
        .collect();
    let names: Vec<&str> = pads.iter().map(|pad| pad.name.as_str()).collect();
    assert_eq!(names, ["Kick", "Snare"]);
    let bound = pads
        .iter()
        .flat_map(|pad| &pad.nodes)
        .filter(|leaf| !leaf.assets.is_empty())
        .count();
    assert_eq!(bound, 0);
}
