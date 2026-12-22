//! Rows of a document for one width.
use super::{Block, Document, Ink, Kind, Pieces};
use crate::files::text::breaks;
use pulldown_cmark::Alignment;
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

/// Longer lines of prose are hard to follow.
const PROSE: usize = 100;
/// What stays for the text however deep a list goes.
const LEAST: usize = 8;
/// A narrower column breaks most words. The table becomes a list of records.
const COLUMN: usize = 6;
const GAP: usize = 3;

#[derive(Debug, Default)]
pub struct Row {
    /// Text of the document, by column.
    pub parts: Vec<Part>,
    /// Bars, bullets and borders.
    pub(super) fixed: Vec<(u16, String, Ink)>,
    /// First and last line of the source it shows.
    pub source: (usize, usize),
    /// Grows from row to row: a line of the source and a count within it.
    pub key: (usize, usize),
    pub code: bool,
    /// Where the block begins after its bars and bullets.
    pub left: u16,
}

#[derive(Debug)]
pub struct Part {
    pub x: u16,
    pub text: usize,
    pub range: Range<usize>,
}

pub(super) fn rows(doc: &Document, width: usize) -> Vec<Row> {
    let mut rows: Vec<Row> = vec![];
    for block in &doc.blocks {
        let from = rows.len();
        let mut b = Builder::new(doc, block, width, &mut rows);
        match &block.kind {
            Kind::Space => {
                b.push(block.source);
            }
            Kind::Rule => {
                let rule = "─".repeat(b.room.min(PROSE));
                let left = b.left;
                b.push(block.source).fixed.push((left, rule, Ink::Muted));
            }
            Kind::Text(text) => b.text(*text, 0, PROSE),
            Kind::Code(lines, name) => {
                if !name.is_empty() {
                    let left = b.left + 1;
                    let row = b.push((block.source.0, block.source.0));
                    row.code = true;
                    row.fixed.push((left, name.clone(), Ink::Muted));
                }
                for line in lines.clone() {
                    let from = b.rows.len();
                    b.text(line, 1, usize::MAX);
                    b.rows[from..].iter_mut().for_each(|row| row.code = true);
                }
            }
            Kind::Table { columns, rows } => b.table(columns, rows),
        }
        // Lines without text of their own, such as the end of a block of code,
        // belong to the rows beside them.
        if rows.len() > from {
            rows[from].source.0 = rows[from].source.0.min(block.source.0);
            let last = rows.last_mut().expect("the block has rows");
            last.source.1 = last.source.1.max(block.source.1);
        }
    }
    for i in 1..rows.len() {
        let before = rows[i - 1].key;
        if rows[i].key <= before {
            rows[i].key = (before.0, before.1 + 1);
        }
    }
    rows
}

struct Builder<'a> {
    doc: &'a Document,
    block: &'a Block,
    rows: &'a mut Vec<Row>,
    fresh: bool,
    left: u16,
    /// Columns cut from the left of bars that leave no room.
    cut: usize,
    room: usize,
}

fn size(pieces: &Pieces) -> usize {
    pieces.iter().map(|(text, _)| text.width()).sum()
}

impl<'a> Builder<'a> {
    fn new(doc: &'a Document, block: &'a Block, width: usize, rows: &'a mut Vec<Row>) -> Self {
        let wanted = size(&block.first).max(size(&block.rest));
        let left = wanted.min(width.saturating_sub(LEAST));
        Self {
            doc,
            block,
            rows,
            fresh: true,
            left: left as u16,
            cut: wanted - left,
            room: (width - left).max(1),
        }
    }

    fn push(&mut self, source: (usize, usize)) -> &mut Row {
        let pieces = if self.fresh {
            &self.block.first
        } else {
            &self.block.rest
        };
        self.fresh = false;
        let mut row = Row {
            source,
            key: (source.0, 0),
            left: self.left,
            ..Default::default()
        };
        let mut x = 0;
        for (text, ink) in pieces {
            // The innermost mark says most, so the outer ones go first.
            if x >= self.cut {
                row.fixed.push(((x - self.cut) as u16, text.clone(), *ink));
            }
            x += text.width();
        }
        self.rows.push(row);
        self.rows.last_mut().expect("just added")
    }

    fn wrap(&self, text: usize, width: usize) -> Vec<Range<usize>> {
        let string = &self.doc.strings[text];
        let mut starts = vec![0];
        breaks(string, width.max(1), |byte| starts.push(byte));
        let ends = starts.iter().skip(1).copied().chain([string.len()]);
        starts.iter().zip(ends).map(|(&a, b)| a..b).collect()
    }

    fn lines(&self, text: usize, range: &Range<usize>) -> ((usize, usize), usize) {
        let lines = &self.doc.texts[text].lines;
        let at = |byte: usize| {
            let i = lines.partition_point(|&(start, _)| start <= byte);
            lines.get(i.saturating_sub(1)).copied()
        };
        let (start, first) = at(range.start).unwrap_or((0, self.block.source.0));
        let last = at(range.end.saturating_sub(1).max(range.start));
        let last = last.map_or(first, |(_, line)| line);
        ((first, last.max(first)), range.start - start)
    }

    fn text(&mut self, text: usize, indent: u16, most: usize) {
        let width = self.room.saturating_sub(indent.into()).min(most);
        for range in self.wrap(text, width) {
            let (source, offset) = self.lines(text, &range);
            let x = self.left + indent;
            let row = self.push(source);
            row.key.1 = offset;
            row.parts.push(Part { x, text, range });
        }
    }

    fn table(&mut self, columns: &[Alignment], rows: &[Vec<usize>]) {
        let count = columns.len().max(1);
        let natural: Vec<usize> = (0..count)
            .map(|c| {
                let cells = rows.iter().filter_map(|row| row.get(c));
                let widths = cells.map(|&t| self.doc.strings[t].width());
                widths.max().unwrap_or(0).max(1)
            })
            .collect();
        let gaps = GAP * (count - 1);
        let total: usize = natural.iter().sum();
        let room = self.room.saturating_sub(gaps);
        if total > room && room < COLUMN * count {
            return self.records(rows);
        }
        let widths = fit(&natural, room);
        for (n, row) in rows.iter().enumerate() {
            let cells: Vec<_> = (row.iter().zip(&widths))
                .map(|(&text, &width)| self.wrap(text, width))
                .collect();
            let line = row.first().map(|&t| self.lines(t, &(0..0)).0.0);
            let line = line.unwrap_or(self.block.source.0);
            let height = cells.iter().map(Vec::len).max().unwrap_or(1);
            for i in 0..height {
                let left = usize::from(self.left);
                let strings = &self.doc.strings;
                let drawn = self.push((line, line));
                let mut x = left;
                for (c, &width) in widths.iter().enumerate() {
                    if c > 0 {
                        drawn.fixed.push((x as u16 + 1, "│".into(), Ink::Muted));
                        x += GAP;
                    }
                    if let Some(range) = cells.get(c).and_then(|ranges| ranges.get(i)) {
                        let text = row[c];
                        let used = strings[text][range.clone()].trim_end().width();
                        let free = width.saturating_sub(used);
                        let shift = match columns.get(c) {
                            Some(Alignment::Right) => free,
                            Some(Alignment::Center) => free / 2,
                            _ => 0,
                        };
                        drawn.parts.push(Part {
                            x: (x + shift) as u16,
                            text,
                            range: range.clone(),
                        });
                    }
                    x += width;
                }
            }
            if n == 0 {
                let rule: Vec<_> = widths.iter().map(|w| "─".repeat(*w)).collect();
                let left = self.left;
                let row = self.push((line + 1, line + 1));
                row.fixed.push((left, rule.join("─┼─"), Ink::Muted));
            }
        }
    }

    /// Each row as its cells below one another, named by the head.
    fn records(&mut self, rows: &[Vec<usize>]) {
        let Some((head, body)) = rows.split_first() else {
            return;
        };
        if body.is_empty() {
            for &name in head {
                self.text(name, 0, PROSE);
            }
        }
        for row in body {
            let line = row.first().map(|&t| self.lines(t, &(0..0)).0.0);
            let line = line.unwrap_or(self.block.source.0);
            let from = self.rows.len();
            for (&name, &cell) in head.iter().zip(row) {
                if self.doc.strings[cell].is_empty() {
                    continue;
                }
                self.text(name, 0, PROSE);
                self.text(cell, 2, PROSE);
            }
            let rule = "─".repeat(self.room.min(PROSE));
            let left = self.left;
            self.push((line, line)).fixed.push((left, rule, Ink::Muted));
            // The names come from the head, but these rows show this line.
            for row in &mut self.rows[from..] {
                row.source = (line, line);
                row.key = (line, 0);
            }
        }
    }
}

/// Narrow columns keep their width and the others share what is left.
fn fit(natural: &[usize], room: usize) -> Vec<usize> {
    let mut widths = natural.to_vec();
    if natural.iter().sum::<usize>() <= room {
        return widths;
    }
    let mut order: Vec<_> = (0..natural.len()).collect();
    order.sort_by_key(|&c| natural[c]);
    let mut left = room;
    for (n, &c) in order.iter().enumerate() {
        let share = left / (natural.len() - n);
        widths[c] = natural[c].min(share).max(1);
        left = left.saturating_sub(widths[c]);
    }
    widths
}
