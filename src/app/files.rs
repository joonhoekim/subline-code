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
    /// Select lines from the keyboard, up or down.
    Select(usize, i32),
    Unselect(usize),
    /// Copy the selected text.
    Copy(usize),
    /// Copy the selected text with its file and lines.
    Quote(usize),
    /// Copy the path and the line.
    CopyPlace(usize),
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
    name: "Read, table or source",
    key: "m",
    bindings: &[char('m').once()],
    help: HelpRow::Group(|_| ("m", "Markdown or table / its source")),
    action: |app| two_views(app).map(|i| Action::Files(FileAction::Read(i))),
    available: |app| two_views(app).is_some(),
};
pub const LARGER: Command = Command {
    name: "Show picture larger",
    key: "+",
    bindings: &[char('+'), char('=')],
    help: HelpRow::Group(|_| ("+  -  0", "Picture larger / smaller / whole")),
    action: |app| picture(app).map(|i| Action::Files(FileAction::Zoom(i, true))),
    available: |app| picture(app).is_some(),
};
pub const SMALLER: Command = Command {
    name: "Show picture smaller",
    key: "-",
    bindings: &[char('-')],
    help: HelpRow::Shared,
    action: |app| picture(app).map(|i| Action::Files(FileAction::Zoom(i, false))),
    available: |app| picture(app).is_some(),
};
pub const FIT: Command = Command {
    name: "Show whole picture",
    key: "0",
    bindings: &[char('0')],
    help: HelpRow::Shared,
    action: |app| picture(app).map(|i| Action::Files(FileAction::Fit(i))),
    available: |app| picture(app).is_some(),
};
pub const TOP: Command = Command {
    name: "First row of the table",
    key: "Home",
    bindings: &[Binding::new(Key::Home)],
    help: HelpRow::Group(|_| ("Home / End", "First / last row of a table")),
    action: |app| table(app).map(|i| Action::Files(FileAction::End(i, false))),
    available: |app| table(app).is_some(),
};
pub const BOTTOM: Command = Command {
    name: "Last row of the table",
    key: "End",
    bindings: &[Binding::new(Key::End)],
    help: HelpRow::Shared,
    action: |app| table(app).map(|i| Action::Files(FileAction::End(i, true))),
    available: |app| table(app).is_some(),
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

pub const SELECT_UP: Command = Command {
    name: "Select lines up",
    key: "Shift+↑",
    bindings: &[alt_key(Key::Up, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| shown(app).map(|i| Action::Files(FileAction::Select(i, -1))),
    available: |app| shown(app).is_some(),
};
pub const SELECT_DOWN: Command = Command {
    name: "Select lines down",
    key: "Shift+↓",
    bindings: &[alt_key(Key::Down, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| shown(app).map(|i| Action::Files(FileAction::Select(i, 1))),
    available: |app| shown(app).is_some(),
};
pub const COPY: Command = Command {
    name: "Copy selection",
    key: "y",
    bindings: &[char('y').once()],
    help: HelpRow::Group(|_| ("y  /  Shift+Y", "Copy the selected text / with its place")),
    action: |app| selected(app).map(|i| Action::Files(FileAction::Copy(i))),
    available: |app| selected(app).is_some(),
};
pub const QUOTE: Command = Command {
    name: "Copy selection with file and lines",
    key: "Shift+Y",
    bindings: &[char('Y').once()],
    help: HelpRow::Shared,
    action: |app| selected(app).map(|i| Action::Files(FileAction::Quote(i))),
    available: |app| selected(app).is_some(),
};
pub const UNSELECT: Command = Command {
    name: "Clear selection",
    key: "Esc",
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| selected(app).map(|i| Action::Files(FileAction::Unselect(i))),
    available: |app| selected(app).is_some(),
};
pub const COPY_PLACE: Command = Command {
    name: "Copy path and line",
    key: "",
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| open_file(app).map(|i| Action::Files(FileAction::CopyPlace(i))),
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

/// The active tab, when it shows a file and has the keyboard.
fn shown(app: &App) -> Option<usize> {
    open_file(app)
        .filter(|&i| !app.focus_right && app.file_preview(i).is_some_and(Preview::shows_text))
}

/// The same, when text is selected in it.
fn selected(app: &App) -> Option<usize> {
    shown(app).filter(|&i| app.file_preview(i).is_some_and(Preview::has_selection))
}

/// Code between two fences that it does not contain itself.
fn fenced(path: &Path, code: &str) -> String {
    let ticks = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((ticks + 1).max(3));
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    format!("{fence}{}\n{code}\n{fence}", clean(kind))
}

fn picture(app: &App) -> Option<usize> {
    let picture = |i: &usize| app.file_preview(*i).is_some_and(|f| f.picture().is_some());
    open_file(app).filter(picture)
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
            Self::Select(i, delta) => app.adjust_file(i, |file| file.select_lines(delta)),
            Self::Unselect(i) => app.adjust_file(i, Preview::clear_selection),
            Self::Copy(i) => {
                let text = app.file_preview(i).and_then(Preview::selected_text);
                let text = text.ok_or("Select some text first")?;
                context_menu::copy_bytes(text.as_bytes())?;
            }
            Self::Quote(i) | Self::CopyPlace(i) => {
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
                if let Self::Quote(_) = self {
                    let code = file.and_then(Preview::selected_text);
                    let code = code.ok_or("Select some text first")?;
                    text.extend(format!("\n{}\n", fenced(path, &code)).bytes());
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
    /// The tab whose text is at this place on screen.
    pub fn file_at(&self, at: ratatui::layout::Position) -> Option<usize> {
        let pane = self.layout.geometry.at(at)?;
        let file = self.file_preview(pane.tab)?;
        file.holds(at).then_some(pane.tab)
    }

    /// What can be copied from a file.
    pub fn copy_menu(&self, tab: usize) -> Vec<(&'static str, Action)> {
        let mut items = vec![];
        let file = self.file_preview(tab);
        if file.is_some_and(Preview::has_selection) {
            items.push((COPY.name, FileAction::Copy(tab)));
            items.push((QUOTE.name, FileAction::Quote(tab)));
        }
        items.push((COPY_PLACE.name, FileAction::CopyPlace(tab)));
        let actions = items.into_iter();
        actions.map(|(name, a)| (name, Action::Files(a))).collect()
    }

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
