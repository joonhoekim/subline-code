//! Markdown in a file tab, shown for reading or as its source. Both views share
//! the first line on screen, so switching stays at the same place.
use super::{
    Preview, TextView,
    markdown::{self, Document, Link, Target},
    table,
};
use crate::theme;
use crate::{
    find::Marks,
    settings::{Kind, Preferences, Setting},
};
use ratatui::{Frame, layout::Rect, style::Style, text::Line};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Parsing this much takes a few milliseconds at worst, so a small document
/// shows with the first draw. A longer one is read on a thread.
const AT_ONCE: usize = 32 * 1024;
/// The same for arranging the rows again when the width changes.
const ARRANGE: usize = super::PREVIEW_LIMIT;

/// A document to be read on a thread, for one width if it is on screen.
pub(crate) struct Unread {
    path: PathBuf,
    lines: Arc<Vec<String>>,
    version: u64,
    width: Option<usize>,
}

pub(crate) struct Ready {
    /// The text it was made from.
    version: u64,
    document: Document,
}

impl Unread {
    pub fn read(self) -> Ready {
        let document = Document::new(&self.path, &self.lines);
        if let Some(width) = self.width {
            document.rows(width);
        }
        Ready {
            version: self.version,
            document,
        }
    }
}

pub const READ: Setting = Setting {
    key: "read_markdown",
    name: "Read Markdown",
    description: "Show newly opened Markdown files for reading. Existing tabs keep their view.",
    kind: Kind::Switch,
    default: 1,
};

/// How a file starts out in a new tab.
pub fn first_view(preferences: &Preferences, path: &Path) -> TextView {
    TextView {
        wrap: preferences.on(&super::WRAP),
        rendered: preferences.on(&READ) && markdown::is(path) || table::is(path),
        ..Default::default()
    }
}

impl Preview {
    pub fn is_markdown(&self) -> bool {
        self.error.is_none() && markdown::is(&self.path)
    }

    /// None for a long document until a thread has read it.
    fn document(&self) -> Option<&Document> {
        if !self.is_markdown() {
            return None;
        }
        if self.size <= AT_ONCE {
            return Some(self.read_document());
        }
        self.document.get()
    }

    fn read_document(&self) -> &Document {
        self.document
            .get_or_init(|| Document::new(&self.path, &self.lines))
    }

    /// The document, while it is shown for reading and can be drawn.
    pub(super) fn reading(&self) -> Option<&Document> {
        let width = self.layout.width.get();
        let document = self.view().rendered.then(|| self.document())??;
        (self.size <= ARRANGE || width == 0 || document.has_rows(width)).then_some(document)
    }

    /// The document that something waits for. None before the first draw, which
    /// tells the width.
    pub(crate) fn unread(&self) -> Option<Unread> {
        let width = self.layout.width.get();
        let shown = self.is_reading() && width > 0 && self.reading().is_none();
        let asked = self.asked.get() && self.is_markdown() && self.document().is_none();
        (shown || asked).then(|| Unread {
            path: self.path.clone(),
            lines: self.lines.clone(),
            version: self.version,
            width: shown.then_some(width),
        })
    }

    /// False when the text is not the one that was read.
    pub(crate) fn install_document(&mut self, ready: Ready) -> bool {
        let same = ready.version == self.version;
        if same {
            self.document = ready.document.into();
        }
        same
    }

    pub fn is_reading(&self) -> bool {
        self.view().rendered && self.is_markdown()
    }

    pub fn toggle_reading(&self) {
        self.set_view(TextView {
            rendered: !self.view().rendered,
            byte: 0,
            // Columns of a table are not columns of the text.
            left: if self.is_table() { 0 } else { self.view().left },
            ..self.view()
        });
    }

    pub(super) fn reading_width(&self) -> Option<usize> {
        let width = self.layout.width.get();
        (self.is_reading() && width > 0).then_some(width)
    }

    /// Do the work of the first draw off the input thread.
    pub(super) fn prepare_reading(&self, width: usize) {
        if self.is_markdown() {
            self.read_document().rows(width);
        }
    }

    /// None until the document was read. This asks for it.
    pub fn links(&self) -> Option<&[Link]> {
        if !self.is_markdown() {
            return Some(&[]);
        }
        self.asked.set(true);
        self.document().map(|d| d.links.as_slice())
    }

    /// Go to a heading or a footnote. False when there is none of that name. In
    /// a document that is not read yet the name waits for `settle_anchor`.
    pub fn show_anchor(&self, name: &str) -> bool {
        if self.is_markdown() && !name.is_empty() && self.document().is_none() {
            self.asked.set(true);
            *self.anchor.borrow_mut() = Some(name.into());
            return true;
        }
        let line = if name.is_empty() {
            Some(0)
        } else {
            self.document().and_then(|d| d.anchor(name))
        };
        if let Some(line) = line {
            self.goal.set(None);
            self.top.set(line);
            self.set_view(TextView {
                byte: 0,
                ..self.view()
            });
        }
        line.is_some()
    }

    /// Go to the name that waited. Returns it when there is no such place.
    pub(crate) fn settle_anchor(&self) -> Option<String> {
        self.document()?;
        let name = self.anchor.take()?;
        (!self.show_anchor(&name)).then_some(name)
    }

    /// The first row on screen.
    fn row(&self, rows: &[markdown::Row]) -> usize {
        if self.top() >= self.lines.len() {
            return rows.len();
        }
        let key = (self.top(), self.view().byte);
        rows.partition_point(|row| row.key <= key).saturating_sub(1)
    }

    fn set_row(&self, rows: &[markdown::Row], row: usize) {
        let (top, byte) = rows.get(row).map_or((self.lines.len(), 0), |r| r.key);
        self.top.set(top);
        self.set_view(TextView {
            byte,
            ..self.view()
        });
    }

    pub(super) fn scroll_reading(&self, delta: i32) {
        let width = self.layout.width.get();
        let Some(document) = self.reading().filter(|_| width > 0) else {
            return;
        };
        let rows = document.rows(width);
        let total = rows.len() + usize::from(self.truncated);
        let next = self.row(&rows).saturating_add_signed(delta as isize);
        self.set_row(&rows, next.min(total.saturating_sub(self.height.get())));
    }

    /// Bring a line of the source into view.
    pub(super) fn reveal_reading(&self, line: usize) {
        self.reveal_row(|_, rows| rows.iter().position(|row| row.source.1 >= line));
    }

    /// The same for a position in the text of the document.
    pub(super) fn reveal_text(&self, text: usize, byte: usize) {
        self.reveal_row(|_, rows| Document::row_of(rows, text, byte));
    }

    fn reveal_row(&self, find: impl FnOnce(&Document, &[markdown::Row]) -> Option<usize>) {
        let width = self.layout.width.get();
        let Some(document) = self.reading().filter(|_| width > 0) else {
            return;
        };
        let rows = document.rows(width);
        let Some(row) = find(document, &rows) else {
            return;
        };
        let (first, height) = (self.row(&rows), self.height.get());
        if !(first..first + height).contains(&row) {
            self.set_row(&rows, row.saturating_sub(height / 3));
        }
    }

    /// The first text of the document on screen.
    pub(super) fn text_on_top(&self) -> usize {
        let width = self.layout.width.get();
        let Some(document) = self.reading().filter(|_| width > 0) else {
            return 0;
        };
        let rows = document.rows(width);
        document.text_at(&rows, self.row(&rows))
    }

    /// The source lines behind the rows on screen.
    pub(super) fn reading_rows(&self, height: usize) -> Vec<(usize, usize)> {
        let width = self.layout.width.get();
        let Some(document) = self.reading().filter(|_| width > 0) else {
            return vec![];
        };
        let rows = document.rows(width);
        let shown = rows.iter().skip(self.row(&rows)).take(height);
        shown.map(|row| row.source).collect()
    }

    pub(super) fn draw_reading(
        &self,
        f: &mut Frame,
        area: Rect,
        marks: Marks,
        pictures: Option<&Path>,
    ) -> Vec<Target> {
        if area.is_empty() {
            return vec![];
        }
        let margin = u16::from(area.width >= 24);
        let area = Rect {
            x: area.x + margin,
            width: area.width - 2 * margin,
            ..area
        };
        self.area.set(area);
        self.layout.width.set(area.width.into());
        self.height.set(area.height.into());
        let Some(document) = self.reading() else {
            let row = Rect { height: 1, ..area };
            f.render_widget(Line::styled("Reading…", theme::get().muted), row);
            return vec![];
        };
        self.settle();
        self.scroll_reading(0);
        let rows = document.rows(area.width.into());
        let first = self.row(&rows);
        let marked = self.mark.get().map(|mark| mark.line);
        let targets = document.draw(f, area, first, marked, marks, pictures);
        if let Some(selected) = self.selected_lines() {
            for (row, shown) in area.rows().zip(&rows[first.min(rows.len())..]) {
                let (from, to) = shown.source;
                if from <= *selected.end() && to >= *selected.start() {
                    let style = Style::new().bg(theme::get().selected);
                    f.buffer_mut().set_style(row, style);
                }
            }
        }
        let left = rows.len().saturating_sub(first);
        if self.truncated && left < area.height.into() {
            self.draw_limit(f, area.rows().nth(left).expect("the row is inside"));
        }
        targets
    }
}
