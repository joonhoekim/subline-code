//! Find lines again after the text around them was edited. The reading
//! position of a diff and review notes both follow their code this way.

/// Lines kept from above and below.
pub const CONTEXT: usize = 3;

pub struct Place<'a> {
    pub code: &'a [&'a str],
    /// The nearest line is last above and first below.
    pub above: &'a [&'a str],
    pub below: &'a [&'a str],
    /// The former index of the first line.
    pub at: usize,
}

impl Place<'_> {
    /// The index of the first line in `text`. Lines that changed only in
    /// their indentation still count when no exact copy is left.
    pub fn find(&self, text: &[&str]) -> Option<usize> {
        let (first, rest) = self.code.split_first()?;
        if text.get(self.at..self.at + self.code.len()) == Some(self.code)
            && self.score(text, self.at) == self.most()
        {
            return Some(self.at);
        }
        let ink = |s: &&str| s.chars().filter(|c| c.is_alphanumeric()).count();
        // A lone bracket is everywhere. Without its surroundings it could be
        // any of them.
        let weak = self.code.iter().map(ink).sum::<usize>() < 4;
        for same in [(|a, b| a == b) as fn(&str, &str) -> bool, |a, b| {
            a.trim() == b.trim()
        }] {
            let found = (0..text.len())
                .filter(|&i| same(text[i], first))
                .filter(|&i| {
                    let next = text.get(i + 1..i + 1 + rest.len());
                    next.is_some_and(|next| next.iter().zip(rest).all(|(a, b)| same(a, b)))
                })
                .map(|i| (self.score(text, i), std::cmp::Reverse(i.abs_diff(self.at))))
                .filter(|(score, distance)| !weak || *score > 0 || distance.0 == 0)
                .max();
            if let Some((score, distance)) = found {
                let at = [
                    self.at.checked_sub(distance.0),
                    self.at.checked_add(distance.0),
                ];
                return at.into_iter().flatten().find(|&i| {
                    let lines = text.get(i..i + self.code.len());
                    self.score(text, i) == score
                        && lines.is_some_and(|l| l.iter().zip(self.code).all(|(a, b)| same(a, b)))
                });
            }
        }
        None
    }

    fn most(&self) -> usize {
        let sum = |n: usize| (0..n.min(CONTEXT)).map(|i| CONTEXT - i).sum::<usize>();
        sum(self.above.len()) + sum(self.below.len())
    }

    /// Nearer lines count more.
    fn score(&self, text: &[&str], at: usize) -> usize {
        let same = |i: Option<usize>, line: &&str| {
            i.and_then(|i| text.get(i))
                .is_some_and(|t| t.trim() == line.trim())
        };
        let above = self.above.iter().rev().take(CONTEXT).enumerate();
        let below = self.below.iter().take(CONTEXT).enumerate();
        above
            .filter(|(i, line)| same(at.checked_sub(i + 1), line))
            .chain(below.filter(|(i, line)| same(Some(at + self.code.len() + i), line)))
            .map(|(i, _)| CONTEXT - i)
            .sum()
    }
}

/// The index in `new` of what was line `at` of `old`, or of the nearest line
/// that is still there.
pub fn line(old: &[&str], at: usize, new: &[&str]) -> Option<usize> {
    const TRIES: usize = 60;
    let below = (at..old.len()).take(TRIES);
    let above = (0..at).rev().take(TRIES);
    below.chain(above).find_map(|i| {
        let place = Place {
            code: &old[i..=i],
            above: &old[i.saturating_sub(CONTEXT)..i],
            below: &old[i + 1..old.len().min(i + 1 + CONTEXT)],
            at: i,
        };
        let found = place.find(new)?;
        Some(if i < at { found + 1 } else { found }.min(new.len() - 1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, at: usize, count: usize, edited: &str) -> Option<usize> {
        let text: Vec<_> = text.split(' ').collect();
        let edited: Vec<_> = edited.split(' ').collect();
        Place {
            code: &text[at..at + count],
            above: &text[at.saturating_sub(CONTEXT)..at],
            below: &text[at + count..text.len().min(at + count + CONTEXT)],
            at,
        }
        .find(&edited)
    }

    #[test]
    fn code_is_found_by_its_text_and_repeated_code_by_its_surroundings() {
        assert_eq!(
            find("alpha beta gamma", 1, 1, "x y alpha beta gamma"),
            Some(3)
        );
        assert_eq!(find("alpha beta gamma", 1, 1, "alpha gamma"), None);
        assert_eq!(
            find(
                "alpha same one same two",
                3,
                1,
                "same alpha same one same two"
            ),
            Some(4)
        );
        assert_eq!(
            find(
                "alpha same one same two",
                1,
                1,
                "x x alpha same one same two"
            ),
            Some(3)
        );
        assert_eq!(find("aaaa bbbb cccc", 0, 2, "aaaa cccc aaaa bbbb"), Some(2));
        assert_eq!(find("one } two }", 3, 1, "} x y z"), None);
        assert_eq!(find("one } two }", 3, 1, "} one } three two }"), Some(5));
        assert_eq!(find("a", 0, 1, ""), None);
        let place = Place {
            code: &["\tif ready {"],
            above: &[],
            below: &[],
            at: 9,
        };
        assert_eq!(place.find(&["x", "        if ready {"]), Some(1));
        assert_eq!(place.find(&["    if ready {", "\tif ready {"]), Some(1));
    }

    #[test]
    fn a_position_moves_to_the_nearest_line_that_is_left() {
        let old = ["alpha", "beta", "gamma", "delta"];
        assert_eq!(line(&old, 1, &["new", "alpha", "beta"]), Some(2));
        assert_eq!(line(&old, 1, &["alpha", "gamma", "delta"]), Some(1));
        assert_eq!(line(&old, 3, &["alpha", "beta", "x"]), Some(2));
        assert_eq!(line(&old, 3, &["other"]), None);
        assert_eq!(line(&old, 0, &[]), None);
    }
}
