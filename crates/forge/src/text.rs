//! Text from outside, made safe to print in a terminal.

/// Characters that reorder or hide the text around them.
fn deceives(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// One line. Breaks and tabs become spaces.
pub fn line(text: &str) -> String {
    let spaced = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c });
    let kept = spaced.filter(|c| !c.is_control() && !deceives(*c));
    kept.collect::<String>().trim().to_owned()
}

/// Several lines. Only line breaks survive, and tabs become spaces.
pub fn block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() || deceives(c) => {}
            c => out.push(c),
        }
    }
    out.trim_end().to_owned()
}

/// A web address that is safe to print, open and store. Anything else is
/// empty, so that a page never offers a link that runs a program.
pub fn address(text: &str) -> String {
    match url::Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host().is_some() => url.into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_reordering_characters_never_reach_the_terminal() {
        let hostile = "a\x1b[2J\r\n\tb\u{9b}31m\u{202e}c\u{200b}한👨‍👩‍👧";
        assert_eq!(line(hostile), "a[2J   b31mc한👨‍👩‍👧");
        assert_eq!(block(hostile), "a[2J\n    b31mc한👨‍👩‍👧");
        assert_eq!(
            address("https://example.org/a b"),
            "https://example.org/a%20b"
        );
        assert_eq!(address("javascript:alert(1)"), "");
        assert_eq!(address("file:///etc/passwd"), "");
    }
}
