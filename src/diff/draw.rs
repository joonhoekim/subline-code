//! Draw the visible rows of a diff.
use super::{
    Document, Reach, View, about,
    rows::{Row, Rows, Spot},
    view::{SMALL, STEP},
};
use crate::{
    Action,
    app::ReviewAction,
    changes::{
        load::{MISSING, Scope},
        patch::{Change, File, Line as Text, Status},
        words,
    },
    files::{TextView, breaks},
    notes::{Book, Note, Side},
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, row, tint},
};
use ratatui::{
    Frame,
    buffer::{Buffer, CellWidth},
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::Line,
};
use std::{ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Two columns of code need this much room.
pub const SPLIT_WIDTH: u16 = 90;

/// The layout of the last frame. Scrolling measures rows with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    width: u16,
    height: u16,
    split: bool,
    wrap: bool,
    pinned: bool,
}

/// The cells of one side: the numbers, the mark and the text.
#[derive(Clone, Copy)]
struct Column {
    /// Whether it has a place for each number.
    old: bool,
    new: bool,
    digits: usize,
    marks: usize,
}

impl Column {
    fn new(m: Metrics, document: &Document, side: Option<Side>, marks: usize) -> Self {
        // A narrow pane shows the number a line has, in one place.
        let both = side.is_none() && m.width >= 60;
        Self {
            old: both || side == Some(Side::Old),
            new: both || side != Some(Side::Old),
            digits: document.digits,
            marks,
        }
    }

    fn gutter(self) -> usize {
        let numbers = usize::from(self.old) + usize::from(self.new);
        numbers * (self.digits + 1) + self.marks + 1
    }
}

impl Metrics {
    /// The rows below the name of the file that stays on top.
    pub fn text_height(self) -> usize {
        usize::from(self.height)
            .saturating_sub(usize::from(self.pinned))
            .max(1)
    }

    fn halves(self) -> [u16; 2] {
        let old = (self.width - 1) / 2;
        [old, self.width - 1 - old]
    }

    pub fn height(self, document: &Document, book: &Book, row: Row) -> usize {
        let lines = |text: &str, width: usize| {
            let mut count = 1;
            breaks(text, width, |_| count += 1);
            count
        };
        match row {
            Row::Spot(Spot::Note(_, id)) => book.note(id).map_or(1, |note| {
                1 + note_text(note)
                    .map(|line| lines(&line, note_width(self.width)))
                    .sum::<usize>()
            }),
            _ if !self.wrap => 1,
            Row::Spot(Spot::Line(f, l)) => {
                let line = &document.files()[f].lines[l];
                let column = Column::new(self, document, None, marks(line));
                lines(&line.text, room(self.width, column))
            }
            Row::Pair(f, old, new) => [(old, Side::Old, 0), (new, Side::New, 1)]
                .into_iter()
                .filter_map(|(line, side, half)| {
                    let line = &document.files()[f].lines[line?];
                    let column = Column::new(self, document, Some(side), 1);
                    Some(lines(&line.text, room(self.halves()[half], column)))
                })
                .max()
                .unwrap_or(1),
            Row::Spot(_) => 1,
        }
    }
}

fn marks(line: &Text) -> usize {
    line.marks.as_ref().map_or(1, |m| m.len())
}

fn room(width: u16, column: Column) -> usize {
    usize::from(width).saturating_sub(column.gutter()).max(1)
}

fn note_width(width: u16) -> usize {
    usize::from(width).saturating_sub(4).max(1)
}

/// The lines of a note as drawn. A resolved one is only a heading.
fn note_text(note: &Note) -> impl Iterator<Item = String> {
    let text = if note.resolved { "" } else { &note.text };
    text.lines().map(plain)
}

/// Typed text without tabs and controls.
pub fn plain(line: &str) -> String {
    clean(&line.replace('\t', "    "))
}

/// The tab this frame draws into.
pub struct Pane<'a> {
    pub tab: usize,
    pub scope: Option<&'a Scope>,
    pub text: TextView,
    pub book: &'a Arc<Book>,
    pub focus: bool,
}

struct Painter<'a> {
    pane: Pane<'a>,
    document: &'a Document,
    metrics: Metrics,
    selected: Option<(usize, Vec<usize>, Side)>,
    cursor: usize,
}

impl View {
    /// The widest text that does not fit, in cells.
    pub fn max_left(&self) -> usize {
        let (m, Some(document)) = (self.metrics.get(), self.document()) else {
            return 0;
        };
        if m.wrap || m.width == 0 {
            return 0;
        }
        let side = m.split.then_some(Side::New);
        let width = if m.split { m.halves()[0] } else { m.width };
        let room = room(width, Column::new(m, document, side, 1));
        document.widest.saturating_sub(room)
    }

    pub fn is_split(&self) -> bool {
        self.metrics.get().split
    }

    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, area: Rect, pane: Pane) {
        let p = theme::get();
        let mut area = area;
        if let Some(error) = self.error() {
            let ink = if error == MISSING { p.muted } else { p.red };
            row(f, area, 0, format!("  {}", clean(error)).fg(ink));
            area = Rect::new(
                area.x,
                area.y + 1,
                area.width,
                area.height.saturating_sub(1),
            );
        }
        let Some(document) = self.document().filter(|_| !area.is_empty()) else {
            return;
        };
        if document.files().is_empty() {
            if self.error().is_none() {
                row(f, area, 0, "  No changes here now".fg(p.muted));
            }
            return;
        }
        let split = pane.text.split && area.width >= SPLIT_WIDTH;
        let metrics = Metrics {
            width: area.width,
            height: area.height,
            split,
            wrap: pane.text.wrap,
            pinned: !self.single() && area.height > 3,
        };
        self.metrics.set(metrics);
        let rows = self.rows(split, pane.book);
        let (first, skip) = self.first(&rows);
        let painter = Painter {
            selected: self.selection(),
            cursor: rows.find(self.cursor()),
            document,
            metrics,
            pane,
        };
        // The header of a file whose own row has scrolled away.
        let header = |row: &Row| matches!(row, Row::Spot(Spot::File(_)));
        if metrics.pinned
            && !rows.list.get(first).is_some_and(header)
            && let Some(file) = self.top_file(&rows)
        {
            let line = Rect { height: 1, ..area };
            painter.file(f, layout, self, line, file, rows.file(file).start);
            area = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        }
        let mut y = i32::from(area.y) - skip as i32;
        for index in first..rows.list.len() {
            if y >= i32::from(area.bottom()) {
                break;
            }
            let height = self.height(rows.list[index]);
            painter.row(f, layout, self, &rows, index, y, height, area);
            y += height as i32;
        }
    }
}

impl Painter<'_> {
    #[allow(clippy::too_many_arguments)] // The row and where it falls.
    fn row(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        view: &View,
        rows: &Rows,
        index: usize,
        y: i32,
        height: usize,
        area: Rect,
    ) {
        let p = theme::get();
        let top = y.max(i32::from(area.y));
        let bottom = (y + height as i32).min(i32::from(area.bottom()));
        let hidden = (top - y) as usize;
        let place = Rect::new(area.x, top as u16, area.width, (bottom - top) as u16);
        let tab = self.pane.tab;
        let point = |side| Action::Review(ReviewAction::Point(tab, index, side));
        let at_cursor = self.pane.focus && self.cursor == index;
        match rows.list[index] {
            Row::Spot(Spot::File(file)) => self.file(f, layout, view, place, file, index),
            Row::Spot(Spot::About(file)) => {
                layout.add(place, point(Side::New));
                let text = about(&self.document.files()[file]).unwrap_or_default();
                let text = tree::fit(&text, place.width.saturating_sub(2));
                row(f, place, 0, format!("  {text}").fg(p.muted));
            }
            Row::Spot(Spot::Below(file)) => {
                let data = &self.document.files()[file];
                layout.add(place, point(Side::New));
                let place = self.gap(f, layout, place, file, data.hunks.len(), at_cursor);
                let text = match data.below() {
                    Some(1) => "1 more line".into(),
                    Some(n) => format!("{n} more lines"),
                    None => "Below".into(),
                };
                row(
                    f,
                    place,
                    0,
                    Line::from(vec!["┄┄ ".fg(p.rule), text.fg(p.muted)]),
                );
            }
            Row::Spot(Spot::Hunk(file, hunk)) => {
                layout.add(place, point(Side::New));
                let place = self.gap(f, layout, place, file, hunk, at_cursor);
                let hunk = &self.document.files()[file].hunks[hunk];
                let range = |(from, count): (u32, u32)| match count {
                    0 | 1 => from.to_string(),
                    n => format!("{from}–{}", from + n - 1),
                };
                let numbers = match (hunk.old.1, hunk.new.1) {
                    (0, _) => format!("New lines {}", range(hunk.new)),
                    (_, 0) => format!("Removed lines {}", range(hunk.old)),
                    _ => format!("Lines {} → {}", range(hunk.old), range(hunk.new)),
                };
                row(
                    f,
                    place,
                    0,
                    Line::from(vec![
                        "┄┄ ".fg(p.rule),
                        numbers.fg(p.blue),
                        format!("  {}", hunk.heading).fg(p.muted),
                    ]),
                );
            }
            Row::Spot(Spot::Line(file, line)) => {
                layout.add(place, point(Side::New));
                let text = &self.document.files()[file].lines[line];
                let column = Column::new(self.metrics, self.document, None, marks(text));
                self.line(f, place, hidden, file, line, column, at_cursor);
            }
            Row::Pair(file, old, new) => {
                let [left, _] = self.metrics.halves();
                let halves = [
                    (cut(place, 0, left), old, Side::Old),
                    (cut(place, left + 1, place.width), new, Side::New),
                ];
                for r in cut(place, left, 1).rows() {
                    row(f, r, 0, "│".fg(p.rule));
                }
                for (half, line, side) in halves {
                    layout.add(half, point(side));
                    let column = Column::new(self.metrics, self.document, Some(side), 1);
                    match line {
                        Some(line) => {
                            let here = at_cursor
                                && (view.side() == side || old.is_none() || new.is_none());
                            self.line(f, half, hidden, file, line, column, here);
                        }
                        None => f.buffer_mut().set_style(half, Style::new().bg(p.side)),
                    }
                }
            }
            Row::Spot(Spot::Note(_, id)) => {
                if let Some(note) = self.pane.book.note(id) {
                    layout.add(place, point(Side::New));
                    // Without its code above it the note says where that is.
                    let mut above = rows.list[..index].iter().rev();
                    let code = above.find(|r| !matches!(r, Row::Spot(Spot::Note(..))));
                    let placed = code.is_some_and(|r| r.line(Side::New).is_some());
                    self.note(f, layout, place, hidden, note, placed, at_cursor);
                }
            }
            Row::Spot(Spot::End) => {
                let text = "  … The rest of this diff is too large to show";
                row(f, place, 0, text.fg(p.gold));
            }
        }
        // The control for what the keyboard and the pointer select.
        if at_cursor && self.selected.is_some() && hidden == 0 && place.width >= 24 {
            let button = cut(Rect { height: 1, ..place }, place.width - 8, 8);
            let add = Action::Review(ReviewAction::Note(tab));
            f.buffer_mut()
                .set_style(button, Style::new().bg(p.selected));
            f.render_widget(ratatui::widgets::Clear, button);
            layout.button(f, button, "+ Note", true, add);
        }
    }

    /// The controls for unchanged lines that are left out above a hunk, or
    /// below the last one. Returns the room beside them.
    fn gap(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        area: Rect,
        file: usize,
        hunk: usize,
        at_cursor: bool,
    ) -> Rect {
        if at_cursor {
            let bg = Style::new().bg(theme::get().selected);
            f.buffer_mut().set_style(area, bg);
        }
        let data = &self.document.files()[file];
        let last = hunk == data.hunks.len();
        let size = if last {
            data.below()
        } else {
            Some(data.above(hunk))
        };
        let mut buttons = vec![];
        match size {
            Some(0) => {}
            Some(n) if n <= SMALL => buttons.push((format!("+{n} lines"), Reach::All)),
            size => {
                buttons.push((
                    size.map_or("All".into(), |n| format!("All {n}")),
                    Reach::All,
                ));
                if hunk > 0 {
                    buttons.push((format!("↓ {STEP}"), Reach::Down));
                }
                if !last {
                    buttons.push((format!("↑ {STEP}"), Reach::Up));
                }
            }
        }
        let mut end = area.width;
        for (label, reach) in buttons {
            let width = label.width() as u16 + 2;
            if end >= width + 18 {
                end -= width;
                let action = ReviewAction::Unfold(self.pane.tab, file, hunk, reach);
                let action = Action::Review(action);
                layout.button(f, cut(area, end, width), &label, false, action);
            }
        }
        cut(area, 0, end)
    }

    fn file(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        view: &View,
        area: Rect,
        file: usize,
        index: usize,
    ) {
        let p = theme::get();
        let tab = self.pane.tab;
        let data = &self.document.files()[file];
        let focused = self.pane.focus && self.cursor == index;
        let bg = if focused { p.selected } else { p.side };
        f.buffer_mut().set_style(area, Style::new().bg(bg));
        let line = Rect { height: 1, ..area };
        layout.add(line, Action::Review(ReviewAction::Fold(tab, file)));
        let mut end = line.width;
        if let Some(scope) = self.pane.scope {
            let mark = self.pane.book.viewed(scope, &data.path);
            let viewed = mark == Some(data.hash);
            let label = match (line.width >= 50, viewed, mark.is_some()) {
                (true, true, _) => "✓ Viewed",
                (true, _, true) => "Changed",
                (true, ..) => "  Viewed",
                (_, true, _) => "✓",
                (_, _, true) => "!",
                _ => "○",
            };
            let width = label.width() as u16 + 2;
            end -= width.min(end);
            let action = Action::Review(ReviewAction::Viewed(tab, file));
            layout.button(f, cut(line, end, width), label, viewed, action);
        }
        let mut right = vec![];
        let notes = view.note_count(file);
        if notes > 0 {
            right.push(format!("● {notes}  ").fg(p.gold));
        }
        if data.added > 0 {
            right.push(format!("+{} ", data.added).fg(p.mint));
        }
        if data.removed > 0 {
            right.push(format!("−{} ", data.removed).fg(p.red));
        }
        let counts = Line::from(right);
        let width = counts.width() as u16;
        if end > width + 12 {
            end -= width;
            row(f, cut(line, end, width), 0, counts);
        }
        let (letter, ink) = letter(data.status);
        let fold = if view.folded(&data.path) {
            "▸"
        } else {
            "▾"
        };
        let name = clean(&data.path.to_string_lossy());
        let name = tree::fit(&name, end.saturating_sub(6));
        let ink_name = if focused { p.mint } else { p.text };
        row(
            f,
            cut(line, 0, end),
            0,
            Line::from(vec![
                format!("{fold} ").fg(p.blue),
                format!("{letter} ").fg(ink).bold(),
                name.fg(ink_name).bold(),
            ]),
        );
    }

    #[allow(clippy::too_many_arguments)] // A line and the cells for it.
    fn line(
        &self,
        f: &mut Frame,
        area: Rect,
        hidden: usize,
        file: usize,
        index: usize,
        column: Column,
        at_cursor: bool,
    ) {
        let p = theme::get();
        let data = &self.document.files()[file];
        let line = &data.lines[index];
        let ink = match line.change {
            Change::Added => p.mint,
            Change::Removed => p.red,
            Change::Context => p.text,
        };
        let shade = |strength| match line.change {
            Change::Context => None,
            _ => tint(p.base, ink, strength),
        };
        let selected = self.pane.focus
            && self
                .selected
                .as_ref()
                .is_some_and(|(f, lines, _)| *f == file && lines.contains(&index));
        let bg = if selected {
            Some(p.selected)
        } else {
            shade(12)
        };
        let buffer = f.buffer_mut();
        if let Some(bg) = bg {
            buffer.set_style(area, Style::new().bg(bg));
        }
        let gutter = column.gutter() as u16;
        let width = room(area.width, column);
        let mut starts = vec![0];
        if self.metrics.wrap {
            breaks(&line.text, width, |byte| starts.push(byte));
        }
        let changes = self.changes(data, line);
        for (n, r) in area.rows().enumerate() {
            let part = hidden + n;
            let Some(&start) = starts.get(part) else {
                break;
            };
            let number = if at_cursor { p.mint } else { p.muted };
            let gutter_text = if part == 0 {
                numbers(line, column)
            } else {
                let width = usize::from(gutter).saturating_sub(column.marks + 1);
                format!("{:>width$}", "↳ ")
            };
            buffer.set_stringn(r.x, r.y, &gutter_text, r.width.into(), number);
            if part == 0 {
                let marks = line.marks.as_deref().unwrap_or(match line.change {
                    Change::Context => " ",
                    Change::Removed => "-",
                    Change::Added => "+",
                });
                let x = (r.x + gutter).saturating_sub(column.marks as u16 + 1);
                let marks = if at_cursor && marks.trim().is_empty() {
                    "›"
                } else {
                    marks
                };
                buffer.set_stringn(x, r.y, marks, column.marks, Style::new().fg(ink).bold());
            }
            let (byte, gap, end) = if self.metrics.wrap {
                let end = starts.get(part + 1).copied().unwrap_or(line.text.len());
                (start, 0, end)
            } else {
                let (byte, gap) = clip(&line.text, self.pane.text.left);
                (byte, gap, line.text.len())
            };
            let x = r.x + (gutter + gap).min(r.width);
            let visible = &line.text[byte..end];
            let plain = if shade(12).is_some() { p.text } else { ink };
            let (stop, _) = buffer.set_stringn(x, r.y, visible, (r.right() - x).into(), plain);
            let drawn = Rect::new(x, r.y, stop - x, 1);
            let colours = &self.document.colours[file];
            if let Some(Some((part, line))) = colours.at.get(index)
                && (line_is_shaded(line_change(data, index), shade(12)))
            {
                colours.parts[*part as usize].paint(buffer, drawn, *line as usize, byte, visible);
            }
            mark(buffer, drawn, byte, visible, &changes, |cell| {
                match shade(34) {
                    Some(shade) => {
                        cell.set_bg(shade);
                    }
                    None => cell.modifier.insert(Modifier::UNDERLINED),
                }
            });
            if !line.newline && end == line.text.len() && stop + 1 < r.right() {
                let room = usize::from(r.right() - stop - 1);
                buffer.set_stringn(stop + 1, r.y, "no newline at end", room, p.gold);
            }
        }
    }

    /// The words that differ from the line on the other side.
    fn changes(&self, file: &File, line: &Text) -> Vec<Range<usize>> {
        let Some(other) = line.pair.map(|i| &file.lines[i as usize]) else {
            return vec![];
        };
        match line.change {
            Change::Removed => words::changed(&line.text, &other.text).0,
            _ => words::changed(&other.text, &line.text).1,
        }
    }

    #[allow(clippy::too_many_arguments)] // The note and the cells for it.
    fn note(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        area: Rect,
        hidden: usize,
        note: &Note,
        placed: bool,
        focused: bool,
    ) {
        let p = theme::get();
        let bg = if focused { p.selected } else { p.side };
        f.buffer_mut().set_style(area, Style::new().bg(bg));
        let ink = if note.resolved { p.muted } else { p.gold };
        let width = note_width(area.width);
        let mut lines = vec![];
        for line in note_text(note) {
            let mut starts = vec![0];
            breaks(&line, width, |byte| starts.push(byte));
            for (i, &start) in starts.iter().enumerate() {
                let end = starts.get(i + 1).copied().unwrap_or(line.len());
                lines.push(line[start..end].to_owned());
            }
        }
        for (n, r) in area.rows().enumerate() {
            row(f, r, 0, "▌".fg(ink));
            let part = hidden + n;
            if part > 0 {
                let text = lines.get(part - 1).cloned().unwrap_or_default();
                row(f, cut(r, 2, r.width), 0, text.fg(p.text));
                continue;
            }
            let mut end = r.width;
            let resolve = if note.resolved { "Reopen" } else { "Resolve" };
            let mut buttons = vec![("Delete", ReviewAction::Delete(note.id))];
            buttons.push((resolve, ReviewAction::Resolve(note.id)));
            buttons.push(("Edit", ReviewAction::Edit(note.id)));
            for (label, action) in buttons {
                let width = label.len() as u16 + 2;
                if end >= width + 14 {
                    end -= width;
                    layout.button(f, cut(r, end, width), label, false, Action::Review(action));
                }
            }
            let mut title = format!("● Note · {}", note.state());
            if note.outdated {
                title.push_str(&format!(" · was line {}", note.lines()));
            } else if !placed {
                title.push_str(&format!(" · line {}", note.lines()));
            }
            let title = tree::fit(&title, end.saturating_sub(3));
            row(f, cut(r, 2, end.saturating_sub(2)), 0, title.fg(ink));
        }
    }
}

fn line_change(file: &File, index: usize) -> Change {
    file.lines[index].change
}

/// Without shades the colour of the text shows the change, so the language
/// keeps to unchanged lines.
fn line_is_shaded(change: Change, shade: Option<Color>) -> bool {
    change == Change::Context || shade.is_some()
}

pub fn letter(status: Status) -> (&'static str, Color) {
    let p = theme::get();
    match status {
        Status::Added => ("A", p.mint),
        Status::Deleted => ("D", p.red),
        Status::Modified => ("M", p.gold),
        Status::Renamed => ("R", p.blue),
        Status::Copied => ("C", p.blue),
        Status::Conflicted => ("U", p.red),
    }
}

fn numbers(line: &Text, column: Column) -> String {
    let digits = column.digits;
    let number = |n: Option<u32>| match n {
        Some(n) => format!("{n:>digits$} "),
        None => " ".repeat(digits + 1),
    };
    match (column.old, column.new) {
        (true, true) => number(line.old) + &number(line.new),
        (true, false) => number(line.old),
        _ => number(line.new.or(line.old)),
    }
}

/// The first byte at a horizontal offset, and the cells left empty by a wide
/// character that crosses it.
fn clip(text: &str, left: usize) -> (usize, u16) {
    let mut column = 0;
    for (byte, glyph) in text.grapheme_indices(true) {
        if column >= left {
            return (byte, (column - left) as u16);
        }
        column += usize::from(glyph.cell_width());
    }
    (text.len(), 0)
}

fn mark(
    buffer: &mut Buffer,
    area: Rect,
    start: usize,
    text: &str,
    ranges: &[Range<usize>],
    mut paint: impl FnMut(&mut ratatui::buffer::Cell),
) {
    let mut x = area.x;
    for (offset, glyph) in text.grapheme_indices(true) {
        let width = glyph.cell_width();
        if x + width > area.right() {
            break;
        }
        if ranges.iter().any(|r| r.contains(&(start + offset))) {
            for x in x..x + width {
                paint(&mut buffer[(x, area.y)]);
            }
        }
        x += width;
    }
}
