//! The project list in Workspace.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProjectAction {
    Open,
    Remove(usize),
    Fold(usize),
}

pub const OPEN: Command = Command {
    name: "Open project",
    key: "p",
    bindings: &[char('p')],
    help: HelpRow::Group(|_| ("p  /  -", "Add / remove a shared project")),
    action: |_| Some(Action::Projects(ProjectAction::Open)),
    available: |app| app.shared,
};
pub const REMOVE: Command = Command {
    name: "Remove project…",
    key: "-",
    bindings: &[char('-')],
    help: HelpRow::Shared,
    action: |app| Some(Action::Projects(ProjectAction::Remove(app.selected))),
    available: |app| app.shared,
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
