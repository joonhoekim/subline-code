//! Whether pasted text came up on a screen, and what stands in front of it.

/// How agents show a long paste that they fold: `[Pasted text #1 +20 lines]`,
/// `[Pasted Content 1234 chars]`.
const FOLDED: &str = "[pasted";
/// Characters of a line that are enough to know it, as an input box may wrap it.
const START: usize = 16;

fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A row, and whether other text stands in front of the mark there.
type Row = (usize, bool);

/// What to look for: the beginning of the text, a folded paste, or the last
/// line when an input box shows only the end of a long text.
pub struct Marks {
    first: String,
    last: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Found {
    first: Vec<Row>,
    folded: Vec<Row>,
    last: Vec<Row>,
}

impl Marks {
    pub fn new(text: &str) -> Self {
        let mut lines = text.lines().map(squeeze).filter(|l| !l.is_empty());
        let start = |line: String| line.chars().take(START).collect::<String>();
        Self {
            first: lines.next().map(start).unwrap_or_default(),
            last: lines.next_back().map(start),
        }
    }

    pub fn find(&self, rows: &[String]) -> Found {
        let mut found = Found::default();
        for (i, row) in rows.iter().enumerate() {
            let row = squeeze(row);
            let at = |mark: &str| {
                let at = row.rfind(mark).filter(|_| !mark.is_empty())?;
                Some((i, row[..at].contains(char::is_alphanumeric)))
            };
            found.first.extend(at(&self.first));
            if let Some(last) = &self.last {
                found.last.extend(at(last));
                let low = row.to_ascii_lowercase();
                let folded = low.rfind(FOLDED);
                let beside = |at: usize| (i, row[..at].contains(char::is_alphanumeric));
                found.folded.extend(folded.map(beside));
            }
        }
        found
    }
}

impl Found {
    /// None while the text did not come up since `old`. Otherwise whether other
    /// text stands in front of it. Only its beginning can tell.
    pub fn new_since(&self, old: &Self) -> Option<bool> {
        for (old, now) in [(&old.first, &self.first), (&old.folded, &self.folded)] {
            if appeared(old, now) {
                // A line that was there already, such as a hint below the
                // input, can have the same words.
                let new = now.iter().rfind(|row| !old.contains(row));
                return new.or(now.last()).map(|(_, beside)| *beside);
            }
        }
        appeared(&old.last, &self.last).then_some(false)
    }
}

/// Whether a mark came up again below or beside those from before. Output that
/// scrolls moves an old one up, which is no sign of a new one.
fn appeared(old: &[Row], now: &[Row]) -> bool {
    let last = |rows: &[Row]| rows.last().map(|(row, _)| *row);
    now.len() > old.len() || last(now) > last(old)
}

#[cfg(test)]
mod tests {
    use super::{Marks, appeared as appeared_at};

    fn appeared(old: &[usize], now: &[usize]) -> bool {
        let rows = |r: &[usize]| r.iter().map(|&i| (i, false)).collect::<Vec<_>>();
        appeared_at(&rows(old), &rows(now))
    }

    fn rows(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|r| r.to_string()).collect()
    }

    #[test]
    fn text_before_the_line_is_told_from_a_prompt() {
        let line = "Workers need attention. Run: slc task inbox";
        let rows = rows(&[
            "Workers need attention. Run:",
            "│ ❯ Workers need attention. R │",
            "> 초안 Workers need attention.",
            "nothing",
        ]);
        let found = Marks::new(line).find(&rows);
        assert_eq!(found.first, [(0, false), (1, false), (2, true)]);
    }

    #[test]
    fn an_earlier_line_that_scrolls_is_not_the_new_one() {
        assert!(!appeared(&[], &[]));
        assert!(appeared(&[], &[20]));
        assert!(!appeared(&[12], &[12]));
        assert!(!appeared(&[12], &[9]), "scrolled by output");
        assert!(!appeared(&[4, 12], &[1, 9]));
        assert!(appeared(&[12], &[9, 20]));
        assert!(appeared(&[2], &[20]), "the old one scrolled away");
    }

    #[test]
    fn a_long_paste_shows_folded_or_by_its_end() {
        let marks = Marks::new("2 review notes on the code\n\n1. a.rs:2\nName the thing it does");
        let old = marks.find(&rows(&["> "]));
        let since = |now: &[&str]| marks.find(&rows(now)).new_since(&old);
        assert_eq!(since(&["> "]), None);
        assert_eq!(since(&["> 2 review notes on the", "  code"]), Some(false));
        assert_eq!(since(&["> [Pasted text #1 +3 lines]"]), Some(false));
        assert_eq!(since(&["> fix [Pasted text #1 +3 lines]"]), Some(true));
        assert_eq!(since(&["│ Name the thing it does │"]), Some(false));
        // A hint below the input has the same word and stays where it is.
        let word = Marks::new("edits");
        let old = word.find(&rows(&["> ", "accept edits on"]));
        let now = word.find(&rows(&["> edits", "accept edits on"]));
        assert_eq!(now.new_since(&old), Some(false));
        let now = word.find(&rows(&["> no edits", "accept edits on"]));
        assert_eq!(now.new_since(&old), Some(true));
        // A line of its own never folds, so such a row is something else.
        let line = Marks::new("Read it");
        let old = line.find(&rows(&["> "]));
        let now = line.find(&rows(&["> [Pasted text #1 +3 lines]"]));
        assert_eq!(now.new_since(&old), None);
    }
}
