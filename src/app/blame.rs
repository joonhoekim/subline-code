//! Who last changed a line, from a file or a diff.
use super::*;

use crate::{
    blame::{Blame, Subject, Version},
    changes::{
        Key as Changed, Kind,
        load::{Scope, Set},
        patch::Change,
    },
    diff::Spot,
    notes::Side,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlameAction {
    /// The file in a tab, at the line that is read there.
    Tab(usize),
    Row(usize),
    /// The commit of the selected line, at this file.
    Open,
    /// The file as it was before that commit.
    Before,
    Copy,
}

pub const SHOW: Command = Command {
    id: "blame.show",
    name: "Blame this line",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| {
        let tab = app.trees.get(app.selected)?.active?;
        let page = &app.current().tabs[tab].page;
        let has = files::lines(app).is_some() || page.target().is_some_and(|t| !t.is_pull());
        has.then_some(Action::Blame(BlameAction::Tab(tab)))
    },
    available: |app| (SHOW.action)(app).is_some(),
};

impl BlameAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        const FIRST: &str = "Select a line of a commit first";
        match self {
            Self::Tab(tab) => {
                let (subject, line) = app.blame_subject(tab)?;
                app.open_blame(subject, line)?;
            }
            Self::Row(row) => {
                app.focus_right = false;
                let w = app.current_mut();
                if let Some(Page::Blame(subject)) = w.page().cloned()
                    && let Some(blame) = w.blame_mut(&subject)
                {
                    blame.list.select(row);
                }
            }
            Self::Open => {
                let (subject, commit, _) = app.blamed().ok_or(FIRST)?;
                if commit.id.is_empty() {
                    return Err("This line is not committed yet".into());
                }
                let (dir, id) = (subject.dir.clone(), commit.id.clone());
                let path = dir.join(&commit.path);
                app.open_revision(dir, id, Some(path))?;
            }
            Self::Before => {
                let (subject, commit, line) = app.blamed().ok_or(FIRST)?;
                let previous = commit.previous.clone();
                let (id, path) = previous.ok_or("This commit added the file")?;
                let subject = Subject {
                    dir: subject.dir.clone(),
                    path,
                    version: Version::Commit(id),
                };
                app.open_blame(subject, line.saturating_sub(1) as usize)?;
            }
            Self::Copy => {
                let (_, commit, _) = app.blamed().ok_or(FIRST)?;
                if commit.id.is_empty() {
                    return Err("This line is not committed yet".into());
                }
                context_menu::copy_bytes(commit.id.as_bytes())?;
            }
        }
        Ok(())
    }
}

impl App {
    fn open_blame(&mut self, subject: Subject, line: usize) -> Result<(), String> {
        self.remember();
        self.focus_right = false;
        self.open_page(Page::Blame(subject.clone()));
        match self.current_mut().blame_mut(&subject) {
            Some(blame) => blame.list.select(line),
            None => self.current_mut().blames.push((subject, Blame::at(line))),
        }
        self.load()
    }

    /// What a tab shows at its cursor, and the line of it from zero.
    fn blame_subject(&self, tab: usize) -> Result<(Subject, usize), String> {
        let w = self.current();
        match w.tabs.get(tab).map(|t| &t.page) {
            Some(Page::File(path)) => {
                let file = self.file_preview(tab);
                if file.is_some_and(|file| !file.has_lines()) {
                    return Err("There is no line of the file here".into());
                }
                let path = path.strip_prefix(w.files.root());
                let path = path.map_err(|_| "This file is not in the worktree")?;
                let (dir, path) = self.split_checkout(path);
                let height = usize::from(self.layout.body.height);
                let line = file.map_or(0, |file| file.here(height));
                let version = Version::Worktree;
                Ok((Subject { dir, path, version }, line))
            }
            Some(Page::Diff(key)) => {
                let (dir, _) = self.split_checkout(&key.path);
                let scope = Scope {
                    dir,
                    set: Set::of(key.kind),
                };
                self.blame_in(tab, &scope)
            }
            Some(Page::Review(scope)) => self.blame_in(tab, scope),
            _ => Err("Open a file or a diff first".into()),
        }
    }

    /// The version of a line in a diff: the old one of a removed line.
    fn blame_in(&self, tab: usize, scope: &Scope) -> Result<(Subject, usize), String> {
        let view = self.view(tab).ok_or("The diff is not there yet")?;
        let files = view.document().ok_or("The diff is not there yet")?.files();
        let index = view.file().ok_or("Move to a file first")?;
        let file = files.get(index).ok_or("Move to a file first")?;
        let line = match view.cursor() {
            Spot::Line(f, line) if f == index => file.lines.get(line),
            _ => None,
        };
        let line = line.or_else(|| file.lines.iter().find(|l| l.change != Change::Context));
        let old = line.is_some_and(|l| l.new.is_none());
        let side = if old { Side::Old } else { Side::New };
        let path = match (&file.from, old) {
            (Some(from), true) => from,
            _ => &file.path,
        };
        let version = self.version(scope, &file.path, side)?;
        let subject = Subject {
            dir: scope.dir.clone(),
            path: path.strip_prefix(&scope.dir).unwrap_or(path).into(),
            version,
        };
        let number = line.and_then(|l| side.number(l)).unwrap_or(1);
        Ok((subject, number.saturating_sub(1) as usize))
    }

    fn version(
        &self,
        scope: &Scope,
        path: &std::path::Path,
        side: Side,
    ) -> Result<Version, String> {
        let head = || Version::Commit("HEAD".into());
        Ok(match (&scope.set, side) {
            (Set::Changes | Set::Untracked | Set::Conflicts, Side::New) => Version::Worktree,
            (Set::Changes | Set::Untracked, Side::Old) | (Set::Staged, Side::New) => Version::Index,
            (Set::Staged | Set::Conflicts, Side::Old) => head(),
            (Set::Commit(id), Side::New) => Version::Commit(id.clone()),
            (Set::Commit(id), Side::Old) => Version::Commit(format!("{id}^")),
            (Set::Pull(_), _) => {
                return Err(
                    "Blame needs a worktree of the pull request, which its page can make".into(),
                );
            }
            (Set::Branch, side) => {
                let key = Changed {
                    path: path.into(),
                    kind: Kind::Committed,
                };
                let mut items = self.current().changes.items.iter();
                let change = items.find(|c| c.key == key);
                let range = change.and_then(|c| c.comparison.as_ref());
                let range = range.ok_or("The list of changes is not there yet")?;
                Version::Commit(range.revision(side).to_owned())
            }
        })
    }
}

#[cfg(test)]
mod tests;
