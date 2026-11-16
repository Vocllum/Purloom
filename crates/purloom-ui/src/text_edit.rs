use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::ImeEvent;

const MAX_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// Byte range of the caret or the converted clause in `text`, as the input method gave it.
    pub caret: Option<(usize, usize)>,
}

impl Preedit {
    /// The caret range ordered, cut to the text and moved back to character boundaries.
    pub fn caret_range(&self) -> Option<Range<usize>> {
        let (a, b) = self.caret?;
        let (a, b) = (floor_char(&self.text, a), floor_char(&self.text, b));
        Some(a.min(b)..a.max(b))
    }
}

/// Single-line text with a cursor and a selection anchor, both always on grapheme boundaries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    text: String,
    cursor: usize,
    anchor: usize,
    preedit: Option<Preedit>,
}

fn floor_char(text: &str, at: usize) -> usize {
    (0..=at.min(text.len()))
        .rev()
        .find(|&index| text.is_char_boundary(index))
        .unwrap_or(0)
}

fn clean(text: &str, limit: usize) -> String {
    let kept: String = text
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
        .collect();
    kept[..floor_char(&kept, limit)].to_owned()
}

impl TextEdit {
    pub fn new(text: &str) -> Self {
        let mut edit = Self::default();
        edit.set_text(text);
        edit
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        let (from, to) = (self.cursor.min(self.anchor), self.cursor.max(self.anchor));
        (from != to).then_some(from..to)
    }

    pub fn preedit(&self) -> Option<&Preedit> {
        self.preedit.as_ref()
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = clean(text, MAX_BYTES);
        self.preedit = None;
        self.cursor = self.text.len();
        self.anchor = self.cursor;
    }

    /// Replaces the selection; returns whether the text changed.
    pub fn insert(&mut self, text: &str) -> bool {
        self.preedit = None;
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        let room = MAX_BYTES.saturating_sub(self.text.len() - range.len());
        let added = clean(text, room);
        if added.is_empty() {
            return false;
        }
        self.text.replace_range(range.clone(), &added);
        self.place(range.start + added.len());
        true
    }

    pub fn backspace(&mut self) -> bool {
        self.preedit = None;
        let before = self.previous(self.cursor)..self.cursor;
        self.remove(self.selection().unwrap_or(before))
    }

    pub fn delete(&mut self) -> bool {
        self.preedit = None;
        let after = self.cursor..self.next(self.cursor);
        self.remove(self.selection().unwrap_or(after))
    }

    pub fn left(&mut self, extend: bool) {
        let to = match self.selection() {
            Some(range) if !extend => range.start,
            _ => self.previous(self.cursor),
        };
        self.shift(to, extend);
    }

    pub fn right(&mut self, extend: bool) {
        let to = match self.selection() {
            Some(range) if !extend => range.end,
            _ => self.next(self.cursor),
        };
        self.shift(to, extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.shift(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.shift(self.text.len(), extend);
    }

    /// Moves the cursor to the grapheme boundary at or before `index`.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        self.shift(self.floor(index), extend);
    }

    pub fn select_all(&mut self) {
        self.shift(0, false);
        self.shift(self.text.len(), true);
    }

    pub fn copy(&self) -> Option<String> {
        self.selection().map(|range| self.text[range].to_owned())
    }

    pub fn cut(&mut self) -> Option<String> {
        let copied = self.copy()?;
        self.backspace();
        Some(copied)
    }

    pub fn paste(&mut self, text: &str) -> bool {
        self.insert(text)
    }

    /// Applies one input-method event; returns whether the text changed.
    pub fn ime(&mut self, event: &ImeEvent) -> bool {
        match event {
            ImeEvent::Enabled => false,
            ImeEvent::Disabled => {
                self.preedit = None;
                false
            }
            ImeEvent::Commit(text) => self.insert(text),
            ImeEvent::Preedit { text, cursor } => {
                let text = clean(text, MAX_BYTES);
                let opened = self.preedit.is_none() && !text.is_empty();
                let selection = self.selection().filter(|_| opened);
                let removed = selection.is_some_and(|range| self.remove(range));
                self.preedit = (!text.is_empty()).then_some(Preedit {
                    text,
                    caret: *cursor,
                });
                removed
            }
        }
    }

    pub fn focus_lost(&mut self) {
        self.preedit = None;
    }

    /// The text with the preedit spliced in at the cursor, and the byte range the preedit occupies.
    pub fn display(&self) -> (String, Range<usize>) {
        let Some(preedit) = &self.preedit else {
            return (self.text.clone(), self.cursor..self.cursor);
        };
        let (before, after) = self.text.split_at(self.cursor);
        let shown = [before, &preedit.text, after].concat();
        (shown, self.cursor..self.cursor + preedit.text.len())
    }

    fn remove(&mut self, range: Range<usize>) -> bool {
        self.text.replace_range(range.clone(), "");
        self.place(range.start);
        !range.is_empty()
    }

    fn place(&mut self, index: usize) {
        self.cursor = self.ceil(index);
        self.anchor = self.cursor;
    }

    fn shift(&mut self, to: usize, extend: bool) {
        self.preedit = None;
        self.cursor = to;
        if !extend {
            self.anchor = to;
        }
    }

    fn boundaries(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        let starts = self.text.grapheme_indices(true).map(|(at, _)| at);
        starts.chain(std::iter::once(self.text.len()))
    }

    fn floor(&self, index: usize) -> usize {
        self.boundaries().rev().find(|&at| at <= index).unwrap_or(0)
    }

    fn previous(&self, index: usize) -> usize {
        self.boundaries().rev().find(|&at| at < index).unwrap_or(0)
    }

    fn ceil(&self, index: usize) -> usize {
        let end = self.text.len();
        self.boundaries().find(|&at| at >= index).unwrap_or(end)
    }

    fn next(&self, index: usize) -> usize {
        let end = self.text.len();
        self.boundaries().find(|&at| at > index).unwrap_or(end)
    }
}
