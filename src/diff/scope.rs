//! Choose what to review: a section of the changes, the branch or a commit.
use super::outline::{Input, Picker};
use crate::{
    App,
    app::HistoryAction,
    changes::load::{Commit, Scope, Set, commits},
    overlay::{Flow, Overlay},
    sessions::clean,
    ui::Layout,
};
use crossterm::event::Event;
use ratatui::Frame;
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver},
    thread,
};

const COMMITS: usize = 300;

type Rows = Vec<(String, Scope)>;

pub struct Scopes {
    picker: Option<Box<Picker>>,
    /// The list may open before the reader has been here.
    sections: Rows,
    commits: Rows,
    read: Receiver<(PathBuf, Result<Vec<Commit>, String>)>,
    several: bool,
    scopes: Rc<RefCell<Vec<Scope>>>,
}

impl Scopes {
    pub fn new(app: &mut App) -> Self {
        // The reader brings the sections. Scanning here would hold the window.
        app.current_mut().changes_requested = true;
        let w = app.current();
        let children = w.git_children(&app.trees);
        let several = children.is_some();
        let dirs = children.unwrap_or_else(|| vec![PathBuf::new()]);
        let (send, read) = mpsc::channel();
        let root = w.tree.root.clone();
        thread::spawn(move || {
            for dir in dirs {
                let list = commits(&root.join(&dir), COMMITS);
                if send.send((dir, list)).is_err() {
                    break;
                }
            }
        });
        let scopes = Rc::new(RefCell::new(Vec::<Scope>::new()));
        let targets = scopes.clone();
        let picker = Picker::new("Review", vec![], move |app, row| {
            let scope = targets.borrow().get(row).cloned();
            match scope {
                Some(scope) => app.open_review(scope)?,
                None => HistoryAction::Show.run(app)?,
            }
            Ok(true)
        });
        let mut dialog = Self {
            picker: Some(Box::new(picker)),
            sections: sections(app),
            commits: vec![],
            read,
            several,
            scopes,
        };
        dialog.show();
        dialog
    }

    fn show(&mut self) {
        let rows = || self.sections.iter().chain(&self.commits);
        *self.scopes.borrow_mut() = rows().map(|(_, scope)| scope.clone()).collect();
        let rows = rows().map(|(row, _)| row.clone());
        // Older commits, and those of other branches.
        let rows = rows.chain(["All commits…".to_owned()]).collect();
        if let Some(picker) = &mut self.picker {
            picker.replace(rows);
        }
    }
}

/// The sections that have something, from the last report.
fn sections(app: &App) -> Rows {
    let report = &app.current().changes;
    let mut dirs: Vec<_> = report.groups.iter().map(|g| g.dir.clone()).collect();
    let several = !dirs.is_empty();
    if !several {
        dirs.push(PathBuf::new());
    }
    let mut rows = vec![];
    for dir in dirs {
        for set in [
            Set::Conflicts,
            Set::Changes,
            Set::Untracked,
            Set::Staged,
            Set::Branch,
        ] {
            let scope = Scope {
                dir: dir.clone(),
                set,
            };
            let mut changes = report.within(&scope);
            let Some(first) = changes.next() else {
                continue;
            };
            let count = 1 + changes.count();
            let base = first.comparison.as_ref();
            let since = base.map(|b| format!(" since {}", clean(&b.label)));
            let row = format!(
                "{}{}{} · {count} {}",
                prefix(several, &scope),
                scope.set.label(),
                since.unwrap_or_default(),
                if count == 1 { "file" } else { "files" }
            );
            rows.push((row, scope));
        }
    }
    rows
}

fn prefix(several: bool, scope: &Scope) -> String {
    if several {
        format!("{} · ", clean(&scope.dir.to_string_lossy()))
    } else {
        String::new()
    }
}

impl Overlay for Scopes {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        self.picker
            .iter()
            .for_each(|picker| picker.paint(f, layout));
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let Some(picker) = self.picker.take() else {
            return Ok(Flow::Close);
        };
        Ok(match picker.input(app, &event) {
            Input::Open(picker) => {
                self.picker = Some(picker);
                Flow::Stay
            }
            Input::Done(flow) => flow,
        })
    }

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        let sections = sections(app);
        let mut changed = sections != self.sections;
        self.sections = sections;
        if let Ok((dir, list)) = self.read.try_recv() {
            // A new repository has no commits, which git reports as an error.
            for commit in list.unwrap_or_default() {
                let scope = Scope {
                    dir: dir.clone(),
                    set: Set::Commit(commit.id),
                };
                let row = prefix(self.several, &scope) + &commit.subject;
                self.commits.push((row, scope));
            }
            changed = true;
        }
        changed.then(|| {
            self.show();
            Flow::Stay
        })
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}
