//! The text being edited, its cursor and what can be undone. Every change goes
//! through one function, so undo, colours and the search follow all of them.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// A line and a byte in it, between two characters as the user sees them.
pub type Point = (usize, usize);

/// Text that undo keeps. The oldest steps go first.
const HISTORY: usize = 16 * 1024 * 1024;

#[derive(Debug)]
struct Change {
    at: Point,
    removed: String,
    added: String,
}

#[derive(Debug)]
struct Step {
    changes: Vec<Change>,
    /// The cursor and the selection before.
    before: (Point, Option<Point>),
    kind: Kind,
}

/// Typing in one place is undone word by word and not letter by letter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Typing,
    Erasing,
    Other,
}

/// Lines that took the place of others, for what is kept by line.
#[derive(Clone, Debug, PartialEq)]
pub struct Splice {
    pub old: Range<usize>,
    pub new: usize,
}

#[derive(Debug)]
pub struct Buffer {
    lines: Vec<String>,
    pub cursor: Point,
    pub anchor: Option<Point>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    size: usize,
    version: u64,
    splices: Vec<Splice>,
}

fn end_of(at: Point, text: &str) -> Point {
    match text.rsplit_once('\n') {
        Some((above, last)) => (at.0 + above.matches('\n').count() + 1, last.len()),
        None => (at.0, at.1 + text.len()),
    }
}

impl Buffer {
    pub fn new(lines: Vec<String>) -> Self {
        Self {
            lines,
            cursor: (0, 0),
            anchor: None,
            undo: vec![],
            redo: vec![],
            size: 0,
            version: 0,
            splices: vec![],
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Different after every change.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The lines that changed since the last call.
    pub fn take_splices(&mut self) -> Vec<Splice> {
        std::mem::take(&mut self.splices)
    }

    /// The nearest place that exists and does not split a character.
    pub fn clamp(&self, (line, byte): Point) -> Point {
        let line = line.min(self.lines.len() - 1);
        let text = &self.lines[line];
        if byte >= text.len() {
            return (line, text.len());
        }
        let mut starts = text.grapheme_indices(true).map(|(at, _)| at);
        (line, starts.rfind(|&at| at <= byte).unwrap_or(0))
    }

    pub fn end(&self) -> Point {
        let last = self.lines.len() - 1;
        (last, self.lines[last].len())
    }

    pub fn selection(&self) -> Option<(Point, Point)> {
        let anchor = self.anchor.filter(|&a| a != self.cursor)?;
        Some((anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    pub fn text(&self, from: Point, to: Point) -> String {
        if from.0 == to.0 {
            return self.lines[from.0][from.1..to.1].to_owned();
        }
        let mut out = self.lines[from.0][from.1..].to_owned();
        for line in &self.lines[from.0 + 1..to.0] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&self.lines[to.0][..to.1]);
        out
    }

    fn swap(&mut self, from: Point, to: Point, text: &str) -> String {
        let removed = self.text(from, to);
        let tail = self.lines[to.0][to.1..].to_owned();
        let mut new = text.split('\n');
        let first = new.next().unwrap_or_default();
        let line = &mut self.lines[from.0];
        line.truncate(from.1);
        line.push_str(first);
        let mut rest: Vec<String> = new.map(str::to_owned).collect();
        rest.last_mut()
            .unwrap_or(&mut self.lines[from.0])
            .push_str(&tail);
        let added = rest.len() + 1;
        if from.0 != to.0 || !rest.is_empty() {
            self.lines.splice(from.0 + 1..to.0 + 1, rest);
        }
        self.version += 1;
        self.splices.push(Splice {
            old: from.0..to.0 + 1,
            new: added,
        });
        removed
    }

    /// Put `text` in the place of a range as one step.
    pub fn replace(&mut self, from: Point, to: Point, text: &str, kind: Kind) {
        self.replace_all(vec![(from, to, text.to_owned())], kind);
    }

    /// Several places at once, in their order and apart from each other. They
    /// are undone together.
    pub fn replace_all(&mut self, parts: Vec<(Point, Point, String)>, kind: Kind) {
        let before = (self.cursor, self.anchor);
        let mut changes = vec![];
        let mut cursor = None;
        // From the end, so that the places above stay where they are.
        for (from, to, added) in parts.into_iter().rev() {
            let removed = self.swap(from, to, &added);
            cursor.get_or_insert_with(|| end_of(from, &added));
            if removed != added {
                self.size += removed.len() + added.len();
                changes.push(Change {
                    at: from,
                    removed,
                    added,
                });
            }
        }
        let Some(cursor) = cursor else {
            return;
        };
        self.cursor = self.clamp(cursor);
        self.anchor = None;
        for step in self.redo.drain(..) {
            self.size -= step.size();
        }
        if changes.is_empty() {
            return;
        }
        if !self.join(&changes, kind) {
            self.undo.push(Step {
                changes,
                before,
                kind,
            });
        }
        let mut old = 0;
        while self.size > HISTORY && old + 1 < self.undo.len() {
            self.size -= self.undo[old].size();
            old += 1;
        }
        self.undo.drain(..old);
    }

    /// Add typing that goes on in the same word to the last step.
    fn join(&mut self, changes: &[Change], kind: Kind) -> bool {
        let ([new], Some(step)) = (changes, self.undo.last_mut()) else {
            return false;
        };
        let [last] = &mut step.changes[..] else {
            return false;
        };
        if step.kind != kind || (new.added.clone() + &new.removed).contains('\n') {
            return false;
        }
        let space = |text: &str| text.ends_with(char::is_whitespace);
        match kind {
            Kind::Typing
                if new.removed.is_empty()
                    && end_of(last.at, &last.added) == new.at
                    && (space(&new.added) || !space(&last.added)) =>
            {
                last.added.push_str(&new.added);
            }
            Kind::Erasing if end_of(new.at, &new.removed) == last.at => {
                last.removed.insert_str(0, &new.removed);
                last.at = new.at;
            }
            Kind::Erasing if new.at == last.at => last.removed.push_str(&new.removed),
            _ => return false,
        }
        true
    }

    /// End the step that typing goes on in.
    pub fn settle(&mut self) {
        if let Some(step) = self.undo.last_mut() {
            step.kind = Kind::Other;
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut step) = self.undo.pop() else {
            return false;
        };
        for change in step.changes.iter().rev() {
            let to = end_of(change.at, &change.added);
            self.swap(change.at, to, &change.removed);
        }
        let now = (self.cursor, self.anchor);
        (self.cursor, self.anchor) = step.before;
        step.before = now;
        step.kind = Kind::Other;
        self.redo.push(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut step) = self.redo.pop() else {
            return false;
        };
        for change in &step.changes {
            let to = end_of(change.at, &change.removed);
            self.swap(change.at, to, &change.added);
        }
        let now = (self.cursor, self.anchor);
        (self.cursor, self.anchor) = step.before;
        step.before = now;
        self.undo.push(step);
        true
    }

    /// The place one character before or after.
    pub fn step(&self, (line, byte): Point, forward: bool) -> Point {
        let text = &self.lines[line];
        if forward {
            match text[byte..].graphemes(true).next() {
                Some(g) => (line, byte + g.len()),
                None if line + 1 < self.lines.len() => (line + 1, 0),
                None => (line, byte),
            }
        } else {
            match text[..byte].graphemes(true).next_back() {
                Some(g) => (line, byte - g.len()),
                None if line > 0 => (line - 1, self.lines[line - 1].len()),
                None => (line, byte),
            }
        }
    }

    /// The end of the next word or the start of the one before.
    pub fn word(&self, at: Point, forward: bool) -> Point {
        let (line, byte) = at;
        let text = &self.lines[line];
        let word = |s: &str| s.chars().any(|c| c.is_alphanumeric() || c == '_');
        let mut parts = text.split_word_bound_indices();
        let found = if forward {
            let mut ends = parts.map(|(i, s)| (i + s.len(), s));
            let found = ends.find(|&(end, s)| end > byte && word(s));
            found
                .map(|(end, _)| end)
                .or((byte < text.len()).then_some(text.len()))
        } else {
            let found = parts.rfind(|&(i, s)| i < byte && word(s));
            found.map(|(start, _)| start).or((byte > 0).then_some(0))
        };
        match found {
            Some(byte) => (line, byte),
            None => self.step(at, forward),
        }
    }
}

impl Step {
    fn size(&self) -> usize {
        let sizes = self.changes.iter().map(|c| c.removed.len() + c.added.len());
        sizes.sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        Buffer::new(text.split('\n').map(str::to_owned).collect())
    }

    fn text(b: &Buffer) -> String {
        b.lines().join("\n")
    }

    fn typed(b: &mut Buffer, text: &str) {
        for c in text.chars() {
            let at = b.cursor;
            b.replace(at, at, &c.to_string(), Kind::Typing);
        }
    }

    #[test]
    fn typing_is_undone_by_words_and_a_new_change_ends_redo() {
        let mut b = buffer("");
        typed(&mut b, "let 한글 = 1");
        assert!(b.undo());
        assert_eq!(text(&b), "let 한글 = ");
        b.undo();
        assert_eq!(text(&b), "let 한글 ");
        b.redo();
        assert_eq!(text(&b), "let 한글 = ");
        typed(&mut b, "2");
        assert!(!b.redo());
        while b.undo() {}
        assert_eq!((text(&b).as_str(), b.cursor), ("", (0, 0)));
        while b.redo() {}
        assert_eq!(text(&b), "let 한글 = 2");
        assert_eq!(b.size, b.undo.iter().map(Step::size).sum::<usize>());
    }

    #[test]
    fn several_places_change_and_return_as_one_step() {
        let mut b = buffer("a b\nb\nc b");
        let part = |line, byte| ((line, byte), (line, byte + 1), "x\ny".to_owned());
        b.cursor = (1, 0);
        b.replace_all(vec![part(0, 2), part(1, 0), part(2, 2)], Kind::Other);
        assert_eq!(text(&b), "a x\ny\nx\ny\nc x\ny");
        assert!(b.undo());
        assert_eq!((text(&b).as_str(), b.cursor), ("a b\nb\nc b", (1, 0)));
        assert!(!b.undo() && b.redo());
        assert_eq!(text(&b), "a x\ny\nx\ny\nc x\ny");
        // Lines kept elsewhere can follow by these.
        let mut count = 3;
        for s in b.take_splices() {
            count = count - s.old.len() + s.new;
        }
        assert_eq!(count, b.lines().len());
    }

    #[test]
    fn moves_respect_what_the_user_sees_as_a_character() {
        let b = buffer("e\u{301}👨‍👩‍👧 foo_bar\nnext");
        let one = b.step((0, 0), true);
        assert_eq!(one, (0, 3));
        assert_eq!(b.clamp((0, 1)), (0, 0));
        assert_eq!(b.step((1, 0), false), (0, b.lines()[0].len()));
        let end = b.lines()[0].len();
        assert_eq!(b.word((0, 3), true), (0, end));
        assert_eq!(b.word((0, end), false), (0, end - 7));
        assert_eq!(b.word((0, end), true), (1, 0));
        assert_eq!(b.text((0, end - 3), (1, 2)), "bar\nne");
    }
}
