//! Key names and what the browser needs to know about each.
use anyhow::{Result, bail, ensure};

pub(super) struct Key {
    pub key: String,
    pub code: String,
    /// The Windows virtual key code, which pages see as `keyCode`.
    pub number: u32,
    pub text: Option<String>,
}

const NAMED: &[(&str, u32, Option<&str>)] = &[
    ("Enter", 13, Some("\r")),
    ("Tab", 9, None),
    ("Escape", 27, None),
    ("Backspace", 8, None),
    ("Delete", 46, None),
    ("Insert", 45, None),
    ("Home", 36, None),
    ("End", 35, None),
    ("PageUp", 33, None),
    ("PageDown", 34, None),
    ("ArrowLeft", 37, None),
    ("ArrowUp", 38, None),
    ("ArrowRight", 39, None),
    ("ArrowDown", 40, None),
    ("Space", 32, Some(" ")),
    ("ContextMenu", 93, None),
];

const PUNCTUATION: &[(char, char, &str, u32)] = &[
    ('`', '~', "Backquote", 192),
    ('-', '_', "Minus", 189),
    ('=', '+', "Equal", 187),
    ('[', '{', "BracketLeft", 219),
    (']', '}', "BracketRight", 221),
    ('\\', '|', "Backslash", 220),
    (';', ':', "Semicolon", 186),
    ('\'', '"', "Quote", 222),
    (',', '<', "Comma", 188),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
];

pub(super) const SHIFT: u32 = 8;

/// The key on a US keyboard that types this character, and whether with Shift.
pub(super) fn typed(c: char) -> Option<(Key, bool)> {
    let (code, number, shift) = match c {
        '\n' | '\r' => return named("Enter").map(|k| (k, false)),
        '\t' => return named("Tab").map(|k| (k, false)),
        ' ' => return named("Space").map(|k| (k, false)),
        'a'..='z' | 'A'..='Z' => {
            let upper = c.to_ascii_uppercase();
            (format!("Key{upper}"), upper as u32, c.is_ascii_uppercase())
        }
        '0'..='9' => (format!("Digit{c}"), c as u32, false),
        _ => {
            if let Some(i) = ")!@#$%^&*(".find(c) {
                (format!("Digit{i}"), 48 + i as u32, true)
            } else {
                let &(plain, _, code, number) =
                    PUNCTUATION.iter().find(|(a, b, ..)| *a == c || *b == c)?;
                (code.to_owned(), number, plain != c)
            }
        }
    };
    let key = Key {
        key: c.to_string(),
        code,
        number,
        text: Some(c.to_string()),
    };
    Some((key, shift))
}

fn named(name: &str) -> Option<Key> {
    let lower = name.to_ascii_lowercase();
    let short = match lower.as_str() {
        "esc" => "escape",
        "return" => "enter",
        "del" => "delete",
        "left" | "right" | "up" | "down" => &format!("arrow{lower}"),
        s => s,
    };
    if let Some(n) = short.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=12).contains(&n)
    {
        return Some(Key {
            key: format!("F{n}"),
            code: format!("F{n}"),
            number: 111 + n,
            text: None,
        });
    }
    let (name, number, text) = NAMED.iter().find(|(n, ..)| n.eq_ignore_ascii_case(short))?;
    Some(Key {
        key: if *name == "Space" { " " } else { name }.to_string(),
        code: name.to_string(),
        number: *number,
        text: text.map(str::to_owned),
    })
}

/// `Control+Shift+K` as a key and the modifiers held with it.
pub(super) fn parse(chord: &str) -> Result<(Key, u32)> {
    let mut held = 0;
    let mut rest = chord;
    // The last part may itself be a plus sign.
    while let Some((word, tail)) = rest
        .split_once('+')
        .filter(|(w, t)| !w.is_empty() && !t.is_empty())
    {
        held |= match word.to_ascii_lowercase().as_str() {
            "alt" | "option" => 1,
            "control" | "ctrl" => 2,
            "meta" | "cmd" | "command" | "super" => 4,
            "shift" => SHIFT,
            _ => bail!("unknown modifier {word:?}. Use Control, Shift, Alt or Meta"),
        };
        rest = tail;
    }
    let mut chars = rest.chars();
    let mut key = match (chars.next(), chars.next()) {
        (Some(c), None) => match typed(c) {
            Some((mut key, shift)) => {
                if held & SHIFT != 0 && c.is_ascii_lowercase() {
                    key.key = c.to_ascii_uppercase().to_string();
                    key.text = Some(key.key.clone());
                }
                if shift {
                    held |= SHIFT;
                }
                key
            }
            None => {
                ensure!(held == 0, "{c:?} has no key of its own. Use type for text");
                Key {
                    key: c.to_string(),
                    code: String::new(),
                    number: 0,
                    text: Some(c.to_string()),
                }
            }
        },
        _ => match named(rest) {
            Some(key) => key,
            None => bail!(
                "unknown key {rest:?}. Use a character or one of Enter, Tab, Escape, Space, Backspace, Delete, Home, End, PageUp, PageDown, ArrowLeft, ArrowRight, ArrowUp, ArrowDown and F1 to F12"
            ),
        },
    };
    // With these held a key is a command and types nothing.
    if held & !SHIFT != 0 {
        key.text = None;
    }
    Ok((key, held))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_become_a_key_with_its_modifiers() {
        let read = |s| {
            let (k, held) = parse(s).unwrap();
            (k.key, k.code, k.number, k.text, held)
        };
        let s = |s: &str| s.to_owned();
        assert_eq!(
            read("Enter"),
            (s("Enter"), s("Enter"), 13, Some(s("\r")), 0)
        );
        assert_eq!(read("ctrl+a"), (s("a"), s("KeyA"), 65, None, 2));
        assert_eq!(read("Control++"), (s("+"), s("Equal"), 187, None, 10));
        assert_eq!(read("+"), (s("+"), s("Equal"), 187, Some(s("+")), 8));
        assert_eq!(read("Shift+Tab"), (s("Tab"), s("Tab"), 9, None, 8));
        assert_eq!(read("F5"), (s("F5"), s("F5"), 116, None, 0));
        assert_eq!(read("esc").0, "Escape");
        assert_eq!(read("up").1, "ArrowUp");
        assert_eq!(read("shift+k").3, Some(s("K")));
        assert_eq!(read("한").3, Some(s("한")));
        for bad in ["", "Hyper+a", "Entr", "F13", "Control+"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        for c in ' '..='~' {
            assert!(typed(c).is_some(), "{c}");
        }
    }
}
