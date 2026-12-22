//! Where the text stands on screen: the first line, the wrapping and the way
//! between cells and bytes.
use super::buffer::{Buffer, Point};
use crate::{files::Ink, find::Hit, theme};
use ratatui::{
    Frame,
    buffer::CellWidth,
    layout::{Position, Rect},
    style::Style,
};
use unicode_segmentation::UnicodeSegmentation;

const TAB: usize = 4;

#[derive(Default)]
pub struct View {
    /// The first line, and which of its rows.
    pub top: (usize, usize),
    pub left: usize,
    pub wrap: bool,
    area: Rect,
    gutter: u16,
}

pub struct Look<'a> {
    pub hits: &'a [Hit],
    pub current: Option<Hit>,
    pub colours: &'a dyn Fn(usize) -> &'a [Ink],
    /// The text has the keyboard.
    pub focused: bool,
}

fn width(glyph: &str) -> usize {
    if glyph == "\t" {
        TAB
    } else {
        glyph.cell_width().into()
    }
}

fn wide(text: &str) -> usize {
    text.graphemes(true).map(width).sum()
}

impl View {
    pub fn at(line: usize) -> Self {
        Self {
            top: (line, 0),
            ..Default::default()
        }
    }

    /// Where the rows of a line start.
    fn starts(&self, text: &str) -> Vec<usize> {
        let mut starts = vec![0];
        if !self.wrap {
            return starts;
        }
        let room = self.room().max(1);
        if !text.contains('\t') {
            crate::files::breaks(text, room, |byte| starts.push(byte));
            return starts;
        }
        // A tab takes as many bytes here as it takes cells there.
        let shown = text.replace('\t', "    ");
        let tabs: Vec<_> = text.match_indices('\t').map(|(at, _)| at).collect();
        crate::files::breaks(&shown, room, |byte| {
            let before = tabs.iter().enumerate();
            let passed = before
                .take_while(|(n, at)| **at + n * (TAB - 1) < byte)
                .count();
            // Inside a tab the row starts after it.
            starts.push(
                (byte - passed * (TAB - 1))
                    .min(text.len())
                    .max(starts[starts.len() - 1]),
            );
        });
        starts.dedup();
        starts
    }

    fn room(&self) -> usize {
        self.area.width.saturating_sub(self.gutter).into()
    }

    pub fn height(&self) -> usize {
        self.area.height.into()
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    /// Set the size before drawing.
    pub fn fit(&mut self, area: Rect, buffer: &Buffer) {
        let digits = buffer.lines().len().to_string().len().max(2) as u16;
        self.area = area;
        self.gutter = digits + 3;
        self.top.0 = self.top.0.min(buffer.lines().len() - 1);
        let rows = self.starts(&buffer.lines()[self.top.0]).len();
        self.top.1 = self.top.1.min(rows - 1);
    }

    fn row_of(starts: &[usize], byte: usize) -> usize {
        starts.partition_point(|&s| s <= byte) - 1
    }

    pub fn scroll(&mut self, buffer: &Buffer, delta: i32) {
        let lines = buffer.lines();
        let mut left = delta.unsigned_abs() as usize;
        while left > 0 {
            left -= 1;
            if delta < 0 {
                if self.top.1 > 0 {
                    self.top.1 -= 1;
                } else if self.top.0 > 0 {
                    self.top.0 -= 1;
                    self.top.1 = self.starts(&lines[self.top.0]).len() - 1;
                } else {
                    break;
                }
            } else if self
                .rows(buffer)
                .last()
                .is_none_or(|&(line, _, _, to)| line + 1 == lines.len() && to == lines[line].len())
            {
                break;
            } else if self.top.1 + 1 < self.starts(&lines[self.top.0]).len() {
                self.top.1 += 1;
            } else {
                self.top = (self.top.0 + 1, 0);
            }
        }
    }

    /// Bring the cursor into view with as little movement as possible, or into
    /// the upper third after a jump.
    pub fn follow(&mut self, buffer: &Buffer) {
        let (line, byte) = buffer.cursor;
        let text = &buffer.lines()[line];
        let row = Self::row_of(&self.starts(text), byte);
        let height = self.height().max(1);
        if (line, row) < self.top {
            let near = self.top.0 - line < height;
            self.top = (line, row);
            if !near {
                self.scroll(buffer, -(height as i32) / 3);
            }
        } else if !self.rows(buffer).iter().any(|r| (r.0, r.1) == (line, row)) {
            let near = line - self.top.0 < 2 * height;
            self.top = (line, row);
            let above = if near { height - 1 } else { height / 3 };
            self.scroll(buffer, -(above as i32));
        }
        if self.wrap {
            self.left = 0;
            return;
        }
        let (column, room) = (wide(&text[..byte]), self.room().max(1));
        if column < self.left {
            self.left = column.saturating_sub(room / 4);
        } else if column >= self.left + room {
            self.left = column + 1 + room / 4 - room;
        }
    }

    /// Line, row in the line, first and last byte of every row on screen.
    fn rows(&self, buffer: &Buffer) -> Vec<(usize, usize, usize, usize)> {
        let mut rows = vec![];
        let (mut line, mut skip) = self.top;
        while rows.len() < self.height() {
            let Some(text) = buffer.lines().get(line) else {
                break;
            };
            let starts = self.starts(text);
            let ends = starts.iter().skip(1).copied().chain([text.len()]);
            let all = starts.iter().copied().zip(ends).enumerate().skip(skip);
            rows.extend(all.map(|(n, (from, to))| (line, n, from, to)));
            (line, skip) = (line + 1, 0);
        }
        rows.truncate(self.height());
        rows
    }

    /// The byte in part of a line that a column stands for.
    fn byte_at(text: &str, from: usize, to: usize, column: usize) -> usize {
        let mut used = 0;
        for (at, glyph) in text[from..to].grapheme_indices(true) {
            used += width(glyph);
            if column < used {
                return from + at;
            }
        }
        to
    }

    /// The place below the pointer. Past an edge it is the nearest one.
    pub fn place(&self, buffer: &Buffer, at: Position) -> Point {
        let rows = self.rows(buffer);
        let n = usize::from(at.y.saturating_sub(self.area.y)).min(rows.len().saturating_sub(1));
        let Some(&(line, row, from, to)) = rows.get(n) else {
            return buffer.end();
        };
        let text = &buffer.lines()[line];
        let column = usize::from(at.x.saturating_sub(self.area.x + self.gutter));
        let byte = Self::byte_at(text, from, to, column + self.left);
        self.inside(text, row, byte, line)
    }

    /// The end of a wrapped row is the start of the next one.
    fn inside(&self, text: &str, row: usize, byte: usize, line: usize) -> Point {
        let starts = self.starts(text);
        match starts.get(row + 1) {
            Some(&next) if byte >= next => {
                let last = text[..next].graphemes(true).next_back();
                (line, next - last.map_or(0, str::len))
            }
            _ => (line, byte),
        }
    }

    /// The cell column of the cursor in its row.
    pub fn column(&self, buffer: &Buffer) -> usize {
        let (line, byte) = buffer.cursor;
        let text = &buffer.lines()[line];
        let starts = self.starts(text);
        wide(&text[starts[Self::row_of(&starts, byte)]..byte])
    }

    /// The place some rows above or below the cursor.
    pub fn vertical(&self, buffer: &Buffer, delta: i32, column: usize) -> Point {
        let lines = buffer.lines();
        let (mut line, byte) = buffer.cursor;
        let mut starts = self.starts(&lines[line]);
        let mut row = Self::row_of(&starts, byte);
        for _ in 0..delta.unsigned_abs() {
            if delta < 0 {
                if row > 0 {
                    row -= 1;
                } else if line > 0 {
                    line -= 1;
                    starts = self.starts(&lines[line]);
                    row = starts.len() - 1;
                } else {
                    return (0, 0);
                }
            } else if row + 1 < starts.len() {
                row += 1;
            } else if line + 1 < lines.len() {
                line += 1;
                starts = self.starts(&lines[line]);
                row = 0;
            } else {
                return buffer.end();
            }
        }
        let text = &lines[line];
        let to = starts.get(row + 1).copied().unwrap_or(text.len());
        let byte = Self::byte_at(text, starts[row], to, column);
        self.inside(text, row, byte, line)
    }

    /// The start or the end of the cursor's row.
    pub fn edge(&self, buffer: &Buffer, end: bool) -> Point {
        let (line, byte) = buffer.cursor;
        let text = &buffer.lines()[line];
        let starts = self.starts(text);
        let row = Self::row_of(&starts, byte);
        if end {
            return self.inside(
                text,
                row,
                starts.get(row + 1).map_or(text.len(), |&s| s),
                line,
            );
        }
        // Home goes to the text first and to the margin after that.
        let indent = text.len() - text.trim_start().len();
        if row == 0 && byte != indent {
            return (line, indent);
        }
        (line, starts[row])
    }

    pub fn draw(&self, f: &mut Frame, buffer: &Buffer, look: &Look) {
        let p = theme::get();
        let digits = usize::from(self.gutter).saturating_sub(3);
        let selection = buffer.selection();
        let mut caret = None;
        for (y, (line, row, from, to)) in (self.area.y..).zip(self.rows(buffer)) {
            let text = &buffer.lines()[line];
            let own = line == buffer.cursor.0;
            let area = Rect::new(self.area.x, y, self.area.width, 1);
            let base = Style::new()
                .fg(p.text)
                .bg(if own { p.side } else { p.base });
            let out = f.buffer_mut();
            out.set_style(area, base);
            let number = if row == 0 {
                format!(" {:>digits$}  ", line + 1)
            } else {
                format!(" {:>digits$}  ", "↳")
            };
            out.set_stringn(
                area.x,
                y,
                number,
                area.width.into(),
                Style::new().fg(p.muted),
            );
            let start = self.area.x + self.gutter.min(self.area.width);
            let mut column = 0;
            let mut inks = (look.colours)(line);
            let first = look
                .hits
                .partition_point(|h| (h.line, h.end) <= (line, from));
            let mut hits = &look.hits[first..];
            for (at, glyph) in text[from..to].grapheme_indices(true) {
                let at = from + at;
                if at == buffer.cursor.1 && own {
                    caret = Some((column, y));
                }
                let size = width(glyph);
                let (here, next) = (column, column + size);
                column = next;
                if here < self.left {
                    continue;
                }
                let x = start as usize + here - self.left;
                if x + size > area.right().into() {
                    break;
                }
                let mut style = Style::new();
                while inks.first().is_some_and(|ink| ink.end as usize <= at) {
                    inks = &inks[1..];
                }
                if let Some(ink) = inks.first().filter(|ink| ink.start as usize <= at) {
                    style = style.fg(ink.colour());
                }
                while hits.first().is_some_and(|h| (h.line, h.end) <= (line, at)) {
                    hits = &hits[1..];
                }
                if let Some(hit) = hits.first()
                    && hit.line == line
                    && hit.start <= at
                {
                    style = if look.current == Some(*hit) {
                        style.bg(p.gold).fg(p.base)
                    } else {
                        style.bg(p.selected).fg(p.gold)
                    };
                }
                if selection.is_some_and(|(a, b)| a <= (line, at) && (line, at) < b) {
                    style = style.bg(p.selected);
                }
                let shown = if glyph == "\t" { "    " } else { glyph };
                out.set_stringn(x as u16, y, shown, size, style);
            }
            let last = to == text.len();
            if own && last && buffer.cursor.1 == text.len() {
                caret = Some((column, y));
            }
            // The selected end of a line, which has no letter to show it.
            if last
                && column >= self.left
                && selection.is_some_and(|(a, b)| a <= (line, text.len()) && line < b.0)
                && let Some(cell) =
                    out.cell_mut((start + (column - self.left).min(self.room()) as u16, y))
            {
                cell.set_style(Style::new().bg(p.selected));
            }
        }
        if let Some((column, y)) = caret
            && look.focused
            && column >= self.left
        {
            let x = usize::from(self.area.x + self.gutter) + column - self.left;
            let x = x.min(usize::from(self.area.right()) - 1) as u16;
            if let Some(cell) = f.buffer_mut().cell_mut((x, y)) {
                cell.set_style(Style::new().fg(p.base).bg(p.mint));
            }
            // Input methods open their window where the cursor is.
            f.set_cursor_position((x, y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(text: &str) -> Buffer {
        Buffer::new(text.split('\n').map(str::to_owned).collect())
    }

    fn view(b: &Buffer, width: u16, height: u16, wrap: bool) -> View {
        let mut view = View {
            wrap,
            ..Default::default()
        };
        view.fit(Rect::new(0, 0, width + 5, height), b);
        view
    }

    #[test]
    fn wrapped_rows_and_tabs_keep_cells_and_bytes_together() {
        let b = buffer("\talpha beta gamma\nx");
        let v = view(&b, 12, 6, true);
        let rows: Vec<_> = v.rows(&b).iter().map(|r| (r.0, r.2, r.3)).collect();
        assert_eq!(rows, [(0, 0, 7), (0, 7, 17), (1, 0, 1)]);
        let at = |x: u16, y: u16| v.place(&b, (x + 5, y).into());
        assert_eq!(at(0, 0), (0, 0));
        assert_eq!(at(3, 0), (0, 0));
        assert_eq!(at(4, 0), (0, 1));
        assert_eq!(at(5, 1), (0, 12));
        // Past the end of a wrapped row the cursor stays in that row.
        assert_eq!(at(11, 0), (0, 6));
        assert_eq!(at(40, 5), (1, 1));
    }

    #[test]
    fn moving_up_and_down_keeps_the_column_over_wide_letters() {
        let mut b = buffer("한글 text\nab\n가나다라");
        let v = view(&b, 40, 6, false);
        b.cursor = (0, 6);
        assert_eq!(v.column(&b), 4);
        assert_eq!(v.vertical(&b, 1, 4), (1, 2));
        assert_eq!(v.vertical(&b, 2, 4), (2, 6));
        assert_eq!(v.vertical(&b, 9, 4), b.end());
        assert_eq!(v.vertical(&b, -1, 4), (0, 0));
    }

    #[test]
    fn the_view_follows_the_cursor_and_stops_at_the_last_line() {
        let text: Vec<_> = (0..100).map(|i| format!("line {i}")).collect();
        let mut b = buffer(&text.join("\n"));
        let mut v = view(&b, 40, 10, false);
        for line in [9, 10, 60, 59, 3, 99, 0] {
            b.cursor = (line, 0);
            v.follow(&b);
            assert!(
                (v.top.0..v.top.0 + 10).contains(&line),
                "{line} {:?}",
                v.top
            );
        }
        v.scroll(&b, 1000);
        assert_eq!(v.top, (90, 0));
        v.scroll(&b, -1000);
        assert_eq!(v.top, (0, 0));
    }
}
