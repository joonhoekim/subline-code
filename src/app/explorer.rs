//! The tree of files: making, renaming and deleting, what it shows, and
//! following the open file. A menu, a dialog and the work after it keep the
//! path that was chosen, so rows that move meanwhile change nothing.
use super::*;

use crate::{
    files::{
        Filter,
        operate::{self, Failure, Operation, Progress},
    },
    overlay::Flow,
    settings::{Kind, Setting},
    setup,
    widgets::{Confirm, Prompt, TextField},
};
use std::{path::Path, sync::Arc, time::SystemTime};

pub const HIDDEN_FILES: Setting = Setting {
    key: "show_hidden_files",
    name: "Hidden files",
    description: "Show names that start with a dot in Files. Its menu changes this for one window.",
    kind: Kind::Switch,
    default: 1,
};
pub const IGNORED_FILES: Setting = Setting {
    key: "show_ignored_files",
    name: "Ignored files",
    description: "Show what Git ignores in Files. Its menu changes this for one window.",
    kind: Kind::Switch,
    default: 0,
};
pub const FOLLOW: Setting = Setting {
    key: "follow_open_file",
    name: "Follow open file",
    description: "Open the folders of a file in Files and select it when its tab comes to the front",
    kind: Kind::Switch,
    default: 1,
};

/// What can be done with a path of the tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verb {
    Open,
    Toggle,
    Edit,
    NewFile,
    NewFolder,
    Rename,
    Duplicate,
    Delete,
    Shell,
    CopyPath,
    CopyRelative,
    /// The commits of a file.
    History,
    ShowHidden,
    ShowIgnored,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExplorerAction {
    /// Do it with the selected row.
    Selected(Verb),
    /// Show what can be done with the selected row.
    Menu,
    /// The button for new files and what the tree shows.
    New,
    /// Show the file of a tab in the tree.
    Reveal(usize),
    /// End a copy that is being made.
    Stop,
}

type Answer = (PathBuf, Operation, Result<(), Failure>);

#[derive(Default)]
pub struct Explorer {
    /// What this window shows, where it differs from the preferences.
    hidden: Option<bool>,
    ignored: Option<bool>,
    work: Option<Work>,
}

/// A change to the files on its thread.
struct Work {
    name: &'static str,
    stops: bool,
    progress: Arc<Progress>,
    answer: Receiver<Answer>,
}

/// A window that ends in the middle of a copy waits until the thread has
/// removed what it wrote, but not for a disk that hangs.
impl Drop for Work {
    fn drop(&mut self) {
        if self.stops {
            self.progress.stop();
            let _ = self.answer.recv_timeout(Duration::from_secs(3));
        }
    }
}

impl Explorer {
    pub fn progress(&self) -> Option<String> {
        let work = self.work.as_ref()?;
        Some(match work.progress.copied() {
            0 => work.name.into(),
            bytes => format!("{} {}", work.name, size(bytes)),
        })
    }

    /// Whether what runs now can be stopped.
    pub fn stops(&self) -> bool {
        self.work.as_ref().is_some_and(|work| work.stops)
    }
}

fn size(bytes: u64) -> String {
    match bytes >> 20 {
        0 => "< 1 MiB".into(),
        mib @ 1..1024 => format!("{mib} MiB"),
        mib => format!("{:.1} GiB", mib as f64 / 1024.0),
    }
}

const fn command(
    id: &'static str,
    name: &'static str,
    bindings: &'static [Binding],
    action: fn(&App) -> Option<Action>,
) -> Command {
    Command {
        id,
        name,
        place: crate::keys::Place::Files,
        bindings,
        help: HelpRow::Shared,
        action,
        available: in_tree,
    }
}

fn in_tree(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    app.focus_right && tree.is_some_and(|w| w.panel == Panel::Files)
}

fn selected(app: &App, verb: Verb) -> Option<Action> {
    let entry = in_tree(app).then(|| app.current().files.selected())?;
    (entry.is_some() || verb.needs_no_entry())
        .then_some(Action::Explorer(ExplorerAction::Selected(verb)))
}

pub const NEW_FILE: Command = command("explorer.new-file", "New file…", &[], |app| {
    selected(app, Verb::NewFile)
});
pub const NEW_FOLDER: Command = command("explorer.new-folder", "New folder…", &[], |app| {
    selected(app, Verb::NewFolder)
});
pub const RENAME: Command = Command {
    help: HelpRow::Row(
        &["explorer.rename", "explorer.delete"],
        "Rename / delete in Files",
    ),
    ..command(
        "explorer.rename",
        "Rename…",
        &[Binding::new(Key::F(2))],
        |app| selected(app, Verb::Rename),
    )
};
pub const DUPLICATE: Command = command("explorer.duplicate", "Duplicate…", &[], |app| {
    selected(app, Verb::Duplicate)
});
pub const DELETE: Command = command(
    "explorer.delete",
    "Delete…",
    &[Binding::new(Key::Delete)],
    |app| selected(app, Verb::Delete),
);
pub const SHELL: Command = command("explorer.shell", "New shell here", &[], |app| {
    selected(app, Verb::Shell)
});
pub const COPY_RELATIVE: Command =
    command("explorer.copy-relative", "Copy relative path", &[], |app| {
        selected(app, Verb::CopyRelative)
    });
pub const HIDDEN: Command = command("explorer.hidden", "Show or hide hidden files", &[], |app| {
    selected(app, Verb::ShowHidden)
});
pub const IGNORED: Command = command(
    "explorer.ignored",
    "Show or hide ignored files",
    &[],
    |app| selected(app, Verb::ShowIgnored),
);
pub const MENU: Command = Command {
    help: HelpRow::Row(&["explorer.menu"], "Actions for the selected file"),
    ..command(
        "explorer.menu",
        "Actions for this file…",
        &[
            alt_key(Key::F(10), KeyModifiers::SHIFT),
            Binding::new(Key::Menu),
        ],
        |app| in_tree(app).then_some(Action::Explorer(ExplorerAction::Menu)),
    )
};
pub const REVEAL: Command = Command {
    place: crate::keys::Place::Window,
    available: |app| shown_file(app).is_some(),
    ..command("explorer.reveal", "Show in Files", &[], |app| {
        shown_file(app).map(|i| Action::Explorer(ExplorerAction::Reveal(i)))
    })
};

pub const STOP: Command = Command {
    place: crate::keys::Place::Window,
    available: |app| app.explorer.stops(),
    ..command("explorer.stop", "Stop copying files", &[], |app| {
        let stops = app.explorer.stops();
        stops.then_some(Action::Explorer(ExplorerAction::Stop))
    })
};

fn shown_file(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    w.active
        .filter(|&i| matches!(w.tabs[i].page, Page::File(_)))
}

impl Verb {
    fn needs_no_entry(self) -> bool {
        matches!(
            self,
            Self::NewFile | Self::NewFolder | Self::Shell | Self::ShowHidden | Self::ShowIgnored
        )
    }
}

impl ExplorerAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::New | Self::Stop)
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Selected(verb) => {
                let files = &app.current().files;
                let (path, directory) = files
                    .selected()
                    .map_or((files.root().to_owned(), true), |(path, directory, _)| {
                        (path.to_owned(), directory)
                    });
                app.explore(verb, &path, directory)?;
            }
            Self::Menu | Self::New => {
                let row = app.current().files.selected_row();
                let wanted = match (self, row) {
                    (Self::Menu, Some(row)) => Action::View(ViewAction::Open(row)),
                    _ => Action::Explorer(Self::New),
                };
                let mut targets = app.layout.targets.iter();
                if let Some((area, _)) = targets.rfind(|(_, action)| *action == wanted) {
                    app.open_menu(area.as_position());
                }
            }
            Self::Stop => {
                if let Some(work) = app.explorer.work.as_ref().filter(|w| w.stops) {
                    work.progress.stop();
                }
            }
            Self::Reveal(tab) => {
                let page = app.current().tabs.get(tab).map(|t| &t.page);
                let Some(Page::File(path)) = page.cloned() else {
                    return Ok(());
                };
                app.wide = false;
                app.focus_right = true;
                let w = app.current_mut();
                w.panel = Panel::Files;
                w.files.reveal(&path, true);
            }
        }
        Ok(())
    }
}

/// How a path reads in a dialog.
fn name(app: &App, path: &Path) -> String {
    let root = app.current().files.root();
    let short = path.strip_prefix(root).unwrap_or(path);
    if short.as_os_str().is_empty() {
        clean(&ui::label(path))
    } else {
        clean(&short.to_string_lossy())
    }
}

/// Ask for a name and carry on with it. `text` is what the field starts with.
fn ask(
    title: String,
    note: &str,
    button: &'static str,
    text: &str,
    make: impl Fn(&str) -> Result<Option<Operation>, String> + 'static,
) -> Prompt {
    Prompt {
        title,
        note: note.into(),
        field: TextField::from(text),
        button,
        run: Box::new(move |app, name| {
            if let Some(operation) = make(name)? {
                app.operate(operation)?;
            }
            Ok(Flow::Close)
        }),
    }
}

impl App {
    pub fn tree_filter(&self) -> Filter {
        let explorer = &self.explorer;
        let on = |own: Option<bool>, setting| own.unwrap_or_else(|| self.preferences.on(setting));
        Filter {
            hidden: on(explorer.hidden, &HIDDEN_FILES),
            ignored: on(explorer.ignored, &IGNORED_FILES),
        }
    }

    /// What every action that opens something does with a focused terminal.
    pub fn leave_terminal(&mut self) {
        self.starting = None;
        self.error = None;
        self.pending = None;
        if self.attached {
            self.detach();
        }
    }

    /// The button for new files, or the empty part of the tree.
    pub fn in_explorer(&self, at: ratatui::layout::Position) -> bool {
        let shown = self.current().panel == Panel::Files && self.layout.right.contains(at);
        shown && at.y > self.layout.right.y
    }

    /// The menu of a path in the tree. The folder of the tree itself has no
    /// name to change.
    pub fn explorer_menu(&self, path: &Path, directory: bool) -> Vec<(&'static str, Verb)> {
        let files = &self.current().files;
        let mut items = vec![];
        let mut add = |name, verb| items.push((name, verb));
        if path == files.root() {
            add(NEW_FILE.name, Verb::NewFile);
            add(NEW_FOLDER.name, Verb::NewFolder);
            add(SHELL.name, Verb::Shell);
        } else {
            if directory {
                let open = files.is_expanded(path);
                let name = if open {
                    "Collapse folder"
                } else {
                    "Expand folder"
                };
                add(name, Verb::Toggle);
                add(NEW_FILE.name, Verb::NewFile);
                add(NEW_FOLDER.name, Verb::NewFolder);
                add(SHELL.name, Verb::Shell);
            } else {
                add("Open file", Verb::Open);
                add(super::files::EDIT.name, Verb::Edit);
                add(super::history::FILE.name, Verb::History);
            }
            add(COPY_RELATIVE.name, Verb::CopyRelative);
            add("Copy path", Verb::CopyPath);
            add(RENAME.name, Verb::Rename);
            add(DUPLICATE.name, Verb::Duplicate);
            add(DELETE.name, Verb::Delete);
        }
        let filter = self.tree_filter();
        if path == files.root() {
            let label = |on, [show, hide]: [&'static str; 2]| if on { hide } else { show };
            add(
                label(filter.hidden, ["Show hidden files", "Hide hidden files"]),
                Verb::ShowHidden,
            );
            add(
                label(filter.ignored, ["Show ignored files", "Hide ignored files"]),
                Verb::ShowIgnored,
            );
        }
        items
    }

    pub fn explore(&mut self, verb: Verb, path: &Path, directory: bool) -> Result<(), String> {
        let folder = if directory {
            path.to_owned()
        } else {
            path.parent().unwrap_or(path).to_owned()
        };
        let own = path.file_name().unwrap_or_default().to_str();
        let (from, own_folder) = (path.to_owned(), path.parent().unwrap_or(path).to_owned());
        let dialog = match verb {
            Verb::Toggle => return self.current_mut().files.toggle(path),
            Verb::Open => {
                self.open_file(path, None)?;
                self.focus_right = true;
                return Ok(());
            }
            Verb::Edit => {
                self.open_file(path, None)?;
                if let Some(tab) = self.current().active {
                    FileAction::Edit(tab).run(self)?;
                }
                return Ok(());
            }
            Verb::CopyPath => {
                return context_menu::copy_bytes(path.as_os_str().as_encoded_bytes());
            }
            Verb::CopyRelative => {
                let root = self.current().files.root();
                let short = path.strip_prefix(root).unwrap_or(path);
                return context_menu::copy_bytes(short.as_os_str().as_encoded_bytes());
            }
            Verb::History => {
                let short = path.strip_prefix(self.current().files.root());
                let short = short.map_err(|_| "This file is not in the worktree")?;
                let (dir, file) = self.split_checkout(short);
                return self.show_file_history(dir, &file);
            }
            Verb::Shell => {
                self.shell_in(folder);
                return Ok(());
            }
            Verb::ShowHidden => {
                self.explorer.hidden = Some(!self.tree_filter().hidden);
                return Ok(());
            }
            Verb::ShowIgnored => {
                self.explorer.ignored = Some(!self.tree_filter().ignored);
                return Ok(());
            }
            Verb::NewFile | Verb::NewFolder => {
                let directory = verb == Verb::NewFolder;
                let (what, button) = if directory {
                    ("New folder in", "Create folder")
                } else {
                    ("New file in", "Create file")
                };
                ask(
                    format!("{what} {}", name(self, &folder)),
                    "A slash makes folders on the way, as in docs/notes.md.",
                    button,
                    "",
                    move |name| {
                        let path = operate::target(&folder, name)?;
                        Ok(Some(Operation::Create { path, directory }))
                    },
                )
            }
            Verb::Rename => {
                self.unused(path)?;
                ask(
                    format!("Rename {}", name(self, path)),
                    "Open tabs and notes follow the new name.",
                    "Rename",
                    own.unwrap_or_default(),
                    move |name| {
                        // Unchanged text keeps a name with spaces at its ends.
                        if from.file_name().and_then(|own| own.to_str()) == Some(name) {
                            return Ok(None);
                        }
                        let to = operate::target(&own_folder, name)?;
                        let from = from.clone();
                        Ok((to != from).then_some(Operation::Rename { from, to }))
                    },
                )
            }
            Verb::Duplicate => {
                let files = &self.current().files;
                let taken = |name: &str| files.lists(&own_folder.join(name));
                let free = own.map(|own| operate::copy_name(own, directory, taken));
                ask(
                    format!("Duplicate {}", name(self, path)),
                    "The name of the copy.",
                    "Duplicate",
                    &free.unwrap_or_default(),
                    move |name| {
                        let to = operate::target(&own_folder, name)?;
                        let from = from.clone();
                        Ok(Some(Operation::Duplicate { from, to }))
                    },
                )
            }
            Verb::Delete => {
                self.unused(path)?;
                self.ask_to_delete(path, directory, None);
                return Ok(());
            }
        };
        self.error = None;
        self.overlay.open(dialog);
        Ok(())
    }

    /// A worktree with its own row in Workspace has its own way out, which
    /// looks for sessions and unsaved work first.
    fn unused(&self, path: &Path) -> Result<(), String> {
        let mut roots = self.roots.iter();
        if roots.any(|root| root.starts_with(path)) {
            return Err("A worktree in Workspace is in this folder. Remove it there first".into());
        }
        Ok(())
    }

    /// `refused` is why the trash did not take it.
    fn ask_to_delete(&mut self, path: &Path, directory: bool, refused: Option<&str>) {
        let trash = self.staging.trash.is_some() && refused.is_none();
        let what = if directory { "folder" } else { "file" };
        let mut operation = Some(Operation::Delete {
            path: path.into(),
            directory,
            permanent: (!trash).then(SystemTime::now),
        });
        let note = match (refused, trash) {
            (Some(reason), _) => format!("The trash refused it · {}", clean(reason)),
            (None, true) if directory => "It goes to the trash with everything inside.".into(),
            (None, true) => "It goes to the trash.".into(),
            (None, false) => "No trash found. It is lost for good.".into(),
        };
        let mut items = vec![name(self, path)];
        items.extend(self.warnings(path, directory));
        self.overlay.open(Confirm {
            title: if trash {
                format!("Delete this {what}?")
            } else {
                format!("Delete this {what} for good?")
            },
            note,
            items,
            button: "Delete",
            run: Box::new(move |app| {
                if let Some(operation) = operation.take() {
                    app.operate(operation)?;
                }
                Ok(Flow::Close)
            }),
        });
    }

    /// What a deleted file or folder takes along that Git could not bring back.
    fn warnings(&self, path: &Path, directory: bool) -> Vec<String> {
        let w = self.current();
        let short = path.strip_prefix(w.files.root()).unwrap_or(path);
        let mut found = vec![];
        if w.marks().get(short).is_some() {
            found.push("Has changes that are not committed".into());
        }
        if directory && let Some(repository) = operate::repository(path) {
            found.push(if repository == path {
                "Is a Git repository of its own, with its history".into()
            } else {
                format!("Holds the Git repository {}", name(self, &repository))
            });
        }
        found
    }

    fn operate(&mut self, operation: Operation) -> Result<(), String> {
        if self.explorer.work.is_some() {
            return Err("Another change to the files is still running".into());
        }
        let root = self.current().files.root().to_owned();
        let trash = self.staging.trash.clone();
        let (send, answer) = mpsc::channel();
        let (name, stops) = (operation.progress(), operation.stops());
        let progress = Arc::new(Progress::default());
        let shared = progress.clone();
        std::thread::spawn(move || {
            let result = operation.run(trash.as_ref(), &shared);
            let _ = send.send((root, operation, result));
        });
        self.explorer.work = Some(Work {
            name,
            stops,
            progress,
            answer,
        });
        Ok(())
    }

    fn shell_in(&mut self, folder: PathBuf) {
        let project = self.current().tree.project.clone();
        let stores = self.stores.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(if folder.is_dir() {
                setup::program_in(&folder, &stores.load(&project), vec![])
            } else {
                Err("The folder is gone".into())
            });
        });
        self.starting = Some(rx);
    }

    pub fn poll_explorer(&mut self) -> bool {
        if self.trees.is_empty() {
            return false;
        }
        let mut changed = false;
        let filter = self.tree_filter();
        let files = &mut self.current_mut().files;
        if files.filter() != filter {
            files.set_filter(filter);
            changed = true;
        }
        if let Some(path) = files.missing() {
            let what = name(self, &path);
            self.error = Some(format!(
                "{what} is hidden or ignored. The menu of Files shows such files"
            ));
            changed = true;
        }
        let answer = self
            .explorer
            .work
            .as_ref()
            .map(|work| work.answer.try_recv());
        match answer {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return changed,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.error = Some("The change to the files stopped".into());
            }
            Some(Ok((root, operation, result))) => {
                let result = match result {
                    Ok(()) => self.operated(&root, operation),
                    Err(failure) => {
                        self.not_operated(&root, operation, failure);
                        Ok(())
                    }
                };
                if let Err(error) = result {
                    self.error = Some(clean(&error));
                }
            }
        }
        self.explorer.work = None;
        true
    }

    /// Whether the user is still where the work was started, with nothing in
    /// front that would take the keys of a dialog.
    fn still_at(&self, root: &Path) -> bool {
        self.current().files.root() == root
            && !self.attached
            && !self.interrupted
            && !self.overlay.is_open()
    }

    fn operated(&mut self, root: &Path, operation: Operation) -> Result<(), String> {
        self.repository_changed(root);
        let here = self.still_at(root);
        self.remember();
        let mut reload = false;
        for (i, w) in self.trees.iter_mut().enumerate() {
            let changed = match &operation {
                Operation::Rename { from, to } => w.moved(from, to),
                Operation::Delete { path, .. } => w.removed(path),
                _ => false,
            };
            reload |= changed && i == self.selected;
            if w.files.root() != root {
                continue;
            }
            match &operation {
                Operation::Create { path, .. }
                | Operation::Rename { to: path, .. }
                | Operation::Duplicate { to: path, .. } => w.files.reveal(path, true),
                Operation::Delete { .. } => w.files.refresh_tree(),
            }
        }
        match operation {
            Operation::Create {
                path,
                directory: false,
            } if here => {
                self.open_file(&path, None)?;
                self.focus_right = true;
            }
            Operation::Rename { from, to } => {
                let short = |path: &Path| path.strip_prefix(root).map(Path::to_owned);
                if let (Ok(from), Ok(to)) = (short(&from), short(&to)) {
                    let _ = self.notes.save(root, notes::store::Op::Move(from, to));
                }
            }
            _ => {}
        }
        // A terminal that has the keyboard keeps it.
        if reload && !self.attached {
            self.load()?;
        } else if reload {
            self.prepare_panes();
        }
        Ok(())
    }

    fn not_operated(&mut self, root: &Path, operation: Operation, failure: Failure) {
        let here = self.still_at(root);
        let text = match (&operation, failure) {
            (
                Operation::Delete {
                    path, directory, ..
                },
                Failure::Trash(reason),
            ) if here => {
                return self.ask_to_delete(path, *directory, Some(&reason));
            }
            (_, Failure::Stopped) => {
                self.error = Some("Stopped. Nothing was copied".into());
                return;
            }
            (_, Failure::Trash(reason) | Failure::Other(reason)) => clean(&reason),
        };
        // Bring the dialog back with what was typed.
        let again = match &operation {
            Operation::Create { path, directory } => {
                let verb = if *directory {
                    Verb::NewFolder
                } else {
                    Verb::NewFile
                };
                Some((verb, root.to_owned(), true, path))
            }
            Operation::Rename { from, to } => Some((Verb::Rename, from.clone(), false, to)),
            Operation::Duplicate { from, to } => Some((Verb::Duplicate, from.clone(), false, to)),
            Operation::Delete { .. } => None,
        };
        if here
            && let Some((verb, path, directory, typed)) = again
            && self.explore(verb, &path, directory).is_ok()
        {
            let base = if directory {
                path.as_path()
            } else {
                path.parent().unwrap_or(&path)
            };
            let typed = typed.strip_prefix(base).ok().and_then(Path::to_str);
            if let (Some(typed), Some(prompt)) = (typed, self.overlay.get_mut::<Prompt>()) {
                prompt.field = TextField::from(typed);
            }
        }
        self.error = Some(text);
    }
}

#[cfg(test)]
mod tests;
