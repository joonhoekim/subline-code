//! Comparing two texts by lines, and joining two changes of the same text.
use std::{borrow::Cow, ops::Range};

/// Lines `old` of one text became lines `new` of the other.
#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// More differences than this are shown as one. The work grows with the square.
const MOST: usize = 1500;

pub fn diff<S: AsRef<str>, T: AsRef<str>>(old: &[S], new: &[T]) -> Vec<Hunk> {
    let same = |a: usize, b: usize| old[a].as_ref() == new[b].as_ref();
    let most = old.len().min(new.len());
    let head = (0..most).take_while(|&i| same(i, i)).count();
    let tail = (0..most - head)
        .take_while(|&i| same(old.len() - 1 - i, new.len() - 1 - i))
        .count();
    let (n, m) = (old.len() - head - tail, new.len() - head - tail);
    if n + m == 0 {
        return vec![];
    }
    let whole = Hunk {
        old: head..head + n,
        new: head..head + m,
    };
    if n == 0 || m == 0 {
        return vec![whole];
    }
    // The shortest way from one text to the other, by diagonals.
    let limit = (n + m).min(MOST) as isize;
    let mut reach = vec![0isize; 2 * limit as usize + 3];
    let at = |k: isize| (k + limit + 1) as usize;
    let mut trace: Vec<Vec<isize>> = vec![];
    let (n, m) = (n as isize, m as isize);
    let down = |reach: &[isize], k: isize, d: isize| {
        k == -d || k != d && reach[at(k - 1)] < reach[at(k + 1)]
    };
    let mut found = false;
    'search: for d in 0..=limit {
        trace.push(reach[at(-d - 1)..=at(d + 1)].to_vec());
        for k in (-d..=d).step_by(2) {
            let mut x = if down(&reach, k, d) {
                reach[at(k + 1)]
            } else {
                reach[at(k - 1)] + 1
            };
            while x < n
                && x - k < m
                && x - k >= 0
                && same(head + x as usize, head + (x - k) as usize)
            {
                x += 1;
            }
            reach[at(k)] = x;
            if x >= n && x - k >= m {
                found = true;
                break 'search;
            }
        }
    }
    if !found {
        return vec![whole];
    }
    // Walk back and note which lines are the same.
    let (mut x, mut y) = (n, m);
    let mut hunks: Vec<Hunk> = vec![];
    for (d, saved) in trace.iter().enumerate().rev() {
        let d = d as isize;
        let k = x - y;
        let get = |k: isize| saved[(k + d + 1) as usize];
        let down = k == -d || k != d && get(k - 1) < get(k + 1);
        let (px, py) = if d == 0 {
            break;
        } else if down {
            (get(k + 1), get(k + 1) - k - 1)
        } else {
            (get(k - 1), get(k - 1) - k + 1)
        };
        let (ex, ey) = if down { (px, py + 1) } else { (px + 1, py) };
        let (px, py, ex, ey) = (px as usize, py as usize, ex as usize, ey as usize);
        match hunks.last_mut() {
            Some(last) if last.old.start == head + ex && last.new.start == head + ey => {
                last.old.start = head + px;
                last.new.start = head + py;
            }
            _ => hunks.push(Hunk {
                old: head + px..head + ex,
                new: head + py..head + ey,
            }),
        }
        (x, y) = (px as isize, py as isize);
    }
    hunks.reverse();
    hunks
}

#[derive(Debug, PartialEq)]
pub struct Merged {
    pub lines: Vec<String>,
    /// Lines of the result that both changed in different ways. They hold the
    /// first text's version.
    pub overlaps: Vec<Range<usize>>,
}

/// Apply what both changed. Where the changes touch, `mine` stays.
pub fn merge(base: &[String], mine: &[String], theirs: &[String]) -> Merged {
    let (a, b) = (diff(base, mine), diff(base, theirs));
    let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
    let mut out = Merged {
        lines: vec![],
        overlaps: vec![],
    };
    let (mut at, mut from_mine, mut from_theirs) = (0, 0, 0);
    loop {
        let start = match (a.peek(), b.peek()) {
            (Some(a), Some(b)) => a.old.start.min(b.old.start),
            (Some(h), None) | (None, Some(h)) => h.old.start,
            (None, None) => break,
        };
        out.lines.extend_from_slice(&base[at..start]);
        from_mine += start - at;
        from_theirs += start - at;
        // Everything that touches belongs together.
        let mut end = start;
        let (mut grown_a, mut grown_b) = (0isize, 0isize);
        let (mut any_a, mut any_b) = (false, false);
        loop {
            if let Some(h) = a.next_if(|h| h.old.start <= end) {
                end = end.max(h.old.end);
                grown_a += h.new.len() as isize - h.old.len() as isize;
                any_a = true;
            } else if let Some(h) = b.next_if(|h| h.old.start <= end) {
                end = end.max(h.old.end);
                grown_b += h.new.len() as isize - h.old.len() as isize;
                any_b = true;
            } else {
                break;
            }
        }
        let part =
            |from: usize, grown: isize| from..(from + end - start).saturating_add_signed(grown);
        let (own, other) = (part(from_mine, grown_a), part(from_theirs, grown_b));
        let (ours, disk) = (&mine[own.clone()], &theirs[other.clone()]);
        let first = out.lines.len();
        out.lines.extend_from_slice(if any_a { ours } else { disk });
        if any_a && any_b && ours != disk {
            out.overlaps.push(first..out.lines.len());
        }
        (at, from_mine, from_theirs) = (end, own.end, other.end);
    }
    out.lines.extend_from_slice(&base[at..]);
    out
}

/// One row of a comparison.
#[derive(Debug, PartialEq)]
pub enum Row<'a> {
    /// Lines that are the same and left out.
    Gap(usize),
    /// A line of the new text by its number.
    Same(usize, Cow<'a, str>),
    Old(usize, Cow<'a, str>),
    New(usize, Cow<'a, str>),
}

/// The differences with a few lines around each.
pub fn rows<'a, S: AsRef<str>>(old: &'a [S], new: &'a [S]) -> Vec<Row<'a>> {
    const AROUND: usize = 3;
    let mut rows = vec![];
    let mut at = 0;
    let hunks = diff(old, new);
    let same = |rows: &mut Vec<Row<'a>>, range: Range<usize>| {
        rows.extend(range.map(|i| Row::Same(i, new[i].as_ref().into())));
    };
    for (i, hunk) in hunks.iter().enumerate() {
        let before = if i == 0 { 0 } else { AROUND };
        let (until, from) = (at + before, hunk.new.start.saturating_sub(AROUND));
        if until < from {
            same(&mut rows, at..until);
            rows.push(Row::Gap(from - until));
            same(&mut rows, from..hunk.new.start);
        } else {
            same(&mut rows, at..hunk.new.start);
        }
        rows.extend(
            hunk.old
                .clone()
                .map(|i| Row::Old(i, old[i].as_ref().into())),
        );
        rows.extend(
            hunk.new
                .clone()
                .map(|i| Row::New(i, new[i].as_ref().into())),
        );
        at = hunk.new.end;
    }
    if !hunks.is_empty() {
        let until = (at + AROUND).min(new.len());
        same(&mut rows, at..until);
        if until < new.len() {
            rows.push(Row::Gap(new.len() - until));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn joined(m: &Merged) -> String {
        m.lines.join(" ")
    }

    /// A small repeatable source of numbers.
    fn random(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 8) as usize
    }

    #[test]
    fn a_difference_turns_one_text_into_the_other() {
        let mut seed = 7;
        for _ in 0..3000 {
            let mut text = |most: usize| -> Vec<String> {
                let count = random(&mut seed) % most;
                (0..count)
                    .map(|_| (random(&mut seed) % 4).to_string())
                    .collect()
            };
            let (a, b) = (text(14), text(14));
            let (mut out, mut at) = (vec![], 0);
            let hunks = diff(&a, &b);
            for h in &hunks {
                out.extend_from_slice(&a[at..h.old.start]);
                assert_eq!(out.len(), h.new.start, "{a:?} {b:?} {hunks:?}");
                out.extend_from_slice(&b[h.new.clone()]);
                at = h.old.end;
            }
            out.extend_from_slice(&a[at..]);
            assert_eq!(out, b);
            // Merging with a side that did nothing gives the other side.
            for (mine, theirs) in [(&a, &b), (&b, &a)] {
                let merged = merge(&a, mine, theirs);
                assert_eq!((&merged.lines, merged.overlaps.len()), (&b, 0));
            }
        }
    }

    #[test]
    fn changes_apart_are_joined_and_touching_ones_keep_mine() {
        let base = lines("a b c d e f g h");
        let mine = lines("a B c d e f g h i");
        let theirs = lines("x a b c d E f h");
        let both = merge(&base, &mine, &theirs);
        assert_eq!(joined(&both), "x a B c d E f h i");
        // The same end was changed by both: g went and i came.
        let mine = lines("a b c 1 e f g h");
        let theirs = lines("a b c 2 e f g H");
        let both = merge(&base, &mine, &theirs);
        assert_eq!(joined(&both), "a b c 1 e f g H");
        assert_eq!(both.overlaps, vec![3..4]);
        let same = merge(&base, &mine, &mine);
        assert_eq!((joined(&same), same.overlaps.len()), (mine.join(" "), 0));
    }

    #[test]
    fn a_comparison_leaves_out_what_is_far_from_a_change() {
        let old: Vec<String> = (0..40).map(|i| i.to_string()).collect();
        let mut new = old.clone();
        new[20] = "x".into();
        let rows = rows(&old, &new);
        assert_eq!(rows[0], Row::Gap(17));
        assert_eq!(rows[4], Row::Old(20, "20".into()));
        assert_eq!(rows[5], Row::New(20, "x".into()));
        assert_eq!(rows.last(), Some(&Row::Gap(16)));
        assert!(super::rows(&old, &old).is_empty());
    }

    #[test]
    fn texts_with_nothing_in_common_take_little_time() {
        let a: Vec<String> = (0..20_000).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..20_000).map(|i| format!("b{i}")).collect();
        assert_eq!(diff(&a, &b).len(), 1);
    }
}
