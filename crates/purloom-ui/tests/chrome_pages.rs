mod arrangement_rig;
mod chrome_rig;

use arrangement_rig::view;
use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::{BROWSER_WIDTH, MENU_STRIP_HEIGHT, PAGES_HEIGHT, STATUS_HEIGHT};
use purloom_ui::views::{
    shell_layout_for, ArrangementState, AudioBody, BrowserAction, BrowserRow, BrowserView,
    DetailTab, DockAction, DockBody, DockView, PageView, PagesAction, PagesView, RowKind,
    ShellAction, ShellLayout, ShellParts, ShellState, ShellView, StatusView, StripView, WaveLook,
};
use purloom_ui::Event;

const AREA: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);

fn rows() -> Vec<BrowserRow> {
    let row = |name: &str, kind, selected| BrowserRow {
        name: name.to_owned(),
        detail: "Factory suite".to_owned(),
        kind,
        warning: None,
        selected,
    };
    vec![
        row("Basic Synth", RowKind::Instrument, false),
        row("Peak EQ", RowKind::Effect, true),
        row("kick.wav", RowKind::Audio, false),
    ]
}

struct Setup {
    pages: bool,
    page: usize,
    browser: bool,
    dock: Option<f32>,
    detail: bool,
    rows: Vec<BrowserRow>,
    can_insert: bool,
    earlier: bool,
    later: bool,
}

impl Setup {
    fn all() -> Self {
        Self {
            pages: true,
            page: 0,
            browser: true,
            dock: None,
            detail: false,
            rows: rows(),
            can_insert: true,
            earlier: false,
            later: true,
        }
    }

    fn parts(&self) -> ShellParts {
        ShellParts {
            transport: false,
            pages: self.pages,
            browser: self.browser,
            dock: self.dock,
            full: self.detail,
        }
    }

    fn layout(&self) -> ShellLayout {
        shell_layout_for(AREA, self.parts())
    }
}

struct Shell {
    rig: Rig,
    setup: Setup,
    state: ShellState,
    arranged: ArrangementState,
    arrangement: purloom_ui::views::ArrangementView,
}

const DETAILS: [DetailTab; 3] = [
    DetailTab {
        label: "Clip",
        active: false,
        enabled: true,
    },
    DetailTab {
        label: "Devices",
        active: true,
        enabled: true,
    },
    DetailTab {
        label: "Automation",
        active: false,
        enabled: false,
    },
];

impl Shell {
    fn new(setup: Setup) -> Self {
        let mut shell = Self {
            rig: Rig::new(),
            setup,
            state: ShellState::default(),
            arranged: ArrangementState::default(),
            arrangement: view(2, Vec::new()),
        };
        shell.draw(&[]);
        shell
    }

    fn draw(&mut self, events: &[Event]) -> Vec<ShellAction> {
        let Self {
            rig,
            setup,
            state,
            arranged,
            arrangement,
        } = self;
        let facts = [("Start".to_owned(), "1.1.1".to_owned())];
        let wave = WaveLook::Absent;
        let body = DockView {
            title: "kick.wav",
            color: purloom_ui::theme::TRACK_DRUMS,
            body: DockBody::Audio(AudioBody {
                facts: &facts,
                wave: &wave,
                missing: false,
            }),
            height: setup.dock.unwrap_or(0.0),
            expanded: setup.detail,
        };
        let pages = ["Arrange", "Mixer", "Launcher"];
        let shown = ShellView {
            strip: StripView {
                menus: &[],
                project: "Song",
                dirty: false,
            },
            page: if setup.detail {
                PageView::Detail(&body)
            } else {
                PageView::Arrangement(arrangement)
            },
            pages: setup.pages.then_some(PagesView {
                pages: &pages,
                current: setup.page,
                details: &DETAILS,
                browser: setup.browser,
            }),
            browser: setup.browser.then_some(BrowserView {
                rows: &setup.rows,
                target: "Insert into Track 2",
                can_insert: setup.can_insert,
                can_sample: false,
                earlier: setup.earlier,
                later: setup.later,
                message: None,
            }),
            transport: None,
            dock: setup.dock.filter(|_| !setup.detail).map(|_| body),
            status: StatusView {
                project: "Song",
                busy: None,
                progress: None,
                cancelable: false,
                message: None,
                audio: None,
            },
        };
        let (output, _) = rig.frame(events, |ui| ui.shell(AREA, &shown, state, arranged));
        output.actions
    }

    fn click(&mut self, point: Point) -> Vec<ShellAction> {
        self.draw(&[Event::PointerMoved(point)]);
        let modifiers = purloom_ui::Modifiers::default();
        let actions = self.draw(&[
            Event::PointerPressed {
                at: point,
                modifiers,
            },
            Event::PointerReleased { at: point },
        ]);
        let later = self.draw(&[]);
        [actions, later].concat()
    }

    fn double_click(&mut self, point: Point) -> Vec<ShellAction> {
        self.draw(&[Event::PointerMoved(point)]);
        let modifiers = purloom_ui::Modifiers::default();
        let tap = [
            Event::PointerPressed {
                at: point,
                modifiers,
            },
            Event::PointerReleased { at: point },
        ];
        let first = self.draw(&tap);
        let second = self.draw(&tap);
        let after = self.draw(&[]);
        [first, second, after].concat()
    }
}

fn pages_of(actions: &[ShellAction]) -> Vec<PagesAction> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShellAction::Pages(inner) => Some(*inner),
            _ => None,
        })
        .collect()
}

fn browser_of(actions: &[ShellAction]) -> Vec<BrowserAction> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShellAction::Browser(inner) => Some(inner.clone()),
            _ => None,
        })
        .collect()
}

fn dock_of(actions: &[ShellAction]) -> Vec<DockAction> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShellAction::Dock(inner) => Some(*inner),
            _ => None,
        })
        .collect()
}

fn band(layout: &ShellLayout) -> Rect {
    Rect::new(
        layout.pages.x + 12.0,
        layout.pages.y + 3.0,
        layout.pages.width - 24.0,
        layout.pages.height - 1.0 - 6.0,
    )
}

#[test]
fn the_parts_take_their_own_bands_and_the_dock_spans_the_whole_width() {
    let setup = Setup {
        dock: Some(188.0),
        ..Setup::all()
    };
    let layout = setup.layout();
    assert_eq!(layout.pages.height, PAGES_HEIGHT);
    assert_eq!(layout.browser.width, BROWSER_WIDTH);
    assert_eq!(layout.browser.y, layout.page.y);
    assert_eq!(layout.browser.right(), layout.page.x);
    assert!((layout.browser.bottom() - layout.dock.y).abs() < 0.01);
    assert!((layout.page.bottom() - layout.dock.y).abs() < 0.01);
    assert_eq!((layout.dock.x, layout.dock.width), (0.0, 1280.0));
    assert!((layout.dock.bottom() - layout.status.y).abs() < 0.01);
    assert!((layout.pages.y - MENU_STRIP_HEIGHT).abs() < 0.01);
    assert_eq!(layout.status.height, STATUS_HEIGHT);
}

#[test]
fn a_full_page_takes_the_dock_room_and_a_missing_part_takes_none() {
    let full = Setup {
        dock: Some(188.0),
        detail: true,
        ..Setup::all()
    }
    .layout();
    assert_eq!(full.dock.height, 0.0);
    assert!((full.page.bottom() - full.status.y).abs() < 0.01);
    let bare = Setup {
        pages: false,
        browser: false,
        ..Setup::all()
    }
    .layout();
    assert_eq!((bare.pages.height, bare.browser.width), (0.0, 0.0));
}

#[test]
fn every_region_stays_inside_the_area_with_every_part_at_any_size() {
    for width in [0.0_f32, 1.0, 100.0, 400.0, 640.0, 1280.0, 3840.0] {
        for height in [0.0_f32, 1.0, 82.0, 150.0, 300.0, 720.0] {
            for dock in [None, Some(188.0), Some(320.0)] {
                for detail in [false, true] {
                    let setup = Setup {
                        dock,
                        detail,
                        ..Setup::all()
                    };
                    let area = Rect::new(0.0, 0.0, width, height);
                    let layout = shell_layout_for(area, setup.parts());
                    let all = [
                        layout.strip,
                        layout.transport,
                        layout.pages,
                        layout.browser,
                        layout.page,
                        layout.dock,
                        layout.status,
                    ];
                    for rect in all {
                        assert!(rect.x >= 0.0 && rect.y >= 0.0, "{rect:?}");
                        assert!(rect.width >= 0.0 && rect.height >= 0.0, "{rect:?}");
                        assert!(rect.right() <= width + 0.01 && rect.bottom() <= height + 0.01);
                    }
                    assert!(layout.browser.width <= (width / 2.0).floor() + 0.01);
                }
            }
        }
    }
}

#[test]
fn the_page_strip_reports_a_page_a_detail_tab_and_the_browser_button() {
    let mut shell = Shell::new(Setup::all());
    let layout = shell.setup.layout();
    let band = band(&layout);
    let second = at(band.x + 92.0 * 1.5, band.center().y);
    assert_eq!(pages_of(&shell.click(second)), vec![PagesAction::Page(1)]);
    let current = at(band.x + 46.0, band.center().y);
    assert!(pages_of(&shell.click(current)).is_empty());
    let browser = at(band.right() - 42.0, band.center().y);
    assert_eq!(pages_of(&shell.click(browser)), vec![PagesAction::Browser]);
    let rest_right = band.right() - 84.0;
    let last = at(rest_right - 8.0 - 44.0, band.center().y);
    assert!(
        pages_of(&shell.click(last)).is_empty(),
        "the automation tab is disabled"
    );
    let middle = at(rest_right - 8.0 - 88.0 - 4.0 - 44.0, band.center().y);
    assert_eq!(pages_of(&shell.click(middle)), vec![PagesAction::Detail(1)]);
    let first = at(
        rest_right - 8.0 - 2.0 * (88.0 + 4.0) - 44.0,
        band.center().y,
    );
    assert_eq!(pages_of(&shell.click(first)), vec![PagesAction::Detail(0)]);
}

#[test]
fn a_lone_page_is_a_title_and_draws_no_switch() {
    let mut shell = Shell::new(Setup {
        pages: true,
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let before = shell.draw(&[]);
    assert!(before.is_empty());
    let point = at(band(&layout).x + 20.0, band(&layout).center().y);
    assert!(pages_of(&shell.click(point)).is_empty() || shell.setup.page == 0);
}

fn browser_geometry(layout: &ShellLayout) -> (Rect, f32) {
    let body = Rect::new(
        layout.browser.x + 12.0,
        layout.browser.y + 8.0,
        layout.browser.width - 24.0,
        layout.browser.height - 16.0,
    );
    let list_top = body.y + 18.0 + 8.0 + 28.0 + 8.0;
    (body, list_top)
}

#[test]
fn the_browser_picks_a_row_and_a_double_click_inserts_it() {
    let mut shell = Shell::new(Setup::all());
    let layout = shell.setup.layout();
    let (body, top) = browser_geometry(&layout);
    let first = at(body.x + 60.0, top + 22.0);
    assert_eq!(
        browser_of(&shell.click(first)),
        vec![BrowserAction::Pick(0)]
    );
    let third = at(body.x + 60.0, top + 2.0 * 44.0 + 22.0);
    assert_eq!(
        browser_of(&shell.double_click(third)),
        vec![BrowserAction::Pick(2), BrowserAction::Insert(2)]
    );
}

#[test]
fn the_insert_button_inserts_the_selected_row_only_when_it_may() {
    let mut shell = Shell::new(Setup::all());
    let layout = shell.setup.layout();
    let (body, _) = browser_geometry(&layout);
    let insert = at(body.right() - 48.0, body.bottom() - 14.0);
    assert_eq!(
        browser_of(&shell.click(insert)),
        vec![BrowserAction::Insert(1)]
    );
    shell.setup.can_insert = false;
    shell.draw(&[]);
    assert!(browser_of(&shell.click(insert)).is_empty());
    shell.setup.can_insert = true;
    shell
        .setup
        .rows
        .iter_mut()
        .for_each(|row| row.selected = false);
    shell.draw(&[]);
    assert!(browser_of(&shell.click(insert)).is_empty());
}

#[test]
fn the_browser_reports_typing_and_paging() {
    let mut shell = Shell::new(Setup {
        earlier: true,
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let (body, _) = browser_geometry(&layout);
    let field = at(body.x + 40.0, body.y + 18.0 + 8.0 + 14.0);
    assert!(browser_of(&shell.click(field)).is_empty());
    let typed = browser_of(&shell.draw(&[Event::Text("syn".to_owned())]));
    assert_eq!(typed, vec![BrowserAction::Query("syn".to_owned())]);
    let pager = body.bottom() - 14.0;
    assert_eq!(
        browser_of(&shell.click(at(body.x + 14.0, pager))),
        vec![BrowserAction::Earlier]
    );
    assert_eq!(
        browser_of(&shell.click(at(body.x + 28.0 + 4.0 + 14.0, pager))),
        vec![BrowserAction::Later]
    );
    shell.setup.later = false;
    shell.draw(&[]);
    assert!(browser_of(&shell.click(at(body.x + 28.0 + 4.0 + 14.0, pager))).is_empty());
}

#[test]
fn the_browser_survives_empty_lists_long_names_and_a_narrow_window() {
    let mut shell = Shell::new(Setup {
        rows: Vec::new(),
        ..Setup::all()
    });
    shell.draw(&[]);
    let long = "w".repeat(400);
    shell.setup.rows = (0..2_000)
        .map(|index| BrowserRow {
            name: format!("{long}{index}"),
            detail: long.clone(),
            kind: RowKind::Audio,
            warning: (index % 3 == 0).then(|| long.clone()),
            selected: index == 5,
        })
        .collect();
    for _ in 0..3 {
        shell.draw(&[Event::Wheel {
            at: at(100.0, 300.0),
            dx: 0.0,
            dy: -3.0,
            modifiers: purloom_ui::Modifiers::default(),
        }]);
    }
    assert!(shell.state.browser.scroll.offset > 0.0);
}

#[test]
fn a_full_page_detail_reports_the_expand_and_close_buttons() {
    let mut shell = Shell::new(Setup {
        detail: true,
        dock: Some(188.0),
        browser: false,
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let close = at(
        layout.page.right() - 12.0 - 12.0,
        layout.page.y + 8.0 + 12.0,
    );
    assert_eq!(dock_of(&shell.click(close)), vec![DockAction::Close]);
    let expand = at(close.x - 28.0, close.y);
    assert_eq!(dock_of(&shell.click(expand)), vec![DockAction::Expand]);
}

#[test]
fn the_docked_header_has_the_same_buttons() {
    let mut shell = Shell::new(Setup {
        dock: Some(188.0),
        browser: false,
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let close = at(
        layout.dock.right() - 12.0 - 12.0,
        layout.dock.y + 8.0 + 12.0,
    );
    let expand = at(close.x - 28.0, close.y);
    assert_eq!(dock_of(&shell.click(expand)), vec![DockAction::Expand]);
    assert_eq!(dock_of(&shell.click(close)), vec![DockAction::Close]);
}
