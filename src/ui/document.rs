//! Text to read from top to bottom, wrapped for a width, with lines that can
//! be clicked.
use super::*;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Text,
    Title,
    Muted,
    Good,
    Bad,
    Warning,
    Link,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentRow {
    pub text: String,
    pub ink: Ink,
    pub action: Option<Action>,
    /// A button at the end that takes the line away.
    pub remove: Option<Action>,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub rows: Vec<DocumentRow>,
    width: u16,
}

impl Document {
    pub fn new(width: u16) -> Self {
        Self {
            rows: vec![],
            width: width.max(1),
        }
    }

    pub fn blank(&mut self) {
        self.add("", Ink::Text);
    }

    pub fn add(&mut self, text: &str, ink: Ink) {
        self.push(text, ink, None);
    }

    /// A line that does something. It is cut at the edge, so that one action
    /// takes one row.
    pub fn link(&mut self, text: &str, ink: Ink, action: Action) {
        self.rows.push(DocumentRow {
            text: crate::tree::fit(text, self.width),
            ink,
            action: Some(action),
            remove: None,
        });
    }

    /// Give the last line a button that removes it.
    pub fn remove(&mut self, action: Action) {
        if let Some(row) = self.rows.last_mut() {
            row.text = crate::tree::fit(&row.text, self.width.saturating_sub(4));
            row.remove = Some(action);
        }
    }

    fn push(&mut self, text: &str, ink: Ink, action: Option<Action>) {
        for line in text.split('\n') {
            for text in wrap(line, self.width) {
                self.rows.push(DocumentRow {
                    text,
                    ink,
                    action,
                    remove: None,
                });
            }
        }
    }

    /// Clamp a position to the part that can be scrolled.
    pub fn top(&self, top: usize, height: u16) -> usize {
        top.min(self.rows.len().saturating_sub(usize::from(height)))
    }

    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, area: Rect, top: usize) {
        let p = theme::get();
        let top = self.top(top, area.height);
        for (r, line) in area.rows().zip(self.rows.iter().skip(top)) {
            let span = Span::raw(line.text.as_str());
            let span = match line.ink {
                Ink::Text => span.fg(p.text),
                Ink::Title => span.fg(p.mint).bold(),
                Ink::Muted => span.fg(p.muted),
                Ink::Good => span.fg(p.mint),
                Ink::Bad => span.fg(p.red),
                Ink::Warning => span.fg(p.gold),
                Ink::Link => span.fg(p.blue),
            };
            row(f, r, 0, span);
            if let Some(action) = line.action {
                layout.add(r, action);
            }
            if let Some(action) = line.remove {
                let button = cut(r, r.width.saturating_sub(3), 3);
                layout.button(f, button, "×", false, action);
            }
        }
    }
}

/// The beginning of a sentence. `tree::fit` keeps the end too, for names.
pub fn beginning(text: &str, width: u16) -> String {
    let width = usize::from(width);
    if text.width() <= width {
        return text.to_owned();
    }
    let mut short = String::new();
    for g in text.graphemes(true) {
        if short.width() + g.width() >= width {
            break;
        }
        short.push_str(g);
    }
    if width > 0 {
        short.trim_end().to_owned() + "…"
    } else {
        short
    }
}

/// Break at spaces, and inside a word that is longer than the line. Text that
/// starts further in keeps doing so.
fn wrap(line: &str, width: u16) -> Vec<String> {
    let width = usize::from(width);
    if line.width() <= width {
        return vec![line.to_owned()];
    }
    let indent = line.len() - line.trim_start_matches(' ').len();
    let indent = " ".repeat(indent.min(width / 2));
    let mut rows = vec![];
    let mut row = String::new();
    let mut used = 0;
    let start = |row: &mut String, used: &mut usize| {
        row.clone_from(&indent);
        *used = indent.len();
    };
    for word in line.split_word_bounds() {
        let size = word.width();
        if used + size <= width {
            row.push_str(word);
            used += size;
            continue;
        }
        if word.trim().is_empty() {
            // The break takes the place of the spaces.
            rows.push(std::mem::take(&mut row));
            start(&mut row, &mut used);
            continue;
        }
        if used > indent.len() {
            rows.push(std::mem::take(&mut row).trim_end().to_owned());
            start(&mut row, &mut used);
        }
        for g in word.graphemes(true) {
            let size = g.width();
            if used + size > width && used > indent.len() {
                rows.push(std::mem::take(&mut row));
                start(&mut row, &mut used);
            }
            row.push_str(g);
            used += size;
        }
    }
    if !row.trim().is_empty() {
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_sentence_keeps_its_beginning() {
        assert_eq!(beginning("one two", 7), "one two");
        assert_eq!(beginning("one two", 6), "one t…");
        assert_eq!(beginning("한글입니다", 6), "한글…");
        assert_eq!(beginning("one", 0), "");
    }

    #[test]
    fn lines_break_at_words_and_never_inside_a_wide_character() {
        assert_eq!(wrap("one two three", 8), ["one two", "three"]);
        assert_eq!(wrap("  - item goes on", 9), ["  - item", "  goes on"]);
        assert_eq!(wrap("한글입니다", 5), ["한글", "입니", "다"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 4), [""]);
        // A character that is wider than the line still ends the loop.
        assert_eq!(wrap("한글", 1).len(), 2);
        let mut document = Document::new(10);
        document.add("a\n\nb", Ink::Text);
        assert_eq!(document.rows.len(), 3);
        assert_eq!((document.top(9, 2), document.top(9, 5)), (1, 0));
    }
}
