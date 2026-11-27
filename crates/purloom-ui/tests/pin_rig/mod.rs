#![allow(dead_code)]

use purloom_gfx::{Color, Command, Point, Rect, Scene};
use purloom_ui::theme::{MENU_STRIP_HEIGHT, TEXT_13};
use purloom_ui::views::{
    ArrangementState, MenuTitle, PageView, PinAction, PinButton, PinGlyph, RecordView, ShellAction,
    ShellOutput, ShellState, ShellView, StartView, StatusView, StripView, TransportView,
};
use purloom_ui::{Button, Event, Icon, MenuItem, Modifiers, TextSystem, Ui};

use crate::chrome_rig::{at, press, Rig};

pub const HEIGHT: u32 = 400;
pub const CELL: f32 = 24.0;
pub const STEP: f32 = 28.0;
pub const TOP: f32 = 3.0;
pub const TITLES: [&str; 4] = ["File", "Edit", "Add", "View"];

pub struct Config {
    pub width: f32,
    pub project: &'static str,
    pub dirty: bool,
    pub pins: Vec<PinButton<'static>>,
    pub menus: Vec<MenuTitle>,
    pub transport: bool,
}

pub struct Bar {
    pub rig: Rig,
    pub state: ShellState,
    pub config: Config,
}

fn item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }
}

fn menus() -> Vec<MenuTitle> {
    TITLES
        .iter()
        .map(|label| MenuTitle {
            label: (*label).to_owned(),
            items: ["One", "Two", "Three"].map(item).to_vec(),
        })
        .collect()
}

pub fn pin(label: &'static str, shortcut: Option<&'static str>, icon: Icon) -> PinButton<'static> {
    PinButton {
        label,
        shortcut,
        glyph: PinGlyph::Icon(icon),
        enabled: true,
        on: None,
    }
}

pub fn defaults() -> Vec<PinButton<'static>> {
    vec![
        pin("Undo", Some("Ctrl+Z"), Icon::Undo),
        pin("Redo", Some("Ctrl+Shift+Z"), Icon::Redo),
        pin("Save", Some("Ctrl+S"), Icon::Save),
        pin("Import audio\u{2026}", None, Icon::Import),
        pin("Add audio track", None, Icon::AddTrack),
        pin("Zoom to fit", None, Icon::ZoomFit),
    ]
}

pub fn numbered(count: usize) -> Vec<PinButton<'static>> {
    (0..count)
        .map(|index| {
            let label: &'static str = Box::leak(format!("Command {index}").into_boxed_str());
            let shortcut = (index % 2 == 0).then(|| {
                let keys: &'static str = Box::leak(format!("Ctrl+{index}").into_boxed_str());
                keys
            });
            pin(label, shortcut, Icon::Plus)
        })
        .collect()
}

pub fn titles_right() -> f32 {
    let mut text = TextSystem::bundled();
    TITLES
        .iter()
        .map(|title| text.layout(title, TEXT_13, None).width() + 24.0)
        .sum()
}

pub fn title_cell(index: usize) -> Rect {
    let mut text = TextSystem::bundled();
    let mut x = 0.0;
    for (at, title) in TITLES.iter().enumerate() {
        let width = text.layout(title, TEXT_13, None).width() + 24.0;
        if at == index {
            return Rect::new(x, 0.0, width, MENU_STRIP_HEIGHT);
        }
        x += width;
    }
    Rect::new(x, 0.0, 0.0, MENU_STRIP_HEIGHT)
}

pub fn cell(width: f32, shown: usize, index: usize) -> Rect {
    let left = width - 12.0 - (STEP * shown as f32 - 4.0);
    Rect::new(left + STEP * index as f32, TOP, CELL, CELL)
}

pub fn center(rect: Rect) -> (f32, f32) {
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

pub fn transport<'a>() -> TransportView<'a> {
    TransportView {
        playing: false,
        can_play: true,
        looping: false,
        follow: true,
        snap: true,
        position: "1.1.1",
        tempo: "120",
        signature: "4/4",
        signature_editable: true,
        project_generation: 7,
        grid: "1/16",
        grid_auto: true,
        can_undo: true,
        can_redo: true,
        level_db: Some([-12.0, -9.0]),
        record: RecordView::default(),
    }
}

impl Config {
    pub fn draw(&self, ui: &mut Ui, state: &mut ShellState) -> ShellOutput {
        let view = ShellView {
            strip: StripView {
                menus: &self.menus,
                project: self.project,
                dirty: self.dirty,
                pins: &self.pins,
            },
            page: PageView::Start(StartView {
                opening: None,
                primary_key: "Ctrl",
            }),
            pages: None,
            inspector: None,
            browser: None,
            transport: self.transport.then(transport),
            dock: None,
            status: StatusView {
                project: self.project,
                busy: None,
                progress: None,
                cancelable: false,
                message: None,
                audio: None,
            },
        };
        let area = Rect::new(0.0, 0.0, self.width, HEIGHT as f32);
        ui.shell(area, &view, state, &mut ArrangementState::default())
    }
}

impl Bar {
    pub fn unprimed(width: f32, pins: Vec<PinButton<'static>>) -> Self {
        Self {
            rig: Rig::sized((width as u32, HEIGHT)),
            state: ShellState::default(),
            config: Config {
                width,
                project: "Song",
                dirty: false,
                pins,
                menus: menus(),
                transport: false,
            },
        }
    }

    pub fn new(width: f32, pins: Vec<PinButton<'static>>) -> Self {
        let mut bar = Self::unprimed(width, pins);
        bar.idle();
        bar
    }

    pub fn frame(&mut self, events: &[Event]) -> (ShellOutput, Scene) {
        let Self { rig, state, config } = self;
        rig.frame(events, |ui| config.draw(ui, state))
    }

    pub fn idle(&mut self) -> Scene {
        self.frame(&[]).1
    }

    pub fn hover(&mut self, x: f32, y: f32) -> Scene {
        self.frame(&[Event::PointerMoved(at(x, y))]).1
    }

    pub fn click(&mut self, x: f32, y: f32) -> Vec<ShellAction> {
        self.hover(x, y);
        let modifiers = Modifiers::default();
        let tap = [
            Event::PointerPressed {
                at: at(x, y),
                modifiers,
            },
            Event::PointerReleased { at: at(x, y) },
        ];
        self.frame(&tap).0.actions
    }

    pub fn right_click(&mut self, x: f32, y: f32) -> Vec<ShellAction> {
        self.hover(x, y);
        let modifiers = Modifiers::default();
        let tap = [
            Event::ButtonPressed {
                button: Button::Secondary,
                at: at(x, y),
                modifiers,
            },
            Event::ButtonReleased {
                button: Button::Secondary,
                at: at(x, y),
            },
        ];
        self.frame(&tap).0.actions
    }

    pub fn key(&mut self, key: purloom_ui::Key) -> Vec<ShellAction> {
        self.frame(&[press(key)]).0.actions
    }

    pub fn click_cell(&mut self, shown: usize, index: usize) -> Vec<ShellAction> {
        let (x, y) = center(cell(self.config.width, shown, index));
        self.click(x, y)
    }
}

pub fn pin_actions(actions: &[ShellAction]) -> Vec<PinAction> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShellAction::Pin(pin) => Some(*pin),
            _ => None,
        })
        .collect()
}

pub fn faces(scene: &Scene) -> Vec<(Rect, Color, Color)> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Gradient {
                rect, top, bottom, ..
            } if rect.y == TOP && rect.width == CELL && rect.height == CELL => {
                Some((*rect, *top, *bottom))
            }
            _ => None,
        })
        .collect()
}

pub fn masks_in(scene: &Scene, area: Rect) -> Vec<Command> {
    scene
        .commands()
        .iter()
        .filter(|command| match command {
            Command::Mask { x, y, .. } => area.contains(Point::new(*x as f32, *y as f32)),
            _ => false,
        })
        .cloned()
        .collect()
}

pub fn strip_area(width: f32) -> Rect {
    Rect::new(0.0, 0.0, width, MENU_STRIP_HEIGHT)
}
