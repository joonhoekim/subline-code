//! Which lines of the file the rows on screen stand for. Review notes and
//! copied places are about lines, whatever the view shows.
use super::Preview;
use ratatui::layout::{Position, Rect};
use std::ops::RangeInclusive;

/// A row on screen and the lines it shows, counted from zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub row: Rect,
    pub first: usize,
    pub last: usize,
}

impl Preview {
    /// The rows of the last drawing that have text.
    pub fn rows_on_screen(&self) -> Vec<Shown> {
        let area = self.area.get();
        let mut rows: Vec<Shown> = vec![];
        self.each_piece(|at, line, start, end| {
            let first = self.source_line(line, start);
            let last = self.source_line(line, end.saturating_sub(1).max(start));
            match rows.last_mut().filter(|r| r.row.y == at.y) {
                // Cells of a table share a row.
                Some(row) => (row.first, row.last) = (row.first.min(first), row.last.max(last)),
                None => rows.push(Shown {
                    row: Rect {
                        y: at.y,
                        height: 1,
                        ..area
                    },
                    first,
                    last,
                }),
            }
        });
        rows
    }

    /// The line of the file behind a position of the shown text.
    pub(super) fn source_line(&self, line: usize, byte: usize) -> usize {
        match self.reading() {
            Some(document) => document.source_line(line, byte),
            None => line,
        }
    }

    /// A menu opens here. It is about the selection if this is inside, or else
    /// about the line.
    pub fn point_at(&self, at: Position) {
        if !self.selects(at) {
            self.press(at, false);
        }
    }

    /// The selected lines, or the one that was clicked or asked for while it is
    /// on screen, or else the first one there.
    pub fn chosen_lines(&self) -> RangeInclusive<usize> {
        if let Some(selected) = self.selected() {
            return selected.first - 1..=selected.last - 1;
        }
        if self.shows_table() {
            // The first line has the headings.
            return self.top() + 1..=self.top() + 1;
        }
        let rows = self.rows_on_screen();
        let on_screen = |line: &usize| rows.iter().any(|r| (r.first..=r.last).contains(line));
        let asked = self.mark.get().map(|mark| mark.line);
        let line = self.clicked().or(asked).filter(on_screen);
        let line = line.or(rows.first().map(|r| r.first)).unwrap_or(self.top());
        line..=line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::TextView, find::Marks};
    use ratatui::{Terminal, backend::TestBackend};

    fn draw(p: &Preview, width: u16, height: u16) {
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        t.draw(|f| {
            p.draw_marked(f, f.area(), Marks::default(), None);
        })
        .unwrap();
    }

    fn open(name: &str, text: &str, rendered: bool) -> (tempfile::TempDir, Preview) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join(name);
        std::fs::write(&path, text).unwrap();
        let p = Preview::load(&path, 0).unwrap();
        p.set_view(TextView {
            rendered,
            wrap: true,
            ..Default::default()
        });
        draw(&p, 40, 8);
        (dir, p)
    }

    #[test]
    fn a_menu_is_about_the_line_below_it_or_the_selection_around_it() {
        let (_dir, p) = open("a.rs", "one\ntwo\nthree\nfour\n", false);
        assert_eq!(p.chosen_lines(), 0..=0);
        p.point_at((8, 2).into());
        assert_eq!(p.chosen_lines(), 2..=2);
        assert!(!p.has_selection());
        p.select_lines(1);
        p.select_lines(1);
        assert_eq!(p.chosen_lines(), 0..=1);
        p.point_at((6, 1).into());
        assert_eq!(p.chosen_lines(), 0..=1);
        p.point_at((6, 3).into());
        assert_eq!(p.chosen_lines(), 3..=3);
    }

    #[test]
    fn rows_of_the_reading_view_name_the_lines_of_the_file() {
        let text = "# Title\n\nfirst line\nsecond line\n\n- item\n";
        let (_dir, p) = open("a.md", text, true);
        let rows = p.rows_on_screen();
        let lines: Vec<_> = rows.iter().map(|r| (r.first, r.last)).collect();
        assert_eq!(lines[0], (0, 0));
        assert!(lines.contains(&(2, 3)), "{lines:?}");
        assert_eq!(lines.last(), Some(&(5, 5)));
        let item = rows.last().unwrap().row;
        p.point_at((item.x + 3, item.y).into());
        assert_eq!(p.chosen_lines(), 5..=5);
    }
}
