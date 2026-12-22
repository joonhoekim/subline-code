//! The rows of a document for one layout. Each has a place in the text, and
//! its height is measured only when it comes on screen.
use super::{Document, about};
use crate::{
    changes::{
        follow::{CONTEXT, Place, Text},
        patch::{Change, File},
    },
    notes::{Book, Note, Side, strs},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

/// A place in the document. Files and lines are indices into the patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    File(usize),
    /// A rename, a mode or why there is no text.
    About(usize),
    /// Above the first line of a hunk.
    Hunk(usize, usize),
    /// Unchanged lines that can follow the last hunk.
    Below(usize),
    Line(usize, usize),
    Note(usize, u64),
    /// More changes than are read.
    End,
}

impl Spot {
    pub fn file(self) -> Option<usize> {
        match self {
            Self::File(f) | Self::About(f) | Self::Below(f) => Some(f),
            Self::Hunk(f, _) | Self::Line(f, _) | Self::Note(f, _) => Some(f),
            Self::End => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Spot(Spot),
    /// Side by side: the old and the new line, at least one of them.
    Pair(usize, Option<usize>, Option<usize>),
}

impl Row {
    pub fn spot(self) -> Spot {
        match self {
            Self::Spot(spot) => spot,
            Self::Pair(file, old, new) => Spot::Line(file, new.or(old).unwrap()),
        }
    }

    pub fn file(self) -> Option<usize> {
        self.spot().file()
    }

    /// The line on a side. Without that side, the other one.
    pub fn line(self, side: Side) -> Option<(usize, usize)> {
        match self {
            Self::Spot(Spot::Line(f, l)) => Some((f, l)),
            Self::Spot(_) => None,
            Self::Pair(f, old, new) => Some((
                f,
                match side {
                    Side::Old => old.or(new)?,
                    Side::New => new.or(old)?,
                },
            )),
        }
    }
}

const HIDDEN: u32 = u32::MAX;

#[derive(Default)]
pub struct Rows {
    pub list: Vec<Row>,
    /// The first row of each file, and one past the end.
    files: Vec<usize>,
    lines: Vec<Vec<u32>>,
}

/// Which notes stand below a line, and which have no line here.
#[derive(Default)]
pub struct Placed {
    lines: HashMap<(usize, usize), Vec<u64>>,
    others: HashMap<usize, Vec<u64>>,
}

impl Placed {
    pub fn new(files: &[File], book: &Book) -> Self {
        let mut placed = Self::default();
        let mut paths: HashMap<&PathBuf, Vec<&Note>> = HashMap::new();
        for note in &book.notes {
            paths.entry(&note.path).or_default().push(note);
        }
        if paths.is_empty() {
            return placed;
        }
        for (f, file) in files.iter().enumerate() {
            let former = file.from.as_ref().filter(|from| **from != file.path);
            let old = former.and_then(|from| paths.get(from));
            let old = old.into_iter().flatten().filter(|n| n.side == Side::Old);
            let notes: Vec<_> = paths
                .get(&file.path)
                .into_iter()
                .flatten()
                .chain(old)
                .collect();
            let sides = [Side::Old, Side::New].map(|side| {
                let wanted = notes.iter().any(|n| n.side == side);
                wanted.then(|| Shown::new(file, side))
            });
            for note in notes {
                let shown = sides[note.side as usize].as_ref();
                match shown.and_then(|shown| shown.find(file, note)) {
                    Some(line) => placed.lines.entry((f, line)).or_default(),
                    None => placed.others.entry(f).or_default(),
                }
                .push(note.id);
            }
        }
        placed
    }

    pub fn count(&self, file: usize) -> usize {
        let here = self.lines.iter().filter(|((f, _), _)| *f == file);
        here.map(|(_, notes)| notes.len()).sum::<usize>()
            + self.others.get(&file).map_or(0, Vec::len)
    }
}

/// The lines of one side in a file of the patch.
struct Shown<'a> {
    lines: Vec<usize>,
    text: Text<'a>,
}

impl<'a> Shown<'a> {
    fn new(file: &'a File, side: Side) -> Self {
        let lines: Vec<_> = (0..file.lines.len())
            .filter(|&i| file.lines[i].change != side.hides())
            .collect();
        let text = Text::new(lines.iter().map(|&i| file.lines[i].on(side)).collect());
        Self { lines, text }
    }

    /// The last line of a note's code.
    fn find(&self, file: &File, note: &Note) -> Option<usize> {
        let lines = &self.lines;
        let number = |i: &usize| note.side.number(&file.lines[*i]).unwrap_or(0);
        let near = lines.partition_point(|i| number(i) < note.line);
        let (code, above, below) = (
            &strs(&note.code)[..],
            &strs(&note.above)[..],
            &strs(&note.below)[..],
        );
        let place = Place {
            code,
            above: &above[above.len().saturating_sub(CONTEXT)..],
            below,
            at: near,
            // Nobody follows removed code, so nothing is known about copies.
            repeated: note.repeated || note.side == Side::Old,
        };
        // At its own number the text alone is enough. The lines around it may be
        // outside of the patch.
        let at = if lines.get(near).is_some_and(|i| number(i) == note.line)
            && self.text.lines().get(near..near + code.len()) == Some(code)
        {
            near
        } else {
            place.find(&self.text)?
        };
        lines.get(at + code.len() - 1).copied()
    }
}

impl Rows {
    pub fn new(
        document: &Document,
        single: bool,
        split: bool,
        folded: &HashSet<PathBuf>,
        placed: &Placed,
    ) -> Self {
        let mut rows = Self::default();
        for (f, file) in document.files().iter().enumerate() {
            rows.files.push(rows.list.len());
            rows.lines.push(vec![HIDDEN; file.lines.len()]);
            if !single {
                rows.list.push(Row::Spot(Spot::File(f)));
                if folded.contains(&file.path) {
                    continue;
                }
            }
            if about(file).is_some() {
                rows.list.push(Row::Spot(Spot::About(f)));
            }
            for id in placed.others.get(&f).into_iter().flatten() {
                rows.list.push(Row::Spot(Spot::Note(f, *id)));
            }
            // A conflict has more than two sides.
            let split = split && file.lines.first().is_none_or(|l| l.marks.is_none());
            for (h, hunk) in file.hunks.iter().enumerate() {
                rows.list.push(Row::Spot(Spot::Hunk(f, h)));
                for l in hunk.lines.clone() {
                    let line = &file.lines[l];
                    let row = if !split {
                        Row::Spot(Spot::Line(f, l))
                    } else {
                        match (line.change, line.pair) {
                            (Change::Context, _) => Row::Pair(f, Some(l), Some(l)),
                            (Change::Removed, new) => {
                                Row::Pair(f, Some(l), new.map(|n| n as usize))
                            }
                            (Change::Added, None) => Row::Pair(f, None, Some(l)),
                            (Change::Added, Some(old)) => {
                                // Drawn with the line it replaces.
                                rows.lines[f][l] = rows.lines[f][old as usize];
                                continue;
                            }
                        }
                    };
                    rows.lines[f][l] = rows.list.len() as u32;
                    rows.list.push(row);
                    let sides = match row {
                        Row::Pair(_, Some(old), Some(new)) if old != new => vec![old, new],
                        _ => vec![l],
                    };
                    for id in sides
                        .iter()
                        .filter_map(|&l| placed.lines.get(&(f, l)))
                        .flatten()
                    {
                        rows.list.push(Row::Spot(Spot::Note(f, *id)));
                    }
                }
            }
            // Of a patch that is cut off, the last file is not whole either.
            let cut = document.patch.truncated && f + 1 == document.files().len();
            if file.below() != Some(0) && !cut {
                rows.list.push(Row::Spot(Spot::Below(f)));
            }
        }
        rows.files.push(rows.list.len());
        if document.patch.truncated {
            rows.list.push(Row::Spot(Spot::End));
        }
        rows
    }

    pub fn file(&self, file: usize) -> std::ops::Range<usize> {
        self.files[file]..self.files[file + 1]
    }

    /// The row of a spot. In a folded file that is its header.
    pub fn find(&self, spot: Spot) -> usize {
        let last = self.list.len().saturating_sub(1);
        let Some(file) = spot.file().filter(|&f| f + 1 < self.files.len()) else {
            return last;
        };
        let line = match spot {
            Spot::Line(_, l) => self.lines[file].get(l).copied(),
            _ => None,
        };
        match line {
            Some(row) if row != HIDDEN => row as usize,
            _ => {
                let range = self.file(file);
                let same = |r: &Row| *r == Row::Spot(spot);
                let found = self.list[range.clone()].iter().position(same);
                (range.start + found.unwrap_or(0)).min(last)
            }
        }
    }
}
