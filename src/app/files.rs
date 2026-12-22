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
    /// Show a picture larger or smaller.
    Zoom(usize, bool),
    /// Show all of a picture.
    Fit(usize),
    /// Go to the first or the last row of a table.
    End(usize, bool),
    /// Choose from the links of the document.
    Links(usize),
    /// Copy the path and the line.
    CopyPlace(usize),
    /// Follow a link, by its position in the document.
    Link(usize, usize),
}

pub const OPEN: Command = Command {
    id: "files.open",
    name: "Open file by name",
    place: crate::keys::Place::Window,
    bindings: &[ctrl('p').once()],
    help: HelpRow::Own,
    action: |app| has_tree(app).then_some(Action::Files(FileAction::Open)),
    available: has_tree,
};

pub const FIND: Command = Command {
    id: "files.find",
    name: "Find in file",
    place: crate::keys::Place::File,
    bindings: &[ctrl('f').once()],
    help: HelpRow::Own,
    action: |app| app.searchable().map(|i| find(Control::Show(i))),
    available: |app| app.searchable().is_some(),
};
pub const FIND_NEXT: Command = Command {
    id: "files.find-next",
    name: "Next match",
    place: crate::keys::Place::File,
    bindings: &[Binding::new(Key::F(3))],
    help: HelpRow::Row(
        &["files.find-next", "files.find-previous"],
        "Next / previous match in the file",
    ),
    action: |app| app.finding().map(|_| find(Control::Step(1))),
    available: |app| app.finding().is_some(),
};
pub const FIND_PREVIOUS: Command = Command {
    id: "files.find-previous",
    name: "Previous match",
    place: crate::keys::Place::File,
    bindings: &[alt_key(Key::F(3), KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| app.finding().map(|_| find(Control::Step(-1))),
    available: |app| app.finding().is_some(),
};
pub const EDIT: Command = Command {
    id: "files.edit",
    name: "Edit file",
    place: crate::keys::Place::File,
    bindings: &[char('e')],
    help: HelpRow::Row(&["files.edit"], "Edit the current file"),
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Edit(i))),
    available: |app| open_file(app).is_some(),
};
pub const WRAP: Command = Command {
    id: "files.wrap",
    name: "Toggle word wrap",
    place: crate::keys::Place::File,
    // Legacy terminals encode Ctrl+Shift+G as Ctrl+G.
    bindings: &[ctrl('g').once()],
    help: HelpRow::Row(&["files.wrap"], "Toggle word wrap in a file"),
    action: |app| source(app).map(|i| Action::Files(FileAction::Wrap(i))),
    available: |app| source(app).is_some(),
};
pub const READ: Command = Command {
    id: "files.read",
    name: "Read, table or source",
    place: crate::keys::Place::File,
    bindings: &[char('m').once()],
    help: HelpRow::Row(&["files.read"], "Markdown or table / its source"),
    action: |app| two_views(app).map(|i| Action::Files(FileAction::Read(i))),
    available: |app| two_views(app).is_some(),
};
pub const LARGER: Command = Command {
    id: "files.larger",
    name: "Show picture larger",
    place: crate::keys::Place::File,
    bindings: &[char('+'), char('=')],
    help: HelpRow::Row(
        &["files.larger", "files.smaller", "files.fit"],
        "Picture larger / smaller / whole",
    ),
    action: |app| picture_tab(app).map(|i| Action::Files(FileAction::Zoom(i, true))),
    available: |app| picture(app).is_some(),
};
pub const SMALLER: Command = Command {
    id: "files.smaller",
    name: "Show picture smaller",
    place: crate::keys::Place::File,
    bindings: &[char('-')],
    help: HelpRow::Shared,
    action: |app| picture_tab(app).map(|i| Action::Files(FileAction::Zoom(i, false))),
    available: |app| picture(app).is_some(),
};
pub const FIT: Command = Command {
    id: "files.fit",
    name: "Show whole picture",
    place: crate::keys::Place::File,
    bindings: &[char('0')],
    help: HelpRow::Shared,
    action: |app| picture_tab(app).map(|i| Action::Files(FileAction::Fit(i))),
    available: |app| picture(app).is_some(),
};
pub const TOP: Command = Command {
    id: "files.top",
    name: "First row of the table",
    place: crate::keys::Place::File,
    bindings: &[Binding::new(Key::Home)],
    help: HelpRow::Row(
        &["files.top", "files.bottom"],
        "First / last row of a table",
    ),
    action: |app| table(app).map(|i| Action::Files(FileAction::End(i, false))),
    available: |app| table(app).is_some(),
};
pub const BOTTOM: Command = Command {
    id: "files.bottom",
    name: "Last row of the table",
    place: crate::keys::Place::File,
    bindings: &[Binding::new(Key::End)],
    help: HelpRow::Shared,
    action: |app| table(app).map(|i| Action::Files(FileAction::End(i, true))),
    available: |app| table(app).is_some(),
};
pub const LINKS: Command = Command {
    id: "files.links",
    name: "Links in file",
    place: crate::keys::Place::File,
    bindings: &[char('L').once()],
    help: HelpRow::Row(&["files.links"], "Links of a Markdown file"),
    action: |app| markdown(app).map(|i| Action::Files(FileAction::Links(i))),
    available: |app| markdown(app).is_some(),
};
pub const PAN_LEFT: Command = Command {
    id: "files.pan-left",
    name: "Pan file left",
    place: crate::keys::Place::File,
    bindings: &[alt_key(Key::Left, KeyModifiers::CONTROL)],
    help: HelpRow::Row(
        &["files.pan-left", "files.pan-right"],
        "Pan a file · Shift+wheel",
    ),
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Pan(i, -8))),
    available: |app| open_file(app).is_some(),
};
pub const PAN_RIGHT: Command = Command {
    id: "files.pan-right",
    name: "Pan file right",
    place: crate::keys::Place::File,
    bindings: &[alt_key(Key::Right, KeyModifiers::CONTROL)],
    help: HelpRow::Shared,
    action: |app| open_file(app).map(|i| Action::Files(FileAction::Pan(i, 8))),
    available: |app| open_file(app).is_some(),
};

pub const COPY_PLACE: Command = Command {
    id: "files.copy-place",
    name: "Copy path and line",
    place: crate::keys::Place::File,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| lines(app).map(|i| Action::Files(FileAction::CopyPlace(i))),
    available: |app| lines(app).is_some(),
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

fn table(app: &App) -> Option<usize> {
    let table = |i: &usize| app.file_preview(*i).is_some_and(Preview::shows_table);
    open_file(app).filter(table)
}

/// The active tab, when its file can be shown in another form than its text.
fn two_views(app: &App) -> Option<usize> {
    let both = |file: &Preview| file.is_markdown() || file.is_table();
    open_file(app).filter(|&i| app.file_preview(i).is_some_and(both))
}

fn markdown(app: &App) -> Option<usize> {
    open_file(app).filter(|&i| app.file_preview(i).is_some_and(Preview::is_markdown))
}

fn picture(app: &App) -> Option<usize> {
    let picture = |i: &usize| app.file_preview(*i).is_some_and(|f| f.picture().is_some());
    open_file(app).filter(picture)
}

/// The active tab of a picture. The keys of a picture that cannot be shown do
/// nothing, and never what they do elsewhere in the window.
fn picture_tab(app: &App) -> Option<usize> {
    // Without a preview the file could not be read.
    open_file(app).filter(|&i| app.file_preview(i).is_none_or(Preview::is_picture))
}

/// The active tab, when what it shows stands on lines of the file. A record of
/// a table can take several.
pub(super) fn lines(app: &App) -> Option<usize> {
    open_file(app).filter(|&i| app.file_preview(i).is_none_or(Preview::has_lines))
}

/// The active tab, when it shows the lines of a file as they are.
fn source(app: &App) -> Option<usize> {
    let lines = |file: &Preview| file.shows_text() && !file.is_reading();
    open_file(app).filter(|&i| app.file_preview(i).is_none_or(lines))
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
            Self::Zoom(i, larger) => app.adjust_file(i, |file| {
                if let Some(picture) = file.picture() {
                    picture.zoom(larger);
                }
            }),
            Self::End(i, last) => app.adjust_file(i, |file| {
                file.scroll(if last { i32::MAX } else { -i32::MAX });
            }),
            Self::Fit(i) => app.adjust_file(i, |file| {
                if let Some(picture) = file.picture() {
                    picture.fit();
                }
            }),
            Self::Links(i) => {
                if let Some(dialog) = links::Dialog::open(app, i) {
                    app.overlay.open(dialog);
                }
            }
            Self::Link(i, link) => app.follow_link(i, link)?,
            Self::CopyPlace(i) => {
                let w = app.current();
                let Some(Page::File(path)) = w.tabs.get(i).map(|t| &t.page) else {
                    return Ok(());
                };
                let file = app.file_preview(i);
                let lines = file.map_or(0..=0, Preview::chosen_lines);
                let (first, last) = (lines.start() + 1, lines.end() + 1);
                let short = path.strip_prefix(w.files.root()).unwrap_or(path);
                let mut text = short.as_os_str().as_encoded_bytes().to_vec();
                text.extend(format!(":{first}").bytes());
                if last > first {
                    text.extend(format!("-{last}").bytes());
                }
                context_menu::copy_bytes(&text)?;
            }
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
