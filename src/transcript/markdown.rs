//! A simple rendering of Markdown: headings, lists, quotes, code and emphasis.
//! Everything else stays as it is written.
use super::layout::{Piece, plain, wrap};
use crate::theme;
use ratatui::{style::Style, text::Line};

/// The only entrance, so that another renderer can take its place.
pub fn render(text: &str, width: u16) -> Vec<Line<'static>> {
    let p = theme::get();
    let ink = Style::new().fg(p.text);
    let mut lines = vec![];
    let mut fence: Option<String> = None;
    for source in text.lines() {
        let line = source.trim_start();
        let indent = plain(&source[..source.len() - line.len()]);
        if let Some(mark) = &fence {
            if line.trim_end() == mark {
                fence = None;
            } else {
                let code = vec![(plain(source), Style::new().fg(p.blue))];
                lines.extend(wrap(code, width, "  ", "  "));
            }
            continue;
        }
        if line.starts_with("```") || line.starts_with("~~~") {
            let mark = &line[..1];
            let end = line.find(|c| !mark.contains(c)).unwrap_or(line.len());
            fence = Some(line[..end].to_owned());
            continue;
        }
        let level = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            let title = vec![(plain(line[level..].trim()), Style::new().fg(p.mint).bold())];
            lines.extend(wrap(title, width, "", ""));
        } else if let Some(quote) = line.strip_prefix('>') {
            let pieces = inline(quote.trim(), Style::new().fg(p.muted));
            lines.extend(wrap(pieces, width, "│ ", "│ "));
        } else if let Some((mark, rest)) = item(line) {
            let first = format!("{indent}{mark} ");
            let next = " ".repeat(first.chars().count());
            lines.extend(wrap(inline(rest, ink), width, &first, &next));
        } else {
            lines.extend(wrap(inline(line, ink), width, &indent, &indent));
        }
    }
    lines
}

fn item(line: &str) -> Option<(&str, &str)> {
    let (mark, rest) = line.split_once(' ')?;
    if matches!(mark, "-" | "*" | "+") {
        return Some(("•", rest));
    }
    let number = mark.strip_suffix(['.', ')'])?;
    let digits = (1..=3).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    digits.then_some((mark, rest))
}

/// `code` and **strong**. A mark without its other half is text.
fn inline(text: &str, ink: Style) -> Vec<Piece> {
    let p = theme::get();
    let mut pieces = vec![];
    let mut rest = text;
    let mut done = 0;
    while done < rest.len() {
        let found = [("`", ink.fg(p.gold)), ("**", ink.bold())]
            .into_iter()
            .filter_map(|(mark, style)| {
                let start = done + rest[done..].find(mark)?;
                let inside = start + mark.len();
                let len = rest[inside..].find(mark).filter(|&n| n > 0)?;
                Some((start, inside, inside + len, mark.len(), style))
            })
            .min_by_key(|found| found.0);
        let Some((start, inside, end, mark, style)) = found else {
            break;
        };
        pieces.push((plain(&rest[..start]), ink));
        pieces.push((plain(&rest[inside..end]), style));
        rest = &rest[end + mark..];
        done = 0;
    }
    pieces.push((plain(rest), ink));
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str, width: u16) -> Vec<String> {
        let lines = render(source, width);
        lines.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn marks_disappear_and_their_text_stays() {
        assert_eq!(
            text("# A title\n\n- one **two** `x*y`\n  1. deep\n> said", 40),
            ["A title", "", "• one two x*y", "  1. deep", "│ said"]
        );
        assert_eq!(text("2 ** 3 and `open", 40), ["2 ** 3 and `open"]);
        assert_eq!(
            text("```rust\n# not a title\n```\nafter", 40),
            ["  # not a title", "after"]
        );
        assert_eq!(text("한국어 문장이 길다", 8), ["한국어", "문장이", "길다"]);
    }

    #[test]
    fn a_list_item_continues_below_its_text() {
        assert_eq!(text("- one two three", 9), ["• one two", "  three"]);
    }
}
