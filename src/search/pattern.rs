//! The include and exclude fields: patterns separated by commas. A pattern
//! without a slash matches at any depth, and a folder means what is in it.

#[derive(Debug, PartialEq)]
pub struct Glob {
    /// Relative to the worktree, without a slash at either end.
    path: String,
    anywhere: bool,
    /// Also match everything below a folder of that name.
    below: bool,
}

impl Glob {
    pub fn ripgrep(&self) -> String {
        self.text("/")
    }

    pub fn git(&self) -> String {
        self.text("")
    }

    /// Whether a file of the worktree matches. `rg` finds the files. This only
    /// takes out those that a rule such as `!keep.txt` of an ignore file let in.
    pub fn matches(&self, path: &str) -> bool {
        let pattern = self.git();
        let names: Vec<&str> = path.split('/').collect();
        // How many names the pattern read so far can stand for.
        let mut reach = vec![false; names.len() + 1];
        reach[0] = true;
        let mut parts = pattern.split('/').peekable();
        while let Some(part) = parts.next() {
            let mut next = vec![false; reach.len()];
            if part == "**" {
                // At the end it means what is in the folder, not the folder.
                let least = usize::from(parts.peek().is_none());
                if let Some(first) = reach.iter().position(|r| *r) {
                    next.iter_mut().skip(first + least).for_each(|n| *n = true);
                }
            } else {
                for (i, name) in names.iter().enumerate() {
                    next[i + 1] = reach[i] && wild(part, name) == Some(true);
                }
            }
            reach = next;
        }
        reach.last() == Some(&true)
    }

    fn text(&self, root: &str) -> String {
        let start = if self.anywhere { "**/" } else { root };
        let end = if self.below { "/**" } else { "" };
        format!("{start}{}{end}", self.path)
    }
}

pub fn parse(field: &str) -> Result<Vec<Glob>, String> {
    let mut globs = vec![];
    for pattern in split(field, ',') {
        for path in expand(pattern.trim())? {
            let path = path.strip_prefix("./").unwrap_or(&path);
            let anywhere = !path.trim_end_matches('/').contains('/');
            let folder = path.ends_with('/');
            let path = path.trim_matches('/');
            if path.is_empty() {
                continue;
            }
            if path.split('/').any(|part| wild(part, "").is_none()) {
                return Err(format!("This pattern is not complete: {path}"));
            }
            for below in [false, true] {
                if below || !folder {
                    globs.push(Glob {
                        path: path.into(),
                        anywhere,
                        below,
                    });
                }
            }
        }
    }
    Ok(globs)
}

/// Match one name against `*`, `?`, `[a-z]` and escaped characters. None when
/// the pattern is broken, whatever the name.
fn wild(pattern: &str, name: &str) -> Option<bool> {
    let name: Vec<char> = name.chars().collect();
    let mut reach = vec![false; name.len() + 1];
    reach[0] = true;
    let mut rest = pattern.chars();
    while let Some(c) = rest.next() {
        if c == '*' {
            if let Some(first) = reach.iter().position(|r| *r) {
                reach[first..].fill(true);
            }
            continue;
        }
        let mut ranges = vec![];
        let mut inside = true;
        match c {
            '?' => inside = false,
            '\\' => {
                let c = rest.next()?;
                ranges.push((c, c));
            }
            '[' => {
                let mut c = rest.next()?;
                if matches!(c, '!' | '^') {
                    inside = false;
                    c = rest.next()?;
                }
                // A bracket that comes first is a character like others.
                loop {
                    let first = if c == '\\' { rest.next()? } else { c };
                    let mut last = first;
                    let mut ahead = rest.clone();
                    if ahead.next() == Some('-') && !matches!(ahead.next(), Some(']') | None) {
                        rest.next();
                        last = rest.next()?;
                        if last == '\\' {
                            last = rest.next()?;
                        }
                    }
                    if first > last {
                        return None;
                    }
                    ranges.push((first, last));
                    c = rest.next()?;
                    if c == ']' {
                        break;
                    }
                }
            }
            c => ranges.push((c, c)),
        }
        for i in (0..name.len()).rev() {
            let found = ranges.iter().any(|&(a, b)| (a..=b).contains(&name[i]));
            reach[i + 1] = reach[i] && found == inside;
        }
        reach[0] = false;
    }
    reach.last().copied()
}

/// The pattern that matches just this path. Characters that a field cannot hold,
/// and spaces it would drop at its ends, become a question mark.
pub fn escape(path: &str) -> String {
    let mut text = String::new();
    let ends = [Some(0), path.char_indices().last().map(|(i, _)| i)];
    for (i, c) in path.char_indices() {
        if c.is_control() || c == ' ' && ends.contains(&Some(i)) {
            text.push('?');
            continue;
        }
        if "*?[]{}\\,".contains(c) {
            text.push('\\');
        }
        text.push(c);
    }
    text
}

/// Split outside braces and leave escaped characters alone.
fn split(text: &str, at: char) -> Vec<&str> {
    let (mut parts, mut start, mut depth, mut escaped) = (vec![], 0, 0, false);
    for (i, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth -= 1,
            c if c == at && depth <= 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// Write out `{a,b}`, which Git does not know.
fn expand(pattern: &str) -> Result<Vec<String>, String> {
    let mut depth = 0;
    let (mut open, mut close, mut escaped) = (None, None, false);
    for (i, c) in pattern.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => {
                open.get_or_insert(i);
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(open) = open else {
        return Ok(vec![pattern.into()]);
    };
    let close = close.ok_or_else(|| format!("Close the brace in {pattern}"))?;
    let mut result = vec![];
    for part in split(&pattern[open + 1..close], ',') {
        let whole = format!("{}{part}{}", &pattern[..open], &pattern[close + 1..]);
        result.extend(expand(&whole)?);
        if result.len() > 100 {
            return Err(format!("Too many alternatives in {pattern}"));
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_split_at_commas_outside_braces_and_reach_into_folders() {
        let texts = |field: &str| {
            let globs = parse(field).unwrap();
            globs.iter().map(Glob::git).collect::<Vec<_>>()
        };
        assert_eq!(
            texts(" *.{rs,ts}, ./src/ui/ ,,"),
            [
                "**/*.rs",
                "**/*.rs/**",
                "**/*.ts",
                "**/*.ts/**",
                "src/ui/**"
            ]
        );
        assert_eq!(texts("/a"), ["a", "a/**"]);
        assert_eq!(texts("target/"), ["**/target/**"]);
        assert_eq!(parse("a/b").unwrap()[0].ripgrep(), "/a/b");
        assert_eq!(texts(&escape("a,{b}/[c]"))[0], "a\\,\\{b\\}/\\[c\\]");
        assert_eq!(texts(&escape(" a\nb "))[0], "**/?a?b?");
        for broken in ["*.{rs", "[a", "src/[z-a]", "a\\"] {
            assert!(parse(broken).is_err(), "{broken}");
        }
        assert!(parse(&"{a,b}".repeat(12)).is_err());
    }
    #[test]
    fn a_path_matches_as_the_search_programs_read_the_pattern() {
        for (field, yes, no) in [
            ("*.rs", &["a.rs", "x/y/.rs"][..], &["a.rs.txt", "a.r"][..]),
            ("src", &["src", "src/a", "x/src/a/b"], &["srca", "a.src/b"]),
            ("src/", &["src/a", "x/src/b"], &["src", "x/src"]),
            ("src/ui", &["src/ui", "src/ui/a"], &["x/src/ui/a"]),
            ("a/**/b", &["a/b", "a/x/y/b", "a/b/c"], &["b", "a/xb"]),
            ("/a*c?", &["abcd", "acd"], &["x/abcd", "ac", "a/cd"]),
            ("[!a-c]x[]-]", &["dx]", "한x-"], &["ax]", "dxy"]),
            ("a\\*b", &["a*b"], &["axb"]),
        ] {
            let globs = parse(field).unwrap();
            let matches = |path: &&str| globs.iter().any(|g| g.matches(path));
            assert!(yes.iter().all(matches), "{field}");
            assert!(!no.iter().any(matches), "{field}");
        }
        // Many stars do not multiply the work.
        let deep = "a/".repeat(200) + "b";
        let globs = parse(&format!("/{}c", "**/".repeat(300))).unwrap();
        assert!(!globs[0].matches(&deep));
        assert_eq!(wild(&"*a".repeat(400), &"a".repeat(255)), Some(false));
    }
}
