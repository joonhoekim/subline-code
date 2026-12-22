//! The Changes panel.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChangeAction {
    /// Fold or unfold a folder by its line in the panel.
    Fold(usize),
    FoldParent,
    Tree(bool),
}

pub const TREE: Command = Command {
    name: "Show changes as list or tree",
    key: "o",
    bindings: &[char('o')],
    help: HelpRow::Group(|_| ("o / Backspace", "List or tree / fold parent in Changes")),
    action: |app| {
        in_changes(app).then(|| Action::Changes(ChangeAction::Tree(!app.current().change_tree)))
    },
    available: in_changes,
};
pub const FOLD_PARENT: Command = Command {
    name: "Fold parent folder",
    key: "Backspace",
    bindings: &[Binding::new(Key::Backspace)],
    help: HelpRow::Shared,
    action: |app| in_changes(app).then_some(Action::Changes(ChangeAction::FoldParent)),
    available: in_changes,
};

fn in_changes(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    app.focus_right && tree.is_some_and(|w| w.panel == Panel::Changes)
}

impl ChangeAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::FoldParent)
    }

    pub fn run(self, app: &mut App) {
        if !app.attached {
            app.focus_right = true;
        }
        let w = app.current_mut();
        match self {
            Self::Fold(line) => w.toggle_changes(line),
            Self::FoldParent => w.fold_change_parent(),
            Self::Tree(tree) => w.set_change_tree(tree),
        }
    }
}

#[cfg(test)]
mod tests;
