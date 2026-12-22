//! Markdown in a file tab, shown for reading or as its source. Both views share
//! the first line on screen, so switching stays at the same place.
use super::{
    Preview, TextView,
    markdown::{self, Document, Link, Target},
};
use crate::{
    find::Marks,
    settings::{Kind, Preferences, Setting},
};
use ratatui::{Frame, layout::Rect};
use std::path::Path;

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
        rendered: preferences.on(&READ) && markdown::is(path),
        ..Default::default()
    }
}

impl Preview {
    pub fn is_markdown(&self) -> bool {
        self.error.is_none() && markdown::is(&self.path)
    }

    fn document(&self) -> Option<&Document> {
        let new = || Document::new(&self.path, &self.lines);
        self.is_markdown().then(|| self.document.get_or_init(new))
    }

    /// The document, while it is shown for reading.
    pub(super) fn reading(&self) -> Option<&Document> {
        self.view().rendered.then(|| self.document())?
    }

    pub fn is_reading(&self) -> bool {
        self.view().rendered && self.is_markdown()
    }

    pub fn toggle_reading(&self) {
        self.set_view(TextView {
            rendered: !self.view().rendered,
            byte: 0,
            ..self.view()
        });
    }

    pub(super) fn reading_width(&self) -> Option<usize> {
        let width = self.layout.width.get();
        (self.is_reading() && width > 0).then_some(width)
    }

    /// Do the work of the first draw off the input thread.
    pub(super) fn prepare_reading(&self, width: usize) {
        if let Some(document) = self.document() {
            document.rows(width);
        }
    }

    pub fn links(&self) -> &[Link] {
        self.document().map_or(&[], |d| &d.links)
    }

    /// Go to a heading or a footnote. False when there is none of that name.
    pub fn show_anchor(&self, name: &str) -> bool {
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

    pub(super) fn draw_reading(
        &self,
        f: &mut Frame,
        area: Rect,
        marks: Marks,
        pictures: Option<&Path>,
    ) -> Vec<Target> {
        let Some(document) = self.reading().filter(|_| !area.is_empty()) else {
            return vec![];
        };
        let margin = u16::from(area.width >= 24);
        let area = Rect {
            x: area.x + margin,
            width: area.width - 2 * margin,
            ..area
        };
        self.layout.width.set(area.width.into());
        self.height.set(area.height.into());
        self.settle();
        self.scroll_reading(0);
        let rows = document.rows(area.width.into());
        let first = self.row(&rows);
        let marked = self.mark.get().map(|mark| mark.line);
        let targets = document.draw(f, area, first, marked, marks, pictures);
        let left = rows.len().saturating_sub(first);
        if self.truncated && left < area.height.into() {
            self.draw_limit(f, area.rows().nth(left).expect("the row is inside"));
        }
        targets
    }
}
