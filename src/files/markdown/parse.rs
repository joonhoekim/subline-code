//! Turn the events of the parser into blocks of text.
use super::{Block, Document, Ink, Kind, Link, Look, Pieces, Run, Text};
use crate::files::{clean, highlight::Highlight};
use pulldown_cmark::{
    BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, MetadataBlockKind, Options, Parser, Tag,
    TagEnd,
};
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Colouring stops after this much code in one document.
const CODE: usize = 128 * 1024;
/// A file can nest without end. The marks of deeper levels are left out.
const DEPTH: usize = 40;

struct Container {
    first: String,
    rest: String,
    ink: Ink,
    /// Its bullet or number was drawn.
    used: bool,
}

#[derive(Default)]
struct Open {
    string: String,
    text: Text,
}

struct Reader<'a> {
    doc: Document,
    strings: Vec<String>,
    starts: Vec<usize>,
    path: &'a Path,
    containers: Vec<Container>,
    /// The number of the next item of each open list.
    lists: Vec<Option<u64>>,
    open: Option<Open>,
    look: Vec<Look>,
    /// Harmless tags of HTML, which can be left open.
    tags: Vec<String>,
    link: Vec<usize>,
    image: Vec<usize>,
    slugs: HashMap<String, usize>,
    last: Option<usize>,
    code: usize,
    table: Option<(Vec<pulldown_cmark::Alignment>, Vec<Vec<usize>>)>,
    /// A block of code or front matter: its name, its first line, its text.
    raw: Option<(String, usize, String)>,
    /// First and last line of the block being read.
    source: (usize, usize),
}

const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS)
    .union(Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS)
    .union(Options::ENABLE_GFM);

/// The text inside each block of code and front matter, as it was written.
pub(crate) fn code(text: &str) -> Vec<String> {
    let mut all = vec![];
    let mut inside = false;
    for event in Parser::new_ext(text, OPTIONS) {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::MetadataBlock(_)) => {
                all.push(String::new());
                inside = true;
            }
            Event::End(TagEnd::CodeBlock | TagEnd::MetadataBlock(_)) => inside = false,
            Event::Text(text) if inside => all.last_mut().unwrap().push_str(&text),
            _ => {}
        }
    }
    all
}

impl Document {
    pub fn new(path: &Path, lines: &[String]) -> Self {
        let mut starts = Vec::with_capacity(lines.len());
        let mut text = String::new();
        for line in lines {
            starts.push(text.len());
            text += line;
            text.push('\n');
        }
        let mut reader = Reader {
            doc: Self {
                version: crate::files::next(),
                ..Self::default()
            },
            strings: vec![],
            starts,
            path,
            containers: vec![],
            lists: vec![],
            open: None,
            look: vec![Look::default()],
            tags: vec![],
            link: vec![],
            image: vec![],
            slugs: HashMap::new(),
            last: None,
            code: 0,
            table: None,
            raw: None,
            source: (0, 0),
        };
        for (event, range) in Parser::new_ext(&text, OPTIONS).into_offset_iter() {
            reader.event(event, range);
        }
        reader.close();
        reader.doc.strings = Arc::new(reader.strings);
        reader.doc
    }
}

impl Reader<'_> {
    fn line(&self, byte: usize) -> usize {
        self.starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1)
    }

    fn span(&self, range: &Range<usize>) -> (usize, usize) {
        let first = self.line(range.start);
        let last = self.line(range.end.saturating_sub(1).max(range.start));
        (first, last)
    }

    fn event(&mut self, event: Event, range: Range<usize>) {
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if let Some((_, first, raw)) = &mut self.raw {
                    if raw.is_empty() {
                        let line = self.starts.partition_point(|&s| s <= range.start);
                        *first = line.saturating_sub(1);
                    }
                    raw.push_str(&text);
                } else {
                    self.text(&text, range.start);
                }
            }
            Event::Code(code) => self.styled(&code, range.start, |look| look.code = true),
            // Off in the options, so these are text.
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text, range.start),
            Event::Html(html) => {
                self.source = self.span(&range);
                self.flush();
                for (i, line) in html.lines().enumerate() {
                    let at = self.source.0 + i;
                    self.source = (at, at);
                    let start = self.starts.get(at).copied().unwrap_or(range.start);
                    self.styled(line, start, |look| look.muted = true);
                    self.flush();
                }
            }
            Event::InlineHtml(html) => self.tag(&html, range.start),
            Event::FootnoteReference(name) => {
                let link = self.link_to(
                    format!("#fn:{}", name.replace('%', "%25")),
                    range.start,
                    false,
                );
                self.link.push(link);
                self.text(&format!("[{name}]"), range.start);
                self.link.pop();
            }
            Event::SoftBreak => self.text(" ", range.start),
            Event::HardBreak => self.line_break(),
            Event::Rule => {
                self.source = self.span(&range);
                self.block(Kind::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(item) = self.containers.last_mut() {
                    let (mark, ink) = if done {
                        ("☑ ", Ink::Mint)
                    } else {
                        ("☐ ", Ink::Gold)
                    };
                    (item.first, item.rest, item.ink) = (mark.into(), "  ".into(), ink);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag, range: Range<usize>) {
        let source = self.span(&range);
        let look = *self.look.last().expect("the base look stays");
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.source = source,
            Tag::Heading { level, .. } => {
                self.source = source;
                let heading = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    _ => 4,
                };
                self.look.push(Look { heading, ..look });
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                let (name, ink) = match kind {
                    None => ("", Ink::Muted),
                    Some(BlockQuoteKind::Note) => ("Note", Ink::Blue),
                    Some(BlockQuoteKind::Tip) => ("Tip", Ink::Mint),
                    Some(BlockQuoteKind::Important) => ("Important", Ink::Blue),
                    Some(BlockQuoteKind::Warning) => ("Warning", Ink::Gold),
                    Some(BlockQuoteKind::Caution) => ("Caution", Ink::Red),
                };
                self.contain("│ ".into(), "│ ".into(), ink);
                if !name.is_empty() {
                    self.source = (source.0, source.0);
                    self.styled(name, range.start, |look| {
                        look.bold = true;
                        look.ink = Some(ink);
                    });
                    self.flush();
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.source = source;
                let name = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let name = info.split([' ', ',', '{']).next().unwrap_or_default();
                        clean(name)
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.raw = Some((name, source.0, String::new()));
            }
            Tag::MetadataBlock(kind) => {
                self.source = source;
                let name = match kind {
                    MetadataBlockKind::YamlStyle => "yaml",
                    MetadataBlockKind::PlusesStyle => "toml",
                };
                self.raw = Some((name.into(), source.0, String::new()));
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.source = source;
                let (mark, ink) = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let mark = format!("{number}. ");
                        *number = number.saturating_add(1);
                        (mark, Ink::Blue)
                    }
                    _ => ("• ".into(), Ink::Blue),
                };
                let rest = " ".repeat(mark.chars().count());
                self.contain(mark, rest, ink);
            }
            Tag::FootnoteDefinition(name) => {
                self.flush();
                self.doc
                    .anchors
                    .push((format!("fn:{}", clean(&name)), source.0));
                let mark = format!("[{}] ", clean(&name));
                self.contain(mark, "    ".into(), Ink::Blue);
            }
            Tag::Table(columns) => {
                self.flush();
                self.source = source;
                self.table = Some((columns, vec![]));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some((_, rows)) = &mut self.table {
                    rows.push(vec![]);
                }
                let bold = look.bold || matches!(tag, Tag::TableHead);
                self.look.push(Look { bold, ..look });
            }
            Tag::TableCell => {
                let mut open = Open::default();
                open.text.lines.push((0, source.0));
                self.open = Some(open);
            }
            Tag::Emphasis => self.look.push(Look {
                italic: true,
                ..look
            }),
            Tag::Strong => self.look.push(Look { bold: true, ..look }),
            Tag::Strikethrough => self.look.push(Look {
                strike: true,
                ..look
            }),
            Tag::Link { dest_url, .. } => {
                let link = self.link_to(dest_url.to_string(), range.start, false);
                self.link.push(link);
            }
            Tag::Image { dest_url, .. } => {
                let image = self.link_to(dest_url.to_string(), range.start, true);
                self.image.push(image);
                self.text("▧ ", range.start);
            }
            // Not enabled.
            Tag::Superscript
            | Tag::Subscript
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
    }

    fn end(&mut self, tag: pulldown_cmark::TagEnd) {
        use pulldown_cmark::TagEnd;
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::Heading(_) => {
                self.look.pop();
                let name = self.open.as_ref().map(|open| open.string.clone());
                let name = self.slug(&name.unwrap_or_default());
                self.doc.anchors.push((name, self.source.0));
                self.flush();
            }
            TagEnd::BlockQuote(_) | TagEnd::FootnoteDefinition => {
                self.flush();
                self.containers.pop();
            }
            TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => self.raw(),
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                // An empty item still shows its bullet.
                if self.containers.last().is_some_and(|c| !c.used) {
                    self.open = Some(Open::default());
                    self.flush();
                }
                self.containers.pop();
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                self.look.pop();
            }
            TagEnd::TableCell => {
                let text = self.take();
                if let (Some(text), Some((_, rows))) = (text, &mut self.table)
                    && let Some(row) = rows.last_mut()
                {
                    row.push(text);
                }
            }
            TagEnd::Table => {
                if let Some((columns, rows)) = self.table.take() {
                    self.block(Kind::Table { columns, rows });
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.look.pop();
            }
            TagEnd::Link => {
                self.link.pop();
            }
            TagEnd::Image => {
                self.image.pop();
            }
            TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
    }

    fn contain(&mut self, first: String, rest: String, ink: Ink) {
        self.containers.push(Container {
            first,
            rest,
            ink,
            used: false,
        });
    }

    fn styled(&mut self, text: &str, start: usize, change: impl FnOnce(&mut Look)) {
        let mut look = *self.look.last().expect("the base look stays");
        change(&mut look);
        self.look.push(look);
        self.text(text, start);
        self.look.pop();
    }

    /// Text of the paragraph being read. `start` is its place in the source.
    fn text(&mut self, text: &str, start: usize) {
        let line = self.line(start);
        let mut look = *self.look.last().expect("the base look stays");
        for tag in &self.tags {
            match tag.as_str() {
                "b" | "strong" => look.bold = true,
                "i" | "em" => look.italic = true,
                "s" | "del" | "strike" => look.strike = true,
                "u" | "ins" => look.underline = true,
                _ => look.code = true,
            }
        }
        let (link, image) = (self.link.last().copied(), self.image.last().copied());
        let open = self.open.get_or_insert_with(Open::default);
        if open.text.lines.last().is_none_or(|&(_, last)| last < line) {
            open.text.lines.push((open.string.len(), line));
        }
        let from = open.string.len();
        // An entity such as &#27; becomes a control character only here.
        open.string += &clean(text);
        let range = from..open.string.len();
        for link in [link, image].into_iter().flatten() {
            self.doc.links[link].text += &open.string[range.clone()];
        }
        match open.text.runs.last_mut() {
            Some(run) if (run.look, run.link, run.image) == (look, link, image) => {
                run.range.end = range.end;
            }
            _ => open.text.runs.push(Run {
                range,
                look,
                link,
                image,
            }),
        }
    }

    /// Of HTML only tags that change letters mean anything. Others are shown.
    fn tag(&mut self, html: &str, start: usize) {
        const KNOWN: [&str; 14] = [
            "b", "strong", "i", "em", "s", "del", "strike", "u", "ins", "code", "kbd", "samp",
            "tt", "var",
        ];
        let inner = html.trim_start_matches('<').trim_end_matches('>');
        let inner = inner.trim_end_matches('/').trim().to_ascii_lowercase();
        if inner == "br" {
            return self.line_break();
        }
        if let Some(name) = inner.strip_prefix('/') {
            if let Some(i) = self.tags.iter().rposition(|tag| tag == name) {
                self.tags.remove(i);
                return;
            }
        } else if KNOWN.contains(&inner.as_str()) && self.tags.len() < DEPTH {
            self.tags.push(inner);
            return;
        }
        self.styled(html, start, |look| look.muted = true);
    }

    fn line_break(&mut self) {
        if self.table.is_some() {
            if let Some(open) = &mut self.open {
                open.string.push(' ');
            }
            return;
        }
        let (tags, source) = (std::mem::take(&mut self.tags), self.source);
        self.flush();
        (self.tags, self.source) = (tags, source);
    }

    fn slug(&mut self, heading: &str) -> String {
        let mut slug = String::new();
        for c in heading.trim().to_lowercase().chars() {
            match c {
                ' ' => slug.push('-'),
                c if c.is_alphanumeric() || matches!(c, '-' | '_') => slug.push(c),
                _ => {}
            }
        }
        let count = self.slugs.entry(slug.clone()).or_default();
        *count += 1;
        if *count > 1 {
            slug += &format!("-{}", *count - 1);
        }
        slug
    }

    fn link_to(&mut self, target: String, start: usize, image: bool) -> usize {
        let picture = image.then(|| picture(self.path, &target)).flatten();
        self.doc.links.push(Link {
            text: String::new(),
            target: clean(&target),
            line: self.line(start),
            image,
            picture,
        });
        self.doc.links.len() - 1
    }

    /// Put the text that was read into the document.
    fn take(&mut self) -> Option<usize> {
        let open = self.open.take()?;
        self.strings.push(open.string);
        self.doc.texts.push(open.text);
        Some(self.strings.len() - 1)
    }

    fn flush(&mut self) {
        let mut source = self.source;
        if let Some(open) = &self.open {
            // An item holds other blocks. Its text knows its own lines.
            let lines = &open.text.lines;
            if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
                source = (first.1, last.1);
            }
        }
        self.tags.clear();
        if let Some(text) = self.take() {
            let whole = std::mem::replace(&mut self.source, source);
            self.block(Kind::Text(text));
            self.source = whole;
        }
    }

    fn raw(&mut self) {
        let Some((name, first, raw)) = self.raw.take() else {
            return;
        };
        let lines: Vec<String> = raw.lines().map(clean).collect();
        let budget = CODE.saturating_sub(self.code);
        self.code += raw.len();
        self.doc.code.push(if raw.len() <= budget {
            Highlight::named(&name, &lines)
        } else {
            Highlight::default()
        });
        let from = self.strings.len();
        for (i, line) in lines.into_iter().enumerate() {
            self.strings.push(line);
            self.doc.texts.push(Text {
                lines: vec![(0, first + i)],
                code: Some((self.doc.code.len() - 1, i)),
                ..Default::default()
            });
        }
        self.block(Kind::Code(from..self.strings.len(), name));
    }

    fn pieces(&self, first: bool) -> Pieces {
        self.containers
            .iter()
            .take(DEPTH)
            .map(|c| {
                let text = if first && !c.used { &c.first } else { &c.rest };
                (text.clone(), c.ink)
            })
            .collect()
    }

    fn block(&mut self, kind: Kind) {
        let source = self.source;
        // Blank lines of the source separate blocks here too, as one row.
        if let Some(last) = self.last
            && source.0 > last + 1
        {
            let inside = self.containers.iter().take_while(|c| c.used);
            let bars: Pieces = inside.map(|c| (c.rest.clone(), c.ink)).collect();
            self.doc.blocks.push(Block {
                first: bars,
                rest: vec![],
                kind: Kind::Space,
                source: (last + 1, source.0 - 1),
            });
        }
        let block = Block {
            first: self.pieces(true),
            rest: self.pieces(false),
            kind,
            source,
        };
        self.containers.iter_mut().for_each(|c| c.used = true);
        self.last = Some(self.last.map_or(source.1, |last| last.max(source.1)));
        self.doc.blocks.push(block);
    }

    fn close(&mut self) {
        self.flush();
        if self.doc.blocks.is_empty() {
            self.source = (0, self.starts.len().saturating_sub(1));
            self.block(Kind::Space);
        }
    }
}

/// A link to a picture beside the document, in the form terminals accept.
fn picture(document: &Path, target: &str) -> Option<(PathBuf, String)> {
    if target.contains("://") || target.starts_with("data:") {
        return None;
    }
    let path = crate::files::link::join(document.parent()?, target)?;
    let mut url = String::from("file://");
    for b in path.to_str()?.bytes() {
        match b {
            b'/' | b'-' | b'_' | b'.' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                url.push(b.into());
            }
            _ => url += &format!("%{b:02X}"),
        }
    }
    let path = subline_terminal_proto::local_image_url(&url)?;
    // The caller compares this with the worktree, which a link can leave.
    let real = path.canonicalize().unwrap_or(path);
    Some((real, url))
}
