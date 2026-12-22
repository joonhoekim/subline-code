//! Selecting, adding and refreshing worktrees.
use super::*;

use crate::{
    held, labels,
    project_settings::Script,
    projects::{self, Tree},
    remove,
    setup::{self, After},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorktreeAction {
    Add(usize),
    Switch(usize),
    /// Run the project's setup command again.
    Setup(usize),
    Remove(usize),
    /// Its name in the list and a note.
    Name(usize),
    Refresh,
}

pub const ADD: Command = Command {
    id: "worktrees.add",
    name: "Add worktree",
    place: Place::Window,
    bindings: &[char('w'), char('+')],
    help: HelpRow::Row(&["worktrees.add"], "Add a worktree to this project"),
    action: |app| Some(Action::Worktrees(WorktreeAction::Add(app.selected))),
    available: |app| app.trees.get(app.selected).is_some_and(|w| w.tree.git),
};
pub const SETUP: Command = Command {
    id: "worktrees.setup",
    name: "Run setup",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| Some(Action::Worktrees(WorktreeAction::Setup(app.selected))),
    available: |app| app.trees.get(app.selected).is_some_and(|w| w.tree.git),
};
pub const REMOVE: Command = Command {
    id: "worktrees.remove",
    name: "Remove worktree…",
    place: Place::Window,
    bindings: &[char('D')],
    help: HelpRow::Row(&["worktrees.remove"], "Remove this worktree"),
    action: |app| Some(Action::Worktrees(WorktreeAction::Remove(app.selected))),
    available: |app| app.trees.get(app.selected).is_some_and(|w| linked(&w.tree)),
};
pub const NAME: Command = Command {
    id: "worktrees.name",
    name: "Name and note…",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| Some(Action::Worktrees(WorktreeAction::Name(app.selected))),
    available: |app| !app.trees.is_empty(),
};
pub const NEXT: Command = Command {
    id: "worktrees.next",
    name: "Next worktree",
    place: Place::Window,
    bindings: &[Binding::new(Key::Right), char('l')],
    help: HelpRow::Row(&["worktrees.previous", "worktrees.next"], "Switch worktree"),
    action: |app| step(app, 1),
    available: |app| app.trees.len() > 1,
};
pub const PREVIOUS: Command = Command {
    id: "worktrees.previous",
    name: "Previous worktree",
    place: Place::Window,
    bindings: &[Binding::new(Key::Left), char('h')],
    help: HelpRow::Shared,
    action: |app| step(app, -1),
    available: |app| app.trees.len() > 1,
};
pub const REFRESH: Command = Command {
    id: "worktrees.refresh",
    name: "Refresh",
    place: Place::Window,
    bindings: &[char('r')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Worktrees(WorktreeAction::Refresh)),
    available: |_| true,
};

/// Whether it is a worktree beside the main checkout.
pub fn linked(tree: &Tree) -> bool {
    tree.git && tree.root != tree.project
}

fn step(app: &App, delta: i32) -> Option<Action> {
    let next = app.neighbour(delta, true)?;
    Some(Action::Worktrees(WorktreeAction::Switch(next)))
}

impl WorktreeAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Add(i) => {
                let project = &app.trees[i].tree;
                let source = if project.project == app.current().tree.project {
                    &app.current().tree
                } else {
                    project
                };
                if !source.git {
                    return Err("Choose a Git project to add a worktree".into());
                }
                let form = add::Form::new(source.clone(), app.stores.clone());
                app.overlay.open(form);
            }
            Self::Setup(i) => {
                app.switch(i)?;
                let tree = app.current().tree.clone();
                let stores = app.stores.clone();
                if let Some(from) = held::source(&tree.root).map_err(|e| clean(&e))? {
                    app.overlay
                        .open(held::dialog::Dialog::new(tree, from, stores));
                    return Ok(());
                }
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let settings = stores.load(&tree.project);
                    let _ = tx.send(match settings.script("setup") {
                        Script::Ready(text) => setup::start(&tree, &settings, &text, &After::Shell),
                        Script::None => Err(setup::MISSING.into()),
                        Script::Unapproved(_) => Err(setup::UNAPPROVED.into()),
                    });
                });
                app.starting = Some(rx);
            }
            Self::Remove(i) => {
                let Some(tree) = app.trees.get(i).map(|w| &w.tree) else {
                    return Ok(());
                };
                if !linked(tree) {
                    return Err("The main checkout cannot be removed".into());
                }
                if let Some(why) = app.works_in(&tree.root) {
                    return Err(format!("{why}. Wait for it or cancel it"));
                }
                let dialog = remove::dialog::Dialog::new(tree, app.stores.clone());
                app.overlay.open(dialog);
            }
            Self::Switch(i) => {
                app.switch(i)?;
                if app.current().tabs.is_empty()
                    && let Some(id) = app.current().lead()
                {
                    app.current_mut().open(Page::Terminal(id));
                    app.load()?;
                }
                if !app
                    .terminal()
                    .is_some_and(|id| app.current().restored.contains_key(&id))
                {
                    app.request_focus();
                }
            }
            Self::Name(i) => {
                if let Some(w) = app.trees.get(i) {
                    let dialog = labels::dialog::Dialog::new(app, &w.tree);
                    app.overlay.open(dialog);
                }
            }
            Self::Refresh => app.refresh()?,
        }
        Ok(())
    }
}

impl App {
    /// What this window runs in a worktree that a removal would cut off.
    pub fn works_in(&self, root: &std::path::Path) -> Option<&'static str> {
        let desk = self.commits.desk(root);
        if desk.is_some_and(|d| d.run.is_some()) {
            return Some("A commit runs in this worktree");
        }
        let runs = self.branches.runs(root);
        runs.then_some("Git is running in this worktree")
    }

    pub fn switch(&mut self, index: usize) -> Result<(), String> {
        self.starting = None;
        self.remember();
        self.current_mut().files.show(None, 0)?;
        if index != self.selected && self.labels.unread(&self.roots[index]) {
            self.set_unread(index, false);
        }
        self.selected = index;
        self.workspace_view.follow();
        self.collapsed.remove(&self.trees[index].tree.project);
        if let Some(folder) = &self.trees[index].tree.folder {
            self.collapsed.remove(folder);
        }
        self.focus_right = false;
        self.diffs.focus = false;
        self.wide = false;
        self.pending = None;
        let w = self.current_mut();
        w.files.refresh();
        if w.panel == Panel::Changes || w.tabs.iter().any(|t| t.page.target().is_some()) {
            w.refresh_changes()
        }
        self.load()
    }

    pub fn rediscover(&mut self) -> Result<(), String> {
        let paths = if self.shared {
            registry::read().map_err(|e| clean(&e.to_string()))?
        } else {
            self.paths.clone()
        };
        let trees = if self.shared {
            projects::registered(&paths)
        } else {
            projects::discover(&paths)
        };
        self.replace_catalog(paths, trees)
    }

    pub fn refresh(&mut self) -> Result<(), String> {
        self.forge.refresh();
        self.rediscover()?;
        if self.trees.is_empty() {
            return Ok(());
        }
        let w = self.current_mut();
        w.files.show(None, 0)?;
        w.files.refresh();
        if w.panel == Panel::Changes || w.tabs.iter().any(|t| t.page.target().is_some()) {
            w.refresh_changes()
        }
        self.load()
    }

    pub fn reveal(&mut self, path: PathBuf) -> Result<(), String> {
        self.rediscover()?;

        let index = self
            .roots
            .iter()
            .position(|p| *p == path)
            .ok_or_else(|| format!("Worktree at {}. Refresh with r.", path.display()))?;
        self.switch(index)
    }
}

#[cfg(test)]
mod tests;
