//! What a reader sees of a file's patch: more of the unchanged lines around
//! the hunks, and no changes that are only white space. The hash and the
//! counts of the file stay those of the real patch, and each line keeps the
//! text of both sides, so that marks and notes are about what is there.
use super::{Change, Content, File, Hunk, Line, Status};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    path::PathBuf,
};

/// The unchanged lines git shows around a change.
const CONTEXT: usize = 3;
/// Cells of the table that aligns replaced lines.
const TABLE: usize = 1_000_000;
/// How far to look for the same line in a larger replacement.
const REACH: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub hide_space: bool,
    pub unfolded: BTreeMap<PathBuf, Unfolded>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unfolded {
    All,
    /// By the numbers of the old side. An edit in the working tree does not
    /// move those.
    Lines(Vec<Range<u32>>),
}

impl Unfolded {
    fn has(&self, line: &Line) -> bool {
        match (self, line.old) {
            (Self::All, _) => true,
            (Self::Lines(ranges), Some(n)) => ranges.iter().any(|r| r.contains(&n)),
            _ => false,
        }
    }
}

impl Hunk {
    /// The first line on the old side, and one past the last. A side without
    /// lines names the one before.
    pub fn span(&self) -> Range<u32> {
        let start = self.old.0.saturating_add(u32::from(self.old.1 == 0));
        start..start.saturating_add(self.old.1)
    }
}

impl File {
    /// Whether there can be more of the file than the patch shows.
    pub fn unfolds(&self) -> bool {
        use Status::{Conflicted, Copied, Modified, Renamed};
        !self.only_patch
            && self.content == Content::Text
            && matches!(self.status, Modified | Renamed | Copied | Conflicted)
            // A file that became a link is there with all lines of both.
            && !self.hunks.iter().any(|h| h.old.1 == 0 && h.old.0 == 0 || h.new == (0, 0))
    }

    /// Unchanged lines that are left out above a hunk.
    pub fn above(&self, hunk: usize) -> u32 {
        if !self.unfolds() {
            return 0;
        }
        let before = hunk.checked_sub(1).map_or(1, |h| self.hunks[h].span().end);
        self.hunks[hunk].span().start.saturating_sub(before)
    }

    /// Unchanged lines below the last hunk. None when only a longer read can
    /// tell how many there are.
    pub fn below(&self) -> Option<u32> {
        let Some(last) = self.hunks.last().filter(|_| self.unfolds()) else {
            return Some(0);
        };
        let lines = self.lines[last.lines.clone()].iter().rev();
        let context = lines.take_while(|l| l.change == Change::Context).count();
        match self.rest {
            None if context < CONTEXT => Some(0),
            rest => rest,
        }
    }

    /// `whole` is the same patch with every line of the file.
    pub(crate) fn shape(&mut self, whole: Option<File>, unfolded: Option<&Unfolded>, space: bool) {
        let full = whole.is_some();
        if !full && !space {
            return;
        }
        let headings: HashMap<_, _> = self
            .hunks
            .iter_mut()
            .map(|h| ((h.old.0, h.new.0), std::mem::take(&mut h.heading)))
            .collect();
        if let Some(whole) = whole {
            (self.lines, self.hunks) = (whole.lines, whole.hunks);
        }
        if space {
            self.hide_space();
        }
        self.trim(unfolded, headings, full);
        self.pair();
    }

    /// Turn lines that were replaced by the same words into unchanged ones.
    fn hide_space(&mut self) {
        // The versions of a conflict have marks of their own.
        if self.content != Content::Text || self.status == Status::Conflicted {
            return;
        }
        let mut lines: Vec<_> = std::mem::take(&mut self.lines)
            .into_iter()
            .map(Some)
            .collect();
        for hunk in &mut self.hunks {
            let start = self.lines.len();
            let mut at = hunk.lines.start;
            while at < hunk.lines.end {
                let run = |from: usize, change| {
                    let rest = &lines[from..hunk.lines.end];
                    let same = |l: &&Option<Line>| l.as_ref().is_some_and(|l| l.change == change);
                    from..from + rest.iter().take_while(same).count()
                };
                let old = run(at, Change::Removed);
                let new = run(old.end, Change::Added);
                if new.is_empty() {
                    let end = old.end.max(at + 1);
                    self.lines
                        .extend(lines[at..end].iter_mut().flat_map(Option::take));
                    at = end;
                    continue;
                }
                at = new.end;
                let key = |i: usize| {
                    let line = lines[i].as_ref().unwrap();
                    // As for Git, a no-break space is not white space. It
                    // looks like a space and breaks code.
                    let words = line.code().split_ascii_whitespace().collect::<String>();
                    // A line that is not known in full equals no other.
                    (words, line.newline, (!line.exact()).then_some(i))
                };
                let keys = |r: &Range<usize>| r.clone().map(key).collect::<Vec<_>>();
                let same = align(&keys(&old), &keys(&new));
                self.hidden += same.len();
                let (mut i, mut j) = (old.start, new.start);
                for (a, b) in same {
                    let (a, b) = (old.start + a, new.start + b);
                    self.lines
                        .extend(lines[i..a].iter_mut().flat_map(Option::take));
                    self.lines
                        .extend(lines[j..b].iter_mut().flat_map(Option::take));
                    let (was, now) = (lines[a].take().unwrap(), lines[b].take().unwrap());
                    self.lines.push(Line {
                        change: Change::Context,
                        old: was.old,
                        before: Some(was.code().into()),
                        ..now
                    });
                    (i, j) = (a + 1, b + 1);
                }
                self.lines
                    .extend(lines[i..old.end].iter_mut().flat_map(Option::take));
                self.lines
                    .extend(lines[j..new.end].iter_mut().flat_map(Option::take));
            }
            hunk.lines = start..self.lines.len();
        }
    }

    /// Keep the changes with some lines around them, and what is unfolded.
    fn trim(
        &mut self,
        unfolded: Option<&Unfolded>,
        mut headings: HashMap<(u32, u32), String>,
        full: bool,
    ) {
        let lines = std::mem::take(&mut self.lines);
        let hunks = std::mem::take(&mut self.hunks);
        let mut keep: Vec<_> = lines
            .iter()
            .map(|line| unfolded.is_some_and(|u| u.has(line)))
            .collect();
        for hunk in &hunks {
            for i in hunk.lines.clone() {
                if lines[i].change != Change::Context {
                    let from = i.saturating_sub(CONTEXT).max(hunk.lines.start);
                    keep[from..(i + CONTEXT + 1).min(hunk.lines.end)].fill(true);
                }
            }
        }
        let mut lines = lines.into_iter();
        for hunk in &hunks {
            let first = |(start, count): (u32, u32)| start + u32::from(count == 0);
            let (mut old, mut new) = (first(hunk.old), first(hunk.new));
            let mut open = false;
            for i in hunk.lines.clone() {
                let line = lines.next().unwrap();
                let step = (u32::from(line.old.is_some()), u32::from(line.new.is_some()));
                if keep[i] {
                    if !open {
                        let start = self.lines.len();
                        self.hunks.push(Hunk {
                            old: (old, 0),
                            new: (new, 0),
                            heading: String::new(),
                            lines: start..start,
                        });
                    }
                    let hunk = self.hunks.last_mut().unwrap();
                    hunk.old.1 += step.0;
                    hunk.new.1 += step.1;
                    hunk.lines.end += 1;
                    self.lines.push(line);
                }
                open = keep[i];
                (old, new) = (old + step.0, new + step.1);
            }
        }
        for hunk in &mut self.hunks {
            for side in [&mut hunk.old, &mut hunk.new] {
                side.0 -= u32::from(side.1 == 0);
            }
            let heading = headings.remove(&(hunk.old.0, hunk.new.0));
            hunk.heading = heading.unwrap_or_default();
        }
        let end = |hunks: &[Hunk]| hunks.last().map_or(1, |h| h.span().end);
        if full {
            self.rest = Some(end(&hunks) - end(&self.hunks));
        }
    }
}

/// Pairs of equal entries, in order: the longest such list, or a good one
/// when there are too many to compare each with each.
fn align<T: PartialEq>(old: &[T], new: &[T]) -> Vec<(usize, usize)> {
    let least = old.len().min(new.len());
    let start = (0..least).take_while(|&i| old[i] == new[i]).count();
    let same_end = |i: &usize| old[old.len() - 1 - i] == new[new.len() - 1 - i];
    let end = (0..least - start).take_while(same_end).count();
    let mut pairs: Vec<_> = (0..start).map(|i| (i, i)).collect();
    let (rows, columns) = (old.len() - start - end, new.len() - start - end);
    let same = |i: usize, j: usize| old[start + i] == new[start + j];
    let (mut i, mut j) = (0, 0);
    if (rows + 1) * (columns + 1) <= TABLE {
        let mut best = vec![0u32; (rows + 1) * (columns + 1)];
        let at = |i: usize, j: usize| i * (columns + 1) + j;
        for i in (0..rows).rev() {
            for j in (0..columns).rev() {
                best[at(i, j)] = if same(i, j) {
                    best[at(i + 1, j + 1)] + 1
                } else {
                    best[at(i + 1, j)].max(best[at(i, j + 1)])
                };
            }
        }
        while i < rows && j < columns {
            if same(i, j) {
                pairs.push((start + i, start + j));
                (i, j) = (i + 1, j + 1);
            } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    } else {
        while i < rows && j < columns {
            if let Some(found) = (j..columns.min(j + REACH)).find(|&j| same(i, j)) {
                pairs.push((start + i, start + found));
                j = found + 1;
            }
            i += 1;
        }
    }
    let tail = (0..end).rev();
    pairs.extend(tail.map(|i| (old.len() - 1 - i, new.len() - 1 - i)));
    pairs
}

#[cfg(test)]
#[path = "shape/tests.rs"]
mod tests;
