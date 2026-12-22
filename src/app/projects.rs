//! The project list in Workspace.
use super::*;

use crate::project_settings;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProjectAction {
    Open,
    Remove(usize),
    Fold(usize),
    Settings(usize),
}

pub const OPEN: Command = Command {
    id: "projects.open",
    name: "Open project",
    place: Place::Window,
    bindings: &[char('p')],
    help: HelpRow::Row(
        &["projects.open", "projects.remove"],
        "Add / remove a shared project",
    ),
    action: |_| Some(Action::Projects(ProjectAction::Open)),
    available: |app| app.shared,
};
pub const REMOVE: Command = Command {
    id: "projects.remove",
    name: "Remove project…",
    place: Place::Window,
    bindings: &[char('-')],
    help: HelpRow::Shared,
    action: |app| Some(Action::Projects(ProjectAction::Remove(app.selected))),
    available: |app| app.shared,
};
pub const SETTINGS: Command = Command {
    id: "projects.settings",
    name: "Project settings…",
    place: Place::Window,
    bindings: &[char('P')],
    help: HelpRow::Row(&["projects.settings"], "Settings of this project"),
    action: |app| {
        let tree = &app.trees.get(app.selected)?.tree;
        tree.git
            .then_some(Action::Projects(ProjectAction::Settings(app.selected)))
    },
    available: |app| app.trees.get(app.selected).is_some_and(|w| w.tree.git),
};

impl ProjectAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Fold(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Open | Self::Remove(_) if !app.shared => {
                return Err("Shared projects are disabled in isolated mode".into());
            }
            Self::Open => app.open_picker()?,
            Self::Remove(i) => {
                let project = &app.trees[i].tree.project;
                if !app.paths.contains(project) {
                    return Err("This repository is listed through its parent folder".into());
                }
                let ask = catalog::ask_to_remove(app, project.clone());
                app.overlay.open(ask);
            }
            Self::Settings(i) => {
                let project = &app.trees[i].tree.project;
                let page = project_settings::page::Page::new(project, app.stores.clone());
                app.overlay.open(page);
            }
            Self::Fold(i) => {
                let p = &app.trees[i].tree.project;
                if !app.collapsed.remove(p) {
                    app.collapsed.insert(p.clone());
                }
            }
        }
        Ok(())
    }
}
