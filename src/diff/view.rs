//! Where the reader of one diff is: the top of the pane, the line cursor and
//! what is folded.
use super::{
    Document,
    draw::Metrics,
    rows::{Placed, Row, Rows, Spot},
};
use crate::{
    changes::{
        follow,
        load::MISSING,
        patch::{
            Change, File, Line,
            shape::{Shape, Unfolded},
        },
    },
    notes::{Book, Place, Side},
};
use std::{
    cell::{Cell, Ref, RefCell},
    collections::{BTreeMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Lines that one step unfolds.
pub const STEP: u32 = 20;
/// A gap of this size opens as a whole.
pub const SMALL: u32 = 30;

/// Which of the unchanged lines above a hunk to show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// The lines next to this hunk.
    Up,
    /// The lines next to the hunk before.
    Down,
    All,
}

/// What the rows were built from.
#[derive(Default)]
struct Built {
    split: bool,
    valid: bool,
    book: Option<Arc<Book>>,
    placed: Placed,
    rows: Rows,
}

pub struct View {
    single: bool,
    document: Option<Document>,
    error: Option<String>,
    folded: HashSet<PathBuf>,
    unfolded: BTreeMap<PathBuf, Unfolded>,
    /// Folded because they are marked as viewed.
    viewed: HashSet<PathBuf>,
    /// The place in the first visible row and the rows of it above the pane.
    top: Cell<(Spot, usize)>,
    cursor: Cell<Spot>,
    /// The other end of a selection.
    anchor: Cell<Option<Spot>>,
    /// Which text of a row side by side the cursor is on.
    side: Cell<Side>,
    /// A saved row to start from. It counts once, when the rows are there.
    first: Cell<Option<usize>>,
    built: RefCell<Built>,
    pub(super) metrics: Cell<Metrics>,
}

impl View {
    pub fn new(single: bool, top: usize) -> Self {
        Self {
            single,
            document: None,
            error: None,
            folded: HashSet::new(),
            unfolded: BTreeMap::new(),
            viewed: HashSet::new(),
            top: Cell::new((Spot::File(0), 0)),
            cursor: Cell::new(Spot::File(0)),
            anchor: Cell::new(None),
            side: Cell::new(Side::New),
            first: Cell::new(Some(top)),
            built: Default::default(),
            metrics: Default::default(),
        }
    }

    pub fn single(&self) -> bool {
        self.single
    }

    pub fn document(&self) -> Option<&Document> {
        self.document.as_ref()
    }

    pub fn error(&self) -> Option<&String> {
        self.error.as_ref()
    }

    /// How the text should be read, also when it is not there yet.
    pub fn shape(&self, hide_space: bool) -> Shape {
        Shape {
            hide_space,
            unfolded: self.unfolded.clone(),
        }
    }

    /// Ask for unchanged lines above a hunk, or below the last one with the
    /// number that follows it. The next read brings them.
    pub fn unfold(&mut self, file: usize, hunk: usize, reach: Reach) {
        let Some(f) = self.document.as_ref().and_then(|d| d.files().get(file)) else {
            return;
        };
        let from = end_before(f, hunk);
        let to = f.hunks.get(hunk).map_or(u32::MAX, |h| h.span().start);
        let range = match reach {
            _ if to.saturating_sub(from) <= SMALL => from..to,
            Reach::All => from..to,
            Reach::Up => to.saturating_sub(STEP)..to,
            Reach::Down => from..from.saturating_add(STEP),
        };
        let shown = self.unfolded.entry(f.path.clone());
        match shown.or_insert(Unfolded::Lines(vec![])) {
            Unfolded::All => {}
            Unfolded::Lines(ranges) => ranges.push(range),
        }
    }

    /// Show a whole file, or only its changes again.
    pub fn toggle_whole(&mut self, file: usize) {
        let Some(f) = self.document.as_ref().and_then(|d| d.files().get(file)) else {
            return;
        };
        if self.unfolded.get(&f.path) == Some(&Unfolded::All) {
            self.unfolded.remove(&f.path);
        } else if f.unfolds() {
            self.unfolded.insert(f.path.clone(), Unfolded::All);
        }
    }

    pub fn is_whole(&self, file: usize) -> bool {
        let file = self.document.as_ref().and_then(|d| d.files().get(file));
        file.is_some_and(|f| self.unfolded.get(&f.path) == Some(&Unfolded::All))
    }

    pub fn raw(&self) -> Option<u64> {
        // After an error the same output is news.
        self.document
            .as_ref()
            .filter(|_| self.error.is_none())
            .map(|d| d.raw)
    }

    pub fn folded(&self, path: &Path) -> bool {
        self.folded.contains(path)
    }

    /// Keep the last text below the message, so that a passing failure of Git
    /// does not lose the reading position.
    pub fn fail(&mut self, error: String) {
        if error == MISSING {
            // Its text would look like changes that still exist.
            self.document = None;
            *self.built.get_mut() = Built::default();
        }
        self.error = Some(error);
    }

    /// Show a newer document at the same text.
    pub fn refresh(&mut self, new: Document) {
        self.error = None;
        if let Some(old) = &self.document {
            let (top, skip) = self.top.get();
            let mut carry = Carry {
                old,
                new: &new,
                file: None,
            };
            let next = carry.spot(top);
            // The offset is within the same line only if that line is there.
            let kept = text_at(old, top) == text_at(&new, next);
            self.top.set((next, if kept { skip } else { 0 }));
            self.cursor.set(carry.spot(self.cursor.get()));
            let anchor = self.anchor.get().map(|spot| carry.spot(spot));
            self.anchor
                .set(anchor.filter(|a| a.file() == self.cursor.get().file()));
        }
        self.document = Some(new);
        self.built.get_mut().valid = false;
    }

    /// The rows for the current layout.
    pub(super) fn rows(&self, split: bool, book: &Arc<Book>) -> Ref<'_, Rows> {
        let mut built = self.built.borrow_mut();
        let same = built.book.as_ref().is_some_and(|b| Arc::ptr_eq(b, book));
        if (!built.valid || !same || built.split != split)
            && let Some(document) = &self.document
        {
            if !built.valid || !same {
                built.placed = Placed::new(document.files(), book);
            }
            built.rows = Rows::new(document, self.single, split, &self.folded, &built.placed);
            built.book = Some(book.clone());
            (built.valid, built.split) = (true, split);
        }
        drop(built);
        Ref::map(self.built.borrow(), |b| &b.rows)
    }

    /// The rows as last drawn.
    pub fn drawn(&self) -> Ref<'_, Rows> {
        Ref::map(self.built.borrow(), |b| &b.rows)
    }

    pub fn note_count(&self, file: usize) -> usize {
        self.built.borrow().placed.count(file)
    }

    pub(super) fn book(&self) -> Arc<Book> {
        self.built.borrow().book.clone().unwrap_or_default()
    }

    /// The first row and the hidden part of it, kept within the document.
    pub(super) fn first(&self, rows: &Rows) -> (usize, usize) {
        if rows.list.is_empty() {
            return (0, 0);
        }
        let (mut row, mut skip) = match self.first.take() {
            Some(row) if self.top.get() == (Spot::File(0), 0) => (row.min(rows.list.len() - 1), 0),
            _ => {
                let (spot, skip) = self.top.get();
                (rows.find(spot), skip)
            }
        };
        skip = skip.min(self.height(rows.list[row]) - 1);
        let last = self.last(rows);
        if (row, skip) > last {
            (row, skip) = last;
        }
        self.top.set((rows.list[row].spot(), skip));
        (row, skip)
    }

    /// The position that shows the end of the document on the last line.
    fn last(&self, rows: &Rows) -> (usize, usize) {
        self.up(rows, (rows.list.len(), 0), self.metrics.get().text_height())
    }

    fn up(
        &self,
        rows: &Rows,
        (mut row, mut skip): (usize, usize),
        mut by: usize,
    ) -> (usize, usize) {
        loop {
            if by <= skip {
                return (row, skip - by);
            }
            if row == 0 {
                return (0, 0);
            }
            by -= skip;
            row -= 1;
            skip = self.height(rows.list[row]);
        }
    }

    pub(super) fn height(&self, row: Row) -> usize {
        self.document
            .as_ref()
            .map_or(1, |d| self.metrics.get().height(d, &self.book(), row))
    }

    /// Move the pane. The cursor stays where it is in the text.
    pub fn scroll(&self, delta: i32) {
        let rows = self.drawn();
        if rows.list.is_empty() {
            return;
        }
        let at = self.first(&rows);
        let next = if delta < 0 {
            self.up(&rows, at, delta.unsigned_abs() as usize)
        } else {
            let (mut row, mut skip) = (at.0, at.1 + delta as usize);
            while row < rows.list.len() {
                let height = self.height(rows.list[row]);
                if skip < height {
                    break;
                }
                skip -= height;
                row += 1;
            }
            (row, skip).min(self.last(&rows))
        };
        self.top
            .set((rows.list[next.0.min(rows.list.len() - 1)].spot(), next.1));
    }

    /// The row to save for the next start.
    pub fn top_row(&self) -> usize {
        let rows = self.drawn();
        if rows.list.is_empty() {
            return self.first.get().unwrap_or(0);
        }
        self.first(&rows).0
    }

    /// Rows that are at least partly on screen.
    fn visible(&self, rows: &Rows) -> Range<usize> {
        let (first, skip) = self.first(rows);
        let mut room = self.metrics.get().text_height() + skip;
        let mut end = first;
        while end < rows.list.len() && room > 0 {
            room = room.saturating_sub(self.height(rows.list[end]));
            end += 1;
        }
        first..end
    }

    pub fn cursor(&self) -> Spot {
        self.cursor.get()
    }

    pub fn side(&self) -> Side {
        self.side.get()
    }

    /// The file at the cursor, or at the top when the reader scrolled away.
    pub fn file(&self) -> Option<usize> {
        let rows = self.drawn();
        let visible = self.visible(&rows);
        let cursor = (!rows.list.is_empty()).then(|| rows.find(self.cursor.get()))?;
        let row = if visible.contains(&cursor) {
            cursor
        } else {
            visible.start
        };
        rows.list[row].file()
    }

    pub(super) fn top_file(&self, rows: &Rows) -> Option<usize> {
        rows.list.get(self.first(rows).0)?.file()
    }

    /// Put the cursor on a row, from the pointer.
    pub fn point(&self, row: usize, side: Option<Side>, extend: bool) {
        let rows = self.drawn();
        let Some(at) = rows.list.get(row) else {
            return;
        };
        if !extend {
            self.anchor.set(None);
            self.side.set(side.unwrap_or(Side::New));
        } else if self.anchor.get().is_none() {
            self.anchor.set(Some(self.cursor.get()));
        }
        self.cursor.set(self.spot(*at));
    }

    /// Select from where the button went down to this row.
    pub fn drag(&self, row: usize) {
        let here = self.drawn().find(self.cursor.get());
        if self.anchor.get().is_some() || here != row {
            self.point(row, None, true);
        }
    }

    /// Whether the selection covers a row.
    pub fn selects(&self, row: usize) -> bool {
        let rows = self.drawn();
        let (Some(at), Some((file, lines, _))) = (rows.list.get(row), self.selection()) else {
            return false;
        };
        let on = |side| {
            at.line(side)
                .is_some_and(|(f, l)| f == file && lines.contains(&l))
        };
        self.anchor.get().is_some() && (on(Side::Old) || on(Side::New))
    }

    pub fn go_to(&self, spot: Spot) {
        self.anchor.set(None);
        self.cursor.set(spot);
    }

    /// The first or the last row.
    pub fn end(&self, end: bool) {
        let rows = self.drawn();
        if let Some(last) = rows.list.len().checked_sub(1) {
            self.go(&rows, if end { last } else { 0 }, false);
        }
    }

    fn spot(&self, row: Row) -> Spot {
        match row.line(self.side.get()) {
            Some((f, l)) => Spot::Line(f, l),
            None => row.spot(),
        }
    }

    /// Move the cursor by rows and keep it on screen.
    pub fn step(&self, delta: i32, extend: bool) {
        let rows = self.drawn();
        if rows.list.is_empty() {
            return;
        }
        let visible = self.visible(&rows);
        let at = rows.find(self.cursor.get());
        let next = if !visible.contains(&at) {
            // The wheel moved the text away. Continue where the reader is.
            visible.start
        } else {
            at.saturating_add_signed(delta as isize)
                .min(rows.list.len() - 1)
        };
        if extend {
            // A selection stays within the text of one hunk.
            let inside = |row: usize| rows.list[row].line(self.side.get());
            let (Some(from), Some(to)) = (inside(at), inside(next)) else {
                return;
            };
            if self.hunk(from) != self.hunk(to) {
                return;
            }
            if self.anchor.get().is_none() {
                self.anchor.set(Some(self.cursor.get()));
            }
        } else {
            self.anchor.set(None);
        }
        self.cursor.set(self.spot(rows.list[next]));
        self.reveal(&rows, next, false);
    }

    fn hunk(&self, (file, line): (usize, usize)) -> Option<(usize, usize)> {
        let hunks = &self.document.as_ref()?.files()[file].hunks;
        let hunk = hunks.iter().position(|h| h.lines.contains(&line))?;
        Some((file, hunk))
    }

    /// Scroll as little as needed, or bring the row to the top.
    fn reveal(&self, rows: &Rows, row: usize, top: bool) {
        let (first, skip) = self.first(rows);
        if top || row < first || row == first && skip > 0 {
            self.top.set((rows.list[row].spot(), 0));
            return;
        }
        let height = self.metrics.get().text_height();
        let least = self.up(rows, (row + 1, 0), height).min((row, 0));
        if (first, skip) < least {
            self.top.set((rows.list[least.0].spot(), least.1));
        }
    }

    pub fn page(&self, delta: i32) {
        let height = self.metrics.get().text_height().saturating_sub(1).max(1);
        self.scroll(delta * height as i32);
        let rows = self.drawn();
        let visible = self.visible(&rows);
        if let Some(row) = rows.list.get(visible.start) {
            self.anchor.set(None);
            self.cursor.set(self.spot(*row));
        }
    }

    /// The other text of a row side by side.
    pub fn set_side(&self, side: Side) {
        let rows = self.drawn();
        let Some(row) = rows.list.get(rows.find(self.cursor.get())) else {
            return;
        };
        self.anchor.set(None);
        self.side.set(side);
        self.cursor.set(self.spot(*row));
    }

    pub fn clear_selection(&self) -> bool {
        self.anchor.take().is_some()
    }

    fn go(&self, rows: &Rows, row: usize, top: bool) {
        self.anchor.set(None);
        self.cursor.set(self.spot(rows.list[row]));
        self.reveal(rows, row, top);
    }

    /// Where moving on starts: the cursor, or the top of the pane when the
    /// cursor is out of sight.
    fn here(&self, rows: &Rows) -> usize {
        let visible = self.visible(rows);
        let at = rows.find(self.cursor.get());
        if visible.contains(&at) {
            at
        } else {
            visible.start
        }
    }

    /// The next or previous run of changed lines. False at the ends.
    pub fn next_change(&self, delta: i32) -> bool {
        let rows = self.drawn();
        if rows.list.is_empty() {
            return false;
        }
        let changed = |row: usize| {
            let (Some(document), Some((f, l))) = (self.document(), rows.list[row].line(Side::New))
            else {
                return false;
            };
            document.files()[f].lines[l].change != Change::Context
        };
        let starts = |&row: &usize| changed(row) && (row == 0 || !changed(row - 1));
        let here = self.here(&rows);
        let next = if delta > 0 {
            (here + 1..rows.list.len()).find(starts)
        } else {
            (0..here).rev().find(starts)
        };
        let Some(next) = next else {
            return false;
        };
        self.go(&rows, next, false);
        // Show some of what comes before it.
        let (first, _) = self.first(&rows);
        if next < first + 2 {
            let above = self.up(&rows, (next, 0), 2);
            self.top.set((rows.list[above.0].spot(), above.1));
        }
        true
    }

    pub fn next_file(&self, delta: i32) -> bool {
        let rows = self.drawn();
        let count = self.document.as_ref().map_or(0, |d| d.files().len());
        let Some(at) = rows.list.get(self.here(&rows)).map(|r| r.file()) else {
            return false;
        };
        let next = match at {
            Some(file) if delta < 0 && self.here(&rows) > rows.file(file).start => Some(file),
            Some(file) => file.checked_add_signed(delta as isize),
            None => count.checked_sub(1),
        };
        match next.filter(|&n| n < count) {
            Some(file) => {
                self.go(&rows, rows.file(file).start, true);
                true
            }
            None => false,
        }
    }

    /// Go to a file by name.
    pub fn show_file(&self, path: &Path) -> bool {
        let files = self.document.as_ref().map_or(&[][..], |d| d.files());
        let Some(file) = files.iter().position(|f| f.path == path) else {
            return false;
        };
        self.first.set(None);
        self.top.set((Spot::File(file), 0));
        self.cursor.set(Spot::File(file));
        self.anchor.set(None);
        true
    }

    pub fn show_note(&self, id: u64, book: &Arc<Book>) -> bool {
        let rows = self.rows(self.is_split(), book);
        let row = rows
            .list
            .iter()
            .position(|r| matches!(r.spot(), Spot::Note(_, n) if n == id));
        if let Some(row) = row {
            self.go(&rows, row, false);
            let above = self.up(&rows, (row, 0), 3);
            self.top.set((rows.list[above.0].spot(), above.1));
        }
        row.is_some()
    }

    pub fn fold(&mut self, file: usize, fold: Option<bool>) {
        let Some(path) = self
            .document()
            .and_then(|d| Some(d.files().get(file)?.path.clone()))
        else {
            return;
        };
        let fold = fold.unwrap_or(!self.folded.contains(&path));
        if self.single || fold == self.folded.contains(&path) {
            return;
        }
        if fold {
            // Keep the header on screen instead of whatever followed it.
            if self.top.get().0.file() == Some(file) {
                self.top.set((Spot::File(file), 0));
            }
            if self.cursor.get().file() == Some(file) {
                self.cursor.set(Spot::File(file));
                self.anchor.set(None);
            }
            self.folded.insert(path);
        } else {
            self.folded.remove(&path);
        }
        self.built.get_mut().valid = false;
    }

    pub fn apply_viewed(&mut self, mark: impl Fn(&Path) -> Option<u64>) {
        let files = self.document.iter().flat_map(|d| d.files()).enumerate();
        let files: Vec<_> = files
            .map(|(i, f)| (i, f.path.clone(), mark(&f.path) == Some(f.hash)))
            .collect();
        for (file, path, viewed) in files {
            if viewed && self.viewed.insert(path.clone()) {
                self.fold(file, Some(true));
            } else if !viewed && self.viewed.remove(&path) {
                self.fold(file, Some(false));
            }
        }
    }

    /// Fold every file, or open all when they are folded.
    pub fn fold_all(&mut self) {
        let paths: Vec<_> = self
            .document
            .iter()
            .flat_map(|d| d.files())
            .map(|f| f.path.clone())
            .collect();
        let fold = paths.iter().any(|p| !self.folded.contains(p));
        for file in 0..paths.len() {
            self.fold(file, Some(fold));
        }
    }

    /// The selected lines of one side, or the line at the cursor.
    pub(super) fn selection(&self) -> Option<(usize, Vec<usize>, Side)> {
        let Spot::Line(file, at) = self.cursor.get() else {
            return None;
        };
        let f: &File = self.document.as_ref()?.files().get(file)?;
        let line = f.lines.get(at)?;
        let side = match line.change {
            Change::Removed => Side::Old,
            Change::Added => Side::New,
            Change::Context => self.side.get(),
        };
        let (_, hunk) = self.hunk((file, at))?;
        let range = &f.hunks[hunk].lines;
        let from = match self.anchor.get() {
            Some(Spot::Line(a, l)) if a == file => l.clamp(range.start, range.end - 1),
            _ => at,
        };
        let hidden = side.hides();
        let lines = (from.min(at)..=from.max(at))
            .filter(|&l| f.lines[l].change != hidden)
            .collect();
        Some((file, lines, side))
    }

    /// The code a new note is about.
    pub fn place(&self) -> Option<Place> {
        // A cursor that the wheel left behind is not what the reader sees.
        let rows = self.drawn();
        if !rows.list.is_empty() && self.anchor.get().is_none() {
            let visible = self.visible(&rows);
            if !visible.contains(&rows.find(self.cursor.get())) {
                let line = visible
                    .clone()
                    .find_map(|r| rows.list[r].line(self.side.get()));
                let (f, l) = line?;
                self.cursor.set(Spot::Line(f, l));
            }
        }
        let (file, lines, side) = self.selection()?;
        let f = &self.document.as_ref()?.files()[file];
        let hunk = self.hunk((file, *lines.first()?))?.1;
        let shown: Vec<_> = f.hunks[hunk]
            .lines
            .clone()
            .filter(|&l| f.lines[l].change != side.hides())
            .collect();
        let first = shown.iter().position(|l| *l == lines[0])?;
        let text: Vec<_> = shown.iter().map(|&l| f.lines[l].on(side)).collect();
        let path = match (side, &f.from) {
            (Side::Old, Some(from)) => from,
            _ => &f.path,
        };
        let number = side.number(&f.lines[lines[0]])?;
        Some(Place::new(
            path.clone(),
            side,
            number,
            &text,
            first..first + lines.len(),
        ))
    }
}

fn text_at(document: &Document, spot: Spot) -> Option<&str> {
    let Spot::Line(f, l) = spot else { return None };
    Some(&document.files().get(f)?.lines.get(l)?.text)
}

/// Finds the same places in a newer document, by file name and text.
struct Carry<'a> {
    old: &'a Document,
    new: &'a Document,
    /// The file of the last place, its lines before and now. The places of a
    /// reader are mostly in one file.
    file: Option<(usize, Vec<&'a str>, follow::Text<'a>)>,
}

impl Carry<'_> {
    fn spot(&mut self, spot: Spot) -> Spot {
        let (old, new) = (self.old, self.new);
        let Some(file) = spot.file() else {
            return Spot::End;
        };
        let same = |path: &Path| new.files().iter().position(|f| f.path == path);
        let Some(from) = old.files().get(file) else {
            return Spot::File(0);
        };
        let Some(to) = same(&from.path) else {
            // The file has no changes any more. Go on with the next one that has.
            let (before, after) = old.files().split_at(file);
            let next = after.iter().find_map(|f| same(&f.path));
            let next = next.or_else(|| before.iter().rev().find_map(|f| same(&f.path)));
            return Spot::File(next.unwrap_or(0));
        };
        let there = &new.files()[to];
        let mut line = |l: usize| {
            if from.hash == there.hash {
                // The same changes, perhaps with other lines around them.
                return if from.hunks == there.hunks {
                    Some(l)
                } else {
                    same_number(from, there, l)
                };
            }
            if self.file.as_ref().is_none_or(|(f, ..)| *f != file) {
                let before = from.lines.iter().map(|l| &*l.text).collect();
                let now = there.lines.iter().map(|l| &*l.text).collect();
                self.file = Some((file, before, follow::Text::new(now)));
            }
            let (_, before, now) = self.file.as_ref()?;
            follow::line(before, l, now)
        };
        match spot {
            Spot::Line(_, l) => line(l).map_or(Spot::File(to), |l| Spot::Line(to, l)),
            // Where a gap was, its first line is news.
            Spot::Hunk(_, h) if opened(from, there, h) => Spot::Line(to, after(from, there, h)),
            Spot::Below(_) if opened(from, there, from.hunks.len()) => {
                Spot::Line(to, after(from, there, from.hunks.len()))
            }
            Spot::Below(_) => Spot::Below(to),
            Spot::Hunk(_, h) => {
                let first = from.hunks.get(h).map_or(0, |h| h.lines.start);
                line(first)
                    .and_then(|l| there.hunks.iter().position(|h| h.lines.contains(&l)))
                    .map_or(Spot::File(to), |h| Spot::Hunk(to, h))
            }
            Spot::Note(_, id) => Spot::Note(to, id),
            Spot::About(_) => Spot::About(to),
            Spot::File(_) | Spot::End => Spot::File(to),
        }
    }
}

/// The line with the same number in another view of the same changes, or the
/// next one that is still shown.
fn same_number(from: &File, there: &File, line: usize) -> Option<usize> {
    let line = from.lines.get(line)?;
    let number = |l: &Line| if line.old.is_some() { l.old } else { l.new };
    let wanted = number(line);
    let found = there
        .lines
        .iter()
        .position(|l| number(l) >= wanted && number(l).is_some());
    found.or(there.lines.len().checked_sub(1))
}

/// One past the last old line of the hunk before this one.
fn end_before(file: &File, hunk: usize) -> u32 {
    let before = hunk.checked_sub(1).and_then(|h| file.hunks.get(h));
    before.map_or(1, |h| h.span().end)
}

/// Whether a refresh showed all lines above a hunk, or any below the last.
fn opened(from: &File, there: &File, hunk: usize) -> bool {
    if from.hash != there.hash {
        return false;
    }
    match from.hunks.get(hunk) {
        Some(h) => {
            let (start, end) = (h.span().start, end_before(from, hunk));
            let mut now = there.hunks.iter().map(|h| h.span());
            from.above(hunk) > 0 && now.any(|h| h.contains(&start) && h.start <= end)
        }
        None => {
            let end = |f: &File| f.hunks.last().map(|h| h.span().end);
            end(there) > end(from)
        }
    }
}

/// The first line behind the hunk before this one.
fn after(from: &File, there: &File, hunk: usize) -> usize {
    let end = end_before(from, hunk);
    let found = there
        .lines
        .iter()
        .position(|l| l.old.is_some_and(|n| n >= end));
    found.unwrap_or(there.lines.len().saturating_sub(1))
}
