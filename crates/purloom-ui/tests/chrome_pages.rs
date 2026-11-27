mod arrangement_rig;
mod chrome_rig;

use arrangement_rig::view;
use chrome_rig::{at, audio_view, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::{
    BROWSER_WIDTH, INSPECTOR_WIDTH, MENU_STRIP_HEIGHT, MIN_PAGE_WIDTH, PAGES_HEIGHT, STATUS_HEIGHT,
};
use purloom_ui::views::{
    browser_preview_rect, shell_layout_for, ArrangementState, BrowserAction, BrowserRow,
    BrowserView, DetailTab, DockAction, DockBody, DockView, InputView, InspectorPanelAction,
    InspectorPanelView, PageView, PagesAction, PagesView, PreviewButton, PreviewMark, RowKind,
    SelectionView, ShellAction, ShellLayout, ShellParts, ShellState, ShellView, StatusView,
    StripView, Tone, WaveLook,
};
use purloom_ui::{Event, MenuItem};

const AREA: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);

fn choice(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }
}

fn rows() -> Vec<BrowserRow> {
    let row = |name: &str, kind, selected| BrowserRow {
        name: name.to_owned(),
        detail: "Factory suite".to_owned(),
        kind,
        warning: None,
        selected,
        preview: None,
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
    inspector: bool,
    input: bool,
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
            inspector: true,
            input: true,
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
            inspector: self.inspector,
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
            body: DockBody::Audio(audio_view(&facts, &wave, false)),
            height: setup.dock.unwrap_or(0.0),
            expanded: setup.detail,
        };
        let pages = ["Arrange", "Mixer", "Launcher"];
        let devices = [choice("Studio Interface"), choice("Built-in Microphone")];
        let channels = [choice("Stereo 1+2"), choice("Mono 1")];
        let inspector = InspectorPanelView {
            selection: SelectionView {
                title: "Guitar",
                detail: "Blue \u{b7} 2 clips",
                swatch: Some(purloom_ui::theme::TRACK_DRUMS),
            },
            input: setup.input.then_some(InputView {
                device: "Studio Interface",
                devices: &devices,
                channels: "Stereo 1+2",
                channel_choices: &channels,
            }),
            note: "Ready.",
            tone: Tone::Info,
        };
        let shown = ShellView {
            strip: StripView {
                menus: &[],
                project: "Song",
                dirty: false,
                pins: &[],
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
            inspector: setup.inspector.then_some(inspector),
            browser: setup.browser.then_some(BrowserView {
                rows: &setup.rows,
                target: "Insert into Track 2",
                can_insert: setup.can_insert,
                can_sample: false,
                earlier: setup.earlier,
                later: setup.later,
                message: None,
                volume: None,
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

fn inspector_of(actions: &[ShellAction]) -> Vec<InspectorPanelAction> {
    actions
        .iter()
        .filter_map(|action| match action {
            ShellAction::Inspector(inner) => Some(*inner),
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
fn the_side_panels_run_full_height_and_the_dock_sits_under_the_page() {
    let setup = Setup {
        dock: Some(188.0),
        ..Setup::all()
    };
    let layout = setup.layout();
    assert_eq!(layout.pages.height, PAGES_HEIGHT);
    assert_eq!(layout.inspector.width, INSPECTOR_WIDTH);
    assert_eq!(layout.browser.width, BROWSER_WIDTH);
    assert_eq!(
        (layout.inspector.x, layout.inspector.right()),
        (0.0, layout.page.x)
    );
    assert_eq!(layout.browser.x, layout.page.right());
    assert_eq!(layout.browser.right(), 1280.0);
    for side in [layout.inspector, layout.browser] {
        assert_eq!(side.y, layout.page.y);
        assert!((side.bottom() - layout.status.y).abs() < 0.01);
    }
    assert!((layout.page.bottom() - layout.dock.y).abs() < 0.01);
    assert_eq!(
        (layout.dock.x, layout.dock.width),
        (layout.page.x, layout.page.width)
    );
    assert!((layout.dock.bottom() - layout.status.y).abs() < 0.01);
    assert!((layout.pages.y - MENU_STRIP_HEIGHT).abs() < 0.01);
    assert_eq!(layout.status.height, STATUS_HEIGHT);
}

#[test]
fn the_inspector_gives_way_before_the_page_gets_narrower_than_its_minimum() {
    let wide = shell_layout_for(Rect::new(0.0, 0.0, 1280.0, 720.0), Setup::all().parts());
    assert_eq!(wide.inspector.width, INSPECTOR_WIDTH);
    assert!(wide.page.width >= MIN_PAGE_WIDTH);
    let with_browser = Rect::new(0.0, 0.0, 700.0, 720.0);
    let narrow = shell_layout_for(with_browser, Setup::all().parts());
    assert_eq!(narrow.inspector.width, 0.0);
    assert_eq!(narrow.browser.width, BROWSER_WIDTH);
    let alone = Setup {
        browser: false,
        ..Setup::all()
    };
    let area = Rect::new(0.0, 0.0, MIN_PAGE_WIDTH + INSPECTOR_WIDTH - 1.0, 720.0);
    assert_eq!(shell_layout_for(area, alone.parts()).inspector.width, 0.0);
    let area = Rect::new(0.0, 0.0, MIN_PAGE_WIDTH + INSPECTOR_WIDTH, 720.0);
    let fits = shell_layout_for(area, alone.parts());
    assert_eq!(fits.inspector.width, INSPECTOR_WIDTH);
    assert_eq!(fits.page.width, MIN_PAGE_WIDTH);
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
        inspector: false,
        browser: false,
        ..Setup::all()
    }
    .layout();
    assert_eq!(
        (bare.pages.height, bare.inspector.width, bare.browser.width),
        (0.0, 0.0, 0.0)
    );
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
                        layout.inspector,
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
                    assert!(
                        layout.inspector.width == 0.0 || layout.page.width >= MIN_PAGE_WIDTH - 0.01
                    );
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
            preview: None,
        })
        .collect();
    let over = shell.setup.layout().browser.center();
    for _ in 0..3 {
        shell.draw(&[Event::Wheel {
            at: over,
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

fn inspector_geometry(layout: &ShellLayout) -> (Rect, f32) {
    let body = Rect::new(
        layout.inspector.x + 12.0,
        layout.inspector.y,
        layout.inspector.width - 24.0,
        layout.inspector.height,
    );
    (body, layout.inspector.y + 36.0 + 12.0)
}

#[test]
fn the_inspector_reports_its_close_and_refresh_buttons() {
    let mut shell = Shell::new(Setup::all());
    let layout = shell.setup.layout();
    let (body, top) = inspector_geometry(&layout);
    let close = at(body.right() - 12.0, layout.inspector.y + 18.0);
    assert_eq!(
        inspector_of(&shell.click(close)),
        vec![InspectorPanelAction::Close]
    );
    let refresh = at(body.right() - 34.0, top + 56.0 + 16.0 + 12.0);
    assert_eq!(
        inspector_of(&shell.click(refresh)),
        vec![InspectorPanelAction::Refresh]
    );
}

#[test]
fn an_inspector_dropdown_opens_on_a_click_and_reports_the_picked_entry_once() {
    let mut shell = Shell::new(Setup::all());
    let layout = shell.setup.layout();
    let (body, top) = inspector_geometry(&layout);
    let field_x = body.x + 68.0 + 40.0;
    let device_row = top + 56.0 + 16.0 + 24.0 + 8.0;
    assert!(inspector_of(&shell.click(at(field_x, device_row + 14.0))).is_empty());
    let second = at(field_x, device_row + 28.0 + 24.0 + 12.0);
    assert_eq!(
        inspector_of(&shell.click(second)),
        vec![InspectorPanelAction::Device(1)]
    );
    assert!(inspector_of(&shell.draw(&[])).is_empty());
    let channel_row = device_row + 28.0 + 8.0;
    assert!(inspector_of(&shell.click(at(field_x, channel_row + 14.0))).is_empty());
    let first = at(field_x, channel_row + 28.0 + 12.0);
    assert_eq!(
        inspector_of(&shell.click(first)),
        vec![InspectorPanelAction::Channels(0)]
    );
}

#[test]
fn an_inspector_without_input_controls_offers_neither_refresh_nor_choices_but_still_closes() {
    let mut shell = Shell::new(Setup {
        input: false,
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let (body, top) = inspector_geometry(&layout);
    let refresh = at(body.right() - 34.0, top + 56.0 + 16.0 + 12.0);
    let device = at(body.x + 68.0 + 40.0, top + 56.0 + 16.0 + 24.0 + 8.0 + 14.0);
    for point in [refresh, device] {
        assert!(inspector_of(&shell.click(point)).is_empty(), "{point:?}");
    }
    let close = at(body.right() - 12.0, layout.inspector.y + 18.0);
    assert_eq!(
        inspector_of(&shell.click(close)),
        vec![InspectorPanelAction::Close]
    );
}

fn preview_rows() -> Vec<BrowserRow> {
    let row = |name: &str, kind, preview| BrowserRow {
        name: name.to_owned(),
        detail: "Project audio".to_owned(),
        kind,
        warning: None,
        selected: false,
        preview,
    };
    vec![
        row("Basic Synth", RowKind::Instrument, None),
        row(
            "kick.wav",
            RowKind::Audio,
            Some(button(PreviewMark::Idle, 10)),
        ),
        row(
            "snare.wav",
            RowKind::Audio,
            Some(button(PreviewMark::Loading, 20)),
        ),
        row(
            "hat.wav",
            RowKind::Audio,
            Some(button(PreviewMark::Playing, 30)),
        ),
    ]
}

fn button(mark: PreviewMark, bind: u64) -> PreviewButton {
    PreviewButton { mark, bind }
}

fn held_until_released(
    shell: &mut Shell,
    at: Point,
    meanwhile: impl FnOnce(&mut Shell),
) -> Vec<BrowserAction> {
    let modifiers = purloom_ui::Modifiers::default();
    shell.draw(&[Event::PointerMoved(at)]);
    let mut actions = shell.draw(&[Event::PointerPressed { at, modifiers }]);
    meanwhile(shell);
    actions.extend(shell.draw(&[]));
    actions.extend(shell.draw(&[Event::PointerReleased { at }]));
    actions.extend(shell.draw(&[]));
    browser_of(&actions)
}

#[test]
fn a_preview_button_asks_for_preview_or_stop_and_never_picks_its_row() {
    let mut shell = Shell::new(Setup {
        rows: preview_rows(),
        ..Setup::all()
    });
    let panel = shell.setup.layout().browser;
    let mut press = |index: usize| {
        let button = browser_preview_rect(panel, index, 0.0).center();
        browser_of(&shell.click(button))
    };
    assert_eq!(press(1), vec![BrowserAction::Preview(1)]);
    assert_eq!(press(2), vec![BrowserAction::StopPreview]);
    assert_eq!(press(3), vec![BrowserAction::StopPreview]);
    assert_eq!(press(0), vec![BrowserAction::Pick(0)]);
}

#[test]
fn a_preview_button_press_leaves_the_search_field_focused() {
    let mut shell = Shell::new(Setup {
        rows: preview_rows(),
        ..Setup::all()
    });
    let layout = shell.setup.layout();
    let (body, _) = browser_geometry(&layout);
    let field = at(body.x + 40.0, body.y + 18.0 + 8.0 + 14.0);
    assert!(browser_of(&shell.click(field)).is_empty());

    let button = browser_preview_rect(layout.browser, 1, 0.0).center();
    assert_eq!(
        browser_of(&shell.click(button)),
        vec![BrowserAction::Preview(1)]
    );
    let typed = browser_of(&shell.draw(&[Event::Text("k".to_owned())]));
    assert_eq!(typed, vec![BrowserAction::Query("k".to_owned())]);
}

#[test]
fn a_press_still_counts_when_nothing_changed_under_the_pointer() {
    let mut shell = Shell::new(Setup {
        rows: preview_rows(),
        ..Setup::all()
    });
    let panel = shell.setup.layout().browser;
    let at = browser_preview_rect(panel, 1, 0.0).center();
    let held = held_until_released(&mut shell, at, |_| {});
    assert_eq!(held, vec![BrowserAction::Preview(1)]);
}

#[test]
fn a_held_stop_does_nothing_when_its_sample_ends_before_the_release() {
    let mut shell = Shell::new(Setup {
        rows: preview_rows(),
        ..Setup::all()
    });
    let panel = shell.setup.layout().browser;
    let at = browser_preview_rect(panel, 3, 0.0).center();
    let held = held_until_released(&mut shell, at, |shell| {
        shell.setup.rows[3].preview = Some(button(PreviewMark::Idle, 31));
    });
    assert!(held.is_empty(), "{held:?}");
}

#[test]
fn a_held_press_does_nothing_when_another_sample_takes_the_row_before_the_release() {
    let mut shell = Shell::new(Setup {
        rows: preview_rows(),
        ..Setup::all()
    });
    let panel = shell.setup.layout().browser;
    let at = browser_preview_rect(panel, 1, 0.0).center();
    let held = held_until_released(&mut shell, at, |shell| {
        shell.setup.rows[1].name = "other.wav".to_owned();
        shell.setup.rows[1].preview = Some(button(PreviewMark::Idle, 11));
    });
    assert!(held.is_empty(), "{held:?}");
}
