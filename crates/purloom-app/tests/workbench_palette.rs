mod workbench_common;

use std::collections::{BTreeMap, BTreeSet};

use purloom_app::studio::{Services, Studio};
use purloom_app::{ViewContext, Workbench};
use purloom_core::{save_to_string, Project, TrackId};
use purloom_gfx::{Color, Command, Rect};
use purloom_ui::theme::{
    CLIP_FILL_MIX, SHELL_BASE, TRACK_DRUMS, TRACK_GREEN, TRACK_GUITAR, TRACK_INSTRUMENTS,
    TRACK_MASTER, TRACK_RED, TRACK_TEAL, TRACK_TEXTURE, TRACK_VOCAL,
};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::{ArrangementAction as Act, ArrangementState};
use purloom_ui::{Modifiers, TextSystem, Ui};
use workbench_common::{new_asset, new_clip, palette, view_at, Doubles};

const NAMES: [&str; 8] = [
    "Blue", "Olive", "Ochre", "Orange", "Violet", "Teal", "Green", "Red",
];
const RETIRED: [Color; 5] = [
    Color::rgb(0x39, 0x7B, 0xBB),
    Color::rgb(0x71, 0x80, 0x1E),
    Color::rgb(0xC4, 0x9B, 0x3D),
    Color::rgb(0x94, 0x4E, 0x00),
    Color::rgb(0x73, 0x4F, 0x99),
];
const MIN_DISTANCE: f64 = 20.0;

fn hex(color: Color) -> String {
    assert_eq!(color.a, 1.0);
    let byte = |value: f32| (value * 255.0).round() as u8;
    format!(
        "{:02X}{:02X}{:02X}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    )
}

fn lab(color: Color) -> [f64; 3] {
    let linear = |value: f32| {
        let value = f64::from(value);
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (linear(color.r), linear(color.g), linear(color.b));
    let x = (0.4124564 * r + 0.3575761 * g + 0.1804375 * b) / 0.95047;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = (0.0193339 * r + 0.1191920 * g + 0.9503041 * b) / 1.08883;
    let f = |t: f64| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn distance(a: Color, b: Color) -> f64 {
    let (a, b) = (lab(a), lab(b));
    a.iter()
        .zip(b)
        .map(|(p, q)| (p - q).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn assert_apart(set: &str, colors: &[(&str, Color)]) {
    for (index, (first, one)) in colors.iter().enumerate() {
        for (second, other) in &colors[index + 1..] {
            let apart = distance(*one, *other);
            assert!(
                apart >= MIN_DISTANCE,
                "{set}: {first} and {second} are {apart:.1} apart"
            );
        }
    }
}

fn tracks(count: usize) -> Project {
    let mut project = Project::new();
    for index in 0..count {
        project.add_track(format!("Track {index}")).unwrap();
    }
    project
}

#[test]
fn track_drums_is_the_figma_blue() {
    assert_eq!(hex(TRACK_DRUMS), "448BCB");
}

#[test]
fn track_instruments_is_the_figma_olive() {
    assert_eq!(hex(TRACK_INSTRUMENTS), "808F31");
}

#[test]
fn track_guitar_is_the_figma_ochre() {
    assert_eq!(hex(TRACK_GUITAR), "C1983A");
}

#[test]
fn track_vocal_is_the_figma_orange() {
    assert_eq!(hex(TRACK_VOCAL), "BD7138");
}

#[test]
fn track_texture_is_the_figma_violet() {
    assert_eq!(hex(TRACK_TEXTURE), "9274C3");
}

#[test]
fn track_teal_is_the_figma_teal() {
    assert_eq!(hex(TRACK_TEAL), "039A97");
}

#[test]
fn track_green_is_the_figma_green() {
    assert_eq!(hex(TRACK_GREEN), "4A9A5E");
}

#[test]
fn track_red_is_the_figma_red() {
    assert_eq!(hex(TRACK_RED), "C46761");
}

#[test]
fn track_master_keeps_its_slate() {
    assert_eq!(hex(TRACK_MASTER), "4A4F58");
}

#[test]
fn the_inspector_names_the_eight_colours_in_the_theme_order() {
    let project = tracks(18);
    let ids: Vec<u64> = project.tracks().iter().map(|track| track.id.0).collect();
    let folder = "folder".into();
    let studio = Studio::from_project(project, BTreeMap::new(), folder, Services::headless());
    let mut bench = Workbench::from_studio(studio);
    let ctx = ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 4.0,
        },
        width_px: 1_200.0,
        grid: GridMode {
            adaptive: false,
            step: 15,
        },
        mac: false,
    };
    for (row, id) in ids.iter().enumerate() {
        let modifiers = Modifiers::default();
        bench.apply(
            Act::ClickTrack {
                track: row,
                modifiers,
            },
            ctx,
        );
        let (_, detail) = bench.inspector_selection();
        let name = NAMES[(id % 8) as usize];
        assert_eq!(detail, format!("{name} \u{b7} 0 clips"), "track id {id}");
    }
}

#[test]
fn the_arrangement_paints_each_header_and_clip_in_its_tracks_colour() {
    let mut project = tracks(10);
    let asset = new_asset(&mut project, "media/a.wav", 48_000, 48_000);
    let ids: Vec<TrackId> = project.tracks().iter().map(|track| track.id).collect();
    for track in ids {
        new_clip(&mut project, track, asset, [0, 0, 6_000]);
    }
    let view = view_at(&project, &mut Doubles::new(), [0.0, 1.0, 1_208.0]);
    let residues: BTreeSet<u64> = view.tracks.iter().map(|track| track.id % 8).collect();
    assert_eq!(residues.len(), 8);
    let mut ui = Ui::new(TextSystem::bundled());
    ui.begin_frame(1_440, 800, 0.0, &[]);
    let area = Rect::new(0.0, 0.0, 1_440.0, 800.0);
    let output = ui.arrangement(area, &view, &mut ArrangementState::default());
    let scene = ui.end_frame();
    let painted: Vec<(Rect, Color)> = scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Rect { rect, color, .. } => Some((*rect, *color)),
            _ => None,
        })
        .collect();
    let colour_of = |row: usize| palette()[(view.tracks[row].id % 8) as usize];

    assert_eq!(output.headers.len(), 10);
    for (row, cell) in &output.headers {
        let bar = Rect::new(cell.x, cell.y, 4.0, cell.height - 1.0);
        assert!(painted.contains(&(bar, colour_of(*row))), "header {row}");
    }
    assert_eq!(output.clips.len(), 10);
    for (id, rect) in &output.clips {
        let clip = view.clips.iter().find(|clip| clip.id == *id).unwrap();
        let body = SHELL_BASE.mix(colour_of(clip.track), CLIP_FILL_MIX);
        assert!(painted.contains(&(*rect, body)), "clip {id}");
    }
    for retired in RETIRED {
        let seen = painted.iter().any(|(_, color)| *color == retired);
        assert!(!seen, "{} is still painted", hex(retired));
    }
}

#[test]
fn the_graph_signal_and_node_colours_stay_twenty_apart() {
    assert_apart(
        "graph",
        &[
            ("audio signal", TRACK_DRUMS),
            ("control signal", TRACK_GUITAR),
            ("event signal", TRACK_VOCAL),
            ("module node", TRACK_INSTRUMENTS),
            ("suite node", TRACK_TEXTURE),
            ("source and sink node", TRACK_MASTER),
        ],
    );
}

#[test]
fn the_browser_row_colours_stay_twenty_apart() {
    assert_apart(
        "browser",
        &[
            ("audio row", TRACK_DRUMS),
            ("instrument row", TRACK_INSTRUMENTS),
            ("effect row", TRACK_TEXTURE),
        ],
    );
}

#[test]
fn the_mixer_master_colour_stays_twenty_apart_from_every_track_colour() {
    for (name, color) in NAMES.into_iter().zip(palette()) {
        assert_apart("mixer", &[("master", TRACK_MASTER), (name, color)]);
    }
}

#[test]
fn the_eight_clip_colours_stay_twenty_apart() {
    let colors: Vec<(&str, Color)> = NAMES.into_iter().zip(palette()).collect();
    assert_apart("clips", &colors);
}

#[test]
fn a_saved_project_holds_no_track_colour() {
    let text = save_to_string(&tracks(18)).to_lowercase();
    assert!(text.contains("track 17"));
    assert!(!text.contains("colo"));
    for color in palette().into_iter().chain(RETIRED) {
        let digits = hex(color).to_lowercase();
        assert!(!text.contains(&digits), "{digits} is saved");
    }
}
