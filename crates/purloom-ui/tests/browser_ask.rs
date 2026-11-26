mod ask_rig;
mod chrome_rig;

use ask_rig::{solid, tap, text_at};
use chrome_rig::{press, Rig};
use purloom_gfx::{Command, Point, Rect, Scene};
use purloom_ui::theme::{
    BORDER_STRONG, SURFACE_PANEL, TEXT_11, TEXT_12, TEXT_MUTED, TEXT_SECONDARY,
};
use purloom_ui::views::{
    ArrangementState, BrowserAction, BrowserAsk, BrowserView, PageView, ShellAction, ShellState,
    ShellView, StartView, StatusView, StripView,
};
use purloom_ui::{Event, ImeEvent, Key, TextField, TextSystem, WidgetId};

const MIN_WINDOW: (u32, u32) = (640, 400);
const WINDOW: Rect = Rect::new(0.0, 0.0, 640.0, 400.0);
const UNDER: WidgetId = WidgetId::new("test.under_ask");
const QUERY: Rect = Rect::new(380.0, 64.0, 204.0, 28.0);
const ASK_BUTTON: Rect = Rect::new(588.0, 64.0, 40.0, 28.0);

struct Browser {
    rig: Rig,
    state: ShellState,
    arrangement: ArrangementState,
}

impl Browser {
    fn new(ask: Option<BrowserAsk>) -> Self {
        let mut browser = Self {
            rig: Rig::sized(MIN_WINDOW),
            state: ShellState::default(),
            arrangement: ArrangementState::default(),
        };
        browser.state.browser.ask = ask;
        browser
    }

    fn draw(&mut self, events: &[Event]) -> ((Vec<BrowserAction>, bool), Scene) {
        let (state, arrangement) = (&mut self.state, &mut self.arrangement);
        self.rig.frame(events, |ui| {
            let under = ui.interact(UNDER, ASK_BUTTON).clicked;
            let shell = ShellView {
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
                browser: Some(BrowserView {
                    rows: &[],
                    target: "Insert into a new track",
                    can_insert: false,
                    can_sample: false,
                    earlier: false,
                    later: false,
                    message: None,
                }),
                transport: None,
                dock: None,
                status: StatusView {
                    project: "Song",
                    busy: None,
                    progress: None,
                    cancelable: false,
                    message: None,
                    audio: None,
                },
            };
            let actions = ui
                .shell(WINDOW, &shell, state, arrangement)
                .actions
                .into_iter()
                .filter_map(|action| match action {
                    ShellAction::Browser(action) => Some(action),
                    _ => None,
                })
                .collect();
            (actions, under)
        })
    }
}

#[test]
fn ask_uses_a_fixed_browser_slot_while_the_legacy_search_still_uses_all_the_width() {
    let mut legacy = Browser::new(None);
    let (_, plain) = legacy.draw(&[]);
    let mut browser = Browser::new(Some(BrowserAsk::NotConfigured));
    let (_, empty) = browser.draw(&[]);
    let mut fonts = TextSystem::bundled();
    let edge = |rect| Command::Outline {
        rect,
        radius: 4.0,
        width: 1.0,
        color: BORDER_STRONG,
    };
    assert!(plain
        .commands()
        .contains(&edge(Rect::new(380.0, 64.0, 248.0, 28.0))));
    assert!(empty.commands().contains(&edge(QUERY)));
    assert!(empty
        .commands()
        .contains(&Command::PushClip(Rect::new(388.0, 64.0, 188.0, 28.0))));
    assert!(solid(&empty, SURFACE_PANEL).contains(&ASK_BUTTON));
    assert!(!solid(&plain, SURFACE_PANEL).contains(&ASK_BUTTON));
    assert!(text_at(
        &empty,
        &mut fonts,
        "Search, or ask Assistant…",
        TEXT_12,
        TEXT_MUTED,
        None
    )
    .is_some());
    assert!(text_at(
        &plain,
        &mut fonts,
        "Search instruments, effects, audio",
        TEXT_12,
        TEXT_MUTED,
        None
    )
    .is_some());
    let old_empty = text_at(
        &empty,
        &mut fonts,
        "Nothing matches",
        TEXT_12,
        TEXT_MUTED,
        None,
    )
    .unwrap();
    assert!(!browser.rig.ui.keeps_focus_at(ASK_BUTTON.center()));
    assert_eq!(browser.draw(&tap(ASK_BUTTON.center())).0, (vec![], true));

    browser.draw(&tap(QUERY.center()));
    assert!(browser.draw(&[press(Key::Tab)]).0 .0.is_empty());
    let ((actions, _), typed) = browser.draw(&[Event::Text("warm reverb".to_owned())]);
    assert_eq!(actions, [BrowserAction::Query("warm reverb".to_owned())]);
    assert!(solid(&typed, SURFACE_PANEL).contains(&ASK_BUTTON));
    let no_matches = text_at(
        &typed,
        &mut fonts,
        "No matches. Tab to ask Assistant.",
        TEXT_12,
        TEXT_MUTED,
        None,
    )
    .unwrap();
    assert_eq!(old_empty.y, no_matches.y);
    assert!(text_at(
        &typed,
        &mut fonts,
        "Nothing matches",
        TEXT_12,
        TEXT_MUTED,
        None
    )
    .is_none());
}

#[test]
fn browser_click_and_tab_capture_the_query_and_keep_the_caret() {
    let mut browser = Browser::new(Some(BrowserAsk::NotConfigured));
    browser.draw(&[]);
    browser.draw(&tap(QUERY.center()));
    browser.draw(&[Event::Text("reverb".to_owned()), press(Key::Left)]);
    let before = browser.state.browser.query.edit.clone();
    let focus = browser.rig.ui.focused();
    assert!(focus.is_some());
    let expected = [BrowserAction::Ask {
        query: "reverb".to_owned(),
        previous_focus: focus,
    }];
    assert!(browser.rig.ui.keeps_focus_at(ASK_BUTTON.center()));
    let ((clicked, under), _) = browser.draw(&tap(ASK_BUTTON.center()));
    assert!(!under);
    assert_eq!(clicked, expected);
    assert_eq!(browser.rig.ui.focused(), focus);
    assert_eq!(browser.state.browser.query.edit, before);
    assert!(browser.draw(&[press(Key::Enter)]).0 .0.is_empty());
    assert_eq!(browser.draw(&[press(Key::Tab)]).0 .0, expected);
    browser.draw(&[Event::Ime(ImeEvent::Preedit {
        text: "kana".to_owned(),
        cursor: None,
    })]);
    assert!(browser.draw(&[press(Key::Tab)]).0 .0.is_empty());
    browser.state.browser.ask = Some(BrowserAsk::NoProject);
    browser.draw(&[]);
    assert!(browser.draw(&[press(Key::Tab)]).0 .0.is_empty());
    assert!(!browser.rig.ui.keeps_focus_at(ASK_BUTTON.center()));
}

#[test]
fn hovering_ask_temporarily_replaces_the_browser_message() {
    let mut browser = Browser::new(Some(BrowserAsk::NotConfigured));
    browser.state.browser.query = TextField::new("reverb");
    browser.draw(&[]);
    let mut fonts = TextSystem::bundled();
    let button = Event::PointerMoved(ASK_BUTTON.center());
    for (status, copy) in [
        (BrowserAsk::NotConfigured, "No assistant is set up yet."),
        (BrowserAsk::Offline, "Offline. Search keeps working."),
        (BrowserAsk::Available, "Ask Assistant (Tab)"),
    ] {
        browser.state.browser.ask = Some(status);
        let (_, hovered) = browser.draw(std::slice::from_ref(&button));
        let message = text_at(&hovered, &mut fonts, copy, TEXT_11, TEXT_SECONDARY, None).unwrap();
        let (_, away) = browser.draw(&[Event::PointerMoved(Point::new(520.0, 50.0))]);
        let target = text_at(
            &away,
            &mut fonts,
            "Insert into a new track",
            TEXT_11,
            TEXT_SECONDARY,
            None,
        )
        .unwrap();
        assert_eq!(message, target);
        assert!(text_at(&away, &mut fonts, copy, TEXT_11, TEXT_SECONDARY, None).is_none());
    }
}
