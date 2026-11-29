mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use lifecycle_support::Temp;
use purloom_core::{open_project, NewNote, Project, Tick};
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{note, path_in, primary, Window, SIZE};

const BAR: i64 = 3_840;

const POINTS: &[&str] = &[
    "clip-audio",
    "clip-notes",
    "clip-notes-drums",
    "page-arrange",
    "page-mixer",
    "page-launcher",
    "header-synth",
    "header-drums",
    "mixer-mute-0",
    "mixer-fader-0",
    "mixer-arm-synth",
    "mixer-devices-drums",
    "mixer-devices-drums-docked",
    "launcher-cell-0-0",
    "launcher-scene-0",
    "launcher-cell-synth-1",
    "launcher-cell-drums-1",
    "tab-clip",
    "tab-devices",
    "tab-automation",
    "dock-expand",
    "dock-close",
    "mode-panel",
    "mode-graph",
    "mode-layout",
    "knob-0-auto",
    "layout-tile-0",
    "layout-cell-1-1",
    "graph-sampler",
    "sampler-project",
    "sampler-file",
    "sampler-clear",
    "sampler-project-row0",
    "sampler-project-row1",
    "sampler-project-row2",
    "graph-sampler-expanded",
    "sampler-project-expanded",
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

const COMBINED: [(&str, &str); 3] = [
    ("clip-notes", "clip-notes-drums"),
    ("launcher-cell-synth-1", "launcher-cell-drums-1"),
    ("header-synth", "header-drums"),
];

fn point_of<'a>(map: &'a str, name: &str) -> &'a str {
    map.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("no click point {name}"))
}

fn combined(map: &str) -> String {
    let mut out = String::new();
    for line in map.lines() {
        let name = line.split(' ').next().unwrap();
        let from = COMBINED.iter().find(|(alias, _)| *alias == name);
        let at = from.map_or_else(|| point_of(map, name), |(_, drums)| point_of(map, drums));
        writeln!(out, "{name} {at}").unwrap();
    }
    out
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

fn facts(project: &Project) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "preferred_sample_rate {}",
        project.preferred_sample_rate()
    )
    .unwrap();
    match project.loop_range() {
        Some(range) => writeln!(out, "loop start={} end={}", range.start.0, range.end.0),
        None => writeln!(out, "loop none"),
    }
    .unwrap();
    let mut assets: Vec<_> = project.assets().values().collect();
    assets.sort_by(|a, b| {
        file_name(&a.rel_path)
            .cmp(file_name(&b.rel_path))
            .then(a.id.cmp(&b.id))
    });
    for (row, asset) in assets.iter().enumerate() {
        writeln!(
            out,
            "asset project_menu_row={row} id={} file={} channels={} sample_rate={} frames={}",
            asset.id.0,
            file_name(&asset.rel_path),
            asset.channels,
            asset.sample_rate,
            asset.frames
        )
        .unwrap();
    }
    for (row, track) in project.tracks().iter().enumerate() {
        let devices: Vec<&str> = track
            .devices
            .iter()
            .map(|device| {
                device
                    .inner
                    .as_deref()
                    .map_or_else(|| device.kind.as_str(), |suite| suite.name.as_str())
            })
            .collect();
        writeln!(
            out,
            "track row={row} name={} gain={} pan={} mute={} solo={} devices={devices:?}",
            track.name, track.mix.gain, track.mix.pan, track.mix.mute, track.mix.solo
        )
        .unwrap();
    }
    out
}

fn project_menu_row(button: Point, row: usize) -> Point {
    Point::new(button.x, button.y + 26.0 + 24.0 * row as f32)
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
    let beat_clip = window.add_phrase(drums, 0, BAR, beat);
    window.set_pan(drums, -1.0);
    window.set_pan(synth, 1.0);
    window.frame(&[]);
    let first = window.clip_ids()[0];
    let rows = window.wb().project().tracks().len();
    let (synth_row, drums_row) = (rows - 2, rows - 1);

    let mut map = String::new();
    mark(&mut map, "clip-audio", window.clip_center(first));
    mark(&mut map, "clip-notes", window.clip_center(notes));
    mark(&mut map, "clip-notes-drums", window.clip_center(beat_clip));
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
    let drums_devices = window.strip_point(drums_row, "devices");
    mark(&mut map, "mixer-devices-drums", drums_devices);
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
    mark(
        &mut map,
        "launcher-cell-drums-1",
        window.launcher_cell(drums_row, 1),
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
    mark(&mut map, "dock-close", window.dock_close_point());
    mark(&mut map, "mode-panel", window.device_mode_point("panel"));
    mark(&mut map, "mode-graph", window.device_mode_point("graph"));
    mark(&mut map, "mode-layout", window.device_mode_point("layout"));
    mark(&mut map, "knob-0-auto", window.knob_center(0));
    window.set_device_mode("layout");
    let rect = window.graph_rect();
    let view = window.wb().layout_view().expect("the layout view");
    let slots: Vec<purloom_ui::views::SurfaceSlot> = view
        .slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let (col, row) = s.cell.unwrap_or((0, 0));
            purloom_ui::views::SurfaceSlot {
                key: purloom_ui::views::SurfaceCellKey(i as u64 + 1),
                param: Some(purloom_ui::views::ParamKeyView(i as u64 + 1)),
                label: s.label.clone(),
                target: s.target.clone(),
                available: s.available,
                kind: purloom_ui::views::SurfaceWidgetKind::Knob,
                span: purloom_ui::views::CellSpan::new(col, row, 1, 1),
                telemetry: purloom_ui::views::SurfaceTelemetry::default(),
            }
        })
        .collect();
    let tray: Vec<purloom_ui::views::ExposeTrayItem> = view
        .spare
        .iter()
        .enumerate()
        .map(|(i, s)| purloom_ui::views::ExposeTrayItem {
            param: purloom_ui::views::ParamKeyView(10_000 + i as u64),
            label: s.label.clone(),
            target: s.target.clone(),
            bipolar: false,
            suggested_kind: purloom_ui::views::SurfaceWidgetKind::Knob,
        })
        .collect();
    let surface_view = purloom_ui::views::SurfaceDesignerView {
        epoch: 1,
        mode: purloom_ui::views::DesignerMode::Edit,
        columns: view.columns,
        rows: 4,
        editable: view.editable,
        has_panel: view.has_panel,
        accent: purloom_ui::theme::TRACK_INSTRUMENTS,
        slots: &slots,
        tray: &tray,
    };
    let geometry = purloom_ui::views::surface_geometry(rect, &surface_view);
    let centre = |cell: purloom_gfx::Rect| Point::new(cell.center().x, cell.center().y);
    mark(
        &mut map,
        "layout-tile-0",
        centre(geometry.span_rect(purloom_ui::views::CellSpan::new(0, 0, 1, 1))),
    );
    mark(
        &mut map,
        "layout-cell-1-1",
        centre(geometry.span_rect(purloom_ui::views::CellSpan::new(1, 1, 1, 1))),
    );
    window.set_device_mode("panel");

    window.click_page(1);
    let docked = window.strip_point(drums_row, "devices");
    mark(&mut map, "mixer-devices-drums-docked", docked);
    window.click(docked);
    window.set_device_mode("graph");
    window.frame(&[]);
    let pad = window.graph_header("Kick");
    mark(&mut map, "graph-sampler", pad);
    window.click(pad);
    window.frame(&[]);
    let project = window.sample_button(0, "project");
    mark(&mut map, "sampler-project", project);
    mark(&mut map, "sampler-file", window.sample_button(0, "file"));
    mark(&mut map, "sampler-clear", window.sample_button(0, "clear"));
    for row in 0..3 {
        let name = format!("sampler-project-row{row}");
        mark(&mut map, &name, project_menu_row(project, row));
    }
    window.click(project);
    window.click(project_menu_row(project, 1));
    let slot = window.wb().graph_inspector().expect("an inspector").samples[0]
        .file
        .clone();
    assert!(
        slot.as_deref()
            .is_some_and(|name| name.contains("tone-48000")),
        "{slot:?}"
    );
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    let slot = window.wb().graph_inspector().expect("an inspector").samples[0]
        .file
        .clone();
    assert_eq!(slot, None);
    window.expand_dock();
    mark(
        &mut map,
        "graph-sampler-expanded",
        window.graph_header("Kick"),
    );
    mark(
        &mut map,
        "sampler-project-expanded",
        window.sample_button(0, "project"),
    );
    window.expand_dock();
    window.set_device_mode("panel");

    window.key(Key::S, primary());
    window.settle();
    copy_tree(&path_in(&window, "Smoke"), &target.join("Smoke"));
    fs::write(target.join("click-map.txt"), &map).unwrap();
    fs::write(target.join("click-map-combined.txt"), combined(&map)).unwrap();
    let saved = open_project(&path_in(&window, "Smoke/project.purloom"))
        .expect("the saved project opens")
        .project;
    fs::write(target.join("fixture-facts.txt"), facts(&saved)).unwrap();
    map
}

#[test]
#[ignore = "builds the native window smoke project: set PLUTO_SMOKE_DIR to an empty folder"]
fn build_the_smoke_project_and_its_click_map() {
    let target = PathBuf::from(std::env::var("PLUTO_SMOKE_DIR").expect("PLUTO_SMOKE_DIR"));
    build(&target);
}

#[test]
fn the_smoke_fixture_reopens_and_hands_over_its_points_aliases_and_facts() {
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

    let alias = fs::read_to_string(out.join("click-map-combined.txt")).unwrap();
    assert_eq!(alias.lines().count(), map.lines().count());
    for (name, drums) in COMBINED {
        assert_eq!(point_of(&alias, name), point_of(&map, drums), "{name}");
        assert_ne!(point_of(&map, name), point_of(&map, drums), "{name}");
    }
    for line in map.lines() {
        let name = line.split(' ').next().unwrap();
        if COMBINED.iter().all(|(aliased, _)| *aliased != name) {
            assert!(alias.lines().any(|candidate| candidate == line), "{line}");
        }
    }

    let facts = fs::read_to_string(out.join("fixture-facts.txt")).unwrap();
    assert!(facts.contains("loop none"), "{facts}");
    let assets: Vec<&str> = facts
        .lines()
        .filter(|line| line.starts_with("asset "))
        .collect();
    assert_eq!(assets.len(), 3, "{facts}");
    for (line, rate) in assets.iter().zip(["44100", "48000", "96000"]) {
        assert!(line.contains("channels=1"), "{line}");
        assert!(line.contains(&format!("sample_rate={rate}")), "{line}");
    }
    for (name, pan) in [("Synth", 1.0), ("Drums", -1.0)] {
        let line = facts
            .lines()
            .find(|line| line.starts_with("track ") && line.contains(&format!("name={name} ")))
            .unwrap_or_else(|| panic!("no track {name} in {facts}"));
        assert!(line.contains(&format!("pan={pan} ")), "{line}");
        let stored = saved
            .tracks()
            .iter()
            .find(|track| track.name == name)
            .unwrap();
        assert_eq!(stored.mix.pan, pan, "{name}");
    }
}
