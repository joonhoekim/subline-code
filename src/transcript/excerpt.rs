//! Parts of a record for commands and briefs, which have no view to scroll.
use super::{
    Kind,
    reader::{Line, Record, asks},
    whole,
};
use std::{io, path::Path};

/// The most that is read of a record of lines at once.
const BYTES: u64 = 8 * 1024 * 1024;

fn enough(lines: &[Line], turns: usize) -> bool {
    let asked = lines
        .iter()
        .filter(|l| l.events.as_deref().is_some_and(asks));
    asked.count() >= turns
}

/// From a line or a message on, until there are so many turns of the user.
/// True when the record goes on.
pub fn from(path: &Path, kind: Kind, at: u64, turns: usize) -> io::Result<(Vec<Line>, bool)> {
    let mut all = vec![];
    if kind.whole() {
        let (_, lines) = whole::lines(path, kind)?;
        all.extend(lines.into_iter().filter(|l| l.at >= at));
    } else {
        let mut record = Record::open(path)?;
        let (end, mut next) = (record.complete()?, at);
        while next < end && next - at < BYTES && !enough(&all, turns + 1) {
            let (reached, lines) = record.newer(next, kind.format())?;
            if reached <= next {
                break;
            }
            next = reached;
            all.extend(lines);
        }
        if next < end {
            return Ok((all, true));
        }
    }
    Ok((all, false))
}

/// The last turns, or as much as is read at once. True when there is more
/// above.
pub fn last(path: &Path, kind: Kind, turns: usize) -> io::Result<(Vec<Line>, bool)> {
    if kind.whole() {
        return Ok((whole::lines(path, kind)?.1, false));
    }
    let mut record = Record::open(path)?;
    let end = record.complete()?;
    let (mut all, mut start) = (vec![], end);
    while start > 0 && end - start < BYTES && !enough(&all, turns) {
        let (reached, mut lines) = record.older(start, kind.format())?;
        if reached >= start {
            break;
        }
        start = reached;
        lines.append(&mut all);
        all = lines;
    }
    Ok((all, start > 0))
}
