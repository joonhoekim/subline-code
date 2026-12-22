//! Staging, unstaging and discarding from the Changes panel. One thread runs
//! the requests in order. The answer appears in the panel, so typing in a
//! terminal goes on meanwhile.
use super::*;

use crate::{
    changes::{
        self, Kind,
        act::{Problem, Request, Trash, Verb},
        view::Node,
    },
    overlay::Flow,
    widgets::Confirm,
};
use std::{path::Path, thread, time::SystemTime};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StagingAction {
    /// Stage the selection, or unstage it when it is staged.
    Toggle,
    Run(Verb, Target),
    /// Add a file to the selection or take it out.
    Mark(usize),
    MarkTo(usize),
    Extend(i32),
    ClearMarks,
    Retry,
    Review,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// The marked files, or the selected row.
    Selection,
    /// A line of the panel: a file, a folder, a section or a repository.
    Line(usize),
}

pub const TOGGLE: Command = Command {
    id: "staging.toggle",
    name: "Stage or unstage",
    place: Place::Changes,
    bindings: &[char('S').once()],
    help: HelpRow::Row(
        &["staging.toggle", "staging.discard"],
        "Stage or unstage / discard in Changes",
    ),
    action: |app| when(app, StagingAction::Toggle),
    available: |app| app.staging_verb().is_some(),
};
/// D removes the worktree on the same screen, so this is another key.
pub const DISCARD: Command = Command {
    id: "staging.discard",
    name: "Discard changes",
    place: Place::Changes,
    bindings: &[char('X').once()],
    help: HelpRow::Shared,
    action: |app| when(app, StagingAction::Run(Verb::Discard, Target::Selection)),
    available: |app| in_changes(app) && !app.targets(Verb::Discard, Target::Selection).is_empty(),
};
pub const MARK: Command = Command {
    id: "staging.mark",
    name: "Select or deselect file",
    place: Place::Changes,
    bindings: &[char('V')],
    help: HelpRow::Row(
        &["staging.mark", "staging.extend-up", "staging.extend-down"],
        "Select several files in Changes",
    ),
    action: |app| when(app, StagingAction::Mark(app.current().change)),
    available: in_changes,
};
pub const EXTEND_UP: Command = Command {
    id: "staging.extend-up",
    name: "Extend selection up",
    place: Place::Changes,
    bindings: &[alt_key(Key::Up, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| when(app, StagingAction::Extend(-1)),
    available: in_changes,
};
pub const EXTEND_DOWN: Command = Command {
    id: "staging.extend-down",
    name: "Extend selection down",
    place: Place::Changes,
    bindings: &[alt_key(Key::Down, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| when(app, StagingAction::Extend(1)),
    available: in_changes,
};
pub const CLEAR_MARKS: Command = Command {
    id: "staging.clear-marks",
    name: "Clear file selection",
    place: Place::Changes,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| clears_marks(app).then_some(Action::Staging(StagingAction::ClearMarks)),
    available: clears_marks,
};

pub fn in_changes(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    app.focus_right && tree.is_some_and(|w| w.panel == Panel::Changes)
}

/// Esc goes to the overview only when there is no selection to drop.
pub fn clears_marks(app: &App) -> bool {
    in_changes(app) && app.current().marked.is_empty() && !app.marks().is_empty()
}

fn when(app: &App, action: StagingAction) -> Option<Action> {
    in_changes(app).then_some(Action::Staging(action))
}

/// What a request left behind in the panel, for the worktree it belongs to.
pub struct Notice {
    folder: PathBuf,
    pub text: String,
    pub next: Next,
}

pub enum Next {
    Nothing,
    Retry(Request),
    /// A question to answer in a dialog.
    Review(Problem, Request),
}

struct Job {
    folder: PathBuf,
    request: Request,
}

type Answer = (Job, Result<Vec<String>, Problem>);

#[derive(Default)]
pub struct Staging {
    /// None deletes for good, and the dialog says so.
    pub trash: Option<Trash>,
    worker: Option<(mpsc::Sender<Job>, Receiver<Answer>)>,
    waiting: Vec<(Verb, usize)>,
    notice: Option<Notice>,
    marks: HashSet<changes::Key>,
    anchor: Option<changes::Key>,
    /// The worktree the marks belong to.
    marked_in: PathBuf,
}

impl Staging {
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub fn progress(&self) -> Option<String> {
        let (verb, count) = self.waiting.first()?;
        let word = match verb {
            Verb::Stage => "Staging",
            Verb::Unstage => "Unstaging",
            Verb::Discard => "Discarding",
        };
        Some(format!("{word} {}…", files(*count)))
    }

    pub fn notice(&self, folder: &Path) -> Option<&Notice> {
        self.notice.as_ref().filter(|n| n.folder == folder)
    }

    pub fn send(&mut self, folder: PathBuf, request: Request) {
        self.notice = None;
        self.waiting.push((request.verb, request.count()));
        let trash = self.trash.clone();
        let (send, _) = self.worker.get_or_insert_with(|| {
            let (send, jobs) = mpsc::channel::<Job>();
            let (publish, answers) = mpsc::channel();
            thread::spawn(move || {
                for job in jobs {
                    let result = job.request.run(trash.as_ref());
                    if publish.send((job, result)).is_err() {
                        break;
                    }
                }
            });
            (send, answers)
        });
        let _ = send.send(Job { folder, request });
    }
}

pub fn files(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

impl StagingAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(
            self,
            Self::Run(..) | Self::Retry | Self::Review | Self::Dismiss
        )
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        if !app.attached && !app.is_writing() {
            app.focus_right = true;
        }
        match self {
            Self::Toggle => {
                let verb = app.staging_verb().ok_or("Nothing to stage here")?;
                app.request_staging(verb, Target::Selection)?;
            }
            Self::Run(verb, target) => app.request_staging(verb, target)?,
            Self::Mark(index) => app.toggle_mark(index),
            Self::MarkTo(index) => app.mark_to(index),
            Self::Extend(delta) => {
                app.own_marks();
                if app.staging.anchor.is_none() || app.staging.marks.is_empty() {
                    app.staging.anchor = app.change_key(app.current().change);
                }
                app.current_mut().move_selection(delta);
                app.mark_to(app.current().change);
            }
            Self::ClearMarks => app.staging.marks.clear(),
            Self::Dismiss => app.staging.notice = None,
            Self::Retry | Self::Review => {
                let folder = app.current().tree.root.clone();
                let own = app.staging.notice(&folder).is_some();
                let Some(notice) = app.staging.notice.take_if(|_| own) else {
                    return Ok(());
                };
                match notice.next {
                    Next::Retry(request) => app.staging.send(folder, request),
                    Next::Review(problem, request) => app.ask(folder, problem, request),
                    Next::Nothing => {}
                }
            }
        }
        Ok(())
    }
}

impl App {
    fn change_key(&self, index: usize) -> Option<changes::Key> {
        let item = self.current().changes.items.get(index)?;
        Some(item.key.clone())
    }

    /// The marked files that the list still shows. A refresh, another program
    /// or the filter may have taken some away, and no action may reach a file
    /// that is out of sight.
    pub fn marks(&self) -> Vec<changes::Key> {
        if self.trees.is_empty() || self.staging.marked_in != self.current().tree.root {
            return vec![];
        }
        if self.staging.marks.is_empty() {
            return vec![];
        }
        let w = self.current();
        let rows = w.change_rows();
        let items = w.changes.items.iter().enumerate();
        items
            .filter(|(i, c)| self.staging.marks.contains(&c.key) && rows.selected(*i).is_some())
            .map(|(_, c)| c.key.clone())
            .collect()
    }

    /// A file that left the list and comes back later is not marked any more.
    /// Nobody would expect the next discard to include it.
    pub fn drop_old_marks(&mut self) {
        if !self.staging.marks.is_empty() && self.staging.marked_in == self.current().tree.root {
            self.staging.marks = self.marks().into_iter().collect();
        }
    }

    fn own_marks(&mut self) {
        let marks = self.marks();
        self.staging.marks = marks.into_iter().collect();
        let root = &self.trees[self.selected].tree.root;
        if self.staging.marked_in != *root {
            self.staging.marked_in.clone_from(root);
            self.staging.anchor = None;
        }
    }

    fn toggle_mark(&mut self, index: usize) {
        self.own_marks();
        let Some(key) = self.change_key(index).filter(|k| k.kind != Kind::Committed) else {
            return;
        };
        if !self.staging.marks.remove(&key) {
            self.staging.marks.insert(key.clone());
        }
        self.staging.anchor = Some(key);
        self.current_mut().change = index;
    }

    /// Mark the visible files from the anchor to here, in display order.
    fn mark_to(&mut self, index: usize) {
        self.own_marks();
        let w = self.current();
        let anchor = self.staging.anchor.as_ref();
        let anchor = anchor.and_then(|a| w.changes.items.iter().position(|c| c.key == *a));
        let rows = w.change_rows();
        let line = |i: usize| rows.selected(i);
        let (Some(from), Some(to)) = (line(anchor.unwrap_or(w.change)), line(index)) else {
            return;
        };
        let between = &rows.lines[from.min(to)..=from.max(to)];
        let marks = between
            .iter()
            .filter(|row| matches!(row.node, Node::File))
            .map(|row| w.changes.items[row.index].key.clone())
            .filter(|key| key.kind != Kind::Committed)
            .collect();
        if anchor.is_none() {
            self.staging.anchor = self.change_key(self.current().change);
        }
        self.staging.marks = marks;
        self.current_mut().change = index;
    }

    /// The entries a verb applies to, by path and section.
    pub fn targets(&self, verb: Verb, target: Target) -> Vec<changes::Key> {
        let Some(w) = self.trees.get(self.selected) else {
            return vec![];
        };
        let rows = w.change_rows();
        let marks = self.marks();
        let line = match target {
            Target::Selection if !marks.is_empty() => None,
            Target::Selection => match rows.selected(w.change) {
                Some(line) => Some(line),
                None => return vec![],
            },
            Target::Line(line) if line >= rows.lines.len() => return vec![],
            // A marked file stands for all of them, as marked tabs do.
            Target::Line(line) => {
                let row = &rows.lines[line];
                let marked = matches!(row.node, Node::File)
                    && marks.contains(&w.changes.items[row.index].key);
                (!marked).then_some(line)
            }
        };
        let keys = match line {
            Some(line) => w.keys_below(line),
            None => marks,
        };
        let applies = |key: &changes::Key| match verb {
            Verb::Stage => matches!(key.kind, Kind::Changes | Kind::Conflicts),
            Verb::Unstage => key.kind == Kind::Staged,
            Verb::Discard => key.kind == Kind::Changes,
        };
        keys.into_iter().filter(applies).collect()
    }

    /// What the context menu offers for a line of the panel.
    pub fn staging_menu(&self, line: usize) -> Vec<(String, Action)> {
        let mut rows = vec![];
        for (verb, title) in [
            (Verb::Stage, "Stage"),
            (Verb::Unstage, "Unstage"),
            (Verb::Discard, "Discard"),
        ] {
            let target = Target::Line(line);
            let label = match self.targets(verb, target).len() {
                0 => continue,
                1 => title.to_owned(),
                count => format!("{title} {}", files(count)),
            };
            let dots = if verb == Verb::Discard { "…" } else { "" };
            let action = Action::Staging(StagingAction::Run(verb, target));
            rows.push((format!("{label}{dots}"), action));
        }
        rows
    }

    pub fn staging_verb(&self) -> Option<Verb> {
        [Verb::Stage, Verb::Unstage]
            .into_iter()
            .find(|&verb| !self.targets(verb, Target::Selection).is_empty())
    }

    fn request_staging(&mut self, verb: Verb, target: Target) -> Result<(), String> {
        let keys = self.targets(verb, target);
        if keys.is_empty() {
            return Err(match verb {
                Verb::Stage => "Nothing to stage here",
                Verb::Unstage => "Nothing to unstage here",
                Verb::Discard => "Choose files under Changes to discard",
            }
            .into());
        }
        let w = self.current();
        let folder = w.tree.root.clone();
        if verb != Verb::Discard {
            let request = Request::new(verb, w.changes.split(&folder, keys));
            self.staging.send(folder, request);
            return Ok(());
        }
        let trash = self.staging.trash.is_some();
        // A section can have thousands of files.
        let status: HashMap<_, _> = (w.changes.items.iter())
            .map(|c| (&c.key, (c.status.as_str(), &c.from)))
            .collect();
        let restores = |path: &Path| {
            let (path, kind) = (path.to_owned(), Kind::Staged);
            status.contains_key(&changes::Key { path, kind })
        };
        let mut lost = false;
        let items = keys
            .iter()
            .map(|key| {
                let (status, from) = status.get(key).copied().unwrap_or(("", &None));
                let mut name = key.path.to_string_lossy().into_owned();
                if let Some(from) = from {
                    // Both names change on disk.
                    name = format!("{} → {name}", from.to_string_lossy());
                }
                lost |= status != "D";
                let what = match status {
                    "??" | "A" => "new",
                    "D" => "deleted",
                    "R" => "renamed",
                    _ if restores(&key.path) => "back to staged",
                    _ => "edited",
                };
                format!("{what}  {name}")
            })
            .collect();
        let mut request = Request::new(verb, w.changes.split(&folder, keys));
        request.permanent = (!trash).then(SystemTime::now);
        let count = files(request.count());
        self.overlay.open(Confirm {
            title: format!("Discard changes in {count}?"),
            note: if !lost {
                "The deleted files come back."
            } else if trash {
                "Current contents go to the trash."
            } else {
                "No trash found. They are lost for good."
            }
            .into(),
            items,
            button: "Discard",
            run: once(folder, request),
        });
        Ok(())
    }

    /// Continue with a question that came up while the request ran.
    fn ask(&mut self, folder: PathBuf, problem: Problem, mut request: Request) {
        let names = |request: &Request| -> Vec<String> {
            let parts = request.parts.iter();
            parts
                .flat_map(|(repo, keys)| keys.iter().map(|k| repo.dir.join(&k.path)))
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        };
        let confirm = match problem {
            Problem::Markers(paths) => {
                request.sure = true;
                Confirm {
                    title: "Stage with conflict markers?".into(),
                    note: "These files still contain <<<<<<< lines.".into(),
                    items: paths
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect(),
                    button: "Stage anyway",
                    run: once(folder, request),
                }
            }
            Problem::Merging => {
                request.sure = true;
                Confirm {
                    title: "Unstage during a merge?".into(),
                    note: "The merge will lack their changes.".into(),
                    items: names(&request),
                    button: "Unstage",
                    run: once(folder, request),
                }
            }
            Problem::Trash { mut left, .. } => {
                left.permanent = Some(SystemTime::now());
                Confirm {
                    title: "Delete without the trash?".into(),
                    note: "Their contents are lost for good.".into(),
                    items: names(&left),
                    button: "Delete",
                    run: once(folder, left),
                }
            }
            Problem::Busy(_) | Problem::Other(_) => return,
        };
        self.overlay.open(confirm);
    }

    pub fn poll_staging(&mut self) -> bool {
        let answers = match &self.staging.worker {
            Some((_, answers)) => answers.try_iter().collect::<Vec<_>>(),
            None => return false,
        };
        let changed = !answers.is_empty();
        for (job, result) in answers {
            self.staging.waiting.remove(0);
            self.finish_staging(job, result);
        }
        changed
    }

    fn finish_staging(&mut self, job: Job, result: Result<Vec<String>, Problem>) {
        let Job { folder, request } = job;
        self.repository_changed(&folder);
        let (text, next) = match result {
            Ok(notes) if notes.is_empty() => return,
            Ok(notes) => {
                let more = notes.len() - 1;
                let first = notes.into_iter().next().unwrap_or_default();
                let more = if more > 0 {
                    format!(" · {more} more left out")
                } else {
                    String::new()
                };
                (format!("{first}{more}"), Next::Nothing)
            }
            Err(Problem::Busy(text)) => (text, Next::Retry(request)),
            Err(Problem::Other(text)) => (text, Next::Retry(request)),
            Err(problem) => {
                // Ask at once while the user is still here. A dialog that
                // appears later could take a key meant for something else.
                let here = !self.trees.is_empty() && self.current().tree.root == folder;
                let direct = !matches!(problem, Problem::Trash { .. });
                if direct && here && !self.attached && !self.overlay.is_open() && !self.interrupted
                {
                    self.ask(folder, problem, request);
                    return;
                }
                let text = match &problem {
                    Problem::Markers(_) => "Conflict markers remain. Nothing was staged.".into(),
                    Problem::Merging => "A merge is in progress. Nothing was unstaged.".into(),
                    Problem::Trash { reason, left } => {
                        format!("{} not discarded · {reason}", files(left.count()))
                    }
                    Problem::Busy(text) | Problem::Other(text) => text.clone(),
                };
                (text, Next::Review(problem, request))
            }
        };
        self.staging.notice = Some(Notice {
            folder,
            text: clean(&text),
            next,
        });
    }
}

fn once(folder: PathBuf, request: Request) -> crate::widgets::Run {
    let mut job = Some((folder, request));
    Box::new(move |app| {
        if let Some((folder, request)) = job.take() {
            app.staging.send(folder, request);
        }
        Ok(Flow::Close)
    })
}

impl Worktree {
    /// All entries under a line of the panel, folded or not.
    pub fn keys_below(&self, line: usize) -> Vec<changes::Key> {
        let rows = self.change_rows();
        let Some(row) = rows.lines.get(line) else {
            return vec![];
        };
        let all = 0..self.changes.items.len();
        let range = match rows.repo(line) {
            Some(i) => self.changes.groups[i].range.clone(),
            None => all,
        };
        if let Node::Repo(_) = row.node {
            return range
                .filter(|&i| rows.selected(i).is_some())
                .map(|i| self.changes.items[i].key.clone())
                .collect();
        }
        let own = &self.changes.items[row.index].key;
        let shown = range.filter(|&i| rows.selected(i).is_some());
        shown
            .map(|i| &self.changes.items[i].key)
            .filter(|key| match &row.node {
                Node::File => *key == own,
                Node::Directory(dir) => key.kind == own.kind && key.path.starts_with(dir),
                _ => key.kind == own.kind,
            })
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests;
