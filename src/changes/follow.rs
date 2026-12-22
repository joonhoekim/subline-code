//! Find lines again after the text around them was edited. The reading
//! position of a diff and review notes both follow their code this way.

use std::collections::HashMap;

/// Lines kept from above and below.
pub const CONTEXT: usize = 3;

/// Lines to search, with an index. A large file is searched for many lines.
pub struct Text<'a> {
    lines: Vec<&'a str>,
    /// Where each line is, by its text without the spaces around it.
    at: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Text<'a> {
    pub fn new(lines: Vec<&'a str>) -> Self {
        let mut at: HashMap<_, Vec<_>> = HashMap::new();
        for (i, line) in lines.iter().enumerate() {
            at.entry(line.trim()).or_default().push(i);
        }
        Self { lines, at }
    }

    pub fn lines(&self) -> &[&'a str] {
        &self.lines
    }

    fn places(&self, line: &str) -> &[usize] {
        self.at.get(line.trim()).map_or(&[], Vec::as_slice)
    }
}

pub struct Place<'a> {
    pub code: &'a [&'a str],
    /// The nearest line is last above and first below.
    pub above: &'a [&'a str],
    pub below: &'a [&'a str],
    /// The former index of the first line.
    pub at: usize,
    /// The same code also stood elsewhere, so finding it once proves nothing.
    pub repeated: bool,
}

fn ink(line: &str) -> usize {
    line.chars().filter(|c| c.is_alphanumeric()).count()
}

impl Place<'_> {
    /// The index of the first line in `text`. Lines that changed only in
    /// their indentation still count when no exact copy is left. The same
    /// code in another place is not taken for it: some line nearby has to say
    /// so, unless there was only ever one.
    pub fn find(&self, text: &Text) -> Option<usize> {
        let first = self.code.first()?;
        let same = |a: &[&str], b: &[&str]| a == b;
        let alike = |a: &[&str], b: &[&str]| a.iter().zip(b).all(|(a, b)| a.trim() == b.trim());
        let code = |at: usize| text.lines.get(at..at + self.code.len());
        if code(self.at).is_some_and(|c| same(c, self.code))
            && self.score(text, self.at) * 2 >= self.most()
        {
            return Some(self.at);
        }
        // A lone bracket is everywhere, also when only one is left.
        let telling = self.code.iter().map(|l| ink(l)).sum::<usize>() >= 4;
        for equal in [same as fn(&[&str], &[&str]) -> bool, alike] {
            let found: Vec<_> = text
                .places(first)
                .iter()
                .copied()
                .filter(|&i| code(i).is_some_and(|c| equal(c, self.code)))
                .collect();
            let only = telling && !self.repeated && found.len() == 1;
            let best = found
                .iter()
                .filter(|&&i| only || i == self.at || self.is_known(text, i))
                .max_by_key(|&&i| {
                    let distance = i.abs_diff(self.at);
                    (self.score(text, i), std::cmp::Reverse((distance, i)))
                });
            if best.is_some() || !found.is_empty() {
                return best.copied();
            }
        }
        None
    }

    fn most(&self) -> usize {
        let sum = |n: usize| (0..n.min(CONTEXT)).map(|i| CONTEXT - i).sum::<usize>();
        sum(self.above.len()) + sum(self.below.len())
    }

    /// The lines around that are still there, with their distance.
    fn around(&self, text: &Text, at: usize) -> impl Iterator<Item = (usize, &str)> {
        let above = self.above.iter().rev().take(CONTEXT).enumerate();
        let above = above.map(move |(i, line)| (i, *line, at.checked_sub(i + 1)));
        let below = self.below.iter().take(CONTEXT).enumerate();
        let below = below.map(move |(i, line)| (i, *line, Some(at + self.code.len() + i)));
        above.chain(below).filter_map(|(i, line, at)| {
            let there = text.lines.get(at?)?;
            (there.trim() == line.trim()).then_some((i, line))
        })
    }

    /// Nearer lines count more.
    fn score(&self, text: &Text, at: usize) -> usize {
        self.around(text, at).map(|(i, _)| CONTEXT - i).sum()
    }

    /// Whether the surroundings are those of this code and not the brackets
    /// and blank lines that stand around any other.
    fn is_known(&self, text: &Text, at: usize) -> bool {
        let words = |line: &str| ink(line) > 0;
        self.around(text, at)
            .any(|(_, line)| words(line) && text.places(line).len() == 1)
            || self.score(text, at) == self.most()
                && self.around(text, at).any(|(_, line)| words(line))
    }

    /// Whether the code stands anywhere else than at `at`.
    pub fn is_repeated(&self, text: &Text, at: usize) -> bool {
        let first = self.code.first().map_or(&[][..], |l| text.places(l));
        first.iter().any(|&i| {
            let lines = text.lines.get(i..i + self.code.len());
            i != at
                && lines.is_some_and(|l| l.iter().zip(self.code).all(|(a, b)| a.trim() == b.trim()))
        })
    }
}

/// The index in `new` of what was line `at` of `old`, or of the nearest line
/// that is still there.
pub fn line(old: &[&str], at: usize, new: &Text) -> Option<usize> {
    const TRIES: usize = 60;
    let below = (at..old.len()).take(TRIES);
    let above = (0..at).rev().take(TRIES);
    below.chain(above).find_map(|i| {
        let place = Place {
            code: &old[i..=i],
            above: &old[i.saturating_sub(CONTEXT)..i],
            below: &old[i + 1..old.len().min(i + 1 + CONTEXT)],
            at: i,
            repeated: false,
        };
        let found = place.find(new)?;
        Some(if i < at { found + 1 } else { found }.min(new.lines.len() - 1))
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
            repeated: false,
        }
        .find(&Text::new(edited))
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
            repeated: false,
        };
        let find = |lines: &[&'static str]| place.find(&Text::new(lines.to_vec()));
        assert_eq!(find(&["x", "        if ready {"]), Some(1));
        assert_eq!(find(&["    if ready {", "\tif ready {"]), Some(1));
    }

    #[test]
    fn a_position_moves_to_the_nearest_line_that_is_left() {
        let old = ["alpha", "beta", "gamma", "delta"];
        let line = |old: &[&str], at, new: &[&str]| line(old, at, &Text::new(new.to_vec()));
        assert_eq!(line(&old, 1, &["new", "alpha", "beta"]), Some(2));
        assert_eq!(line(&old, 1, &["alpha", "gamma", "delta"]), Some(1));
        assert_eq!(line(&old, 3, &["alpha", "beta", "x"]), Some(2));
        assert_eq!(line(&old, 3, &["other"]), None);
        assert_eq!(line(&old, 0, &[]), None);
    }

    #[test]
    fn the_same_code_elsewhere_is_not_taken_for_code_that_is_gone() {
        let text = |s: &'static str| s.split('|').collect::<Vec<_>>();
        let old = text("fn a() {|    return None;|}||fn b() {|    return None;|}");
        let place = |at: usize, count: usize| Place {
            code: &old[at..at + count],
            above: &old[at.saturating_sub(CONTEXT)..at],
            below: &old[at + count..old.len().min(at + count + CONTEXT)],
            at,
            repeated: true,
        };
        let find = |place: Place, s| place.find(&Text::new(text(s)));
        assert!(place(1, 1).is_repeated(&Text::new(old.clone()), 1));
        assert!(!place(0, 1).is_repeated(&Text::new(old.clone()), 0));
        let gone = "fn a() {|}||fn b() {|    return None;|}";
        assert_eq!(find(place(1, 1), gone), None);
        assert_eq!(find(place(5, 1), gone), Some(4));
        // Neither the bracket of another function.
        assert_eq!(find(place(2, 1), "use x;|fn b() {|    y();|}||z"), None);
        // An edit next to it does not send it to an exact copy.
        let old = text("a();|same();|b();|c();|a();|same();|b();|c();");
        let twin = Place {
            code: &old[1..2],
            above: &old[..1],
            below: &old[2..5],
            at: 1,
            repeated: true,
        };
        let edited = "a();|same();|b();|new();|a();|same();|b();|c();|a();";
        assert_eq!(find(twin, edited), Some(1));
    }
}
