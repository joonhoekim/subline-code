//! The text of a question or a request as a person reads it. Nothing of it may be hidden, as
//! what is not seen cannot be judged.
/// Whether a terminal acts on it, hides it, or shows it as an empty cell.
fn hidden(c: char) -> bool {
    c.is_control()
        || crate::sessions::reorders(c)
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// The text with everything written out that would not show. A tab stays one,
/// and the drawing gives it a mark.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\t' && hidden(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Every line of a text. A carriage return is no line break here, and shows.
pub fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(visible).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_terminal_would_hide_or_act_on_is_written_out() {
        assert_eq!(
            lines("ls \u{202e}\x1b[8m\r\n\trm \u{200b}-rf"),
            ["ls \\u{202e}\\u{1b}[8m\\u{d}", "\trm \\u{200b}-rf"]
        );
        assert_eq!(visible("한글 é 👨‍👩"), "한글 é 👨\\u{200d}👩");
    }
}
