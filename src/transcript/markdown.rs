//! Answers, drawn as Markdown files are.
use super::layout::plain;
use ratatui::text::Line;

/// The only entrance, so that another renderer can take its place. Also the
/// first row of each block of code.
pub fn render(text: &str, width: u16) -> (Vec<Line<'static>>, Vec<Option<usize>>) {
    let source: Vec<_> = text.lines().map(plain).collect();
    crate::files::markdown_lines(&source, width)
}

/// The text of a block of code, without the marks around it.
pub fn code(text: &str, block: usize) -> Option<String> {
    crate::files::markdown_code(text).into_iter().nth(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str, width: u16) -> Vec<String> {
        let (lines, _) = render(source, width);
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn marks_disappear_and_their_text_stays() {
        let all = text("# A title\n\n- one **two** `x*y`\n  1. deep\n\n> said", 40);
        let all: Vec<_> = all.iter().filter(|l| !l.is_empty()).collect();
        assert_eq!(all, ["A title", "• one two x*y", "  1. deep", "│ said"]);
        assert_eq!(text("2 ** 3 and `open", 40), ["2 ** 3 and `open"]);
        assert_eq!(text("한국어 문장이 길다", 8), ["한국어", "문장이", "길다"]);
        assert_eq!(text("Vec<String> and <b>x", 40), ["Vec<String> and x"]);
    }

    #[test]
    fn a_block_of_code_is_found_by_its_place_and_copied_as_written() {
        let source =
            "one\n\n```rust\nfn a() {\n\tb();\n}\n```\n- two\n\n  ```\n  last\n  ```\n\n```\n```";
        let (lines, starts) = render(source, 40);
        assert_eq!(starts.len(), 3);
        assert!(lines[starts[0].unwrap()].to_string().contains("rust"));
        assert!(lines[starts[1].unwrap()].to_string().contains("last"));
        assert_eq!(code(source, 0).unwrap(), "fn a() {\n\tb();\n}\n");
        assert_eq!(code(source, 1).unwrap(), "last\n");
        assert_eq!(code(source, 2).unwrap(), "");
        assert_eq!(code(source, 3), None);
    }

    #[test]
    fn the_address_of_a_link_can_be_read_and_nothing_acts_on_the_terminal() {
        let all = text(
            "see [the page](https://example.invalid/a) \u{1b}[31mred\u{202e}",
            60,
        );
        assert_eq!(all, ["see the page [31mred", "↗ https://example.invalid/a"]);
        let bare = text("<https://example.invalid/a>", 60);
        assert_eq!(bare, ["https://example.invalid/a"]);
    }
}
