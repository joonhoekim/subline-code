//! The parts of a replaced line that differ from the line it replaces. Only
//! lines on screen are compared.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Words compared after the common start and end are left out.
const WORDS: usize = 200;

type Ranges = Vec<Range<usize>>;

/// Byte ranges in each line. Both are empty when the lines share too little
/// for the marks to help.
pub fn changed(old: &str, new: &str) -> (Ranges, Ranges) {
    let words = |s: &str| {
        s.split_word_bound_indices()
            .map(|(at, w)| at..at + w.len())
            .collect::<Vec<_>>()
    };
    let (a, b) = (words(old), words(new));
    let same = |i: usize, j: usize| old[a[i].clone()] == new[b[j].clone()];
    let least = a.len().min(b.len());
    let start = (0..least).take_while(|&i| same(i, i)).count();
    let end = (0..least - start)
        .take_while(|&i| same(a.len() - 1 - i, b.len() - 1 - i))
        .count();
    let (rows, columns) = (a.len() - start - end, b.len() - start - end);
    let mut keep = (vec![false; rows], vec![false; columns]);
    if rows <= WORDS && columns <= WORDS {
        // The longest common subsequence, from the end so that the walk below
        // goes forward.
        let mut best = vec![0u16; (rows + 1) * (columns + 1)];
        let at = |i: usize, j: usize| i * (columns + 1) + j;
        for i in (0..rows).rev() {
            for j in (0..columns).rev() {
                best[at(i, j)] = if same(start + i, start + j) {
                    best[at(i + 1, j + 1)] + 1
                } else {
                    best[at(i + 1, j)].max(best[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < rows && j < columns {
            if same(start + i, start + j) {
                (keep.0[i], keep.1[j]) = (true, true);
                (i, j) = (i + 1, j + 1);
            } else if best[at(i + 1, j)] >= best[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let ranges = |words: &[Range<usize>], keep: &[bool], text: &str| {
        let mut out: Ranges = vec![];
        for (word, _) in words[start..].iter().zip(keep).filter(|(_, keep)| !**keep) {
            match out.last_mut() {
                // One space between two changed words belongs to the change.
                Some(last) if text[last.end..word.start].trim().is_empty() => last.end = word.end,
                _ => out.push(word.clone()),
            }
        }
        out
    };
    let marks = (ranges(&a, &keep.0, old), ranges(&b, &keep.1, new));
    let marked = |ranges: &Ranges| ranges.iter().map(Range::len).sum::<usize>();
    let ink = |s: &str| s.trim().len();
    if (marked(&marks.0) + marked(&marks.1)) * 10 > (ink(old) + ink(new)) * 7 {
        return Default::default();
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
        let (a, b) = changed(old, new);
        let cut = |s: &str, r: Ranges| r.into_iter().map(|r| s[r].to_owned()).collect();
        (cut(old, a), cut(new, b))
    }

    #[test]
    fn marks_name_whole_words_and_disappear_when_little_is_common() {
        let words = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            marked("let total = sum(items);", "let count = sum(items, 1);"),
            (words(&["total"]), words(&["count", ", 1"]))
        );
        assert_eq!(
            marked("이 문장은 짧다", "이 문장은 정말 짧다"),
            (vec![], words(&["정말 "]))
        );
        assert_eq!(marked("abc def", "ghi jkl mno"), (vec![], vec![]));
        assert_eq!(marked("same", "same"), (vec![], vec![]));
        assert_eq!(marked("", "x"), (vec![], vec![]));
        let long = |c: &str| format!("start {} end", c.repeat(3000));
        assert_eq!(changed(&long("a "), &long("b ")), (vec![], vec![]));
    }
}
