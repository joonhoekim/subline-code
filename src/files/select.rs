//! Text of a file that the user selected. It is kept as lines and bytes of the
//! text, so scrolling, wrapping and the size of the pane do not change it.
use super::{Preview, place};
use crate::theme;
use ratatui::{
    buffer::{Buffer, CellWidth},
    layout::{Position, Rect},
    style::Style,
};
use std::ops::RangeInclusive;
use unicode_segmentation::UnicodeSegmentation;

/// A line and a byte in it.
type Point = (usize, usize);

/// What one place on screen stands for: a character, or whole lines beside the
/// line numbers and in the reading view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    from: Point,
    to: Point,
}

/// Where a selection starts, and where it ends once there is one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Selection {
    anchor: Spot,
    head: Option<Spot>,
}

impl Selection {
    fn range(&self) -> Option<(Point, Point)> {
        let head = self.head?;
        let from = self.anchor.from.min(head.from);
        Some((from, self.anchor.to.max(head.to)))
    }
}

/// A row on screen and the lines it shows.
pub struct Shown {
    pub row: Rect,
    pub first: usize,
    pub last: usize,
}

impl Preview {
    fn whole(&self, first: usize, last: usize) -> Spot {
        let last = last.min(self.lines.len().saturating_sub(1));
        Spot {
            from: (first.min(last), 0),
            to: (last, self.lines.get(last).map_or(0, String::len)),
        }
    }

    /// The rows of the last drawing.
    pub fn rows_on_screen(&self) -> Vec<Shown> {
        let area = self.area.get();
        let rows = self.lines_on_screen(area.height.into());
        area.rows()
            .zip(rows)
            .map(|(row, (first, last))| Shown { row, first, last })
            .collect()
    }

    fn spot(&self, at: Position) -> Option<Spot> {
        let area = self.area.get();
        if !area.contains(at) || self.error.is_some() || !self.shows_text() {
            return None;
        }
        let n = usize::from(at.y - area.y);
        if self.is_reading() {
            let (first, last) = self.lines_on_screen(n + 1).into_iter().nth(n)?;
            return Some(self.whole(first, last));
        }
        let part = self.source_row(n)?;
        let text = self.lines.get(part.line)?;
        let left = usize::from(area.width).saturating_sub(self.layout.width.get());
        let Some(column) = usize::from(at.x - area.x).checked_sub(left) else {
            return Some(self.whole(part.line, part.line));
        };
        let mut used = usize::from(part.gap);
        for (byte, glyph) in text[part.start..part.end].grapheme_indices(true) {
            used += usize::from(glyph.cell_width());
            if column < used {
                let byte = part.start + byte;
                return Some(Spot {
                    from: (part.line, byte),
                    to: (part.line, byte + glyph.len()),
                });
            }
        }
        let end = (part.line, part.end);
        Some(Spot { from: end, to: end })
    }

    /// The pointer went down here. True when it may select text.
    pub fn press(&self, at: Position, extend: bool) -> bool {
        let Some(spot) = self.spot(at) else {
            return false;
        };
        let old = self.selection.get().filter(|_| extend);
        // A line number stands for its line at once.
        let lines = !self.is_reading() && spot == self.whole(spot.from.0, spot.from.0);
        let number = lines && usize::from(at.x - self.area.get().x) < self.gutter();
        self.selection.set(Some(Selection {
            anchor: old.map_or(spot, |old| old.anchor),
            head: (old.is_some() || number).then_some(spot),
        }));
        true
    }

    fn gutter(&self) -> usize {
        usize::from(self.area.get().width).saturating_sub(self.layout.width.get())
    }

    /// The pointer moved with its button down. Past an edge the text follows.
    pub fn drag(&self, at: Position) {
        let area = self.area.get();
        if area.is_empty() {
            return;
        }
        if at.y < area.y {
            self.scroll(-1);
        } else if at.y >= area.bottom() {
            self.scroll(1);
        }
        let near = Position::new(
            at.x.clamp(area.x, area.right() - 1),
            at.y.clamp(area.y, area.bottom() - 1),
        );
        let (Some(mut old), Some(spot)) = (self.selection.get(), self.spot(near)) else {
            return;
        };
        // A click that does not move selects nothing.
        if old.head.is_some() || spot != old.anchor {
            old.head = Some(spot);
            self.selection.set(Some(old));
        }
    }

    /// Whether the text is at this place on screen.
    pub fn holds(&self, at: Position) -> bool {
        self.error.is_none() && self.shows_text() && self.area.get().contains(at)
    }

    /// Whether this place is inside the selection.
    pub fn selects(&self, at: Position) -> bool {
        let range = self.selection.get().and_then(|s| s.range());
        let (Some((from, to)), Some(spot)) = (range, self.spot(at)) else {
            return false;
        };
        from <= spot.from && spot.to <= to
    }

    /// The selected lines, or the one that was clicked or asked for while it is
    /// on screen, or else the first one there.
    pub fn chosen_lines(&self) -> RangeInclusive<usize> {
        if let Some(lines) = self.selected_lines() {
            return lines;
        }
        let shown = self.rows_on_screen();
        let on_screen = |line: &usize| shown.iter().any(|r| (r.first..=r.last).contains(line));
        let clicked = self.selection.get().map(|s| s.anchor.from.0);
        let asked = self.mark.get().map(|mark| mark.line);
        let line = clicked.or(asked).filter(on_screen);
        let line = line.unwrap_or_else(|| self.top());
        line..=line
    }

    /// Select whole lines with the keyboard, beginning with the chosen line.
    pub fn select_lines(&self, delta: i32) {
        if self.lines.is_empty() || self.error.is_some() || !self.shows_text() {
            return;
        }
        let old = self.selection.get();
        let (anchor, head) = match old.and_then(|old| Some((old.anchor, old.head?))) {
            Some((anchor, head)) => {
                let line = if delta < 0 { head.from.0 } else { head.to.0 };
                let line = line.saturating_add_signed(delta as isize);
                (
                    self.whole(anchor.from.0, anchor.to.0),
                    self.whole(line, line),
                )
            }
            None => {
                let line = *self.chosen_lines().start();
                (self.whole(line, line), self.whole(line, line))
            }
        };
        let head = Some(head);
        self.selection.set(Some(Selection { anchor, head }));
        self.reveal(head.map_or(0, |head| head.from.0), 0);
    }

    pub fn clear_selection(&self) {
        self.selection.set(None);
    }

    pub fn has_selection(&self) -> bool {
        self.selection.get().is_some_and(|s| s.head.is_some())
    }

    /// The selected lines, counted from zero.
    pub fn selected_lines(&self) -> Option<RangeInclusive<usize>> {
        let (from, to) = self.selection.get()?.range()?;
        // The start of a line does not include that line.
        let last = if to.1 == 0 && to.0 > from.0 {
            to.0 - 1
        } else {
            to.0
        };
        Some(from.0..=last)
    }

    /// The text as it is in the file, with its tabs.
    pub fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection.get()?.range()?;
        let mut out = String::new();
        for line in from.0..=to.0 {
            let text = self.lines.get(line)?;
            let start = if line == from.0 { from.1 } else { 0 };
            let end = if line == to.0 { to.1 } else { text.len() };
            if line > from.0 {
                out.push('\n');
            }
            let first = self
                .tabs
                .partition_point(|&at| at < (line as u32, start as u32));
            let mut at = start;
            for &(_, tab) in self.tabs[first..]
                .iter()
                .take_while(|t| t.0 as usize == line)
            {
                let tab = tab as usize;
                if tab + 4 > end {
                    break;
                }
                out.push_str(&text[at..tab]);
                out.push('\t');
                at = tab + 4;
            }
            out.push_str(&text[at..end]);
        }
        Some(out)
    }

    /// Keep the selection when the file is read again, if its text is the same.
    pub(super) fn keep_selection(&self, old: &Self) {
        let Some(selection) = old.selection.get() else {
            return;
        };
        let line = |at: usize| place::follow(&old.lines, &self.lines, at);
        let spot = |s: Spot| Spot {
            from: (line(s.from.0), s.from.1),
            to: (line(s.to.0), s.to.1),
        };
        let (first, last) = selection
            .range()
            .unwrap_or((selection.anchor.from, selection.anchor.to));
        let same = (first.0..=last.0).all(|at| old.lines.get(at) == self.lines.get(line(at)))
            && line(last.0).checked_sub(line(first.0)) == Some(last.0 - first.0);
        if same {
            self.selection.set(Some(Selection {
                anchor: spot(selection.anchor),
                head: selection.head.map(spot),
            }));
        }
    }

    /// Show the selected part of a row of the source.
    pub(super) fn paint_selection(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        line: usize,
        byte: usize,
        visible: &str,
    ) {
        let Some((from, to)) = self.selection.get().and_then(|s| s.range()) else {
            return;
        };
        if line < from.0 || line > to.0 {
            return;
        }
        let start = if line == from.0 { from.1 } else { 0 };
        let end = if line == to.0 { to.1 } else { usize::MAX };
        let p = theme::get();
        let style = Style::new().bg(p.selected);
        place::paint(buffer, area, byte, visible, start..end, style);
        // An empty line in the middle has nothing else to show it.
        if visible.is_empty()
            && line < to.0
            && let Some(cell) = buffer.cell_mut((area.x, area.y))
        {
            cell.set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TextView;
    use ratatui::{Terminal, backend::TestBackend};
    use std::fs;

    fn file(name: &str, text: &str) -> (tempfile::TempDir, Preview) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join(name);
        fs::write(&path, text).unwrap();
        let preview = Preview::load(&path, 0).unwrap();
        (dir, preview)
    }

    fn draw(p: &Preview, width: u16, height: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| p.draw(f, f.area())).unwrap();
        term.backend().buffer().clone()
    }

    fn select(p: &Preview, from: (u16, u16), to: (u16, u16)) -> Option<String> {
        assert!(p.press(from.into(), false));
        p.drag(to.into());
        p.selected_text()
    }

    #[test]
    fn a_drag_takes_whole_characters_and_gives_tabs_back() {
        let (_dir, p) = file("a.txt", "\tone 한글 e\u{301}nd\nsecond\n");
        draw(&p, 40, 4);
        // The gutter is five cells wide and a tab four.
        assert_eq!(select(&p, (5, 0), (14, 0)).unwrap(), "\tone 한");
        assert_eq!(select(&p, (13, 0), (15, 0)).unwrap(), "한글");
        assert_eq!(select(&p, (14, 0), (13, 0)), None);
        assert_eq!(select(&p, (18, 0), (7, 1)).unwrap(), "e\u{301}nd\nsec");
        // Part of a tab is only the spaces that were touched.
        assert_eq!(select(&p, (7, 0), (9, 0)).unwrap(), "  o");
        // A click alone selects nothing and ends the old selection.
        p.press((6, 1).into(), false);
        assert!(!p.has_selection());
        p.press((8, 1).into(), true);
        assert_eq!(p.selected_text().unwrap(), "eco");
    }

    #[test]
    fn line_numbers_and_keys_take_whole_lines() {
        let (_dir, p) = file("a.txt", "one\ntwo\nthree\nfour\n");
        draw(&p, 40, 3);
        assert_eq!(select(&p, (1, 1), (2, 1)).unwrap(), "two");
        p.select_lines(1);
        p.select_lines(1);
        draw(&p, 40, 3);
        assert_eq!(p.selected_lines(), Some(1..=3));
        assert_eq!(p.selected_text().unwrap(), "two\nthree\nfour");
        p.select_lines(-1);
        assert_eq!(p.selected_lines(), Some(1..=2));
        p.clear_selection();
        assert_eq!((p.selected_text(), p.selected_lines()), (None, None));
    }

    #[test]
    fn wrapping_and_scrolling_leave_the_selection_alone() {
        let (_dir, p) = file("a.txt", "alpha beta gamma delta\nlast\n");
        for wrap in [true, false] {
            p.set_view(TextView {
                wrap,
                ..Default::default()
            });
            draw(&p, 16, 4);
            if wrap {
                // The second row starts at "gamma".
                assert_eq!(select(&p, (5, 1), (9, 1)).unwrap(), "gamma");
            } else {
                p.scroll_x(6);
                draw(&p, 16, 4);
                assert_eq!(p.selected_text().unwrap(), "gamma");
                assert_eq!(select(&p, (5, 0), (8, 0)).unwrap(), "beta");
            }
        }
    }

    #[test]
    fn the_reading_view_selects_the_lines_behind_a_row() {
        let (_dir, p) = file("a.md", "# Title\n\nSome *text*\nhere.\n\n- item\n");
        p.toggle_reading();
        draw(&p, 40, 8);
        let row = |line: usize| {
            let rows = p.rows_on_screen();
            let shown = rows.iter().find(|r| r.first == line).unwrap();
            shown.row.y
        };
        let (from, to) = (row(2), row(5));
        assert!(
            select(&p, (3, from), (4, to))
                .unwrap()
                .starts_with("Some *text*\nhere.")
        );
        assert_eq!(p.selected_lines(), Some(2..=5));
    }

    #[test]
    fn a_reload_keeps_the_selection_only_with_the_same_text() {
        let (dir, p) = file("a.txt", "one\ntwo\nthree\n");
        let path = dir.path().canonicalize().unwrap().join("a.txt");
        draw(&p, 40, 4);
        select(&p, (1, 1), (1, 1));
        fs::write(&path, "new\none\ntwo\nthree\n").unwrap();
        let next = Preview::load(&path, 0).unwrap();
        next.adopt(&p);
        assert_eq!(next.selected_lines(), Some(2..=2));
        fs::write(&path, "new\none\nTWO\nthree\n").unwrap();
        let last = Preview::load(&path, 0).unwrap();
        last.adopt(&next);
        assert!(!last.has_selection());
    }
}
