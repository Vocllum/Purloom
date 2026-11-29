use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{CONTROL_STANDARD, SPACE_2, SPACE_3, TEXT_13, TEXT_PRIMARY};
use purloom_ui::{Button, Event, ImeEvent, Key, Modifiers, TextSystem, Ui};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{DeviceId, ElementState, Ime, Modifiers as WinitModifiers, MouseButton};
use winit::event::{MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, NativeKeyCode};
use winit::keyboard::{PhysicalKey, SmolStr};

use super::{Geometry, Shell, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::export::tests::Dir;
use crate::lifecycle::{create_project, Generation};
use crate::studio::{Services, Studio};
use crate::{Content, KeyInput, WindowArgs, Workbench};

const DEVICE: DeviceId = DeviceId::dummy();

struct ShellFixture {
    shell: Shell,
    completed: Receiver<()>,
    replacement: PathBuf,
    _root: Dir,
}

impl ShellFixture {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("purloom-shell-{}-{tag}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let root = Dir(path);
        let original = root.0.join("A");
        let replacement = root.0.join("B");
        create_project(&original).unwrap();
        create_project(&replacement).unwrap();

        let (sender, completed) = mpsc::channel();
        let mut services = Services::headless();
        services.wake = Arc::new(move || {
            let _ = sender.send(());
        });
        let studio = Studio::open_folder(&original, services).unwrap();
        let content = Content::Workbench(Box::new(Workbench::from_studio(studio)));
        let args = WindowArgs {
            folder: None,
            device_chain: false,
            frames: None,
            exit: false,
        };
        let shell = Shell::new(content, Ui::new(TextSystem::bundled()), &args);
        Self {
            shell,
            completed,
            replacement,
            _root: root,
        }
    }

    fn workbench(&self) -> &Workbench {
        let Content::Workbench(workbench) = &self.shell.content else {
            panic!("expected the workbench");
        };
        workbench
    }

    fn wait_for_open_completion(&mut self) -> Generation {
        let original = self.workbench().studio().generation();
        assert_eq!(self.completed.try_recv(), Err(mpsc::TryRecvError::Empty));
        let Content::Workbench(workbench) = &mut self.shell.content else {
            panic!("expected the workbench");
        };
        workbench.open_in_background(self.replacement.clone());
        assert!(workbench.studio().jobs().opening);
        self.completed
            .recv_timeout(Duration::from_secs(90))
            .expect("open worker wake");
        assert_eq!(self.workbench().studio().generation(), original);
        original
    }

    fn assert_replaced(&self, original: Generation) {
        assert_ne!(self.workbench().studio().generation(), original);
        assert!(!self.workbench().studio().jobs().opening);
        assert_eq!(self.workbench().folder(), self.replacement.as_path());
    }

    fn workbench_mut(&mut self) -> &mut Workbench {
        let Content::Workbench(workbench) = &mut self.shell.content else {
            panic!("expected the workbench");
        };
        workbench
    }

    fn render(&mut self) {
        self.shell.pull_input();
        self.shell.render(&geometry()).unwrap();
    }

    fn draw(&mut self) -> Scene {
        self.shell.pull_input();
        self.shell.compose(&geometry())
    }

    fn click_settled(&mut self, at: Point) {
        self.shell.translator.window_event(&moved(at));
        self.render();
        for state in [ElementState::Pressed, ElementState::Released] {
            self.shell
                .translator
                .window_event(&mouse(state, MouseButton::Left));
        }
        self.render();
        self.render();
    }

    fn open_browser(&mut self) -> Rect {
        assert!(self.workbench_mut().run_menu_item("View", "Browser"));
        self.render();
        let browser =
            purloom_ui::views::dock_body(self.workbench().last_frame().unwrap().layout.browser);
        assert!(browser.width > 2.0 * SPACE_3);
        Rect::new(
            browser.x + SPACE_3,
            browser.y + 2.0 * SPACE_2 + TEXT_13.line_height,
            browser.width - 2.0 * SPACE_3,
            CONTROL_STANDARD,
        )
    }

    fn query_matches(&self) -> Vec<&str> {
        let entries = self.workbench().browser_entries();
        entries.iter().map(|entry| entry.name.as_str()).collect()
    }
}

fn geometry() -> Geometry {
    Geometry {
        physical: PhysicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT),
        scale: 1.0,
        logical: (WINDOW_WIDTH, WINDOW_HEIGHT),
    }
}

fn moved(at: Point) -> WindowEvent {
    WindowEvent::CursorMoved {
        device_id: DEVICE,
        position: PhysicalPosition::new(f64::from(at.x), f64::from(at.y)),
    }
}

fn mouse(state: ElementState, button: MouseButton) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DEVICE,
        state,
        button,
    }
}

fn click(shell: &mut Shell, at: Point) {
    for event in [
        moved(at),
        mouse(ElementState::Pressed, MouseButton::Left),
        mouse(ElementState::Released, MouseButton::Left),
    ] {
        shell.translator.window_event(&event);
    }
}

fn tap(shell: &mut Shell, logical: WinitKey, text: Option<&str>) {
    let mut key = KeyInput {
        unmodified: logical.clone(),
        logical,
        physical: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
        text: text.map(SmolStr::new),
        pressed: true,
        repeat: false,
    };
    shell.translator.key(&key, false);
    key.pressed = false;
    shell.translator.key(&key, false);
}

fn type_letters(shell: &mut Shell, letters: &str) {
    for letter in letters.chars() {
        let letter = letter.to_string();
        let logical = WinitKey::Character(SmolStr::new(letter.as_str()));
        tap(shell, logical, Some(letter.as_str()));
    }
}

fn shows_preedit(scene: &Scene, query: Rect) -> bool {
    scene.commands().iter().any(|command| {
        matches!(command, Command::Rect { rect, color, .. }
            if *color == TEXT_PRIMARY && rect.height == 1.0 && rect.width > 2.0
                && query.contains(rect.center()))
    })
}

fn queue_mixed_input(shell: &mut Shell) -> Vec<Event> {
    let at = Point::new(30.0, 20.0);
    let modifiers = Modifiers::default();
    let preedit = "あ".to_owned();
    let committed = "亜".to_owned();
    let wav = PathBuf::from("pending.wav");
    click(shell, at);
    for event in [
        mouse(ElementState::Pressed, MouseButton::Right),
        mouse(ElementState::Released, MouseButton::Right),
        WindowEvent::MouseWheel {
            device_id: DEVICE,
            delta: MouseScrollDelta::LineDelta(1.0, -2.0),
            phase: TouchPhase::Moved,
        },
        WindowEvent::Ime(Ime::Enabled),
        WindowEvent::Ime(Ime::Preedit(preedit.clone(), None)),
        WindowEvent::Ime(Ime::Preedit(String::new(), None)),
        WindowEvent::Ime(Ime::Commit(committed.clone())),
        WindowEvent::Ime(Ime::Disabled),
        WindowEvent::HoveredFile(wav.clone()),
        WindowEvent::HoveredFileCancelled,
        WindowEvent::DroppedFile(wav.clone()),
    ] {
        shell.translator.window_event(&event);
    }
    let mut key = KeyInput {
        logical: WinitKey::Character("a".into()),
        unmodified: WinitKey::Character("a".into()),
        physical: PhysicalKey::Code(KeyCode::KeyA),
        text: Some("a".into()),
        pressed: true,
        repeat: false,
    };
    shell.translator.key(&key, false);
    key.pressed = false;
    shell.translator.key(&key, false);

    vec![
        Event::PointerMoved(at),
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
        Event::ButtonPressed {
            button: Button::Secondary,
            at,
            modifiers,
        },
        Event::ButtonReleased {
            button: Button::Secondary,
            at,
        },
        Event::Wheel {
            at,
            dx: 1.0,
            dy: -2.0,
            modifiers,
        },
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit {
            text: preedit,
            cursor: None,
        }),
        Event::Ime(ImeEvent::Preedit {
            text: String::new(),
            cursor: None,
        }),
        Event::Ime(ImeEvent::Commit(committed)),
        Event::Ime(ImeEvent::Disabled),
        Event::FilesHovered(vec![wav.clone()]),
        Event::FilesCancelled,
        Event::FilesDropped(vec![wav]),
        Event::Key {
            key: Key::A,
            pressed: true,
            repeat: false,
            modifiers,
        },
        Event::Text("a".to_owned()),
        Event::Key {
            key: Key::A,
            pressed: false,
            repeat: false,
            modifiers,
        },
    ]
}

fn ime_state() -> [Event; 3] {
    [
        Event::Ime(ImeEvent::Enabled),
        Event::Ime(ImeEvent::Preedit {
            text: String::new(),
            cursor: None,
        }),
        Event::Ime(ImeEvent::Disabled),
    ]
}

#[test]
fn replacement_cuts_the_shell_buffer_between_old_and_new_input() {
    let mut fixture = ShellFixture::new("mixed-input");
    let old = queue_mixed_input(&mut fixture.shell);
    assert!(!fixture.shell.poll_content().exit);
    assert_eq!(fixture.shell.events, old);

    let generation = fixture.wait_for_open_completion();
    for event in [
        WindowEvent::Focused(false),
        moved(Point::new(90.0, 70.0)),
        WindowEvent::ModifiersChanged(WinitModifiers::from(ModifiersState::SHIFT)),
        WindowEvent::CursorLeft { device_id: DEVICE },
        WindowEvent::ModifiersChanged(WinitModifiers::from(ModifiersState::empty())),
    ] {
        fixture.shell.translator.window_event(&event);
    }
    assert!(!fixture.shell.poll_content().exit);
    fixture.assert_replaced(generation);
    let window_state = [
        Event::Focus(false),
        Event::ModifiersChanged(Modifiers {
            shift: true,
            ..Modifiers::default()
        }),
        Event::PointerLeft,
        Event::ModifiersChanged(Modifiers::default()),
    ];
    let survivors: Vec<Event> = ime_state().into_iter().chain(window_state).collect();
    assert_eq!(fixture.shell.events, survivors);
    assert_eq!(
        fixture.workbench().status_message().as_deref(),
        Some("The project changed, so the dropped file was not imported. Drop it again.")
    );

    let new = queue_mixed_input(&mut fixture.shell);
    assert!(!fixture.shell.poll_content().exit);
    let expected: Vec<_> = survivors.into_iter().chain(new).collect();
    assert_eq!(fixture.shell.events, expected);
}

#[test]
fn a_whole_click_buffered_over_the_old_snap_cannot_click_the_replacement() {
    let mut fixture = ShellFixture::new("snap");
    fixture.render();
    let transport = fixture.workbench().last_frame().unwrap().layout.transport;
    let snap = Point::new(transport.x + 785.0, transport.center().y);
    let generation = fixture.wait_for_open_completion();
    click(&mut fixture.shell, snap);
    assert!(!fixture.shell.poll_content().exit);
    fixture.assert_replaced(generation);

    let before = fixture.workbench().studio().editor().snap.enabled;
    fixture.render();
    assert_eq!(
        fixture.workbench().studio().editor().snap.enabled,
        before,
        "the click buffered over A toggled Snap in B"
    );
    assert!(!fixture.shell.ui.is_dragging());

    click(&mut fixture.shell, snap);
    fixture.render();
    assert_eq!(fixture.workbench().studio().editor().snap.enabled, !before);
}

#[test]
fn close_that_completes_replacement_discards_both_shell_queues() {
    let mut fixture = ShellFixture::new("close");
    let old = queue_mixed_input(&mut fixture.shell);
    assert!(!fixture.shell.poll_content().exit);
    assert_eq!(fixture.shell.events, old);
    let generation = fixture.wait_for_open_completion();
    let fresh = Point::new(60.0, 50.0);
    fixture
        .shell
        .translator
        .window_event(&moved(Point::new(90.0, 70.0)));
    assert!(!fixture.shell.close_content());
    fixture.assert_replaced(generation);

    fixture.shell.translator.window_event(&moved(fresh));
    fixture.shell.pull_input();
    let expected: Vec<Event> = ime_state()
        .into_iter()
        .chain([Event::PointerMoved(fresh)])
        .collect();
    assert_eq!(fixture.shell.events, expected);
}

#[test]
fn replacement_clears_the_composition_of_a_field_that_keeps_focus() {
    let cancels = [
        (
            "empty-preedit",
            vec![
                Ime::Preedit("stale".to_owned(), None),
                Ime::Preedit(String::new(), None),
                Ime::Commit("stale".to_owned()),
            ],
        ),
        (
            "disabled",
            vec![Ime::Preedit("stale".to_owned(), None), Ime::Disabled],
        ),
    ];
    for (tag, queued) in cancels {
        let mut fixture = ShellFixture::new(&format!("preedit-{tag}"));
        fixture.render();
        let query = fixture.open_browser();
        fixture.click_settled(query.center());
        type_letters(&mut fixture.shell, "basicz");
        fixture.render();
        fixture.render();
        assert!(fixture.query_matches().is_empty());
        let field = fixture.shell.ui.ime_request().unwrap().field;
        assert_eq!(fixture.shell.ui.focused(), Some(field));

        fixture
            .shell
            .translator
            .window_event(&WindowEvent::Ime(Ime::Preedit("old".to_owned(), None)));
        assert!(shows_preedit(&fixture.draw(), query));

        let generation = fixture.wait_for_open_completion();
        for event in queued {
            fixture
                .shell
                .translator
                .window_event(&WindowEvent::Ime(event));
        }
        assert!(!fixture.shell.poll_content().exit);
        fixture.assert_replaced(generation);

        assert!(
            !shows_preedit(&fixture.draw(), query),
            "the composition of A is still drawn in B ({tag})"
        );
        assert_eq!(fixture.shell.ui.focused(), Some(field));
        assert_eq!(fixture.shell.ui.ime_request().unwrap().field, field);
        assert!(fixture.query_matches().is_empty());

        tap(
            &mut fixture.shell,
            WinitKey::Named(NamedKey::Backspace),
            None,
        );
        fixture.render();
        fixture.render();
        assert_eq!(
            fixture.query_matches(),
            ["Basic Synth"],
            "Backspace did not edit the search text in B ({tag})"
        );
    }
}
