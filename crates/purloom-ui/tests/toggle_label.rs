use std::sync::Arc;

use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::{TEXT_11, TEXT_12, TEXT_DISABLED, TEXT_PRIMARY, TEXT_SECONDARY};
use purloom_ui::views::{page_strip_rect, strip_geometry, MixStrip, MixerState, MixerView};
use purloom_ui::{Align, TextStyle, TextSystem, Ui, WidgetId};

mod widget_rig;
use widget_rig::Rig;

const AREA: Rect = Rect::new(0.0, 0.0, 480.0, 420.0);
const ID: WidgetId = WidgetId::new("toggle");
const LONG_LABEL: &str = "Quantise every note to the grid";

fn strip(name: &str, mute: bool, solo: bool, armed: bool, can_arm: bool) -> MixStrip {
    MixStrip {
        name: name.to_owned(),
        color: Color::rgb(0x8E, 0x9B, 0x88),
        selected: false,
        gain: 1.0,
        pan: 0.0,
        mute,
        solo,
        armed,
        can_arm,
        arm_note: None,
        devices: Vec::new(),
        level_db: None,
    }
}

fn ink(on: bool) -> Color {
    if on {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    }
}

fn mixer_commands(strips: &[MixStrip], scale: f32) -> Vec<Command> {
    let mut ui = Ui::new(TextSystem::bundled());
    ui.set_scale(scale);
    ui.begin_frame(AREA.width as u32, AREA.height as u32, 0.0, &[]);
    let view = MixerView {
        strips,
        master: None,
    };
    ui.mixer_page(AREA, &view, &mut MixerState::default());
    ui.end_frame().commands().to_vec()
}

fn whole_letter(text: &mut TextSystem, letter: &str, style: TextStyle, scale: f32) -> Arc<Mask> {
    let layout = text.layout(letter, style, None);
    let side = (40.0 * scale) as u32;
    let mut scene = Scene::with_scale(side, side, scale, Color::rgb(0, 0, 0));
    text.draw(&mut scene, &layout, Point::new(0.0, 0.0), TEXT_PRIMARY);
    match scene.commands() {
        [Command::Mask { mask, .. }] => mask.clone(),
        other => panic!("{letter}: {other:?}"),
    }
}

fn glyphs_in(commands: &[Command], cell: Rect, scale: f32) -> Vec<(Arc<Mask>, Color, Point)> {
    commands
        .iter()
        .filter_map(|command| {
            let Command::Mask { x, y, mask, color } = command else {
                return None;
            };
            let centre = Point::new(
                (*x as f32 + mask.width() as f32 / 2.0) / scale,
                (*y as f32 + mask.height() as f32 / 2.0) / scale,
            );
            cell.contains(centre)
                .then(|| (mask.clone(), *color, centre))
        })
        .collect()
}

#[test]
fn every_mixer_cell_draws_its_whole_letter_in_both_states_at_both_scales() {
    let strips = [
        strip("Audio", false, false, false, false),
        strip("Synth", true, false, false, true),
        strip("Bass", false, true, true, true),
    ];
    let medium = TEXT_12.medium();
    let mut text = TextSystem::bundled();
    for scale in [1.0, 2.0] {
        let commands = mixer_commands(&strips, scale);
        for (row, strip) in strips.iter().enumerate() {
            let cells = strip_geometry(page_strip_rect(AREA, row, 0.0), 0);
            let arm = if strip.can_arm {
                (medium, ink(strip.armed))
            } else {
                (TEXT_11, TEXT_DISABLED)
            };
            let wanted = [
                (cells.mute, "M", medium, ink(strip.mute)),
                (cells.solo, "S", medium, ink(strip.solo)),
                (cells.arm, "R", arm.0, arm.1),
            ];
            for (cell, letter, style, color) in wanted {
                let seen = format!("{} {letter} at scale {scale}", strip.name);
                let drawn = glyphs_in(&commands, cell, scale);
                let [(mask, shown, centre)] = drawn.as_slice() else {
                    panic!("{seen}: {} glyphs", drawn.len());
                };
                assert_eq!(
                    *mask,
                    whole_letter(&mut text, letter, style, scale),
                    "{seen}"
                );
                assert_eq!(*shown, color, "{seen}");
                let off = Point::new(centre.x - cell.center().x, centre.y - cell.center().y);
                assert!(off.x.abs() <= 1.5 && off.y.abs() <= 1.5, "{seen}: {off:?}");
            }
        }
    }
}

fn masks(commands: Vec<Command>) -> Vec<Command> {
    commands
        .into_iter()
        .filter(|command| matches!(command, Command::Mask { .. }))
        .collect()
}

fn toggle_glyphs(rect: Rect, label: &str) -> Vec<Command> {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| ui.toggle(ID, rect, label, false));
    masks(rig.commands)
}

fn label_glyphs(room: Rect, label: &str) -> Vec<Command> {
    let mut rig = Rig::new(|x| Point::new(x, 0.0));
    rig.play("", |ui| {
        ui.label(room, label, TEXT_12.medium(), TEXT_SECONDARY, Align::Center)
    });
    masks(rig.commands)
}

#[test]
fn a_toggle_keeps_12_pixels_beside_its_label_or_a_quarter_of_its_width_when_that_is_less() {
    let widths = [
        (26.0, 6.5),
        (40.0, 10.0),
        (48.0, 12.0),
        (64.0, 12.0),
        (148.0, 12.0),
    ];
    for (width, margin) in widths {
        let rect = Rect::new(10.0, 10.0, width, 26.0);
        let room = Rect::new(rect.x + margin, rect.y, width - 2.0 * margin, rect.height);
        for label in [LONG_LABEL, "M"] {
            let drawn = toggle_glyphs(rect, label);
            assert!(!drawn.is_empty(), "{label} in {width}");
            assert_eq!(drawn, label_glyphs(room, label), "{label} in {width}");
        }
    }
}
