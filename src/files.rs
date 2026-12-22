mod find;
mod highlight;
mod lines;
pub mod link;
mod listing;
mod markdown;
pub mod operate;
pub mod picture;
mod place;
mod reading;
mod select;
mod table;
mod text;

pub(crate) use highlight::{Highlight, Ink};
pub use listing::Filter;
use listing::{Entry, Ignored, Stamps};
pub(crate) use listing::{Listing, TreeWatch};
pub(crate) use markdown::{code as markdown_code, lines as markdown_lines};
pub use place::{Column, Place};
pub(crate) use place::{expand, follow};
pub use reading::{READ, first_view};
pub(crate) use reading::{Ready, Unread};
pub(crate) use table::{Table, Wanted, open};
pub use text::{TextView, breaks};

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    changes::marks::Marks,
    settings::{Kind, Setting},
    theme, tree,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub const WRAP: Setting = Setting {
    key: "wrap_files",
    name: "Word wrap",
    description: "Wrap long lines in newly opened files and diffs. Existing tabs keep their view.",
    kind: Kind::Switch,
    default: 0,
};

/// What opening a file reads at once.
const PREVIEW_LIMIT: usize = 512 * 1024;
/// What a background read adds when something past the first part is wanted.
pub const FULL_LIMIT: usize = 8 * 1024 * 1024;

// Track replacements and same-size writes, including editors that restore mtime.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileStamp(Option<Stamp>);

/// What a preview holds and what it still wants, for the background reader.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Known {
    stamp: FileStamp,
    limit: usize,
    want: usize,
    /// The width of wrapped text, so that a long file is laid out off the
    /// input thread.
    wrap: Option<usize>,
    /// The same for a document that is shown for reading.
    reading: Option<usize>,
}

impl Stamp {
    fn of(m: Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub struct Preview {
    path: PathBuf,
    lines: Arc<Vec<String>>,
    /// Differs between any two reads.
    version: u64,
    highlight: highlight::Highlight,
    truncated: bool,
    top: Cell<usize>,
    height: Cell<usize>,
    layout: text::Layout,
    stamp: FileStamp,
    error: Option<String>,
    limit: usize,
    want: Cell<usize>,
    /// Bytes of the text.
    size: usize,
    document: OnceCell<markdown::Document>,
    /// Something other than the page wants the document.
    asked: Cell<bool>,
    /// A heading to go to once the document was read.
    anchor: RefCell<Option<String>>,
    /// Where to go once the size of the pane and that part of the file are known.
    goal: Cell<Option<Place>>,
    mark: Cell<Option<place::Mark>>,
    /// Where the text was drawn last.
    area: Cell<Rect>,
    selecting: select::Selecting,
    table: RefCell<Option<Table>>,
    picture: Option<picture::Picture>,
    /// It begins like a picture, but cannot be read as one.
    damaged: bool,
    /// Where a tab became spaces, as (line, byte), for columns from other tools.
    tabs: Vec<(u32, u32)>,
}

pub struct Files {
    root: PathBuf,
    entries: Vec<Entry>,
    selected: usize,
    pub tree_view: crate::viewport::Viewport,
    preview: Option<Preview>,
    error: Option<String>,
    expanded: HashSet<PathBuf>,
    filter: Filter,
    stamps: Option<Stamps>,
    ignored: Ignored,
    /// What to select once the tree has it, and whether the user asked.
    goal: Option<(PathBuf, bool)>,
    /// The file that was shown in the tree last.
    revealed: Option<PathBuf>,
    generation: u64,
}

impl Files {
    pub fn new(root: &Path) -> Self {
        let mut files = Self {
            root: root.canonicalize().unwrap_or_else(|_| root.to_owned()),
            entries: Vec::new(),
            selected: 0,
            tree_view: Default::default(),
            preview: None,
            error: None,
            expanded: HashSet::new(),
            filter: Filter::default(),
            stamps: None,
            ignored: None,
            goal: None,
            revealed: None,
            generation: 0,
        };
        files.refresh();
        files
    }

    /// Free of links, as the paths of files are.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn navigate(&mut self, delta: i32) {
        self.selected = self
            .selected
            .saturating_add_signed(delta as isize)
            .min(self.entries.len().saturating_sub(1));
    }

    /// The path in a row on screen, whether it is a folder and whether that is
    /// open.
    pub fn entry_at(&self, row: usize) -> Option<(&Path, bool, bool)> {
        self.entry(self.tree_view.first() + row)
    }

    fn entry(&self, index: usize) -> Option<(&Path, bool, bool)> {
        let entry = self.entries.get(index)?;
        Some((&entry.path, entry.directory, entry.expanded))
    }

    pub fn selected(&self) -> Option<(&Path, bool, bool)> {
        self.entry(self.selected)
    }

    /// The row on screen of the selected entry.
    pub fn selected_row(&self) -> Option<usize> {
        self.selected.checked_sub(self.tree_view.first())
    }

    pub fn select_row(&mut self, row: usize) -> bool {
        let index = self.tree_view.first() + row;
        if index >= self.entries.len() {
            return false;
        }
        self.selected = index;
        true
    }

    pub fn show(&mut self, path: Option<&Path>, top: usize) -> Result<(), String> {
        self.invalidate();
        if let Some(p) = &self.preview
            && path == Some(p.path.as_path())
        {
            p.top.set(top);
            return Ok(());
        }
        self.preview = None;
        if let Some(path) = path {
            self.preview = Some(Preview::load(path, top)?);
        }
        Ok(())
    }

    pub fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }

    pub(crate) fn preview_mut(&mut self) -> Option<&mut Preview> {
        self.preview.as_mut()
    }

    pub fn top(&self) -> usize {
        self.preview.as_ref().map_or(0, Preview::top)
    }

    pub fn open(&mut self) -> Result<bool, String> {
        self.invalidate();
        let Some(entry) = self.entries.get(self.selected) else {
            return Ok(false);
        };
        if !entry.directory {
            self.preview = Some(Preview::load(&entry.path, 0)?);
            return Ok(true);
        }
        let path = entry.path.clone();
        self.toggle(&path)?;
        Ok(false)
    }

    /// Open or fold a folder of the tree.
    pub fn toggle(&mut self, path: &Path) -> Result<(), String> {
        self.invalidate();
        if !self.expanded.remove(path) {
            check_path(path)
                .and_then(|()| fs::read_dir(path).map(drop))
                .map_err(|e| format!("Cannot open folder · {e}"))?;
            self.expanded.insert(path.into());
        }
        self.look();
        Ok(())
    }

    pub fn is_expanded(&self, path: &Path) -> bool {
        self.expanded.contains(path)
    }

    /// Whether the tree has a row for the path.
    pub fn lists(&self, path: &Path) -> bool {
        self.entries.iter().any(|e| e.path == path)
    }

    /// Read the folders again, and leave the open file alone.
    pub fn refresh_tree(&mut self) {
        self.invalidate();
        self.stamps = None;
        self.look();
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: Filter) {
        self.invalidate();
        self.filter = filter;
        self.look();
    }

    /// List the tree at once. A refresh in the background completes it.
    fn look(&mut self) {
        let listing = self.watch().peek();
        self.install_tree(listing);
    }

    /// Whether the tree waits for its first refresh after a change.
    pub(crate) fn unsettled(&self) -> bool {
        self.stamps.is_none() && self.error.is_none()
    }

    /// Open the folders above a path and select it as soon as it is listed.
    /// Without `asked` this happens once for a file, so that it does not undo
    /// what the user folds.
    pub fn reveal(&mut self, path: &Path, asked: bool) {
        if !asked && self.revealed.as_deref() == Some(path) {
            return;
        }
        if !asked {
            self.revealed = Some(path.into());
        }
        let Some(parent) = path.parent().filter(|p| p.starts_with(&self.root)) else {
            return;
        };
        self.invalidate();
        let above = parent.ancestors().take_while(|p| *p != self.root);
        self.expanded.extend(above.map(Path::to_owned));
        // Opening a file that was just made must not forget the question.
        let asked = asked
            || self
                .goal
                .as_ref()
                .is_some_and(|(p, asked)| *asked && p == path);
        self.goal = Some((path.into(), asked));
        self.stamps = None;
    }

    /// A path that was asked for and is not in the tree.
    pub(crate) fn missing(&mut self) -> Option<PathBuf> {
        self.stamps.as_ref()?;
        let (path, asked) = self.goal.take()?;
        asked.then_some(path)
    }

    /// Follow a file or a folder that was renamed.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        let old = std::mem::take(&mut self.expanded);
        let new = old.into_iter().map(|p| renamed(&p, from, to).unwrap_or(p));
        self.expanded = new.collect();
        // The open file is the same one.
        let file = self.revealed.as_deref();
        if let Some(new) = file.and_then(|p| renamed(p, from, to)) {
            self.revealed = Some(new);
        }
    }

    /// Load a file that need not be in the tree. On an error the old preview stays.
    pub fn open_path(&mut self, path: &Path) -> Result<(), String> {
        self.invalidate();
        if self.path() != Some(path) {
            self.preview = Some(Preview::load(path, 0)?);
        }
        Ok(())
    }

    fn invalidate(&mut self) {
        self.generation = next();
    }

    /// Discard replies that were read before now.
    pub(crate) fn outdate(&mut self) {
        self.invalidate();
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn watch(&self) -> TreeWatch {
        TreeWatch {
            root: self.root.clone(),
            expanded: self.expanded.clone(),
            filter: self.filter,
            stamps: self.stamps.clone(),
            ignored: self.ignored.clone(),
        }
    }

    pub(crate) fn install_tree(&mut self, listing: Listing) -> bool {
        self.stamps = listing.stamps;
        self.ignored = listing.ignored;
        let goal = self.goal.as_ref().and_then(|(path, _)| {
            let mut entries = listing.entries.iter();
            entries.position(|e| e.path == *path)
        });
        if self.entries == listing.entries && self.error == listing.error && goal.is_none() {
            return false;
        }
        let restore = |index: usize| {
            self.entries
                .get(index)
                .and_then(|entry| listing.entries.iter().position(|e| e.path == entry.path))
                .unwrap_or(index.min(listing.entries.len().saturating_sub(1)))
        };
        self.selected = goal.unwrap_or_else(|| restore(self.selected));
        self.tree_view.restore(restore(self.tree_view.first()));
        if goal.is_some() {
            self.tree_view.follow();
            self.goal = None;
        }
        // A first look keeps folders that are still to be read.
        if self.stamps.is_some() {
            self.expanded = listing.expanded;
        }
        self.entries = listing.entries;
        self.error = listing.error;
        true
    }

    pub(crate) fn preview_known(&self) -> Option<Known> {
        self.preview.as_ref().map(Preview::known)
    }

    pub(crate) fn install_preview(&mut self, preview: Preview) {
        self.preview = Some(preview);
    }

    pub fn refresh(&mut self) {
        self.refresh_tree();
        // The background reader looks at a long file, and keeps it when it is the same.
        if let Some(old) = self.preview.take_if(|p| p.limit <= PREVIEW_LIMIT) {
            match Preview::read(&old.path, old.limit) {
                Ok(preview) => {
                    preview.adopt(&old);
                    self.preview = Some(preview);
                    self.scroll(0);
                }
                Err(e) => self.error = Some(format!("Cannot reload file · {e}")),
            }
        }
    }

    pub fn scroll(&mut self, delta: i32) {
        if let Some(preview) = &self.preview {
            preview.scroll(delta);
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.preview.as_ref().map(|preview| preview.path.as_path())
    }

    pub fn draw_tree(&self, frame: &mut Frame, area: Rect, focused: bool, marks: &Marks) {
        let theme = theme::get();
        if area.is_empty() {
            return;
        }
        if self.entries.is_empty() {
            let message = self.error.as_deref().unwrap_or("Empty folder");
            frame.render_widget(
                Line::styled(format!("  {message}"), Style::new().fg(theme.muted)),
                area,
            );
            return;
        }
        let height = usize::from(area.height);
        let first = self
            .tree_view
            .layout(self.entries.len(), height, self.selected);

        for (row, (index, entry)) in area.rows().zip(self.entries.iter().enumerate().skip(first)) {
            let selected = self.selected == index;
            let current = self.path() == Some(entry.path.as_path());
            let active = selected && focused;
            if active {
                frame
                    .buffer_mut()
                    .set_style(row, Style::new().bg(theme.selected));
            }
            let glyph = if entry.expanded {
                "▾ "
            } else if entry.directory {
                "▸ "
            } else if entry.levels.is_empty() {
                "· "
            } else {
                "─ "
            };
            let guides = tree::guides(&entry.levels, row.width.saturating_sub(12));
            let mark = entry.path.strip_prefix(&self.root).ok();
            let mark = mark.and_then(|path| marks.get(path));
            let letters = mark.map(|m| if entry.directory { "•" } else { &m.status });
            let end = letters.map_or(0, |letters| letters.width() as u16 + 1);
            let room = row.width.saturating_sub(2 + guides.width() as u16 + end);
            let tint = mark.map(|mark| mark.state.ink(theme));
            if let (Some(letters), Some(tint)) = (letters, tint) {
                let line = Line::styled(format!("{letters} "), Style::new().fg(tint));
                frame.render_widget(line.right_aligned(), row);
            }
            let line = Line::from(vec![
                Span::styled(guides, Style::new().fg(theme.muted)),
                Span::styled(
                    glyph,
                    Style::new().fg(if active || current {
                        theme.mint
                    } else {
                        theme.muted
                    }),
                ),
                Span::styled(
                    tree::fit(&entry.label, room),
                    Style::new().fg(if current || active {
                        theme.mint
                    } else if entry.ignored {
                        theme.muted
                    } else {
                        tint.filter(|_| !entry.directory).unwrap_or(theme.text)
                    }),
                ),
            ]);
            let width = row.width.saturating_sub(end);
            frame.render_widget(line, Rect { width, ..row });
        }
    }

    pub fn draw_file(&self, frame: &mut Frame, area: Rect) {
        if !area.is_empty() {
            let message = self.error.as_deref().unwrap_or("Select a file to preview");
            frame.render_widget(
                Line::styled(format!("  {message}"), Style::new().fg(theme::get().muted)),
                area,
            );
        }
    }
}

impl Preview {
    pub(crate) fn known(&self) -> Known {
        Known {
            stamp: self.stamp,
            limit: self.limit,
            want: self.want.get(),
            wrap: self.wrap_width(),
            reading: self.reading_width(),
        }
    }

    /// Whether a background read should bring more of the file.
    pub fn waiting(&self) -> bool {
        self.want.get() > self.limit
    }

    /// Whether what it shows stands on lines of the file.
    pub fn has_lines(&self) -> bool {
        self.error.is_none() && self.shows_text()
    }

    /// Whether the text itself is on screen, and not a table or a picture.
    pub fn shows_text(&self) -> bool {
        self.picture.is_none() && !self.shows_table()
    }

    pub(crate) fn changed(path: &Path, known: Option<Known>) -> Option<Self> {
        let limit = known.map_or(PREVIEW_LIMIT, |k| k.limit.max(k.want));
        let stamp = FileStamp(
            check_path(path)
                .and_then(|_| path.symlink_metadata())
                .map(Stamp::of)
                .ok(),
        );
        if known.is_some_and(|k| k.stamp == stamp && k.limit == limit) {
            return None;
        }
        let read = Self::read(path, limit).inspect(|preview| {
            if limit > PREVIEW_LIMIT {
                preview.prepare(known.and_then(|k| k.wrap));
            }
            if let Some(width) = known.and_then(|k| k.reading) {
                preview.prepare_reading(width);
            }
        });
        Some(read.unwrap_or_else(|error| Self {
            path: path.to_owned(),
            lines: Default::default(),
            version: next(),
            highlight: Default::default(),
            truncated: false,
            top: Cell::new(0),
            height: Cell::new(1),
            layout: Default::default(),
            stamp,
            damaged: error.kind() == io::ErrorKind::InvalidData,
            error: Some(format!("Cannot reload file · {error}")),
            limit,
            want: Cell::new(limit),
            size: 0,
            document: OnceCell::new(),
            asked: Default::default(),
            anchor: Default::default(),
            goal: Default::default(),
            mark: Default::default(),
            area: Default::default(),
            selecting: Default::default(),
            table: Default::default(),
            picture: None,
            tabs: vec![],
        }))
    }

    /// Take over what the user sees in an older read of the same file. Lines
    /// added or removed above the first one on screen do not move the text.
    pub(crate) fn adopt(&self, old: &Self) {
        self.top
            .set(place::follow(&old.lines, &self.lines, old.top()));
        self.height.set(old.height.get());
        self.set_view(old.view());
        self.want.set(old.want.get().max(self.limit));
        self.goal.set(old.goal.get());
        self.asked.set(old.asked.get());
        *self.anchor.borrow_mut() = old.anchor.borrow().clone();
        self.mark.set(old.mark.get().map(|mark| place::Mark {
            line: place::follow(&old.lines, &self.lines, mark.line),
            ..mark
        }));
        // Its rows stay on screen until the new ones are read.
        self.table.replace(old.table.borrow().clone());
        if let (Some(new), Some(old)) = (&self.picture, &old.picture) {
            new.adopt(old);
        }
    }

    pub(crate) fn set_top(&self, top: usize) {
        self.top.set(top);
    }

    pub fn load(path: &Path, top: usize) -> Result<Self, String> {
        let preview =
            Self::read(path, PREVIEW_LIMIT).map_err(|e| format!("Cannot open file · {e}"))?;
        preview.top.set(top);
        if preview.truncated && top >= preview.lines.len() {
            preview.go(Place::line(top));
        }
        Ok(preview)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn top(&self) -> usize {
        self.top.get()
    }
}

// Paths come only from direct children of the canonical root. Reject any
// component replaced by a symlink since the directory was listed.
pub(crate) fn check_path(path: &Path) -> io::Result<()> {
    if path.canonicalize()? != path {
        return Err(io::Error::other("Path changed"));
    }
    Ok(())
}

/// The new name of a path at or below one that was renamed.
pub fn renamed(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    // Joining nothing would end the path with a slash.
    Some(if rest.as_os_str().is_empty() {
        to.into()
    } else {
        to.join(rest)
    })
}

fn clean(text: &str) -> String {
    text.replace(char::is_control, "�")
}

impl Preview {
    fn read(path: &Path, limit: usize) -> io::Result<Self> {
        check_path(path)?;
        if !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other("Expected a regular file"));
        }
        let file = File::options()
            .read(true)
            .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("Expected a regular file"));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            if fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))? != path {
                return Err(io::Error::other("Path changed"));
            }
        }
        let mut bytes = Vec::new();
        (&file).take(64).read_to_end(&mut bytes)?;
        let picture = match picture::format(&bytes) {
            Some(format) => {
                bytes.clear();
                (&file).seek(SeekFrom::Start(0))?;
                Some(picture::Picture::read(file, format)?)
            }
            None => {
                let rest = (limit + 1 - bytes.len().min(limit)) as u64;
                file.take(rest).read_to_end(&mut bytes)?;
                None
            }
        };
        if bytes.contains(&0) {
            return Err(io::Error::other(format!(
                "Binary file · {}",
                place::size(meta.len() as usize)
            )));
        }
        let truncated = bytes.len() > limit;
        bytes.truncate(limit);
        let text = String::from_utf8_lossy(&bytes);
        let mut tabs = vec![];
        let mut lines: Vec<_> = text
            .lines()
            .enumerate()
            .map(|(i, line)| {
                let (line, at) = place::expand(line);
                tabs.extend(at.into_iter().map(|byte| (i as u32, byte)));
                line
            })
            .collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Ok(Self {
            path: path.to_owned(),
            highlight: highlight::Highlight::new(path, &lines),
            lines: Arc::new(lines),
            version: next(),
            truncated,
            top: Cell::new(0),
            height: Cell::new(1),
            layout: Default::default(),
            stamp: FileStamp(Some(Stamp::of(meta))),
            error: None,
            limit,
            want: Cell::new(limit),
            size: bytes.len(),
            document: OnceCell::new(),
            asked: Default::default(),
            anchor: Default::default(),
            goal: Default::default(),
            mark: Default::default(),
            area: Default::default(),
            selecting: Default::default(),
            table: Default::default(),
            picture,
            damaged: false,
            tabs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn foreground(terminal: &Terminal<TestBackend>, symbol: &str) -> ratatui::style::Color {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .find(|cell| cell.symbol() == symbol)
            .unwrap()
            .fg
    }

    #[test]
    fn previews_recolour_in_both_panes_and_on_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("example.rs");
        fs::write(&path, "fn main() { /*\ncontinued\n*/ }").unwrap();
        let mut files = Files::new(&root);
        files.show(Some(&path), 0).unwrap();
        let passive = Preview::load(&path, 1).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>, files: &Files, passive: &Preview| {
            terminal
                .draw(|frame| {
                    let file = files.preview().unwrap();
                    file.draw(frame, Rect::new(0, 0, 20, 1));
                    passive.draw(frame, Rect::new(20, 0, 20, 1));
                })
                .unwrap();
        };
        for _ in 0..2 {
            draw(&mut terminal, &files, &passive);
            let palette = theme::get();
            assert_eq!(foreground(&terminal, "f"), palette.blue);
            assert_eq!(foreground(&terminal, "c"), palette.muted);
            theme::toggle();
        }

        fs::write(&path, "let x = 42;\n\"new\"").unwrap();
        files.refresh();
        let updated = Preview::changed(&path, Some(passive.known())).unwrap();
        updated.set_top(passive.top());
        draw(&mut terminal, &files, &updated);
        assert_eq!(foreground(&terminal, "4"), theme::get().gold);
        assert_eq!(foreground(&terminal, "w"), theme::get().mint);
    }

    #[test]
    fn syntax_preserves_plain_text_clipping_and_sanitization() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut terminal = Terminal::new(TestBackend::new(32, 1)).unwrap();
        let palette = theme::get();
        for (name, expected) in [
            ("source.rs", palette.mint),
            ("source.unknown", palette.text),
        ] {
            let path = root.join(name);
            fs::write(&path, "\tlet a = \"\x1b界\";").unwrap();
            let preview = Preview::load(&path, 0).unwrap();
            terminal
                .draw(|frame| preview.draw(frame, Rect::new(0, 0, 20, 1)))
                .unwrap();
            let row: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert_eq!(row.trim_end(), "  1      let a = \"�");
            assert_eq!(foreground(&terminal, "�"), expected);
        }
    }

    #[test]
    fn connectors_follow_sibling_order_after_scroll_refresh_and_collapse() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::write(root.join("src/nested/name.rs"), "").unwrap();
        fs::write(root.join("src/z.rs"), "").unwrap();
        let mut files = Files::new(root);
        files.open().unwrap();
        files.navigate(1);
        files.open().unwrap();
        let first_line = |files: &Files| {
            let mut terminal = Terminal::new(TestBackend::new(22, 1)).unwrap();
            terminal
                .draw(|f| files.draw_tree(f, f.area(), true, &Marks::default()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        files.navigate(1);
        assert_eq!(first_line(&files).trim_end(), "│└─ name.rs");
        fs::remove_file(root.join("src/z.rs")).unwrap();
        files.refresh();
        assert_eq!(first_line(&files).trim_end(), " └─ name.rs");
        files.navigate(-1);
        files.open().unwrap();
        assert_eq!(first_line(&files).trim_end(), "└▸ nested");
        assert_eq!(files.entries.len(), 2);
    }

    #[test]
    fn tree_scan_keeps_expanded_directories_and_current_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/b"), "text").unwrap();
        let mut files = Files::new(&root);
        files.open().unwrap();
        fs::write(root.join("src/a"), "new").unwrap();
        let listing = files.watch().scan().unwrap();
        files.navigate(1);
        assert!(files.install_tree(listing));
        assert_eq!(files.entries[files.selected].label, "b");
        assert!(files.entries[0].expanded);
        assert_eq!(files.entries[1].label, "a");
        assert!(files.watch().scan().is_none());
        fs::remove_file(root.join("src/b")).unwrap();
        let listing = files.watch().scan().unwrap();
        assert!(files.install_tree(listing));
        assert_eq!(files.entries[files.selected].label, "a");
    }

    #[test]
    fn replaced_missing_or_unsafe_files_do_not_leave_old_contents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("preview");
        fs::write(&path, "old").unwrap();
        let old = Preview::load(&path, 0).unwrap();
        fs::write(root.join("temporary"), "new").unwrap();
        fs::rename(root.join("temporary"), &path).unwrap();
        let new = Preview::changed(&path, Some(old.known())).unwrap();
        assert_eq!(*new.lines, ["new"]);
        fs::remove_file(&path).unwrap();
        let missing = Preview::changed(&path, Some(new.known())).unwrap();
        assert!(missing.error.is_some() && missing.lines.is_empty());
        assert!(Preview::changed(&path, Some(missing.known())).is_none());
        fs::write(root.join("other"), "secret").unwrap();
        std::os::unix::fs::symlink(root.join("other"), &path).unwrap();
        let unsafe_file = Preview::changed(&path, Some(new.known())).unwrap();
        assert!(unsafe_file.error.is_some() && unsafe_file.lines.is_empty());
        fs::remove_file(&path).unwrap();
        fs::write(&path, "back").unwrap();
        let back = Preview::changed(&path, Some(missing.known())).unwrap();
        assert_eq!(*back.lines, ["back"]);
    }

    #[test]
    fn refresh_preserves_expansion_selection_and_open_file() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("src");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(root.path().join("target")).unwrap();
        fs::write(root.path().join("a"), "").unwrap();
        fs::write(folder.join("lib.rs"), "old").unwrap();
        let mut files = Files::new(root.path());
        assert_eq!(files.entries.len(), 2);
        assert!(!files.open().unwrap());
        files.navigate(1);
        assert!(files.open().unwrap());
        fs::write(folder.join("lib.rs"), "new").unwrap();
        fs::write(folder.join("a"), "").unwrap();
        files.refresh();
        assert_eq!(
            files.path(),
            Some(files.entries[files.selected].path.as_path())
        );
        assert_eq!(*files.preview.as_ref().unwrap().lines, ["new"]);
        files.navigate(i32::MIN);
        assert!(!files.open().unwrap());
        assert_eq!(files.entries.len(), 2);
    }

    #[test]
    fn panes_scroll_and_fit_the_same_file_independently() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("text");
        fs::write(&path, "one\ntwo\nthree\nfour\nfive").unwrap();
        let left = Preview::load(&path, 1).unwrap();
        let right = Preview::load(&path, 9).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(24, 3)).unwrap();
        terminal
            .draw(|frame| {
                left.draw(frame, Rect::new(0, 0, 12, 3));
                right.draw(frame, Rect::new(12, 0, 12, 2));
            })
            .unwrap();
        assert_eq!((left.top(), right.top()), (1, 3));
        left.scroll(i32::MAX);
        assert_eq!((left.top(), right.top()), (2, 3));
        right.scroll(-2);
        assert_eq!((left.top(), right.top()), (2, 1));
    }

    #[test]
    fn preview_is_bounded_and_scroll_stops_at_last_page() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("text"),
            format!("a\nb\nc\n{}", "x".repeat(PREVIEW_LIMIT)),
        )
        .unwrap();
        let mut files = Files::new(root.path());
        assert!(files.open().unwrap());
        files.preview.as_ref().unwrap().height.set(3);
        files.scroll(i32::MAX);
        let preview = files.preview.as_ref().unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.lines[3].len(), PREVIEW_LIMIT - 6);
        assert_eq!(preview.top.get(), 2);
        files.scroll(i32::MIN);
        assert_eq!(files.preview.unwrap().top.get(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn controls_are_removed_and_replaced_directories_cannot_escape_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = root.path().join("folder");
        let name = "a\n\x1b";
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(name), "a\t\x1b[2J\u{85}").unwrap();
        fs::write(outside.path().join(name), "outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        let mut files = Files::new(root.path());
        assert_eq!(files.entries.len(), 1);
        files.open().unwrap();
        files.navigate(1);
        files.open().unwrap();
        assert!(!files.entries[1].label.contains(char::is_control));
        assert!(!files.preview.as_ref().unwrap().lines[0].contains(char::is_control));
        fs::remove_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
        assert!(files.open().is_err());
        files.refresh();
        assert!(files.path().is_none());
    }
}
