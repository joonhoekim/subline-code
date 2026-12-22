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

/// The pattern that matches just this path.
pub fn escape(path: &str) -> String {
    let mut text = String::new();
    for c in path.chars() {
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
        assert!(parse("*.{rs").is_err());
        assert!(parse(&"{a,b}".repeat(12)).is_err());
    }
}
