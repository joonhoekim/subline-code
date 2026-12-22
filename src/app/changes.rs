//! The Changes panel.
use super::*;
use crate::widgets::Edit;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChangeAction {
    /// Fold or unfold a folder by its line in the panel.
    Fold(usize),
    FoldParent,
    Tree(bool),
    /// Type the name of a file to show only what matches.
    Filter,
    Unfilter,
}

pub const TREE: Command = Command {
    id: "changes.tree",
    name: "Show changes as list or tree",
    place: Place::Changes,
    bindings: &[char('o')],
    help: HelpRow::Row(
        &["changes.tree", "changes.fold-parent"],
        "List or tree / fold parent in Changes",
    ),
    action: |app| {
        in_changes(app).then(|| Action::Changes(ChangeAction::Tree(!app.current().change_tree)))
    },
    available: in_changes,
};
pub const FOLD_PARENT: Command = Command {
    id: "changes.fold-parent",
    name: "Fold parent folder",
    place: Place::Changes,
    bindings: &[Binding::new(Key::Backspace)],
    help: HelpRow::Shared,
    action: |app| in_changes(app).then_some(Action::Changes(ChangeAction::FoldParent)),
    available: in_changes,
};

pub const FILTER: Command = Command {
    id: "changes.filter",
    name: "Filter changes",
    place: Place::Changes,
    bindings: &[ctrl('f').once()],
    help: HelpRow::Row(&["changes.filter"], "Filter the files in Changes"),
    action: |app| in_changes(app).then_some(Action::Changes(ChangeAction::Filter)),
    available: in_changes,
};
pub const UNFILTER: Command = Command {
    id: "changes.unfilter",
    name: "Show all changes",
    place: Place::Changes,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| filtered(app).then_some(Action::Changes(ChangeAction::Unfilter)),
    available: filtered,
};

fn filtered(app: &App) -> bool {
    in_changes(app) && app.current().change_filter.open
}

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
            Self::Filter => {
                w.change_filter.text.move_to_end();
                (w.change_filter.open, w.change_filter.typing) = (true, true);
                app.filter_changes();
            }
            Self::Unfilter => {
                w.change_filter = Default::default();
                app.filter_changes();
            }
        }
    }
}

impl App {
    fn filter_changes(&mut self) {
        self.current_mut().filter_changes();
        self.drop_old_marks();
    }

    /// Keys for the filter while it is typed. None leaves an event to the
    /// window.
    pub fn filter_input(&mut self, e: &Event) -> Option<Result<bool, String>> {
        if !filtered(self) || !self.current().change_filter.typing {
            return None;
        }
        let filter = &mut self.current_mut().change_filter;
        let changed = match e {
            Event::Paste(text) => {
                filter.text.insert_clipped(text, 256);
                true
            }
            Event::Key(k) => match k.code {
                Key::Esc => {
                    ChangeAction::Unfilter.run(self);
                    return Some(Ok(true));
                }
                Key::Enter => {
                    filter.typing = false;
                    return Some(Ok(true));
                }
                Key::Up | Key::Down | Key::Tab | Key::BackTab => {
                    filter.typing = false;
                    return None;
                }
                _ => match filter.text.key(k) {
                    Ok(Edit::Ignored) => return None,
                    edit => edit == Ok(Edit::Changed),
                },
            },
            _ => return None,
        };
        if changed {
            self.filter_changes();
        }
        Some(Ok(true))
    }
}

#[cfg(test)]
mod tests;
