//! The kinds of tabs. A new kind is a variant of `Page`, a file under `pages`
//! and one line in each match here. The compiler names a match that misses it.
//! Keys and buttons on a tab are commands and actions of its area.
mod commit;
mod conversation;
mod diff;
mod file;
mod saved;
mod search;
mod terminal;

pub use conversation::Record;
pub use saved::Saved;

use crate::{
    App, Worktree,
    changes::{
        self,
        load::{Scope, Target},
    },
    find::Text,
    panes::Passive,
    sessions::Session,
    ui::Layout,
    workspace::Tab,
};
use ratatui::{Frame, layout::Rect};
use std::path::PathBuf;

/// What a tab shows. Two tabs with equal pages are the same tab, so keep view
/// state such as a scroll position in `Tab` or in the area's own state.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    File(PathBuf),
    Terminal(u64),
    Diff(changes::Key),
    /// All changed files of a section.
    Review(Scope),
    Conversation(Record),
    /// The checkout by its folder name, or empty for the worktree itself.
    Commit(PathBuf),
    /// The search of the worktree, which has one.
    Search,
}

impl Page {
    /// What the Git reader loads for a diff.
    pub fn target(&self) -> Option<Target> {
        match self {
            Self::Diff(key) => Some(Target::File(key.clone())),
            Self::Review(scope) => Some(Target::All(scope.clone())),
            Self::File(_)
            | Self::Terminal(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::Search => None,
        }
    }

    /// The label of the tab.
    pub fn title(&self, w: &Worktree) -> String {
        match self {
            Self::File(path) => file::title(path),
            Self::Terminal(id) => terminal::title(w, *id),
            Self::Diff(key) => diff::title(w, key),
            Self::Review(scope) => diff::review_title(scope),
            Self::Commit(dir) => commit::title(dir),
            Self::Conversation(record) => conversation::title(record),
            Self::Search => search::title(w),
        }
    }

    /// The longer name in the line above the page.
    pub fn heading(&self, w: &Worktree) -> String {
        match self {
            Self::File(path) => file::heading(w, path),
            Self::Terminal(id) => terminal::heading(w, *id),
            Self::Diff(key) => diff::heading(key),
            Self::Review(scope) => diff::review_heading(w, scope),
            Self::Commit(dir) => commit::heading(w, dir),
            Self::Conversation(record) => conversation::title(record),
            Self::Search => "Search in files".into(),
        }
    }

    /// Buttons at the right of the line above the page. Returns what is left
    /// of the line for the heading.
    pub fn controls(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        app: &App,
        index: usize,
        line: Rect,
    ) -> Rect {
        match self {
            Self::File(_) => file::controls(f, layout, app, index, line),
            Self::Terminal(id) => terminal::controls(f, app, index, *id, line),
            Self::Diff(_) | Self::Review(_) => diff::controls(f, layout, app, index, line),
            Self::Conversation(_) | Self::Commit(_) | Self::Search => line,
        }
    }

    /// Draw tab `index` in `layout.body`.
    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App, index: usize) {
        let area = layout.body;
        match self {
            Self::File(_) => file::draw(f, layout, app, index, area),
            Self::Terminal(id) => terminal::draw(f, app, index, *id, area),
            Self::Diff(_) | Self::Review(_) => diff::draw(f, layout, app, index, area),
            Self::Commit(dir) => commit::draw(f, layout, app, index, dir, area),
            Self::Conversation(record) => conversation::draw(f, record, area),
            Self::Search => search::draw(f, layout, app, index, area),
        }
    }

    /// Load the page as it becomes the active tab. To keep it current while
    /// it shows, add a background job.
    pub fn show(&self, app: &mut App, index: usize) -> Result<(), String> {
        match self {
            Self::File(path) => file::show(app, index, path),
            Self::Diff(_) | Self::Review(_) => diff::show(app),
            Self::Commit(dir) => {
                app.show_commit(dir);
                Ok(())
            }
            Self::Terminal(_) | Self::Conversation(_) | Self::Search => Ok(()),
        }
    }

    /// The contents for a visible pane that is not the active one. None when
    /// drawing needs nothing but the page itself.
    pub fn beside(&self, tab: &Tab) -> Option<Result<Passive, String>> {
        match self {
            Self::File(path) => Some(file::beside(path, tab)),
            Self::Terminal(_) => Some(Ok(Passive::Terminal(Box::default()))),
            Self::Diff(_)
            | Self::Review(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::Search => None,
        }
    }

    /// What a search in the page reads, when the page has text to search.
    pub fn text<'a>(&self, app: &'a App, index: usize) -> Option<&'a dyn Text> {
        match self {
            Self::File(_) => file::text(app, index),
            Self::Terminal(_)
            | Self::Diff(_)
            | Self::Review(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::Search => None,
        }
    }

    /// Scroll tab `index`, active or not, by rows.
    pub fn scroll(&self, app: &mut App, index: usize, delta: i32) {
        match self {
            Self::File(_) => file::scroll(app, index, delta),
            Self::Terminal(_) => terminal::scroll(app, index, delta),
            Self::Diff(_) | Self::Review(_) => diff::scroll(app, index, delta),
            Self::Commit(dir) => commit::scroll(app, dir, delta),
            Self::Conversation(_) => {}
            Self::Search => search::scroll(app, delta),
        }
    }

    /// What identifies the page in a saved layout. None leaves the tab out.
    pub fn save(&self, w: &Worktree) -> Option<Saved> {
        match self {
            Self::File(path) => file::save(w, path),
            Self::Terminal(id) => terminal::save(w, *id),
            Self::Diff(key) => diff::save(key),
            Self::Review(scope) => diff::save_review(scope),
            Self::Commit(dir) => commit::save(dir),
            Self::Conversation(_) | Self::Search => None,
        }
    }
}

impl Saved {
    /// None when the target no longer exists. The tab is then skipped.
    pub fn restore(&self, w: &mut Worktree, sessions: &[Session]) -> Option<Page> {
        match self {
            Self::File(path) => file::restore(w, path),
            Self::Terminal { id, identity } => terminal::restore(w, sessions, *id, identity),
            Self::Diff { path, section } => diff::restore(path, section),
            Self::Review(scope) => diff::restore_review(scope),
            Self::Commit(dir) => commit::restore(w, dir),
            Self::Unknown(_) => None,
        }
    }
}
