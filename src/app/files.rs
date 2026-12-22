//! Actions on an open file.
use super::*;

use crate::{
    files::{self, Place, Preview},
    find::Control,
    links, quick_open,
};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileAction {
    Edit(usize),
    Wrap(usize),
    Pan(usize, i32),
    /// Ask for a file by name.
    Open,
    Find(Control),
    /// Switch between the reading view and the source of Markdown.
    Read(usize),
    /// Choose from the links of the document.
    Links(usize),
    /// Follow a link, by its position in the document.
    Link(usize, usize),
}

pub const OPEN: Command = Command {
    name: "Open file by name",
    key: "Ctrl+P",
    bindings: &[ctrl('p').once(), ctrl('P').once()],
    help: HelpRow::Own,
    action: |app| has_tree(app).then_some(Action::Files(FileAction::Open)),
    available: has_tree,
};

pub const FIND: Command = Command {
    name: "Find in file",
    key: "Ctrl+F",
    bindings: &[ctrl('f').once(), ctrl('F').once()],
    help: HelpRow::Own,
    action: |app| app.searchable().map(|i| find(Control::Show(i))),
    available: |app| app.searchable().is_some(),
};
pub const FIND_NEXT: Command = Command {
    name: "Next match",
    key: "F3",
    bindings: &[Binding::new(Key::F(3))],
    help: HelpRow::Group(|_| ("F3 / Shift+F3", "Next / previous match in the file")),
    action: |app| app.finding().map(|_| find(Control::Step(1))),
    available: |app| app.finding().is_some(),
};
pub const FIND_PREVIOUS: Command = Command {
    name: "Previous match",
    key: "Shift+F3",
    bindings: &[alt_key(Key::F(3), KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| app.finding().map(|_| find(Control::Step(-1))),
    available: |app| app.finding().is_some(),
};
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
    action: |app| source(app).map(|i| Action::Files(FileAction::Wrap(i))),
    available: |app| source(app).is_some(),
};
pub const READ: Command = Command {
    name: "Read or show source",
    key: "m",
    bindings: &[char('m').once()],
    help: HelpRow::Group(|_| ("m", "Read a Markdown file or show its source")),
    action: |app| markdown(app).map(|i| Action::Files(FileAction::Read(i))),
    available: |app| markdown(app).is_some(),
};
pub const LINKS: Command = Command {
    name: "Links in file",
    key: "Shift+L",
    bindings: &[char('L').once()],
    help: HelpRow::Group(|_| ("Shift+L", "Links of a Markdown file")),
    action: |app| markdown(app).map(|i| Action::Files(FileAction::Links(i))),
    available: |app| markdown(app).is_some(),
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

fn find(control: Control) -> Action {
    Action::Files(FileAction::Find(control))
}

fn has_tree(app: &App) -> bool {
    app.trees.get(app.selected).is_some()
}

/// The active tab, when it shows a file.
fn open_file(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    matches!(w.page(), Some(Page::File(_)))
        .then_some(w.active)
        .flatten()
}

fn markdown(app: &App) -> Option<usize> {
    open_file(app).filter(|&i| app.file_preview(i).is_some_and(Preview::is_markdown))
}

/// The active tab, when it shows the lines of a file as they are.
fn source(app: &App) -> Option<usize> {
    open_file(app).filter(|&i| !app.file_preview(i).is_some_and(Preview::is_reading))
}

impl FileAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::Edit(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Wrap(i) => app.adjust_file(i, Preview::toggle_wrap),
            Self::Pan(i, delta) => app.adjust_file(i, |file| file.scroll_x(delta)),
            Self::Read(i) => {
                app.adjust_file(i, Preview::toggle_reading);
                if app.current().active == Some(i) {
                    app.restart_find();
                }
            }
            Self::Links(i) => {
                if let Some(dialog) = links::Dialog::open(app, i) {
                    app.overlay.open(dialog);
                }
            }
            Self::Link(i, link) => app.follow_link(i, link)?,
            Self::Find(control) => app.run_find(control)?,
            Self::Open => {
                let dialog = quick_open::Dialog::open(app);
                app.overlay.open(dialog);
            }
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
                    wrap: app.current().tabs[i].text_view.wrap,
                });
            }
        }
        Ok(())
    }
}

impl App {
    /// Show a file of the selected worktree in a tab, at a position if given.
    pub fn open_file(&mut self, path: &Path, place: Option<Place>) -> Result<(), String> {
        self.remember();
        let view = files::first_view(&self.preferences, path);
        let w = self.current_mut();
        w.files.open_path(path)?;
        w.open_as(Page::File(path.into()), view);
        self.focus_right = false;
        self.load()?;
        if let Some(place) = place
            && let Some(file) = self.current().files.preview()
        {
            file.go(place);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
