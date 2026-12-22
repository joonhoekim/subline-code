//! Actions on an open file.
use super::*;

use crate::files::Preview;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileAction {
    Edit(usize),
    Wrap(usize),
    Pan(usize, i32),
}

pub const EDIT: Command = Command {
    name: "Edit file",
    key: "e",
    bindings: &[char('e')],
    help: HelpRow::Group(|_| ("e", "Edit the current file")),
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Edit(i))),
    available: |app| open_file(app).is_some(),
};
pub const WRAP: Command = Command {
    name: "Toggle word wrap",
    key: "Ctrl+Shift+G",
    // Legacy terminals encode Ctrl+Shift+G as Ctrl+G.
    bindings: &[ctrl('g').once(), ctrl('G').once()],
    help: HelpRow::Group(|_| ("Ctrl+Shift+G", "Toggle word wrap in a file or diff")),
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Wrap(i))),
    available: |app| open_file(app).is_some(),
};
pub const PAN_LEFT: Command = Command {
    name: "Pan file left",
    key: "Ctrl+←",
    bindings: &[alt_key(Key::Left, KeyModifiers::CONTROL)],
    help: HelpRow::Group(|_| ("Ctrl+←→", "Pan file or diff · Shift+wheel")),
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Pan(i, -8))),
    available: |app| open_file(app).is_some(),
};
pub const PAN_RIGHT: Command = Command {
    name: "Pan file right",
    key: "Ctrl+→",
    bindings: &[alt_key(Key::Right, KeyModifiers::CONTROL)],
    help: HelpRow::Shared,
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Pan(i, 8))),
    available: |app| open_file(app).is_some(),
};

/// The active tab, when it shows a file.
fn open_file(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    matches!(w.page(), Some(Page::File(_)))
        .then_some(w.active)
        .flatten()
}

impl FileAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::Edit(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Wrap(i) => app.adjust_file(i, Preview::toggle_wrap),
            Self::Pan(i, delta) => app.adjust_file(i, |file| file.scroll_x(delta)),
            Self::Edit(i) => {
                let Some(Page::File(path)) = app.current().tabs.get(i).map(|t| &t.page) else {
                    return Ok(());
                };
                let path = path.clone();
                if app.current().active != Some(i) {
                    app.remember();
                    app.current_mut().select(i);
                    app.load()?;
                }
                app.focus_right = false;
                app.edit = Some(editor::Request {
                    path,
                    root: app.current().tree.root.clone(),
                    top: app.current().files.top(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
