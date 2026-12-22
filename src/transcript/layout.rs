//! Rows of styled text at a given width.
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub type Piece = (String, Style);

/// Text of a record without what could act on the terminal.
pub fn plain(text: &str) -> String {
    let mut all = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\t' => all.push_str("    "),
            c if c.is_control() || crate::sessions::reorders(c) => {}
            c => all.push(c),
        }
    }
    all
}

/// Break at spaces, and inside a word only when it is wider than a row.
pub fn wrap(pieces: Vec<Piece>, width: u16, first: &str, next: &str) -> Vec<Line<'static>> {
    let width = usize::from(width.max(4));
    // A deep indentation must leave room for the text.
    let lead = |s: &str| -> String { s.chars().take(width / 2).collect() };
    let mut rows = vec![];
    let mut row = vec![Span::raw(lead(first))];
    let mut used = lead(first).width();
    let start = |rows: &mut Vec<_>, row: &mut Vec<Span<'static>>| {
        rows.push(Line::from(std::mem::replace(
            row,
            vec![Span::raw(lead(next))],
        )));
        lead(next).width()
    };
    let mut fresh = true;
    for (text, style) in pieces {
        for word in text.split_word_bounds() {
            let size = word.width();
            if used + size > width && !fresh {
                used = start(&mut rows, &mut row);
                fresh = true;
                if word.trim().is_empty() {
                    continue;
                }
            }
            if used + size <= width {
                push(&mut row, word, style);
                used += size;
            } else {
                for g in word.graphemes(true) {
                    if used + g.width() > width {
                        used = start(&mut rows, &mut row);
                    }
                    push(&mut row, g, style);
                    used += g.width();
                }
            }
            fresh = false;
        }
    }
    rows.push(Line::from(row));
    for row in &mut rows {
        if let Some(last) = row.spans.last_mut() {
            let end = last.content.trim_end().len();
            last.content.to_mut().truncate(end);
        }
    }
    rows
}

fn push(row: &mut Vec<Span<'static>>, text: &str, style: Style) {
    match row.last_mut() {
        Some(last) if last.style == style => last.content.to_mut().push_str(text),
        _ => row.push(Span::styled(text.to_owned(), style)),
    }
}
