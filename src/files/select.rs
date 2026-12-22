//! Text of a file chosen with the pointer or by lines with the keyboard. A
//! position is a line and bytes of the shown text, as for a search, so it is
//! the same in both views and with any width.
use super::{Preview, place};
use crate::{
    find::{Hit, Text},
    theme,
};
use ratatui::{
    buffer::{Buffer, CellWidth},
    layout::{Position, Rect},
    style::Style,
};
use std::cell::{Cell, RefCell};
use unicode_segmentation::UnicodeSegmentation;

/// A character, or the end of a line when it is empty.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    line: usize,
    start: usize,
    end: usize,
}

/// Both ends belong to the selection.
#[derive(Clone, Copy, Debug)]
struct Chosen {
    anchor: Point,
    head: Point,
    /// The text they are positions of.
    version: u64,
}

/// Where a part of a line was drawn. The area goes on to the edge.
#[derive(Clone, Copy, Debug)]
struct Piece {
    area: Rect,
    line: usize,
    start: usize,
    end: usize,
}

#[derive(Debug, Default)]
pub(super) struct Selecting {
    pieces: RefCell<Vec<Piece>>,
    /// Where the button went down. A click alone selects nothing.
    pressed: Cell<Option<(Point, u64)>>,
    chosen: Cell<Option<Chosen>>,
}

/// What is selected, with its lines in the file counted from one.
#[derive(Clone, Debug, PartialEq)]
pub struct Selected {
    pub first: usize,
    pub last: usize,
    pub text: Vec<String>,
}

impl Chosen {
    /// The first position and the one after the last.
    fn range(&self) -> ((usize, usize), (usize, usize)) {
        let (a, b) = (self.anchor, self.head);
        (
            (a.line, a.start).min((b.line, b.start)),
            (a.line, a.end).max((b.line, b.end)),
        )
    }

    /// The bytes of a line of that length.
    fn on(&self, line: usize, len: usize) -> Option<std::ops::Range<usize>> {
        let (from, to) = self.range();
        if !(from.0..=to.0).contains(&line) {
            return None;
        }
        let start = if line == from.0 { from.1 } else { 0 };
        Some(start..if line == to.0 { to.1 } else { len })
    }
}

impl Selecting {
    pub(super) fn clear_pieces(&self) {
        self.pieces.borrow_mut().clear();
    }

    pub(super) fn drew(&self, area: Rect, line: usize, bytes: std::ops::Range<usize>) {
        self.pieces.borrow_mut().push(Piece {
            area,
            line,
            start: bytes.start,
            end: bytes.end,
        });
    }
}

impl Preview {
    fn chosen(&self) -> Option<Chosen> {
        let version = Text::version(self);
        self.selecting.chosen.get().filter(|c| c.version == version)
    }

    /// Every part of a line that was drawn: where, and which bytes.
    pub(super) fn each_piece(&self, mut look: impl FnMut(Rect, usize, usize, usize)) {
        for piece in self.selecting.pieces.borrow().iter() {
            look(piece.area, piece.line, piece.start, piece.end);
        }
    }

    /// The line of the file that was clicked last.
    pub(super) fn clicked(&self) -> Option<usize> {
        let (point, version) = self.selecting.pressed.get()?;
        (version == Text::version(self)).then(|| self.source_line(point.line, point.start))
    }

    /// Whether a position of the screen is inside the selection.
    pub(super) fn selects(&self, at: Position) -> bool {
        let Some((chosen, point)) = self.chosen().zip(self.point(at)) else {
            return false;
        };
        let (from, to) = chosen.range();
        from <= (point.line, point.start) && (point.line, point.end) <= to
    }

    pub fn has_selection(&self) -> bool {
        self.chosen().is_some()
    }

    pub fn clear_selection(&self) {
        self.selecting.chosen.set(None);
    }

    /// Colour the selection over what `drew` was told of.
    pub(super) fn paint_selection(&self, buffer: &mut Buffer) {
        let Some(chosen) = self.chosen() else {
            return;
        };
        let lines = Text::lines(self);
        let style = Style::new().bg(theme::get().blue).fg(theme::get().base);
        for piece in self.selecting.pieces.borrow().iter() {
            let Some(line) = lines.get(piece.line) else {
                continue;
            };
            let Some(range) = chosen.on(piece.line, line.len()) else {
                continue;
            };
            let visible = &line[piece.start..piece.end];
            if line.is_empty() && !piece.area.is_empty() {
                // An empty line shows that it is part of it.
                buffer[piece.area.as_position()].set_style(style);
            }
            place::paint(buffer, piece.area, piece.start, visible, range, style);
        }
    }

    /// The character at a position of the screen, or the nearest one of the
    /// row. None beside the text.
    fn point(&self, at: Position) -> Option<Point> {
        let pieces = self.selecting.pieces.borrow();
        let row = || pieces.iter().filter(|p| p.area.y == at.y);
        // Cells of a table share a row.
        let piece = row().rfind(|p| p.area.x <= at.x).or_else(|| row().next())?;
        let lines = Text::lines(self);
        let visible = lines.get(piece.line)?.get(piece.start..piece.end)?;
        let mut x = piece.area.x;
        for (byte, g) in visible.grapheme_indices(true) {
            x += g.cell_width();
            if at.x < x {
                let start = piece.start + byte;
                return Some(Point {
                    line: piece.line,
                    start,
                    end: start + g.len(),
                });
            }
        }
        Some(Point {
            line: piece.line,
            start: piece.end,
            end: piece.end,
        })
    }

    /// The button went down. With `extend` the selection goes on to here.
    pub fn press(&self, at: Position, extend: bool) {
        if extend && self.chosen().is_some() {
            return self.drag(at);
        }
        self.clear_selection();
        let point = self.point(at).map(|p| (p, Text::version(self)));
        self.selecting.pressed.set(point);
    }

    pub fn drag(&self, mut at: Position) {
        let (top, bottom) = {
            let pieces = self.selecting.pieces.borrow();
            let rows = || pieces.iter().map(|p| p.area.y);
            match rows().min().zip(rows().max()) {
                Some(rows) => rows,
                None => return,
            }
        };
        // Past an edge the text follows. The next move reaches what came.
        if at.y < top {
            self.scroll(-1);
        } else if at.y > bottom {
            self.scroll(1);
        }
        at.y = at.y.clamp(top, bottom);
        // Between two paragraphs the last one above counts.
        let head = (top..=at.y)
            .rev()
            .find_map(|y| self.point(Position { y, ..at }));
        let version = Text::version(self);
        let anchor = self.chosen().map(|c| c.anchor).or_else(|| {
            let pressed = self.selecting.pressed.get();
            pressed.filter(|(_, v)| *v == version).map(|(p, _)| p)
        });
        if let Some((anchor, head)) = anchor.zip(head)
            && (self.chosen().is_some() || anchor != head)
        {
            self.selecting.chosen.set(Some(Chosen {
                anchor,
                head,
                version,
            }));
        }
    }

    /// Select whole lines: the first on screen, then one more or one less.
    pub fn select_lines(&self, delta: i32) {
        let lines = Text::lines(self);
        let whole = |line: usize| Point {
            line,
            start: 0,
            end: lines[line].len(),
        };
        let visible: Vec<_> = {
            let pieces = self.selecting.pieces.borrow();
            pieces.iter().map(|p| p.line).collect()
        };
        let (anchor, head) = match self.chosen() {
            Some(c) => {
                let last = lines.len().saturating_sub(1);
                let head = c.head.line.saturating_add_signed(delta as isize);
                (c.anchor.line, head.min(last))
            }
            None => {
                // A place that was asked for is what the reader looks at.
                let marked = self.mark.get().map(|m| m.line);
                let marked = marked.filter(|m| !self.is_reading() && visible.contains(m));
                let Some(line) = marked.or(visible.first().copied()) else {
                    return;
                };
                (line, line)
            }
        };
        self.selecting.chosen.set(Some(Chosen {
            anchor: whole(anchor),
            head: whole(head),
            version: Text::version(self),
        }));
        if !visible.contains(&head) {
            let near = self.is_reading() || self.view().wrap;
            let bottom = self.top() + self.height.get();
            match (near, head < self.top()) {
                (true, _) => Text::reveal(
                    self,
                    Hit {
                        line: head,
                        start: 0,
                        end: 0,
                    },
                ),
                (false, true) => self.scroll(-((self.top() - head) as i32)),
                (false, false) => self.scroll((head + 1).saturating_sub(bottom) as i32),
            }
        }
    }

    pub fn selected(&self) -> Option<Selected> {
        let chosen = self.chosen()?;
        let lines = Text::lines(self);
        let (from, to) = chosen.range();
        let mut text = vec![];
        for line in from.0..=to.0 {
            let shown = lines.get(line)?;
            let range = chosen.on(line, shown.len())?;
            text.push(match self.is_reading() {
                true => shown.get(range)?.to_owned(),
                false => self.with_tabs(line, shown, range),
            });
        }
        let source = |(line, byte)| self.source_line(line, byte);
        // The end of the last text can be on a later line of its source.
        let last = source((to.0, to.1.saturating_sub(1)));
        Some(Selected {
            first: source(from) + 1,
            last: last + 1,
            text,
        })
    }

    /// A tab shows as spaces. The file has it as one character.
    fn with_tabs(&self, line: usize, shown: &str, range: std::ops::Range<usize>) -> String {
        let from = self.tabs.partition_point(|&(l, _)| (l as usize) < line);
        let mut out = String::new();
        let mut at = range.start;
        for &(l, tab) in &self.tabs[from..] {
            let tab = tab as usize;
            if l as usize != line || tab >= range.end {
                break;
            }
            // A part of the spaces counts as the tab.
            if tab + 4 <= range.start {
                continue;
            }
            out.push_str(&shown[at..tab.max(at)]);
            out.push('\t');
            at = (tab + 4).min(range.end);
        }
        out.push_str(&shown[at..range.end]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn preview(name: &str, text: &str, size: (u16, u16)) -> (Preview, impl FnMut(&Preview)) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join(name);
        std::fs::write(&path, text).unwrap();
        let file = Preview::load(&path, 0).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        let mut draw = move |file: &Preview| {
            terminal.draw(|f| file.draw(f, f.area())).unwrap();
        };
        draw(&file);
        (file, draw)
    }

    fn at(x: u16, y: u16) -> Position {
        Position { x, y }
    }

    fn select(file: &Preview, from: Position, to: Position) -> Option<Selected> {
        file.press(from, false);
        file.drag(to);
        file.selected()
    }

    #[test]
    fn the_pointer_selects_characters_across_lines_in_either_direction() {
        // The text starts at column 5.
        let (file, _) = preview("a.rs", "let 界面 = 1;\n\n\tok(\"x\");\n", (40, 5));
        let one = select(&file, at(9, 0), at(12, 0)).unwrap();
        assert_eq!((one.first, one.last, one.text), (1, 1, vec!["界面".into()]));
        let down = select(&file, at(14, 0), at(10, 2)).unwrap();
        assert_eq!(down.text, ["= 1;", "", "\tok"]);
        assert_eq!((down.first, down.last), (1, 3));
        assert_eq!(select(&file, at(10, 2), at(14, 0)).unwrap(), down);
        // The gutter counts as the start of the line, past the end as its end.
        let whole = select(&file, at(0, 0), at(39, 0)).unwrap();
        assert_eq!(whole.text, ["let 界面 = 1;"]);
        assert_eq!(select(&file, at(6, 0), at(6, 0)), None, "a click");
        assert!(!file.has_selection());
    }

    #[test]
    fn a_wrapped_line_is_copied_as_one_and_the_text_follows_the_pointer() {
        let text = format!("{}\nend\n{}", "word ".repeat(8), "x\n".repeat(20));
        let (file, mut draw) = preview("a.txt", &text, (17, 4));
        file.toggle_wrap();
        draw(&file);
        let all = select(&file, at(5, 0), at(9, 3)).unwrap();
        assert_eq!((all.text.len(), all.last), (1, 1));
        for _ in 0..3 {
            file.drag(at(8, 9));
            draw(&file);
        }
        assert!(file.top() > 0 || file.view().byte > 0);
        assert!(file.selected().unwrap().last > 1);
    }

    #[test]
    fn keys_select_whole_lines_and_keep_the_last_on_screen() {
        let text: String = (1..=30).map(|n| format!("\tline {n}\n")).collect();
        let (file, mut draw) = preview("a.txt", &text, (40, 5));
        file.select_lines(1);
        assert_eq!(file.selected().unwrap().text, ["\tline 1"]);
        for _ in 0..7 {
            file.select_lines(1);
            draw(&file);
        }
        let selected = file.selected().unwrap();
        assert_eq!((selected.first, selected.last), (1, 8));
        assert_eq!(file.top(), 3);
        for _ in 0..40 {
            file.select_lines(-1);
        }
        assert_eq!(file.selected().unwrap().text, ["\tline 1"]);
        assert_eq!(file.top(), 0);
        file.clear_selection();
        assert_eq!(file.selected(), None);
    }

    #[test]
    fn a_document_gives_its_shown_text_and_the_lines_of_its_source() {
        let text = "# Title\n\nSome **bold**\ntext here.\n\n- item\n\n```rs\nlet a;\n```\n";
        let (file, mut draw) = preview("a.md", text, (40, 12));
        file.toggle_reading();
        draw(&file);
        file.select_lines(1);
        file.select_lines(1);
        let two = file.selected().unwrap();
        assert_eq!(two.text, ["Title", "Some bold text here."]);
        assert_eq!((two.first, two.last), (1, 4));
        file.select_lines(1);
        file.select_lines(1);
        let four = file.selected().unwrap();
        assert_eq!(four.text[2..], ["item", "let a;"]);
        assert_eq!(four.last, 9);
        // The other view has other positions.
        file.toggle_reading();
        assert_eq!(file.selected(), None);
    }
}
