//! Type to narrow a list of rows by fuzzy matching. The dialog supplies the
//! text of each row and gets back its position. Only rows on screen are drawn,
//! and a longer query searches only what the shorter one found.
use super::{Edit, List, TextField};
use crate::{Action, theme, ui::Layout};
use crossterm::event::{Event, KeyModifiers, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::Block,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const QUERY_LIMIT: usize = 256;

pub struct Finder {
    rows: Vec<String>,
    query: TextField,
    /// Positions in `rows`, best match first, or in their own order while
    /// there is no query.
    found: Vec<u32>,
    list: List,
    /// The user chose a row. Until then the first one is selected.
    moved: bool,
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    /// Enter, Esc, clicks and keys the dialog may use.
    Ignored,
    Handled,
}

impl Finder {
    pub fn new(rows: Vec<String>) -> Self {
        let mut finder = Self {
            rows: vec![],
            query: TextField::default(),
            found: vec![],
            list: List::default(),
            moved: false,
        };
        finder.replace(rows);
        finder
    }

    /// Take new rows, from a background reader for example, and keep the query.
    pub fn replace(&mut self, rows: Vec<String>) {
        let selected = self.selected().filter(|_| self.moved);
        let selected = selected.map(|i| self.rows[i].clone());
        self.rows = rows;
        self.found = (0..self.rows.len() as u32).collect();
        self.search();
        let index = selected.and_then(|text| {
            self.found
                .iter()
                .position(|&i| self.rows[i as usize] == text)
        });
        self.list.reset(index.unwrap_or(0));
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The position of the selected row in the rows given to `new`.
    pub fn selected(&self) -> Option<usize> {
        self.found.get(self.list.index).map(|&i| i as usize)
    }

    /// Select a row by its position in the rows given to `new`.
    pub fn select(&mut self, row: usize) {
        if let Some(i) = self.found.iter().position(|&i| i as usize == row) {
            self.list.select(i);
        }
    }

    pub fn event(&mut self, event: &Event) -> Reply {
        let old = self.query.to_string();
        match event {
            Event::Paste(text) => self.query.insert_clipped(text, QUERY_LIMIT),
            Event::Mouse(m) if m.kind == MouseEventKind::ScrollUp => self.list.scroll(-3),
            Event::Mouse(m) if m.kind == MouseEventKind::ScrollDown => self.list.scroll(3),
            Event::Key(k) => {
                use crossterm::event::KeyCode::{Char, Down, PageDown, PageUp, Up};
                if matches!(k.code, Up | Down | PageUp | PageDown) {
                    self.list.key(k, self.found.len(), 8);
                    self.moved = true;
                    return Reply::Handled;
                }
                if matches!(k.code, Char(_)) && k.modifiers.contains(KeyModifiers::ALT) {
                    return Reply::Ignored;
                }
                match self.query.key(k) {
                    Ok(Edit::Ignored) => return Reply::Ignored,
                    Ok(_) if self.query.len() > QUERY_LIMIT => self.query = old.clone().into(),
                    _ => {}
                }
            }
            _ => return Reply::Ignored,
        }
        if self.query != old.as_str() {
            // A longer query cannot match a row the shorter one missed, except
            // that a capital letter changes how letters compare.
            let same_case = capitals(&self.query) == capitals(&old);
            if old.is_empty() || !self.query.starts_with(&old) || !same_case {
                self.found = (0..self.rows.len() as u32).collect();
            }
            self.search();
            self.list.reset(0);
            self.moved = false;
        }
        Reply::Handled
    }

    fn search(&mut self) {
        let query = Query::new(&self.query);
        if query.is_empty() {
            return;
        }
        let mut scored: Vec<_> = self
            .found
            .iter()
            .filter_map(|&i| {
                let row = &self.rows[i as usize];
                query.score(row, None).map(|score| (-score, row.len(), i))
            })
            .collect();
        scored.sort_unstable();
        self.found = scored.into_iter().map(|(_, _, i)| i).collect();
    }

    /// The query in the first row and the matches below. `action` receives the
    /// position in the rows given to `new`.
    pub fn draw(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        area: Rect,
        action: fn(usize) -> Action,
    ) {
        let p = theme::get();
        let mut rows = area.rows();
        let Some(top) = rows.next() else { return };
        f.render_widget(Line::from("⌕ ".fg(p.mint)), top);
        let count = format!(" {}/{}", self.found.len(), self.rows.len());
        let width = count.len() as u16;
        if top.width > width + 12 {
            f.render_widget(Line::from(count.fg(p.muted)).right_aligned(), top);
        }
        let field = Rect {
            x: top.x + 2,
            width: top
                .width
                .saturating_sub(if top.width > width + 12 { width + 2 } else { 2 }),
            ..top
        };
        self.query.draw(f, field, true, p.text);
        if self.found.is_empty() {
            if let Some(r) = rows.next() {
                f.render_widget(Line::from("  No matches".fg(p.muted)), r);
            }
            return;
        }
        let query = Query::new(&self.query);
        let capacity = usize::from(area.height - 1);
        let first = self.list.first(self.found.len(), capacity);
        for (n, r) in (first..self.found.len()).zip(rows) {
            let row = self.found[n] as usize;
            let selected = n == self.list.index;
            if selected {
                f.render_widget(Block::new().bg(p.selected), r);
            }
            let text = if selected { p.mint } else { p.text };
            let mut spans = vec![(if selected { "› " } else { "  " }).fg(p.mint)];
            spans.extend(highlight(
                &self.rows[row],
                &query,
                usize::from(r.width.saturating_sub(2)),
                Style::new().fg(text),
                Style::new().fg(p.gold).bold(),
            ));
            f.render_widget(Line::from(spans), r);
            layout.add(r, action(row));
        }
    }
}

/// Cut a long row at its start, where a path says least, and mark the letters
/// that matched. Control characters show as spaces.
pub fn highlight(
    row: &str,
    query: &Query,
    width: usize,
    plain: Style,
    hit: Style,
) -> Vec<Span<'static>> {
    let mut hits = vec![];
    query.score(row, Some(&mut hits));
    hits.sort_unstable();
    let mut room = width;
    let mut from = row.len();
    for (at, g) in row.grapheme_indices(true).rev() {
        if g.width() > room {
            break;
        }
        room -= g.width();
        from = at;
    }
    let mut spans: Vec<Span> = vec![];
    if from > 0
        && let Some(g) = row[from..].graphemes(true).next()
    {
        from += g.len();
        spans.push(Span::styled("…", plain));
    }
    for (at, g) in row[from..].grapheme_indices(true) {
        let at = from + at;
        let marked = hits.iter().any(|h| (at..at + g.len()).contains(h));
        let style = if marked { hit } else { plain };
        let text = if g.chars().any(char::is_control) {
            " "
        } else {
            g
        };
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push_str(text),
            _ => spans.push(Span::styled(text.to_owned(), style)),
        }
    }
    spans
}

fn capitals(text: &str) -> bool {
    text.chars().any(char::is_uppercase)
}

/// Words separated by spaces. A row must contain the letters of each word in
/// order. Capitals count only when the query has one.
pub struct Query {
    terms: Vec<Vec<char>>,
    exact: bool,
}

impl Query {
    pub fn new(text: &str) -> Self {
        Self {
            terms: text
                .split_whitespace()
                .map(|t| t.chars().collect())
                .collect(),
            exact: capitals(text),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// None when the row does not match. `hits` receives the matched bytes.
    pub fn score(&self, row: &str, mut hits: Option<&mut Vec<usize>>) -> Option<i64> {
        let mut total = 0;
        for term in &self.terms {
            total += self.term(term, row, hits.as_deref_mut())?;
        }
        Some(total)
    }

    fn fold(&self, c: char) -> char {
        if self.exact || !c.is_uppercase() {
            c
        } else {
            c.to_lowercase().next().unwrap_or(c)
        }
    }

    fn term(&self, term: &[char], row: &str, mut hits: Option<&mut Vec<usize>>) -> Option<i64> {
        // Find where the earliest match ends, then walk back to the tightest
        // match with that end. This stays linear for long rows.
        let mut wanted = term.iter();
        let mut next = wanted.next()?;
        let mut end = None;
        for (at, c) in row.char_indices() {
            if self.fold(c) == *next {
                match wanted.next() {
                    Some(c) => next = c,
                    None => {
                        end = Some(at + c.len_utf8());
                        break;
                    }
                }
            }
        }
        let end = end?;
        let mut score = 0;
        let mut wanted = term.iter().rev();
        let mut next = wanted.next();
        let mut later: Option<usize> = None;
        for (at, c) in row[..end].char_indices().rev() {
            let Some(letter) = next else { break };
            if self.fold(c) != *letter {
                continue;
            }
            score += 16;
            if let Some(later) = later {
                let gap = later - (at + c.len_utf8());
                score += if gap == 0 { 12 } else { -(gap.min(12) as i64) };
            }
            score += match row[..at].chars().next_back() {
                None | Some('/') => 14,
                Some(b) if !b.is_alphanumeric() => 10,
                Some(b) if b.is_lowercase() && c.is_uppercase() => 8,
                _ => 0,
            };
            if let Some(hits) = &mut hits {
                hits.push(at);
            }
            later = Some(at);
            next = wanted.next();
        }
        // Prefer the file name to a folder with the same letters.
        if !row[later.unwrap_or(0)..].contains('/') {
            score += 10;
        }
        Some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ViewAction;
    use crossterm::event::{KeyCode as Key, MouseEvent};
    use ratatui::{Terminal, backend::TestBackend};

    fn finder(rows: &[&str]) -> Finder {
        Finder::new(rows.iter().map(|s| s.to_string()).collect())
    }

    fn search<'a>(rows: &[&'a str], query: &str) -> Vec<&'a str> {
        let mut finder = finder(rows);
        for c in query.chars() {
            finder.event(&Event::Key(Key::Char(c).into()));
        }
        finder.found.iter().map(|&i| rows[i as usize]).collect()
    }

    #[test]
    fn matches_rank_names_and_word_starts_and_respect_capitals() {
        let rows = [
            "src/main/list.rs",
            "docs/remain.md",
            "src/main.rs",
            "README.md",
        ];
        assert_eq!(search(&rows, "main")[0], "src/main.rs");
        assert_eq!(search(&rows, "main").len(), 3);
        assert_eq!(search(&rows, "smr")[0], "src/main.rs");
        assert_eq!(search(&rows, "md read")[0], "README.md");
        assert_eq!(search(&rows, "md list"), [""; 0]);
        assert_eq!(search(&rows, "readme"), ["README.md"]);
        assert_eq!(search(&rows, "Readme"), [""; 0]);
        assert_eq!(search(&rows, " "), rows);
        assert_eq!(
            search(&["문서/보고서.md", "보관.md"], "보서"),
            ["문서/보고서.md"]
        );
    }

    #[test]
    fn editing_the_query_brings_rows_back_and_selection_names_the_given_row() {
        let mut finder = finder(&["alpha", "beta", "alphabet"]);
        finder.event(&Event::Paste("bet".into()));
        assert_eq!(finder.found.len(), 2);
        finder.event(&Event::Key(Key::Down.into()));
        assert_eq!(finder.selected(), Some(2));
        finder.replace(vec!["alphabet".into(), "none".into()]);
        assert_eq!((finder.selected(), finder.query()), (Some(0), "bet"));
        for _ in 0..3 {
            finder.event(&Event::Key(Key::Backspace.into()));
        }
        assert_eq!(finder.found.len(), 2);
        assert_eq!(finder.event(&Event::Key(Key::Enter.into())), Reply::Ignored);
        assert_eq!(finder.event(&Event::Key(Key::Esc.into())), Reply::Ignored);
        finder.event(&Event::Paste("zzz".into()));
        assert_eq!(finder.selected(), None);
    }

    #[test]
    fn rows_that_arrive_above_do_not_take_the_first_row_away_until_one_is_chosen() {
        let mut finder = finder(&["later"]);
        let rows = |rows: &[&str]| rows.iter().map(|s| s.to_string()).collect();
        finder.replace(rows(&["first", "later"]));
        assert_eq!(finder.selected(), Some(0));
        finder.event(&Event::Key(Key::Down.into()));
        finder.replace(rows(&["new", "first", "later"]));
        assert_eq!(finder.selected(), Some(2));
    }

    #[test]
    fn only_visible_rows_become_targets_and_wide_rows_keep_their_end() {
        let rows = (0..100_000)
            .map(|i| format!("폴더/아주긴이름/file-{i}.rs"))
            .collect();
        let mut finder = Finder::new(rows);
        finder.event(&Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
        let mut layout = Layout::default();
        let mut draw = |finder: &Finder, layout: &mut Layout| {
            let frame = terminal
                .draw(|f| finder.draw(f, layout, f.area(), |i| Action::View(ViewAction::Open(i))))
                .unwrap();
            let row = |y| {
                (0..20)
                    .map(|x| frame.buffer[(x, y)].symbol())
                    .collect::<String>()
            };
            row(1)
        };
        draw(&finder, &mut layout);
        assert_eq!(layout.targets.len(), 4);
        finder.event(&Event::Paste("file-99999.rs".into()));
        layout.targets.clear();
        let row = draw(&finder, &mut layout);
        assert!(
            row.starts_with("› …") && row.trim_end().ends_with("file-99999.rs"),
            "{row}"
        );
        assert_eq!(
            layout.hit((3, 1).into()),
            Some(Action::View(ViewAction::Open(99_999)))
        );
    }

    #[test]
    #[ignore = "a measurement, run it with --release"]
    fn a_query_over_100_000_paths_is_answered_within_a_frame() {
        let rows = (0..100_000)
            .map(|i| format!("packages/module-{}/src/components/view_{i}.rs", i % 977))
            .collect();
        let mut finder = Finder::new(rows);
        for c in "modview9".chars() {
            let start = std::time::Instant::now();
            finder.event(&Event::Key(Key::Char(c).into()));
            println!("{c}: {:?}, {} rows", start.elapsed(), finder.found.len());
            assert!(start.elapsed().as_millis() < 100);
        }
    }
}
