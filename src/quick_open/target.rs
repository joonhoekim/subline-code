//! What a person typed or pasted: a name, a path, or a line of compiler output
//! that starts with one.
use crate::files::{Column, Place};

#[derive(Debug, PartialEq)]
pub struct Target {
    pub path: String,
    pub place: Option<Place>,
}

impl Target {
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        let text = text.strip_prefix("--> ").unwrap_or(text).trim_start();
        let text = text.strip_prefix("file://").unwrap_or(text);
        python(text)
            .or_else(|| suffix(text))
            .unwrap_or_else(|| Self {
                path: unquote(text).to_owned(),
                place: None,
            })
    }

    /// The line of a paste to use: the first that names a place, or the first.
    pub fn line(paste: &str) -> &str {
        let mut lines = paste.lines().filter(|l| !l.trim().is_empty()).take(200);
        let first = lines.clone().next().unwrap_or_default();
        lines
            .find(|l| Self::parse(l).place.is_some())
            .unwrap_or(first)
    }
}

fn place(line: usize, column: Option<usize>) -> Option<Place> {
    Some(Place {
        line: line.saturating_sub(1),
        column: column.map_or(Column::Whole, |c| Column::Character(c.saturating_sub(1))),
    })
}

fn unquote(text: &str) -> &str {
    text.trim_matches(['"', '\'', '`'])
}

fn number(text: &str) -> Option<(usize, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    Some((text[..end].parse().ok()?, &text[end..]))
}

/// `File "a.py", line 3`
fn python(text: &str) -> Option<Target> {
    let (path, rest) = text.strip_prefix("File \"")?.split_once("\", line ")?;
    Some(Target {
        path: path.into(),
        place: place(number(rest)?.0, None),
    })
}

/// `a.rs:3`, `a.rs:3:5: error` or `a.ts(3,5): error`
fn suffix(text: &str) -> Option<Target> {
    for (at, open) in text.match_indices([':', '(']) {
        let Some((line, rest)) = number(&text[at + 1..]) else {
            continue;
        };
        let (separator, close) = if open == ":" { (':', "") } else { (',', ")") };
        let column = rest.strip_prefix(separator).and_then(number);
        let (column, rest) = column.map_or((None, rest), |(n, rest)| (Some(n), rest));
        // A name such as `a:3b` has no line number.
        if rest.starts_with(char::is_alphanumeric) || !rest.starts_with(close) {
            continue;
        }
        let path = unquote(&text[..at]);
        if !path.is_empty() {
            return Some(Target {
                path: path.into(),
                place: place(line, column),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_come_from_what_compilers_print() {
        for (text, path, at) in [
            ("src/a.rs", "src/a.rs", None),
            ("main 2", "main 2", None),
            ("src/a.rs:12", "src/a.rs", Some((11, None))),
            ("src/a.rs:12:", "src/a.rs", Some((11, None))),
            ("src/a.rs:12:5: error: x:3", "src/a.rs", Some((11, Some(4)))),
            ("  --> src/a.rs:12:5", "src/a.rs", Some((11, Some(4)))),
            ("src/a.ts(3,7): error TS1", "src/a.ts", Some((2, Some(6)))),
            (
                "  File \"/w/a.py\", line 3, in f",
                "/w/a.py",
                Some((2, None)),
            ),
            ("`한글 이름.md:0`", "한글 이름.md", Some((0, None))),
            ("a:3b", "a:3b", None),
            (":12", ":12", None),
            (
                "a:99999999999999999999999",
                "a:99999999999999999999999",
                None,
            ),
        ] {
            let target = Target::parse(text);
            assert_eq!(target.path, path, "{text}");
            let expected = at.map(|(line, column)| Place {
                line,
                column: column.map_or(Column::Whole, Column::Character),
            });
            assert_eq!(target.place, expected, "{text}");
        }
        let output = "\nerror[E0308]: mismatched types\n  --> src/a.rs:12:5\n   |\n";
        assert_eq!(Target::line(output), "  --> src/a.rs:12:5");
        assert_eq!(Target::line("\nname\nother"), "name");
    }
}
