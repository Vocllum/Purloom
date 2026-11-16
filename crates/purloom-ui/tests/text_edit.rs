use purloom_ui::{ImeEvent, Preedit, TextEdit};
use unicode_segmentation::UnicodeSegmentation;

mod common;
use common::SplitMix64;

const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
const SAMPLES: [(&str, &str); 8] = [
    ("latin", "abc"),
    ("cjk", "\u{6df7}\u{97f3}\u{5668}"),
    ("emoji", "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}b"),
    (
        "flags",
        "\u{1F1E9}\u{1F1EA}\u{1F1EB}\u{1F1F7}\u{1F1EF}\u{1F1F5}",
    ),
    ("marks", "e\u{301}xa\u{323}\u{302}"),
    ("jamo", "\u{1112}\u{1161}\u{11AB}\u{1100}\u{1161}\u{D55C}"),
    ("hebrew", "\u{5e9}\u{5dc}\u{5d5}\u{5dd}"),
    ("arabic", "\u{645}\u{631}\u{62d}\u{628}\u{627}"),
];

fn clusters(text: &str) -> Vec<&str> {
    text.graphemes(true).collect()
}

fn at(text: &str, count: usize) -> usize {
    clusters(text)[..count].concat().len()
}

fn st(edit: &TextEdit) -> (&str, usize, usize) {
    (edit.text(), edit.anchor(), edit.cursor())
}

fn preedit(text: &str, caret: Option<(usize, usize)>) -> ImeEvent {
    ImeEvent::Preedit {
        text: text.to_owned(),
        cursor: caret,
    }
}

fn selecting(text: &str, anchor: usize, cursor: usize) -> TextEdit {
    let mut edit = TextEdit::new(text);
    edit.move_to(anchor, false);
    edit.move_to(cursor, true);
    edit
}

#[test]
fn a_new_edit_stands_at_the_end_and_drops_control_characters_and_the_excess() {
    for (name, text) in SAMPLES {
        let edit = TextEdit::new(text);
        assert_eq!(st(&edit), (text, text.len(), text.len()), "{name}");
        assert!(edit.selection().is_none() && edit.preedit().is_none());
    }
    let mut edit = TextEdit::new("a\nb\tc\u{0}d\r\n\u{2028}e\u{2029}f\u{7f}\u{85}");
    assert_eq!(edit.text(), "abcdef");
    assert!(edit.insert("1\n2\u{9}3") && !edit.insert("\n\r\t") && !edit.insert(""));
    assert_eq!(edit.text(), "abcdef123");
    let cut = |text: String| TextEdit::new(&text).text().len();
    assert_eq!(cut("x".repeat(2000)), 1024);
    assert_eq!(cut("\u{e9}".repeat(600)), 1024);
    assert_eq!(cut(format!("{}\u{e9}", "a".repeat(1023))), 1023);
    edit.set_text(&"a".repeat(1000));
    edit.home(false);
    assert!(edit.insert(&"b".repeat(50)));
    assert_eq!((edit.text().len(), edit.cursor()), (1024, 24));
    assert!(!edit.insert("y"));
    edit.set_text("");
    assert!(edit.insert(&"\u{6df7}".repeat(400)));
    edit.home(false);
    edit.right(true);
    assert!(edit.insert("abc") && edit.text().len() == 1023);
}

#[test]
fn backspace_and_delete_remove_exactly_one_cluster_in_every_script() {
    for (name, text) in SAMPLES {
        let all = clusters(text);
        let (mut back, mut forward) = (TextEdit::new(text), TextEdit::new(text));
        forward.home(false);
        for kept in (0..all.len()).rev() {
            assert!(back.backspace() && forward.delete(), "{name}");
            assert_eq!(back.text(), all[..kept].concat(), "{name}");
            assert_eq!(forward.text(), all[all.len() - kept..].concat(), "{name}");
        }
        assert!(!back.backspace() && !forward.delete());
    }
}

#[test]
fn the_cursor_walks_one_cluster_and_extending_keeps_the_anchor() {
    for (name, text) in SAMPLES {
        let (count, len) = (clusters(text).len(), text.len());
        let mut edit = TextEdit::new(text);
        for left in (0..=count).rev() {
            assert_eq!(st(&edit), (text, at(text, left), at(text, left)), "{name}");
            edit.left(false);
        }
        for right in 1..=count + 1 {
            edit.right(right > count);
            assert_eq!(edit.cursor(), at(text, right.min(count)), "{name}");
        }
        assert_eq!(edit.selection(), None);
        edit.home(true);
        assert_eq!((edit.anchor(), edit.selection()), (len, Some(0..len)));
        edit.left(false);
        assert_eq!(st(&edit), (text, 0, 0));
        edit.select_all();
        edit.right(false);
        assert_eq!(st(&edit), (text, len, len));
    }
}

#[test]
fn inserting_replaces_the_selection_and_cut_copy_paste_go_through_a_caller_string() {
    for (name, text) in SAMPLES {
        let (from, to) = (at(text, 1), at(text, clusters(text).len() - 1));
        for (anchor, cursor) in [(from, to), (to, from)] {
            let mut edit = selecting(text, anchor, cursor);
            assert_eq!(edit.selection(), Some(from..to), "{name}");
            assert_eq!(edit.copy().as_deref(), Some(&text[from..to]), "{name}");
            assert!(edit.insert("Q"), "{name}");
            let want = format!("{}Q{}", &text[..from], &text[to..]);
            assert_eq!(st(&edit), (&*want, from + 1, from + 1), "{name}");
        }
    }
    let mut edit = selecting("hello world", 6, 11);
    assert_eq!(edit.cut().as_deref(), Some("world"));
    assert_eq!(st(&edit), ("hello ", 6, 6));
    assert!(edit.paste("there") && !edit.paste("\n"));
    assert_eq!((edit.copy(), edit.cut()), (None, None));
    edit.home(false);
    assert!(edit.paste("oh, "));
    assert_eq!(st(&edit), ("oh, hello there", 4, 4));
}

#[test]
fn the_input_method_sequence_commits_and_a_focus_loss_or_any_edit_drops_the_preedit() {
    let mut edit = TextEdit::new("");
    let commit = ImeEvent::Commit("\u{4f60}\u{597d}".to_owned());
    let steps = [
        (ImeEvent::Enabled, (false, 0, None)),
        (preedit("ni", None), (false, 0, Some(2))),
        (preedit("\u{4f60}", None), (false, 0, Some(3))),
        (commit, (true, 6, None)),
        (ImeEvent::Disabled, (false, 6, None)),
    ];
    for (event, want) in &steps {
        let changed = edit.ime(event);
        let open = edit.preedit().map(|open| open.text.len());
        assert_eq!((changed, edit.text().len(), open), *want);
    }
    assert_eq!(st(&edit), ("\u{4f60}\u{597d}", 6, 6));
    let open = || {
        let mut edit = TextEdit::new("abc");
        edit.left(false);
        edit.ime(&preedit("n", None));
        edit
    };
    let mut edits = [open(), open(), open(), open(), open(), open(), open()];
    edits[0].backspace();
    edits[1].delete();
    edits[2].paste("z");
    edits[3].left(false);
    edits[4].select_all();
    edits[5].focus_lost();
    edits[6].ime(&ImeEvent::Disabled);
    assert!(edits.iter().all(|edit| edit.preedit().is_none()));
    assert_eq!(st(&edits[5]), ("abc", 2, 2));
    let mut idle = open();
    assert!(idle.copy().is_none() && idle.cut().is_none());
    assert_eq!((st(&idle), idle.preedit().is_some()), (("abc", 2, 2), true));
    let mut replaced = open();
    replaced.set_text("xyz");
    assert_eq!((st(&replaced), replaced.preedit()), (("xyz", 3, 3), None));
}

#[test]
fn the_first_preedit_deletes_the_selection_and_the_display_splices_it_at_the_cursor() {
    let mut edit = selecting("hello world", 5, 11);
    assert!(!edit.ime(&preedit("", None)) && edit.selection() == Some(5..11));
    assert!(edit.ime(&preedit("n", None)));
    assert_eq!(st(&edit), ("hello", 5, 5));
    assert!(!edit.ime(&preedit("ni", None)));
    assert_eq!(edit.preedit().map(|open| open.text.as_str()), Some("ni"));
    assert!(!edit.ime(&preedit("", None)) && edit.preedit().is_none());
    let mut committed = selecting("hello world", 5, 11);
    assert!(committed.ime(&ImeEvent::Commit("!".to_owned())));
    assert_eq!(committed.text(), "hello!");
    let mut disabled = selecting("hello world", 5, 11);
    disabled.ime(&ImeEvent::Disabled);
    assert_eq!(disabled.selection(), Some(5..11));
    let mut shown = TextEdit::new("ab");
    assert_eq!(shown.display(), ("ab".to_owned(), 2..2));
    shown.left(false);
    shown.ime(&preedit("\u{4f60}\u{597d}", Some((3, 6))));
    assert_eq!(shown.display(), ("a\u{4f60}\u{597d}b".to_owned(), 1..7));
    assert_eq!(st(&shown), ("ab", 1, 1));
    shown.ime(&preedit("a\nb\u{0}", None));
    assert_eq!(shown.preedit().map(|open| open.text.as_str()), Some("ab"));
    assert!(!shown.ime(&preedit(&"x".repeat(5000), None)));
    assert_eq!(shown.preedit().map(|open| open.text.len()), Some(1024));
}

#[test]
fn a_preedit_caret_is_ordered_cut_to_the_text_and_kept_on_character_boundaries() {
    let max = usize::MAX;
    let rows = [
        (None, None),
        (Some((1, 1)), Some(0..0)),
        (Some((6, 3)), Some(3..6)),
        (Some((100, 1)), Some(0..6)),
        (Some((max, max)), Some(6..6)),
        (Some((1, 4)), Some(0..3)),
    ];
    for (caret, want) in rows {
        let open = Preedit {
            text: "\u{4f60}\u{597d}".to_owned(),
            caret,
        };
        assert_eq!(open.caret_range(), want, "{caret:?}");
    }
}

fn cuts(text: &str) -> Vec<usize> {
    let mut cuts: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    cuts.push(text.len());
    cuts
}

fn scrub(text: &str, room: usize) -> String {
    let kept = |c: &char| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}');
    let mut text: String = text.chars().filter(kept).collect();
    while text.len() > room {
        text.pop();
    }
    text
}

#[derive(Default)]
struct Model {
    text: String,
    cursor: usize,
    anchor: usize,
}

impl Model {
    fn span(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    fn beside(&self, from: usize, forward: bool) -> usize {
        let cuts = cuts(&self.text);
        let end = self.text.len();
        match forward {
            true => cuts.into_iter().find(|&cut| cut > from).unwrap_or(end),
            false => cuts.into_iter().rev().find(|&cut| cut < from).unwrap_or(0),
        }
    }

    fn splice(&mut self, from: usize, to: usize, add: &str) {
        self.text.replace_range(from..to, add);
        let end = from + add.len();
        let cuts = cuts(&self.text);
        self.cursor = cuts.into_iter().find(|&cut| cut >= end).unwrap();
        self.anchor = self.cursor;
    }

    fn insert(&mut self, text: &str) -> bool {
        let (from, to) = self.span();
        let added = scrub(text, 1024 - (self.text.len() - (to - from)));
        if !added.is_empty() {
            self.splice(from, to, &added);
        }
        !added.is_empty()
    }

    fn erase(&mut self, forward: bool) -> bool {
        let (from, to) = self.span();
        let (from, to) = match (from != to, forward) {
            (true, _) => (from, to),
            (false, true) => (to, self.beside(to, true)),
            (false, false) => (self.beside(from, false), from),
        };
        self.splice(from, to, "");
        from != to
    }

    fn go(&mut self, to: usize, extend: bool) {
        self.cursor = to;
        self.anchor = if extend { self.anchor } else { to };
    }

    fn walk(&mut self, forward: bool, extend: bool) {
        let (from, to) = self.span();
        let target = match (from != to && !extend, forward) {
            (true, true) => to,
            (true, false) => from,
            (false, _) => self.beside(self.cursor, forward),
        };
        self.go(target, extend);
    }
}

#[test]
fn random_operation_streams_agree_with_a_naive_model_and_keep_every_invariant() {
    let words = "a|xyz|\u{e9}|e\u{301}|\u{301}|\u{6df7}\u{97f3}|\u{1F1E9}|\u{1F1EA}|\u{1112}\u{1161}|\u{11AB}|\
                 \u{200D}|\u{5e9}\u{5dc}|a\nb\tc||\u{2028}";
    let long = [FAMILY.to_owned(), "w".repeat(700), "\u{6df7}".repeat(300)];
    let words: Vec<String> = words.split('|').map(str::to_owned).chain(long).collect();
    for seed in [0x5EED_0001u64, 0x5EED_0002, 0x5EED_0003] {
        let mut rng = SplitMix64(seed);
        let (mut edit, mut model) = (TextEdit::default(), Model::default());
        for step in 0..1500 {
            let context = format!("seed {seed:#x} step {step}");
            let word = &words[rng.below(words.len())];
            let (extend, forward) = (rng.below(2) == 0, rng.below(2) == 0);
            match rng.below(8) {
                0..=2 => assert_eq!(edit.insert(word), model.insert(word), "{context}"),
                3 => assert_eq!(edit.backspace(), model.erase(false), "{context}"),
                4 => assert_eq!(edit.delete(), model.erase(true), "{context}"),
                5 => {
                    [TextEdit::left, TextEdit::right][usize::from(forward)](&mut edit, extend);
                    model.walk(forward, extend);
                }
                6 => {
                    [TextEdit::home, TextEdit::end][usize::from(forward)](&mut edit, extend);
                    model.go(if forward { model.text.len() } else { 0 }, extend);
                }
                _ => {
                    let index = rng.below(model.text.len() + 8);
                    let cuts = cuts(&model.text);
                    let floor = cuts.into_iter().rev().find(|&cut| cut <= index);
                    edit.move_to(index, extend);
                    model.go(floor.unwrap(), extend);
                }
            }
            let want = (&*model.text, model.anchor, model.cursor);
            assert_eq!(st(&edit), want, "{context}");
            let boundaries = cuts(edit.text());
            assert!(boundaries.contains(&edit.cursor()) && boundaries.contains(&edit.anchor()));
            assert!(edit.text().len() <= 1024 && !edit.text().contains(|c: char| c.is_control()));
        }
    }
}
