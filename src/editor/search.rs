//! Find and replace in the editor: two fields below the text.
use super::buffer::{Buffer, Kind, Point};
use crate::{
    find::{self, Hit},
    widgets::TextField,
};

#[derive(Default)]
pub struct Search {
    pub find: TextField,
    pub with: TextField,
    pub case: bool,
    /// The keyboard is in the second field.
    pub replacing: bool,
    /// The keyboard is in the bar and not in the text.
    pub typing: bool,
    pub hits: Vec<Hit>,
    pub more: bool,
    pub current: Option<usize>,
    /// Where the query was begun. A longer query searches from there again.
    pub from: Point,
    /// The text, the query and the version that the hits belong to.
    known: Option<(String, bool, u64)>,
}

impl Search {
    /// Look again if the text or the query changed. The current match is the
    /// first one at or after `from`.
    pub fn refresh(&mut self, buffer: &Buffer) {
        let now = (self.find.to_string(), self.case, buffer.version());
        if self.known.as_ref() == Some(&now) {
            return;
        }
        (self.hits, self.more) = if self.find.is_empty() {
            (vec![], false)
        } else {
            find::search(buffer.lines(), &self.find, self.case, find::LIMIT)
        };
        self.known = Some(now);
        self.current = None;
        self.near();
    }

    fn near(&mut self) {
        let at = self.hits.partition_point(|h| (h.line, h.start) < self.from);
        let at = if at < self.hits.len() { at } else { 0 };
        self.current = (!self.hits.is_empty()).then_some(at);
    }

    pub fn hit(&self) -> Option<Hit> {
        self.hits.get(self.current?).copied()
    }

    /// Go to the next match or the one before, seen from the cursor.
    pub fn step(&mut self, buffer: &mut Buffer, delta: isize) {
        self.refresh(buffer);
        let count = self.hits.len();
        if count == 0 {
            return;
        }
        let on = |hit: Hit| (hit.line, hit.start) == buffer.cursor;
        let next = match self.current.filter(|&i| on(self.hits[i])) {
            Some(i) => (i as isize + delta).rem_euclid(count as isize) as usize,
            None => {
                let at = buffer.cursor;
                let after = self.hits.partition_point(|h| (h.line, h.start) < at);
                if delta < 0 {
                    (after + count - 1) % count
                } else {
                    after % count
                }
            }
        };
        self.current = Some(next);
        self.show(buffer);
    }

    /// Put the cursor on the current match.
    pub fn show(&mut self, buffer: &mut Buffer) {
        if let Some(hit) = self.hit() {
            buffer.cursor = (hit.line, hit.start);
            buffer.anchor = None;
        }
    }

    /// Replace the match under the cursor and go to the next one. A first call
    /// away from any match only goes there, so nothing unseen is replaced.
    pub fn replace(&mut self, buffer: &mut Buffer) {
        self.refresh(buffer);
        let on = |h: &Hit| (h.line, h.start) == buffer.cursor;
        let Some(hit) = self.hit().filter(on) else {
            return self.step(buffer, 1);
        };
        let (from, to) = ((hit.line, hit.start), (hit.line, hit.end));
        buffer.replace(from, to, &self.with, Kind::Other);
        self.from = buffer.cursor;
        self.refresh(buffer);
        self.show(buffer);
    }

    /// Replace every match as one step. Returns how many, or None if the text
    /// would get larger than `limit` bytes.
    pub fn replace_all(&mut self, buffer: &mut Buffer, limit: usize) -> Option<usize> {
        if self.find.is_empty() {
            return Some(0);
        }
        let (hits, _) = find::search(buffer.lines(), &self.find, self.case, usize::MAX);
        let size: usize = buffer.lines().iter().map(|l| l.len() + 1).sum();
        let gone: usize = hits.iter().map(|h| h.end - h.start).sum();
        if size - gone + hits.len().saturating_mul(self.with.len()) > limit {
            return None;
        }
        let count = hits.len();
        let parts = hits.into_iter();
        let parts = parts.map(|h| ((h.line, h.start), (h.line, h.end), self.with.to_string()));
        buffer.replace_all(parts.collect(), Kind::Other);
        self.from = buffer.cursor;
        self.refresh(buffer);
        Some(count)
    }

    pub fn status(&self) -> String {
        let more = if self.more { "+" } else { "" };
        match (self.current, self.hits.len()) {
            _ if self.find.is_empty() => String::new(),
            (Some(i), count) => format!("{}/{count}{more}", i + 1),
            _ => "None".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(text: &str, find: &str, with: &str) -> (Buffer, Search) {
        let buffer = Buffer::new(text.split('\n').map(str::to_owned).collect());
        let search = Search {
            find: find.into(),
            with: with.into(),
            ..Default::default()
        };
        (buffer, search)
    }

    #[test]
    fn replacing_goes_match_by_match_and_shows_each_first() {
        let (mut b, mut s) = search("one ONE\ntwo one", "one", "oneone");
        b.cursor = (0, 1);
        s.replace(&mut b);
        assert_eq!(
            (b.lines().join("\n").as_str(), b.cursor),
            ("one ONE\ntwo one", (0, 4))
        );
        s.replace(&mut b);
        // The new text holds the query, and is not replaced again.
        assert_eq!(b.lines()[0], "one oneone");
        assert_eq!((b.cursor, s.status().as_str()), ((1, 4), "4/4"));
        s.step(&mut b, -1);
        assert_eq!(b.cursor, (0, 7));
        s.case = true;
        s.refresh(&b);
        assert_eq!(s.hits.len(), 4);
    }

    #[test]
    fn replacing_all_is_one_step_and_minds_the_size() {
        let text = vec!["a한a"; 12_000].join("\n");
        let (mut b, mut s) = search(&text, "a", "bb");
        assert_eq!(s.replace_all(&mut b, 1 << 20), Some(24_000));
        assert_eq!(b.lines()[11_999], "bb한bb");
        assert!(b.undo());
        assert_eq!(b.lines().join("\n"), text);
        assert!(!b.undo());
        assert_eq!(s.replace_all(&mut b, 1000), None);
        assert_eq!(b.lines()[0], "a한a");
    }
}
