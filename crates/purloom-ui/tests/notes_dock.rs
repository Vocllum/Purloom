mod chrome_rig;

use chrome_rig::{audio_view, Rig};
use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{
    DOCK_TALL, SPACE_1, SPACE_2, SPACE_3, SURFACE_PANEL, TEXT_11, TEXT_13, TEXT_PRIMARY,
    TEXT_SECONDARY, TRACK_INSTRUMENTS,
};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    shell_layout_for, ArrangementState, AutomationView, DeviceMode, DevicesView, DockAction,
    DockBody, DockView, NoteAction, NotesTool, NotesTools, NotesView, PageView, PagesView,
    ShellAction, ShellOutput, ShellParts, ShellState, ShellView, StartView, StatusView, StripView,
    TransportView, WaveLook,
};
use purloom_ui::{Align, Event, Icon, Modifiers, TextSystem, Ui, WidgetId};

const AREA: Rect = Rect::new(0.0, 0.0, 368.0, 400.0);
const TITLE: &str = "Notes - Synth";

fn notes(tool: NotesTool) -> DockBody<'static> {
    DockBody::Notes(NotesView {
        notes: &[],
        clip: (0, 3_840),
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 7_680.0,
        meters: &[],
        grid_step: 240,
        playhead: None,
        color: TRACK_INSTRUMENTS,
        hint: None,
        tools: NotesTools {
            tool,
            snap_enabled: true,
            default_length: None,
        },
    })
}

fn shell_view(body: DockBody<'_>) -> ShellView<'_> {
    ShellView {
        strip: StripView {
            menus: &[],
            project: "Song",
            dirty: false,
            pins: &[],
        },
        page: PageView::Start(StartView {
            opening: None,
            primary_key: "Ctrl",
        }),
        pages: None,
        inspector: None,
        browser: None,
        transport: None,
        dock: Some(DockView {
            title: TITLE,
            color: TRACK_INSTRUMENTS,
            body,
            height: 220.0,
            expanded: false,
        }),
        status: StatusView {
            project: "Song",
            busy: None,
            progress: None,
            cancelable: false,
            message: None,
            audio: None,
        },
    }
}

fn shell(ui: &mut Ui, state: &mut ShellState, body: DockBody<'_>) -> ShellOutput {
    ui.shell(
        AREA,
        &shell_view(body),
        state,
        &mut ArrangementState::default(),
    )
}

fn buttons(scene: &Scene, line_y: f32) -> Vec<(Rect, Color)> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Gradient { rect, bottom, .. } if rect.y == line_y && rect.height == 24.0 => {
                Some((*rect, *bottom))
            }
            _ => None,
        })
        .collect()
}

fn title_masks(scene: &Scene, rect: Rect) -> Vec<Command> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask { x, y, color, .. }
                if *color == TEXT_PRIMARY && rect.contains(Point::new(*x as f32, *y as f32)) =>
            {
                Some(command.clone())
            }
            _ => None,
        })
        .collect()
}

fn icon_paths(scene: &Scene, rect: Rect) -> Vec<Command> {
    scene
        .commands()
        .iter()
        .filter(|command| match command {
            Command::Line { from, to, .. } => rect.contains(*from) && rect.contains(*to),
            Command::Polygon { points, .. } => points.iter().all(|point| rect.contains(*point)),
            _ => false,
        })
        .cloned()
        .collect()
}

#[test]
fn the_narrow_notes_dock_draws_and_switches_tools_and_uses_the_hovered_tool_as_its_title() {
    let mut rig = Rig::sized((368, 400));
    let mut labels = Rig::sized((368, 400));
    let mut state = ShellState::default();
    let mut active = NotesTool::Draw;
    let (output, scene) = rig.frame(&[], |ui| shell(ui, &mut state, notes(active)));
    assert_eq!(output.layout.dock.width, 368.0);
    let y = output.layout.dock.y + 8.0;
    let title = Rect::new(26.0, y, 186.0, 24.0);
    let expected_buttons = [220.0, 248.0, 276.0, 304.0, 332.0].map(|x| Rect::new(x, y, 24.0, 24.0));
    let drawn = buttons(&scene, y);
    assert_eq!(
        drawn.iter().map(|(rect, _)| *rect).collect::<Vec<_>>(),
        expected_buttons
    );
    let is_lit = |bottom: Color| bottom.b > bottom.r;
    let active_flags = |scene: &Scene| {
        buttons(scene, y)
            .into_iter()
            .map(|(_, bottom)| is_lit(bottom))
            .collect::<Vec<_>>()
    };
    assert_eq!(active_flags(&scene), [false, true, false, false, false]);

    let mut expected_title = |text| {
        let (_, scene) = labels.frame(&[], |ui| {
            ui.label(title, text, TEXT_13.medium(), TEXT_PRIMARY, Align::Start)
        });
        let masks = title_masks(&scene, title);
        assert!(!masks.is_empty());
        masks
    };
    assert_eq!(title_masks(&scene, title), expected_title(TITLE));
    let mut icons = Rig::sized((368, 400));
    for (index, icon) in [Icon::Pointer, Icon::Pencil, Icon::Eraser]
        .into_iter()
        .enumerate()
    {
        let rect = expected_buttons[index];
        let (_, reference) = icons.frame(&[], |ui| {
            ui.icon_toggle(WidgetId::new("test.icon"), rect, icon, index == 1)
        });
        let paths = icon_paths(&scene, rect);
        assert!(!paths.is_empty());
        assert_eq!(paths, icon_paths(&reference, rect));
    }

    let choices = [
        (NotesTool::Select, "Select"),
        (NotesTool::Draw, "Draw"),
        (NotesTool::Erase, "Erase"),
    ];
    for (index, (tool, name)) in choices.into_iter().enumerate() {
        let at = expected_buttons[index].center();
        let (_, hovered) = rig.frame(&[Event::PointerMoved(at)], |ui| {
            shell(ui, &mut state, notes(active))
        });
        assert_eq!(title_masks(&hovered, title), expected_title(name));
        assert!(!rig.ui.keeps_focus_at(at));
        let field = WidgetId::new("test.focused.field");
        rig.ui.focus(field);
        let events = [
            Event::PointerPressed {
                at,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at },
        ];
        let (clicked, _) = rig.frame(&events, |ui| shell(ui, &mut state, notes(active)));
        assert_eq!(
            clicked.actions,
            [ShellAction::Dock(DockAction::Notes(NoteAction::SetTool {
                tool
            }))]
        );
        assert_eq!(rig.ui.focused(), None);

        active = tool;
        let (_, away) = rig.frame(&[Event::PointerLeft], |ui| {
            shell(ui, &mut state, notes(active))
        });
        let mut flags = [false; 5];
        flags[index] = true;
        assert_eq!(active_flags(&away), flags);
        assert_eq!(title_masks(&away, title), expected_title(TITLE));
    }

    for (button, action) in [
        (expected_buttons[3], DockAction::Expand),
        (expected_buttons[4], DockAction::Close),
    ] {
        let output = rig.click(button.center(), |ui| shell(ui, &mut state, notes(active)));
        assert_eq!(output.actions, [ShellAction::Dock(action)]);
    }
}

#[test]
fn other_docks_only_draw_the_original_header_buttons() {
    let mut rig = Rig::sized((368, 400));
    let wave = WaveLook::Absent;
    let audio = DockBody::Audio(audio_view(&[], &wave, false));
    let automation = DockBody::Automation(AutomationView {
        targets: &[],
        lane: None,
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 7_680.0,
        meters: &[],
        grid_step: 240,
        playhead: None,
        color: TRACK_INSTRUMENTS,
    });
    let devices = DockBody::Devices(DevicesView {
        mode: DeviceMode::Panel,
        graph: None,
        layout: None,
        grid: None,
        can_edit: false,
        color: TRACK_INSTRUMENTS,
        rack: WidgetId::new("test.rack"),
        chain: &[],
        name: "",
        enabled: false,
        position: (0, 0),
        controls: &[],
        presets: &[],
        empty: None,
    });
    for body in [audio, automation, devices] {
        let mut state = ShellState::default();
        let (output, scene) = rig.frame(&[Event::PointerLeft], |ui| shell(ui, &mut state, body));
        let y = output.layout.dock.y + 8.0;
        let controls = buttons(&scene, y);
        assert_eq!(
            controls.iter().map(|(rect, _)| *rect).collect::<Vec<_>>(),
            [
                Rect::new(304.0, y, 24.0, 24.0),
                Rect::new(332.0, y, 24.0, 24.0)
            ]
        );
        assert!(rig
            .click(Point::new(260.0, y + 12.0), |ui| shell(
                ui, &mut state, body
            ))
            .actions
            .is_empty());
        for ((rect, _), action) in controls
            .into_iter()
            .zip([DockAction::Expand, DockAction::Close])
        {
            assert_eq!(
                rig.click(rect.center(), |ui| shell(ui, &mut state, body))
                    .actions,
                [ShellAction::Dock(action)]
            );
        }
    }
}

fn help_plate(scene: &Scene) -> Option<(Rect, Rect)> {
    let mut clips: Vec<Rect> = Vec::new();
    for command in scene.commands() {
        match command {
            Command::PushClip(rect) => {
                clips.push(clips.last().map_or(*rect, |clip| clip.intersect(*rect)))
            }
            Command::PopClip => {
                clips.pop();
            }
            Command::Rect { rect, color, .. } if *color == SURFACE_PANEL.with_alpha(0.94) => {
                return Some((*rect, *clips.last().expect("clipped help plate")));
            }
            _ => {}
        }
    }
    None
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

#[test]
fn notes_tool_help_fits_the_minimum_window_with_transport_and_pages() {
    let screen = Rect::new(0.0, 0.0, 640.0, 400.0);
    let dock = shell_layout_for(
        screen,
        ShellParts {
            transport: true,
            pages: true,
            browser: true,
            dock: Some(DOCK_TALL),
            ..ShellParts::default()
        },
    )
    .dock;
    let work_area = Rect::new(dock.x, screen.y, dock.width, screen.height);
    let mut rig = Rig::sized((640, 400));
    let mut state = ShellState::default();
    let mut view = shell_view(notes(NotesTool::Draw));
    view.pages = Some(PagesView {
        pages: &["Arrange", "Mixer", "Launcher"],
        current: 0,
        details: &[],
        browser: true,
    });
    view.transport = Some(TransportView {
        playing: false,
        can_play: true,
        looping: false,
        follow: true,
        snap: true,
        position: "1.1.1",
        tempo: "120",
        signature: "4/4",
        signature_editable: true,
        project_generation: 1,
        grid: "1/16",
        grid_auto: true,
        can_undo: false,
        can_redo: false,
        level_db: None,
        record: Default::default(),
    });
    let mut draw = |ui: &mut Ui| {
        ui.shell(
            work_area,
            &view,
            &mut state,
            &mut ArrangementState::default(),
        )
    };
    let (output, idle) = rig.frame(&[], &mut draw);
    assert_eq!(output.layout.dock, dock);
    let layout = output.notes.expect("the dock's notes output").layout;
    assert_eq!(layout.grid.height, 39.0);
    assert!(help_plate(&idle).is_none());

    let tools = [
        (
            232.0,
            "Select: drag to select notes. Double-click to add one.",
            true,
        ),
        (
            260.0,
            "Draw: click to add a note, drag to move it, right-click a note to erase it.",
            true,
        ),
        (
            288.0,
            "Erase: click or drag over notes to erase them.",
            false,
        ),
    ];
    let mut text = TextSystem::bundled();
    for (x, message, snaps) in tools {
        let at = Point::new(x, dock.y + 20.0);
        let (_, scene) = rig.frame(&[Event::PointerMoved(at)], &mut draw);
        let (plate, clip) = help_plate(&scene).expect("the hovered tool's help plate");
        assert!(inside(plate, clip));
        assert!(plate.y >= layout.grid.y && plate.bottom() <= layout.lane.bottom());

        let width = layout.grid.width - 2.0 * (SPACE_3 + SPACE_2);
        let mut reference = Scene::new(640, 400, SURFACE_PANEL);
        let help = text.layout(message, TEXT_11, Some(width));
        let origin = Point::new(plate.x + SPACE_2, plate.y + SPACE_1);
        text.draw(&mut reference, &help, origin, TEXT_PRIMARY);
        if snaps {
            let snap = text.layout("Hold Shift to invert snapping.", TEXT_11, Some(width));
            text.draw(
                &mut reference,
                &snap,
                Point::new(origin.x, origin.y + help.height()),
                TEXT_SECONDARY,
            );
        }
        let marks: Vec<_> = scene
            .commands()
            .iter()
            .filter(|command| match command {
                Command::Mask { x, y, color, .. } => {
                    (*color == TEXT_PRIMARY || *color == TEXT_SECONDARY)
                        && plate.contains(Point::new(*x as f32, *y as f32))
                }
                _ => false,
            })
            .cloned()
            .collect();
        assert!(!reference.commands().is_empty());
        assert_eq!(marks.as_slice(), reference.commands());
    }
}

#[test]
fn a_help_plate_overhanging_its_clip_by_one_pixel_on_any_side_is_not_inside_it() {
    let mut rig = Rig::sized((368, 400));
    let mut state = ShellState::default();
    let (output, _) = rig.frame(&[], |ui| shell(ui, &mut state, notes(NotesTool::Draw)));
    let at = Point::new(260.0, output.layout.dock.y + 20.0);
    let (_, scene) = rig.frame(&[Event::PointerMoved(at)], |ui| {
        shell(ui, &mut state, notes(NotesTool::Draw))
    });
    let (plate, clip) = help_plate(&scene).expect("the hovered tool's help plate");
    assert!(inside(plate, clip));

    let (left, top) = (clip.x - 1.0, clip.y - 1.0);
    let (right, bottom) = (clip.right() + 1.0, clip.bottom() + 1.0);
    let overhangs = [
        Rect::new(left, plate.y, plate.right() - left, plate.height),
        Rect::new(plate.x, top, plate.width, plate.bottom() - top),
        Rect::new(plate.x, plate.y, right - plate.x, plate.height),
        Rect::new(plate.x, plate.y, plate.width, bottom - plate.y),
    ];
    for overhang in overhangs {
        assert!(!inside(overhang, clip));
    }
}
