//! A position in a file that another tool named, and the mark it leaves.
use super::{FULL_LIMIT, Preview, TextView, clean};
use crate::{find::Marks, theme};
use ratatui::{
    buffer::{Buffer, CellWidth},
    layout::Rect,
    style::Style,
};
use unicode_segmentation::UnicodeSegmentation;

/// Counted from zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub line: usize,
    pub column: Column,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Column {
    Whole,
    /// Characters of the file before it, as compilers count.
    Character(usize),
    /// Bytes of the file before it, and how many bytes it takes on screen.
    Bytes(usize, usize),
}

impl Place {
    pub fn line(line: usize) -> Self {
        Self {
            line,
            column: Column::Whole,
        }
    }
}

/// The line that was asked for, and a part of it in bytes of the shown text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// The text as it is shown and where its tabs were.
pub(crate) fn expand(line: &str) -> (String, Vec<u32>) {
    let mut text = String::with_capacity(line.len());
    let mut tabs = vec![];
    for (i, part) in line.split('\t').enumerate() {
        if i > 0 {
            tabs.push(text.len() as u32);
            text.push_str("    ");
        }
        text.push_str(&clean(part));
    }
    (text, tabs)
}

/// Where a line of the old text is in the new one. Inside the part that changed
/// it is the line whose surroundings agree most, or the one of the same number.
pub(crate) fn follow(old: &[String], new: &[String], line: usize) -> usize {
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if line < same {
        return line;
    }
    let most = old.len().min(new.len()) - same;
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(most)
        .take_while(|(a, b)| a == b)
        .count();
    if line < old.len() && line >= old.len() - tail {
        line + new.len() - old.len()
    } else if line < old.len() {
        let middle = same..new.len() - tail;
        let agree = |&at: &usize| {
            let after = old[line..].iter().zip(&new[at..]);
            let before = old[..line].iter().rev().zip(new[..at].iter().rev());
            let count = |pairs: &mut dyn Iterator<Item = (&String, &String)>| {
                pairs.take(8).take_while(|(a, b)| a == b).count()
            };
            let here = count(&mut { after });
            (here > 0).then(|| here + count(&mut { before }))
        };
        // Of two that agree as much, the nearer one.
        middle
            .filter_map(|at| Some((agree(&at)?, std::cmp::Reverse(at.abs_diff(line)), at)))
            .max()
            .map_or(line, |(_, _, at)| at)
    } else {
        line
    }
}

pub(super) fn size(bytes: usize) -> String {
    match bytes >> 20 {
        0 => format!("{} KiB", bytes >> 10),
        mib => format!("{mib} MiB"),
    }
}

impl Preview {
    /// Show a position. A part of the file that is not loaded is read first.
    pub fn go(&self, place: Place) {
        self.goal.set(Some(place));
        if self.is_table() && place.column != Column::Whole {
            // Only the text shows a position inside a line.
            self.set_view(TextView {
                rendered: false,
                left: 0,
                ..self.view()
            });
        }
        if self.truncated && place.line >= self.lines.len() {
            self.load_all();
        }
    }

    /// The line that is read: one that a search or link led to, or else the
    /// first of the `height` on screen.
    pub fn here(&self, height: usize) -> usize {
        let top = self.top();
        let mark = self.mark.get().map(|mark| mark.line);
        mark.filter(|line| (top..top + height).contains(line))
            .unwrap_or(top)
    }

    /// Ask the background reader for the rest of the file, up to the limit.
    pub fn load_all(&self) {
        if self.truncated {
            self.want.set(FULL_LIMIT);
        }
    }

    /// Called while drawing, when the size of the pane is known.
    pub(super) fn settle(&self) {
        let Some(place) = self.goal.get() else {
            return;
        };
        if self.waiting() && place.line >= self.lines.len() {
            return;
        }
        self.goal.set(None);
        let line = place.line.min(self.lines.len().saturating_sub(1));
        let (start, end) = if line == place.line {
            self.locate(line, place.column)
        } else {
            (0, 0)
        };
        self.mark.set(Some(Mark { line, start, end }));
        self.reveal(line, start);
    }

    fn locate(&self, line: usize, column: Column) -> (usize, usize) {
        let text = &self.lines[line];
        let (count, bytes, length) = match column {
            Column::Whole => return (0, 0),
            Column::Character(count) => (count, false, 0),
            Column::Bytes(count, length) => (count, true, length),
        };
        let (mut at, mut passed) = (0, 0);
        while passed < count {
            let key = (line as u32, at as u32);
            if self.tabs.binary_search(&key).is_ok() {
                at += 4;
                passed += 1;
            } else if let Some(c) = text[at..].chars().next() {
                at += c.len_utf8();
                // A control character was one byte before it was replaced.
                let size = if c == '�' { 1 } else { c.len_utf8() };
                passed += if bytes { size } else { 1 };
            } else {
                break;
            }
        }
        let next = text[at..].graphemes(true).next().map_or(0, str::len);
        let end = text.floor_char_boundary(at + length);
        (at, end.max(at + next))
    }

    pub(super) fn paint_mark(
        &self,
        buffer: &mut Buffer,
        row: Rect,
        text: Rect,
        index: usize,
        byte: usize,
        visible: &str,
    ) {
        let Some(mark) = self.mark.get().filter(|mark| mark.line == index) else {
            return;
        };
        let p = theme::get();
        buffer.set_style(row, Style::new().bg(p.selected));
        paint(
            buffer,
            text,
            byte,
            visible,
            mark.start..mark.end,
            Style::new().fg(p.gold).bold().underlined(),
        );
    }
}

/// Show the matches of a search in line `line` of a text.
pub(super) fn paint_marks(
    buffer: &mut Buffer,
    area: Rect,
    byte: usize,
    visible: &str,
    line: usize,
    marks: Marks,
) {
    let p = theme::get();
    let hits = marks.line(line);
    // A long line can have thousands of matches, and few of them on screen.
    let from = hits.partition_point(|hit| hit.end <= byte);
    for hit in &hits[from..] {
        if hit.start >= byte + visible.len() {
            break;
        }
        let style = if marks.current == Some(*hit) {
            Style::new().bg(p.gold).fg(p.base)
        } else {
            Style::new().bg(p.selected).fg(p.gold)
        };
        paint(buffer, area, byte, visible, hit.start..hit.end, style);
    }
}

/// Style a byte range of a line of which `visible` starts at `byte`.
pub(super) fn paint(
    buffer: &mut Buffer,
    area: Rect,
    byte: usize,
    visible: &str,
    range: std::ops::Range<usize>,
    style: Style,
) {
    let mut x = area.x;
    for (at, g) in visible.grapheme_indices(true) {
        let at = byte + at;
        if x >= area.right() || at >= range.end {
            break;
        }
        let width = g.cell_width();
        if at + g.len() > range.start {
            let area = Rect::new(x, area.y, width, 1).intersection(area);
            buffer.set_style(area, style);
        }
        x += width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{PREVIEW_LIMIT, TextView};
    use ratatui::{Terminal, backend::TestBackend};
    use std::fs;

    fn file(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("text");
        fs::write(&path, text).unwrap();
        (dir, path)
    }

    fn draw(p: &Preview) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(25, 6)).unwrap();
        term.draw(|f| p.draw(f, f.area())).unwrap();
        term.backend().buffer().clone()
    }

    #[test]
    fn a_position_is_marked_at_the_character_a_compiler_counts() {
        let lines: String = (0..40).map(|i| format!("\t한 \tx{i}\n")).collect();
        let (_dir, path) = file(&lines);
        let p = Preview::load(&path, 0).unwrap();
        for wrap in [false, true] {
            p.set_view(TextView {
                wrap,
                ..Default::default()
            });
            p.go(Place {
                line: 20,
                column: Column::Character(4),
            });
            let b = draw(&p);
            assert_eq!(p.top(), 18);
            let marked: String = b
                .content()
                .iter()
                .filter(|c| c.fg == theme::get().gold)
                .map(|c| c.symbol())
                .collect();
            assert_eq!(marked, "x");
            assert_eq!(b[(0, 2)].bg, theme::get().selected);
        }
        // A position on screen does not move the text.
        p.go(Place::line(21));
        draw(&p);
        assert_eq!(p.top(), 18);
        p.go(Place::line(4000));
        draw(&p);
        assert_eq!(p.mark.get().unwrap().line, 39);
    }

    #[test]
    fn a_column_in_a_long_line_scrolls_sideways() {
        let (_dir, path) = file(&format!("{}end", "x".repeat(300)));
        let p = Preview::load(&path, 0).unwrap();
        p.go(Place {
            line: 0,
            column: Column::Character(300),
        });
        let b = draw(&p);
        let row: String = (0..25).map(|x| b[(x, 0)].symbol()).collect();
        assert!(row.contains("end"), "{row}");
    }

    #[test]
    fn a_line_past_the_first_part_is_read_and_then_shown() {
        let line = "0123456789abcde\n";
        let count = 2 * PREVIEW_LIMIT / line.len();
        let (_dir, path) = file(&line.repeat(count));
        let p = Preview::load(&path, 0).unwrap();
        assert!(!p.waiting());
        p.go(Place::line(count - 1));
        draw(&p);
        assert!(p.waiting() && p.mark.get().is_none());
        let full = Preview::changed(&path, Some(p.known())).unwrap();
        full.adopt(&p);
        draw(&full);
        assert!(!full.waiting() && !full.truncated);
        assert_eq!(full.mark.get().unwrap().line, count - 1);
        assert!(Preview::changed(&path, Some(full.known())).is_none());
        // A tab that was left there comes back to the same line.
        assert!(Preview::load(&path, count - 9).unwrap().waiting());
    }

    #[test]
    fn coming_back_to_a_long_file_leaves_reading_it_to_the_background() {
        let line = "0123456789abcde\n";
        let count = 2 * PREVIEW_LIMIT / line.len();
        let (dir, path) = file(&line.repeat(count));
        let mut files = crate::files::Files::new(dir.path());
        let first = Preview::load(&path, 0).unwrap();
        first.load_all();
        let full = Preview::changed(&path, Some(first.known())).unwrap();
        full.adopt(&first);
        full.set_top(count - 9);
        let version = full.version;
        files.install_preview(full);
        files.refresh();
        let kept = files.preview().unwrap();
        assert_eq!((kept.version, kept.top()), (version, count - 9));
        fs::write(&path, line).unwrap();
        assert!(Preview::changed(&path, Some(kept.known())).is_some());
    }

    #[test]
    fn a_reload_follows_the_text_on_screen() {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let old = lines("a\nb\nc\nd\ne");
        assert_eq!(follow(&old, &lines("a\nb\nc\nd\ne\nf"), 3), 3);
        assert_eq!(follow(&old, &lines("new\nnew\na\nb\nc\nd\ne"), 3), 5);
        assert_eq!(follow(&old, &lines("d\ne"), 3), 0);
        assert_eq!(follow(&old, &lines("a\nx\ny\nd\ne"), 2), 2);
        assert_eq!(follow(&old, &[], 3), 3);
        assert_eq!(follow(&[], &old, 3), 3);
    }
}
