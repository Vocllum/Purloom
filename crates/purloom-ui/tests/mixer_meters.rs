use purloom_gfx::{Color, Command, Rect};
use purloom_ui::meter_fraction;
use purloom_ui::theme::{
    ACCENT_PLAYHEAD, ACCENT_RECORD, BORDER_SUBTLE, DOCK_HEIGHT, DOCK_TALL, SHELL_INSET,
    TRACK_INSTRUMENTS,
};
use purloom_ui::views::{
    page_strip_rect, shell_layout_for, strip_geometry, MixStrip, MixerState, MixerView, ShellParts,
};
use purloom_ui::{TextSystem, Ui};

const EPSILON: f32 = 1.0e-3;
const METER_WIDTH: f32 = 14.0;
const THUMB_HALF_WIDTH: f32 = 11.0;
const SILENCE: [f32; 2] = [-90.0, -90.0];

struct Case {
    name: &'static str,
    window: (f32, f32),
    dock: Option<f32>,
    page_height: f32,
    lists: [(f32, f32, f32); 4],
}

fn cases() -> [Case; 5] {
    let normal = [
        (638.0, 20.0, 395.0),
        (638.0, 20.0, 395.0),
        (622.0, 36.0, 379.0),
        (606.0, 52.0, 363.0),
    ];
    let docked = [
        (450.0, 20.0, 207.0),
        (450.0, 20.0, 207.0),
        (434.0, 36.0, 191.0),
        (418.0, 52.0, 175.0),
    ];
    let tall_dock = [
        (290.0, 20.0, 47.0),
        (290.0, 20.0, 47.0),
        (274.0, 36.0, 31.0),
        (258.0, 52.0, 15.0),
    ];
    let small = [
        (318.0, 20.0, 75.0),
        (318.0, 20.0, 75.0),
        (302.0, 36.0, 59.0),
        (286.0, 52.0, 43.0),
    ];
    [
        Case {
            name: "normal",
            window: (1280.0, 720.0),
            dock: None,
            page_height: 580.0,
            lists: normal,
        },
        Case {
            name: "dock188",
            window: (1280.0, 720.0),
            dock: Some(DOCK_HEIGHT),
            page_height: 392.0,
            lists: docked,
        },
        Case {
            name: "dock360",
            window: (1280.0, 720.0),
            dock: Some(DOCK_TALL),
            page_height: 232.0,
            lists: tall_dock,
        },
        Case {
            name: "small",
            window: (640.0, 400.0),
            dock: None,
            page_height: 260.0,
            lists: small,
        },
        Case {
            name: "small with dock",
            window: (640.0, 400.0),
            dock: Some(DOCK_HEIGHT),
            page_height: 120.0,
            lists: [(201.0, 0.0, 0.0); 4],
        },
    ]
}

fn page(case: &Case) -> Rect {
    let parts = ShellParts {
        transport: true,
        pages: true,
        inspector: false,
        browser: false,
        dock: case.dock,
        full: false,
    };
    let area = Rect::new(0.0, 0.0, case.window.0, case.window.1);
    shell_layout_for(area, parts).page
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.width > 0.0
        && a.height > 0.0
        && b.width > 0.0
        && b.height > 0.0
        && a.x < b.right()
        && b.x < a.right()
        && a.y < b.bottom()
        && b.y < a.bottom()
}

#[test]
fn the_strip_controls_keep_the_rects_they_had_before_the_meter_existed() {
    for case in cases() {
        let page = page(&case);
        let seen = case.name;
        assert_eq!(
            page,
            Rect::new(0.0, 114.0, case.window.0, case.page_height),
            "{seen}"
        );
        let strip = page_strip_rect(page, 1, 0.0);
        assert_eq!(
            strip,
            Rect::new(132.0, 122.0, 116.0, case.page_height - 28.0),
            "{seen}"
        );
        let flat = case.page_height < 200.0;
        for devices in 0..=3 {
            let g = strip_geometry(strip, devices);
            let (list_y, list_height, fader_height) = case.lists[devices];
            let seen = format!("{seen} with {devices} devices");
            assert_eq!(g.name, Rect::new(154.0, 130.0, 86.0, 24.0), "{seen}");
            assert_eq!(g.mute, Rect::new(140.0, 158.0, 26.0, 26.0), "{seen}");
            assert_eq!(g.solo, Rect::new(170.0, 158.0, 26.0, 26.0), "{seen}");
            assert_eq!(g.arm, Rect::new(200.0, 158.0, 26.0, 26.0), "{seen}");
            assert_eq!(g.note, Rect::new(140.0, 184.0, 100.0, 16.0), "{seen}");
            let (pan_y, pan_height, text_y, text_height) = if flat {
                (201.0, 0.0, 201.0, 0.0)
            } else {
                (204.0, 24.0, 228.0, 15.0)
            };
            assert_eq!(g.pan, Rect::new(140.0, pan_y, 100.0, pan_height), "{seen}");
            assert_eq!(
                g.pan_text,
                Rect::new(140.0, text_y, 100.0, text_height),
                "{seen}"
            );
            assert_eq!(
                g.devices,
                Rect::new(140.0, list_y, 100.0, list_height),
                "{seen}"
            );
            let fader_y = if flat { 201.0 } else { 243.0 };
            assert_eq!(
                g.fader,
                Rect::new(152.0, fader_y, 76.0, fader_height),
                "{seen}"
            );
        }
    }
}

#[test]
fn the_meter_sits_right_of_the_fader_thumb_over_the_slot_and_touches_no_other_control() {
    for case in cases() {
        for devices in 0..=3 {
            let g = strip_geometry(page_strip_rect(page(&case), 1, 0.0), devices);
            let seen = format!("{} with {devices} devices", case.name);
            assert_eq!(g.meter.width, METER_WIDTH, "{seen}");
            assert_eq!(g.meter.right(), g.fader.right(), "{seen}");
            assert!(
                g.meter.x >= g.fader.center().x + THUMB_HALF_WIDTH + 12.0,
                "{seen}: {:?}",
                g.meter
            );
            assert_eq!(
                g.meter.height,
                (g.fader.height - 31.0).max(0.0),
                "{seen}: the slot of the fader"
            );
            if g.meter.height > 0.0 {
                assert_eq!(g.meter.y, g.fader.y + 6.0, "{seen}");
                assert!(g.meter.bottom() <= g.fader.bottom() - 25.0, "{seen}");
            }
            for other in [
                g.name, g.mute, g.solo, g.arm, g.note, g.pan, g.pan_text, g.devices,
            ] {
                assert!(!overlaps(g.meter, other), "{seen}: {other:?}");
            }
        }
    }
}

fn strip(index: usize, level_db: Option<[f32; 2]>) -> MixStrip {
    MixStrip {
        name: format!("Track {index}"),
        color: Color::rgb(0x8E, 0x9B, 0x88),
        selected: false,
        gain: 1.0,
        pan: 0.0,
        mute: false,
        solo: false,
        armed: false,
        can_arm: index % 2 == 1,
        arm_note: None,
        devices: vec!["Device".to_owned(); index % 4],
        level_db,
    }
}

fn strips(levels: &[Option<[f32; 2]>]) -> Vec<MixStrip> {
    levels
        .iter()
        .enumerate()
        .map(|(index, level)| strip(index, *level))
        .collect()
}

fn commands(
    case: &Case,
    strips: &[MixStrip],
    master: Option<[f32; 2]>,
    scale: f32,
) -> Vec<Command> {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_scale(scale);
    ui.begin_frame(case.window.0 as u32, case.window.1 as u32, 0.0, &[]);
    let view = MixerView { strips, master };
    ui.mixer_page(page(case), &view, &mut MixerState::default());
    ui.end_frame().commands().to_vec()
}

fn drawn(scale: f32, draw: impl FnOnce(&mut Ui)) -> Vec<Command> {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_scale(scale);
    ui.begin_frame(1280, 720, 0.0, &[]);
    draw(&mut ui);
    ui.end_frame().commands().to_vec()
}

fn within(command: &Command, hole: Rect) -> bool {
    let (Command::Rect { rect, .. } | Command::Outline { rect, .. }) = command else {
        return false;
    };
    rect.x >= hole.x - EPSILON
        && rect.y >= hole.y - EPSILON
        && rect.right() <= hole.right() + EPSILON
        && rect.bottom() <= hole.bottom() + EPSILON
}

fn holes(case: &Case, strips: &[MixStrip]) -> Vec<Rect> {
    (0..strips.len())
        .map(|index| {
            let rect = page_strip_rect(page(case), index, 0.0);
            strip_geometry(rect, strips[index].devices.len()).meter
        })
        .collect()
}

fn outside(commands: &[Command], holes: &[Rect]) -> Vec<Command> {
    commands
        .iter()
        .filter(|command| !holes.iter().any(|hole| within(command, *hole)))
        .cloned()
        .collect()
}

fn inside(commands: &[Command], hole: Rect) -> Vec<Command> {
    commands
        .iter()
        .filter(|command| within(command, hole))
        .cloned()
        .collect()
}

#[test]
fn a_meter_changes_nothing_outside_its_own_rect_at_both_scales_and_in_every_layout() {
    let levels = [
        Some([-6.0, -20.0]),
        None,
        Some(SILENCE),
        Some([3.0, 0.0]),
        Some([-60.0, -45.0]),
    ];
    for case in cases() {
        for scale in [1.0, 2.0] {
            let bare = strips(&[None; 5]);
            let metered = strips(&levels);
            let seen = format!("{} at scale {scale}", case.name);
            let master = Some([-12.0, -9.0]);
            let without = commands(&case, &bare, master, scale);
            let with = commands(&case, &metered, master, scale);
            let holes = holes(&case, &bare);
            assert_eq!(
                outside(&with, &holes),
                outside(&without, &holes),
                "{seen}: something outside the meter slots changed"
            );
            let slot_height = strip_geometry(page_strip_rect(page(&case), 1, 0.0), 1)
                .meter
                .height;
            if slot_height >= 1.0 {
                assert_ne!(with, without, "{seen}: the meters are not drawn");
            }
        }
    }
}

#[test]
fn a_strip_meter_is_the_master_meter_widget_on_the_strips_own_slot() {
    let case = &cases()[0];
    for scale in [1.0, 2.0] {
        for levels in [[-6.0, -30.0], [3.0, -90.0], [-90.0, 0.5], SILENCE] {
            let strips = strips(&[Some(levels), Some(levels)]);
            let page_commands = commands(case, &strips, None, scale);
            for (index, strip) in strips.iter().enumerate() {
                let rect = page_strip_rect(page(case), index, 0.0);
                let slot = strip_geometry(rect, strip.devices.len()).meter;
                let direct = drawn(scale, |ui| ui.meter(slot, levels));
                assert_eq!(
                    inside(&page_commands, slot),
                    direct,
                    "strip {index} at scale {scale} with {levels:?}"
                );
            }
        }
    }
}

#[test]
fn no_reading_draws_outlined_empty_slots_and_measured_silence_draws_the_plain_well() {
    let case = &cases()[0];
    for scale in [1.0, 2.0] {
        let strips = strips(&[None, Some(SILENCE)]);
        let page_commands = commands(case, &strips, None, scale);
        let slot = |index: usize| {
            let rect = page_strip_rect(page(case), index, 0.0);
            strip_geometry(rect, strips[index].devices.len()).meter
        };
        let missing = inside(&page_commands, slot(0));
        let silent = inside(&page_commands, slot(1));
        assert_eq!(missing.len(), 2, "scale {scale}");
        assert_eq!(silent.len(), 2, "scale {scale}");
        for command in &missing {
            let Command::Outline { color, .. } = command else {
                panic!("no reading must not fill a slot: {command:?}");
            };
            assert_eq!(*color, BORDER_SUBTLE);
        }
        for command in &silent {
            let Command::Rect { color, .. } = command else {
                panic!("silence is a plain well: {command:?}");
            };
            assert_eq!(*color, SHELL_INSET);
        }
        let direct = drawn(scale, |ui| ui.meter_idle(slot(0)));
        assert_eq!(missing, direct, "scale {scale}");
    }
}

fn filled(commands: &[Command], slot: Rect) -> Vec<(Rect, Color)> {
    inside(commands, slot)
        .into_iter()
        .filter_map(|command| match command {
            Command::Rect { rect, color, .. } if color != SHELL_INSET => Some((rect, color)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_left_and_right_bars_rise_from_the_bottom_independently() {
    let case = &cases()[0];
    let rect = page_strip_rect(page(case), 0, 0.0);
    let slot = strip_geometry(rect, 0).meter;
    let bar = (slot.width - 2.0) / 2.0;
    for scale in [1.0, 2.0] {
        for (levels, left_only) in [([-6.0, -90.0], true), ([-90.0, -6.0], false)] {
            let strips = strips(&[Some(levels)]);
            let found = filled(&commands(case, &strips, None, scale), slot);
            assert!(!found.is_empty(), "{levels:?}");
            let (lit, bars) = (if left_only { 0.0 } else { bar + 2.0 }, bar);
            for (fill, color) in &found {
                assert!(
                    fill.x >= slot.x + lit - EPSILON
                        && fill.right() <= slot.x + lit + bars + EPSILON,
                    "{levels:?}: {fill:?} is on the wrong side"
                );
                assert_eq!(*color, TRACK_INSTRUMENTS);
                assert!((fill.bottom() - slot.bottom()).abs() < EPSILON);
            }
            let high: f32 = found.iter().map(|(fill, _)| fill.height).sum();
            assert!(
                (high - meter_fraction(-6.0) * slot.height).abs() < EPSILON,
                "{levels:?}: {high}"
            );
        }
    }
}

#[test]
fn a_level_above_full_scale_stacks_the_master_colours_up_to_the_ceiling() {
    let case = &cases()[0];
    let rect = page_strip_rect(page(case), 0, 0.0);
    let slot = strip_geometry(rect, 0).meter;
    let strips = strips(&[Some([6.0, -90.0])]);
    let found = filled(&commands(case, &strips, None, 1.0), slot);
    let colors: Vec<Color> = found.iter().map(|(_, color)| *color).collect();
    assert_eq!(colors, [TRACK_INSTRUMENTS, ACCENT_PLAYHEAD, ACCENT_RECORD]);
    let top = found
        .iter()
        .map(|(fill, _)| fill.y)
        .fold(f32::MAX, f32::min);
    assert!((top - slot.y).abs() < EPSILON, "{top} against {}", slot.y);
}

#[test]
fn a_slot_too_short_to_draw_leaves_the_strip_exactly_as_it_was() {
    for case in cases() {
        for devices in 0..=3 {
            let rect = page_strip_rect(page(&case), 0, 0.0);
            if strip_geometry(rect, devices).meter.height >= 1.0 {
                continue;
            }
            let seen = format!("{} with {devices} devices", case.name);
            let list = vec!["Device".to_owned(); devices];
            let make = |level_db| MixStrip {
                devices: list.clone(),
                ..strip(0, level_db)
            };
            for scale in [1.0, 2.0] {
                let none = commands(&case, &[make(None)], None, scale);
                let some = commands(&case, &[make(Some([-3.0, -3.0]))], None, scale);
                assert_eq!(none, some, "{seen} at scale {scale}");
            }
        }
    }
}
