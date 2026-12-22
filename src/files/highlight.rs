use std::path::Path;

use limn::{Token, TokenKind, lang};
use ratatui::{
    buffer::{Buffer, CellWidth},
    layout::Rect,
    style::Color,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme;

// Opening a pane can run on the UI thread. Bound work after tab expansion,
// including for minified files and dense punctuation. Leave the rest plain.
const MAX_BYTES: usize = 128 * 1024;
const MAX_LINE: usize = 4096;
const MAX_LINES: usize = 8192;
const MAX_TOKENS: usize = 32768;

#[derive(Debug, Default)]
pub(crate) struct Highlight {
    /// False when the language has no grammar here.
    known: bool,
    starts: Vec<u32>,
    tokens: Vec<Token>,
}

/// The colour of a part of one line, in bytes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ink {
    pub start: u32,
    pub end: u32,
    kind: TokenKind,
}

impl Ink {
    pub fn colour(&self) -> Color {
        color(self.kind, theme::get())
    }
}

/// What the grammar of a file is called.
fn name(path: &Path) -> Option<&str> {
    Some(match path.file_name()?.to_str()? {
        "Cargo.lock" => "toml",
        ".bashrc" | ".zshrc" => "bash",
        file => path.extension().and_then(|s| s.to_str()).unwrap_or(file),
    })
}

fn coloured(kind: TokenKind) -> bool {
    !matches!(
        kind,
        TokenKind::Plain | TokenKind::Punctuation | TokenKind::Variable
    )
}

impl Highlight {
    /// Classify the lines up to a limit. `covered` tells how many that were.
    pub(crate) fn new<S: AsRef<str>>(path: &Path, lines: impl IntoIterator<Item = S>) -> Self {
        name(path).map_or_else(Self::default, |name| Self::named(name, lines))
    }

    /// Colour the lines as the language of that name.
    pub(super) fn named<S: AsRef<str>>(name: &str, lines: impl IntoIterator<Item = S>) -> Self {
        let registry = lang::all();
        let Some(grammar) = registry.lookup(name.trim_start_matches('.')) else {
            return Self::default();
        };
        if grammar.name() == "plain" {
            return Self::default();
        }

        // Scan the same sanitized text that is drawn, in a single pass so a
        // multiline token keeps its style even when its start is off screen.
        let mut source = String::new();
        let mut starts = Vec::new();
        for line in lines.into_iter().take(MAX_LINES) {
            let line = line.as_ref();
            if line.len() > MAX_LINE || source.len() + line.len() + 1 > MAX_BYTES {
                break;
            }
            starts.push(source.len() as u32);
            source.push_str(line);
            source.push('\n');
        }
        let mut tokens = Vec::new();
        registry.each_token_while(&source, grammar.name(), |token| {
            if coloured(token.kind) {
                tokens.push(token);
            }
            tokens.len() < MAX_TOKENS
        });
        Self {
            known: true,
            starts,
            tokens,
        }
    }

    /// The colours of every line of a text that has a size limit of its own,
    /// without the other limits. None for a language that has no grammar here.
    pub(crate) fn whole(path: &Path, lines: &[String]) -> Option<Vec<Vec<Ink>>> {
        let registry = lang::all();
        let grammar = registry.lookup(name(path)?.trim_start_matches('.'))?;
        if grammar.name() == "plain" {
            return None;
        }
        let source = lines.join("\n");
        let mut out = vec![vec![]; lines.len()];
        // The line that a token starts in, and where that line starts.
        let (mut line, mut start) = (0, 0);
        registry.each_token(&source, grammar.name(), |token| {
            let (from, to) = (token.start as usize, token.end as usize);
            while line + 1 < lines.len() && start + lines[line].len() < from {
                start += lines[line].len() + 1;
                line += 1;
            }
            if coloured(token.kind) {
                let (mut at, mut start) = (line, start);
                while at < lines.len() && start < to {
                    let end = start + lines[at].len();
                    if from.max(start) < to.min(end) {
                        out[at].push(Ink {
                            start: (from.max(start) - start) as u32,
                            end: (to.min(end) - start) as u32,
                            kind: token.kind,
                        });
                    }
                    start = end + 1;
                    at += 1;
                }
            }
        });
        Some(out)
    }

    pub(crate) fn known(&self) -> bool {
        self.known
    }

    pub(crate) fn covered(&self) -> usize {
        self.starts.len()
    }

    // Recolour only the graphemes that fit. Splitting text into spans before
    // clipping could let the next span appear in place of a clipped wide glyph.
    pub(crate) fn paint(
        &self,
        buffer: &mut Buffer,
        row: Rect,
        index: usize,
        byte: usize,
        text: &str,
    ) {
        let Some(&start) = self.starts.get(index) else {
            return;
        };
        let start = start + byte as u32;
        let first = self.tokens.partition_point(|token| token.end <= start);
        let mut tokens = &self.tokens[first..];
        let palette = theme::get();
        let mut x = row.x;
        for (offset, grapheme) in text.grapheme_indices(true) {
            if x >= row.right() {
                break;
            }
            let pos = start + offset as u32;
            while tokens.first().is_some_and(|t| t.end <= pos) {
                tokens = &tokens[1..];
            }
            let Some(token) = tokens.first() else { break };
            let width = grapheme.cell_width();
            if width > 0 && token.start <= pos {
                buffer[(x, row.y)].set_fg(color(token.kind, palette));
            }
            x += width;
        }
    }
}

fn color(kind: TokenKind, palette: theme::Theme) -> Color {
    use TokenKind::*;
    match kind {
        Keyword | Operator | Section => palette.blue,
        Type | Func | Property | Number | Constant => palette.gold,
        String | Inserted => palette.mint,
        Escape | Deleted | Error => palette.red,
        Comment => palette.muted,
        Plain | Punctuation | Variable => palette.text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_and_dense_input_bound_the_highlighted_prefix() {
        let path = Path::new("example.rs");
        let lines = [
            "let a = 1;".into(),
            "x".repeat(MAX_LINE + 1),
            "fn b() {}".into(),
        ];
        let highlight = Highlight::new(path, &lines);
        assert_eq!(highlight.starts, [0]);
        assert_eq!(highlight.tokens[0].kind, TokenKind::Keyword);

        let dense = vec!["1+".repeat(1000); 32];
        assert_eq!(Highlight::new(path, &dense).tokens.len(), MAX_TOKENS);
    }
}
