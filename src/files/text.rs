//! File positions use source lines and bytes. Only scrolling and drawing use visual rows.
use super::{Preview, markdown::Target, place};
use crate::{find::Marks, theme};
use ratatui::{Frame, buffer::CellWidth, layout::Rect, style::Style, text::Line};
use std::{
    cell::{Cell, OnceCell, RefCell},
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextView {
    pub left: usize,
    pub wrap: bool,
    /// Old and new text of a diff side by side, where the pane has room.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub split: bool,
    /// An anchor inside the first visible source line. Never used directly as a slice index.
    pub byte: usize,
    /// Show Markdown for reading instead of its source.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rendered: bool,
}

#[derive(Debug, Default)]
pub(super) struct Layout {
    view: Cell<TextView>,
    pub(super) width: Cell<usize>,
    columns: OnceCell<Columns>,
    rows: RefCell<Rows>,
}

#[derive(Debug, Default)]
struct Columns {
    widest: usize,
    // Sparse (line, column, byte) index so scrolling a long line never scans its entire prefix.
    stops: Vec<(usize, usize, usize)>,
}

impl Columns {
    fn new(lines: &[String]) -> Self {
        let mut columns = Self::default();
        for (line, text) in lines.iter().enumerate() {
            if text.is_ascii() {
                columns.widest = columns.widest.max(text.len());
                for byte in (256..text.len()).step_by(256) {
                    columns.stops.push((line, byte, byte));
                }
                continue;
            }
            let mut col = 0;
            let mut next = 256;
            for (byte, glyph) in text.grapheme_indices(true) {
                if byte >= next {
                    columns.stops.push((line, col, byte));
                    next = byte + 256;
                }
                col += usize::from(glyph.cell_width());
            }
            columns.widest = columns.widest.max(col);
        }
        columns
    }

    // A wide glyph crossing the left edge leaves a gap before the next glyph.
    fn clip(&self, line: usize, text: &str, left: usize) -> (usize, u16) {
        if left == 0 {
            return (0, 0);
        }
        let end = self
            .stops
            .partition_point(|&(i, col, _)| (i, col) <= (line, left));
        let (_, mut col, base) = self.stops[..end]
            .last()
            .copied()
            .filter(|&(i, _, _)| i == line)
            .unwrap_or_default();
        for (offset, glyph) in text[base..].grapheme_indices(true) {
            if col >= left {
                return (base + offset, (col - left) as u16);
            }
            col += usize::from(glyph.cell_width());
        }
        (text.len(), 0)
    }
}

/// What a row on screen shows of the source.
pub(super) struct Part {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    /// Cells left empty by a wide character that crosses the left edge.
    pub gap: u16,
}

/// The bytes at which a line continues on another row of `width` cells.
pub fn breaks(text: &str, width: usize, mut each: impl FnMut(usize)) {
    if text.len() <= width {
        return;
    }
    let mut used = 0;
    let mut word = None;
    let mut has_text = false;
    for (byte, glyph) in text.grapheme_indices(true) {
        let size = usize::from(glyph.cell_width());
        let space = glyph.trim().is_empty();
        // A separator after an exactly full row belongs to that row.
        // Keep indentation and split overlong words only between graphemes.
        if used > 0 && used + size > width && !(space && has_text && used == width) {
            let (start, advance) = word.take().filter(|_| !space).unwrap_or((byte, used));
            each(start);
            used -= advance;
            has_text = false;
        }
        if space {
            if has_text {
                word = Some((byte + glyph.len(), used + size));
            }
        } else {
            has_text = true;
        }
        used += size;
    }
}

#[derive(Debug, Default)]
struct Rows {
    width: usize,
    starts: Vec<(usize, usize)>,
}

impl Rows {
    fn wrap(&mut self, lines: &[String], width: usize) {
        if self.width == width {
            return;
        }
        self.width = width;
        self.starts.clear();
        for (line, text) in lines.iter().enumerate() {
            self.starts.push((line, 0));
            breaks(text, width, |byte| self.starts.push((line, byte)));
        }
    }

    fn at(&self, line: usize, byte: usize) -> usize {
        self.starts
            .partition_point(|&p| p <= (line, byte))
            .saturating_sub(1)
    }
}

impl Preview {
    pub fn view(&self) -> TextView {
        self.layout.view.get()
    }

    pub fn set_view(&self, view: TextView) {
        self.layout.view.set(view);
    }

    pub fn toggle_wrap(&self) {
        self.set_view(TextView {
            wrap: !self.view().wrap,
            byte: 0,
            ..self.view()
        });
    }

    pub(super) fn wrap_width(&self) -> Option<usize> {
        let width = self.layout.width.get();
        (self.view().wrap && width > 0).then_some(width)
    }

    /// Do the work of the first draw of a long file ahead of it.
    pub(super) fn prepare(&self, wrap: Option<usize>) {
        self.columns();
        if let Some(width) = wrap {
            self.layout.rows.borrow_mut().wrap(&self.lines, width);
        }
    }

    /// Bring a position into view. What is on screen already stays where it is.
    pub(super) fn reveal(&self, line: usize, byte: usize) {
        let height = self.height.get();
        let above = height / 3;
        if self.is_reading() {
            return self.reveal_reading(line);
        }
        let mut view = self.view();
        if view.wrap {
            let mut rows = self.layout.rows.borrow_mut();
            rows.wrap(&self.lines, self.layout.width.get().max(1));
            let row = rows.at(line, byte);
            let first = self.first_row(&rows);
            if !(first..first + height).contains(&row) {
                let (line, byte) = rows.starts[row.saturating_sub(above)];
                self.top.set(line);
                view.byte = byte;
                self.set_view(view);
            }
            return;
        }
        if !(self.top()..self.top() + height).contains(&line) {
            self.top.set(line.saturating_sub(above));
        }
        let width = self.layout.width.get();
        let column: usize = self.lines[line][..byte]
            .graphemes(true)
            .map(|g| usize::from(g.cell_width()))
            .sum();
        if !(view.left..view.left + width).contains(&column) {
            view.left = if column < width {
                0
            } else {
                column - width / 3
            };
            self.set_view(view);
        }
    }

    fn columns(&self) -> &Columns {
        self.layout
            .columns
            .get_or_init(|| Columns::new(&self.lines))
    }

    pub fn max_left(&self) -> usize {
        if self.view().wrap || self.is_reading() {
            0
        } else {
            self.columns()
                .widest
                .saturating_sub(self.layout.width.get())
        }
    }

    pub fn scroll_x(&self, delta: i32) {
        let mut view = self.view();
        if let Some(picture) = self.picture() {
            picture.pan(delta, 0);
        } else if self.shows_table() {
            // One column at a time, whatever the distance.
            let last = self.table_columns().saturating_sub(1);
            let by = delta.signum() as isize;
            view.left = view.left.saturating_add_signed(by).min(last);
            self.set_view(view);
        } else if !view.wrap && !self.is_reading() {
            view.left = view
                .left
                .saturating_add_signed(delta as isize)
                .min(self.max_left());
            self.set_view(view);
        }
    }

    pub fn scroll(&self, delta: i32) {
        if self.error.is_some() {
            return;
        }
        if let Some(picture) = self.picture() {
            return picture.pan(0, delta);
        }
        if self.shows_table() {
            return self.scroll_table(delta);
        }
        if self.is_reading() {
            return self.scroll_reading(delta);
        }
        let move_by = |from: usize, count: usize| {
            let total = count + usize::from(self.truncated);
            from.saturating_add_signed(delta as isize)
                .min(total.saturating_sub(self.height.get()))
        };
        let mut view = self.view();
        if !view.wrap {
            self.top.set(move_by(self.top(), self.lines.len()));
            return;
        }
        let width = self.layout.width.get();
        if width == 0 {
            return;
        }
        let mut rows = self.layout.rows.borrow_mut();
        rows.wrap(&self.lines, width);
        let next = move_by(self.first_row(&rows), rows.starts.len());
        let (line, byte) = rows
            .starts
            .get(next)
            .copied()
            .unwrap_or((self.lines.len(), 0));
        self.top.set(line);
        view.byte = byte;
        self.set_view(view);
    }

    fn first_row(&self, rows: &Rows) -> usize {
        if self.top() >= self.lines.len() {
            rows.starts.len()
        } else {
            rows.at(self.top(), self.view().byte)
        }
    }

    #[cfg(test)]
    pub fn draw(&self, frame: &mut Frame, area: Rect) {
        self.draw_marked(frame, area, Marks::default(), None);
    }

    /// Draw and return the links on screen. Pictures inside `pictures` are
    /// offered to the terminal.
    pub fn draw_marked(
        &self,
        frame: &mut Frame,
        area: Rect,
        marks: Marks,
        pictures: Option<&Path>,
    ) -> Vec<Target> {
        if self.shows_table() {
            self.draw_table(frame, area);
            return vec![];
        }
        if self.is_reading() {
            return self.draw_reading(frame, area, marks, pictures);
        }
        self.draw_source(frame, area, marks);
        vec![]
    }

    /// The part of a line in a row on screen.
    pub(super) fn source_row(&self, n: usize) -> Option<Part> {
        let view = self.view();
        if !view.wrap {
            let line = self.top() + n;
            let text = self.lines.get(line)?;
            let (start, gap) = self.columns().clip(line, text, view.left);
            let end = text.len();
            return Some(Part {
                line,
                start,
                end,
                gap,
            });
        }
        let rows = self.layout.rows.borrow();
        let n = self.first_row(&rows) + n;
        let &(line, start) = rows.starts.get(n)?;
        let next = rows.starts.get(n + 1).filter(|(i, _)| *i == line);
        Some(Part {
            line,
            start,
            end: next.map_or(self.lines[line].len(), |&(_, byte)| byte),
            gap: 0,
        })
    }

    /// The first and the last line behind each row of a page of that height.
    pub(super) fn lines_on_screen(&self, height: usize) -> Vec<(usize, usize)> {
        if self.error.is_some() || !self.shows_text() {
            return vec![];
        }
        if self.is_reading() {
            return self.reading_rows(height);
        }
        let rows = (0..height).map_while(|n| self.source_row(n));
        rows.map(|part| (part.line, part.line)).collect()
    }

    pub(super) fn draw_limit(&self, frame: &mut Frame, row: Rect) {
        let text = format!("  … Preview limited to {}", place::size(self.limit));
        frame.render_widget(Line::styled(text, theme::get().muted), row);
    }

    fn draw_source(&self, frame: &mut Frame, area: Rect, marks: Marks) {
        if area.is_empty() {
            return;
        }
        let theme = theme::get();
        if let Some(error) = &self.error {
            frame.render_widget(
                Line::styled(error.as_str(), Style::new().fg(theme.red)),
                area,
            );
            return;
        }
        let digits = self.lines.len().to_string().len().max(2);
        let width = usize::from(area.width).saturating_sub(digits + 3).max(1);
        self.layout.width.set(width);
        self.height.set(area.height.into());
        self.area.set(area);
        self.settle();
        self.scroll_x(0);
        self.scroll(0);
        for (n, row) in area.rows().enumerate() {
            let Some(part) = self.source_row(n) else {
                if self.truncated {
                    self.draw_limit(frame, row);
                }
                break;
            };
            let Part {
                line: index,
                start: byte,
                end,
                gap,
            } = part;
            let text = &self.lines[index];
            let buffer = frame.buffer_mut();
            let gutter = if byte == 0 || !self.view().wrap {
                format!(" {:>digits$}  ", index + 1)
            } else {
                format!(" {:>digits$}  ", "↳")
            };
            let (x, _) = buffer.set_stringn(row.x, row.y, gutter, row.width.into(), theme.muted);
            let x = x.saturating_add(gap).min(row.right());
            let visible = &text[byte..end];
            let (end, _) =
                buffer.set_stringn(x, row.y, visible, (row.right() - x).into(), theme.text);
            self.highlight.paint(
                buffer,
                Rect::new(x, row.y, end - x, 1),
                index,
                byte,
                visible,
            );
            self.paint_mark(
                buffer,
                row,
                Rect::new(x, row.y, end - x, 1),
                index,
                byte,
                visible,
            );
            let area = Rect::new(x, row.y, end - x, 1);
            let drawn = Rect::new(x, row.y, row.right() - x, 1);
            self.paint_selection(buffer, drawn, index, byte, visible);
            place::paint_marks(buffer, area, byte, visible, index, marks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
    use std::fs;

    fn preview(text: &str) -> Preview {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("text.rs");
        fs::write(&path, text).unwrap();
        Preview::load(&path, 0).unwrap()
    }

    fn draw(p: &Preview, width: u16, height: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width + 5, height)).unwrap();
        term.draw(|frame| p.draw(frame, frame.area())).unwrap();
        term.backend().buffer().clone()
    }

    fn row(b: &Buffer, n: u16) -> String {
        (0..b.area.width).map(|x| b[(x, n)].symbol()).collect()
    }

    #[test]
    fn horizontal_scroll_preserves_gutter_columns_and_token_colours() {
        let p = preview("界let a = 42;\nshort");
        draw(&p, 6, 2);
        assert_eq!(p.max_left(), 7);
        p.scroll_x(1);
        let b = draw(&p, 6, 2);
        assert_eq!(row(&b, 0), "  1   let a");
        assert_eq!(row(&b, 1), "  2  hort  ");
        p.scroll_x(i32::MAX);
        let b = draw(&p, 6, 2);
        assert_eq!(row(&b, 0), "  1   = 42;");
        assert_eq!(b[(8, 0)].fg, theme::get().gold);
        assert_eq!(p.view().left, 7);
        draw(&p, 32, 2);
        assert_eq!(p.view().left, 0);
    }

    #[test]
    fn wrap_keeps_words_and_indentation_and_scrolls_one_visual_row_at_a_time() {
        let p = preview("  fn sample() {\n    let n = 42;\n}");
        p.toggle_wrap();
        let b = draw(&p, 8, 2);
        assert_eq!(row(&b, 0).trim_end(), "  1    fn");
        assert_eq!(row(&b, 1), "  ↳  sample()");
        p.scroll(1);
        assert_eq!(p.top(), 0);
        assert_eq!(p.view().byte, 5);
        let b = draw(&p, 8, 2);
        assert_eq!(row(&b, 0), "  ↳  sample()");
        assert_eq!(row(&b, 1).trim_end(), "  ↳  {");
        p.scroll(i32::MAX);
        let b = draw(&p, 8, 2);
        assert_eq!(row(&b, 0).trim_end(), "  ↳  n = 42;");
        assert_eq!(b[(9, 0)].fg, theme::get().gold);
        assert_eq!(row(&b, 1).trim_end(), "  3  }");
        p.scroll(i32::MIN);
        assert_eq!((p.top(), p.view().byte), (0, 0));
    }

    #[test]
    fn wrapped_truncated_file_scrolls_back_from_the_notice() {
        let p = preview(&format!(
            "{}end!",
            " ".repeat(crate::files::PREVIEW_LIMIT - 3)
        ));
        p.toggle_wrap();
        draw(&p, 32, 1);
        p.scroll(i32::MAX);
        assert!(row(&draw(&p, 32, 1), 0).contains("Preview limited"));
        p.scroll(-1);
        assert!(row(&draw(&p, 32, 1), 0).ends_with("end"));
        assert!(p.view().byte > 65535);
    }

    #[test]
    fn wrapping_long_unicode_lines_resizes_around_a_valid_anchor() {
        let p = preview(&format!("{}end", "e\u{301}👩‍💻".repeat(2000)));
        draw(&p, 6, 1);
        p.scroll_x(i32::MAX);
        assert_eq!(row(&draw(&p, 6, 1), 0), "  1  e\u{301}👩‍💻 end");
        let before = p.view().left;
        p.toggle_wrap();
        p.scroll_x(-3);
        assert_eq!(p.max_left(), 0);
        p.scroll(i32::MAX);
        assert_eq!(row(&draw(&p, 6, 1), 0).trim_end(), "  ↳  end");
        assert!(row(&draw(&p, 9, 1), 0).contains("end"));
        p.toggle_wrap();
        assert_eq!(p.view().left, before);
        p.set_view(TextView {
            split: false,
            wrap: true,
            left: usize::MAX,
            byte: usize::MAX,
            ..Default::default()
        });
        p.set_top(usize::MAX);
        assert!(row(&draw(&p, 9, 1), 0).contains("end"));
    }
}
