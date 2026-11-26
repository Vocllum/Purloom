mod chrome_rig;

use chrome_rig::{audio_view, Rig};
use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{TEXT_13, TEXT_PRIMARY, TRACK_INSTRUMENTS};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    ArrangementState, DockAction, DockBody, DockView, NoteAction, NotesTool, NotesTools, NotesView,
    PageView, ShellAction, ShellOutput, ShellState, ShellView, StartView, StatusView, StripView,
    WaveLook,
};
use purloom_ui::{Align, Event, Modifiers, Ui, WidgetId};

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

fn shell(ui: &mut Ui, state: &mut ShellState, body: DockBody<'_>) -> ShellOutput {
    let view = ShellView {
        strip: StripView {
            menus: &[],
            project: "Song",
            dirty: false,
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
    };
    ui.shell(AREA, &view, state, &mut ArrangementState::default())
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
    let mut state = ShellState::default();
    let wave = WaveLook::Absent;
    let audio = DockBody::Audio(audio_view(&[], &wave, false));
    let (output, scene) = rig.frame(&[], |ui| shell(ui, &mut state, audio));
    assert_eq!(buttons(&scene, output.layout.dock.y + 8.0).len(), 2);
}
