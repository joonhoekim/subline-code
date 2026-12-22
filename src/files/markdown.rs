//! Markdown as text for reading. The parser sees what the plain view shows, so
//! lines have the same numbers in both, and every drawn row knows its lines.
mod layout;
mod parse;
#[cfg(test)]
mod tests;

use super::{highlight::Highlight, place};
use crate::{find::Marks, live, theme};
pub(super) use layout::Row;
pub(crate) use parse::code;
use ratatui::{
    Frame,
    buffer::{Buffer, CellWidth},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use std::{
    cell::{Ref, RefCell},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;

/// A document that was read once. Only the rows depend on the width.
#[derive(Debug, Default)]
pub(super) struct Document {
    /// Differs between any two documents.
    pub version: u64,
    /// The text of each paragraph, cell and line of code, without markup.
    pub strings: Arc<Vec<String>>,
    texts: Vec<Text>,
    blocks: Vec<Block>,
    code: Vec<Highlight>,
    pub links: Vec<Link>,
    /// Names a link can point to, and the lines they stand on.
    anchors: Vec<(String, usize)>,
    rows: RefCell<Rows>,
}

#[derive(Debug, Default)]
struct Rows {
    width: usize,
    list: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub text: String,
    pub target: String,
    /// The line it stands on.
    pub line: usize,
    pub image: bool,
    /// A picture on this machine, for a terminal that shows it.
    picture: Option<(PathBuf, String)>,
}

#[derive(Debug, Default)]
struct Text {
    runs: Vec<Run>,
    /// Where each line of the source begins, as (byte, line).
    lines: Vec<(usize, usize)>,
    /// The block of code and the line in it.
    code: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    range: Range<usize>,
    look: Look,
    link: Option<usize>,
    image: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    muted: bool,
    /// The level, or zero.
    heading: u8,
    ink: Option<Ink>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Muted,
    Blue,
    Mint,
    Gold,
    Red,
}

/// What stands left of a block: bars of quotes, and marks and room of lists.
type Pieces = Vec<(String, Ink)>;

#[derive(Debug)]
struct Block {
    first: Pieces,
    rest: Pieces,
    kind: Kind,
    /// First and last line of the source.
    source: (usize, usize),
}

#[derive(Debug)]
enum Kind {
    Text(usize),
    /// Its lines, and what to call it.
    Code(Range<usize>, String),
    Rule,
    Space,
    Table {
        columns: Vec<pulldown_cmark::Alignment>,
        /// The first row is the head.
        rows: Vec<Vec<usize>>,
    },
}

/// Part of a drawn row that a click can use.
pub(super) type Target = (Rect, usize);

pub(super) fn is(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str());
    extension.is_some_and(|e| {
        ["md", "markdown", "mdown", "mkd"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// The rows of a text that is no file, for a page that arranges its own. Links
/// cannot be clicked there, so web addresses follow the text. Also the first
/// row of each block of code, if it has one.
pub(crate) fn lines(text: &[String], width: u16) -> (Vec<Line<'static>>, Vec<Option<usize>>) {
    let doc = Document::new(Path::new(""), text);
    let area = Rect::new(0, 0, width.max(1), 1);
    let mut buffer = Buffer::empty(area);
    let mut lines = vec![];
    for first in 0..doc.rows(area.width.into()).len() {
        buffer.reset();
        doc.paint(&mut buffer, area, first, None, Marks::default(), None);
        lines.push(line(&buffer));
    }
    let blocks = doc.blocks.iter();
    let code = blocks.filter(|b| matches!(b.kind, Kind::Code(..)));
    let starts = code.map(|block| {
        let rows = doc.rows(area.width.into());
        rows.iter()
            .position(|row| row.code && row.source.0 == block.source.0)
    });
    let starts = starts.collect();
    let mut shown: Vec<&str> = vec![];
    for link in &doc.links {
        let web = link.target.starts_with("https://") || link.target.starts_with("http://");
        if web && !link.text.contains(&link.target) && !shown.contains(&link.target.as_str()) {
            shown.push(&link.target);
        }
    }
    let muted = Style::new().fg(theme::get().muted);
    lines.extend(shown.iter().flat_map(|target| {
        let target = vec![(format!("↗ {target}"), muted)];
        crate::transcript::wrap(target, width, "", "  ")
    }));
    (lines, starts)
}

/// The first row of a buffer as text, without the room at its end.
fn line(buffer: &Buffer) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = vec![];
    let mut skip = 0;
    for cell in &buffer.content[..usize::from(buffer.area.width)] {
        if skip > 0 {
            // The other half of a wide character.
            skip -= 1;
            continue;
        }
        skip = usize::from(cell.cell_width()).saturating_sub(1);
        let mut style = Style::new().add_modifier(cell.modifier);
        style.fg = Some(cell.fg).filter(|c| *c != Color::Reset);
        style.bg = Some(cell.bg).filter(|c| *c != Color::Reset);
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push_str(cell.symbol()),
            _ => spans.push(Span::styled(cell.symbol().to_owned(), style)),
        }
    }
    while let Some(last) = spans.last_mut().filter(|s| s.style.bg.is_none()) {
        let end = last.content.trim_end().len();
        last.content.to_mut().truncate(end);
        if end > 0 {
            break;
        }
        spans.pop();
    }
    Line::from(spans)
}

impl Ink {
    fn color(self) -> Color {
        let p = theme::get();
        match self {
            Self::Muted => p.muted,
            Self::Blue => p.blue,
            Self::Mint => p.mint,
            Self::Gold => p.gold,
            Self::Red => p.red,
        }
    }
}

impl Look {
    fn style(self, link: bool) -> Style {
        let p = theme::get();
        let ink = match self.heading {
            _ if link => p.blue,
            1 => p.mint,
            2 => p.blue,
            3 => p.gold,
            _ if self.code => p.gold,
            _ if self.muted => p.muted,
            _ => self.ink.map_or(p.text, Ink::color),
        };
        let mut style = Style::new().fg(ink);
        for (on, modifier) in [
            (self.bold || self.heading > 0, Modifier::BOLD),
            (self.italic, Modifier::ITALIC),
            (self.strike, Modifier::CROSSED_OUT),
            (
                self.underline || link || self.heading == 1,
                Modifier::UNDERLINED,
            ),
        ] {
            if on {
                style = style.add_modifier(modifier);
            }
        }
        style
    }
}

impl Document {
    /// The rows for a width. They are laid out again when it changes.
    pub fn rows(&self, width: usize) -> Ref<'_, [Row]> {
        if self.rows.borrow().width != width {
            let list = layout::rows(self, width.max(1));
            *self.rows.borrow_mut() = Rows { width, list };
        }
        Ref::map(self.rows.borrow(), |rows| rows.list.as_slice())
    }

    pub fn has_rows(&self, width: usize) -> bool {
        self.rows.borrow().width == width
    }

    /// The line of a heading or a footnote that a link names.
    pub fn anchor(&self, name: &str) -> Option<usize> {
        let mut anchors = self.anchors.iter();
        anchors.find(|(n, _)| n == name).map(|&(_, line)| line)
    }

    /// The first text on or after a row.
    pub fn text_at(&self, rows: &[Row], row: usize) -> usize {
        let mut texts = rows.iter().skip(row).flat_map(|r| &r.parts);
        texts.next().map_or(self.texts.len(), |part| part.text)
    }

    /// The line of the source that a position of a text comes from.
    pub fn source_line(&self, text: usize, byte: usize) -> usize {
        let lines = self.texts.get(text).map_or(&[][..], |t| &t.lines);
        let after = lines.partition_point(|&(start, _)| start <= byte);
        lines.get(after.saturating_sub(1)).map_or(0, |&(_, l)| l)
    }

    pub fn row_of(rows: &[Row], text: usize, byte: usize) -> Option<usize> {
        let holds = |r: &Row| {
            let mut parts = r.parts.iter();
            parts.any(|p| p.text == text && (p.range.contains(&byte) || p.range.start == byte))
        };
        rows.iter().position(holds)
    }

    /// Draw rows from `first` on and return the links in them. `marked` is a
    /// line of the source to stand out. Pictures below the folder `pictures` are
    /// offered to the terminal.
    pub fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        first: usize,
        marked: Option<usize>,
        marks: Marks,
        pictures: Option<&Path>,
    ) -> Vec<Target> {
        self.paint(f.buffer_mut(), area, first, marked, marks, pictures)
    }

    fn paint(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        first: usize,
        marked: Option<usize>,
        marks: Marks,
        pictures: Option<&Path>,
    ) -> Vec<Target> {
        let p = theme::get();
        let rows = self.rows(area.width.into());
        let mut targets = vec![];
        for (line, row) in area.rows().zip(rows.iter().skip(first)) {
            if marked.is_some_and(|m| (row.source.0..=row.source.1).contains(&m)) {
                buffer.set_style(line, Style::new().bg(p.selected));
            } else if row.code {
                let x = (line.x + row.left).min(line.right());
                let block = Rect::new(x, line.y, line.right() - x, 1);
                buffer.set_style(block, Style::new().bg(p.side));
            }
            for (x, text, ink) in &row.fixed {
                if *x < line.width {
                    let room = usize::from(line.width - x);
                    buffer.set_stringn(line.x + x, line.y, text, room, ink.color());
                }
            }
            for part in &row.parts {
                if part.x >= line.width {
                    continue;
                }
                let at = Rect::new(line.x + part.x, line.y, line.width - part.x, 1);
                self.draw_part(buffer, at, part, marks, pictures, &mut targets);
            }
        }
        targets
    }

    fn draw_part(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        part: &layout::Part,
        marks: Marks,
        pictures: Option<&Path>,
        targets: &mut Vec<Target>,
    ) {
        let text = &self.texts[part.text];
        let visible = &self.strings[part.text][part.range.clone()];
        let start = part.range.start;
        let plain = Look::default().style(false);
        let (end, _) = buffer.set_stringn(area.x, area.y, visible, area.width.into(), plain);
        let area = Rect::new(area.x, area.y, end - area.x, 1);
        if let Some((block, line)) = text.code {
            self.code[block].paint(buffer, area, line, start, visible);
        }
        let from = text.runs.partition_point(|run| run.range.end <= start);
        for run in &text.runs[from..] {
            if run.range.start >= part.range.end {
                break;
            }
            let style = run.look.style(run.link.is_some());
            place::paint(buffer, area, start, visible, run.range.clone(), style);
            let Some(link) = run.link.or(run.image) else {
                continue;
            };
            let at = cells(area, start, visible, &run.range);
            match targets.last_mut() {
                // Bold and plain letters of one link are one target.
                Some((r, same)) if *same == link && r.y == at.y && r.right() == at.x => {
                    r.width += at.width;
                }
                _ if at.width > 0 => targets.push((at, link)),
                _ => {}
            }
        }
        place::paint_marks(buffer, area, start, visible, part.text, marks);
        if let Some(root) = pictures {
            for run in &text.runs[from..] {
                let picture = run.image.and_then(|i| self.links[i].picture.as_ref());
                if let Some((_, url)) = picture.filter(|(path, _)| path.starts_with(root)) {
                    link_cells(buffer, cells(area, start, visible, &run.range), url);
                }
            }
        }
    }
}

/// The cells of a byte range of a line of which `visible` starts at `byte`.
fn cells(area: Rect, byte: usize, visible: &str, range: &Range<usize>) -> Rect {
    let (mut x, mut from, mut to) = (area.x, None, area.x);
    for (at, g) in visible.grapheme_indices(true) {
        let at = byte + at;
        if at >= range.end || x >= area.right() {
            break;
        }
        if at + g.len() > range.start {
            from.get_or_insert(x);
            to = x + g.cell_width();
        }
        x += g.cell_width();
    }
    let from = from.unwrap_or(to);
    Rect::new(from, area.y, to.min(area.right()).saturating_sub(from), 1)
}

fn link_cells(buffer: &mut Buffer, area: Rect, url: &str) {
    let mut x = area.x;
    while x < area.right() {
        let cell = &mut buffer[(x, area.y)];
        let symbol = cell.symbol().to_owned();
        let width = symbol.as_str().cell_width().max(1);
        live::image_cell(cell, &symbol, width, url);
        x += width;
    }
}
