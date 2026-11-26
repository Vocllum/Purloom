use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::{ACCENT_SELECTION, BORDER_STRONG, FIELD_SELECTION, TEXT_13, TEXT_PRIMARY};
use purloom_ui::{
    CursorIcon, Event, FieldResponse, ImeEvent, Key, Modifiers, TextField, TextSystem, Ui, WidgetId,
};

const ID: WidgetId = WidgetId::new("field");
const OTHER: WidgetId = WidgetId::new("other");
const RECT: Rect = Rect::new(10.0, 10.0, 160.0, 28.0);
const LEFT: f32 = 18.0;
const TOP: f32 = 15.0;
const LINE: f32 = 18.0;

mod field_regressions;

struct Rig {
    ui: Ui,
    field: TextField,
    now: f64,
    commands: Vec<Command>,
}

impl Rig {
    fn new(text: &str) -> Self {
        let ui = Ui::new(TextSystem::bundled());
        let mut rig = Self {
            ui,
            field: TextField::new(text),
            now: 0.0,
            commands: vec![],
        };
        rig.frame(&[]);
        rig
    }

    fn focused(text: &str) -> Self {
        let mut rig = Self::new(text);
        rig.ui.focus(ID);
        rig.frame(&[]);
        rig
    }

    fn frame(&mut self, events: &[Event]) -> FieldResponse {
        self.frame_in(RECT, events)
    }

    fn frame_in(&mut self, rect: Rect, events: &[Event]) -> FieldResponse {
        self.now += 0.1;
        self.ui.begin_frame(200, 80, self.now, events);
        let response = self.ui.text_field(ID, rect, &mut self.field);
        self.commands = self.ui.end_frame().commands().to_vec();
        response
    }

    fn state(&self) -> (&str, usize, usize) {
        let edit = &self.field.edit;
        (edit.text(), edit.anchor(), edit.cursor())
    }

    fn play(&mut self, events: &[Event]) -> (&str, usize, usize) {
        self.frame(events);
        self.state()
    }

    fn preedit(&self) -> Option<&str> {
        self.field.edit.preedit().map(|open| open.text.as_str())
    }

    fn caret_x(&self) -> f32 {
        self.ui.ime_request().expect("a focused field asks").area.x
    }
}

fn mods(letters: &str) -> Modifiers {
    let has = |letter: char| letters.contains(letter);
    let mac = cfg!(target_os = "macos");
    Modifiers {
        shift: has('S'),
        alt: has('A') || has('G'),
        control: has('G') || (has('P') && !mac),
        meta: has('M') || (has('P') && mac),
    }
}

fn code(name: &str) -> Key {
    use Key::*;
    let known = [
        Left, Right, Home, End, Backspace, Delete, Enter, Escape, Tab, Up, A, C, X, V, Z, Q,
    ];
    let named = |key: &Key| format!("{key:?}").eq_ignore_ascii_case(name);
    known.into_iter().find(named).expect("a known key name")
}

fn keys_as(spec: &str, repeat: bool, pressed: bool) -> Vec<Event> {
    let key = |token: &str| {
        let (letters, name) = token.split_once('-').unwrap_or(("", token));
        let (key, modifiers) = (code(name), mods(letters));
        Event::Key {
            key,
            pressed,
            repeat,
            modifiers,
        }
    };
    spec.split_whitespace().map(key).collect()
}

fn keys(spec: &str) -> Vec<Event> {
    keys_as(spec, false, true)
}

fn press(x: f32, letters: &str) -> Event {
    let (at, modifiers) = (Point::new(x, 24.0), mods(letters));
    Event::PointerPressed { at, modifiers }
}

fn release(x: f32) -> Event {
    Event::PointerReleased {
        at: Point::new(x, 24.0),
    }
}

fn moved(x: f32) -> Event {
    Event::PointerMoved(Point::new(x, 24.0))
}

fn text(text: &str) -> Event {
    Event::Text(text.to_owned())
}

fn preedit(text: &str, cursor: Option<(usize, usize)>) -> Event {
    let text = text.to_owned();
    Event::Ime(ImeEvent::Preedit { text, cursor })
}

fn offset(text: &str, index: usize) -> f32 {
    let mut system = TextSystem::bundled();
    system.layout(text, TEXT_13, None).caret_x(index)
}

fn rects_in(commands: &[Command], wanted: Color) -> Vec<Rect> {
    let rect = |command: &Command| match command {
        Command::Rect { rect, color, .. } if *color == wanted => Some(*rect),
        _ => None,
    };
    commands.iter().filter_map(rect).collect()
}

fn borders(commands: &[Command]) -> Vec<Color> {
    let border = |command: &Command| match command {
        Command::Outline { color, .. } => Some(*color),
        _ => None,
    };
    commands.iter().filter_map(border).collect()
}

#[test]
fn tab_is_reported_only_for_a_focused_unmodified_press_outside_preedit() {
    let mut rig = Rig::new("query");
    assert!(!rig.frame(&keys("Tab")).tab);
    rig.ui.focus(ID);
    assert!(rig.frame(&keys("Tab")).tab);
    for modified in ["P-Tab", "A-Tab", "S-Tab"] {
        assert!(!rig.frame(&keys(modified)).tab, "{modified}");
    }
    assert!(!rig.frame(&keys_as("Tab", true, true)).tab);
    assert!(!rig.frame(&keys_as("Tab", false, false)).tab);
    rig.frame(&[preedit("kana", Some((0, 4)))]);
    assert!(!rig.frame(&keys("Tab")).tab);
    assert_eq!(rig.preedit(), Some("kana"));
    rig.frame(&[Event::Ime(ImeEvent::Disabled)]);
    assert!(rig.frame(&keys("Tab")).tab);
    assert_eq!(rig.state(), ("query", 5, 5));
}

#[test]
fn a_tab_in_the_click_frame_belongs_to_the_field_only_after_it_gains_focus() {
    let tab = keys("Tab").pop().unwrap();
    let click = [press(LEFT, ""), release(LEFT)];

    let mut before = Rig::new("query");
    before.ui.focus(OTHER);
    let input = [std::slice::from_ref(&tab), &click].concat();
    let response = before.frame(&input);
    assert!(response.focused && !response.tab);

    let mut after = Rig::new("query");
    after.ui.focus(OTHER);
    let input = [click.as_slice(), std::slice::from_ref(&tab)].concat();
    let response = after.frame(&input);
    assert!(response.focused && response.tab);
}

#[test]
fn a_press_focuses_the_field_and_places_extends_and_drags_the_caret() {
    let word = "hello world";
    let x = |index| LEFT + offset(word, index);
    let mut rig = Rig::new(word);
    assert!(!rig.frame(&[]).focused);
    let response = rig.frame(&[press(x(2), "")]);
    assert!(response.focused && rig.ui.has_focus(ID) && rig.ui.wants_keyboard());
    assert_eq!(rig.state(), (word, 2, 2));
    rig.frame(&[release(x(2))]);
    assert_eq!(rig.play(&[press(x(4), "S")]), (word, 2, 4));
    rig.frame(&[release(x(4))]);
    assert_eq!(rig.play(&[press(12.0, "")]), (word, 0, 0));
    assert_eq!(rig.play(&[moved(x(4))]), (word, 0, 4));
    assert_eq!(rig.play(&[release(x(7)), moved(x(2))]), (word, 0, 7));
    let (mut double, mut lost) = (Rig::new(word), Rig::new(word));
    for event in [press(x(2), ""), release(x(2)), press(x(2), "")] {
        double.frame(&[event]);
    }
    assert_eq!(double.play(&[moved(x(3)), release(x(2))]), (word, 0, 11));
    for event in [press(x(2), ""), Event::Focus(false), moved(x(6))] {
        lost.frame(&[event]);
    }
    assert_eq!(lost.state(), (word, 2, 2));
}

#[test]
fn text_is_typed_only_into_the_focused_field_unless_a_shortcut_modifier_is_held() {
    let mut idle = Rig::new("x");
    idle.frame(&[text("a")]);
    idle.ui.focus(OTHER);
    idle.frame(&[text("b")]);
    idle.frame(&keys("Backspace"));
    assert_eq!(idle.state(), ("x", 1, 1));
    let mut rig = Rig::focused("");
    let mut typed = |spec: &str, word: &str| {
        let events = [keys(spec), vec![text(word)]].concat();
        rig.frame(&events).changed
    };
    assert!(typed("a", "a") && !typed("P-a", "b") && !typed("M-a", "c"));
    assert!(typed("G-q", "@") && typed("A-q", "\u{e9}"));
    assert!(rig.frame(&[text("\u{6df7}"), text(" ")]).changed);
    assert_eq!(rig.state().0, "@\u{e9}\u{6df7} ");
}

type Str = &'static str;
type State = (Str, usize, usize);
type Row = (Str, (usize, usize), Str, State, Str);
const REPEATS: Str = "Backspace Backspace Backspace";
const ORDER: Str = "S-Left Backspace End S-Home";
const UNLISTED: Str = "Tab Up S-Up P-Left A-Right A-Home P-End P-Backspace A-Backspace P-Delete \
                       P-Enter A-Escape P-z c A-v G-a G-x G-Left";
const TABLE: [Row; 16] = [
    ("left", (2, 2), "Left", ("abcde", 1, 1), ""),
    ("shift left", (2, 2), "S-Left", ("abcde", 2, 1), ""),
    ("right", (2, 2), "Right", ("abcde", 3, 3), ""),
    ("shift right", (2, 2), "S-Right", ("abcde", 2, 3), ""),
    ("home", (3, 3), "Home", ("abcde", 0, 0), ""),
    ("shift home", (3, 3), "S-Home", ("abcde", 3, 0), ""),
    ("end", (1, 1), "End", ("abcde", 5, 5), ""),
    ("shift end", (1, 1), "S-End", ("abcde", 1, 5), ""),
    ("backspace", (2, 2), "Backspace", ("acde", 1, 1), "c"),
    ("delete", (2, 2), "Delete", ("abde", 2, 2), "c"),
    ("repeats", (5, 5), REPEATS, ("ab", 2, 2), "c"),
    ("select all", (2, 2), "P-a", ("abcde", 0, 5), ""),
    ("enter", (2, 2), "Enter S-Enter", ("abcde", 2, 2), "s"),
    ("escape", (2, 2), "Escape", ("abcde", 2, 2), "x"),
    ("others", (2, 2), UNLISTED, ("abcde", 2, 2), ""),
    ("order", (2, 2), ORDER, ("acde", 4, 0), "c"),
];

#[test]
fn the_key_table_acts_with_and_without_shift_with_auto_repeats_and_ignores_every_other_key() {
    for (name, (anchor, cursor), spec, want, flags) in TABLE {
        for (repeat, release) in [(false, false), (true, false), (false, true)] {
            let mut rig = Rig::focused("abcde");
            rig.field.edit.move_to(anchor, false);
            rig.field.edit.move_to(cursor, true);
            let response = rig.frame(&keys_as(spec, repeat, !release));
            let seen = [response.changed, response.submitted, response.cancelled];
            let flagged = |(c, on): (char, bool)| on.then_some(c);
            let seen: String = "csx".chars().zip(seen).filter_map(flagged).collect();
            let (want, flags) = if release {
                (("abcde", anchor, cursor), "")
            } else {
                (want, flags)
            };
            let got = (rig.state(), seen.as_str());
            assert_eq!(got, (want, flags), "{name} {repeat} {release}");
        }
    }
}

#[test]
fn a_frame_applies_its_events_in_order_and_the_clipboard_is_the_uis() {
    let mut rig = Rig::focused("");
    let (first, edits) = (vec![text("ab")], keys("Backspace End"));
    let events = [first, keys("Left"), vec![text("X")], edits, vec![text("!")]].concat();
    assert!(rig.frame(&events).changed);
    assert_eq!(rig.state(), ("ab!", 3, 3));
    assert!(!rig.frame(&keys("End P-c P-x P-v")).changed && rig.ui.clipboard().is_none());
    assert!(!rig.frame(&keys("P-a P-c")).changed);
    assert_eq!(rig.ui.clipboard(), Some("ab!"));
    assert!(rig.frame(&keys("End P-v")).changed);
    assert_eq!(rig.state(), ("ab!ab!", 6, 6));
    assert!(rig.frame(&keys("P-a P-x")).changed);
    assert_eq!(rig.state(), ("", 0, 0));
    assert_eq!(rig.ui.clipboard(), Some("ab!ab!"));
    assert!(rig.frame(&keys("P-v")).changed);
    assert_eq!(rig.state().0, "ab!ab!");
}

#[test]
fn the_input_method_sequence_commits_and_a_press_elsewhere_or_a_focus_loss_clears_the_preedit() {
    let commit = Event::Ime(ImeEvent::Commit("\u{4f60}\u{597d}".to_owned()));
    let steps = [
        (Event::Ime(ImeEvent::Enabled), (false, None)),
        (preedit("ni", None), (false, Some(2))),
        (preedit("\u{4f60}", None), (false, Some(3))),
        (commit, (true, None)),
    ];
    let (mut spread, mut folded) = (Rig::focused(""), Rig::focused(""));
    for (step, want) in &steps {
        let changed = spread.frame(std::slice::from_ref(step)).changed;
        assert_eq!((changed, spread.preedit().map(str::len)), *want);
    }
    let events: Vec<Event> = steps.iter().map(|(step, _)| step.clone()).collect();
    assert!(folded.frame(&events).changed);
    assert_eq!(spread.state(), ("\u{4f60}\u{597d}", 6, 6));
    assert_eq!(folded.state(), spread.state());
    let composing = || {
        let mut rig = Rig::focused("hello");
        rig.frame(&[preedit("ni", Some((2, 2)))]);
        rig
    };
    let mut rig = composing();
    assert!(rig.preedit().is_some() && rig.ui.ime_request().is_some());
    assert!(!rig.frame(&keys("Backspace Left Enter")).submitted);
    assert_eq!(rig.state(), ("hello", 5, 5));
    assert!(!rig.frame(&[press(190.0, "")]).focused && rig.ui.ime_request().is_none());
    assert_eq!((rig.state(), rig.preedit()), (("hello", 5, 5), None));
    let mut blurred = composing();
    blurred.frame(&[Event::Focus(false)]);
    assert!(blurred.preedit().is_none() && blurred.ui.has_focus(ID));
    let mut ordered = Rig::focused("hello");
    let backspace = keys("Backspace").remove(0);
    ordered.frame(&[preedit("ni", None), Event::Focus(false), backspace]);
    assert_eq!(ordered.state().0, "hell");
    let mut moved_focus = composing();
    moved_focus.ui.focus(OTHER);
    assert!(!moved_focus.frame(&[]).focused && moved_focus.preedit().is_none());
}

#[test]
fn the_input_method_request_follows_the_caret_and_the_focus() {
    let x = |index| LEFT + offset("hello", index);
    let mut rig = Rig::new("hello");
    assert_eq!(rig.ui.ime_request(), None);
    rig.frame(&[press(x(5), "")]);
    let area = rig.ui.ime_request().map(|request| request.area);
    assert_eq!(area, Some(Rect::new(x(5).round(), TOP, 1.0, LINE)));
    rig.ui.begin_frame(200, 80, 99.0, &[]);
    assert_eq!(rig.ui.ime_request(), None);
    rig.ui.end_frame();
    rig.frame(&keys("Left"));
    assert_eq!(rig.caret_x(), x(4).round());
    rig.ui.blur();
    rig.frame(&[]);
    assert_eq!(rig.ui.ime_request(), None);
    let mut twice = Rig::focused("a");
    twice.ui.begin_frame(200, 80, 99.0, &[]);
    twice.ui.text_field(ID, RECT, &mut TextField::new("a"));
    let below = Rect::new(10.0, 50.0, 160.0, 28.0);
    twice.ui.text_field(ID, below, &mut TextField::new("b"));
    twice.ui.end_frame();
    let y = twice.ui.ime_request().map(|request| request.area.y);
    assert_eq!(y, Some(55.0));
}

#[test]
fn a_hidden_rectangle_draws_nothing_and_asks_for_nothing() {
    let (nan, inf) = (f32::NAN, f32::NEG_INFINITY);
    let (widths, heights) = ([10.0, 0.0, -5.0, nan, inf], [0.0, 28.0, 28.0, nan, inf]);
    for (width, height) in widths.into_iter().zip(heights) {
        let mut rig = Rig::new("hello");
        rig.ui.focus(OTHER);
        let events = [press(20.0, ""), text("a"), keys("End").remove(0)];
        let response = rig.frame_in(Rect::new(10.0, 10.0, width, height), &events);
        assert!(rig.commands.is_empty(), "{width} {height}");
        let asked = rig.ui.ime_request();
        assert_eq!((response, asked), (FieldResponse::default(), None));
        assert_eq!(rig.state(), ("hello", 5, 5));
    }
    let (mut held, flat) = (Rig::focused("hello"), Rect::new(10.0, 10.0, 0.0, 28.0));
    assert!(held.frame_in(flat, &[text("a")]).focused);
    assert!(held.commands.is_empty() && held.ui.ime_request().is_none());
    assert_eq!(held.state().0, "hello");
    let mut composing = Rig::focused("hello");
    composing.frame(&[preedit("ni", None)]);
    composing.ui.focus(OTHER);
    composing.frame_in(flat, &[]);
    assert!(composing.preedit().is_none());
}

#[test]
fn the_scroll_keeps_the_caret_inside_the_field_and_a_press_or_drag_picks_the_character_under_it() {
    let long = "0123456789".repeat(6);
    let mut rig = Rig::focused(&long);
    let inside =
        |rig: &Rig, rect: Rect| (rect.x + 8.0..=rect.right() - 9.0).contains(&rig.caret_x());
    assert!(rig.field.scroll_x > 100.0 && inside(&rig, RECT));
    let x = |rig: &Rig, index| LEFT - rig.field.scroll_x + offset(&long, index);
    rig.frame(&[press(x(&rig, 48), "")]);
    assert_eq!(rig.state(), (long.as_str(), 48, 48));
    rig.frame(&[moved(x(&rig, 54))]);
    assert_eq!(rig.state(), (long.as_str(), 48, 54));
    rig.frame(&[moved(x(&rig, 44))]);
    assert_eq!(rig.state(), (long.as_str(), 48, 44));
    rig.frame(&keys("Home"));
    assert_eq!(rig.field.scroll_x, 0.0);
    rig.frame(&keys("End"));
    assert!(rig.field.scroll_x > 100.0 && inside(&rig, RECT));
    let narrow = Rect::new(10.0, 10.0, 60.0, 28.0);
    rig.frame_in(narrow, &[]);
    assert!(inside(&rig, narrow));
    rig.frame_in(Rect::new(10.0, 10.0, 800.0, 28.0), &[]);
    assert_eq!(rig.field.scroll_x, 0.0);
    rig.frame_in(narrow, &keys("Home End"));
    assert!(rig.field.scroll_x > 0.0 && inside(&rig, narrow));
    for hostile in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.0e30, -1.0e30] {
        rig.field.scroll_x = hostile;
        rig.frame_in(narrow, &[]);
        let ok = rig.field.scroll_x.is_finite() && inside(&rig, narrow);
        assert!(ok, "{hostile}");
    }
    rig.frame(&[press(190.0, "")]);
    assert_eq!(rig.field.scroll_x, 0.0);
}

#[test]
fn a_focused_field_draws_its_selection_caret_and_preedit_underlines_as_exact_rectangles() {
    let mut rig = Rig::focused("hello world");
    rig.field.edit.move_to(2, false);
    rig.field.edit.move_to(5, true);
    rig.frame(&[]);
    let pos = |index| offset("hello world", index);
    let selection = Rect::new(LEFT + pos(2), TOP, (pos(5) - pos(2)).abs(), LINE);
    assert_eq!(rects_in(&rig.commands, FIELD_SELECTION), [selection]);
    let caret = Rect::new((LEFT + pos(5)).round(), TOP, 1.0, LINE);
    assert_eq!(rects_in(&rig.commands, TEXT_PRIMARY), [caret]);
    assert_eq!(borders(&rig.commands), [ACCENT_SELECTION]);
    let mut open = Rig::focused("ab");
    open.field.edit.move_to(1, false);
    open.frame(&[preedit("\u{4f60}\u{597d}", Some((0, 3)))]);
    let (pos, bottom) = (|index| offset("a\u{4f60}\u{597d}b", index), TOP + LINE);
    let line = Rect::new(LEFT + pos(1), bottom - 1.0, (pos(7) - pos(1)).abs(), 1.0);
    let clause = Rect::new(LEFT + pos(1), bottom - 2.0, (pos(4) - pos(1)).abs(), 2.0);
    let end = Rect::new((LEFT + pos(4)).round(), TOP, 1.0, LINE);
    assert_eq!(rects_in(&open.commands, TEXT_PRIMARY), [line, clause, end]);
    assert!(rects_in(&open.commands, FIELD_SELECTION).is_empty());
    let clip = Command::PushClip(Rect::new(LEFT, 10.0, 144.0, 28.0));
    assert!(open.commands.contains(&clip));
    open.ui.begin_frame(200, 80, 99.0, &[]);
    open.ui.text_field(ID, RECT, &mut open.field);
    assert_eq!(open.ui.scene().commands().last(), Some(&Command::PopClip));
}

#[test]
fn an_unfocused_field_keeps_a_hidden_selection_and_a_hovered_one_asks_for_the_text_cursor() {
    let mut rig = Rig::focused("hello world");
    rig.field.edit.select_all();
    rig.ui.blur();
    rig.frame(&[]);
    assert_eq!(rig.field.edit.selection(), Some(0..11));
    assert!(rects_in(&rig.commands, FIELD_SELECTION).is_empty());
    assert!(rects_in(&rig.commands, TEXT_PRIMARY).is_empty());
    assert_eq!(borders(&rig.commands), [BORDER_STRONG]);
    rig.frame(&[moved(20.0)]);
    assert_eq!(rig.ui.cursor(), CursorIcon::Text);
    rig.frame(&[moved(190.0)]);
    assert_eq!(rig.ui.cursor(), CursorIcon::Default);
}

#[test]
fn hostile_pointer_positions_and_preedit_carets_never_panic_and_clamp() {
    let word = "h\u{e9}llo";
    let mut rig = Rig::new(word);
    rig.frame(&[press(LEFT + offset(word, 3), "")]);
    let (nan, inf, max) = (f32::NAN, f32::INFINITY, f32::MAX);
    for (x, cursor) in [(nan, 0), (inf, 6), (-inf, 0), (max, 6), (f32::MIN, 0)] {
        rig.frame(&[moved(x)]);
        assert_eq!(rig.state(), (word, 3, cursor), "{x}");
    }
    rig.frame(&[release(nan)]);
    for caret in [(99, 3), (usize::MAX, 0), (1, usize::MAX)] {
        rig.frame(&[preedit("\u{4f60}\u{597d}", Some(caret))]);
        assert!(rig.ui.ime_request().is_some() && rig.preedit().is_some());
    }
}
