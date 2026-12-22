//! Looking through the commits of a repository.
use super::*;

use crate::{
    changes::load::{Scope, Set, Target},
    diff::Go,
    history::{History, log},
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HistoryAction {
    /// Show the commits of the checkout in use.
    Show,
    /// The commits of the file in a tab.
    File(usize),
    /// The commits of a file in the Changes panel, by its place in the list.
    Changed(usize),
    /// The commits of a file in the Files panel, by its row.
    Listed(usize),
    /// The commit that a diff tab shows, with its message.
    Commit(usize),
    /// Type in the search field.
    Search,
    /// Every branch and tag, or only what is checked out.
    All(bool),
    Row(usize),
    /// The changes of the selected commit.
    Open,
    /// Its whole message, or the list again.
    Message,
    Copy,
    /// A new worktree that begins at the selected commit.
    Worktree,
}

pub const SHOW: Command = Command {
    name: "History",
    key: "H",
    bindings: &[char('H')],
    help: HelpRow::Group(|_| ("H", "Commits of all branches, with search")),
    action: |app| in_tree(app).then_some(Action::History(HistoryAction::Show)),
    available: in_tree,
};
pub const FILE: Command = Command {
    name: "File history",
    key: "",
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| {
        let tab = app.trees.get(app.selected)?.active?;
        subject(app, tab)?;
        Some(Action::History(HistoryAction::File(tab)))
    },
    available: |app| (FILE.action)(app).is_some(),
};

/// The keys of the page itself.
pub const KEYS: Command = super::commands::gesture(|_| {
    (
        "Enter Space y W",
        "In History: changes, message, copy ID, worktree",
    )
});
pub const MORE: Command =
    super::commands::gesture(|_| ("/  o", "In History: search, all branches"));

fn in_tree(app: &App) -> bool {
    app.trees.get(app.selected).is_some()
}

/// The checkout and the file of a tab.
fn subject(app: &App, tab: usize) -> Option<(PathBuf, PathBuf)> {
    let w = app.current();
    match &w.tabs.get(tab)?.page {
        Page::File(path) => {
            let path = path.strip_prefix(w.files.root()).ok()?;
            Some(app.split_checkout(path))
        }
        Page::Diff(key) => Some(app.split_checkout(&key.path)),
        Page::Review(scope) => {
            let view = app.view(tab)?;
            let file = view.document()?.files().get(view.file()?)?;
            let path = file.path.strip_prefix(&scope.dir).ok()?;
            Some((scope.dir.clone(), path.into()))
        }
        Page::Blame(subject) => Some((subject.dir.clone(), subject.path.clone())),
        _ => None,
    }
}

impl HistoryAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Show => {
                let dir = app.checkout()?;
                app.open_history(dir)?;
            }
            Self::File(tab) => {
                let (dir, path) = subject(app, tab).ok_or("Open a file first")?;
                app.show_file_history(dir, &path)?;
            }
            Self::Changed(index) => {
                let w = app.current();
                let change = w.changes.items.get(index).ok_or("The list has changed")?;
                let (dir, path) = app.split_checkout(&change.key.path);
                app.show_file_history(dir, &path)?;
            }
            Self::Listed(row) => {
                let files = &app.current().files;
                let (path, _, _) = files.entry_at(row).ok_or("The list has changed")?;
                let path = path.strip_prefix(files.root());
                let path = path.map_err(|_| "This file is not in the worktree")?;
                let (dir, path) = app.split_checkout(path);
                app.show_file_history(dir, &path)?;
            }
            Self::Commit(tab) => {
                let page = app.current().tabs.get(tab).map(|t| t.page.clone());
                if let Some(Page::Review(scope)) = page
                    && let Set::Commit(id) = scope.set
                {
                    let history = app.open_history(scope.dir)?;
                    history.search(id);
                    history.message = Some(0);
                }
            }
            Self::Search => app.active_history()?.focus(true),
            Self::All(all) => app.active_history()?.show_all(all),
            Self::Row(row) => {
                let history = app.active_history()?;
                history.typing = false;
                history.list.select(row);
            }
            Self::Message => {
                let history = app.active_history()?;
                history.typing = false;
                history.message = match history.message {
                    None if history.selected().is_some() => Some(0),
                    _ => None,
                };
            }
            Self::Open => {
                let (dir, history) = app.history().ok_or("Open the history first")?;
                let commit = history.selected().ok_or("Select a commit first")?;
                let path = history.terms().path.map(|path| dir.join(path));
                let (dir, id) = (dir.to_owned(), commit.id.to_string());
                app.open_revision(dir, id, path)?;
            }
            Self::Copy => {
                let id = app.selected_commit()?;
                context_menu::copy_bytes(id.as_bytes())?;
            }
            Self::Worktree => {
                let id = app.selected_commit()?;
                let nested = app
                    .history()
                    .is_some_and(|(d, _)| !d.as_os_str().is_empty());
                if nested || !app.current().tree.git {
                    return Err("Open this repository as a project of its own first".into());
                }
                let mut form = add::Form::new(app.current().tree.clone(), app.stores.clone());
                form.request.base = id.into();
                app.overlay.open(form);
            }
        }
        Ok(())
    }
}

impl App {
    /// The checkout that the window is about: the worktree, or in a folder of
    /// several the one of the selected change.
    fn checkout(&self) -> Result<PathBuf, String> {
        let w = self.current();
        if w.tree.git {
            return Ok(PathBuf::new());
        }
        let rows = w.change_rows();
        let selected = rows.selected(w.change).and_then(|line| rows.repo(line));
        let only = || (w.changes.groups.len() == 1).then_some(0);
        let group = selected.or_else(only).and_then(|i| w.changes.groups.get(i));
        let group = group.ok_or("Select a repository in Changes first")?;
        Ok(group.dir.clone())
    }

    /// The checkout of a path of the worktree, and the path in it.
    pub fn split_checkout(&self, path: &Path) -> (PathBuf, PathBuf) {
        let groups = &self.current().changes.groups;
        let group = groups.iter().find(|g| path.starts_with(&g.dir));
        let dir = group.map(|g| g.dir.clone()).unwrap_or_default();
        let path = path.strip_prefix(&dir).unwrap_or(path).to_owned();
        (dir, path)
    }

    fn open_history(&mut self, dir: PathBuf) -> Result<&mut History, String> {
        self.remember();
        self.focus_right = false;
        self.open_page(Page::History(dir));
        self.load()?;
        self.active_history()
    }

    fn show_file_history(&mut self, dir: PathBuf, path: &Path) -> Result<(), String> {
        let text = log::of_path(path).ok_or("This file name cannot be searched for")?;
        let history = self.open_history(dir)?;
        history.message = None;
        history.search(text);
        Ok(())
    }

    /// A click on a history beside the active tab selects it first.
    fn active_history(&mut self) -> Result<&mut History, String> {
        self.focus_right = false;
        if self.history().is_none() {
            let shown = crate::sync::panes(self);
            let tab = shown
                .into_iter()
                .find(|(_, p)| matches!(p, Page::History(_)));
            let tab = tab.map(|(i, _)| i).ok_or("Open the history first")?;
            self.remember();
            self.current_mut().select(tab);
            self.load()?;
        }
        self.history_mut()
            .ok_or_else(|| "Open the history first".into())
    }

    fn selected_commit(&self) -> Result<String, String> {
        let commit = self.history().and_then(|(_, h)| h.selected());
        Ok(commit.ok_or("Select a commit first")?.id.to_string())
    }

    /// The changes of a commit, at one of its files.
    pub fn open_revision(
        &mut self,
        dir: PathBuf,
        id: String,
        path: Option<PathBuf>,
    ) -> Result<(), String> {
        let scope = Scope {
            dir,
            set: Set::Commit(id),
        };
        let target = Target::All(scope.clone());
        self.open_review(scope)?;
        if let Some(path) = path {
            let root = &self.current().tree.root;
            match self.diffs.get(root, &target) {
                Some(view) => {
                    view.show_file(&path);
                }
                None => self.diffs.go = Some((target, Go::File(path))),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
